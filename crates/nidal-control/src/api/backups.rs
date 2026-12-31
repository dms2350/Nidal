//! Copias de seguridad: a mano o con tareas programadas (días de la semana y hora local del
//! servidor), restaurar sobre la VM (apagada) o convertir una copia en imagen.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use nidal_common::{
    BackupChain, BackupJob, BackupJobRequest, BackupView, DEFAULT_PROJECT_ID, DataDiskView,
    DiskOptions, FieldError, ImageError, NodeApi, ObservedState, Progress, backup_disk_file,
    is_container_image, is_hostname, is_image_name, is_iso_name,
};
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::error;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::api::backup_stores::{LOCAL, check_enabled, disk_node};
use crate::api::disks::data_disks;
use crate::api::history;
use crate::api::instances::{load_spec, resolve_any, resolve_as, sync_dhcp_logged};
use crate::api::nics::insert_nic;
use crate::api::options::{self, Copies};
use crate::api::quota;
use crate::api::tasks::TaskRef;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;
use crate::{AppState, db, reconcile, tasks};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_backups))
        .routes(routes!(backup_now))
        .routes(routes!(update_backup, delete_backup))
        .routes(routes!(verify_backup))
        .routes(routes!(restore_backup))
        .routes(routes!(backup_to_vm))
        .routes(routes!(backup_to_image))
        .routes(routes!(list_jobs, create_job))
        .routes(routes!(update_job, delete_job))
        .routes(routes!(run_job_now))
        .routes(routes!(preview_schedule))
}

fn local_tm(ts: i64) -> libc::tm {
    let t = ts as libc::time_t;
    unsafe extern "C" {
        safe fn tzset();
    }
    // `localtime_r` solo lee la zona una vez: sin esto, cambiarla no movería las copias programadas.
    tzset();
    // SAFETY: `tm` es una estructura de datos simple; localtime_r solo escribe en ella.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    tm
}

/// Hora local del servidor de `ts`: día de la semana (0 = domingo), minuto del día y la marca
/// `AAAAMMDD-HHMMSS` para los nombres de fichero.
pub fn local_time(ts: i64) -> (u8, u32, String) {
    let tm = local_tm(ts);
    let stamp = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    );
    (
        tm.tm_wday as u8,
        (tm.tm_hour * 60 + tm.tm_min) as u32,
        stamp,
    )
}

/// `HH:MM` → minuto del día.
fn parse_time(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (s.len() == 5 && h < 24 && m < 60).then_some(h * 60 + m)
}

/// ¿Toca la tarea? Hoy es día de copia, ya pasó la hora y no se ejecutó desde entonces.
fn is_due(
    days: i64,
    at_minute: u32,
    last_run: Option<i64>,
    now: i64,
    wday: u8,
    minute: u32,
) -> bool {
    if days & (1 << wday) == 0 || minute < at_minute {
        return false;
    }
    let slot = now - i64::from(minute - at_minute) * 60 - now.rem_euclid(60);
    last_run.is_none_or(|t| t < slot)
}

/// Las próximas `n` veces que toca después de `from`, en la hora local del servidor.
fn next_runs(days: i64, at_minute: u32, from: i64, n: usize) -> Vec<i64> {
    let today = local_tm(from);
    // Con un solo día a la semana hacen falta `n` semanas.
    let slots = (0..=7 * n as i32).filter_map(|day| {
        let mut tm = today;
        tm.tm_mday += day;
        (tm.tm_hour, tm.tm_min) = ((at_minute / 60) as i32, (at_minute % 60) as i32);
        // Que mire él si ese día es horario de verano.
        (tm.tm_sec, tm.tm_isdst) = (0, -1);
        // SAFETY: mktime solo lee y normaliza `tm`.
        let at = unsafe { libc::mktime(&mut tm) };
        (at > from && days & (1 << tm.tm_wday) != 0).then_some(at)
    });
    slots.take(n).collect()
}

// ---------------------------------------------------------------------------- copias

#[derive(Deserialize, IntoParams)]
struct BackupFilter {
    /// UUID, número o nombre de una VM: solo sus copias.
    instance: Option<String>,
}

fn parse_disks(json: &str) -> Result<Vec<DataDiskView>, ApiError> {
    serde_json::from_str(json).map_err(|e| ApiError::Internal(format!("discos de la copia: {e}")))
}

/// Lo de `backups` que no lee la consulta con macro de `fetch_backups`.
#[derive(Default, sqlx::FromRow)]
struct BackupExtra {
    id: String,
    instance_number: Option<u32>,
    node_id: String,
    data_disks: String,
    base_id: Option<String>,
    verified_at: Option<i64>,
    verify_error: Option<String>,
    notes: String,
    protected: bool,
}

async fn fetch_backups(s: &AppState, only: Option<String>) -> Result<Vec<BackupView>, ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let mut extra: HashMap<String, BackupExtra> = sqlx::query_as(
        "SELECT id, instance_number, node_id, data_disks, base_id, verified_at, verify_error, notes, protected FROM backups WHERE project_id = ?",
    )
    .bind(&project)
    .fetch_all(&s.pool)
    .await?
    .into_iter()
    .map(|e: BackupExtra| (e.id.clone(), e))
    .collect();
    let rows = sqlx::query!(
        r#"SELECT b.id AS "id!", b.instance_id AS "instance_id?", b.instance_name AS "instance_name!",
                  b.created_at AS "created_at!", b.size_bytes AS "size_bytes!", j.name AS "job?",
                  b.vcpus AS "vcpus!: u32", b.memory_mb AS "memory_mb!: u32", b.disk_gb AS "disk_gb!: u32",
                  b.store AS "store!"
           FROM backups b LEFT JOIN backup_jobs j ON j.id = b.job_id
           WHERE b.project_id = ? AND (? IS NULL OR b.instance_id = ?)
           ORDER BY b.created_at DESC, b.id"#,
        project,
        only,
        only
    )
    .fetch_all(&s.pool)
    .await?;
    rows.into_iter()
        .map(|r| {
            let id = |s: &str| Uuid::parse_str(s).map_err(|e| ApiError::Internal(e.to_string()));
            let e = extra.remove(&r.id).unwrap_or_else(|| BackupExtra {
                data_disks: "[]".into(),
                ..Default::default()
            });
            Ok(BackupView {
                data_disks: parse_disks(&e.data_disks)?,
                base: e.base_id.as_deref().map(id).transpose()?,
                verified_at: e.verified_at,
                verify_error: e.verify_error,
                notes: e.notes,
                protected: e.protected,
                id: id(&r.id)?,
                instance_id: r.instance_id.as_deref().map(id).transpose()?,
                instance_name: r.instance_name,
                instance_number: e.instance_number,
                created_at: r.created_at,
                size_bytes: r.size_bytes.max(0) as u64,
                job: r.job,
                vcpus: r.vcpus,
                memory_mb: r.memory_mb,
                disk_gb: r.disk_gb,
                store: r.store,
                node: e.node_id,
            })
        })
        .collect()
}

/// Configuración de una VM en JSON: lo que hace falta para crear otra igual desde una copia
/// (docs/fase27-plan.md, D1). Imágenes y redes, por nombre.
const CONFIG_SQL: &str = "SELECT json_object(
    'firmware', i.firmware, 'cloud_user', i.cloud_user, 'ssh_keys', i.ssh_keys, 'notes', i.notes,
    'tags', i.tags, 'autostart', i.autostart, 'start_order', i.start_order, 'disk_bus', i.disk_bus,
    'nic_model', i.nic_model, 'firewall', i.firewall, 'cpu', i.cpu, 'tpm', i.tpm,
    'secure_boot', i.secure_boot, 'guest_agent', i.guest_agent, 'image', img.name,
    'display', i.display, 'balloon', i.balloon, 'cpu_limit', i.cpu_limit,
    'rtc_local', i.rtc_local, 'boot_order', i.boot_order,
    'start_delay', i.start_delay, 'shutdown_timeout', i.shutdown_timeout,
    'cdroms', json_array(c0.name, c1.name),
    'nics', json((SELECT json_group_array(json_array(net.name, n.slot, n.model, json(iif(n.fixed_pci, 'true', 'false'))))
                  FROM nics n JOIN networks net ON net.id = n.network_id WHERE n.instance_id = i.id)),
    'disk_options', json((SELECT options FROM volumes WHERE instance_id = i.id AND slot = 0)),
    'nic_options', json((SELECT json_group_array(json_array(slot, json(iif(link_down, 'true', 'false')), rate_mbit))
                  FROM nics WHERE instance_id = i.id)),
    'container', json(i.container),
    'fixed_disks', json((SELECT json_group_array(slot) FROM volumes WHERE instance_id = i.id AND fixed_pci = 1)))
  FROM instances i JOIN images img ON img.id = i.image_id
    LEFT JOIN images c0 ON c0.id = i.cdrom0_image_id
    LEFT JOIN images c1 ON c1.id = i.cdrom1_image_id
  WHERE i.id = ?";

