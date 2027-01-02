//! API de instancias: alta con IPAM, ciclo de vida y borrado.

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{
    CloudInit, ContainerConfig, CreateInstanceRequest, DEFAULT_PROJECT_ID, DesiredState,
    DiskOptions, Display, FieldError, Firmware, ImageFormat, Instance, InstanceSpec, IpSource,
    LiveResize, MEM_STEP_MB, NicSpec, ObservedState, ShutdownTimeout, StopPlan,
    UpdateInstanceRequest, VM_MIN_MB, VM_NUMBERS, gb, is_container_image, is_image_name,
    is_iso_name, is_shared_store, is_thin_pool, validate, validate_cloud_init, validate_update,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, Row, SqliteConnection};
use tokio::sync::Notify;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::history;
use super::options::{self, Copies};
use super::tasks::TaskRef;
use crate::AppState;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;
use crate::{db, reconcile, tasks};

const DEFAULT_DISK_GB: u32 = 10;
const DEFAULT_ISO_DISK_GB: u32 = 20;
const DEFAULT_USER: &str = "nidal";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_instances, create_instance))
        .routes(routes!(get_instance, update_instance, delete_instance))
        .routes(routes!(get_cloud_init, set_cloud_init))
        .routes(routes!(capacity))
        .routes(routes!(next_vm_number))
        .routes(routes!(start_instance))
        .routes(routes!(stop_instance))
        .routes(routes!(pause_instance))
        .routes(routes!(resume_instance))
        .routes(routes!(reboot_instance))
        .routes(routes!(reset_instance))
        .routes(routes!(hibernate_instance))
        .routes(routes!(set_cdrom))
        .routes(routes!(save_image))
        .routes(routes!(move_store))
        .routes(routes!(clone_instance))
        .routes(routes!(migrate_instance))
}

fn project() -> String {
    DEFAULT_PROJECT_ID.to_string()
}

pub fn to_db<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub fn from_db<T: DeserializeOwned>(s: &str) -> Result<T, ApiError> {
    serde_json::from_value(serde_json::Value::String(s.into()))
        .map_err(|e| ApiError::Internal(e.to_string()))
}

pub(crate) fn parse_cidr(cidr: &str) -> Option<(Ipv4Addr, u8)> {
    let (ip, prefix) = cidr.split_once('/')?;
    let prefix: u8 = prefix.parse().ok().filter(|p| *p <= 30)?;
    Some((ip.parse().ok()?, prefix))
}

/// IPs que Nidal reparte en una red interna: las de `range`, o todas las de equipo, sin la de la puerta.
pub(crate) fn assignable(
    cidr: &str,
    gateway: &str,
    range: Option<(Ipv4Addr, Ipv4Addr)>,
) -> impl Iterator<Item = Ipv4Addr> {
    let (first, last) = host_range(cidr).unwrap_or((1, 0));
    let (from, to) = range.map_or((first, last), |(a, b)| {
        (u32::from(a).max(first), u32::from(b).min(last))
    });
    let gateway = gateway.parse().ok();
    (from..=to)
        .map(Ipv4Addr::from)
        .filter(move |ip| Some(*ip) != gateway)
}

/// Primera y última IP de equipo de una subred.
pub(crate) fn host_range(cidr: &str) -> Option<(u32, u32)> {
    let (base, prefix) = parse_cidr(cidr)?;
    let mask = u32::MAX << (32 - u32::from(prefix));
    Some(((u32::from(base) & mask) + 1, (u32::from(base) | !mask) - 1))
}

/// El nodo con más memoria libre; a igualdad, el local y luego el primero por nombre.
pub(crate) fn pick_node(free: &[(String, u64)]) -> Option<&str> {
    free.iter()
        .max_by_key(|(id, mem)| (*mem, id == "local", std::cmp::Reverse(id)))
        .map(|(id, _)| id.as_str())
}

/// ¿Tiene el nodo la imagen y la ISO extra que pide la VM?
async fn has_images(
    node: &dyn nidal_common::NodeApi,
    image: &str,
    extra_iso: Option<&str>,
) -> bool {
    let Ok(imgs) = node.list_images().await else {
        return false;
    };
    let has = |n: &str| imgs.iter().any(|i| i.name == n);
    has(image) && extra_iso.is_none_or(has)
}

async fn has_pool(node: &dyn nidal_common::NodeApi, pool: &str) -> bool {
    let info = node.host_info().await;
    info.is_ok_and(|i| i.thin_pools.iter().any(|p| p.name == pool))
}

/// 404 si `store` no es `local`, ni un almacén, ni un pool del nodo `node_id`; 409 si es un S3 o un disco para copias, que no
/// admiten discos de VMs.
pub(crate) async fn check_disk_store(
    s: &AppState,
    node_id: &str,
    store: &str,
) -> Result<(), ApiError> {
    if !is_thin_pool(store) {
        super::backups::check_store(s, store).await?;
        if super::backup_stores::s3_store(s, store).await?.is_some() {
            return Err(ApiError::Conflict(format!(
                "el almacén {store} es un S3: solo guarda copias"
            )));
        }
        if super::backup_stores::disk_node(s, store).await?.is_some() {
            return Err(ApiError::Conflict(format!(
                "el almacén {store} solo guarda copias"
            )));
        }
        return super::backup_stores::check_enabled(s, store).await;
    }
    let node = s.nodes.read().unwrap().get(node_id).cloned();
    match node {
        Some(node) if has_pool(node.as_ref(), store).await => Ok(()),
        _ => Err(ApiError::NotFound(format!(
            "el nodo {} no tiene el pool {store}",
            s.node_name(node_id).await
        ))),
    }
}

/// Nodo donde se crea la VM: el pedido o, sin él, el de más memoria libre con la imagen (y el pool, si
/// los discos van en uno).
/// Las imágenes de la base de datos son las del nodo local; a los demás se les pregunta.
async fn choose_node(s: &AppState, req: &CreateInstanceRequest) -> Result<String, ApiError> {
    let nodes: Vec<_> = s
        .nodes
        .read()
        .unwrap()
        .iter()
        .map(|(id, n)| (id.clone(), n.clone()))
        .collect();
    if let Some(want) = &req.node {
        let (id, node) = nodes
            .iter()
            .find(|(id, _)| id == want)
            .ok_or_else(|| ApiError::NotFound(format!("el nodo {want} no existe")))?;
        if id != "local" && !has_images(node.as_ref(), &req.image, req.extra_iso.as_deref()).await {
            return Err(ApiError::Conflict(format!(
                "el nodo {} no tiene la imagen {}",
                s.node_name(want).await,
                req.image
            )));
        }
        return Ok(id.clone());
    }
    let (iso, store) = (req.extra_iso.as_deref(), req.store.as_deref());
    Ok(auto_node(s, &req.image, iso, store).await)
}

/// El nodo que se elige solo: el de más memoria libre con las imágenes y el pool que hacen falta.
async fn auto_node(
    s: &AppState,
    image: &str,
    extra_iso: Option<&str>,
    store: Option<&str>,
) -> String {
    let nodes = s.all_nodes();
    if nodes.len() == 1 {
        return "local".into();
    }
    // shortcut: pregunta a los nodos uno tras otro; con muchos nodos, hacerlo en paralelo.
    let mut free = Vec::new();
    for (id, node) in nodes {
        if id != "local" && !has_images(node.as_ref(), image, extra_iso).await {
            continue;
        }
        let pool = store.filter(|store| is_thin_pool(store));
        if let Some(pool) = pool
            && !has_pool(node.as_ref(), pool).await
        {
            continue;
        }
        if let Ok(h) = node.host_sample().await {
            free.push((id, h.mem_available));
        }
    }
    pick_node(&free).unwrap_or("local").to_owned()
}

/// El siguiente al número más alto que se ha usado, aunque su VM ya no exista: sus copias pueden seguir ahí. Gastado el
/// último posible, el primero libre.
async fn next_number(c: &mut SqliteConnection) -> sqlx::Result<u32> {
    let last: u32 = sqlx::query_scalar("SELECT last_number FROM projects WHERE id = ?")
        .bind(project())
        .fetch_one(&mut *c)
        .await?;
    if last < *VM_NUMBERS.end() {
        return Ok(last + 1);
    }
    sqlx::query_scalar(
        "SELECT MIN(n) FROM (SELECT 100 AS n UNION SELECT number + 1 FROM instances)
         WHERE n NOT IN (SELECT number FROM instances WHERE number IS NOT NULL)",
    )
    .fetch_one(c)
    .await
}

/// Da su número a una VM recién insertada, en la misma transacción: `want` o el siguiente.
pub(crate) async fn give_number(
    c: &mut SqliteConnection,
    id: &str,
    want: Option<u32>,
) -> Result<(), ApiError> {
    let number = match want {
        Some(n) => n,
        None => next_number(c).await?,
    };
    let given = sqlx::query("UPDATE instances SET number = ? WHERE id = ?")
        .bind(number)
        .bind(id)
        .execute(&mut *c)
        .await;
    given.map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            ApiError::Conflict(format!("ya hay una VM con el número {number}"))
        }
        _ => e.into(),
    })?;
    sqlx::query("UPDATE projects SET last_number = MAX(last_number, ?) WHERE id = ?")
        .bind(number)
        .bind(project())
        .execute(c)
        .await?;
    Ok(())
}

