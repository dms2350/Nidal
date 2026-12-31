//! Datos de solo lectura del nodo, las redes y los volúmenes (dashboard y páginas de discos y redes).

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use nidal_common::{
    DEFAULT_PROJECT_ID, FieldError, HostCounters, HostInfo, LogQuery, NodeApi, PowerAction,
    SetHostSettings, UpdateAction, cidrs_overlap, is_hostname, nat_bridge, parse_cidr4,
    validate_dns,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::instances::{assignable, host_range};
use super::nics::ip_range;
use super::users::validation;
use crate::AppState;
use crate::auth::{AuthUser, now, random_hex, sha256_hex};
use crate::error::ApiError;
use crate::metrics::NodeUsage;
use crate::perm::Priv;
use crate::reconcile;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_node))
        .routes(routes!(list_nodes))
        .routes(routes!(get_node_by_id))
        .routes(routes!(create_join_token))
        .routes(routes!(join_node))
        .routes(routes!(list_networks, create_network))
        .routes(routes!(update_network, delete_network))
        .routes(routes!(list_volumes))
        .routes(routes!(list_thin_pools))
        .routes(routes!(list_usb))
        .routes(routes!(list_pci))
        .routes(routes!(list_disks))
        .routes(routes!(create_thin_pool))
        .routes(routes!(list_services))
        .routes(routes!(restart_service))
        .routes(routes!(read_log))
        .routes(routes!(power_node))
        .routes(routes!(get_settings, put_settings))
        .routes(routes!(list_updates, start_updates))
}

#[derive(Serialize, ToSchema)]
pub struct NodeView {
    pub info: HostInfo,
    pub counters: HostCounters,
    /// Número de VMs por estado observado.
    pub instances: BTreeMap<String, i64>,
}

#[utoipa::path(get, path = "/api/node", responses(
    (status = 200, body = NodeView),
    (status = 401, description = "Sin credenciales"),
))]
async fn get_node(State(s): State<AppState>, u: AuthUser) -> Result<Json<NodeView>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT state, COUNT(*) FROM instances WHERE project_id = ? GROUP BY state")
            .bind(project)
            .fetch_all(&s.pool)
            .await?;
    Ok(Json(NodeView {
        info: s.node.host_info().await?,
        counters: s.node.host_sample().await?,
        instances: rows.into_iter().collect(),
    }))
}

#[utoipa::path(get, path = "/api/nodes/{id}", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = NodeView),
    (status = 404, description = "No existe el nodo"),
    (status = 500, description = "El nodo no responde"),
))]
async fn get_node_by_id(
    State(s): State<AppState>,
    u: AuthUser,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<NodeView>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let node = s.nodes.read().unwrap().get(&id).cloned();
    let node = node.ok_or_else(|| ApiError::NotFound(format!("no existe el nodo {id}")))?;
    // Igual que en /api/node pero solo con las VMs que viven en este nodo.
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT state, COUNT(*) FROM instances WHERE COALESCE(node_id, 'local') = ? GROUP BY state",
    )
    .bind(&id)
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(NodeView {
        info: node.host_info().await?,
        counters: node.host_sample().await?,
        instances: rows.into_iter().collect(),
    }))
}

#[derive(Serialize, ToSchema)]
pub struct NodeEntry {
    pub id: String,
    pub name: String,
    /// URL del agente remoto; `null` en el nodo local.
    pub url: Option<String>,
    /// Número de VMs que viven en el nodo.
    pub instances: i64,
    /// Responde al latido del control (el nodo local, siempre).
    pub online: bool,
    /// Desde cuándo no responde (segundos Unix); `null` si está en línea.
    pub down_since: Option<i64>,
    /// Le queda poco disco libre, o poco en un pool de volúmenes finos: la décima parte, o 20 GiB en
    /// los grandes.
    pub low_disk: bool,
    /// Le queda poca memoria libre: la décima parte, o 1 GiB en los que tienen más de 10.
    pub low_memory: bool,
    /// Le falta `/dev/kvm`: no puede encender VMs.
    pub no_kvm: bool,
    /// Último uso medido (cada 5 s); `null` si no responde o acaba de aparecer.
    pub usage: Option<NodeUsage>,
}

struct NodeRow {
    id: String,
    name: String,
    url: Option<String>,
    instances: i64,
}

#[utoipa::path(get, path = "/api/nodes", responses(
    (status = 200, body = Vec<NodeEntry>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_nodes(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<NodeEntry>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let rows = sqlx::query_as!(
        NodeRow,
        r#"SELECT n.id AS "id!", n.name, n.url,
                  (SELECT COUNT(*) FROM instances i WHERE i.node_id = n.id) AS "instances!: i64"
           FROM nodes n ORDER BY n.id = 'local' DESC, n.name"#
    )
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| {
                let down_since = s.down.since(&r.id);
                NodeEntry {
                    online: down_since.is_none(),
                    down_since,
                    low_disk: s.down.has(&r.id, "disk_low") || s.down.has(&r.id, "pool_low"),
                    low_memory: s.down.has(&r.id, "memory_low"),
                    no_kvm: s.down.has(&r.id, "kvm_missing"),
                    usage: s.metrics.node_usage(&r.id).filter(|_| down_since.is_none()),
                    id: r.id,
                    name: r.name,
                    url: r.url,
                    instances: r.instances,
                }
            })
            .collect(),
    ))
}

#[derive(Serialize, ToSchema)]
pub struct NodeThinPool {
    /// Id del nodo que lo tiene.
    pub node: String,
    #[serde(flatten)]
    pub pool: nidal_common::ThinPool,
}