/// La parte de la configuración que no se copia tal cual a la fila de la VM nueva.
#[derive(Deserialize)]
struct VmConfig {
    image: String,
    cdroms: [Option<String>; 2],
    /// Red, hueco, modelo y si va en el bus raíz.
    nics: Vec<(String, i64, String, bool)>,
    /// Las del disco del sistema; las copias anteriores a la v0.47.2 no las llevan.
    #[serde(default)]
    disk_options: DiskOptions,
    /// Hueco, cable desconectado y límite; las copias anteriores a la v0.47.1 no lo llevan.
    #[serde(default)]
    nic_options: Vec<(i64, bool, Option<u32>)>,
    /// Discos de datos en el bus raíz.
    fixed_disks: Vec<u8>,
}

#[derive(sqlx::FromRow)]
struct BackupRow {
    instance_id: Option<String>,
    instance_name: String,
    vcpus: i64,
    memory_mb: i64,
    file: String,
    disk_gb: i64,
    /// JSON (`Vec<DataDiskView>`).
    data_disks: String,
    /// Almacén donde está el fichero (`local`, un NFS o un S3).
    store: String,
    /// Nodo que la hizo.
    node_id: String,
    /// Solo la tiene ese nodo: está en `local` o en un disco suyo.
    one_node: bool,
    protected: bool,
    /// JSON de `CONFIG_SQL`; `None` en las copias anteriores a la v0.27.
    config: Option<String>,
}

impl BackupRow {
    /// Nodo que tiene el fichero; a los demás almacenes llegan todos, así que basta el local.
    fn home(&self) -> &str {
        if self.one_node { &self.node_id } else { LOCAL }
    }

    fn instance_id(&self) -> Result<Option<Uuid>, ApiError> {
        self.instance_id
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|e| ApiError::Internal(e.to_string()))
    }
}

async fn fetch_backup(s: &AppState, id: Uuid) -> Result<BackupRow, ApiError> {
    sqlx::query_as(
        "SELECT instance_id, instance_name, vcpus, memory_mb, file, disk_gb, data_disks, store, node_id, config, protected,
                store = 'local' OR store IN (SELECT name FROM backup_stores WHERE node_id IS NOT NULL) AS one_node
         FROM backups WHERE id = ?",
    )
    .bind(id.to_string())
    .fetch_optional(&s.pool)
    .await?
    .ok_or_else(|| ApiError::NotFound(format!("no existe la copia {id}")))
}

/// El nodo `id` del clúster, o 404.
pub(crate) fn node_by_id(s: &AppState, id: &str) -> Result<Arc<dyn NodeApi>, ApiError> {
    let node = s.nodes.read().unwrap().get(id).cloned();
    node.ok_or_else(|| ApiError::NotFound(format!("no existe el nodo {id}")))
}

/// Copias seguidas de una tarea incremental antes de volver a hacer una completa, como mucho.
const MAX_CHAIN: i64 = 30;

/// Última copia de la VM hecha por la tarea (id y fichero), si la siguiente puede partir de ella:
/// no está dañada y su cadena no llega a `MAX_CHAIN` copias ni a las seguidas que guarda la tarea.
async fn chain_base(
    s: &AppState,
    vm: &str,
    job: &BackupJob,
) -> Result<Option<(String, String)>, sqlx::Error> {
    let last: Option<(String, String, bool)> = sqlx::query_as(
        "SELECT id, file, verify_error IS NOT NULL FROM backups WHERE instance_id = ? AND job_id = ?
         ORDER BY created_at DESC, rowid DESC LIMIT 1",
    )
    .bind(vm)
    .bind(job.id.to_string())
    .fetch_optional(&s.pool)
    .await?;
    let Some((id, file, false)) = last else {
        return Ok(None);
    };
    let len: i64 = sqlx::query_scalar(
        "WITH RECURSIVE chain (base_id) AS (
             SELECT base_id FROM backups WHERE id = ?
             UNION ALL SELECT b.base_id FROM backups b JOIN chain c ON b.id = c.base_id)
         SELECT count(*) FROM chain",
    )
    .bind(&id)
    .fetch_one(&s.pool)
    .await?;
    let recent = i64::from(job.keep_last + job.keep_daily);
    Ok((len < recent.min(MAX_CHAIN)).then_some((id, file)))
}

/// 409 si el almacén está en un disco de un nodo que no es el de la VM.
async fn check_reachable(s: &AppState, vm: Uuid, store: &str) -> Result<(), ApiError> {
    let Some(home) = disk_node(s, store).await? else {
        return Ok(());
    };
    let node: Option<String> = sqlx::query_scalar("SELECT node_id FROM instances WHERE id = ?")
        .bind(vm.to_string())
        .fetch_one(&s.pool)
        .await?;
    if node.as_deref().unwrap_or(LOCAL) == home {
        return Ok(());
    }
    Err(ApiError::Conflict(format!(
        "el almacén {store} está en un disco del nodo {}, y la VM está en otro",
        s.node_name(&home).await
    )))
}