/// Una VM en un texto para personas: `100 (web)`. La que ya no existe, por su id.
pub(crate) async fn vm_label(pool: &sqlx::SqlitePool, id: &str) -> String {
    let label =
        sqlx::query_scalar("SELECT number || ' (' || name || ')' FROM instances WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await;
    label.ok().flatten().unwrap_or_else(|| id.to_owned())
}

#[derive(Serialize, ToSchema)]
struct NextNumber {
    number: u32,
}

/// Número que recibiría ahora una VM nueva. No lo reserva.
#[utoipa::path(get, path = "/api/next-vm-number", responses(
    (status = 200, body = NextNumber),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta VM.Allocate"),
))]
async fn next_vm_number(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<NextNumber>, ApiError> {
    u.require(Priv::VmAllocate, None)?;
    let mut c = s.pool.acquire().await?;
    Ok(Json(NextNumber {
        number: next_number(&mut c).await?,
    }))
}

/// La VM que se llama `key`, o que tiene ese UUID o ese número: un nombre nunca empieza por una cifra.
pub(crate) async fn resolve(s: &AppState, key: &str) -> Result<Uuid, ApiError> {
    let p = project();
    let found = match Uuid::parse_str(key) {
        Err(_) if key.parse::<u32>().is_ok() => {
            sqlx::query_scalar("SELECT id FROM instances WHERE number = ? AND project_id = ?")
                .bind(key.parse::<u32>().ok())
                .bind(p)
                .fetch_optional(&s.pool)
                .await?
        }
        Ok(u) => {
            let u = u.to_string();
            sqlx::query_scalar!(
                r#"SELECT id AS "id!" FROM instances WHERE id = ? AND project_id = ?"#,
                u,
                p
            )
            .fetch_optional(&s.pool)
            .await?
        }
        Err(_) => {
            sqlx::query_scalar!(
                r#"SELECT id AS "id!" FROM instances WHERE name = ? AND project_id = ?"#,
                key,
                p
            )
            .fetch_optional(&s.pool)
            .await?
        }
    };
    let id = found.ok_or_else(|| ApiError::NotFound(format!("instancia {key} no encontrada")))?;
    Uuid::parse_str(&id).map_err(|e| ApiError::Internal(e.to_string()))
}

/// 409 si la VM está protegida contra borrado.
pub(crate) async fn ensure_unprotected(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    let sid = id.to_string();
    let protected = sqlx::query_scalar!(
        r#"SELECT protection AS "p!: bool" FROM instances WHERE id = ?"#,
        sid
    )
    .fetch_one(&s.pool)
    .await?;
    if protected {
        return Err(ApiError::Conflict(
            "la VM está protegida contra borrado: quita la protección primero".into(),
        ));
    }
    Ok(())
}

/// Lo que solo pueden hacer las VMs. Con un contenedor, 409: así lo que se añada para las VMs no le llega sin querer.
/// Consultar sí se puede siempre.
pub(crate) async fn resolve_as(
    s: &AppState,
    u: &AuthUser,
    key: &str,
    p: Priv,
) -> Result<Uuid, ApiError> {
    let id = resolve_any(s, u, key, p).await?;
    if p != Priv::VmAudit {
        ensure_vm(s, id).await?;
    }
    Ok(id)
}

pub(crate) async fn is_container(s: &AppState, id: Uuid) -> Result<bool, ApiError> {
    let found = sqlx::query_scalar("SELECT container IS NOT NULL FROM instances WHERE id = ?")
        .bind(id.to_string())
        .fetch_optional(&s.pool)
        .await?;
    Ok(found.unwrap_or(false))
}

/// 409 que pide apagarlo para hacer `what`, con su nombre: VM o contenedor.
pub(crate) async fn turn_off_first(s: &AppState, id: Uuid, what: &str) -> ApiError {
    match is_container(s, id).await {
        Ok(true) => ApiError::Conflict(format!("apaga el contenedor {what}")),
        Ok(false) => ApiError::Conflict(format!("apaga la VM {what}")),
        Err(e) => e,
    }
}

pub(crate) async fn ensure_vm(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    if is_container(s, id).await? {
        return Err(ApiError::Conflict(
            "un contenedor todavía no admite esto: de momento es solo para las VMs".into(),
        ));
    }
    Ok(())
}

/// Como `resolve`, comprobando el privilegio sobre la VM. Sin `VM.Audit` responde 404, como si
/// no existiera, para no desvelar qué VMs hay.
pub(crate) async fn resolve_any(
    s: &AppState,
    u: &AuthUser,
    key: &str,
    p: Priv,
) -> Result<Uuid, ApiError> {
    let id = resolve(s, key).await?;
    let sid = id.to_string();
    if !u.can(Priv::VmAudit, Some(&sid)) {
        return Err(ApiError::NotFound(format!("instancia {key} no encontrada")));
    }
    u.require(p, Some(&sid))?;
    Ok(id)
}

/// Id de una imagen que debe ser una ISO: 404 si no existe, 400 si es otro formato.
async fn iso_id(s: &AppState, name: &str, field: &'static str) -> Result<String, ApiError> {
    if !is_iso_name(name) {
        return Err(ApiError::Validation(vec![FieldError {
            field,
            message: "nombre de ISO no válido (debe acabar en .iso)".into(),
        }]));
    }
    let project = project();
    let img = sqlx::query!(
        r#"SELECT id AS "id!", format AS "format!" FROM images WHERE project_id = ? AND name = ?"#,
        project,
        name
    )
    .fetch_optional(&s.pool)
    .await?
    .ok_or_else(|| ApiError::NotFound(format!("imagen {name} no encontrada")))?;
    if from_db::<ImageFormat>(&img.format)? != ImageFormat::Iso {
        return Err(ApiError::Validation(vec![FieldError {
            field,
            message: format!("{name} no es una ISO"),
        }]));
    }
    Ok(img.id)
}

/// Columnas posteriores a la caché de consultas (.sqlx).
#[derive(sqlx::FromRow)]
struct Later {
    number: u32,
    store: String,
    ha: bool,
    replicated: bool,
    cpu: String,
    template: bool,
    linked_to: Option<String>,
    tpm: bool,
    secure_boot: bool,
    node_name: String,
    state: String,
    display: String,
    balloon: bool,
    cpu_limit: Option<u32>,
    usb: String,
    rtc_local: bool,
    boot_order: String,
    start_delay: u32,
    shutdown_timeout: u32,
    container: Option<String>,
}

fn parse_container(json: Option<&str>) -> Result<Option<ContainerConfig>, ApiError> {
    json.map(serde_json::from_str)
        .transpose()
        .map_err(|e| ApiError::Internal(e.to_string()))
}

async fn fetch_instances(s: &AppState, only: Option<String>) -> Result<Vec<Instance>, ApiError> {
    let p = project();
    let rows = sqlx::query!(
        r#"SELECT i.id AS "id!", i.name AS "name!", i.vcpus AS "vcpus!: u32", i.memory_mb AS "memory_mb!: u32",
                  i.disk_gb AS "disk_gb!: u32",
                  i.firmware AS "firmware!", img.name AS "image!", img.format AS "image_format!",
                  c0.name AS "cdrom0?", c1.name AS "cdrom1?", n.mac AS "mac!", n.ip AS "ip?",
                  n.prefix AS "nic_prefix?: i64", n.gateway AS "nic_gateway?",
                  net.name AS "network!", net.kind AS "kind!", net.cidr AS "cidr!", net.gateway AS "net_gateway!",
                  i.desired_state AS "desired!", i.observed_state AS "observed!",
                  i.notes AS "notes!", i.tags AS "tags!", i.autostart AS "autostart!: bool",
                  i.protection AS "protection!: bool", i.start_order AS "start_order!: u32", i.disk_bus AS "disk_bus!", i.nic_model AS "nic_model!",
                  i.booted_vcpus AS "booted_vcpus?: u32", i.booted_memory_mb AS "booted_memory_mb?: u32", i.node_id AS "node!"
           FROM instances i
           JOIN images img ON img.id = i.image_id
           LEFT JOIN images c0 ON c0.id = i.cdrom0_image_id
           LEFT JOIN images c1 ON c1.id = i.cdrom1_image_id
           JOIN nics n ON n.instance_id = i.id AND n.slot = 0
           JOIN networks net ON net.id = n.network_id
           WHERE i.project_id = ? AND (? IS NULL OR i.id = ?)
           ORDER BY i.created_at, i.name"#,
        p,
        only,
        only
    )
    .fetch_all(&s.pool)
    .await?;
    let mut extras = crate::api::nics::extra_nics(s, only.as_deref()).await?;
    let options = crate::api::nics::nic_options(s, only.as_deref()).await?;
    let mut disk_options = crate::api::disks::disk_options(s, only.as_deref()).await?;
    let mut disks = crate::api::disks::data_disks(s, only.as_deref()).await?;
    let mut folders = crate::api::folders::in_use(s, only.as_deref()).await?;
    let mut later: std::collections::HashMap<String, Later> = sqlx::query(
        "SELECT id, number, store, ha, cpu, template, linked_to, tpm, secure_boot,
                COALESCE((SELECT name FROM nodes WHERE nodes.id = node_id), node_id) AS node_name, state,
                display, balloon, cpu_limit, usb, rtc_local, boot_order, start_delay, shutdown_timeout, container,
                EXISTS (SELECT 1 FROM replicas WHERE instance_id = instances.id AND removed = 0) AS replicated
           FROM instances WHERE (? IS NULL OR id = ?)",
    )
    .bind(only.as_deref())
    .bind(only.as_deref())
    .fetch_all(&s.pool)
    .await?
    .iter()
    .map(|r| Ok((r.try_get("id")?, Later::from_row(r)?)))
    .collect::<Result<_, sqlx::Error>>()?;
    // Solo hace falta si alguna VM de red puente no tiene IP fija.
    let seen = if rows.iter().any(|r| r.ip.is_none()) {
        s.node.observed_ips().await.unwrap_or_else(|e| {
            tracing::warn!("IP vistas en la red: {e:?}");
            Default::default()
        })
    } else {
        Default::default()
    };
    rows.into_iter()
        // Una VM borrada entre las dos consultas ya no está.
        .filter_map(|r| later.remove(&r.id).map(|l| (r, l)))
        .map(|(r, l)| {
            let (ip_prefix, gateway) = match (&r.ip, r.kind.as_str()) {
                (Some(_), "nat") => (
                    parse_cidr(&r.cidr).map(|(_, p)| p),
                    Some(r.net_gateway.clone()),
                ),
                (Some(_), _) => (
                    r.nic_prefix.and_then(|p| u8::try_from(p).ok()),
                    r.nic_gateway.clone(),
                ),
                (None, _) => (None, None),
            };
            let extra_nics = extras
                .remove(&r.id)
                .unwrap_or_default()
                .into_iter()
                .map(|(v, _)| v)
                .collect();
            let observed: ObservedState = from_db(&l.state)?;
            // Solo cuentan con la VM en marcha; sin apuntar (arrancó antes), lo guardado.
            let on = matches!(observed, ObservedState::Running | ObservedState::Paused);
            let nic = options.get(&(r.id.clone(), 0)).copied().unwrap_or_default();
            Ok(Instance {
                disk_options: disk_options.remove(&(r.id.clone(), 0)).unwrap_or_default(),
                nic_link_down: nic.link_down,
                nic_rate_mbit: nic.rate_mbit,
                booted_vcpus: on.then(|| r.booted_vcpus.unwrap_or(r.vcpus)),
                booted_memory_mb: on.then(|| r.booted_memory_mb.unwrap_or(r.memory_mb)),
                ip_prefix,
                gateway,
                extra_nics,
                data_disks: disks.remove(&r.id).unwrap_or_default(),
                number: l.number,
                store: l.store,
                ha: l.ha,
                replicated: l.replicated,
                cpu: l.cpu,
                tpm: l.tpm,
                secure_boot: l.secure_boot,
                display: from_db(&l.display)?,
                balloon: l.balloon,
                cpu_limit: l.cpu_limit,
                usb: parse_list(&l.usb)?,
                folders: folders.remove(&r.id).unwrap_or_default(),
                rtc_local: l.rtc_local,
                boot_order: parse_list(&l.boot_order)?,
                start_delay: l.start_delay,
                shutdown_timeout: l.shutdown_timeout,
                template: l.template,
                container: parse_container(l.container.as_deref())?,
                linked_to: l
                    .linked_to
                    .map(|b| Uuid::parse_str(&b))
                    .transpose()
                    .map_err(|e| ApiError::Internal(e.to_string()))?,
                id: Uuid::parse_str(&r.id).map_err(|e| ApiError::Internal(e.to_string()))?,
                name: r.name,
                vcpus: r.vcpus,
                memory_mb: r.memory_mb,
                disk_gb: r.disk_gb,
                firmware: from_db(&r.firmware)?,
                image: r.image,
                image_format: from_db(&r.image_format)?,
                cdroms: vec![r.cdrom0, r.cdrom1],
                ip_source: match (&r.ip, r.kind.as_str()) {
                    (Some(_), "nat") => Some(IpSource::Assigned),
                    (Some(_), _) => Some(IpSource::Static),
                    (None, _) => seen.contains_key(&r.mac).then_some(IpSource::Observed),
                },
                ip: r.ip.or_else(|| seen.get(&r.mac).cloned()),
                mac: r.mac,
                network: r.network,
                desired_state: from_db(&r.desired)?,
                observed_state: observed,
                notes: r.notes,
                tags: serde_json::from_str(&r.tags)
                    .map_err(|e| ApiError::Internal(e.to_string()))?,
                autostart: r.autostart,
                protection: r.protection,
                start_order: r.start_order,
                disk_bus: from_db(&r.disk_bus)?,
                nic_model: from_db(&r.nic_model)?,
                node: r.node,
                node_name: l.node_name,
            })
        })
        .collect()
}

pub(crate) async fn fetch_instance(s: &AppState, id: Uuid) -> Result<Instance, ApiError> {
    fetch_instances(s, Some(id.to_string()))
        .await?
        .pop()
        .ok_or_else(|| ApiError::NotFound(format!("instancia {id} no encontrada")))
}

/// Especificación completa para el agente, reconstruida desde la DB.
pub async fn load_spec(s: &AppState, id: Uuid) -> Result<InstanceSpec, ApiError> {
    let sid = id.to_string();
    let r = sqlx::query!(
        r#"SELECT i.name AS "name!", i.vcpus AS "vcpus!: u32", i.memory_mb AS "memory_mb!: u32",
                  i.firmware AS "firmware!", img.name AS "image!", img.format AS "image_format!",
                  c0.name AS "cdrom0?", c1.name AS "cdrom1?", i.disk_gb AS "disk_gb!: u32",
                  i.cloud_user AS "cloud_user!", i.ssh_keys AS "ssh_keys!",
                  n.mac AS "mac!", n.ip AS "ip?", n.prefix AS "nic_prefix?: i64", n.gateway AS "nic_gateway?",
                  net.cidr AS "cidr!", net.gateway AS "gateway!", net.bridge AS "bridge!",
                  i.disk_bus AS "disk_bus!", i.nic_model AS "nic_model!"
           FROM instances i
           JOIN images img ON img.id = i.image_id
           LEFT JOIN images c0 ON c0.id = i.cdrom0_image_id
           LEFT JOIN images c1 ON c1.id = i.cdrom1_image_id
           JOIN nics n ON n.instance_id = i.id AND n.slot = 0
           JOIN networks net ON net.id = n.network_id
           WHERE i.id = ?"#,
        sid
    )
    .fetch_one(&s.pool)
    .await?;
    // IP fija en red puente: prefijo y gateway van con la NIC; en la red interna, con la red.
    let (prefix, gateway) = match (r.nic_prefix, r.nic_gateway) {
        (Some(p), Some(g)) => (p.to_string(), g),
        _ => (
            r.cidr.split_once('/').map_or("24", |(_, p)| p).to_string(),
            r.gateway,
        ),
    };
    type Later = (
        String,
        bool,
        String,
        bool,
        bool,
        bool,
        String,
        bool,
        Option<u32>,
        String,
        bool,
        String,
        Option<String>,
    );
    let (store, ha, cpu, tpm, secure_boot, guest_agent, display, balloon, cpu_limit, usb, rtc_local, boot, container): Later =
        sqlx::query_as(
            "SELECT store, ha, cpu, tpm, secure_boot, guest_agent, display, balloon, cpu_limit, usb, rtc_local, boot_order, container
             FROM instances WHERE id = ?",
        )
        .bind(&sid)
        .fetch_one(&s.pool)
        .await?;
    Ok(InstanceSpec {
        id,
        container: parse_container(container.as_deref())?,
        root_hash: None,
        ha,
        cpu: (cpu != "host").then_some(cpu),
        tpm,
        secure_boot,
        guest_agent,
        display: from_db(&display)?,
        balloon,
        cpu_limit,
        usb: parse_list(&usb)?,
        folders: crate::api::folders::of_vm(s, &sid).await?,
        rtc_local,
        boot_order: parse_list(&boot)?,
        store: (store != "local").then_some(store),
        name: r.name,
        vcpus: r.vcpus,
        memory_mb: r.memory_mb,
        firmware: from_db(&r.firmware)?,
        image: r.image,
        image_format: from_db(&r.image_format)?,
        cdroms: [r.cdrom0, r.cdrom1],
        disk_bus: from_db(&r.disk_bus)?,
        nic_model: from_db(&r.nic_model)?,
        disk_gb: r.disk_gb,
        nic: NicSpec {
            mac: r.mac,
            // Sin IP (red puente): la VM la pide por DHCP a la red física.
            ip_cidr: r.ip.as_ref().map(|ip| format!("{ip}/{prefix}")),
            gateway: r.ip.as_ref().map(|_| gateway),
            dns: s.vm_dns.clone(),
            bridge: r.bridge,
            options: crate::api::nics::nic_options(s, Some(&sid))
                .await?
                .remove(&(sid.clone(), 0))
                .unwrap_or_default(),
        },
        extra_nics: crate::api::nics::extra_nic_specs(s, id).await?,
        data_disks: crate::api::disks::data_disks(s, Some(&sid))
            .await?
            .remove(&sid)
            .unwrap_or_default()
            .into_iter()
            .map(|d| d.slot)
            .collect(),
        disk_options: crate::api::disks::disk_options(s, Some(&sid))
            .await?
            .into_iter()
            .filter(|(_, o)| *o != DiskOptions::default())
            .map(|((_, slot), o)| (slot, o))
            .collect(),
        port_disks: sqlx::query_scalar(
            "SELECT slot FROM volumes WHERE instance_id = ? AND slot > 0 AND fixed_pci = 0 ORDER BY slot",
        )
        .bind(&sid)
        .fetch_all(&s.pool)
        .await?,
        user: r.cloud_user,
        ssh_keys: serde_json::from_str(&r.ssh_keys)
            .map_err(|e| ApiError::Internal(e.to_string()))?,
    })
}

/// El nodo apaga él solo sus VMs cuando se apaga: aquí se le dice en qué orden y con qué plazo. Si
/// falla (un nodo anterior a la v0.48.3), la VM sigue como estaba.
pub(crate) async fn send_stop_plan(s: &AppState, id: Uuid) {
    let sent = async {
        let (order, secs) =
            sqlx::query_as("SELECT start_order, shutdown_timeout FROM instances WHERE id = ?")
                .bind(id.to_string())
                .fetch_one(&s.pool)
                .await?;
        let plan = StopPlan { order, secs };
        Ok::<_, ApiError>(s.node_of(id).await?.set_stop_plan(id, plan).await?)
    };
    if let Err(e) = sent.await {
        tracing::warn!(%id, "orden y plazo de apagado: {e:?}");
    }
}

/// Un fallo del DHCP no debe impedir crear o borrar la VM: la reconciliación lo reintenta.
pub(crate) async fn sync_dhcp_logged(s: &AppState) {
    if let Err(e) = reconcile::sync_dhcp(s).await {
        tracing::error!("reservas de DHCP: {e:?}");
    }
}

/// Guarda el estado observado (y, si se indica, el deseado).
pub async fn refresh(
    s: &AppState,
    id: Uuid,
    desired: Option<DesiredState>,
) -> Result<(), ApiError> {
    let mut observed = s.node_of(id).await?.observe(id).await?;
    let hibernated = observed == ObservedState::Hibernated;
    if hibernated {
        observed = ObservedState::Stopped;
    }
    sqlx::query(
        "UPDATE instances SET observed_state = ?, hibernated = ?,
                desired_state = COALESCE(?, desired_state) WHERE id = ?",
    )
    .bind(to_db(&observed))
    .bind(hibernated)
    .bind(desired.map(|d| to_db(&d)))
    .bind(id.to_string())
    .execute(&s.pool)
    .await?;
    Ok(())
}

#[utoipa::path(get, path = "/api/instances", responses(
    (status = 200, body = Vec<Instance>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_instances(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<Instance>>, ApiError> {
    let mut all = fetch_instances(&s, None).await?;
    all.retain(|i| u.can(Priv::VmAudit, Some(&i.id.to_string())));
    Ok(Json(all))
}

#[utoipa::path(get, path = "/api/instances/{id}", params(("id" = String, Path, description = "UUID, número o nombre")), responses(
    (status = 200, body = Instance),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn get_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<Instance>, ApiError> {
    Ok(Json(
        fetch_instance(&s, resolve_as(&s, &u, &key, Priv::VmAudit).await?).await?,
    ))
}

#[utoipa::path(patch, path = "/api/instances/{id}", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = UpdateInstanceRequest, responses(
    (status = 200, body = Instance),
    (status = 400, description = "Valores fuera de rango o disco más pequeño que el actual"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El cambio en caliente falló"),
))]
async fn update_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<UpdateInstanceRequest>,
) -> Result<Json<Instance>, ApiError> {
    validate_update(&req).map_err(ApiError::Validation)?;
    let id = resolve_any(&s, &u, &key, Priv::VmConfig).await?;
    let _guard = s.locks.lock(id).await;
    if is_container(&s, id).await? {
        let vm_only = req.cpu.is_some()
            || req.tpm.is_some()
            || req.secure_boot.is_some()
            || req.display.is_some()
            || req.balloon.is_some()
            || req.rtc_local.is_some()
            || req.boot_order.is_some()
            || req.usb.is_some();
        if vm_only {
            ensure_vm(&s, id).await?;
        }
    } else if req.container.is_some() {
        return Err(ApiError::Validation(vec![FieldError {
            field: "container",
            message: "es una VM, no un contenedor".into(),
        }]));
    } else if req.memory_mb.is_some_and(|mb| mb < VM_MIN_MB) {
        return Err(ApiError::Validation(vec![FieldError {
            field: "memory_mb",
            message: "debe estar entre 256 y 262144".into(),
        }]));
    }
    if let Some(config) = &req.container {
        let r = set_container(&s, id, config).await;
        history::record(&s, id, Some(&u), "settings", &r).await;
        r?;
    }
    if req.changes_resources() {
        let r = update_resources(&s, id, &req).await;
        history::record(&s, id, Some(&u), "resources", &r).await;
        r?;
    }
    // Notas, etiquetas y arranque: en cualquier estado de la VM.
    if req.notes.is_some()
        || req.tags.is_some()
        || req.autostart.is_some()
        || req.start_order.is_some()
        || req.start_delay.is_some()
        || req.shutdown_timeout.is_some()
        || req.protection.is_some()
    {
        let tags = req
            .tags
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let r = sqlx::query(
            "UPDATE instances SET notes = COALESCE(?, notes), tags = COALESCE(?, tags),
                                  autostart = COALESCE(?, autostart), start_order = COALESCE(?, start_order),
                                  protection = COALESCE(?, protection), start_delay = COALESCE(?, start_delay),
                                  shutdown_timeout = COALESCE(?, shutdown_timeout)
             WHERE id = ?",
        )
        .bind(&req.notes)
        .bind(tags)
        .bind(req.autostart)
        .bind(req.start_order)
        .bind(req.protection)
        .bind(req.start_delay)
        .bind(req.shutdown_timeout)
        .bind(id.to_string())
        .execute(&s.pool)
        .await
        .map(drop)
        .map_err(ApiError::from);
        history::record(&s, id, Some(&u), "settings", &r).await;
        r?;
        if req.start_order.is_some() || req.shutdown_timeout.is_some() {
            send_stop_plan(&s, id).await;
        }
    }
    if let Some(ha) = req.ha {
        set_ha(&s, id, ha).await?;
    }
    if let Some(cpu) = &req.cpu {
        set_cpu(&s, id, cpu).await?;
    }
    if let Some(tpm) = req.tpm {
        set_tpm(&s, id, tpm).await?;
    }
    if let Some(on) = req.secure_boot {
        set_secure_boot(&s, id, on).await?;
    }
    if let Some(name) = &req.name {
        let r = rename(&s, id, name).await;
        history::record(&s, id, Some(&u), "settings", &r).await;
        r?;
    }
    if req.rtc_local.is_some() || req.boot_order.is_some() {
        let r = set_boot(&s, id, req.rtc_local, req.boot_order.as_ref()).await;
        history::record(&s, id, Some(&u), "settings", &r).await;
        r?;
    }
    if req.display.is_some() || req.balloon.is_some() {
        let r = set_devices(&s, id, req.display, req.balloon).await;
        history::record(&s, id, Some(&u), "resources", &r).await;
        r?;
    }
    if let Some(percent) = req.cpu_limit {
        let r = set_cpu_limit(&s, id, (percent > 0).then_some(percent)).await;
        history::record(&s, id, Some(&u), "resources", &r).await;
        r?;
    }
    if let Some(usb) = &req.usb {
        let r = set_usb(&s, &u, id, usb).await;
        history::record(&s, id, Some(&u), "resources", &r).await;
        r?;
    }
    if let Some(folders) = &req.folders {
        let r = super::folders::set(&s, &u, id, folders).await;
        history::record(&s, id, Some(&u), "resources", &r).await;
        r?;
    }
    if let Some(template) = req.template {
        set_template(&s, id, template).await?;
    }
    Ok(Json(fetch_instance(&s, id).await?))
}