/// Pools de volúmenes finos de LVM de los nodos que responden, para los discos de sus VMs.
#[utoipa::path(get, path = "/api/thin-pools", responses(
    (status = 200, body = Vec<NodeThinPool>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Audit"),
))]
async fn list_thin_pools(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<NodeThinPool>>, ApiError> {
    u.require(Priv::DatastoreAudit, None)?;
    let mut out = vec![];
    for (id, node) in s.all_nodes() {
        if s.down.since(&id).is_some() {
            continue;
        }
        let info = tokio::time::timeout(crate::ha::BEAT_TIMEOUT, node.host_info()).await;
        let pools = info.ok().and_then(Result::ok).map(|i| i.thin_pools);
        out.extend(pools.into_iter().flatten().map(|pool| NodeThinPool {
            node: id.clone(),
            pool,
        }));
    }
    Ok(Json(out))
}

/// Dispositivos USB enchufados en un nodo, sin los concentradores.
#[utoipa::path(get, path = "/api/nodes/{id}/usb", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = Vec<nidal_common::UsbDevice>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
))]
async fn list_usb(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Vec<nidal_common::UsbDevice>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(find_node(&s, &id)?.usb_devices().await?))
}

/// Dispositivos PCI de un nodo, con su grupo IOMMU. Solo para verlos: aún no se pueden dar a una VM.
#[utoipa::path(get, path = "/api/nodes/{id}/pci", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = Vec<nidal_common::PciDevice>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
))]
async fn list_pci(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Vec<nidal_common::PciDevice>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(find_node(&s, &id)?.pci_devices().await?))
}

/// Discos físicos de un nodo: en qué se usan y su salud.
#[utoipa::path(get, path = "/api/nodes/{id}/disks", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = Vec<nidal_common::HostDisk>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
))]
async fn list_disks(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Vec<nidal_common::HostDisk>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(find_node(&s, &id)?.host_disks().await?))
}

#[derive(Deserialize, ToSchema)]
struct CreateThinPool {
    /// Disco vacío del nodo, como `/dev/sdb`.
    disk: String,
    /// El almacén se llamará `<name>/vms`.
    name: String,
}

/// Hace de un disco vacío un pool de LVM-thin: un almacén de ese nodo para discos de VMs.
#[utoipa::path(post, path = "/api/nodes/{id}/thin-pools", params(("id" = String, Path, description = "Id del nodo")), request_body = CreateThinPool, responses(
    (status = 201, description = "Creado"),
    (status = 400, description = "Nombre no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify o Datastore.Allocate"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El disco no está vacío o no existe, ya hay algo con ese nombre, o el nodo no pudo"),
))]
async fn create_thin_pool(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<CreateThinPool>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    u.require(Priv::DatastoreAllocate, None)?;
    let node = find_node(&s, &id)?;
    if !is_hostname(&req.name) {
        return Err(ApiError::Validation(vec![FieldError {
            field: "name",
            message: "minúsculas, cifras y guiones, empezando por letra".into(),
        }]));
    }
    let made = node.create_thin_pool(&req.disk, &req.name).await;
    made.map_err(|e| ApiError::Conflict(format!("{e:#}")))?;
    tracing::info!(node = %id, "el usuario {} creó el pool {}/vms en {}", u.user_id, req.name, req.disk);
    Ok(StatusCode::CREATED)
}

pub(super) fn find_node(s: &AppState, id: &str) -> Result<Arc<dyn NodeApi>, ApiError> {
    let node = s.nodes.read().unwrap().get(id).cloned();
    node.ok_or_else(|| ApiError::NotFound(format!("el nodo {id} no existe")))
}

/// Servicios de Nidal en un nodo, sin los de cada VM, y los del sistema de los que depende.
#[utoipa::path(get, path = "/api/nodes/{id}/services", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = Vec<nidal_common::Service>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
))]
async fn list_services(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Vec<nidal_common::Service>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(find_node(&s, &id)?.services().await?))
}

/// 409 si hay alguna tarea en marcha, en cualquier nodo: una puede usar varios.
async fn no_tasks(s: &AppState) -> Result<(), ApiError> {
    let running: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE status IN ('queued', 'running')")
            .fetch_one(&s.pool)
            .await?;
    if running > 0 {
        return Err(ApiError::Conflict(
            "hay tareas en marcha y se cortarían: espera a que acaben".into(),
        ));
    }
    Ok(())
}

#[derive(Deserialize, ToSchema)]
struct PowerRequest {
    action: PowerAction,
    /// Nombre del equipo (`info.hostname`), para no equivocarse de nodo.
    hostname: String,
}

/// Reinicia o apaga el equipo. Antes se apagan sus VMs, cada una con su plazo.
#[utoipa::path(post, path = "/api/nodes/{id}/power", params(("id" = String, Path, description = "Id del nodo")), request_body = PowerRequest, responses(
    (status = 202, description = "Pedido; empieza un segundo después de contestar"),
    (status = 400, description = "Ese no es el nombre del equipo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Hay tareas en marcha que se cortarían, o el nodo lo rechazó"),
))]
async fn power_node(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<PowerRequest>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let node = find_node(&s, &id)?;
    if req.hostname != node.host_info().await?.hostname {
        return Err(ApiError::Validation(vec![FieldError {
            field: "hostname",
            message: "no es el nombre de este equipo".into(),
        }]));
    }
    no_tasks(&s).await?;
    let asked = node.power(req.action).await;
    asked.map_err(|e| ApiError::Conflict(format!("{e:#}")))?;
    Ok(StatusCode::ACCEPTED)
}

