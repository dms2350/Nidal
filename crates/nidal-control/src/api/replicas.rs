//! Réplica de los discos de una VM en otro nodo, cada pocos minutos, para encenderla allí si el suyo se
//! rompe (docs/fase58-plan.md). Los nodos no se hablan entre sí: el control lleva los ficheros.

use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{DesiredState, FieldError, Progress, REPLICA_PREFIX, ReplicaManifest};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio::sync::{OwnedMutexGuard, Semaphore, mpsc};
use tokio::task::JoinHandle;
use tracing::{error, warn};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::api::instances::{boot, load_spec, refresh, sync_dhcp_logged};
use crate::api::options::{self, Copies};
use crate::api::tasks::TaskRef;
use crate::api::{history, notify};
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;
use crate::{AppState, db, tasks};

const TICK: Duration = Duration::from_secs(30);
/// La réplica de una VM protegida se enciende sola si al caer su nodo no tenía más de estos periodos, o más
/// de una hora: una muy vieja la tiene que dar por buena una persona.
const FRESH_PERIODS: i64 = 3;
const FRESH_MIN: i64 = 3600;
/// Silencio del nodo de una VM para poder encender su réplica: reiniciar o actualizar Nidal tarda menos.
const DEAD_AFTER: i64 = 60;
const MANIFEST_MAX: u64 = 64 << 10;

/// Las programadas van de una en una: a la vez se quitarían el disco y la red.
static TURN: Semaphore = Semaphore::const_new(1);

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_replicas, create_replica))
        .routes(routes!(update_replica, delete_replica))
        .routes(routes!(run_replica))
        .routes(routes!(start_replica))
}

#[derive(Serialize, ToSchema, sqlx::FromRow)]
struct Replica {
    instance_id: String,
    instance_name: String,
    /// Nodo donde está la VM.
    source: String,
    source_name: String,
    /// Nodo que guarda la réplica.
    node_id: String,
    node_name: String,
    every_min: u32,
    enabled: bool,
    comment: String,
    /// Límite de velocidad en MiB/s; sin él, el del centro de datos; 0, sin límite.
    limit_mib: Option<u32>,
    /// De cuándo son los discos de la réplica; sin ella, aún no hay ninguna entera.
    last_ok_at: Option<i64>,
    took_ms: Option<i64>,
    /// Lo que se mandó la última vez; 0 si no había cambiado nada.
    bytes: Option<i64>,
    /// Por qué falló la última.
    error: Option<String>,
    /// ¿Se está replicando ahora?
    #[sqlx(skip)]
    running: bool,
    /// ¿Se puede encender la réplica? Solo si el nodo de la VM lleva un minuto sin responder.
    #[sqlx(skip)]
    can_start: bool,
}

#[derive(Deserialize, ToSchema)]
struct ReplicaRequest {
    /// Cada cuántos minutos.
    #[serde(default = "quarter")]
    every_min: u32,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    comment: String,
    /// Límite de velocidad en MiB/s; sin él, el del centro de datos; 0, sin límite.
    #[serde(default)]
    limit_mib: Option<u32>,
}

#[derive(Deserialize, ToSchema)]
struct NewReplica {
    instance_id: Uuid,
    /// Nodo que guardará la réplica.
    node_id: String,
    #[serde(flatten)]
    options: ReplicaRequest,
}

fn quarter() -> u32 {
    15
}

fn yes() -> bool {
    true
}

fn check(req: &ReplicaRequest) -> Result<(), ApiError> {
    let mut errs = vec![];
    if !(5..=10080).contains(&req.every_min) {
        let message = "entre 5 minutos y 7 días".into();
        errs.push(FieldError {
            field: "every_min",
            message,
        });
    }
    if req.comment.chars().count() > 200 {
        let message = "200 caracteres como mucho".into();
        errs.push(FieldError {
            field: "comment",
            message,
        });
    }
    errs.extend(options::limit_error("limit_mib", req.limit_mib));
    if errs.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Validation(errs))
    }
}

fn not_found(vm: Uuid) -> ApiError {
    ApiError::NotFound(format!("la VM {vm} no se replica"))
}

/// Turno de la réplica de una VM, aparte del de la VM: mientras viajan sus ficheros se puede usar.
fn key(vm: Uuid) -> Uuid {
    Uuid::from_u128(vm.as_u128() ^ 1)
}

fn dead(s: &AppState, node: &str) -> bool {
    let since = s.down.since(node);
    since.is_some_and(|at| now() - at >= DEAD_AFTER)
}

/// ¿Protege a la VM una réplica? Solo con los discos en la carpeta local de su nodo.
pub(crate) async fn covers(s: &AppState, vm: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM replicas r JOIN instances i ON i.id = r.instance_id
                        WHERE i.id = ? AND i.store = 'local' AND r.removed = 0)",
    )
    .bind(vm)
    .fetch_one(&s.pool)
    .await
}