#[utoipa::path(get, path = "/api/instances/{id}/cloud-init", params(("id" = String, Path, description = "UUID, número o nombre")), responses(
    (status = 200, body = CloudInit, description = "Sin claves, la VM no usa cloud-init"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn get_cloud_init(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<CloudInit>, ApiError> {
    let spec = load_spec(&s, resolve_as(&s, &u, &key, Priv::VmAudit).await?).await?;
    Ok(Json(CloudInit {
        user: spec.user,
        ssh_keys: spec.ssh_keys,
    }))
}

/// Cambia el usuario y las claves en cualquier estado de la VM; el sistema los lee en su próximo
/// arranque. Añade lo nuevo: no borra del sistema ni el usuario anterior ni las claves que ya tenía.
#[utoipa::path(put, path = "/api/instances/{id}/cloud-init", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = CloudInit, responses(
    (status = 200, body = CloudInit),
    (status = 400, description = "Usuario o claves no válidos, o ninguna clave"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "La VM no usa cloud-init, o el nodo no pudo rehacer su disco"),
))]
async fn set_cloud_init(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<CloudInit>,
) -> Result<Json<CloudInit>, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    validate_cloud_init(&req).map_err(ApiError::Validation)?;
    let _guard = s.locks.lock(id).await;
    let r = write_cloud_init(&s, id, &req).await;
    history::record(&s, id, Some(&u), "settings", &r).await;
    r?;
    Ok(Json(req))
}