/// Copia de los discos de la VM, sus variables UEFI y su TPM, guardada en la tabla `backups`. La
/// usan la API y las tareas programadas (`job`).
pub async fn do_backup(
    s: &AppState,
    id: Uuid,
    req: &BackupNowRequest,
    job: Option<&BackupJob>,
    user_id: Option<&str>,
    progress: mpsc::Sender<Progress>,
) -> anyhow::Result<()> {
    let store = req.store.as_deref().unwrap_or(LOCAL);
    if let Err(ApiError::Conflict(e)) = check_enabled(s, store).await {
        anyhow::bail!(e);
    }
    let sid = id.to_string();
    // La VM queda bloqueada durante la copia: ni apagarla, ni instantáneas, ni
    // cambios de disco a medias; las demás acciones esperan a que acabe. Tampoco se borra la copia
    // de la que parte esta (`delete_backup`) hasta que queda apuntada.
    // Antes de leer nada: si espera a otra operación, esta puede cambiar el tamaño de los discos.
    let _guard = s.locks.lock(id).await;
    let inst = sqlx::query!(
        r#"SELECT name AS "name!", vcpus AS "vcpus!", memory_mb AS "memory_mb!", disk_gb AS "disk_gb!"
           FROM instances WHERE id = ?"#,
        sid
    )
    .fetch_one(&s.pool)
    .await?;
    let created = now();
    let file = format!(
        "{}-{}-{}.qcow2",
        // El agente no admite nombres de fichero de más de 64 caracteres, con `.diskN` incluido.
        inst.name.chars().take(28).collect::<String>(),
        local_time(created).2,
        &Uuid::new_v4().simple().to_string()[..6]
    );
    if let Err(ApiError::Conflict(e)) = check_reachable(s, id, store).await {
        anyhow::bail!(e);
    }
    let node = s.node_of(id).await.map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let disks = data_disks(s, Some(&sid))
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?
        .remove(&sid)
        .unwrap_or_default();
    let (disks, skipped): (Vec<_>, Vec<_>) = disks.into_iter().partition(|d| d.options.backup);
    let skip: Vec<u8> = skipped.iter().map(|d| d.slot).collect();
    let config: String = sqlx::query_scalar(CONFIG_SQL)
        .bind(&sid)
        .fetch_one(&s.pool)
        .await?;
    let (mut chain, mut base_id) = (None, None);
    if let Some(job) = job.filter(|j| j.incremental) {
        let mut c = BackupChain {
            job: job.id,
            base: None,
        };
        if let Some((id_, base)) = chain_base(s, &sid, job).await? {
            c.base = Some(base);
            if node.has_backup_base(id, store, &c).await? {
                base_id = Some(id_);
            } else {
                c.base = None;
            }
        }
        chain = Some(c);
    }
    let limit = options::limit(&s.pool, Copies::Backup, job.and_then(|j| j.limit_mib)).await?;
    let r = node
        .backup(id, store, &file, chain.as_ref(), &skip, limit, progress)
        .await;
    history::record_as(
        s,
        id,
        user_id,
        "backup",
        r.as_ref().err().map(|e| format!("{e:#}")),
    )
    .await;
    let size = r?;
    let (bid, project, job) = (
        Uuid::new_v4().to_string(),
        DEFAULT_PROJECT_ID.to_string(),
        job.map(|j| j.id.to_string()),
    );
    let size = i64::try_from(size).unwrap_or(i64::MAX);
    // Las dos a la vez: sin su `base_id`, se podría borrar la copia de la que parte.
    let mut tx = s.pool.begin().await?;
    sqlx::query!(
        "INSERT INTO backups (id, project_id, instance_id, instance_name, job_id, created_at, size_bytes, file, vcpus, memory_mb, disk_gb)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        bid, project, sid, inst.name, job, created, size, file, inst.vcpus, inst.memory_mb, inst.disk_gb
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE backups SET store = ?1, data_disks = ?2, config = ?3, base_id = ?4, notes = ?5, protected = ?6,
           node_id = COALESCE((SELECT node_id FROM instances WHERE id = ?7), 'local'),
           instance_number = (SELECT number FROM instances WHERE id = ?7)
         WHERE id = ?8",
    )
    .bind(store)
    .bind(serde_json::to_string(&disks)?)
    .bind(config)
    .bind(base_id)
    .bind(&req.notes)
    .bind(req.protected)
    .bind(&sid)
    .bind(&bid)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Tras restaurar: la VM ya no tiene instantáneas, sus discos vuelven a su tamaño de entonces y
/// los de datos que se habían quitado vuelven a existir.
async fn restored(
    s: &AppState,
    vm: &str,
    disk_gb: i64,
    data: &[DataDiskView],
) -> anyhow::Result<()> {
    let mut tx = s.pool.begin().await?;
    sqlx::query!("DELETE FROM instance_snapshots WHERE instance_id = ?", vm)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("UPDATE instances SET disk_gb = ? WHERE id = ?", disk_gb, vm)
        .execute(&mut *tx)
        .await?;
    let system = (0, disk_gb, "{}".to_owned());
    let mut disks = vec![system];
    for d in data {
        let options = serde_json::to_string(&d.options)?;
        disks.push((d.slot, i64::from(d.size_gb), options));
    }
    for (slot, size_gb, options) in disks {
        sqlx::query(
            "INSERT INTO volumes (id, project_id, instance_id, path, size_bytes, slot, options)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (instance_id, slot) DO UPDATE SET size_bytes = excluded.size_bytes",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(DEFAULT_PROJECT_ID.to_string())
        .bind(vm)
        .bind(format!("instances/{vm}/disk{slot}.qcow2"))
        .bind(size_gb << 30)
        .bind(slot)
        .bind(options)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// ¿Parten otras copias de esta?
async fn is_base(s: &AppState, id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM backups WHERE base_id = ?)")
        .bind(id.to_string())
        .fetch_one(&s.pool)
        .await
}

/// Borra ficheros y fila.
async fn remove_backup(s: &AppState, id: Uuid, b: &BackupRow) -> Result<(), ApiError> {
    node_by_id(s, b.home())?
        .delete_backup(&b.store, &b.file)
        .await?;
    let sid = id.to_string();
    sqlx::query!("DELETE FROM backups WHERE id = ?", sid)
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// Día, semana (de lunes a domingo) y mes de `ts` en la hora local del servidor, contados desde 1970.
fn periods(ts: i64) -> [i64; 3] {
    let mut tm = local_tm(ts);
    let month = i64::from(tm.tm_year) * 12 + i64::from(tm.tm_mon);
    // La fecha local leída como UTC: así los días cambian a medianoche de aquí.
    // SAFETY: timegm solo lee y normaliza `tm`.
    let day = unsafe { libc::timegm(&mut tm) }.div_euclid(86400);
    // El 1 de enero de 1970 fue jueves.
    [day, (day + 3).div_euclid(7), month]
}

/// Cuáles de estas copias, de la más nueva a la más vieja, se quedan: las `last` primeras y, por
/// cada periodo (días, semanas, meses), la más nueva de cada uno que no tenga ya otra guardada.
fn kept(times: &[i64], last: u32, by_period: [u32; 3]) -> Vec<bool> {
    let ids: Vec<[i64; 3]> = times.iter().map(|t| periods(*t)).collect();
    let mut keep: Vec<bool> = (0..times.len()).map(|i| i < last as usize).collect();
    for (p, max) in by_period.into_iter().enumerate() {
        let mut seen: HashSet<i64> = (0..ids.len())
            .filter(|i| keep[*i])
            .map(|i| ids[i][p])
            .collect();
        let mut left = max;
        for i in 0..ids.len() {
            if left > 0 && !keep[i] && seen.insert(ids[i][p]) {
                keep[i] = true;
                left -= 1;
            }
        }
    }
    keep
}

/// Borra las copias de la VM hechas por la tarea que sobran (`kept`), menos las que hacen falta
/// para restaurar otras. Las protegidas se quedan y no cuentan.
async fn prune(s: &AppState, instance: Uuid, job: &BackupJob) -> Result<(), ApiError> {
    let all: Vec<(String, i64)> = sqlx::query_as(
        "SELECT id, created_at FROM backups WHERE instance_id = ? AND job_id = ? AND protected = 0
         ORDER BY created_at DESC, rowid DESC",
    )
    .bind(instance.to_string())
    .bind(job.id.to_string())
    .fetch_all(&s.pool)
    .await?;
    let times: Vec<i64> = all.iter().map(|b| b.1).collect();
    let by_period = [job.keep_daily, job.keep_weekly, job.keep_monthly];
    let keep = kept(&times, job.keep_last, by_period);
    for (id, _) in all
        .into_iter()
        .zip(keep)
        .filter_map(|(b, k)| (!k).then_some(b))
    {
        let id = Uuid::parse_str(&id).map_err(|e| ApiError::Internal(e.to_string()))?;
        // De la más nueva a la más vieja: cuando le toca a una, ya no están las que sobran y
        // partían de ella.
        let b = fetch_backup(s, id).await?;
        // Pudo protegerse mientras se borraban las demás.
        if !b.protected && !is_base(s, id).await? {
            remove_backup(s, id, &b).await?;
        }
    }
    Ok(())
}

fn accepted(id: Uuid) -> (StatusCode, Json<TaskRef>) {
    (
        StatusCode::ACCEPTED,
        Json(TaskRef {
            task_id: id.to_string(),
        }),
    )
}

#[utoipa::path(get, path = "/api/backups", params(BackupFilter), responses(
    (status = 200, body = Vec<BackupView>, description = "De la más reciente a la más antigua"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la VM del filtro"),
))]
async fn list_backups(
    State(s): State<AppState>,
    u: AuthUser,
    Query(f): Query<BackupFilter>,
) -> Result<Json<Vec<BackupView>>, ApiError> {
    let only = match f.instance {
        Some(k) => Some(resolve_as(&s, &u, &k, Priv::VmAudit).await?.to_string()),
        None => None,
    };
    let mut all = fetch_backups(&s, only).await?;
    // Sin Datastore.Audit, solo las copias de las VMs que puede ver.
    if !u.can(Priv::DatastoreAudit, None) {
        all.retain(|b| {
            b.instance_id
                .is_some_and(|id| u.can(Priv::VmAudit, Some(&id.to_string())))
        });
    }
    Ok(Json(all))
}

#[derive(Default, Deserialize, ToSchema)]
pub struct BackupNowRequest {
    /// Almacén de destino; sin él, `local`.
    store: Option<String>,
    #[serde(default)]
    notes: String,
    /// Que no se pueda borrar; pide Datastore.Allocate.
    #[serde(default)]
    protected: bool,
}

const MAX_NOTES: usize = 1000;

fn check_notes(notes: &str) -> Result<(), ApiError> {
    if notes.chars().count() <= MAX_NOTES {
        return Ok(());
    }
    Err(ApiError::Validation(vec![FieldError {
        field: "notes",
        message: format!("como mucho {MAX_NOTES} caracteres"),
    }]))
}

/// 404 si el almacén no es `local` ni está en `backup_stores`.
pub(crate) async fn check_store(s: &AppState, store: &str) -> Result<(), ApiError> {
    let known: bool = store == LOCAL
        || sqlx::query_scalar("SELECT count(*) > 0 FROM backup_stores WHERE name = ?")
            .bind(store)
            .fetch_one(&s.pool)
            .await?;
    if known {
        Ok(())
    } else {
        Err(ApiError::NotFound(format!("almacén {store} no encontrado")))
    }
}

#[utoipa::path(post, path = "/api/instances/{id}/backup", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = Option<BackupNowRequest>, responses(
    (status = 202, body = TaskRef, description = "Tarea `backup`: con la VM encendida, sin pararla"),
    (status = 400, description = "Notas demasiado largas"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta VM.Backup, o Datastore.Allocate para protegerla"),
    (status = 404, description = "No existe la VM o el almacén"),
    (status = 409, description = "El almacén está desactivado, o en un disco de otro nodo"),
))]
async fn backup_now(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    body: Option<Json<BackupNowRequest>>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    let id = resolve_any(&s, &u, &key, Priv::VmBackup).await?;
    let req = body.map(|Json(b)| b).unwrap_or_default();
    check_notes(&req.notes)?;
    if req.protected {
        u.require(Priv::DatastoreAllocate, None)?;
    }
    let store = req.store.as_deref().unwrap_or(LOCAL);
    check_store(&s, store).await?;
    check_enabled(&s, store).await?;
    check_reachable(&s, id, store).await?;
    let (state, user, sid) = (s.clone(), u.user_id.clone(), id.to_string());
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "backup",
        Some(&sid),
        move |progress| {
            Box::pin(async move { do_backup(&state, id, &req, None, Some(&user), progress).await })
        },
    )
    .await?;
    Ok(accepted(task))
}