async fn views(s: &AppState) -> Result<Vec<Replica>, ApiError> {
    let mut all: Vec<Replica> = sqlx::query_as(
        "SELECT r.instance_id, i.name AS instance_name, i.node_id AS source,
                (SELECT name FROM nodes WHERE id = i.node_id) AS source_name, r.node_id, n.name AS node_name,
                r.every_min, r.enabled, r.comment, r.limit_mib, r.last_ok_at, r.took_ms, r.bytes, r.error
         FROM replicas r JOIN instances i ON i.id = r.instance_id JOIN nodes n ON n.id = r.node_id
         WHERE r.removed = 0 ORDER BY i.name",
    )
    .fetch_all(&s.pool)
    .await?;
    for r in &mut all {
        r.running =
            Uuid::parse_str(&r.instance_id).is_ok_and(|vm| s.locks.try_lock(key(vm)).is_none());
        r.can_start = r.last_ok_at.is_some() && r.source != r.node_id && dead(s, &r.source);
    }
    Ok(all)
}

async fn view(s: &AppState, vm: Uuid) -> Result<Replica, ApiError> {
    let sid = vm.to_string();
    let mut all = views(s).await?.into_iter();
    all.find(|r| r.instance_id == sid)
        .ok_or_else(|| not_found(vm))
}

#[utoipa::path(get, path = "/api/replicas", responses(
    (status = 200, body = Vec<Replica>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn list_replicas(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<Replica>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(views(&s).await?))
}

#[utoipa::path(post, path = "/api/replicas", request_body = NewReplica, responses(
    (status = 201, body = Replica),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "La VM o el nodo no existen"),
    (status = 409, description = "Ya se replica, está en ese nodo o sus discos no son locales"),
))]
/// Empieza a replicar una VM en otro nodo; la primera vez viaja entera.
async fn create_replica(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<NewReplica>,
) -> Result<(StatusCode, Json<Replica>), ApiError> {
    u.require(Priv::SysModify, None)?;
    check(&req.options)?;
    let sid = req.instance_id.to_string();
    if !s.nodes.read().unwrap().contains_key(&req.node_id) {
        return Err(ApiError::NotFound(format!(
            "el nodo {} no existe",
            req.node_id
        )));
    }
    super::instances::ensure_vm(&s, req.instance_id).await?;
    let mut tx = db::begin_write(&s.pool).await?;
    let vm: Option<(String, String)> =
        sqlx::query_as("SELECT node_id, store FROM instances WHERE id = ?")
            .bind(&sid)
            .fetch_optional(&mut *tx)
            .await?;
    let (node, store) = vm.ok_or_else(|| ApiError::NotFound(format!("no existe la VM {sid}")))?;
    if node == req.node_id {
        return Err(ApiError::Conflict("la VM ya está en ese nodo".into()));
    }
    if store != "local" {
        return Err(ApiError::Conflict(
            "solo se replican las VMs con los discos en la carpeta local de su nodo".into(),
        ));
    }
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM replicas WHERE instance_id = ? AND removed = 0)",
    )
    .bind(&sid)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(ApiError::Conflict("esa VM ya se replica".into()));
    }
    // Si se quitó de ese nodo y su copia sigue allí, sirve de punto de partida.
    sqlx::query(
        "INSERT OR REPLACE INTO replicas (instance_id, node_id, every_min, enabled, comment, created_at, limit_mib)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&sid)
    .bind(&req.node_id)
    .bind(req.options.every_min)
    .bind(req.options.enabled)
    .bind(req.options.comment.trim())
    .bind(now())
    .bind(req.options.limit_mib)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(view(&s, req.instance_id).await?)))
}

#[utoipa::path(put, path = "/api/replicas/{vm}", params(("vm" = Uuid, Path, description = "VM")),
    request_body = ReplicaRequest, responses(
    (status = 200, body = Replica),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No se replica"),
))]
async fn update_replica(
    State(s): State<AppState>,
    u: AuthUser,
    Path(vm): Path<Uuid>,
    Json(req): Json<ReplicaRequest>,
) -> Result<Json<Replica>, ApiError> {
    u.require(Priv::SysModify, None)?;
    check(&req)?;
    sqlx::query(
        "UPDATE replicas SET every_min = ?, enabled = ?, comment = ?, limit_mib = ? WHERE instance_id = ? AND removed = 0",
    )
    .bind(req.every_min)
    .bind(req.enabled)
    .bind(req.comment.trim())
    .bind(req.limit_mib)
    .bind(vm.to_string())
    .execute(&s.pool)
    .await?;
    Ok(Json(view(&s, vm).await?))
}