async fn write_cloud_init(s: &AppState, id: Uuid, new: &CloudInit) -> Result<(), ApiError> {
    let old = load_spec(s, id).await?;
    if !old.uses_cloud_init() {
        return Err(ApiError::Conflict(
            "esta VM no usa cloud-init: cambia sus usuarios y claves dentro de la VM".into(),
        ));
    }
    if (&old.user, &old.ssh_keys) == (&new.user, &new.ssh_keys) {
        return Ok(());
    }
    let mut spec = old.clone();
    (spec.user, spec.ssh_keys) = (new.user.clone(), new.ssh_keys.clone());
    let node = s.node_of(id).await?;
    if let Err(e) = node.write_cloud_init(&spec).await {
        // El nodo pudo escribirlo sin contestar a tiempo.
        let _ = node.write_cloud_init(&old).await;
        return Err(ApiError::Conflict(format!("{e:#}")));
    }
    sqlx::query("UPDATE instances SET cloud_user = ?, ssh_keys = ? WHERE id = ?")
        .bind(&new.user)
        .bind(serde_json::to_string(&new.ssh_keys).map_err(|e| ApiError::Internal(e.to_string()))?)
        .bind(id.to_string())
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// HA solo con discos compartidos (D1) o replicados en otro nodo, y con la VM apagada (D2): el agente lee la marca al
/// arrancarla, así nunca hay una VM HA encendida sin cerco.
async fn set_ha(s: &AppState, id: Uuid, ha: bool) -> Result<(), ApiError> {
    let sid = id.to_string();
    let (store, current, observed): (String, bool, String) =
        sqlx::query_as("SELECT store, ha, state FROM instances WHERE id = ?")
            .bind(&sid)
            .fetch_one(&s.pool)
            .await?;
    if ha == current {
        return Ok(());
    }
    if ha && !is_shared_store(&store) && !super::replicas::covers(s, &sid).await? {
        return Err(ApiError::Validation(vec![FieldError {
            field: "ha",
            message: "la alta disponibilidad necesita los discos en un almacén compartido, o replicar la VM en otro nodo"
                .into(),
        }]));
    }
    if from_db::<ObservedState>(&observed)? != ObservedState::Stopped {
        return Err(turn_off_first(s, id, "para cambiar la alta disponibilidad").await);
    }
    if ha && template_of(s, id).await? {
        return Err(ApiError::Conflict(
            "una plantilla no tiene alta disponibilidad".into(),
        ));
    }
    if ha {
        ensure_free_of_node(s, id, "activar la alta disponibilidad").await?;
    }
    sqlx::query("UPDATE instances SET ha = ? WHERE id = ?")
        .bind(ha)
        .bind(&sid)
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// El modelo de CPU, solo con la VM apagada: en marcha, una migración en vivo arrancaría el destino
/// con otro modelo que el origen.
async fn set_cpu(s: &AppState, id: Uuid, cpu: &str) -> Result<(), ApiError> {
    let sid = id.to_string();
    let (current, observed): (String, String) =
        sqlx::query_as("SELECT cpu, state FROM instances WHERE id = ?")
            .bind(&sid)
            .fetch_one(&s.pool)
            .await?;
    if cpu == current {
        return Ok(());
    }
    if from_db::<ObservedState>(&observed)? != ObservedState::Stopped {
        return Err(ApiError::Conflict(
            "apaga la VM para cambiar el modelo de CPU".into(),
        ));
    }
    sqlx::query("UPDATE instances SET cpu = ? WHERE id = ?")
        .bind(cpu)
        .bind(&sid)
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// El TPM, solo con la VM apagada: es parte de su hardware. Quitarlo deja su estado en el nodo.
async fn set_tpm(s: &AppState, id: Uuid, tpm: bool) -> Result<(), ApiError> {
    let sid = id.to_string();
    let (current, observed): (bool, String) =
        sqlx::query_as("SELECT tpm, state FROM instances WHERE id = ?")
            .bind(&sid)
            .fetch_one(&s.pool)
            .await?;
    if tpm == current {
        return Ok(());
    }
    if from_db::<ObservedState>(&observed)? != ObservedState::Stopped {
        return Err(ApiError::Conflict(
            "apaga la VM para poner o quitar el TPM".into(),
        ));
    }
    sqlx::query("UPDATE instances SET tpm = ? WHERE id = ?")
        .bind(tpm)
        .bind(&sid)
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// Secure Boot, solo con UEFI y con la VM apagada: cambia el firmware con el que arranca.
async fn set_secure_boot(s: &AppState, id: Uuid, on: bool) -> Result<(), ApiError> {
    let sid = id.to_string();
    let (current, firmware, observed): (bool, String, String) =
        sqlx::query_as("SELECT secure_boot, firmware, state FROM instances WHERE id = ?")
            .bind(&sid)
            .fetch_one(&s.pool)
            .await?;
    if on == current {
        return Ok(());
    }
    if from_db::<Firmware>(&firmware)? != Firmware::Uefi {
        return Err(ApiError::Validation(vec![FieldError {
            field: "secure_boot",
            message: "Secure Boot exige firmware UEFI, que se elige al crear la VM".into(),
        }]));
    }
    if from_db::<ObservedState>(&observed)? != ObservedState::Stopped {
        return Err(ApiError::Conflict(
            "apaga la VM para poner o quitar Secure Boot".into(),
        ));
    }
    sqlx::query("UPDATE instances SET secure_boot = ? WHERE id = ?")
        .bind(on)
        .bind(&sid)
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// El intercambio, también en marcha; lo demás lo lee al encenderse.
async fn set_container(s: &AppState, id: Uuid, new: &ContainerConfig) -> Result<(), ApiError> {
    let old = fetch_instance(s, id).await?.container.unwrap_or_default();
    if *new == old {
        return Ok(());
    }
    let node = s.node_of(id).await?;
    if new.swap_mb != old.swap_mb && node.observe(id).await? == ObservedState::Running {
        let change = LiveResize {
            swap_mb: Some(new.swap_mb),
            ..Default::default()
        };
        let done = node.resize_live(id, &change).await;
        done.map_err(|e| ApiError::Conflict(format!("{e:#}")))?;
    }
    sqlx::query("UPDATE instances SET container = ? WHERE id = ?")
        .bind(serde_json::to_string(new).map_err(|e| ApiError::Internal(e.to_string()))?)
        .bind(id.to_string())
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// Solo cambia el nombre en Nidal: discos, tarjetas y unidad se llaman por el id de la VM.
async fn rename(s: &AppState, id: Uuid, name: &str) -> Result<(), ApiError> {
    let mut tx = db::begin_write(&s.pool).await?;
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM instances o JOIN instances i ON i.project_id = o.project_id
                        WHERE i.id = ?1 AND o.id <> ?1 AND o.name = ?2)",
    )
    .bind(id.to_string())
    .bind(name)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(ApiError::Conflict(format!(
            "ya existe una instancia llamada {name}"
        )));
    }
    sqlx::query("UPDATE instances SET name = ? WHERE id = ?")
        .bind(name)
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    // El DNS de la red interna da los nombres.
    sync_dhcp_logged(s).await;
    Ok(())
}

/// La hora local y el orden de arranque, solo con la VM apagada: QEMU los lee al arrancar.
async fn set_boot(
    s: &AppState,
    id: Uuid,
    rtc_local: Option<bool>,
    order: Option<&Vec<String>>,
) -> Result<(), ApiError> {
    let vm = fetch_instance(s, id).await?;
    let rtc_local = rtc_local.unwrap_or(vm.rtc_local);
    let order = order.unwrap_or(&vm.boot_order);
    if (rtc_local, order) == (vm.rtc_local, &vm.boot_order) {
        return Ok(());
    }
    if vm.observed_state != ObservedState::Stopped {
        return Err(ApiError::Conflict(
            "apaga la VM para cambiar su reloj o el orden de arranque".into(),
        ));
    }
    sqlx::query("UPDATE instances SET rtc_local = ?, boot_order = ? WHERE id = ?")
        .bind(rtc_local)
        .bind(serde_json::to_string(order).map_err(|e| ApiError::Internal(e.to_string()))?)
        .bind(id.to_string())
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// La tarjeta gráfica y el balón, solo con la VM apagada: son parte de su hardware.
async fn set_devices(
    s: &AppState,
    id: Uuid,
    display: Option<Display>,
    balloon: Option<bool>,
) -> Result<(), ApiError> {
    let vm = fetch_instance(s, id).await?;
    let new = (display.unwrap_or(vm.display), balloon.unwrap_or(vm.balloon));
    if new == (vm.display, vm.balloon) {
        return Ok(());
    }
    if vm.observed_state != ObservedState::Stopped {
        return Err(ApiError::Conflict(
            "apaga la VM para cambiar la tarjeta gráfica o la devolución de la RAM libre".into(),
        ));
    }
    sqlx::query("UPDATE instances SET display = ?, balloon = ? WHERE id = ?")
        .bind(to_db(&new.0))
        .bind(new.1)
        .bind(id.to_string())
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// El límite de CPU, también en marcha. Se guarda solo si el nodo lo acepta.
async fn set_cpu_limit(s: &AppState, id: Uuid, percent: Option<u32>) -> Result<(), ApiError> {
    let vm = fetch_instance(s, id).await?;
    if vm.cpu_limit == percent {
        return Ok(());
    }
    let node = s.node_of(id).await?;
    match node.observe(id).await? {
        ObservedState::Stopped => {}
        ObservedState::Running => {
            if let Err(e) = node.set_cpu_limit(id, percent).await {
                // El nodo pudo aplicarlo sin contestar a tiempo.
                let _ = node.set_cpu_limit(id, vm.cpu_limit).await;
                return Err(ApiError::Conflict(format!("{e:#}")));
            }
        }
        _ => {
            return Err(ApiError::Conflict(
                "la VM debe estar encendida o apagada para cambiar su límite de CPU".into(),
            ));
        }
    }
    sqlx::query("UPDATE instances SET cpu_limit = ? WHERE id = ?")
        .bind(percent)
        .bind(id.to_string())
        .execute(&s.pool)
        .await?;
    Ok(())
}

fn parse_list(json: &str) -> Result<Vec<String>, ApiError> {
    serde_json::from_str(json).map_err(|e| ApiError::Internal(e.to_string()))
}

/// Los USB y las carpetas compartidas atan la VM a su nodo: son de él.
pub(crate) async fn ensure_free_of_node(
    s: &AppState,
    id: Uuid,
    what: &str,
) -> Result<(), ApiError> {
    let spec = load_spec(s, id).await?;
    let used = if !spec.usb.is_empty() {
        "dispositivos USB de su nodo: quítaselos"
    } else if !spec.folders.is_empty() {
        "carpetas compartidas de su nodo: quítaselas"
    } else {
        return Ok(());
    };
    Err(ApiError::Conflict(format!("la VM usa {used} para {what}")))
}

/// Los USB del nodo, también en marcha. Dar uno nuevo es quitárselo al nodo: exige poder cambiarlo.
async fn set_usb(s: &AppState, u: &AuthUser, id: Uuid, usb: &[String]) -> Result<(), ApiError> {
    let vm = fetch_instance(s, id).await?;
    if vm.usb == usb {
        return Ok(());
    }
    let node = s.node_of(id).await?;
    let new: Vec<&String> = usb.iter().filter(|d| !vm.usb.contains(d)).collect();
    if !new.is_empty() {
        u.require(Priv::SysModify, None)?;
        if vm.ha {
            return Err(ApiError::Conflict(
                "una VM con alta disponibilidad no puede usar los USB de un nodo".into(),
            ));
        }
        let others: Vec<(String, String)> = sqlx::query_as(
            "SELECT name, usb FROM instances WHERE id <> ?1 AND usb <> '[]'
                AND COALESCE(node_id, 'local') = (SELECT COALESCE(node_id, 'local') FROM instances WHERE id = ?1)",
        )
        .bind(id.to_string())
        .fetch_all(&s.pool)
        .await?;
        for (name, theirs) in others {
            if let Some(d) = parse_list(&theirs)?.iter().find(|d| new.contains(d)) {
                return Err(ApiError::Conflict(format!(
                    "la VM {name} ya usa el USB {d}"
                )));
            }
        }
        let host = node.usb_devices().await;
        let host = host.map_err(|e| ApiError::Conflict(format!("{e:#}")))?;
        if let Some(h) = host
            .iter()
            .find(|h| h.in_use && new.iter().any(|d| h.matches(d)))
        {
            return Err(ApiError::Conflict(format!(
                "el nodo está usando el dispositivo USB {} ({})",
                h.port, h.id
            )));
        }
    }
    match node.observe(id).await? {
        ObservedState::Stopped => {}
        ObservedState::Running => {
            if let Err(e) = node.set_usb(id, usb).await {
                // Pudo quedarse a medias, o aplicarse sin contestar a tiempo.
                let _ = node.set_usb(id, &vm.usb).await;
                return Err(ApiError::Conflict(format!("{e:#}")));
            }
        }
        _ => {
            return Err(ApiError::Conflict(
                "la VM debe estar encendida o apagada para cambiar sus USB".into(),
            ));
        }
    }
    sqlx::query("UPDATE instances SET usb = ? WHERE id = ?")
        .bind(serde_json::to_string(usb).map_err(|e| ApiError::Internal(e.to_string()))?)
        .bind(id.to_string())
        .execute(&s.pool)
        .await?;
    Ok(())
}

pub(crate) async fn template_of(s: &AppState, id: Uuid) -> Result<bool, ApiError> {
    Ok(
        sqlx::query_scalar("SELECT template FROM instances WHERE id = ?")
            .bind(id.to_string())
            .fetch_one(&s.pool)
            .await?,
    )
}

/// 409 si la VM es una plantilla con clones enlazados: tocar sus discos los estropearía
/// (docs/fase13-plan.md, D4). Con el cerrojo de la VM: al enlazar un clon también se toma.
pub(crate) async fn ensure_no_clones(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM instances WHERE linked_to = ?")
        .bind(id.to_string())
        .fetch_one(&s.pool)
        .await?;
    if n > 0 {
        return Err(ApiError::Conflict(format!(
            "la plantilla tiene {n} clones enlazados: bórralos o mueve sus discos antes"
        )));
    }
    Ok(())
}

/// Plantilla (D1, D2): con la VM apagada y sin HA; deja de arrancar sola.
async fn set_template(s: &AppState, id: Uuid, template: bool) -> Result<(), ApiError> {
    let sid = id.to_string();
    let (current, ha, observed): (bool, bool, String) =
        sqlx::query_as("SELECT template, ha, state FROM instances WHERE id = ?")
            .bind(&sid)
            .fetch_one(&s.pool)
            .await?;
    if template == current {
        return Ok(());
    }
    if from_db::<ObservedState>(&observed)? != ObservedState::Stopped {
        return Err(turn_off_first(s, id, "para cambiar si es una plantilla").await);
    }
    if template && ha {
        return Err(ApiError::Conflict(
            "quita la alta disponibilidad antes de convertirla en plantilla".into(),
        ));
    }
    if !template {
        ensure_no_clones(s, id).await?;
    }
    sqlx::query(
        "UPDATE instances SET template = ?1,
                autostart = CASE WHEN ?1 THEN 0 ELSE autostart END,
                desired_state = CASE WHEN ?1 THEN 'stopped' ELSE desired_state END
         WHERE id = ?2",
    )
    .bind(template)
    .bind(&sid)
    .execute(&s.pool)
    .await?;
    Ok(())
}

/// CPU y RAM con que arrancó la VM; las de la DB si arrancó antes de que se apuntaran.
async fn booted(s: &AppState, id: Uuid, current: &Instance) -> Result<(u32, u32), ApiError> {
    let sid = id.to_string();
    let r = sqlx::query!(
        r#"SELECT booted_vcpus AS "v?: u32", booted_memory_mb AS "m?: u32" FROM instances WHERE id = ?"#,
        sid
    )
    .fetch_one(&s.pool)
    .await?;
    Ok((
        r.v.unwrap_or(current.vcpus),
        r.m.unwrap_or(current.memory_mb),
    ))
}

/// RAM que se deja libre en un nodo: la que ya está libre y la del total que usa el sistema.
const FREE_RESERVE_MB: u64 = 256;
const HOST_RESERVE_MB: u64 = 512;

/// MiB que aún caben en un nodo. QEMU ocupa la RAM poco a poco: la memoria disponible no cuenta la
/// que una VM recién encendida todavía no ha tocado, y por eso se resta entera del total.
fn free_memory_mb(host: &nidal_common::HostCounters, live_mb: u64) -> u64 {
    let available = (host.mem_available >> 20).saturating_sub(FREE_RESERVE_MB);
    let unassigned = (host.mem_total >> 20).saturating_sub(HOST_RESERVE_MB + live_mb);
    available.min(unassigned)
}

/// MiB que se pueden dar a una VM más en `node`, que mide ahora `host`.
async fn room_for_vm(
    s: &AppState,
    node: &dyn nidal_common::NodeApi,
    host: &nidal_common::HostCounters,
) -> Result<u64, ApiError> {
    let live = node.list_live().await?;
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT id, COALESCE(booted_memory_mb, memory_mb) FROM instances")
            .fetch_all(&s.pool)
            .await?;
    let live_mb = rows
        .iter()
        .filter(|(id, _)| Uuid::parse_str(id).is_ok_and(|id| live.contains(&id)))
        .map(|(_, mb)| *mb as u64)
        .sum();
    Ok(free_memory_mb(host, live_mb))
}

#[derive(Deserialize, utoipa::IntoParams)]
struct CapacityQuery {
    /// Lo que va a usar la VM: decide qué nodo se elegiría solo.
    image: Option<String>,
    extra_iso: Option<String>,
    store: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct NodeCapacity {
    /// Id del nodo.
    node: String,
    /// El que se elegiría para la VM si no se dice ninguno.
    auto: bool,
    /// Zócalos con CPU; 0 si no se sabe.
    sockets: u32,
    /// CPUs en total, contando los hilos.
    cpus: u32,
    /// RAM del nodo, en MiB.
    memory_mb: u64,
    /// La que está libre ahora.
    memory_free_mb: u64,
    /// La que se puede dar a una VM para encenderla: sin lo reservado para el nodo ni lo prometido a las
    /// que están encendidas.
    memory_vm_mb: u64,
    /// Intercambio (swap) del nodo, en MiB: 0 si no tiene, y entonces sus contenedores tampoco.
    swap_mb: u64,
    /// Bytes libres en su disco local.
    disk_free: u64,
}

/// Lo que hay en cada nodo que responde, para elegir los recursos de una VM nueva.
#[utoipa::path(get, path = "/api/capacity", params(CapacityQuery), responses(
    (status = 200, body = Vec<NodeCapacity>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn capacity(
    State(s): State<AppState>,
    u: AuthUser,
    axum::extract::Query(q): axum::extract::Query<CapacityQuery>,
) -> Result<Json<Vec<NodeCapacity>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let some = |s: &Option<String>| s.clone().filter(|s| !s.is_empty());
    let (iso, store) = (some(&q.extra_iso), some(&q.store));
    let image = q.image.unwrap_or_default();
    let auto = auto_node(&s, &image, iso.as_deref(), store.as_deref());
    let nodes = s.all_nodes().into_iter();
    let nodes = nodes.filter(|(id, _)| s.down.since(id).is_none());
    let ask = nodes.map(|(id, node)| {
        let s = &s;
        async move {
            let all = async {
                let (info, host) = (node.host_info().await?, node.host_sample().await?);
                let room = room_for_vm(s, node.as_ref(), &host).await?;
                Ok::<_, ApiError>(NodeCapacity {
                    node: id,
                    auto: false,
                    sockets: info.sockets,
                    cpus: info.cpus,
                    memory_mb: host.mem_total >> 20,
                    memory_free_mb: host.mem_available >> 20,
                    memory_vm_mb: room,
                    swap_mb: host.swap_total >> 20,
                    disk_free: host.disk_available,
                })
            };
            // Uno que no contesta no sale.
            tokio::time::timeout(crate::ha::BEAT_TIMEOUT, all)
                .await
                .ok()?
                .ok()
        }
    });
    let (auto, all) = tokio::join!(auto, futures_util::future::join_all(ask));
    let mut out: Vec<_> = all.into_iter().flatten().collect();
    for n in &mut out {
        n.auto = n.node == auto;
    }
    Ok(Json(out))
}

/// 409 si al nodo no le quedan `need_mb`: sin memoria se cuelga el servidor entero, no solo la VM.
/// El candado se mantiene hasta que la VM arranca, para que dos a la vez no cuenten la misma RAM.
async fn reserve_memory(
    s: &AppState,
    node_id: &str,
    need_mb: u32,
) -> Result<tokio::sync::OwnedMutexGuard<()>, ApiError> {
    let guard = s
        .locks
        .lock(Uuid::parse_str(node_id).unwrap_or(Uuid::max()))
        .await;
    let node = s.nodes.read().unwrap().get(node_id).cloned();
    let node = node.ok_or_else(|| ApiError::NotFound(format!("el nodo {node_id} no existe")))?;
    let free = room_for_vm(s, node.as_ref(), &node.host_sample().await?).await?;
    if u64::from(need_mb) > free {
        return Err(ApiError::Conflict(format!(
            "no queda memoria en el nodo {}: hacen falta {} y quedan {} libres. Apaga otra VM o baja la RAM de esta",
            s.node_name(node_id).await,
            gb(need_mb.into()),
            gb(free)
        )));
    }
    Ok(guard)
}

/// El candado de la VM para una tarea larga; 409 si otra operación la tiene ocupada. Se toma antes de
/// comprobar nada y pasa a la tarea: lo comprobado (nodo, almacén, estado) sigue valiendo al empezar.
pub(crate) async fn lock_for_task(
    s: &AppState,
    id: Uuid,
) -> Result<tokio::sync::OwnedMutexGuard<()>, ApiError> {
    // La reconciliación la ocupa un instante: por eso se espera un poco.
    tokio::time::timeout(Duration::from_secs(2), s.locks.lock(id))
        .await
        .map_err(|_| {
            ApiError::Conflict("la VM tiene otra operación en curso: espera a que acabe".into())
        })
}

pub(crate) async fn node_id_of(s: &AppState, id: Uuid) -> Result<String, ApiError> {
    Ok(
        sqlx::query_scalar("SELECT node_id FROM instances WHERE id = ?")
            .bind(id.to_string())
            .fetch_one(&s.pool)
            .await?,
    )
}

/// El cortafuegos de la VM en el nodo donde va a funcionar. Si falla, solo lo apunta, como la
/// reconciliación, que lo reintenta.
async fn firewall_logged(s: &AppState, id: Uuid) {
    if let Err(e) = super::firewall::sync_node_of(s, id).await {
        tracing::error!(%id, "cortafuegos: {e:?}");
    }
}

/// Arranca la VM y apunta la CPU y RAM con que arranca, para mostrar los cambios pendientes. Una
/// hibernada sigue donde estaba, con la CPU y la RAM que ya tenía.
pub(crate) async fn boot(s: &AppState, spec: &InstanceSpec) -> Result<(), ApiError> {
    if let Some(store) = &spec.store {
        super::backup_stores::check_enabled(s, store).await?;
    }
    let node = s.node_of(spec.id).await?;
    let sid = spec.id.to_string();
    let wake = node.observe(spec.id).await? == ObservedState::Hibernated;
    let memory_mb = if wake {
        booted(s, spec.id, &fetch_instance(s, spec.id).await?)
            .await?
            .1
    } else {
        spec.memory_mb
    };
    let _memory = reserve_memory(s, &node_id_of(s, spec.id).await?, memory_mb).await?;
    firewall_logged(s, spec.id).await;
    if wake {
        node.wake(spec.id).await?;
        sqlx::query("UPDATE instances SET waiting_store = NULL WHERE id = ?")
            .bind(sid)
            .execute(&s.pool)
            .await?;
        send_stop_plan(s, spec.id).await;
        return Ok(());
    }
    node.start(spec).await?;
    send_stop_plan(s, spec.id).await;
    sqlx::query(
        "UPDATE instances SET booted_vcpus = ?, booted_memory_mb = ?, waiting_store = NULL WHERE id = ?",
    )
    .bind(spec.vcpus)
    .bind(spec.memory_mb)
    .bind(sid)
    .execute(&s.pool)
    .await?;
    Ok(())
}

/// CPU, RAM y disco: con la VM apagada se guardan para el próximo arranque; encendida, lo que se
/// pueda en caliente y el resto queda pendiente del reinicio.
async fn update_resources(
    s: &AppState,
    id: Uuid,
    req: &UpdateInstanceRequest,
) -> Result<(), ApiError> {
    let observed = s.node_of(id).await?.observe(id).await?;
    let current = fetch_instance(s, id).await?;
    let disk_gb = req.disk_gb.unwrap_or(current.disk_gb);
    if disk_gb < current.disk_gb {
        return Err(ApiError::Validation(vec![FieldError {
            field: "disk_gb",
            message: format!(
                "el disco solo puede crecer (ahora tiene {} GB)",
                current.disk_gb
            ),
        }]));
    }
    if disk_gb > current.disk_gb {
        ensure_no_clones(s, id).await?;
    }
    // qemu-img no agranda un qcow2 con instantáneas internas.
    if disk_gb > current.disk_gb && super::snapshots::count(s, id).await? > 0 {
        return Err(ApiError::Conflict(
            "borra las instantáneas de la VM antes de agrandar su disco".into(),
        ));
    }
    let (vcpus, memory_mb) = (
        req.vcpus.unwrap_or(current.vcpus),
        req.memory_mb.unwrap_or(current.memory_mb),
    );
    super::quota::check(
        s,
        super::quota::Usage {
            vcpus: vcpus.saturating_sub(current.vcpus).into(),
            memory_mb: memory_mb.saturating_sub(current.memory_mb).into(),
            disk_gb: (disk_gb - current.disk_gb).into(),
        },
    )
    .await?;
    match observed {
        // CPU y RAM los lee el próximo arranque desde la DB.
        ObservedState::Stopped => {
            if disk_gb > current.disk_gb {
                s.node_of(id).await?.resize_disk(id, disk_gb).await?;
            }
        }
        ObservedState::Running => {
            // Se compara con lo que tiene la VM en marcha, no con lo guardado: puede haber cambios
            // pendientes. Lo que no se aplica en caliente (reducir, RAM fuera de bloque) espera
            // al próximo arranque.
            let (b_vcpus, b_mem) = booted(s, id, &current).await?;
            let container = current.container.is_some();
            if container && disk_gb > current.disk_gb {
                return Err(ApiError::Conflict(
                    "apaga el contenedor para ampliar su disco".into(),
                ));
            }
            let change = if container {
                LiveResize {
                    vcpus: (vcpus != b_vcpus).then_some(vcpus),
                    memory_mb: (memory_mb != b_mem).then_some(memory_mb),
                    ..Default::default()
                }
            } else {
                LiveResize {
                    vcpus: (vcpus > b_vcpus).then_some(vcpus),
                    // Con carpetas compartidas la RAM es fija.
                    memory_mb: (memory_mb > b_mem
                        && (memory_mb - b_mem) % MEM_STEP_MB == 0
                        && current.folders.is_empty())
                    .then_some(memory_mb),
                    disk_gb: (disk_gb > current.disk_gb).then_some(disk_gb),
                    swap_mb: None,
                }
            };
            // shortcut: si falla a medias (p. ej. CPU sí, RAM no) la DB no cambia y el próximo
            // arranque vuelve a lo guardado; reintentar completa lo que faltó.
            if change != LiveResize::default() {
                let _memory = match change.memory_mb {
                    Some(mb) if mb > b_mem => {
                        Some(reserve_memory(s, &node_id_of(s, id).await?, mb - b_mem).await?)
                    }
                    _ => None,
                };
                s.node_of(id)
                    .await?
                    .resize_live(id, &change)
                    .await
                    .map_err(|e| ApiError::Conflict(format!("{e:#}")))?;
                let sid = id.to_string();
                sqlx::query!(
                    "UPDATE instances SET booted_vcpus = COALESCE(?, booted_vcpus),
                                          booted_memory_mb = COALESCE(?, booted_memory_mb)
                     WHERE id = ?",
                    change.vcpus,
                    change.memory_mb,
                    sid
                )
                .execute(&s.pool)
                .await?;
            }
        }
        other => {
            return Err(ApiError::Conflict(format!(
                "la VM debe estar encendida o apagada para cambiar sus recursos (ahora: {other:?})"
            )));
        }
    }
    let (sid, size_bytes) = (id.to_string(), i64::from(disk_gb) << 30);
    let mut tx = s.pool.begin().await?;
    sqlx::query!(
        "UPDATE instances SET vcpus = ?, memory_mb = ?, disk_gb = ? WHERE id = ?",
        vcpus,
        memory_mb,
        disk_gb,
        sid
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE volumes SET size_bytes = ? WHERE instance_id = ? AND slot = 0",
        size_bytes,
        sid
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[utoipa::path(post, path = "/api/instances", request_body = CreateInstanceRequest, responses(
    (status = 201, body = Instance),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "La imagen o el almacén no existen"),
    (status = 409, description = "Nombre o número en uso, sin IPs libres o sin memoria en el nodo"),
))]
async fn create_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CreateInstanceRequest>,
) -> Result<(StatusCode, Json<Instance>), ApiError> {
    u.require(Priv::VmAllocate, None)?;
    validate(&req).map_err(ApiError::Validation)?;
    create(&s, &u, req, None).await
}

pub(crate) struct NewContainer {
    pub config: ContainerConfig,
    pub root_hash: Option<String>,
}

/// Da de alta una VM o, con `container`, un contenedor; `req` ya está comprobada.
pub(crate) async fn create(
    s: &AppState,
    u: &AuthUser,
    req: CreateInstanceRequest,
    container: Option<NewContainer>,
) -> Result<(StatusCode, Json<Instance>), ApiError> {
    let project = project();
    let img = sqlx::query!(
        r#"SELECT id AS "id!", format AS "format!" FROM images WHERE project_id = ? AND name = ?"#,
        project,
        req.image
    )
    .fetch_optional(&s.pool)
    .await?
    .ok_or_else(|| ApiError::NotFound(format!("imagen {} no encontrada", req.image)))?;
    let image_id = img.id;
    let format = from_db::<ImageFormat>(&img.format)?;
    let from_iso = format == ImageFormat::Iso;
    if (format == ImageFormat::Container) != container.is_some() {
        return Err(ApiError::Validation(vec![FieldError {
            field: "image",
            message: "las plantillas de contenedor son solo para contenedores, y al revés".into(),
        }]));
    }
    // Sin claves, una imagen de disco arranca sin cloud-init (p. ej. un disco importado de
    // VMware): la IP fija en la red local la aplicaría cloud-init, así que no se puede pedir.
    if !from_iso && container.is_none() && req.ssh_keys.is_empty() && req.ip.is_some() {
        return Err(ApiError::Validation(vec![FieldError {
            field: "ip",
            message: "sin claves SSH no hay cloud-init que aplique la IP fija: añade una clave o configura la IP dentro de la VM".into(),
        }]));
    }
    let extra_iso_id = match &req.extra_iso {
        Some(n) => Some(iso_id(s, n, "extra_iso").await?),
        None => None,
    };
    // Desde una ISO la propia imagen es el CD de arranque; usuario y claves no se usan.
    let cdrom0_id = from_iso.then(|| image_id.clone());
    let backing_id = (!from_iso).then(|| image_id.clone());

    let id = Uuid::new_v4();
    let sid = id.to_string();
    let name = req
        .name
        .clone()
        .unwrap_or_else(|| format!("vm-{}", &id.simple().to_string()[..6]));
    let disk_gb = req.disk_gb.unwrap_or(if from_iso {
        DEFAULT_ISO_DISK_GB
    } else {
        DEFAULT_DISK_GB
    });
    let user = if from_iso {
        String::new()
    } else {
        req.user.clone().unwrap_or_else(|| DEFAULT_USER.into())
    };
    let firmware = to_db(&req.firmware.unwrap_or(Firmware::Bios));
    let keys: &[String] = if from_iso { &[] } else { &req.ssh_keys };
    let ssh_keys = serde_json::to_string(keys).map_err(|e| ApiError::Internal(e.to_string()))?;
    let created = now();
    let autostart = req.autostart.unwrap_or(true);
    let disk_bus = to_db(&req.disk_bus.unwrap_or_default());
    let nic_model = to_db(&req.nic_model.unwrap_or_default());
    super::quota::check(
        s,
        super::quota::Usage {
            vcpus: req.vcpus.into(),
            memory_mb: req.memory_mb.into(),
            disk_gb: u64::from(disk_gb)
                + req
                    .data_disks
                    .iter()
                    .map(|d| u64::from(d.size_gb))
                    .sum::<u64>(),
        },
    )
    .await?;
    let tags = serde_json::to_string(&req.tags).map_err(|e| ApiError::Internal(e.to_string()))?;
    let node_id = choose_node(s, &req).await?;
    let store = req.store.clone().unwrap_or_else(|| "local".into());
    check_disk_store(s, &node_id, &store).await?;

    // El candado global serializa las altas: IPAM lee y luego escribe.
    {
        let _creating = s.locks.lock(Uuid::nil()).await;
        let mut tx = db::begin_write(&s.pool).await?;
        if sqlx::query_scalar!(
            "SELECT 1 AS \"x!: i64\" FROM instances WHERE project_id = ? AND name = ?",
            project,
            name
        )
        .fetch_optional(&mut *tx)
        .await?
        .is_some()
        {
            return Err(ApiError::Conflict(format!(
                "ya existe una instancia llamada {name}"
            )));
        }
        let net_name = req.network.as_deref().unwrap_or("default");
        let net = sqlx::query!(
            r#"SELECT id AS "id!", kind AS "kind!" FROM networks WHERE project_id = ? AND name = ?"#,
            project,
            net_name
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("la red {net_name} no existe")))?;
        // En una red puente la IP la da el router de la red física, salvo que se pida una fija.
        let (ip, prefix, gateway) = if net.kind == "nat" {
            if req.ip.is_some() {
                return Err(super::nics::nat_ip_error(net_name));
            }
            let ip = super::nics::free_ip(&mut tx, &net.id, net_name).await?;
            (Some(ip), None, None)
        } else if let (Some(cidr), Some(gw)) = (&req.ip, &req.gateway) {
            let (addr, prefix) =
                super::nics::fixed_ip(&mut tx, (&net.id, net_name), cidr, &sid).await?;
            (Some(addr), prefix, Some(gw.clone()))
        } else {
            (None, None, None)
        };
        let mac = super::options::new_mac(&mut tx).await?;

        sqlx::query!(
            "INSERT INTO instances (id, project_id, name, vcpus, memory_mb, firmware, image_id, disk_gb, cloud_user, ssh_keys, cdrom0_image_id, cdrom1_image_id, desired_state, observed_state, created_at, autostart, disk_bus, nic_model)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'stopped', 'stopped', ?, ?, ?, ?)",
            sid, project, name, req.vcpus, req.memory_mb, firmware, image_id, disk_gb, user, ssh_keys, cdrom0_id, extra_iso_id, created, autostart, disk_bus, nic_model
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE instances SET node_id = ?, store = ?, cpu = ?, tpm = ?, secure_boot = ?, guest_agent = ?, tags = ?, start_order = ?, ha = ?, rtc_local = ?, shutdown_timeout = COALESCE(?, shutdown_timeout) WHERE id = ?")
            .bind(&node_id)
            .bind(&store)
            .bind(req.cpu.as_deref().unwrap_or("host"))
            .bind(req.tpm)
            .bind(req.secure_boot)
            .bind(req.guest_agent.unwrap_or(true))
            .bind(&tags)
            .bind(req.start_order.unwrap_or(0))
            .bind(req.ha)
            .bind(req.rtc_local)
            .bind(req.shutdown_timeout)
            .bind(&sid)
            .execute(&mut *tx)
            .await?;
        if let Some(ct) = &container {
            let json = serde_json::to_string(&ct.config);
            sqlx::query("UPDATE instances SET container = ? WHERE id = ?")
                .bind(json.map_err(|e| ApiError::Internal(e.to_string()))?)
                .bind(&sid)
                .execute(&mut *tx)
                .await?;
        }
        give_number(&mut tx, &sid, req.number).await?;
        let (vol_id, nic_id) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
        let (vol_path, vol_size) = (
            format!("instances/{sid}/disk0.qcow2"),
            i64::from(disk_gb) << 30,
        );
        sqlx::query!(
            "INSERT INTO volumes (id, project_id, instance_id, path, size_bytes, backing_image_id) VALUES (?, ?, ?, ?, ?, ?)",
            vol_id, project, sid, vol_path, vol_size, backing_id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "INSERT INTO nics (id, project_id, instance_id, network_id, mac, ip, prefix, gateway) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            nic_id, project, sid, net.id, mac, ip, prefix, gateway
        )
        .execute(&mut *tx)
        .await?;
        for (slot, nic) in (1..).zip(&req.extra_nics) {
            let model = to_db(&nic.model);
            super::nics::insert_nic(&mut tx, &sid, &nic.network, slot, &model, false).await?;
        }
        tx.commit().await?;
    }

    let _guard = s.locks.lock(id).await;
    let started = async {
        let mut spec = load_spec(s, id).await?;
        spec.root_hash = container.and_then(|ct| ct.root_hash);
        s.node_of(id).await?.create_instance(&spec).await?;
        for disk in &req.data_disks {
            super::disks::add(s, id, disk.size_gb, false).await?;
        }
        // Antes de arrancar: una VM de ISO pide DHCP nada más encenderse.
        sync_dhcp_logged(s).await;
        if !req.start.unwrap_or(true) {
            return Ok(());
        }
        // Se vuelve a leer: la primera no llevaba los discos de datos.
        boot(s, &load_spec(s, id).await?).await?;
        refresh(s, id, Some(DesiredState::Running)).await
    }
    .await;
    if let Err(e) = started {
        // Compensación: nada de lo creado debe quedar a medias.
        let _ = s.node_of(id).await?.delete_instance(id).await;
        sqlx::query!("DELETE FROM instances WHERE id = ?", sid)
            .execute(&s.pool)
            .await?;
        sync_dhcp_logged(s).await;
        return Err(e);
    }
    history::record(s, id, Some(u), "create", &Ok::<(), ApiError>(())).await;
    Ok((StatusCode::CREATED, Json(fetch_instance(s, id).await?)))
}

#[utoipa::path(post, path = "/api/instances/{id}/start", params(("id" = String, Path, description = "UUID, número o nombre")), responses(
    (status = 200, body = Instance),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Ya está en ejecución o no queda memoria en el nodo"),
))]
async fn start_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<Instance>, ApiError> {
    let id = resolve_any(&s, &u, &key, Priv::VmPowerMgmt).await?;
    let _guard = s.locks.lock(id).await;
    let r = async {
        if !s.node_of(id).await?.observe(id).await?.is_off() {
            return Err(ApiError::Conflict(
                "la instancia ya está en ejecución".into(),
            ));
        }
        if template_of(&s, id).await? {
            return Err(ApiError::Conflict(
                "es una plantilla: clónala o quítale la marca para encenderla".into(),
            ));
        }
        boot(&s, &load_spec(&s, id).await?).await?;
        refresh(&s, id, Some(DesiredState::Running)).await
    }
    .await;
    history::record(&s, id, Some(&u), "start", &r).await;
    r?;
    Ok(Json(fetch_instance(&s, id).await?))
}

#[derive(Deserialize, ToSchema, Default)]
struct StopRequest {
    /// Apagado inmediato (como cortar la corriente) en vez de ACPI. Con la VM hibernada, descarta la
    /// memoria guardada.
    #[serde(default)]
    force: bool,
}

/// Apaga la VM: por ACPI (409 si el invitado no lo hace a tiempo) o cortando la corriente.
async fn power_off(s: &AppState, id: Uuid, force: bool) -> Result<(), ApiError> {
    let node = s.node_of(id).await?;
    if node.observe(id).await? == ObservedState::Hibernated {
        if !force {
            return Err(ApiError::Conflict(
                "la VM está hibernada: enciéndela, o usa force para descartar su memoria".into(),
            ));
        }
        return Ok(node.discard_hibernation(id).await?);
    }
    if force {
        return Ok(node.destroy(id).await?);
    }
    let secs: u32 = sqlx::query_scalar("SELECT shutdown_timeout FROM instances WHERE id = ?")
        .bind(id.to_string())
        .fetch_one(&s.pool)
        .await?;
    let cut = Arc::new(Notify::new());
    s.stopping.lock().unwrap().insert(id, cut.clone());
    let r = async {
        let mut asked = node.shutdown(id, Duration::from_secs(secs.into()));
        tokio::select! {
            r = &mut asked => r,
            _ = cut.notified() => {
                node.destroy(id).await?;
                // El agente aún la mira: que termine antes de que nadie la vuelva a encender.
                asked.await
            }
        }
    }
    .await;
    s.stopping.lock().unwrap().remove(&id);
    r.map_err(|e| {
        if e.downcast_ref::<ShutdownTimeout>().is_some() {
            ApiError::Conflict(format!("el invitado no se apagó en {secs} s; usa force"))
        } else {
            e.into()
        }
    })
}

/// 409 si la VM no está en marcha: una pausada no atiende a un reinicio.
pub(crate) async fn ensure_running(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    if s.node_of(id).await?.observe(id).await? != ObservedState::Running {
        return Err(ApiError::Conflict(
            "la VM no está en marcha: enciéndela o reanúdala".into(),
        ));
    }
    Ok(())
}

#[utoipa::path(post, path = "/api/instances/{id}/stop", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = Option<StopRequest>, responses(
    (status = 200, body = Instance),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El invitado no se apagó en su plazo (`shutdown_timeout`), o la VM está hibernada; usar force"),
))]
async fn stop_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    body: Option<Json<StopRequest>>,
) -> Result<Json<Instance>, ApiError> {
    let force = body.is_some_and(|Json(b)| b.force);
    let id = resolve_any(&s, &u, &key, Priv::VmPowerMgmt).await?;
    if force && let Some(cut) = s.stopping.lock().unwrap().get(&id) {
        cut.notify_one();
    }
    let _guard = s.locks.lock(id).await;
    let r = async {
        power_off(&s, id, force).await?;
        refresh(&s, id, Some(DesiredState::Stopped)).await
    }
    .await;
    let action = if force { "force_stop" } else { "stop" };
    history::record(&s, id, Some(&u), action, &r).await;
    r?;
    Ok(Json(fetch_instance(&s, id).await?))
}