/// Que pueda ver la copia y usarla: con VM.Backup en su VM o con Datastore.Allocate.
fn require_use(u: &AuthUser, id: Uuid, b: &BackupRow) -> Result<(), ApiError> {
    let on_vm = |p: Priv| {
        b.instance_id
            .as_deref()
            .is_some_and(|vm| u.can(p, Some(vm)))
    };
    if !u.can(Priv::DatastoreAudit, None) && !on_vm(Priv::VmAudit) {
        return Err(ApiError::NotFound(format!("no existe la copia {id}")));
    }
    if !on_vm(Priv::VmBackup) {
        u.require(Priv::DatastoreAllocate, None)?;
    }
    Ok(())
}

/// Lo que no se manda no cambia.
#[derive(Deserialize, ToSchema)]
struct BackupPatch {
    notes: Option<String>,
    /// Pide Datastore.Allocate, como borrarla.
    protected: Option<bool>,
}

#[utoipa::path(patch, path = "/api/backups/{id}", params(("id" = Uuid, Path, description = "Copia")),
    request_body = BackupPatch, responses(
    (status = 204, description = "Cambiada"),
    (status = 400, description = "Notas demasiado largas"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta VM.Backup en su VM, o Datastore.Allocate para cambiar la protección"),
    (status = 404, description = "No existe"),
))]
async fn update_backup(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<BackupPatch>,
) -> Result<StatusCode, ApiError> {
    require_use(&u, id, &fetch_backup(&s, id).await?)?;
    if req.protected.is_some() {
        u.require(Priv::DatastoreAllocate, None)?;
    }
    check_notes(req.notes.as_deref().unwrap_or_default())?;
    sqlx::query(
        "UPDATE backups SET notes = COALESCE(?, notes), protected = COALESCE(?, protected) WHERE id = ?",
    )
    .bind(req.notes)
    .bind(req.protected)
    .bind(id.to_string())
    .execute(&s.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/backups/{id}", params(("id" = Uuid, Path, description = "Copia")), responses(
    (status = 204, description = "Borrada"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Está protegida, otras copias incrementales parten de ella, o la VM está ocupada (puede ser su copia siguiente)"),
))]
async fn delete_backup(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    let b = fetch_backup(&s, id).await?;
    if b.protected {
        return Err(ApiError::Conflict(
            "la copia está protegida: quítale antes la protección".into(),
        ));
    }
    let incremental: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM backups b JOIN backup_jobs j ON j.id = b.job_id
                        WHERE b.id = ? AND j.incremental = 1)",
    )
    .bind(id.to_string())
    .fetch_one(&s.pool)
    .await?;
    // Podría estar en marcha una copia que parte de esta.
    let _guard = match b.instance_id()?.filter(|_| incremental) {
        Some(vm) => Some(s.locks.try_lock(vm).ok_or_else(|| {
            ApiError::Conflict("la VM tiene otra operación en curso: espera a que acabe".into())
        })?),
        None => None,
    };
    if is_base(&s, id).await? {
        return Err(ApiError::Conflict(
            "otras copias incrementales parten de esta: borra antes las posteriores".into(),
        ));
    }
    remove_backup(&s, id, &b).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Comprueba la copia y todas de las que parte, de la más antigua a la más nueva, y apunta el
/// resultado de cada una. Una dañada también estropea las que parten de ella.
async fn verify_chain(
    s: &AppState,
    id: Uuid,
    progress: mpsc::Sender<Progress>,
) -> anyhow::Result<()> {
    let chain: Vec<String> = sqlx::query_scalar(
        "WITH RECURSIVE chain (id, base_id, n) AS (
             SELECT id, base_id, 0 FROM backups WHERE id = ?
             UNION ALL SELECT b.id, b.base_id, n + 1 FROM backups b JOIN chain c ON b.id = c.base_id)
         SELECT id FROM chain ORDER BY n DESC",
    )
    .bind(id.to_string())
    .fetch_all(&s.pool)
    .await?;
    for (i, id) in chain.iter().enumerate() {
        let b = fetch_backup(s, Uuid::parse_str(id)?)
            .await
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        if chain.len() > 1 {
            let log = format!("copia {} de {}: {}", i + 1, chain.len(), b.file);
            let _ = progress.send(Progress::Log(log)).await;
        }
        verify_one(s, id, &b, progress.clone()).await?;
    }
    Ok(())
}

/// Comprueba solo los ficheros de esta copia y apunta el resultado; si está dañada, también en las
/// que parten de ella.
async fn verify_one(
    s: &AppState,
    id: &str,
    b: &BackupRow,
    progress: mpsc::Sender<Progress>,
) -> anyhow::Result<()> {
    let api = |e: ApiError| anyhow::anyhow!("{e:?}");
    let slots: Vec<u8> = parse_disks(&b.data_disks)
        .map_err(api)?
        .iter()
        .map(|d| d.slot)
        .collect();
    let r = node_by_id(s, b.home())
        .map_err(api)?
        .verify_backup(&b.store, &b.file, &slots, progress)
        .await;
    let Err(e) = r else {
        sqlx::query("UPDATE backups SET verified_at = ?, verify_error = NULL WHERE id = ?")
            .bind(now())
            .bind(id)
            .execute(&s.pool)
            .await?;
        return Ok(());
    };
    // Con otro error no se ha podido comprobar: se queda el resultado anterior.
    if let Some(ImageError::BadDisk(why)) = e.downcast_ref() {
        sqlx::query(
            "WITH RECURSIVE broken (id) AS (
                 SELECT ? UNION ALL SELECT b.id FROM backups b JOIN broken ON b.base_id = broken.id)
             UPDATE backups SET verified_at = ?, verify_error = ? WHERE id IN broken",
        )
        .bind(id)
        .bind(now())
        .bind(why)
        .execute(&s.pool)
        .await?;
        return Err(e.context("la copia está dañada"));
    }
    Err(e.context("no se pudo comprobar la copia"))
}

/// Segundos tras los que una tarea vuelve a comprobar una copia. Menos de una semana, para que una
/// tarea semanal que hoy empieza algo antes no lo deje para la siguiente.
const VERIFY_EVERY: i64 = 6 * 24 * 3600;

/// Comprueba las copias de la tarea que no lo están o lo están hace `VERIFY_EVERY`, de la más
/// antigua a la más nueva. Devuelve cuántas fallaron.
async fn verify_due(
    s: &AppState,
    job: Uuid,
    progress: &mpsc::Sender<Progress>,
) -> Result<usize, ApiError> {
    let due: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM backups WHERE job_id = ? AND (verified_at IS NULL OR verified_at <= ?)
         ORDER BY created_at, rowid",
    )
    .bind(job.to_string())
    .bind(now() - VERIFY_EVERY)
    .fetch_all(&s.pool)
    .await?;
    let mut failed = 0;
    for (i, id) in due.iter().enumerate() {
        // Puede haberse borrado mientras tanto, o estar ya marcada porque parte de una dañada.
        let skip: bool = sqlx::query_scalar(
            "SELECT NOT EXISTS (SELECT 1 FROM backups b LEFT JOIN backups base ON base.id = b.base_id
                                WHERE b.id = ? AND base.verify_error IS NULL)",
        )
        .bind(id)
        .fetch_one(&s.pool)
        .await?;
        if !skip {
            let uuid = Uuid::parse_str(id).map_err(|e| ApiError::Internal(e.to_string()))?;
            let b = fetch_backup(s, uuid).await?;
            // El avance de cada copia no se mezcla con el del conjunto.
            let (tx, mut rx) = mpsc::channel(16);
            tokio::spawn(async move { while rx.recv().await.is_some() {} });
            let line = match verify_one(s, id, &b, tx).await {
                Ok(()) => format!("{}: comprobada", b.file),
                Err(e) => {
                    failed += 1;
                    format!("{}: {e:#}", b.file)
                }
            };
            let _ = progress.send(Progress::Log(line)).await;
        }
        let pct = (50 + (i + 1) * 50 / due.len()) as u8;
        let _ = progress.send(Progress::Percent(pct)).await;
    }
    Ok(failed)
}

#[utoipa::path(post, path = "/api/backups/{id}/verify", params(("id" = Uuid, Path, description = "Copia")), responses(
    (status = 202, body = TaskRef, description = "Tarea `backup_verify`: lee la copia y las que hagan falta para restaurarla y falla si alguna está dañada; el resultado queda en `verified_at` y `verify_error`"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la copia"),
))]
async fn verify_backup(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    let b = fetch_backup(&s, id).await?;
    require_use(&u, id, &b)?;
    let state = s.clone();
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "backup_verify",
        Some(b.instance_id.as_deref().unwrap_or(&b.instance_name)),
        move |progress| Box::pin(async move { verify_chain(&state, id, progress).await }),
    )
    .await?;
    Ok(accepted(task))
}