#[utoipa::path(delete, path = "/api/replicas/{vm}", params(("vm" = Uuid, Path, description = "VM")), responses(
    (status = 204, description = "Ya no se replica; el nodo borra la copia en cuanto responda"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No se replica"),
    (status = 409, description = "La necesita su alta disponibilidad"),
))]
async fn delete_replica(
    State(s): State<AppState>,
    u: AuthUser,
    Path(vm): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let sid = vm.to_string();
    let mut tx = db::begin_write(&s.pool).await?;
    let needed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM instances WHERE id = ? AND ha = 1 AND store = 'local')",
    )
    .bind(&sid)
    .fetch_one(&mut *tx)
    .await?;
    let gone = sqlx::query("UPDATE replicas SET removed = 1 WHERE instance_id = ? AND removed = 0")
        .bind(&sid)
        .execute(&mut *tx)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(not_found(vm));
    }
    if needed {
        return Err(ApiError::Conflict(
            "la alta disponibilidad de esa VM usa su réplica: quítale antes la alta disponibilidad"
                .into(),
        ));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

fn busy() -> ApiError {
    ApiError::Conflict("la VM se está replicando ahora: espera a que acabe".into())
}

#[utoipa::path(post, path = "/api/replicas/{vm}/run", params(("vm" = Uuid, Path, description = "VM")), responses(
    (status = 202, body = TaskRef, description = "Tarea `vm_replica` en curso"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No se replica"),
    (status = 409, description = "Ya se está replicando"),
))]
async fn run_replica(
    State(s): State<AppState>,
    u: AuthUser,
    Path(vm): Path<Uuid>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let to = view(&s, vm).await?.node_id;
    let guard = s.locks.try_lock(key(vm)).ok_or_else(busy)?;
    let (state, sid) = (s.clone(), vm.to_string());
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "vm_replica",
        Some(&sid),
        move |progress| Box::pin(async move { replicate(&state, vm, &to, guard, &progress).await }),
    )
    .await?;
    let task_id = task.to_string();
    Ok((StatusCode::ACCEPTED, Json(TaskRef { task_id })))
}

/// Hace una réplica y apunta cómo fue.
async fn replicate(
    s: &AppState,
    vm: Uuid,
    to: &str,
    _guard: OwnedMutexGuard<()>,
    progress: &mpsc::Sender<Progress>,
) -> anyhow::Result<()> {
    let (at, start) = (now(), Instant::now());
    let done = copy(s, vm, to, true, progress).await;
    let (ok, bytes) = match &done {
        Ok(bytes) => (Some(at), i64::try_from(*bytes).ok()),
        Err(_) => (None, None),
    };
    sqlx::query(
        "UPDATE replicas SET last_try_at = ?3, last_ok_at = COALESCE(?4, last_ok_at), bytes = COALESCE(?5, bytes),
                took_ms = CASE WHEN ?4 IS NULL THEN took_ms ELSE ?6 END, error = ?7
         WHERE instance_id = ?1 AND node_id = ?2",
    )
    .bind(vm.to_string())
    .bind(to)
    .bind(at)
    .bind(ok)
    .bind(bytes)
    .bind(i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX))
    .bind(done.as_ref().err().map(|e| format!("{e:#}")))
    .execute(&s.pool)
    .await?;
    done.map(drop)
}

/// Lleva al nodo `to` lo que le falta de la VM. Devuelve lo que se mandó. Sin `lock`, quien llama ya tiene el
/// turno de la VM.
async fn copy(
    s: &AppState,
    vm: Uuid,
    to: &str,
    lock: bool,
    progress: &mpsc::Sender<Progress>,
) -> anyhow::Result<u64> {
    let plain = |e: ApiError| anyhow::anyhow!("{e:?}");
    let dest = s.nodes.read().unwrap().get(to).cloned();
    let dest = dest.ok_or_else(|| anyhow::anyhow!("el nodo {to} no existe"))?;
    let base = dest.replica_mark(vm).await?;
    // Solo hasta tener la copia: mientras viaja, la VM se puede apagar o cambiar.
    let turn = async || match lock {
        true => Some(s.locks.lock(vm).await),
        false => None,
    };
    let guard = turn().await;
    let from: String = sqlx::query_scalar("SELECT node_id FROM instances WHERE id = ?")
        .bind(vm.to_string())
        .fetch_one(&s.pool)
        .await?;
    anyhow::ensure!(
        from != to,
        "la VM ya está en el nodo que guarda su réplica: quítala y elige otro"
    );
    let src = s.node_of(vm).await.map_err(plain)?;
    let mut bytes = src.replica_export(vm, base, progress.clone()).await?;
    drop(guard);
    if bytes == 0 {
        let _ = progress
            .send(Progress::Log("no ha cambiado nada".into()))
            .await;
        return Ok(0);
    }
    let sent = async {
        let name = format!("{REPLICA_PREFIX}{}", ReplicaManifest::FILE);
        let read = async || {
            let (_, data) = src.read_vm_file(vm, &name).await?;
            let mut json = vec![];
            data.take(MANIFEST_MAX).read_to_end(&mut json).await?;
            let manifest: ReplicaManifest = serde_json::from_slice(&json)?;
            anyhow::Ok((json, manifest))
        };
        let (mut json, mut manifest) = read().await?;
        // Enteros aunque el destino tenga una réplica: la VM se apagó o se encendió desde entonces.
        let full = manifest.disks.iter().filter(|d| d.full);
        let full: Vec<u8> = full.map(|d| d.slot).collect();
        if let Some(base) = base.filter(|_| !full.is_empty()) {
            let log = Progress::Log("comparando con la réplica anterior".into());
            let _ = progress.send(log).await;
            // Un disco nuevo no está en el destino: sin comparar, viajan enteros.
            match dest.replica_sums(vm, &full, progress.clone()).await {
                Ok(()) => {
                    for slot in full {
                        let sums = ReplicaManifest::SUMS;
                        let file = format!("{REPLICA_PREFIX}disk{slot}.qcow2{sums}");
                        let (size, data) = dest.read_vm_file(vm, &file).await?;
                        src.write_vm_file(vm, &file, data, size).await?;
                    }
                    bytes = src.replica_reduce(vm, base, progress.clone()).await?;
                    (json, manifest) = read().await?;
                }
                Err(e) => warn!(%vm, "réplica: no se puede comparar y viaja entera: {e:#}"),
            }
        }
        let own: Option<Option<u32>> = sqlx::query_scalar(
            "SELECT limit_mib FROM replicas WHERE instance_id = ? AND node_id = ?",
        )
        .bind(vm.to_string())
        .bind(to)
        .fetch_optional(&s.pool)
        .await?;
        let limit = options::limit(&s.pool, Copies::Migration, own.flatten()).await?;
        for file in manifest.files() {
            let log = Progress::Log(format!("mandando {file}"));
            let _ = progress.send(log).await;
            let file = format!("{REPLICA_PREFIX}{file}");
            let (size, data) = src.read_vm_file(vm, &file).await?;
            dest.write_vm_file(vm, &file, options::paced(data, limit), size)
                .await?;
        }
        // El último: dice que lo demás está.
        let size = json.len() as u64;
        dest.write_vm_file(vm, &name, Box::new(std::io::Cursor::new(json)), size)
            .await?;
        dest.replica_apply(vm, progress.clone()).await?;
        anyhow::Ok(manifest.mark)
    }
    .await;
    // QMP admite un solo cliente: no a la vez que otra operación de la VM.
    let _guard = turn().await;
    // Las huellas que preparó.
    if let Err(e) = dest.replica_sent(vm, None).await {
        warn!(%vm, "réplica: el nodo de destino no limpió lo suyo: {e:#}");
    }
    let keep = sent.as_ref().ok().copied().or(base);
    if let Err(e) = src.replica_sent(vm, keep).await {
        warn!(%vm, "réplica: el nodo de origen no limpió lo suyo: {e:#}");
    }
    sent.map(|_| bytes)
}