#[utoipa::path(post, path = "/api/instances/{id}/pause", params(("id" = String, Path, description = "UUID, número o nombre")), responses(
    (status = 200, body = Instance),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn pause_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<Instance>, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmPowerMgmt).await?;
    let _guard = s.locks.lock(id).await;
    let r = async {
        s.node_of(id).await?.pause(id).await?;
        refresh(&s, id, None).await
    }
    .await;
    history::record(&s, id, Some(&u), "pause", &r).await;
    r?;
    Ok(Json(fetch_instance(&s, id).await?))
}

#[utoipa::path(post, path = "/api/instances/{id}/resume", params(("id" = String, Path, description = "UUID, número o nombre")), responses(
    (status = 200, body = Instance),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn resume_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<Instance>, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmPowerMgmt).await?;
    let _guard = s.locks.lock(id).await;
    let r = async {
        s.node_of(id).await?.resume(id).await?;
        refresh(&s, id, None).await
    }
    .await;
    history::record(&s, id, Some(&u), "resume", &r).await;
    r?;
    Ok(Json(fetch_instance(&s, id).await?))
}

/// Apaga la VM y la vuelve a encender, así que aplica los cambios pendientes de CPU y RAM.
#[utoipa::path(post, path = "/api/instances/{id}/reboot", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = Option<StopRequest>, responses(
    (status = 200, body = Instance),
    (status = 400, description = "La RAM pendiente no cabe en el nodo; la VM sigue en marcha"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "No está en marcha, o el invitado no se apagó en su plazo (`shutdown_timeout`); usar force"),
))]
async fn reboot_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    body: Option<Json<StopRequest>>,
) -> Result<Json<Instance>, ApiError> {
    let force = body.is_some_and(|Json(b)| b.force);
    let id = resolve_any(&s, &u, &key, Priv::VmPowerMgmt).await?;
    let _guard = s.locks.lock(id).await;
    let r = async {
        ensure_running(&s, id).await?;
        // Lo que puede impedir el arranque se mira antes de apagarla.
        let spec = load_spec(&s, id).await?;
        let (_, booted_mb) = booted(&s, id, &fetch_instance(&s, id).await?).await?;
        if spec.memory_mb > booted_mb {
            let extra = spec.memory_mb - booted_mb;
            reserve_memory(&s, &node_id_of(&s, id).await?, extra)
                .await
                .map_err(|e| match e {
                    // El 409 queda para «no se apagó», que se arregla con `force`.
                    ApiError::Conflict(message) => ApiError::Validation(vec![FieldError {
                        field: "memory_mb",
                        message,
                    }]),
                    e => e,
                })?;
        }
        power_off(&s, id, force).await?;
        if let Err(e) = boot(&s, &spec).await {
            // Quedó apagada: que la ficha lo diga ya, y que no se dé por encendida.
            let _ = refresh(&s, id, Some(DesiredState::Stopped)).await;
            return Err(e);
        }
        refresh(&s, id, Some(DesiredState::Running)).await
    }
    .await;
    history::record(&s, id, Some(&u), "reboot", &r).await;
    r?;
    Ok(Json(fetch_instance(&s, id).await?))
}