#[utoipa::path(post, path = "/api/backups/{id}/restore", params(("id" = Uuid, Path, description = "Copia")), responses(
    (status = 202, body = TaskRef, description = "Tarea `restore`: vuelven los discos que lleva la copia, también los de datos que se quitaron; los demás de la VM no cambian. También las variables UEFI y el TPM, si la copia los lleva"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la copia"),
    (status = 409, description = "La VM ya no existe, no está apagada, está en otro nodo que la copia local o se pasaría la cuota de disco"),
))]
async fn restore_backup(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    let b = fetch_backup(&s, id).await?;
    let vm = b.instance_id()?.ok_or_else(|| {
        ApiError::Conflict("la VM de esta copia ya no existe: restáurala como VM nueva".into())
    })?;
    let svm = vm.to_string();
    if !u.can(Priv::VmAudit, Some(&svm)) {
        return Err(ApiError::NotFound("copia no encontrada".into()));
    }
    u.require(Priv::VmBackup, Some(&svm))?;
    let guard = super::instances::lock_for_task(&s, vm).await?;
    let (vm_node, disk_gb): (Option<String>, i64) =
        sqlx::query_as("SELECT node_id, disk_gb FROM instances WHERE id = ?")
            .bind(&svm)
            .fetch_optional(&s.pool)
            .await?
            .ok_or_else(|| ApiError::NotFound(format!("no existe la VM {vm}")))?;
    if b.one_node && vm_node.as_deref().unwrap_or(LOCAL) != b.node_id {
        return Err(ApiError::Conflict(format!(
            "esta copia solo está en el nodo {} y la VM ya no está en él",
            s.node_name(&b.node_id).await
        )));
    }
    super::instances::ensure_no_clones(&s, vm).await?;
    let node = s.node_of(vm).await?;
    if node.observe(vm).await? != ObservedState::Stopped {
        return Err(ApiError::Conflict(
            "apaga la VM antes de restaurar una copia".into(),
        ));
    }
    let (state, user, sid) = (s.clone(), u.user_id.clone(), vm.to_string());
    let disks = parse_disks(&b.data_disks)?;
    let current = data_disks(&s, Some(&sid)).await?.remove(&sid);
    let current = current.unwrap_or_default();
    // Un disco que se quitó, o que ahora es más pequeño, vuelve a contar para la cuota; también el
    // del sistema, si antes se restauró una copia más antigua.
    let grows = |d: &DataDiskView| {
        let now = current.iter().find(|c| c.slot == d.slot);
        u64::from(d.size_gb.saturating_sub(now.map_or(0, |c| c.size_gb)))
    };
    let add = quota::Usage {
        disk_gb: disks.iter().map(grows).sum::<u64>() + (b.disk_gb - disk_gb).max(0) as u64,
        ..Default::default()
    };
    quota::check(&s, add).await?;
    let target = sid.clone();
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "restore",
        Some(&target),
        move |progress| {
            Box::pin(async move {
                // Mientras se restaura, nadie enciende la VM.
                let _guard = guard;
                let r = async {
                    let slots: Vec<u8> = disks.iter().map(|d| d.slot).collect();
                    let limit = options::limit(&state.pool, Copies::Restore, None).await?;
                    node.restore_backup(vm, &b.store, &b.file, &slots, limit, progress)
                        .await?;
                    restored(&state, &sid, b.disk_gb, &disks).await
                }
                .await;
                let err = r.as_ref().err().map(|e| format!("{e:#}"));
                history::record_as(&state, vm, Some(&user), "restore", err).await;
                r
            })
        },
    )
    .await?;
    Ok(accepted(task))
}

#[derive(Deserialize, ToSchema)]
struct BackupToVmRequest {
    /// Nombre de la VM nueva.
    name: String,
    /// Nodo donde crearla; sin él, el que tiene la copia (`local` si está en un almacén NFS). Otro
    /// nodo solo si la copia está en un NFS.
    node: Option<String>,
    /// Almacén de sus discos: `local` (por defecto), un NFS o un pool de volúmenes finos del nodo.
    store: Option<String>,
}

#[utoipa::path(post, path = "/api/backups/{id}/instance", params(("id" = Uuid, Path, description = "Copia")),
    request_body = BackupToVmRequest, responses(
    (status = 202, body = TaskRef, description = "Tarea `backup_to_vm`: una VM nueva, apagada, con los discos, las variables UEFI y el TPM de la copia y la configuración de entonces; MAC e IP nuevas"),
    (status = 400, description = "Nombre no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la copia, el nodo o el almacén"),
    (status = 409, description = "Nombre en uso, sin IPs libres, cuota superada, al nodo le falta la imagen de la VM, la copia es del almacén local de otro nodo, o es anterior a la v0.27 y su VM ya no existe"),
))]
async fn backup_to_vm(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<BackupToVmRequest>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::VmAllocate, None)?;
    let b = fetch_backup(&s, id).await?;
    let visible = u.can(Priv::DatastoreAudit, None)
        || b.instance_id
            .as_deref()
            .is_some_and(|vm| u.can(Priv::VmAudit, Some(vm)));
    if !visible {
        return Err(ApiError::NotFound(format!("no existe la copia {id}")));
    }
    if !is_hostname(&req.name) {
        return Err(ApiError::Validation(vec![FieldError {
            field: "name",
            message: "nombre no válido: letras, números y guiones".into(),
        }]));
    }
    let node_id = req.node.as_deref().unwrap_or(b.home()).to_owned();
    let node = node_by_id(&s, &node_id)?;
    if b.one_node && node_id != b.node_id {
        return Err(ApiError::Conflict(format!(
            "esta copia solo está en el nodo {}: solo se puede usar en él",
            s.node_name(&b.node_id).await
        )));
    }
    let store = req.store.unwrap_or_else(|| LOCAL.to_owned());
    super::instances::check_disk_store(&s, &node_id, &store).await?;
    // Una copia anterior a la v0.27 no lleva configuración: vale la de la VM, si sigue ahí.
    let config = match b.config {
        Some(c) => Some(c),
        None => {
            sqlx::query_scalar(CONFIG_SQL)
                .bind(&b.instance_id)
                .fetch_optional(&s.pool)
                .await?
        }
    };
    let config = config.ok_or_else(|| {
        ApiError::Conflict(
            "la copia es anterior a la v0.27 y no guarda la configuración de la VM, que ya no existe: conviértela en imagen y crea una VM nueva".into(),
        )
    })?;
    let vm: VmConfig = serde_json::from_str(&config)
        .map_err(|e| ApiError::Internal(format!("configuración de la copia: {e}")))?;
    let on_node = node.list_images().await?;
    let on_node = |name: &str| on_node.iter().any(|i| i.name == name);
    let image_id = async |name: &str| {
        sqlx::query_scalar::<_, String>("SELECT id FROM images WHERE project_id = ? AND name = ?")
            .bind(DEFAULT_PROJECT_ID.to_string())
            .bind(name)
            .fetch_optional(&s.pool)
            .await
    };
    let image = match image_id(&vm.image).await? {
        Some(image) if on_node(&vm.image) => image,
        _ => {
            return Err(ApiError::Conflict(format!(
                "el nodo {} no tiene la imagen {}, de la que salió la VM: vuelve a subirla o cópiala a ese nodo",
                s.node_name(&node_id).await,
                vm.image
            )));
        }
    };
    let mut cdroms = [None, None];
    for (id, name) in cdroms.iter_mut().zip(&vm.cdroms) {
        if let Some(name) = name.as_deref().filter(|n| on_node(n)) {
            *id = image_id(name).await?;
        }
    }
    let disks = parse_disks(&b.data_disks)?;
    let add = quota::Usage {
        vcpus: b.vcpus as u64,
        memory_mb: b.memory_mb as u64,
        disk_gb: b.disk_gb as u64 + disks.iter().map(|d| u64::from(d.size_gb)).sum::<u64>(),
    };
    quota::check(&s, add).await?;

    let (vm_id, project) = (Uuid::new_v4(), DEFAULT_PROJECT_ID.to_string());
    let sid = vm_id.to_string();
    {
        // Como al crear: IPAM lee y luego escribe.
        let _creating = s.locks.lock(Uuid::nil()).await;
        let mut tx = db::begin_write(&s.pool).await?;
        let taken: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM instances WHERE project_id = ? AND name = ?")
                .bind(&project)
                .bind(&req.name)
                .fetch_optional(&mut *tx)
                .await?;
        if taken.is_some() {
            return Err(ApiError::Conflict(format!(
                "ya existe una instancia llamada {}",
                req.name
            )));
        }
        sqlx::query(
            "INSERT INTO instances (id, project_id, name, vcpus, memory_mb, image_id, disk_gb, desired_state, observed_state,
                created_at, cdrom0_image_id, cdrom1_image_id, node_id, store, firmware, cloud_user, ssh_keys, notes, tags,
                autostart, start_order, disk_bus, nic_model, firewall, cpu, tpm, secure_boot, guest_agent,
                display, balloon, cpu_limit, rtc_local, boot_order, start_delay, shutdown_timeout, container)
             SELECT ?, ?, ?, ?, ?, ?, ?, 'stopped', 'stopped', ?, ?, ?, ?, ?, c ->> 'firmware', c ->> 'cloud_user',
                c ->> 'ssh_keys', c ->> 'notes', c ->> 'tags', c ->> 'autostart', c ->> 'start_order', c ->> 'disk_bus',
                c ->> 'nic_model', c ->> 'firewall', c ->> 'cpu', c ->> 'tpm', c ->> 'secure_boot',
                COALESCE(c ->> 'guest_agent', 0), COALESCE(c ->> 'display', 'std'), COALESCE(c ->> 'balloon', 0),
                c ->> 'cpu_limit', COALESCE(c ->> 'rtc_local', 0), COALESCE(c ->> 'boot_order', '[]'),
                COALESCE(c ->> 'start_delay', 0), COALESCE(c ->> 'shutdown_timeout', 30), c ->> 'container'
             FROM (SELECT ? AS c)",
        )
        .bind(&sid)
        .bind(&project)
        .bind(&req.name)
        .bind(b.vcpus)
        .bind(b.memory_mb)
        .bind(image)
        .bind(b.disk_gb)
        .bind(now())
        .bind(&cdroms[0])
        .bind(&cdroms[1])
        .bind(&node_id)
        .bind(&store)
        .bind(&config)
        .execute(&mut *tx)
        .await?;
        super::instances::give_number(&mut tx, &sid, None).await?;
        let system = (0, b.disk_gb, &vm.disk_options);
        let data = disks
            .iter()
            .map(|d| (d.slot, i64::from(d.size_gb), &d.options));
        for (slot, size_gb, options) in std::iter::once(system).chain(data) {
            sqlx::query(
                "INSERT INTO volumes (id, project_id, instance_id, path, size_bytes, slot, fixed_pci, options) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(Uuid::new_v4().to_string())
            .bind(&project)
            .bind(&sid)
            .bind(format!("instances/{sid}/disk{slot}.qcow2"))
            .bind(size_gb << 30)
            .bind(slot)
            .bind(vm.fixed_disks.contains(&slot))
            .bind(serde_json::to_string(options).map_err(|e| ApiError::Internal(e.to_string()))?)
            .execute(&mut *tx)
            .await?;
        }
        for (net, slot, model, fixed_pci) in &vm.nics {
            let exists: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM networks WHERE project_id = ? AND name = ?")
                    .bind(&project)
                    .bind(net)
                    .fetch_optional(&mut *tx)
                    .await?;
            let net = exists.map_or("default", |_| net);
            insert_nic(&mut tx, &sid, net, *slot, model, *fixed_pci).await?;
        }
        for (slot, link_down, rate) in &vm.nic_options {
            sqlx::query(
                "UPDATE nics SET link_down = ?, rate_mbit = ? WHERE instance_id = ? AND slot = ?",
            )
            .bind(link_down)
            .bind(rate)
            .bind(&sid)
            .bind(slot)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
    }

    let (state, target, from) = (s.clone(), sid.clone(), b.instance_name);
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "backup_to_vm",
        Some(&sid),
        move |progress| {
            Box::pin(async move {
                let _guard = state.locks.lock(vm_id).await;
                let r = async {
                    let _ = progress
                        .send(Progress::Log(format!("copia de {from}")))
                        .await;
                    let spec = load_spec(&state, vm_id)
                        .await
                        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
                    node.create_instance(&spec).await?;
                    let slots: Vec<u8> = disks.iter().map(|d| d.slot).collect();
                    let limit = options::limit(&state.pool, Copies::Restore, None).await?;
                    node.restore_backup(vm_id, &b.store, &b.file, &slots, limit, progress)
                        .await
                }
                .await;
                if r.is_err() {
                    // Nada de lo creado debe quedar a medias.
                    let _ = node.delete_instance(vm_id).await;
                    sqlx::query("DELETE FROM instances WHERE id = ?")
                        .bind(&target)
                        .execute(&state.pool)
                        .await?;
                }
                sync_dhcp_logged(&state).await;
                r
            })
        },
    )
    .await?;
    history::record(&s, vm_id, Some(&u), "backup_to_vm", &Ok::<(), ApiError>(())).await;
    Ok(accepted(task))
}