#[utoipa::path(post, path = "/api/replicas/{vm}/start", params(("vm" = Uuid, Path, description = "VM")), responses(
    (status = 202, body = TaskRef, description = "Tarea `vm_replica_start` en curso"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No se replica"),
    (status = 409, description = "El nodo de la VM responde o lleva menos de un minuto sin responder, o no hay una réplica entera"),
))]
/// Enciende la réplica en su nodo porque el de la VM no responde. Se pierde lo escrito desde la última
/// réplica. Si el nodo de la VM vuelve, para la suya, aparta sus discos sin borrarlos y pasa a guardar la réplica.
async fn start_replica(
    State(s): State<AppState>,
    u: AuthUser,
    Path(vm): Path<Uuid>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let replica = view(&s, vm).await?;
    if replica.last_ok_at.is_none() {
        return Err(ApiError::Conflict(
            "aún no hay ninguna réplica entera".into(),
        ));
    }
    if !replica.can_start {
        return Err(ApiError::Conflict(format!(
            "solo se enciende la réplica si el nodo {} lleva un minuto sin responder; si responde, migra la VM",
            replica.source_name
        )));
    }
    let running = s.locks.try_lock(key(vm)).ok_or_else(busy)?;
    let guard = crate::api::instances::lock_for_task(&s, vm).await?;
    let (state, sid) = (s.clone(), vm.to_string());
    let user = u.user_id.clone();
    let task = tasks::spawn(
        &s,
        Some(&u.user_id),
        "vm_replica_start",
        Some(&sid),
        move |progress| {
            Box::pin(async move {
                let _guards = (running, guard);
                let r = take_over(&state, vm, &replica, &progress).await;
                let error = r.as_ref().err().map(|e| format!("{e:#}"));
                history::record_as(&state, vm, Some(&user), "replica_start", error).await;
                r
            })
        },
    )
    .await?;
    let task_id = task.to_string();
    Ok((StatusCode::ACCEPTED, Json(TaskRef { task_id })))
}

/// Recuperación por alta disponibilidad de una VM con los discos locales: enciende su réplica. Quien llama ya
/// tiene el turno de la VM.
pub(crate) async fn recover(
    s: &AppState,
    vm: Uuid,
    from: &str,
    progress: &mpsc::Sender<Progress>,
) -> anyhow::Result<()> {
    let replica = view(s, vm).await.map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let _running = s
        .locks
        .try_lock(key(vm))
        .ok_or_else(|| anyhow::anyhow!("la réplica anterior no ha terminado de soltarse"))?;
    let down = s.down.since(from);
    let down = down.ok_or_else(|| anyhow::anyhow!("su nodo ha vuelto a responder"))?;
    let at = replica
        .last_ok_at
        .ok_or_else(|| anyhow::anyhow!("aún no había ninguna réplica entera"))?;
    let age = down - at;
    anyhow::ensure!(
        age <= FRESH_MIN.max(i64::from(replica.every_min) * 60 * FRESH_PERIODS),
        "la última réplica es de {} minutos antes de caer su nodo: si te sirve, enciéndela tú desde «Réplica»",
        age / 60
    );
    anyhow::ensure!(
        s.down.since(&replica.node_id).is_none(),
        "el nodo que guarda su réplica tampoco responde"
    );
    take_over(s, vm, &replica, progress).await
}