/// Reinicio en seco, como el botón de reset. No aplica los cambios pendientes.
#[utoipa::path(post, path = "/api/instances/{id}/reset", params(("id" = String, Path, description = "UUID, número o nombre")), responses(
    (status = 200, body = Instance),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "No está en marcha"),
))]
async fn reset_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<Instance>, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmPowerMgmt).await?;
    let _guard = s.locks.lock(id).await;
    let r = async {
        ensure_running(&s, id).await?;
        s.node_of(id).await?.reset(id).await?;
        refresh(&s, id, None).await
    }
    .await;
    history::record(&s, id, Some(&u), "reset", &r).await;
    r?;
    Ok(Json(fetch_instance(&s, id).await?))
}

/// Guarda la memoria de la VM en el disco y la apaga; `start` la deja donde estaba.
#[utoipa::path(post, path = "/api/instances/{id}/hibernate", params(("id" = String, Path, description = "UUID, número o nombre")), responses(
    (status = 202, body = TaskRef, description = "Tarea `vm_hibernate` en curso; si falla, la VM sigue en marcha"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "No está en marcha, o tiene otra operación en curso"),
))]
async fn hibernate_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmPowerMgmt).await?;
    let guard = lock_for_task(&s, id).await?;
    ensure_running(&s, id).await?;
    ensure_free_of_node(&s, id, "hibernarla").await?;
    let (state, user, node) = (s.clone(), u.user_id.clone(), s.node_of(id).await?);
    let spec = load_spec(&s, id).await?;
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "vm_hibernate",
        Some(&id.to_string()),
        move |progress| {
            Box::pin(async move {
                let _guard = guard;
                let r = node.hibernate(&spec, progress).await;
                let desired = r.is_ok().then_some(DesiredState::Stopped);
                if let Err(e) = refresh(&state, id, desired).await {
                    tracing::error!(%id, "estado tras hibernar: {e:?}");
                }
                let err = r.as_ref().err().map(|e| format!("{e:#}"));
                history::record_as(&state, id, Some(&user), "hibernate", err).await;
                r
            })
        },
    )
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(TaskRef {
            task_id: task.to_string(),
        }),
    ))
}

#[derive(Deserialize, ToSchema)]
struct CdromRequest {
    /// Nombre de la ISO, o `null` para expulsar el disco.
    iso: Option<String>,
}

#[utoipa::path(put, path = "/api/instances/{id}/cdroms/{slot}",
    params(("id" = String, Path, description = "UUID, número o nombre"), ("slot" = u8, Path, description = "Ranura de CD: 0 o 1")),
    request_body = CdromRequest, responses(
    (status = 200, body = Instance),
    (status = 400, description = "Ranura o ISO no válidas"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "La instancia o la ISO no existen"),
    (status = 409, description = "La VM está hibernada"),
))]
async fn set_cdrom(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, slot)): Path<(String, u8)>,
    Json(req): Json<CdromRequest>,
) -> Result<Json<Instance>, ApiError> {
    if slot > 1 {
        return Err(ApiError::Validation(vec![FieldError {
            field: "slot",
            message: "la ranura debe ser 0 o 1".into(),
        }]));
    }
    let id = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    let _guard = s.locks.lock(id).await;
    let r = async {
        let iso = match &req.iso {
            Some(n) => Some(iso_id(&s, n, "iso").await?),
            None => None,
        };
        // Con la VM viva el cambio es inmediato; parada, se aplica en el próximo arranque.
        let observed = s.node_of(id).await?.observe(id).await?;
        if observed == ObservedState::Hibernated {
            return Err(ApiError::Conflict(
                "la VM está hibernada: enciéndela para cambiar el CD".into(),
            ));
        }
        if matches!(observed, ObservedState::Running | ObservedState::Paused) {
            s.node_of(id)
                .await?
                .change_cdrom(id, slot, req.iso.as_deref())
                .await?;
        }
        let sid = id.to_string();
        if slot == 0 {
            sqlx::query!(
                "UPDATE instances SET cdrom0_image_id = ? WHERE id = ?",
                iso,
                sid
            )
            .execute(&s.pool)
            .await?;
        } else {
            sqlx::query!(
                "UPDATE instances SET cdrom1_image_id = ? WHERE id = ?",
                iso,
                sid
            )
            .execute(&s.pool)
            .await?;
        }
        Ok::<(), ApiError>(())
    }
    .await;
    history::record(&s, id, Some(&u), "cdrom", &r).await;
    r?;
    Ok(Json(fetch_instance(&s, id).await?))
}

#[derive(Deserialize, ToSchema)]
struct SaveImageRequest {
    /// Nombre de la imagen qcow2 resultante.
    name: String,
}

#[utoipa::path(post, path = "/api/instances/{id}/save-image", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = SaveImageRequest, responses(
    (status = 202, body = TaskRef, description = "Tarea `disk_clone` en curso"),
    (status = 400, description = "Nombre no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "La VM no está parada o la imagen ya existe"),
))]
async fn save_image(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<SaveImageRequest>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    if !is_image_name(&req.name) || is_iso_name(&req.name) {
        return Err(ApiError::Validation(vec![FieldError {
            field: "name",
            message: "nombre de imagen no válido (letras, números, . _ -; sin .iso ni .ct)".into(),
        }]));
    }
    u.require(Priv::DatastoreAllocate, None)?;
    let id = resolve_as(&s, &u, &key, Priv::VmAudit).await?;
    // El disco de una VM no puede pasar por plantilla, que se monta en el nodo; ni al revés.
    let container = is_container(&s, id).await?;
    if is_container_image(&req.name) != container {
        return Err(ApiError::Validation(vec![FieldError {
            field: "name",
            message: if container {
                "el nombre de una plantilla de contenedor acaba en .ct".into()
            } else {
                "el nombre no puede acabar en .ct: es el de las plantillas de contenedor".into()
            },
        }]));
    }
    let project = project();
    let taken = sqlx::query_scalar!(
        r#"SELECT 1 AS "x!: i64" FROM images WHERE project_id = ? AND name = ?"#,
        project,
        req.name
    )
    .fetch_optional(&s.pool)
    .await?;
    if taken.is_some() {
        return Err(ApiError::Conflict(format!(
            "la imagen {} ya existe",
            req.name
        )));
    }
    let guard = lock_for_task(&s, id).await?;
    let node = s.node_of(id).await?;
    if node.observe(id).await? != ObservedState::Stopped {
        return Err(ApiError::Conflict("la instancia debe estar parada".into()));
    }
    let (state, name) = (s.clone(), req.name.clone());
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "disk_clone",
        Some(&id.to_string()),
        move |progress| {
            Box::pin(async move {
                // Mientras copia, nadie arranca la VM.
                let _guard = guard;
                node.clone_disk(id, &name, progress).await?;
                reconcile::sync_images(&state)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e:?}"))
            })
        },
    )
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(TaskRef {
            task_id: task.to_string(),
        }),
    ))
}

#[derive(Deserialize, ToSchema)]
struct MoveStoreRequest {
    /// `local` (la carpeta del nodo), el nombre de un almacén NFS (`GET /api/backup-stores`) o un pool
    /// de volúmenes finos del nodo de la VM (`GET /api/thin-pools`).
    store: String,
}

#[utoipa::path(post, path = "/api/instances/{id}/move-store", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = MoveStoreRequest, responses(
    (status = 202, body = TaskRef, description = "Tarea `vm_move_store` en curso"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "La VM o el almacén no existen"),
    (status = 409, description = "La VM no está parada, ya está en ese almacén, tiene HA y se pide un almacén de un solo nodo, es una plantilla con clones enlazados o es un clon enlazado con instantáneas"),
))]
/// Mueve los discos de una VM apagada entre la carpeta local de su nodo, sus pools de volúmenes
/// finos y los almacenes NFS (docs/fase11-plan.md y docs/fase41-plan.md).
async fn move_store(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<MoveStoreRequest>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    let id = resolve_any(&s, &u, &key, Priv::VmConfig).await?;
    let sid = id.to_string();
    let guard = lock_for_task(&s, id).await?;
    let (current, ha, linked, node_id): (String, bool, bool, String) = sqlx::query_as(
        "SELECT store, ha, linked_to IS NOT NULL, COALESCE(node_id, 'local') FROM instances WHERE id = ?",
    )
    .bind(&sid)
    .fetch_one(&s.pool)
    .await?;
    check_disk_store(&s, &node_id, &req.store).await?;
    if current == req.store {
        return Err(ApiError::Conflict(format!(
            "los discos ya están en {}",
            req.store
        )));
    }
    if ha && !is_shared_store(&req.store) {
        return Err(ApiError::Conflict(
            "quita la alta disponibilidad antes de traer los discos al nodo".into(),
        ));
    }
    ensure_no_clones(&s, id).await?;
    if linked && super::snapshots::count(&s, id).await? > 0 {
        return Err(ApiError::Conflict(
            "borra las instantáneas antes de mover un clon enlazado: el disco viaja aplanado"
                .into(),
        ));
    }
    let node = s.node_of(id).await?;
    if node.observe(id).await? != ObservedState::Stopped {
        return Err(ApiError::Conflict("la instancia debe estar parada".into()));
    }
    let (state, store) = (s.clone(), req.store);
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "vm_move_store",
        Some(&sid),
        move |progress| {
            Box::pin(async move {
                // Mientras copia, nadie arranca la VM.
                let _guard = guard;
                // Entre un pool y un NFS se pasa por el disco local: si falla el segundo tramo, los
                // discos se quedan ahí y así consta.
                let stop = is_thin_pool(&current) != is_thin_pool(&store)
                    && current != "local"
                    && store != "local";
                let stops = stop.then_some("local").into_iter().chain([store.as_str()]);
                let limit = options::limit(&state.pool, Copies::Move, None).await?;
                for store in stops {
                    let to = (store != "local").then_some(store);
                    node.move_disks(id, to, limit, progress.clone()).await?;
                    sqlx::query("UPDATE instances SET store = ?, linked_to = NULL WHERE id = ?")
                        .bind(store)
                        .bind(id.to_string())
                        .execute(&state.pool)
                        .await?;
                }
                Ok(())
            })
        },
    )
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(TaskRef {
            task_id: task.to_string(),
        }),
    ))
}