#[derive(Deserialize, ToSchema)]
struct ToImageRequest {
    /// Nombre de la imagen qcow2 resultante.
    name: String,
    /// Qué disco de la copia: 0 (por defecto) es el del sistema; los demás, sus `data_disks`.
    #[serde(default)]
    disk: u8,
    /// Nodo donde crear la imagen; sin él, `local`. Otro nodo solo si la copia está en un
    /// almacén NFS (lo montan todos): así se recupera una VM en otro nodo.
    node: Option<String>,
}

#[utoipa::path(post, path = "/api/backups/{id}/image", params(("id" = Uuid, Path, description = "Copia")),
    request_body = ToImageRequest, responses(
    (status = 202, body = TaskRef, description = "Tarea `backup_to_image`"),
    (status = 400, description = "Nombre no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la copia, el nodo o ese disco en la copia"),
    (status = 409, description = "Ya hay una imagen con ese nombre, o la copia es del almacén local y se pide otro nodo"),
))]
async fn backup_to_image(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<ToImageRequest>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    if !is_image_name(&req.name) || is_iso_name(&req.name) || is_container_image(&req.name) {
        return Err(ApiError::Validation(vec![FieldError {
            field: "name",
            message: "letras, números, . _ - y que no acabe en .iso ni en .ct".into(),
        }]));
    }
    let b = fetch_backup(&s, id).await?;
    let of_container: Option<String> = sqlx::query_scalar("SELECT ? ->> 'container'")
        .bind(&b.config)
        .fetch_one(&s.pool)
        .await?;
    if of_container.is_some() {
        return Err(ApiError::Conflict(
            "es la copia de un contenedor: restáurala como contenedor nuevo".into(),
        ));
    }
    let project = DEFAULT_PROJECT_ID.to_string();
    let taken = sqlx::query_scalar!(
        "SELECT count(*) FROM images WHERE project_id = ? AND name = ?",
        project,
        req.name
    )
    .fetch_one(&s.pool)
    .await?;
    if taken > 0 {
        return Err(ApiError::Conflict(format!(
            "ya hay una imagen llamada {}",
            req.name
        )));
    }
    let in_backup = |slot| parse_disks(&b.data_disks).map(|d| d.iter().any(|d| d.slot == slot));
    if req.disk != 0 && !in_backup(req.disk)? {
        return Err(ApiError::NotFound(format!(
            "la copia no lleva el disco {}",
            req.disk
        )));
    }
    let file = backup_disk_file(&b.file, req.disk);
    let node_id = req.node.as_deref().unwrap_or(b.home());
    let node = node_by_id(&s, node_id)?;
    if b.one_node && node_id != b.node_id {
        return Err(ApiError::Conflict(format!(
            "esta copia solo está en el nodo {}: solo se puede usar en él",
            s.node_name(&b.node_id).await
        )));
    }
    let state = s.clone();
    let name = req.name.clone();
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "backup_to_image",
        Some(&req.name),
        move |progress| {
            Box::pin(async move {
                let limit = options::limit(&state.pool, Copies::Restore, None).await?;
                node.backup_to_image(&b.store, &file, &name, limit, progress)
                    .await?;
                reconcile::sync_images(&state)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e:?}"))
            })
        },
    )
    .await?;
    Ok(accepted(task))
}

// ---------------------------------------------------------------------- tareas programadas

fn days_mask(days: &[u8]) -> i64 {
    days.iter().fold(0, |m, d| m | (1 << d))
}

fn mask_days(mask: i64) -> Vec<u8> {
    (0..7).filter(|d| mask & (1 << d) != 0).collect()
}

async fn validate_job(s: &AppState, req: &BackupJobRequest) -> Result<(), ApiError> {
    let mut errs = vec![];
    let mut bad = |field: &'static str, message: &str| {
        errs.push(FieldError {
            field,
            message: message.into(),
        })
    };
    if req.name.trim().is_empty() || req.name.chars().count() > 64 {
        bad("name", "de 1 a 64 caracteres");
    }
    if req.days.is_empty() || req.days.iter().any(|d| *d > 6) {
        bad("days", "elige al menos un día (0 = domingo … 6 = sábado)");
    }
    if parse_time(&req.time).is_none() {
        bad("time", "hora en formato HH:MM");
    }
    if !(1..=365).contains(&req.keep_last) {
        bad("keep_last", "entre 1 y 365 copias");
    }
    for (field, n) in [
        ("keep_daily", req.keep_daily),
        ("keep_weekly", req.keep_weekly),
        ("keep_monthly", req.keep_monthly),
    ] {
        if n > 365 {
            bad(field, "365 como mucho");
        }
    }
    if let Some(e) = options::limit_error("limit_mib", req.limit_mib) {
        bad(e.field, &e.message);
    }
    for vm in &req.instances {
        let sid = vm.to_string();
        let n = sqlx::query_scalar!("SELECT count(*) FROM instances WHERE id = ?", sid)
            .fetch_one(&s.pool)
            .await?;
        if n == 0 {
            bad("instances", &format!("no existe la VM {vm}"));
            break;
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Validation(errs))
    }
}