/// ¿Guarda el nodo `node` la réplica de la VM?
pub(crate) async fn kept_in(s: &AppState, vm: Uuid, node: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM replicas WHERE instance_id = ? AND node_id = ? AND removed = 0)",
    )
    .bind(vm.to_string())
    .bind(node)
    .fetch_one(&s.pool)
    .await
}

/// Migra una VM apagada al nodo que guarda su réplica: viaja solo lo que cambió. Quien llama tiene el turno de
/// la VM, y borra luego la del origen.
pub(crate) async fn migrate(
    s: &AppState,
    spec: &nidal_common::InstanceSpec,
    to: &str,
    progress: &mpsc::Sender<Progress>,
) -> anyhow::Result<()> {
    let _guard = s.locks.lock(key(spec.id)).await;
    let from = crate::api::instances::node_id_of(s, spec.id)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    copy(s, spec.id, to, false, progress).await?;
    let dest = s.nodes.read().unwrap().get(to).cloned();
    let dest = dest.ok_or_else(|| anyhow::anyhow!("el nodo {to} no existe"))?;
    dest.replica_adopt(spec, progress.clone()).await?;
    let mut tx = db::begin_write(&s.pool).await?;
    turn_around(&mut tx, &spec.id.to_string(), &from, to).await?;
    Ok(tx.commit().await?)
}