#[derive(Deserialize, ToSchema)]
struct CloneRequest {
    /// Nombre de la VM nueva.
    name: String,
    /// Nodo donde nace (`GET /api/nodes`); sin él, el de la origen. Otro nodo exige que los discos
    /// estén en un almacén compartido.
    node: Option<String>,
    /// Clon enlazado: sus discos se apoyan en los de la origen, que debe ser una plantilla, en vez
    /// de copiarlos.
    #[serde(default)]
    linked: bool,
}

#[utoipa::path(post, path = "/api/instances/{id}/clone", params(("id" = String, Path, description = "UUID, número o nombre de la VM origen")),
    request_body = CloneRequest, responses(
    (status = 202, body = TaskRef, description = "Tarea `vm_clone` en curso"),
    (status = 400, description = "Nombre no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "La VM o el nodo no existen"),
    (status = 409, description = "La VM origen está en error o no es una plantilla (enlazado), el nombre está en uso, no quedan IPs o, hacia otro nodo, los discos no son compartidos o le falta una imagen"),
))]
/// Clonado de una VM (plantilla o no) en su mismo almacén: copia CPU, RAM, firmware, buses,
/// discos, tarjetas (con MAC nuevas e IP nueva en la red interna) y cortafuegos; las instantáneas
/// no (docs/fase12-plan.md). Con la VM encendida, los discos son los de un mismo instante y la
/// VM no se para: se congela un momento si tiene Guest Agent y, si no, quedan como tras un corte de
/// luz (docs/fase17-plan.md).
async fn clone_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<CloneRequest>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::VmAllocate, None)?;
    let src = resolve_as(&s, &u, &key, Priv::VmAudit).await?;
    if !nidal_common::is_hostname(&req.name) {
        return Err(ApiError::Validation(vec![FieldError {
            field: "name",
            message: "nombre no válido: letras, números y guiones".into(),
        }]));
    }
    // Enlazar y tocar los discos de la plantilla se excluyen (`ensure_no_clones`).
    let _linking = match req.linked {
        true => Some(s.locks.lock(src).await),
        false => None,
    };
    if req.linked && !template_of(&s, src).await? {
        return Err(ApiError::Conflict(
            "un clon enlazado sale de una plantilla: márcala antes como plantilla".into(),
        ));
    }
    let (ssrc, project) = (src.to_string(), project());
    let node = s.node_of(src).await?;
    if node.observe(src).await? == ObservedState::Error {
        return Err(ApiError::Conflict("la VM origen está en error".into()));
    }
    let (current, store): (String, String) =
        sqlx::query_as("SELECT COALESCE(node_id, 'local'), store FROM instances WHERE id = ?")
            .bind(&ssrc)
            .fetch_one(&s.pool)
            .await?;
    let dest = match req.node {
        Some(to) if to != current => {
            let dest = s.nodes.read().unwrap().get(&to).cloned();
            let dest = dest.ok_or_else(|| ApiError::NotFound(format!("el nodo {to} no existe")))?;
            if !is_shared_store(&store) {
                return Err(ApiError::Conflict(
                    "clonar en otro nodo exige los discos en un almacén compartido".into(),
                ));
            }
            ensure_images(
                dest.as_ref(),
                &s.node_name(&to).await,
                &load_spec(&s, src).await?,
            )
            .await?;
            Some((to, dest))
        }
        _ => None,
    };
    let (vcpus, memory_mb, bytes): (i64, i64, i64) = sqlx::query_as(
        "SELECT vcpus, memory_mb, (SELECT COALESCE(SUM(size_bytes), 0) FROM volumes WHERE instance_id = i.id)
         FROM instances i WHERE id = ?",
    )
    .bind(&ssrc)
    .fetch_one(&s.pool)
    .await?;
    super::quota::check(
        &s,
        super::quota::Usage {
            vcpus: vcpus as u64,
            memory_mb: memory_mb as u64,
            disk_gb: (bytes >> 30) as u64,
        },
    )
    .await?;

    let id = Uuid::new_v4();
    let sid = id.to_string();
    {
        // Como al crear: IPAM lee y luego escribe.
        let _creating = s.locks.lock(Uuid::nil()).await;
        let mut tx = db::begin_write(&s.pool).await?;
        if sqlx::query_scalar::<_, i64>("SELECT 1 FROM instances WHERE project_id = ? AND name = ?")
            .bind(&project)
            .bind(&req.name)
            .fetch_optional(&mut *tx)
            .await?
            .is_some()
        {
            return Err(ApiError::Conflict(format!(
                "ya existe una instancia llamada {}",
                req.name
            )));
        }
        sqlx::query(
            "INSERT INTO instances (id, project_id, name, vcpus, memory_mb, firmware, image_id, disk_gb, cloud_user, ssh_keys,
                desired_state, observed_state, created_at, cdrom0_image_id, cdrom1_image_id, notes, tags, autostart,
                start_order, disk_bus, nic_model, firewall, node_id, store, cpu, tpm, secure_boot, guest_agent,
                display, balloon, cpu_limit, rtc_local, boot_order, start_delay, shutdown_timeout, container, linked_to)
             SELECT ?, project_id, ?, vcpus, memory_mb, firmware, image_id, disk_gb, cloud_user, ssh_keys,
                'stopped', 'stopped', ?, cdrom0_image_id, cdrom1_image_id, notes, tags, autostart,
                start_order, disk_bus, nic_model, firewall, node_id, store, cpu, tpm, secure_boot, guest_agent,
                display, balloon, cpu_limit, rtc_local, boot_order, start_delay, shutdown_timeout, container, CASE WHEN ? THEN id ELSE linked_to END
             FROM instances WHERE id = ?",
        )
        .bind(&sid)
        .bind(&req.name)
        .bind(now())
        .bind(req.linked)
        .bind(&ssrc)
        .execute(&mut *tx)
        .await?;
        give_number(&mut tx, &sid, None).await?;
        // `disk<slot>.qcow2` se llama igual en la carpeta de la VM nueva.
        let vols: Vec<(String, i64, i64, Option<String>, bool)> = sqlx::query_as(
            "SELECT path, slot, size_bytes, backing_image_id, fixed_pci FROM volumes WHERE instance_id = ?",
        )
        .bind(&ssrc)
        .fetch_all(&mut *tx)
        .await?;
        for (path, slot, size, backing, fixed_pci) in vols {
            sqlx::query("INSERT INTO volumes (id, project_id, instance_id, path, size_bytes, backing_image_id, slot, fixed_pci) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
                .bind(Uuid::new_v4().to_string())
                .bind(&project)
                .bind(&sid)
                .bind(path.replace(&ssrc, &sid))
                .bind(size)
                .bind(backing)
                .bind(slot)
                .bind(fixed_pci)
                .execute(&mut *tx)
                .await?;
        }
        let nics: Vec<(String, i64, String, bool)> = sqlx::query_as(
            "SELECT net.name, n.slot, n.model, n.fixed_pci
             FROM nics n JOIN networks net ON net.id = n.network_id WHERE n.instance_id = ?",
        )
        .bind(&ssrc)
        .fetch_all(&mut *tx)
        .await?;
        for (net, slot, model, fixed_pci) in nics {
            super::nics::insert_nic(&mut tx, &sid, &net, slot, &model, fixed_pci).await?;
        }
        sqlx::query(
            "UPDATE volumes SET options =
                (SELECT o.options FROM volumes o WHERE o.instance_id = ? AND o.slot = volumes.slot)
             WHERE instance_id = ?",
        )
        .bind(&ssrc)
        .bind(&sid)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE nics SET (link_down, rate_mbit) =
                (SELECT o.link_down, o.rate_mbit FROM nics o WHERE o.instance_id = ? AND o.slot = nics.slot)
             WHERE instance_id = ?",
        )
        .bind(&ssrc)
        .bind(&sid)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }

    let (state, sid2) = (s.clone(), sid.clone());
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "vm_clone",
        Some(&sid),
        move |progress| {
            Box::pin(async move {
                let sid = sid2;
                let (_src_guard, _guard) =
                    (state.locks.lock(src).await, state.locks.lock(id).await);
                let copied = async {
                    let spec = load_spec(&state, id)
                        .await
                        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
                    node.create_instance(&spec).await?;
                    node.clone_vm_files(src, id, req.linked, progress).await?;
                    // La copia se hace en el nodo de la origen; el pedido adopta el resultado.
                    if let Some((to, dest)) = &dest {
                        dest.adopt_instance(&spec).await?;
                        sqlx::query("UPDATE instances SET node_id = ? WHERE id = ?")
                            .bind(to)
                            .bind(&sid)
                            .execute(&state.pool)
                            .await?;
                    }
                    anyhow::Ok(())
                }
                .await;
                if let Err(e) = copied {
                    if let Some((_, dest)) = &dest {
                        let _ = dest.release_instance(id).await;
                    }
                    let _ = node.delete_instance(id).await;
                    sqlx::query("DELETE FROM instances WHERE id = ?")
                        .bind(&sid)
                        .execute(&state.pool)
                        .await?;
                    sync_dhcp_logged(&state).await;
                    return Err(e);
                }
                if dest.is_some()
                    && let Err(e) = node.release_instance(id).await
                {
                    tracing::warn!("no se pudo soltar la VM {id} del nodo de origen: {e:#}");
                }
                sync_dhcp_logged(&state).await;
                Ok(())
            })
        },
    )
    .await?;
    history::record(&s, id, Some(&u), "clone", &Ok::<(), ApiError>(())).await;
    Ok((
        StatusCode::ACCEPTED,
        Json(TaskRef {
            task_id: task.to_string(),
        }),
    ))
}

/// 409 si al nodo `name` le falta la imagen base o un CD de la VM.
async fn ensure_images(
    node: &dyn nidal_common::NodeApi,
    name: &str,
    spec: &InstanceSpec,
) -> Result<(), ApiError> {
    let images = node.list_images().await?;
    let mut wanted = std::iter::once(&spec.image).chain(spec.cdroms.iter().flatten());
    match wanted.find(|n| !images.iter().any(|i| &i.name == *n)) {
        Some(missing) => Err(ApiError::Conflict(format!(
            "el nodo {name} no tiene la imagen {missing}"
        ))),
        None => Ok(()),
    }
}

#[derive(Deserialize, ToSchema)]
struct MigrateRequest {
    /// Nodo de destino (`GET /api/nodes`).
    node: String,
    /// En vivo, sin apagarla: exige la VM encendida y sus discos en un almacén compartido. Un contenedor no
    /// puede: encendido, se apaga, se mueve y se vuelve a encender, estén donde estén sus discos.
    #[serde(default)]
    online: bool,
}

#[utoipa::path(post, path = "/api/instances/{id}/migrate", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = MigrateRequest, responses(
    (status = 202, body = TaskRef, description = "Tarea `vm_migrate` o, en vivo, `vm_migrate_live` en curso"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "La VM o el nodo no existen"),
    (status = 409, description = "La VM no está parada (en vivo: encendida y con discos compartidos), tiene instantáneas o clones enlazados, ya está en ese nodo o este no tiene sus imágenes o, en vivo, memoria"),
))]
/// Migración en frío: crea la VM en el destino, le copia discos y variables UEFI y la borra del
/// origen; si estaban en un pool de volúmenes finos, llegan al disco local del destino. En vivo (`online`), el destino adopta los discos compartidos y recibe la RAM.
// shortcut: las copias de seguridad se quedan en el nodo de origen; para restaurarlas tras
// migrar habrá que moverlas también.
async fn migrate_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<MigrateRequest>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    let id = resolve_any(&s, &u, &key, Priv::VmAllocate).await?;
    let restart = req.online && is_container(&s, id).await?;
    let dest = s.nodes.read().unwrap().get(&req.node).cloned();
    let dest = dest.ok_or_else(|| ApiError::NotFound(format!("el nodo {} no existe", req.node)))?;
    let sid = id.to_string();
    let guard = lock_for_task(&s, id).await?;
    let current: String =
        sqlx::query_scalar("SELECT COALESCE(node_id, 'local') FROM instances WHERE id = ?")
            .bind(&sid)
            .fetch_one(&s.pool)
            .await?;
    if current == req.node {
        return Err(ApiError::Conflict(format!(
            "la VM ya está en el nodo {}",
            s.node_name(&req.node).await
        )));
    }
    ensure_free_of_node(&s, id, "llevarla a otro nodo").await?;
    if super::snapshots::count(&s, id).await? > 0 {
        return Err(ApiError::Conflict(
            "borra las instantáneas antes de migrar: el disco viaja aplanado".into(),
        ));
    }
    let shared: String = sqlx::query_scalar("SELECT store FROM instances WHERE id = ?")
        .bind(&sid)
        .fetch_one(&s.pool)
        .await?;
    // Con discos en un almacén compartido no se copian: el origen la suelta y el destino la
    // adopta (docs/fase8-plan.md, D3).
    let shared = is_shared_store(&shared);
    if !shared {
        ensure_no_clones(&s, id).await?;
    }
    let src = s.node_of(id).await?;
    let observed = src.observe(id).await?;
    if req.online {
        if !shared && !restart {
            return Err(ApiError::Conflict(
                "la migración en vivo exige los discos en un almacén compartido".into(),
            ));
        }
        if observed != ObservedState::Running {
            return Err(ApiError::Conflict(if restart {
                "el contenedor no está encendido: muévelo sin «online»".into()
            } else {
                "la migración en vivo exige la VM encendida".into()
            }));
        }
    } else if observed != ObservedState::Stopped {
        return Err(ApiError::Conflict("la instancia debe estar parada".into()));
    }
    let live = if req.online && !restart {
        Some(migration_ip(&s, &current, &req.node).await?)
    } else {
        None
    };
    let mut spec = load_spec(&s, id).await?;
    if !shared {
        // Un pool es de su nodo: en el destino, los discos van al local.
        spec.store = None;
    }
    ensure_images(dest.as_ref(), &s.node_name(&req.node).await, &spec).await?;
    if req.online {
        // shortcut: se mira al pedirla, no al llegar la RAM; reservarla si se migran varias a la vez.
        reserve_memory(&s, &req.node, spec.memory_mb).await?;
    }
    let disks = crate::api::disks::data_disks(&s, Some(&sid))
        .await?
        .remove(&sid)
        .unwrap_or_default();
    let (state, to) = (s.clone(), req.node.clone());
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        if live.is_some() {
            "vm_migrate_live"
        } else {
            "vm_migrate"
        },
        Some(&sid),
        move |progress| {
            Box::pin(async move {
                // Mientras copia, nadie arranca la VM.
                let _guard = guard;
                let limit = options::limit(&state.pool, Copies::Migration, None).await?;
                let plain = |e: ApiError| anyhow::anyhow!(e.summary());
                if restart {
                    let log = "apagando el contenedor: se encenderá en el otro nodo".into();
                    let _ = progress.send(nidal_common::Progress::Log(log)).await;
                    power_off(&state, id, false).await.map_err(plain)?;
                    refresh(&state, id, None).await.map_err(plain)?;
                }
                // En el nodo donde haya quedado: si no se pudo mover, sigue en el de antes.
                let back_on = async || {
                    if !restart {
                        return Ok(());
                    }
                    let spec = load_spec(&state, id).await?;
                    boot(&state, &spec).await?;
                    refresh(&state, id, Some(DesiredState::Running)).await
                };
                if let Some(ip) = live {
                    let (src, dest) = (src.as_ref(), dest.as_ref());
                    return migrate_live(&state, src, dest, &spec, ip, &to, limit, &progress).await;
                }
                let moved = async {
                    if shared {
                        anyhow::ensure!(
                            src.observe(id).await? == ObservedState::Stopped,
                            "la instancia debe estar parada"
                        );
                        dest.adopt_instance(&spec).await?;
                    } else if super::replicas::kept_in(&state, id, &to).await? {
                        return super::replicas::migrate(&state, &spec, &to, &progress).await;
                    } else {
                        let nodes = (src.as_ref(), dest.as_ref());
                        copy_vm(nodes, &spec, &disks, limit, &progress).await?;
                    }
                    // Los discos copiados viajan aplanados: ya no dependen de una plantilla.
                    sqlx::query(
                        "UPDATE instances SET node_id = ?1,
                                linked_to = CASE WHEN ?2 THEN linked_to END,
                                store = CASE WHEN ?2 THEN store ELSE 'local' END
                         WHERE id = ?3",
                    )
                    .bind(&to)
                    .bind(shared)
                    .bind(id.to_string())
                    .execute(&state.pool)
                    .await?;
                    anyhow::Ok(())
                }
                .await;
                if moved.is_err() {
                    // Borrar en el destino una VM compartida borraría sus discos del almacén.
                    let _ = if shared {
                        dest.release_instance(id).await
                    } else {
                        dest.delete_instance(id).await
                    };
                    if let Err(e) = back_on().await {
                        tracing::error!(%id, "no volvió a encenderse tras no poder moverlo: {e:?}");
                    }
                    return moved;
                }
                // Ya vive en el destino: si falla, en el origen solo quedan ficheros huérfanos.
                let gone = if shared {
                    src.release_instance(id).await
                } else {
                    src.delete_instance(id).await
                };
                if let Err(e) = gone {
                    tracing::warn!("no se pudo borrar la VM {id} del nodo de origen: {e:#}");
                }
                sync_dhcp_logged(&state).await;
                back_on().await.map_err(|e| {
                    plain(e).context("el contenedor ya está en el otro nodo, pero no se encendió")
                })
            })
        },
    )
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(TaskRef {
            task_id: task.to_string(),
        }),
    ))
}