/// Reinicia un servicio de Nidal, o uno del sistema de los que lo permiten. Las VMs siguen encendidas.
#[utoipa::path(post, path = "/api/nodes/{id}/services/{name}/restart", params(
    ("id" = String, Path, description = "Id del nodo"),
    ("name" = String, Path, description = "Unidad, como nidal-server.service"),
), responses(
    (status = 204, description = "Hecho; el propio Nidal se reinicia un segundo después de contestar"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe el nodo"),
    (status = 409, description = "No se puede reiniciar, o hay tareas en marcha que se cortarían"),
))]
async fn restart_service(
    State(s): State<AppState>,
    u: AuthUser,
    Path((id, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let node = find_node(&s, &id)?;
    // Los del sistema no cortan ninguna.
    if name.starts_with("nidal-") {
        no_tasks(&s).await?;
    }
    let restarted = node.restart_service(&name).await;
    restarted.map_err(|e| ApiError::Conflict(format!("{e:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Hora y DNS del equipo.
#[utoipa::path(get, path = "/api/nodes/{id}/settings", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = nidal_common::HostSettings),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo leerlo"),
))]
async fn get_settings(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<nidal_common::HostSettings>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let settings = find_node(&s, &id)?.host_settings().await;
    settings
        .map(Json)
        .map_err(|e| ApiError::Conflict(format!("{e:#}")))
}

/// Cambia la zona horaria, el DNS o los dos. Lo que falte se queda como está.
#[utoipa::path(put, path = "/api/nodes/{id}/settings", params(("id" = String, Path, description = "Id del nodo")), request_body = SetHostSettings, responses(
    (status = 200, body = nidal_common::HostSettings, description = "Como queda"),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo cambiarlo"),
))]
async fn put_settings(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<SetHostSettings>,
) -> Result<Json<nidal_common::HostSettings>, ApiError> {
    u.require(Priv::SysModify, None)?;
    let node = find_node(&s, &id)?;
    let conflict = |e: anyhow::Error| ApiError::Conflict(format!("{e:#}"));
    let mut errors: Vec<_> = req
        .dns
        .iter()
        .filter_map(|d| validate_dns(d).err())
        .collect();
    if let Some(zone) = &req.timezone
        && !node
            .host_settings()
            .await
            .map_err(conflict)?
            .timezones
            .contains(zone)
    {
        errors.push(FieldError {
            field: "timezone",
            message: "este equipo no conoce esa zona horaria".into(),
        });
    }
    if !errors.is_empty() {
        return Err(ApiError::Validation(errors));
    }
    node.set_host_settings(&req).await.map_err(conflict)?;
    Ok(Json(node.host_settings().await.map_err(conflict)?))
}

/// Actualizaciones de Debian pendientes en un nodo.
#[utoipa::path(get, path = "/api/nodes/{id}/updates", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = nidal_common::HostUpdates),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo leerlas"),
))]
async fn list_updates(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<nidal_common::HostUpdates>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let updates = find_node(&s, &id)?.host_updates().await;
    updates
        .map(Json)
        .map_err(|e| ApiError::Conflict(format!("{e:#}")))
}

#[derive(Deserialize, ToSchema)]
struct UpdatesRequest {
    action: UpdateAction,
}

/// Busca o instala las actualizaciones de Debian. Las VMs siguen encendidas y el equipo no se reinicia.
#[utoipa::path(post, path = "/api/nodes/{id}/updates", params(("id" = String, Path, description = "Id del nodo")), request_body = UpdatesRequest, responses(
    (status = 202, description = "En marcha; cómo va, en el mismo sitio con GET"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Ya hay una en curso, o el nodo lo rechazó"),
))]
async fn start_updates(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdatesRequest>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let started = find_node(&s, &id)?.start_updates(req.action).await;
    started.map_err(|e| ApiError::Conflict(format!("{e:#}")))?;
    Ok(StatusCode::ACCEPTED)
}

/// Registro del equipo. Puede decir más de lo que ve quien solo mira: pide poder cambiar el nodo.
#[utoipa::path(get, path = "/api/nodes/{id}/log", params(("id" = String, Path, description = "Id del nodo"), LogQuery), responses(
    (status = 200, body = Vec<nidal_common::LogEntry>, description = "Las últimas 500 líneas que cumplen el filtro, en orden"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo leerlo"),
))]
async fn read_log(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Query(q): Query<LogQuery>,
) -> Result<Json<Vec<nidal_common::LogEntry>>, ApiError> {
    u.require(Priv::SysModify, None)?;
    let lines = find_node(&s, &id)?.log(&q).await;
    lines
        .map(Json)
        .map_err(|e| ApiError::Conflict(format!("{e:#}")))
}

/// Validez de un token para unir un nodo.
const JOIN_TOKEN_TTL_SECS: i64 = 3600;

#[derive(Serialize, ToSchema)]
pub struct JoinToken {
    /// Se muestra una sola vez; sirve para un único `nidal node join`.
    pub token: String,
    /// Segundos Unix.
    pub expires_at: i64,
    /// CA de este Nidal, en PEM: el equipo nuevo comprueba con ella que habla con él.
    pub ca: Option<String>,
}