/// La VM pasa de `from` a `to`, que guardaba su réplica: desde ahora la guarda `from`.
async fn turn_around(
    tx: &mut sqlx::SqliteConnection,
    vm: &str,
    from: &str,
    to: &str,
) -> sqlx::Result<()> {
    for sql in [
        "UPDATE instances SET node_id = ?2, linked_to = NULL WHERE id = ?1",
        // Las carpetas compartidas son del nodo que deja.
        "DELETE FROM instance_folders WHERE instance_id = ?1",
        "DELETE FROM replicas WHERE instance_id = ?1 AND node_id = ?3",
        "UPDATE replicas SET node_id = ?3, last_try_at = NULL, last_ok_at = NULL, took_ms = NULL, bytes = NULL, error = NULL
         WHERE instance_id = ?1 AND node_id = ?2",
    ] {
        sqlx::query(sql)
            .bind(vm)
            .bind(to)
            .bind(from)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

async fn take_over(
    s: &AppState,
    vm: Uuid,
    replica: &Replica,
    progress: &mpsc::Sender<Progress>,
) -> anyhow::Result<()> {
    let plain = |e: ApiError| anyhow::anyhow!("{e:?}");
    let (sid, from, to) = (vm.to_string(), &replica.source, &replica.node_id);
    // Con la espera pudo volver, y con la VM en marcha.
    let here: String = sqlx::query_scalar("SELECT node_id FROM instances WHERE id = ?")
        .bind(&sid)
        .fetch_one(&s.pool)
        .await?;
    anyhow::ensure!(
        here == *from && s.down.since(from).is_some(),
        "el nodo de la VM ha vuelto a responder: no hace falta su réplica"
    );
    let dest = s.nodes.read().unwrap().get(to).cloned();
    let dest = dest.ok_or_else(|| anyhow::anyhow!("el nodo {to} no existe"))?;
    let images = dest.list_images().await?;
    let spec = load_spec(s, vm).await.map_err(plain)?;
    dest.replica_adopt(&spec, progress.clone()).await?;
    // Las instantáneas y la memoria guardada no viajan con la réplica.
    let mut tx = db::begin_write(&s.pool).await?;
    turn_around(&mut tx, &sid, from, to).await?;
    for sql in [
        "INSERT OR IGNORE INTO ha_cleanup (instance_id, node_id) VALUES (?1, ?2)",
        "DELETE FROM instance_snapshots WHERE instance_id = ?1",
    ] {
        sqlx::query(sql)
            .bind(&sid)
            .bind(from)
            .execute(&mut *tx)
            .await?;
    }
    // Un CD que este nodo no tiene no puede impedir que arranque.
    for (iso, eject) in spec.cdroms.iter().zip([
        "UPDATE instances SET cdrom0_image_id = NULL WHERE id = ?",
        "UPDATE instances SET cdrom1_image_id = NULL WHERE id = ?",
    ]) {
        if let Some(iso) = iso
            .as_ref()
            .filter(|n| !images.iter().any(|i| i.name == **n))
        {
            sqlx::query(eject).bind(&sid).execute(&mut *tx).await?;
            let log = format!("el nodo no tiene la ISO {iso}: la VM arranca sin ese CD");
            let _ = progress.send(Progress::Log(log)).await;
        }
    }
    for f in &spec.folders {
        let log = format!(
            "la carpeta compartida {} es del otro nodo: la VM arranca sin ella",
            f.name
        );
        let _ = progress.send(Progress::Log(log)).await;
    }
    tx.commit().await?;
    let spec = load_spec(s, vm).await.map_err(plain)?;
    boot(s, &spec).await.map_err(plain)?;
    refresh(s, vm, Some(DesiredState::Running))
        .await
        .map_err(plain)?;
    sync_dhcp_logged(s).await;
    Ok(())
}

/// Borra las copias que ya no hacen falta: réplicas quitadas y VMs borradas.
async fn tidy(s: &AppState) -> Result<(), ApiError> {
    let gone: Vec<(String, String)> = sqlx::query_as(
        "SELECT instance_id, node_id FROM replicas
         WHERE removed = 1 OR instance_id NOT IN (SELECT id FROM instances)",
    )
    .fetch_all(&s.pool)
    .await?;
    for (sid, to) in gone {
        let Ok(vm) = Uuid::parse_str(&sid) else {
            continue;
        };
        let Some(dest) = s.nodes.read().unwrap().get(&to).cloned() else {
            continue;
        };
        let Some(_guard) = s
            .locks
            .try_lock(key(vm))
            .filter(|_| s.down.since(&to).is_none())
        else {
            continue;
        };
        if let Err(e) = dest.replica_delete(vm).await {
            warn!(%vm, node = %to, "no se pudo borrar la réplica: {e:#}");
            continue;
        }
        // QEMU deja de apuntar lo que cambia; si no se puede, lo olvida al apagarse.
        if let Some(_vm) = s.locks.try_lock(vm)
            && let Ok(src) = s.node_of(vm).await
        {
            let _ = src.replica_sent(vm, None).await;
        }
        // Con la condición: pudo volver a pedirse mientras tanto.
        sqlx::query(
            "DELETE FROM replicas WHERE instance_id = ? AND node_id = ?
             AND (removed = 1 OR instance_id NOT IN (SELECT id FROM instances))",
        )
        .bind(&sid)
        .bind(&to)
        .execute(&s.pool)
        .await?;
    }
    Ok(())
}

/// Las que tocan. No son tareas: cada pocos minutos llenarían la lista. Avisa cuando una empieza a fallar y
/// cuando vuelve a ir bien.
async fn run_due(s: &AppState, now: i64) -> Result<Vec<JoinHandle<()>>, ApiError> {
    let due: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT r.instance_id, i.number || ' (' || i.name || ')', i.node_id, r.node_id FROM replicas r JOIN instances i ON i.id = r.instance_id
         WHERE r.removed = 0 AND r.enabled = 1 AND COALESCE(r.last_try_at, 0) + r.every_min * 60 <= ?
         ORDER BY r.last_try_at",
    )
    .bind(now)
    .fetch_all(&s.pool)
    .await?;
    let mut started = vec![];
    for (sid, name, from, to) in due {
        // De un nodo caído ya se avisa; en cuanto vuelva, le toca.
        if s.down.since(&from).is_some() || s.down.since(&to).is_some() {
            continue;
        }
        let Some((vm, guard)) = Uuid::parse_str(&sid)
            .ok()
            .and_then(|vm| Some((vm, s.locks.try_lock(key(vm))?)))
        else {
            continue;
        };
        let s = s.clone();
        started.push(tokio::spawn(async move {
            let _turn = TURN.acquire().await;
            let failing = async || -> sqlx::Result<Option<String>> {
                let row = sqlx::query_scalar(
                    "SELECT error FROM replicas WHERE instance_id = ? AND node_id = ?",
                );
                let row = row.bind(&sid).bind(&to).fetch_optional(&s.pool).await?;
                Ok(row.flatten())
            };
            let before = failing().await;
            // Sin receptor: los avances se descartan sin esperar.
            let (tx, _) = mpsc::channel(1);
            let done = replicate(&s, vm, &to, guard, &tx).await;
            if let Err(e) = &done {
                warn!(%vm, node = %to, "réplica: {e:#}");
            }
            let (Ok(before), Ok(after)) = (before, failing().await) else {
                return;
            };
            let (event, text) = match (before, after) {
                (None, Some(e)) => ("replica_failed", format!("no se pudo replicar la VM {name}: {e}")),
                (Some(_), None) => ("replica_ok", format!("la VM {name} se vuelve a replicar")),
                _ => return,
            };
            let body = serde_json::json!({ "event": event, "instance_id": sid, "text": format!("Nidal: {text}") });
            notify::broadcast(s.pool.clone(), s.notify_webhook.clone(), body).await;
        }));
    }
    Ok(started)
}

pub fn spawn_scheduler(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        loop {
            tick.tick().await;
            for done in [tidy(&state).await, run_due(&state, now()).await.map(drop)] {
                if let Err(e) = done {
                    error!("réplicas: {e:?}");
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use nidal_common::ObservedState;
    use serde_json::json;

    use super::*;
    use crate::testutil::{FakeNode, TEST_KEY, TestApp, webhook};

    async fn due(app: &TestApp) {
        // Como si hubiera pasado una semana.
        for job in run_due(&app.state, now() + 700_000).await.unwrap() {
            job.await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_vm_is_replicated_and_taken_over() {
        let mut app = TestApp::new().await;
        let (url, mut hook) = webhook().await;
        app.state.notify_webhook = Some(url);
        let (n2, n3) = (Arc::new(FakeNode::default()), Arc::new(FakeNode::default()));
        for (id, n) in [("n2", &n2), ("n3", &n3)] {
            app.state
                .nodes
                .write()
                .unwrap()
                .insert(id.into(), n.clone());
            sqlx::query("INSERT INTO nodes (id, name, url, created_at) VALUES (?1, ?1, 'https://' || ?1, 0)")
                .bind(id)
                .execute(&app.state.pool)
                .await
                .unwrap();
        }
        let body = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        let (st, v) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let sid = v["id"].as_str().unwrap().to_owned();
        let vm = Uuid::parse_str(&sid).unwrap();
        sqlx::query("UPDATE instances SET node_id = 'n2'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        n2.set_state(vm, ObservedState::Running);
        let row = async || app.call("GET", "/api/replicas", None).await.1[0].clone();
        let new = |node: &str, every: u32| {
            Some(json!({"instance_id": sid, "node_id": node, "every_min": every}))
        };
        for (node, every, want) in [
            ("n3", 4, StatusCode::BAD_REQUEST),
            ("n2", 15, StatusCode::CONFLICT),
            ("n9", 15, StatusCode::NOT_FOUND),
            ("n3", 15, StatusCode::CREATED),
            ("local", 15, StatusCode::CONFLICT),
        ] {
            let (st, v) = app.call("POST", "/api/replicas", new(node, every)).await;
            assert_eq!(st, want, "{node} {every}: {v}");
        }

        // Entera, después solo los cambios, y nada si está apagada y no cambia.
        due(&app).await;
        let v = row().await;
        assert_eq!(
            (v["bytes"].as_i64(), &v["error"]),
            (Some(1000), &json!(null)),
            "{v}"
        );
        assert!(v["last_ok_at"].is_i64() && v["running"] == false);
        due(&app).await;
        assert_eq!(row().await["bytes"], 10);
        n2.set_state(vm, ObservedState::Stopped);
        due(&app).await;
        assert_eq!(row().await["bytes"], 0);
        assert_eq!(
            n3.calls().iter().filter(|c| *c == "replica_apply").count(),
            2
        );
        // Sin mapa de cambios se compara con lo que tiene el destino, y viaja solo lo distinto.
        n2.lost_map.store(true, Ordering::SeqCst);
        due(&app).await;
        assert_eq!(row().await["bytes"], 20);
        assert!(n3.calls().contains(&"replica_sums [0]".to_owned()));
        n2.lost_map.store(false, Ordering::SeqCst);
        // Aún no le toca.
        assert!(run_due(&app.state, now()).await.unwrap().is_empty());

        // Falla: un aviso, y otro cuando se arregla. La réplica buena sigue siendo la de antes.
        n2.set_state(vm, ObservedState::Running);
        n3.down.store(true, Ordering::SeqCst);
        let good = row().await["last_ok_at"].clone();
        due(&app).await;
        due(&app).await;
        let v = row().await;
        assert!(v["error"].is_string() && v["last_ok_at"] == good, "{v}");
        n3.down.store(false, Ordering::SeqCst);
        due(&app).await;
        assert_eq!(hook.recv().await.unwrap()["event"], "replica_failed");
        assert_eq!(hook.recv().await.unwrap()["event"], "replica_ok");

        // Con el nodo de la VM en línea, o recién caído, no se enciende.
        let start = format!("/api/replicas/{vm}/start");
        assert_eq!(app.call("POST", &start, None).await.0, StatusCode::CONFLICT);
        let down = |since| app.state.down.set_for_test("n2", since);
        down(now());
        assert_eq!(app.call("POST", &start, None).await.0, StatusCode::CONFLICT);
        down(now() - DEAD_AFTER);
        assert_eq!(row().await["can_start"], true);
        sqlx::query("INSERT INTO images (id, project_id, name, path, format, size_bytes, created_at) SELECT 'cd', project_id, 'x.iso', '/x.iso', 'iso', 1, 0 FROM instances")
            .execute(&app.state.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE instances SET cdrom0_image_id = 'cd'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        for sql in [
            "INSERT INTO shared_folders (node_id, name, path) VALUES ('n2', 'fotos', '/srv/fotos')",
            "INSERT INTO instance_folders SELECT i.id, f.id, 0 FROM instances i, shared_folders f",
        ] {
            sqlx::query(sql).execute(&app.state.pool).await.unwrap();
        }
        let (st, v) = app.call("POST", &start, None).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        let task = format!("/api/tasks/{}", v["task_id"].as_str().unwrap());
        for _ in 0..100 {
            if app.call("GET", &task, None).await.1["status"] != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (_, v) = app.call("GET", &task, None).await;
        assert_eq!(v["status"], "succeeded", "{v}");
        let (_, v) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(
            (&v["node"], &v["desired_state"]),
            (&json!("n3"), &json!("running")),
            "{v}"
        );
        assert_eq!(v["folders"], json!([]), "la carpeta es del otro nodo");
        assert_eq!(n3.observe_state(vm), ObservedState::Running);
        // El nodo que vuelve suelta la suya y pasa a guardar la réplica.
        let v = row().await;
        assert_eq!(
            (&v["source"], &v["node_id"], &v["last_ok_at"]),
            (&json!("n3"), &json!("n2"), &json!(null))
        );
        crate::ha::beat(&app.state).await;
        assert!(n2.calls().contains(&"release_instance".to_owned()));
        due(&app).await;
        assert_eq!(row().await["error"], json!(null));
        assert!(n2.calls().contains(&"replica_apply".to_owned()));

        // Protegida: se enciende sola con una réplica reciente; con una vieja, no.
        let ha = async |on: bool| {
            app.call("PATCH", "/api/instances/web", Some(json!({"ha": on})))
                .await
                .0
        };
        n3.set_state(vm, ObservedState::Stopped);
        app.call(
            "POST",
            "/api/instances/web/stop",
            Some(json!({"force": true})),
        )
        .await;
        assert_eq!(ha(true).await, StatusCode::OK);
        let one = format!("/api/replicas/{vm}");
        assert_eq!(app.call("DELETE", &one, None).await.0, StatusCode::CONFLICT);
        sqlx::query("UPDATE instances SET desired_state = 'running'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        let old = now() - FRESH_MIN - 1000;
        let age = async |at: i64| {
            sqlx::query("UPDATE replicas SET last_ok_at = ?")
                .bind(at)
                .execute(&app.state.pool)
                .await
                .unwrap()
        };
        age(old).await;
        n3.down.store(true, Ordering::SeqCst);
        app.state.down.set_for_test("n3", now() - 200);
        let (tx, _) = mpsc::channel(1);
        let e = recover(&app.state, vm, "n3", &tx)
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("enciéndela tú"), "{e}");
        age(now() - 900).await;
        crate::ha::recover(&app.state).await;
        for _ in 0..100 {
            if row().await["source"] == "n2" && n2.observe_state(vm) == ObservedState::Running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(n2.observe_state(vm), ObservedState::Running);
        assert_eq!(row().await["node_id"], "n3");
    }

    #[tokio::test]
    async fn removed_replicas_are_deleted_when_the_node_answers() {
        let app = TestApp::new().await;
        let n2 = Arc::new(FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), n2.clone());
        sqlx::query(
            "INSERT INTO nodes (id, name, url, created_at) VALUES ('n2', 'n2', 'https://n2', 0)",
        )
        .execute(&app.state.pool)
        .await
        .unwrap();
        let body = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        let (_, v) = app.call("POST", "/api/instances", Some(body)).await;
        let vm = v["id"].as_str().unwrap().to_owned();
        let new = json!({"instance_id": vm, "node_id": "n2"});
        let one = format!("/api/replicas/{vm}");
        let rows = async || -> i64 {
            let n = sqlx::query_scalar("SELECT count(*) FROM replicas");
            n.fetch_one(&app.state.pool).await.unwrap()
        };
        assert_eq!(
            app.call("POST", "/api/replicas", Some(new.clone())).await.0,
            StatusCode::CREATED
        );
        let body = json!({"every_min": 60, "enabled": false, "comment": "noche"});
        let (_, v) = app.call("PUT", &one, Some(body)).await;
        assert_eq!(
            (&v["every_min"], &v["enabled"]),
            (&json!(60), &json!(false))
        );
        due(&app).await;
        assert!(
            !n2.calls().contains(&"replica_apply".to_owned()),
            "desactivada"
        );
        assert_eq!(
            app.call("DELETE", &one, None).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            app.call("DELETE", &one, None).await.0,
            StatusCode::NOT_FOUND
        );
        app.state.down.set_for_test("n2", now());
        tidy(&app.state).await.unwrap();
        assert_eq!(rows().await, 1, "el nodo no responde");
        crate::ha::beat(&app.state).await;
        tidy(&app.state).await.unwrap();
        assert_eq!(rows().await, 0);
        // Migrar a quien guarda la réplica: viaja lo que falta, y la guarda el de antes.
        app.call("POST", "/api/replicas", Some(new.clone())).await;
        due(&app).await;
        app.call(
            "POST",
            "/api/instances/web/stop",
            Some(json!({"force": true})),
        )
        .await;
        n2.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
        let to = json!({"node": "n2"});
        let (st, v) = app
            .call("POST", "/api/instances/web/migrate", Some(to))
            .await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        let task = format!("/api/tasks/{}", v["task_id"].as_str().unwrap());
        for _ in 0..100 {
            if app.call("GET", &task, None).await.1["status"] != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (_, v) = app.call("GET", &task, None).await;
        assert_eq!(v["status"], "succeeded", "{v}");
        let calls = n2.calls();
        assert!(
            calls.contains(&"replica_adopt".to_owned())
                && !calls.contains(&"create_instance".to_owned())
        );
        assert!(app.node.calls().contains(&"delete_instance".to_owned()));
        let (_, v) = app.call("GET", "/api/replicas", None).await;
        assert_eq!(
            (&v[0]["source"], &v[0]["node_id"]),
            (&json!("n2"), &json!("local")),
            "{v}"
        );
        assert_eq!(
            app.call("DELETE", &one, None).await.0,
            StatusCode::NO_CONTENT
        );
        tidy(&app.state).await.unwrap();
        sqlx::query("UPDATE instances SET node_id = 'local'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        // Y las de una VM borrada.
        app.call("POST", "/api/replicas", Some(new)).await;
        assert_eq!(rows().await, 1);
        app.call("DELETE", &format!("/api/instances/{vm}"), None)
            .await;
        tidy(&app.state).await.unwrap();
        assert_eq!(rows().await, 0);
        assert_eq!(
            n2.calls().iter().filter(|c| *c == "replica_delete").count(),
            2
        );
    }
}