async fn fetch_jobs(s: &AppState, only: Option<String>) -> Result<Vec<BackupJob>, ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    // Lo que no lee la consulta con macro.
    type Row = (String, bool, bool, u32, u32, u32, Option<u32>);
    let options: Vec<Row> = sqlx::query_as(
        "SELECT id, incremental, verify, keep_daily, keep_weekly, keep_monthly, limit_mib FROM backup_jobs",
    )
    .fetch_all(&s.pool)
    .await?;
    let rows = sqlx::query!(
        r#"SELECT id AS "id!", name AS "name!", days AS "days!", time AS "time!", instances AS "instances!",
                  keep_last AS "keep_last!: u32", enabled AS "enabled!: bool", last_run_at AS "last_run_at?",
                  store AS "store!"
           FROM backup_jobs WHERE project_id = ? AND (? IS NULL OR id = ?) ORDER BY name"#,
        project,
        only,
        only
    )
    .fetch_all(&s.pool)
    .await?;
    let now = now();
    rows.into_iter()
        .map(|r| {
            let next = || next_runs(r.days, parse_time(&r.time)?, now, 1).pop();
            let next_run_at = r.enabled.then(next).flatten();
            let options = options.iter().find(|o| o.0 == r.id);
            Ok(BackupJob {
                incremental: options.is_some_and(|o| o.1),
                verify: options.is_some_and(|o| o.2),
                keep_daily: options.map_or(0, |o| o.3),
                keep_weekly: options.map_or(0, |o| o.4),
                keep_monthly: options.map_or(0, |o| o.5),
                limit_mib: options.and_then(|o| o.6),
                id: Uuid::parse_str(&r.id).map_err(|e| ApiError::Internal(e.to_string()))?,
                name: r.name,
                days: mask_days(r.days),
                time: r.time,
                instances: serde_json::from_str(&r.instances)
                    .map_err(|e| ApiError::Internal(e.to_string()))?,
                keep_last: r.keep_last,
                enabled: r.enabled,
                last_run_at: r.last_run_at,
                next_run_at,
                store: r.store,
            })
        })
        .collect()
}

async fn fetch_job(s: &AppState, id: Uuid) -> Result<BackupJob, ApiError> {
    fetch_jobs(s, Some(id.to_string()))
        .await?
        .pop()
        .ok_or_else(|| ApiError::NotFound(format!("no existe la tarea programada {id}")))
}

fn name_conflict(e: sqlx::Error) -> ApiError {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            ApiError::Conflict("ya hay una tarea programada con ese nombre".into())
        }
        _ => e.into(),
    }
}

#[utoipa::path(get, path = "/api/backup-jobs", responses(
    (status = 200, body = Vec<BackupJob>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_jobs(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<BackupJob>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(fetch_jobs(&s, None).await?))
}

#[derive(Deserialize, IntoParams)]
struct ScheduleQuery {
    /// Días separados por comas, 0 = domingo … 6 = sábado.
    #[param(example = "1,3,5")]
    days: String,
    /// `HH:MM`, hora local del servidor.
    time: String,
    /// Cuántas, de 1 a 100; sin él, 10.
    count: Option<usize>,
}

/// Cuándo se ejecutaría una tarea con ese horario (segundos Unix), sin crearla.
#[utoipa::path(get, path = "/api/backup-schedule", params(ScheduleQuery), responses(
    (status = 200, body = Vec<i64>),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn preview_schedule(
    u: AuthUser,
    Query(q): Query<ScheduleQuery>,
) -> Result<Json<Vec<i64>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let days: Option<Vec<u8>> = q.days.split(',').map(|d| d.parse().ok()).collect();
    let days = days.filter(|d| d.iter().all(|d| *d < 7));
    let count = q.count.unwrap_or(10);
    match (days, parse_time(&q.time)) {
        (Some(days), Some(at)) if (1..=100).contains(&count) => {
            Ok(Json(next_runs(days_mask(&days), at, now(), count)))
        }
        _ => Err(ApiError::Validation(vec![FieldError {
            field: "time",
            message: "días de 0 a 6, hora en formato HH:MM y de 1 a 100 fechas".into(),
        }])),
    }
}

#[utoipa::path(post, path = "/api/backup-jobs", request_body = BackupJobRequest, responses(
    (status = 201, body = BackupJob),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 409, description = "Ya hay una con ese nombre"),
))]
async fn create_job(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<BackupJobRequest>,
) -> Result<(StatusCode, Json<BackupJob>), ApiError> {
    u.require(Priv::SysModify, None)?;
    validate_job(&s, &req).await?;
    check_store(&s, &req.store).await?;
    let id = Uuid::new_v4();
    let (sid, project, t) = (id.to_string(), DEFAULT_PROJECT_ID.to_string(), now());
    let (days, name) = (days_mask(&req.days), req.name.trim().to_owned());
    let instances =
        serde_json::to_string(&req.instances).map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query(
        "INSERT INTO backup_jobs (id, project_id, name, days, time, instances, keep_last, enabled, created_at, store, incremental, verify, keep_daily, keep_weekly, keep_monthly, limit_mib)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(sid)
    .bind(project)
    .bind(name)
    .bind(days)
    .bind(&req.time)
    .bind(instances)
    .bind(req.keep_last)
    .bind(req.enabled)
    .bind(t)
    .bind(&req.store)
    .bind(req.incremental)
    .bind(req.verify)
    .bind(req.keep_daily)
    .bind(req.keep_weekly)
    .bind(req.keep_monthly)
    .bind(req.limit_mib)
    .execute(&s.pool)
    .await
    .map_err(name_conflict)?;
    Ok((StatusCode::CREATED, Json(fetch_job(&s, id).await?)))
}

#[utoipa::path(put, path = "/api/backup-jobs/{id}", params(("id" = Uuid, Path, description = "Tarea programada")),
    request_body = BackupJobRequest, responses(
    (status = 200, body = BackupJob),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Ya hay otra con ese nombre"),
))]
async fn update_job(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<BackupJobRequest>,
) -> Result<Json<BackupJob>, ApiError> {
    u.require(Priv::SysModify, None)?;
    fetch_job(&s, id).await?;
    validate_job(&s, &req).await?;
    check_store(&s, &req.store).await?;
    let (sid, days, name) = (
        id.to_string(),
        days_mask(&req.days),
        req.name.trim().to_owned(),
    );
    let instances =
        serde_json::to_string(&req.instances).map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query(
        "UPDATE backup_jobs SET name = ?, days = ?, time = ?, instances = ?, keep_last = ?, enabled = ?, store = ?, incremental = ?, verify = ?, keep_daily = ?, keep_weekly = ?, keep_monthly = ?, limit_mib = ? WHERE id = ?",
    )
    .bind(name)
    .bind(days)
    .bind(&req.time)
    .bind(instances)
    .bind(req.keep_last)
    .bind(req.enabled)
    .bind(&req.store)
    .bind(req.incremental)
    .bind(req.verify)
    .bind(req.keep_daily)
    .bind(req.keep_weekly)
    .bind(req.keep_monthly)
    .bind(req.limit_mib)
    .bind(sid)
    .execute(&s.pool)
    .await
    .map_err(name_conflict)?;
    Ok(Json(fetch_job(&s, id).await?))
}