#[utoipa::path(post, path = "/api/nodes/tokens", responses(
    (status = 201, body = JoinToken),
    (status = 403, description = "Falta Sys.Modify"),
))]
async fn create_join_token(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<(StatusCode, Json<JoinToken>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let token = format!("nidaljoin_{}", random_hex(32)?);
    let expires_at = now() + JOIN_TOKEN_TTL_SECS;
    sqlx::query("DELETE FROM node_tokens WHERE expires_at <= ?")
        .bind(now())
        .execute(&s.pool)
        .await?;
    sqlx::query("INSERT INTO node_tokens (token_hash, expires_at) VALUES (?, ?)")
        .bind(sha256_hex(&token))
        .bind(expires_at)
        .execute(&s.pool)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(JoinToken {
            token,
            expires_at,
            ca: s.ca.as_ref().map(|c| c.pem.clone()),
        }),
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct JoinRequest {
    pub token: String,
    /// Nombre del nodo (como un hostname).
    pub name: String,
    /// URL HTTPS de su agente (`nidal-server --agent-only`).
    pub url: String,
    /// CSR PEM con la clave del agente y sus SAN.
    pub csr: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct JoinResponse {
    pub id: String,
    /// Certificado del agente firmado por la CA del control.
    pub cert: String,
    /// CA del control: `--client-ca` del agente.
    pub ca: String,
}

/// Une un nodo. Sin sesión: lo autoriza el token, que se consume aunque luego falle algo
/// del nodo (nombre repetido), para que no se pueda probar con él una y otra vez.
#[utoipa::path(post, path = "/api/nodes/join", request_body = JoinRequest, responses(
    (status = 201, body = JoinResponse),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Token no válido, caducado o ya usado"),
    (status = 409, description = "Ya hay un nodo con ese nombre o el control no tiene CA"),
))]
async fn join_node(
    State(s): State<AppState>,
    Json(req): Json<JoinRequest>,
) -> Result<(StatusCode, Json<JoinResponse>), ApiError> {
    let used = sqlx::query("DELETE FROM node_tokens WHERE token_hash = ? AND expires_at > ?")
        .bind(sha256_hex(&req.token))
        .bind(now())
        .execute(&s.pool)
        .await?
        .rows_affected();
    if used != 1 {
        return Err(ApiError::Unauthorized);
    }
    let mut errors = vec![];
    if !nidal_common::is_hostname(&req.name) {
        errors.push(nidal_common::FieldError {
            field: "name",
            message: "debe ser un hostname: minúsculas, dígitos y guiones".into(),
        });
    }
    let url_ok = reqwest::Url::parse(&req.url)
        .is_ok_and(|u| u.scheme() == "https" && u.host().is_some() && u.path() == "/");
    if !url_ok {
        errors.push(nidal_common::FieldError {
            field: "url",
            message: "debe ser https://host:puerto".into(),
        });
    }
    if !errors.is_empty() {
        return Err(ApiError::Validation(errors));
    }
    let ca = s.ca.as_ref().ok_or_else(|| {
        ApiError::Conflict("el control no tiene CA (falta tls/ca-key.pem)".into())
    })?;
    let cert = ca.sign_node(&req.name, &req.csr).map_err(|e| {
        ApiError::Validation(vec![nidal_common::FieldError {
            field: "csr",
            message: format!("{e:#}"),
        }])
    })?;
    let id = uuid::Uuid::new_v4().to_string();
    let inserted = sqlx::query(
        "INSERT INTO nodes (id, name, url, cert_fingerprint, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&req.name)
    .bind(req.url.trim_end_matches('/'))
    .bind(&cert.fingerprint)
    .bind(now())
    .execute(&s.pool)
    .await;
    match inserted {
        Err(e)
            if e.as_database_error()
                .is_some_and(|d| d.is_unique_violation()) =>
        {
            return Err(ApiError::Conflict(format!("ya hay un nodo {}", req.name)));
        }
        r => r?,
    };
    s.load_remote_nodes().await?;
    Ok((
        StatusCode::CREATED,
        Json(JoinResponse {
            id,
            cert: cert.pem,
            ca: ca.pem.clone(),
        }),
    ))
}

#[derive(Serialize, ToSchema)]
pub struct Lease {
    /// `null` en una red puente: la IP la da el DHCP de la red física.
    ip: Option<String>,
    instance: String,
    /// ID de la VM.
    vm: String,
    /// 0 es la tarjeta principal; las demás, desde 1.
    slot: i64,
    mac: String,
    model: String,
}

#[derive(sqlx::FromRow)]
struct LeaseRow {
    ip: Option<String>,
    instance: String,
    vm: String,
    slot: i64,
    mac: String,
    model: String,
}

/// Lo que se puede cambiar de una red.
#[derive(Serialize, Deserialize, ToSchema, sqlx::FromRow)]
pub struct NetworkDetails {
    #[serde(default)]
    comment: String,
    /// En una red interna, primera y última IP que reparte Nidal; sin ellas, toda la subred.
    #[serde(default)]
    range_start: Option<String>,
    #[serde(default)]
    range_end: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct NetworkView {
    name: String,
    bridge: String,
    /// `nat` (interna, con IPAM, NAT y DHCP de Nidal) o `bridge` (puente a la red física).
    kind: String,
    /// Etiqueta 802.1Q si es una VLAN sobre el puente de `lan`; su `bridge` es `<puente>.<vlan>`.
    vlan: Option<u16>,
    /// En una red puente: si el bridge existe ahora en el host.
    available: bool,
    cidr: String,
    gateway: String,
    /// DNS que reciben las VMs.
    dns: Vec<String>,
    #[serde(flatten)]
    details: NetworkDetails,
    used: u32,
    /// IPs de las que reparte Nidal que quedan.
    free: u32,
    leases: Vec<Lease>,
}

#[utoipa::path(get, path = "/api/networks", responses(
    (status = 200, body = Vec<NetworkView>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_networks(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<NetworkView>>, ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let nets = sqlx::query!(
        r#"SELECT id AS "id!", name AS "name!", bridge AS "bridge!", cidr AS "cidr!", gateway AS "gateway!", kind AS "kind!"
           FROM networks WHERE project_id = ? ORDER BY name"#,
        project
    )
    .fetch_all(&s.pool)
    .await?;
    let mut out = vec![];
    for n in nets {
        let mut leases: Vec<LeaseRow> = sqlx::query_as(
            "SELECT nics.ip, i.name AS instance, i.id AS vm, nics.slot, nics.mac, nics.model
             FROM nics JOIN instances i ON i.id = nics.instance_id
             WHERE nics.network_id = ? ORDER BY i.name, nics.slot",
        )
        .bind(&n.id)
        .fetch_all(&s.pool)
        .await?;
        // Como texto, .10 iría antes que .2.
        let order = |l: &LeaseRow| l.ip.as_ref().and_then(|ip| ip.parse::<Ipv4Addr>().ok());
        leases.sort_by_key(order);
        let vlan = sqlx::query_scalar("SELECT vlan FROM networks WHERE id = ?")
            .bind(&n.id)
            .fetch_one(&s.pool)
            .await?;
        let details: NetworkDetails =
            sqlx::query_as("SELECT comment, range_start, range_end FROM networks WHERE id = ?")
                .bind(&n.id)
                .fetch_one(&s.pool)
                .await?;
        let used = leases.len() as u32;
        let taken: std::collections::HashSet<_> = leases.iter().filter_map(order).collect();
        let range = ip_range(details.range_start.clone(), details.range_end.clone());
        let free = assignable(&n.cidr, &n.gateway, range)
            .filter(|ip| !taken.contains(ip))
            .count() as u32;
        let available = n.kind == "nat" || s.node.bridge_exists(&n.bridge).await.unwrap_or(false);
        out.push(NetworkView {
            name: n.name,
            bridge: n.bridge,
            kind: n.kind,
            vlan,
            available,
            cidr: n.cidr,
            gateway: n.gateway,
            dns: s.vm_dns.clone(),
            details,
            used,
            free,
            // Sin Sys.Audit, solo las IPs de las VMs que puede ver (los contadores son de toda la red).
            leases: leases
                .into_iter()
                .filter(|l| u.can(Priv::SysAudit, None) || u.can(Priv::VmAudit, Some(&l.vm)))
                .map(|l| Lease {
                    ip: l.ip,
                    instance: l.instance,
                    vm: l.vm,
                    slot: l.slot,
                    mac: l.mac,
                    model: l.model,
                })
                .collect(),
        });
    }
    Ok(Json(out))
}

#[derive(Deserialize, ToSchema)]
pub struct CreateNetworkRequest {
    /// Minúsculas, cifras y guiones; `default` y `lan` están reservados.
    pub name: String,
    /// Red VLAN: etiqueta 802.1Q (1 a 4094) que lleva el cable del puente de `lan`.
    #[serde(default)]
    pub vlan: Option<u16>,
    /// Red interna con NAT y DHCP: subred privada de /16 a /29, p. ej. `10.78.0.0/24`. La puerta de
    /// enlace es su primera IP. Se pone esto o `vlan`.
    #[serde(default)]
    pub cidr: Option<String>,
}

/// Una subred privada de /16 a /29, escrita con su dirección de red.
fn parse_subnet(cidr: &str) -> Option<(Ipv4Addr, u8)> {
    parse_cidr4(cidr).filter(|(ip, len)| {
        (16..=29).contains(len) && ip.is_private() && u32::from(*ip) & (u32::MAX >> len) == 0
    })
}

#[utoipa::path(post, path = "/api/networks", request_body = CreateNetworkRequest, responses(
    (status = 201, description = "Creada; una VLAN la prepara cada nodo al arrancar en ella una VM"),
    (status = 400, description = "Nombre, etiqueta o subred no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 409, description = "Ya hay una red con ese nombre o esa VLAN, la subred se cruza con otra o con una del host, o el nodo no tiene la red `lan`"),
))]
async fn create_network(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CreateNetworkRequest>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let mut errs = vec![];
    if !is_hostname(&req.name) || ["default", "lan"].contains(&req.name.as_str()) {
        errs.push(FieldError {
            field: "name",
            message: "minúsculas, cifras y guiones, empezando por letra; `default` y `lan` están reservados".into(),
        });
    }
    let subnet = req.cidr.as_deref().and_then(parse_subnet);
    if req.cidr.is_some() == req.vlan.is_some() {
        errs.push(FieldError {
            field: "cidr",
            message: "indica la subred (red interna) o la etiqueta de VLAN, una de las dos".into(),
        });
    } else if req.cidr.is_some() && subnet.is_none() {
        errs.push(FieldError {
            field: "cidr",
            message: "una subred privada de /16 a /29, p. ej. 10.78.0.0/24".into(),
        });
    }
    if req.vlan.is_some_and(|v| !(1..=4094).contains(&v)) {
        errs.push(FieldError {
            field: "vlan",
            message: "de 1 a 4094".into(),
        });
    }
    if !errs.is_empty() {
        return Err(ApiError::Validation(errs));
    }
    let id = uuid::Uuid::new_v4();
    let (kind, bridge, gateway) = match (subnet, req.vlan) {
        (Some(subnet), _) => {
            let others: Vec<(String, String)> =
                sqlx::query_as("SELECT name, cidr FROM networks WHERE kind = 'nat'")
                    .fetch_all(&s.pool)
                    .await?;
            if let Some((name, cidr)) = others
                .iter()
                .find(|(_, c)| parse_cidr4(c).is_some_and(|c| cidrs_overlap(subnet, c)))
            {
                return Err(ApiError::Conflict(format!(
                    "la subred se cruza con la de la red {name} ({cidr})"
                )));
            }
            let gateway = Ipv4Addr::from(u32::from(subnet.0) + 1).to_string();
            ("nat", nat_bridge(id), gateway)
        }
        (None, vlan) => {
            if !s.node.bridge_exists(&s.lan_bridge).await? {
                return Err(ApiError::Conflict(format!(
                    "las VLANs van sobre la red lan, y el nodo no tiene el puente {}",
                    s.lan_bridge
                )));
            }
            let bridge = format!("{}.{}", s.lan_bridge, vlan.unwrap_or_default());
            ("bridge", bridge, String::new())
        }
    };
    sqlx::query(
        "INSERT INTO networks (id, project_id, name, bridge, cidr, gateway, kind, vlan)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id.to_string())
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(&req.name)
    .bind(bridge)
    .bind(subnet.map_or(String::new(), |(ip, len)| format!("{ip}/{len}")))
    .bind(gateway)
    .bind(kind)
    .bind(req.vlan)
    .execute(&s.pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => ApiError::Conflict(format!(
            "ya hay una red llamada {} o con esa VLAN",
            req.name
        )),
        _ => e.into(),
    })?;
    if kind == "nat"
        && let Err(e) = reconcile::sync_networks(&s).await
    {
        sqlx::query("DELETE FROM networks WHERE id = ?")
            .bind(id.to_string())
            .execute(&s.pool)
            .await?;
        return Err(ApiError::Conflict(format!(
            "el nodo no pudo preparar la red: {e:#}"
        )));
    }
    Ok(StatusCode::CREATED)
}

#[utoipa::path(put, path = "/api/networks/{name}", params(("name" = String, Path, description = "Nombre de la red")),
    request_body = NetworkDetails, responses(
    (status = 204, description = "Cambiada; las IPs ya asignadas no cambian, aunque queden fuera del rango"),
    (status = 400, description = "Comentario o rango no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn update_network(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
    Json(req): Json<NetworkDetails>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let cidr: String =
        sqlx::query_scalar("SELECT cidr FROM networks WHERE project_id = ? AND name = ?")
            .bind(DEFAULT_PROJECT_ID.to_string())
            .bind(&name)
            .fetch_optional(&s.pool)
            .await?
            .ok_or_else(|| ApiError::NotFound(format!("la red {name} no existe")))?;
    let comment = req.comment.trim();
    if comment.chars().count() > 200 {
        return Err(validation("comment", "200 caracteres como mucho"));
    }
    let clean = |v: Option<String>| v.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let (start, end) = (clean(req.range_start), clean(req.range_end));
    if start.is_some() || end.is_some() {
        let fits = ip_range(start.clone(), end.clone())
            .zip(host_range(&cidr))
            .is_some_and(|((a, b), (first, last))| {
                let (a, b) = (u32::from(a), u32::from(b));
                first <= a && a <= b && b <= last
            });
        if !fits {
            return Err(validation(
                "range_start",
                "las dos IPs, de menor a mayor y dentro de la subred; solo en redes internas",
            ));
        }
    }
    sqlx::query(
        "UPDATE networks SET comment = ?, range_start = ?, range_end = ? WHERE project_id = ? AND name = ?",
    )
    .bind(comment)
    .bind(start)
    .bind(end)
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(&name)
    .execute(&s.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/networks/{name}", params(("name" = String, Path, description = "Red interna o VLAN")), responses(
    (status = 204, description = "Borrada"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Es `default` o `lan`, o hay VMs en ella"),
))]
async fn delete_network(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    if ["default", "lan"].contains(&name.as_str()) {
        return Err(ApiError::Conflict(format!("la red {name} no se borra")));
    }
    // La clave ajena de `nics` impide borrar una red con VMs.
    let gone = sqlx::query("DELETE FROM networks WHERE project_id = ? AND name = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .bind(&name)
        .execute(&s.pool)
        .await
        .map_err(|e| match &e {
            sqlx::Error::Database(d) if d.is_foreign_key_violation() => {
                ApiError::Conflict(format!("hay VMs en la red {name}: cámbialas de red antes"))
            }
            _ => e.into(),
        })?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::NotFound(format!("la red {name} no existe")));
    }
    // La red ya no existe: si un nodo no la quita ahora, lo hará en la siguiente vuelta.
    if let Err(e) = reconcile::sync_networks(&s).await {
        tracing::error!("redes internas: {e:#}");
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct VolumeView {
    id: String,
    instance: Option<String>,
    /// Relativa al directorio de datos.
    path: String,
    size_bytes: i64,
    base_image: Option<String>,
}

#[utoipa::path(get, path = "/api/volumes", responses(
    (status = 200, body = Vec<VolumeView>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_volumes(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<VolumeView>>, ApiError> {
    u.require(Priv::DatastoreAudit, None)?;
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows = sqlx::query_as!(
        VolumeView,
        r#"SELECT v.id AS "id!", i.name AS "instance?", v.path AS "path!", v.size_bytes AS "size_bytes!",
                  img.name AS "base_image?"
           FROM volumes v
           LEFT JOIN instances i ON i.id = v.instance_id
           LEFT JOIN images img ON img.id = v.backing_image_id
           WHERE v.project_id = ? ORDER BY i.name, v.path"#,
        project
    )
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(rows))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use crate::testutil::{TEST_KEY, TestApp};

    /// El rango decide qué IP toca a la siguiente tarjeta y cuántas quedan, y las asignadas no cambian.
    #[tokio::test]
    async fn a_network_range_limits_the_ips_handed_out() {
        let app = TestApp::new().await;
        let vm = |name: &str| json!({"name": name, "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        let net = async || {
            app.call("GET", "/api/networks", None)
                .await
                .1
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["name"] == "default")
                .unwrap()
                .clone()
        };
        let put = async |body| app.call("PUT", "/api/networks/default", Some(body)).await.0;
        app.call("POST", "/api/instances", Some(vm("a"))).await;
        assert_eq!(net().await["free"], 252);
        for bad in [
            json!({"range_start": "10.77.0.50"}),
            json!({"range_start": "10.77.0.60", "range_end": "10.77.0.50"}),
            json!({"range_start": "10.77.0.50", "range_end": "10.77.1.5"}),
            json!({"range_start": "10.77.0.0", "range_end": "10.77.0.9"}),
        ] {
            assert_eq!(put(bad.clone()).await, StatusCode::BAD_REQUEST, "{bad}");
        }
        let range =
            json!({"comment": "Casa", "range_start": "10.77.0.100", "range_end": " 10.77.0.101 "});
        assert_eq!(put(range).await, StatusCode::NO_CONTENT);
        app.call("POST", "/api/instances", Some(vm("b"))).await;
        let nic = json!({"network": "default"});
        let (st, v) = app.call("POST", "/api/instances/a/nics", Some(nic)).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let n = net().await;
        let seen: Vec<_> = n["leases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| {
                (
                    l["ip"].as_str().unwrap(),
                    l["instance"].as_str().unwrap(),
                    l["slot"].as_i64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("10.77.0.2", "a", 0),
                ("10.77.0.100", "b", 0),
                ("10.77.0.101", "a", 1)
            ]
        );
        assert_eq!((&n["free"], &n["comment"]), (&json!(0), &json!("Casa")));
        let (st, _) = app.call("POST", "/api/instances", Some(vm("c"))).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(put(json!({})).await, StatusCode::NO_CONTENT);
        assert_eq!(net().await["free"], 250);
    }

    #[tokio::test]
    async fn join_token_works_once_and_expires() {
        let mut app = TestApp::new().await;
        app.state.ca = Some(std::sync::Arc::new(
            crate::ca::ControlCa::generate().unwrap(),
        ));
        app.router = crate::router(app.state.clone());
        let key = rcgen::KeyPair::generate().unwrap();
        let csr = rcgen::CertificateParams::new(vec!["nodo2.lan".to_owned()])
            .unwrap()
            .serialize_request(&key)
            .unwrap()
            .pem()
            .unwrap();
        let join = |token: &str, name: &str| json!({"token": token, "name": name, "url": "https://nodo2.lan:8007", "csr": csr});

        let (st, v) = app.call("POST", "/api/nodes/tokens", None).await;
        assert_eq!(st, StatusCode::CREATED);
        let token = v["token"].as_str().unwrap().to_owned();

        let (st, _, v) = app
            .raw("POST", "/api/nodes/join", None, Some(join(&token, "nodo2")))
            .await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        assert!(v["cert"].as_str().unwrap().contains("BEGIN CERTIFICATE"));
        assert_eq!(v["ca"], app.state.ca.as_ref().unwrap().pem.as_str());
        let (_, nodes) = app.call("GET", "/api/nodes", None).await;
        assert_eq!(nodes[1]["url"], "https://nodo2.lan:8007");
        let id = v["id"].as_str().unwrap();
        assert!(app.state.nodes.read().unwrap().contains_key(id));

        // Repetido.
        let (st, _, _) = app
            .raw("POST", "/api/nodes/join", None, Some(join(&token, "nodo3")))
            .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        // Caducado.
        let (_, v) = app.call("POST", "/api/nodes/tokens", None).await;
        let old = v["token"].as_str().unwrap().to_owned();
        sqlx::query("UPDATE node_tokens SET expires_at = 0")
            .execute(&app.pool)
            .await
            .unwrap();
        let (st, _, _) = app
            .raw("POST", "/api/nodes/join", None, Some(join(&old, "nodo3")))
            .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        // Nombre repetido con un token bueno: 409.
        let (_, v) = app.call("POST", "/api/nodes/tokens", None).await;
        let t = v["token"].as_str().unwrap().to_owned();
        let (st, _, _) = app
            .raw("POST", "/api/nodes/join", None, Some(join(&t, "nodo2")))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Sin Sys.Modify no se crean tokens.
        let (_, other) = app.user_with_token("ana").await;
        let (st, _) = app.call_as(&other, "POST", "/api/nodes/tokens", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
    #[tokio::test]
    async fn node_networks_and_volumes_report_db_and_node_data() {
        let app = TestApp::new().await;
        let body = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        app.call("POST", "/api/instances", Some(body)).await;

        let (st, v) = app.call("GET", "/api/node", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["info"]["hostname"], "fake");
        assert_eq!(v["counters"]["mem_total"], 8u64 << 30);
        assert_eq!(v["instances"]["running"], 1);

        let (st, v) = app.call("GET", "/api/nodes", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            v,
            json!([{"id": "local", "name": "local", "url": null, "instances": 1, "online": true, "down_since": null, "low_disk": false, "low_memory": false, "no_kvm": false, "usage": null}])
        );

        let (st, v) = app.call("GET", "/api/nodes/local", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["info"]["hostname"], "fake");
        assert_eq!(v["instances"], json!({"running": 1}));
        let (st, _) = app.call("GET", "/api/nodes/otro", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        let (st, v) = app.call("GET", "/api/networks", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v[0]["name"], "default");
        assert_eq!(
            (v[0]["used"].as_u64(), v[0]["free"].as_u64()),
            (Some(1), Some(252))
        );
        assert_eq!(v[0]["dns"], json!(["1.1.1.1"]));
        assert_eq!(v[0]["leases"][0]["ip"], "10.77.0.2");
        assert_eq!(v[0]["leases"][0]["instance"], "web");

        let (st, v) = app.call("GET", "/api/volumes", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v[0]["instance"], "web");
        assert_eq!(v[0]["base_image"], "debian-13");
        assert!(v[0]["path"].as_str().unwrap().ends_with("/disk0.qcow2"));
        assert_eq!(v[0]["size_bytes"], 10i64 << 30);
    }

    #[tokio::test]
    async fn vlan_networks() {
        use std::sync::atomic::Ordering;
        let mut app = TestApp::new().await;
        let make = async |app: &TestApp, name: &str, vlan: i64| {
            let body = json!({"name": name, "vlan": vlan});
            app.call("POST", "/api/networks", Some(body)).await.0
        };
        assert_eq!(
            make(&app, "dmz", 100).await,
            StatusCode::CONFLICT,
            "sin lan"
        );
        app.node.lan_bridge.store(true, Ordering::SeqCst);
        for (name, vlan) in [
            ("lan", 5),
            ("default", 5),
            ("A b", 5),
            ("x", 0),
            ("x", 4095),
        ] {
            assert_eq!(
                make(&app, name, vlan).await,
                StatusCode::BAD_REQUEST,
                "{name} {vlan}"
            );
        }
        assert_eq!(make(&app, "dmz", 100).await, StatusCode::CREATED);
        assert_eq!(make(&app, "dmz", 101).await, StatusCode::CONFLICT);
        assert_eq!(make(&app, "otra", 100).await, StatusCode::CONFLICT);
        let (_, other) = app.user_with_token("ana").await;
        let body = Some(json!({"name": "suya", "vlan": 7}));
        let (st, _) = app.call_as(&other, "POST", "/api/networks", body).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _) = app
            .call_as(&other, "DELETE", "/api/networks/dmz", None)
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // La VM lleva la VLAN en el puente que recibe el agente, también tras cambiar el de `lan`.
        let body = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY],
            "network": "dmz", "ip": "10.5.0.2/24", "gateway": "10.5.0.1"});
        let (st, vm) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::CREATED, "{vm}");
        app.state.lan_bridge = "br9".into();
        crate::reconcile::reconcile(&app.state, false)
            .await
            .unwrap();
        let id = vm["id"].as_str().unwrap().parse().unwrap();
        let spec = crate::api::instances::load_spec(&app.state, id)
            .await
            .unwrap();
        assert_eq!(spec.nic.bridge, "br9.100");
        let (_, nets) = app.call("GET", "/api/networks", None).await;
        let dmz = nets
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == "dmz")
            .unwrap();
        assert_eq!(
            (&dmz["vlan"], &dmz["kind"]),
            (&json!(100), &json!("bridge"))
        );
        assert_eq!(dmz["leases"][0]["instance"], "web");

        let del = async |name: &str| {
            app.call("DELETE", &format!("/api/networks/{name}"), None)
                .await
                .0
        };
        for name in ["dmz", "lan", "default"] {
            assert_eq!(del(name).await, StatusCode::CONFLICT, "{name}");
        }
        app.call("DELETE", "/api/instances/web", None).await;
        assert_eq!(del("dmz").await, StatusCode::NO_CONTENT);
        assert_eq!(del("dmz").await, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn extra_internal_networks() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        let make = async |name: &str, cidr: &str| {
            let body = json!({"name": name, "cidr": cidr});
            app.call("POST", "/api/networks", Some(body)).await.0
        };
        for cidr in [
            "10.78.0.0",
            "10.78.0.5/24",
            "10.0.0.0/8",
            "10.78.0.0/30",
            "8.8.8.0/24",
            "x",
        ] {
            assert_eq!(make("dev", cidr).await, StatusCode::BAD_REQUEST, "{cidr}");
        }
        for body in [
            json!({"name": "dev"}),
            json!({"name": "dev", "cidr": "10.78.0.0/24", "vlan": 5}),
        ] {
            let (st, _) = app.call("POST", "/api/networks", Some(body)).await;
            assert_eq!(st, StatusCode::BAD_REQUEST);
        }
        assert_eq!(
            make("dev", "10.77.0.0/16").await,
            StatusCode::CONFLICT,
            "contiene la de default"
        );
        // Si el nodo no la puede crear, no queda registrada.
        app.node.fail_networks.store(true, Ordering::SeqCst);
        assert_eq!(make("dev", "10.78.0.0/24").await, StatusCode::CONFLICT);
        app.node.fail_networks.store(false, Ordering::SeqCst);
        assert_eq!(make("dev", "10.78.0.0/24").await, StatusCode::CREATED);
        assert_eq!(make("dev", "10.79.0.0/24").await, StatusCode::CONFLICT);
        assert_eq!(make("otra", "10.78.0.128/25").await, StatusCode::CONFLICT);
        let sent = app.node.networks.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].gateway_cidr, "10.78.0.1/24");
        assert!(sent[0].bridge.starts_with("nidaln"), "{sent:?}");
        assert!(!sent[0].dns.is_empty());

        // Una VM en ella recibe la primera IP libre, su bridge y su reserva de DHCP.
        let body = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY],
            "network": "dev"});
        let (st, vm) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::CREATED, "{vm}");
        assert_eq!(vm["ip"], "10.78.0.2");
        let id = vm["id"].as_str().unwrap().parse().unwrap();
        let spec = crate::api::instances::load_spec(&app.state, id)
            .await
            .unwrap();
        assert_eq!(spec.nic.bridge, sent[0].bridge);
        assert_eq!(app.node.dhcp.lock().unwrap()[0].ip, "10.78.0.2");

        let del = async || app.call("DELETE", "/api/networks/dev", None).await.0;
        assert_eq!(del().await, StatusCode::CONFLICT);
        app.call("DELETE", "/api/instances/web", None).await;
        assert_eq!(del().await, StatusCode::NO_CONTENT);
        assert!(app.node.networks.lock().unwrap().is_empty());
    }
}