/// Migración en vivo (docs/fase8-plan.md, D5): el destino adopta los discos compartidos y espera
/// la RAM; el origen se la envía. Hasta que el destino la reanuda, si algo falla la VM sigue en el
/// origen y el destino se limpia sin tocar los discos.
#[allow(clippy::too_many_arguments)]
async fn migrate_live(
    state: &AppState,
    src: &dyn nidal_common::NodeApi,
    dest: &dyn nidal_common::NodeApi,
    spec: &InstanceSpec,
    ip: std::net::IpAddr,
    to: &str,
    limit: nidal_common::Limit,
    progress: &tokio::sync::mpsc::Sender<nidal_common::Progress>,
) -> anyhow::Result<()> {
    let id = spec.id;
    // Con un límite bajo, solo mandar la RAM una vez puede llevar más de una hora.
    let once = limit.map_or(0, |l| (u64::from(spec.memory_mb) << 20) / l);
    let wait = MIGRATION_WAIT.max(Duration::from_secs(once * 3));
    let moved = async {
        dest.adopt_instance(spec).await?;
        let port = dest.start_incoming(spec).await?;
        src.migrate_to(id, ip, port, limit).await?;
        follow_migration(src, id, wait, progress).await?;
        // Aún sin reanudar: si no pudo cargarla, la VM vuelve a seguir en el origen.
        follow_migration(dest, id, wait, progress).await?;
        sqlx::query("UPDATE instances SET node_id = ? WHERE id = ?")
            .bind(to)
            .bind(id.to_string())
            .execute(&state.pool)
            .await?;
        anyhow::Ok(())
    }
    .await;
    if let Err(e) = moved {
        let _ = dest.release_instance(id).await;
        // Si el envío llegó a terminar, QEMU deja el origen en pausa: se reanuda allí.
        if src.observe(id).await.ok() == Some(ObservedState::Paused) {
            let _ = src.resume(id).await;
        }
        return Err(e);
    }
    firewall_logged(state, id).await;
    let resumed = dest.resume(id).await;
    send_stop_plan(state, id).await;
    if let Err(e) = src.release_instance(id).await {
        tracing::warn!("no se pudo soltar la VM {id} en el nodo de origen: {e:#}");
    }
    sync_dhcp_logged(state).await;
    resumed.map_err(|e| e.context("la VM llegó al destino pero no se pudo reanudar"))
}

/// Una migración que no converge (RAM que cambia más deprisa que la red) no espera siempre.
const MIGRATION_WAIT: Duration = Duration::from_secs(3600);

/// Sigue `query-migrate` en un nodo, el origen o el destino, hasta que acaba, con el porcentaje de RAM enviada.
async fn follow_migration(
    src: &dyn nidal_common::NodeApi,
    id: Uuid,
    wait: Duration,
    progress: &tokio::sync::mpsc::Sender<nidal_common::Progress>,
) -> anyhow::Result<()> {
    let follow = async {
        let mut last = None;
        loop {
            let st = src.migration_status(id).await?;
            match st.status.as_str() {
                "completed" => return Ok(()),
                "failed" | "cancelled" => anyhow::bail!(
                    "la migración falló: {}",
                    st.error.unwrap_or_else(|| st.status.clone())
                ),
                _ => {}
            }
            if let Some(pct) = st.transferred.saturating_mul(100).checked_div(st.total) {
                let pct = pct.min(99) as u8;
                if last != Some(pct) {
                    let _ = progress.send(nidal_common::Progress::Percent(pct)).await;
                    last = Some(pct);
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    tokio::time::timeout(wait, follow)
        .await
        .map_err(|_| anyhow::anyhow!("la migración no acabó en {} minutos", wait.as_secs() / 60))?
}

/// IP del nodo `dest` a la que el nodo `src` puede enviar la VM.
async fn migration_ip(s: &AppState, src: &str, dest: &str) -> Result<std::net::IpAddr, ApiError> {
    if let Some(ip) = node_url_ip(s, dest).await? {
        return Ok(ip);
    }
    // El destino es este host: su IP en la ruta hacia el origen. Conectar UDP no envía nada.
    let to = node_url_ip(s, src)
        .await?
        .ok_or_else(|| ApiError::Conflict(format!("el nodo {src} no tiene URL")))?;
    let route = || {
        let sock = std::net::UdpSocket::bind(if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })?;
        sock.connect((to, 9))?;
        sock.local_addr()
    };
    route()
        .map(|a| a.ip())
        .map_err(|e| ApiError::Conflict(format!("no hay ruta de este nodo al nodo {src}: {e}")))
}

/// IP de la URL de un nodo unido; `None` para el nodo local.
pub(super) async fn node_url_ip(
    s: &AppState,
    node: &str,
) -> Result<Option<std::net::IpAddr>, ApiError> {
    let url: Option<String> = sqlx::query_scalar("SELECT url FROM nodes WHERE id = ?")
        .bind(node)
        .fetch_optional(&s.pool)
        .await?
        .flatten();
    let Some(url) = url else {
        return Ok(None);
    };
    let bad = |why: &str| ApiError::Conflict(format!("la URL del nodo {node} no sirve: {why}"));
    let url = reqwest::Url::parse(&url).map_err(|e| bad(&e.to_string()))?;
    let host = url.host_str().ok_or_else(|| bad("sin host"))?;
    if let Ok(ip) = host.trim_matches(|c| c == '[' || c == ']').parse() {
        return Ok(Some(ip));
    }
    let mut addrs = tokio::net::lookup_host((host, 0))
        .await
        .map_err(|e| bad(&e.to_string()))?;
    Ok(Some(
        addrs
            .next()
            .ok_or_else(|| bad("el nombre no resuelve"))?
            .ip(),
    ))
}

/// Crea la VM en `dest` y le copia de `src` los discos y, si los tiene, sus variables UEFI y su TPM.
async fn copy_vm(
    (src, dest): (&dyn nidal_common::NodeApi, &dyn nidal_common::NodeApi),
    spec: &InstanceSpec,
    disks: &[nidal_common::DataDiskView],
    limit: nidal_common::Limit,
    progress: &tokio::sync::mpsc::Sender<nidal_common::Progress>,
) -> anyhow::Result<()> {
    use nidal_common::Progress;
    if src.observe(spec.id).await? != ObservedState::Stopped {
        anyhow::bail!("la instancia debe estar parada");
    }
    if dest.observe(spec.id).await? != ObservedState::Stopped {
        anyhow::bail!("la VM está encendida también en el nodo de destino");
    }
    // Lo que dejara allí una migración que se cortó.
    dest.delete_instance(spec.id).await?;
    dest.create_instance(spec).await?;
    let mut files = vec!["disk0.qcow2".to_owned()];
    for d in disks {
        dest.create_data_disk(spec.id, d.slot, d.size_gb).await?;
        files.push(format!("disk{}.qcow2", d.slot));
    }
    if spec.firmware == Firmware::Uefi {
        files.push("OVMF_VARS.fd".into());
    }
    if spec.secure_boot {
        files.push(nidal_common::SECURE_VARS.into());
    }
    if spec.tpm {
        files.push(nidal_common::TPM_STATE.into());
    }
    for (i, file) in files.iter().enumerate() {
        let _ = progress
            .send(Progress::Log(format!("copiando {file}")))
            .await;
        let (size, data) = src.read_vm_file(spec.id, file).await?;
        let data = options::paced(data, limit);
        dest.write_vm_file(spec.id, file, data, size).await?;
        let pct = (i + 1) * 100 / files.len();
        let _ = progress.send(Progress::Percent(pct as u8)).await;
    }
    Ok(())
}

#[utoipa::path(delete, path = "/api/instances/{id}", params(("id" = String, Path, description = "UUID, número o nombre")), responses(
    (status = 204, description = "Borrada"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn delete_instance(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = resolve_any(&s, &u, &key, Priv::VmAllocate).await?;
    let _guard = s.locks.lock(id).await;
    ensure_unprotected(&s, id).await?;
    ensure_no_clones(&s, id).await?;
    s.node_of(id).await?.delete_instance(id).await?;
    let sid = id.to_string();
    sqlx::query!("DELETE FROM instances WHERE id = ?", sid)
        .execute(&s.pool)
        .await?;
    sync_dhcp_logged(&s).await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::testutil::{TEST_KEY, TestApp};

    #[tokio::test]
    async fn every_vm_has_its_own_number() {
        let app = TestApp::new().await;
        let make = async |name: &str, number: Value| {
            let body = json!({"name": name, "image": "debian-13", "vcpus": 1, "memory_mb": 256,
                "ssh_keys": [TEST_KEY], "start": false, "number": number});
            let (st, v) = app.call("POST", "/api/instances", Some(body)).await;
            (st, v["number"].clone())
        };
        let next = async || app.call("GET", "/api/next-vm-number", None).await.1["number"].clone();
        assert_eq!(next().await, 100);
        let made = |n: u32| (StatusCode::CREATED, json!(n));
        assert_eq!(make("a", Value::Null).await, made(100));
        assert_eq!(make("b", json!(200)).await, made(200));
        assert_eq!(
            make("c", json!(150)).await,
            made(150),
            "libre, aunque menor"
        );
        assert_eq!(make("d", json!(200)).await.0, StatusCode::CONFLICT);
        for bad in [0, 99, 1_000_000_000] {
            assert_eq!(make("d", json!(bad)).await.0, StatusCode::BAD_REQUEST);
        }
        // El de una borrada no se propone solo, pero se puede pedir.
        let (st, _) = app.call("DELETE", "/api/instances/200", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert_eq!(next().await, 201);
        assert_eq!(make("b", json!(200)).await, made(200));
        // Dos a la vez no reciben el mismo.
        let (x, y) = tokio::join!(make("x", Value::Null), make("y", Value::Null));
        let mut both = [x.1.as_u64(), y.1.as_u64()];
        both.sort();
        assert_eq!(both, [Some(201), Some(202)]);
        // Se busca por él, y un clon lleva uno nuevo.
        let (_, vm) = app.call("GET", "/api/instances/150", None).await;
        assert_eq!(vm["name"], "c");
        let clone = Some(json!({"name": "c2"}));
        let (st, _) = app.call("POST", "/api/instances/150/clone", clone).await;
        assert_eq!(st, StatusCode::ACCEPTED);
        let (_, vm) = app.call("GET", "/api/instances/c2", None).await;
        assert_eq!(vm["number"], 203);
        // Gastado el último, el primero libre.
        let max = *VM_NUMBERS.end();
        assert_eq!(make("z", json!(max)).await, made(max));
        assert_eq!(next().await, 101);
        let (_, other) = app.user_with_token("ana").await;
        let (st, _) = app
            .call_as(&other, "GET", "/api/next-vm-number", None)
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }

    #[test]
    fn pick_node_prefers_free_memory_then_local() {
        let f = |v: &[(&str, u64)]| -> Vec<(String, u64)> {
            v.iter().map(|(a, b)| ((*a).to_owned(), *b)).collect()
        };
        assert_eq!(pick_node(&f(&[("local", 4), ("n2", 8)])), Some("n2"));
        assert_eq!(
            pick_node(&f(&[("n2", 4), ("local", 4), ("a", 4)])),
            Some("local")
        );
        assert_eq!(pick_node(&f(&[("n3", 4), ("n2", 4)])), Some("n2"));
        assert_eq!(pick_node(&[]), None);
    }

    #[test]
    fn free_memory_counts_what_running_vms_can_still_take() {
        let host = |total: u64, available: u64| nidal_common::HostCounters {
            mem_total: total << 20,
            mem_available: available << 20,
            ..Default::default()
        };
        // Recién encendidas: casi todo sigue "disponible", pero ya está comprometido.
        assert_eq!(free_memory_mb(&host(4096, 3500), 3072), 512);
        // Otros programas del host ocupan la memoria.
        assert_eq!(free_memory_mb(&host(4096, 1000), 0), 744);
        assert_eq!(free_memory_mb(&host(4096, 100), 8192), 0);
    }

    #[test]
    fn assignable_ips_skip_the_gateway_and_follow_the_range() {
        let ip = |n| Ipv4Addr::new(10, 0, 0, n);
        // /29: hosts .1 (gateway) a .6; broadcast .7
        let ips = |range| assignable("10.0.0.0/29", "10.0.0.1", range).collect::<Vec<_>>();
        assert_eq!(ips(None), [ip(2), ip(3), ip(4), ip(5), ip(6)]);
        assert_eq!(ips(Some((ip(4), ip(5)))), [ip(4), ip(5)]);
        assert_eq!(ips(Some((ip(1), ip(2)))), [ip(2)]);
        assert_eq!(assignable("x", "", None).count(), 0);
    }
}