#[utoipa::path(delete, path = "/api/backup-jobs/{id}", params(("id" = Uuid, Path, description = "Tarea programada")), responses(
    (status = 204, description = "Borrada; sus copias se conservan"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn delete_job(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    fetch_job(&s, id).await?;
    let sid = id.to_string();
    sqlx::query!("DELETE FROM backup_jobs WHERE id = ?", sid)
        .execute(&s.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/backup-jobs/{id}/run", params(("id" = Uuid, Path, description = "Tarea programada")), responses(
    (status = 202, body = TaskRef, description = "Tarea `backup_job` con una copia por VM y, si la tarea lo pide, la comprobación de sus copias"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn run_job_now(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let job = fetch_job(&s, id).await?;
    Ok(accepted(run_job(&s, job, Some(&u.user_id)).await?))
}

/// Lanza la tarea `backup_job`: copia, una tras otra, de cada VM de la tarea programada, y borra
/// las que sobran. Un fallo en una VM no detiene las demás. Al final, si la tarea lo pide, comprueba
/// sus copias.
pub async fn run_job(
    s: &AppState,
    job: BackupJob,
    user_id: Option<&str>,
) -> Result<Uuid, ApiError> {
    let (sid, t) = (job.id.to_string(), now());
    sqlx::query!(
        "UPDATE backup_jobs SET last_run_at = ? WHERE id = ?",
        t,
        sid
    )
    .execute(&s.pool)
    .await?;
    let vms: Vec<(Uuid, String)> = {
        let project = DEFAULT_PROJECT_ID.to_string();
        let rows = sqlx::query!(
            r#"SELECT id AS "id!", name AS "name!" FROM instances WHERE project_id = ? ORDER BY start_order, created_at"#,
            project
        )
        .fetch_all(&s.pool)
        .await?;
        rows.into_iter()
            .filter_map(|r| Some((Uuid::parse_str(&r.id).ok()?, r.name)))
            .filter(|(id, _)| job.instances.is_empty() || job.instances.contains(id))
            .collect()
    };
    let state = s.clone();
    let user = user_id.map(str::to_owned);
    let req = BackupNowRequest {
        store: Some(job.store.clone()),
        ..Default::default()
    };
    tasks::spawn(s, user_id, "backup_job", Some(&sid), move |progress| {
        Box::pin(async move {
            let mut failed = 0;
            for (i, (vm, name)) in vms.iter().enumerate() {
                let _ = progress
                    .send(Progress::Log(format!("{name}: copia en curso")))
                    .await;
                // El avance de cada copia no se mezcla con el del conjunto.
                let (tx, mut rx) = mpsc::channel(16);
                tokio::spawn(async move { while rx.recv().await.is_some() {} });
                let r = do_backup(&state, *vm, &req, Some(&job), user.as_deref(), tx).await;
                let line = match &r {
                    Ok(()) => {
                        if let Err(e) = prune(&state, *vm, &job).await {
                            format!("{name}: copia hecha; no se pudieron borrar las viejas: {e:?}")
                        } else {
                            format!("{name}: copia hecha")
                        }
                    }
                    Err(e) => {
                        failed += 1;
                        format!("{name}: falló: {e:#}")
                    }
                };
                let _ = progress.send(Progress::Log(line)).await;
                let share = if job.verify { 50 } else { 100 };
                let pct = ((i + 1) * share / vms.len().max(1)) as u8;
                let _ = progress.send(Progress::Percent(pct)).await;
            }
            let bad = if job.verify {
                verify_due(&state, job.id, &progress)
                    .await
                    .map_err(|e| anyhow::anyhow!("no se pudieron comprobar las copias: {e:?}"))?
            } else {
                0
            };
            match (failed, bad) {
                (0, 0) => {}
                (0, _) => anyhow::bail!("{bad} copias no pasaron la comprobación"),
                (_, 0) => anyhow::bail!("fallaron {failed} de {} copias", vms.len()),
                _ => anyhow::bail!(
                    "fallaron {failed} de {} copias y {bad} no pasaron la comprobación",
                    vms.len()
                ),
            }
            Ok(())
        })
    })
    .await
}

/// Lanza las tareas programadas a las que les toca.
pub async fn run_due(s: &AppState, now: i64) -> Result<(), ApiError> {
    let (wday, minute, _) = local_time(now);
    let created: HashMap<String, i64> = sqlx::query_as("SELECT id, created_at FROM backup_jobs")
        .fetch_all(&s.pool)
        .await?
        .into_iter()
        .collect();
    for job in fetch_jobs(s, None).await? {
        let at = parse_time(&job.time).unwrap_or(u32::MAX);
        // La primera es en la próxima hora programada, no al crearla.
        let last = job
            .last_run_at
            .or_else(|| created.get(&job.id.to_string()).copied());
        if job.enabled && is_due(days_mask(&job.days), at, last, now, wday, minute) {
            run_job(s, job, None).await?;
        }
    }
    Ok(())
}

/// Comprueba cada minuto si toca alguna tarea programada.
pub fn spawn_scheduler(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            if let Err(e) = run_due(&state, now()).await {
                error!("copias programadas: {e:?}");
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_times_and_days() {
        assert_eq!(parse_time("03:30"), Some(210));
        assert_eq!(parse_time("23:59"), Some(1439));
        for bad in ["24:00", "3:30", "03:60", "0330", "aa:bb"] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
        assert_eq!(mask_days(days_mask(&[0, 3, 6])), [0, 3, 6]);
    }

    #[test]
    fn retention_by_period() {
        // Mediodía local de cada uno de los 100 días anteriores al miércoles 2026-04-15.
        // SAFETY: `tm` es una estructura de datos simple; mktime la normaliza.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        (tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_isdst) = (126, 3, 15, 12, -1);
        let noon = unsafe { libc::mktime(&mut tm) };
        let daily: Vec<i64> = (0..100).map(|d| noon - d * 86400).collect();
        let days = |times: &[i64], last, by| -> Vec<usize> {
            let keep = kept(times, last, by);
            (0..times.len()).filter(|i| keep[*i]).collect()
        };
        // Solo las últimas, como antes; y nunca más de las que hay.
        assert_eq!(days(&daily, 3, [0; 3]), [0, 1, 2]);
        assert_eq!(days(&daily[..2], 7, [7, 4, 6]), [0, 1]);
        // Días: los siguientes a las últimas.
        assert_eq!(days(&daily, 2, [3, 0, 0]), [0, 1, 2, 3, 4]);
        // Semanas: los domingos 12 y 5 de abril; la del 15 ya tiene copia guardada.
        assert_eq!(days(&daily, 1, [0, 2, 0]), [0, 3, 10]);
        // Meses: 31 de marzo y 28 de febrero; abril ya la tiene.
        assert_eq!(days(&daily, 1, [0, 0, 2]), [0, 15, 46]);
        // Todo a la vez: cada regla cuenta lo que guardaron las anteriores.
        assert_eq!(days(&daily, 1, [3, 1, 1]), [0, 1, 2, 3, 10, 15]);
        // Varias el mismo día: la más nueva.
        let twice = [noon, noon - 60, noon - 86400, noon - 86460];
        assert_eq!(days(&twice, 1, [1, 0, 0]), [0, 2]);
    }

    /// Cada fecha es una en la que `is_due` dice que toca, y no antes.
    #[test]
    fn next_runs_match_the_scheduler() {
        let from = 1_000_000_040;
        for (days, per_week) in [(1 << 1, 1), (0b0101010, 3), (0x7f, 7)] {
            for at in [0, 210, 1439] {
                let runs = next_runs(days, at, from, 10);
                assert_eq!(runs.len(), 10);
                assert!(runs[0] > from && runs.is_sorted());
                assert!(runs[per_week] - runs[0] <= 7 * 86400 + 3600);
                for run in runs {
                    let (wday, minute, _) = local_time(run);
                    assert_eq!(minute, at);
                    assert!(is_due(days, at, Some(from), run, wday, minute));
                }
            }
        }
        assert!(next_runs(0, 0, from, 3).is_empty());
    }

    #[tokio::test]
    async fn jobs_say_when_they_run_next() {
        let app = crate::testutil::TestApp::new().await;
        let job = |enabled: bool| {
            Some(
                serde_json::json!({ "name": "noche", "days": [1, 4], "time": "03:00", "keep_last": 7, "enabled": enabled }),
            )
        };
        let (_, j) = app.call("POST", "/api/backup-jobs", job(true)).await;
        let url = "/api/backup-schedule?days=1,4&time=03:00";
        let (st, all) = app.call("GET", url, None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            (all.as_array().unwrap().len(), &all[0]),
            (10, &j["next_run_at"])
        );
        let edit = format!("/api/backup-jobs/{}", j["id"].as_str().unwrap());
        let (_, j) = app.call("PUT", &edit, job(false)).await;
        assert!(j["next_run_at"].is_null(), "{j}");
        for bad in [
            "days=7&time=03:00",
            "days=&time=03:00",
            "days=1&time=3",
            "days=1&time=03:00&count=0",
        ] {
            let (st, _) = app
                .call("GET", &format!("/api/backup-schedule?{bad}"), None)
                .await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    /// Una tarea recién creada, con la hora de hoy ya pasada, espera a la siguiente.
    #[tokio::test]
    async fn a_new_job_waits_for_its_time() {
        let app = crate::testutil::TestApp::new().await;
        let body = serde_json::json!({ "name": "n", "days": [0, 1, 2, 3, 4, 5, 6], "time": "00:00", "keep_last": 7 });
        let (_, j) = app.call("POST", "/api/backup-jobs", Some(body)).await;
        let last = async || fetch_jobs(&app.state, None).await.unwrap()[0].last_run_at;
        run_due(&app.state, now()).await.unwrap();
        assert_eq!(last().await, None);
        run_due(&app.state, j["next_run_at"].as_i64().unwrap())
            .await
            .unwrap();
        assert!(last().await.is_some());
    }

    #[test]
    fn due_once_per_day_after_the_time() {
        // Lunes (1) 03:30:20, tarea los lunes a las 03:00.
        let now = 1_000_000_040;
        let (mon, at) = (1 << 1, 180);
        let slot = now - 30 * 60 - 20;
        assert!(is_due(mon, at, None, now, 1, 210));
        assert!(is_due(mon, at, Some(slot - 1), now, 1, 210));
        assert!(
            !is_due(mon, at, Some(slot), now, 1, 210),
            "ya se ejecutó hoy"
        );
        assert!(!is_due(mon, at, None, now, 1, 179), "todavía no es la hora");
        assert!(!is_due(mon, at, None, now, 2, 210), "martes no toca");
    }
}
