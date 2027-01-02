//! Lo del equipo de cada nodo: notas, opciones, fichero hosts, encendido por la red, servicios y quitar almacenes
//! (docs/fase63-plan.md).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{HostNic, is_hostname, parse_mac};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::backup_stores::{disk_node, ensure_unused};
use super::node::find_node;
use super::notes::{Notes, check_notes};
use super::users::validation;
use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;

const MAX_START_DELAY: u32 = 300;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_node_notes, put_node_notes))
        .routes(routes!(get_node_options, put_node_options))
        .routes(routes!(wake_node))
        .routes(routes!(get_hosts, put_hosts))
        .routes(routes!(start_service))
        .routes(routes!(stop_service))
        .routes(routes!(get_changelog))
        .routes(routes!(remove_thin_pool))
        .routes(routes!(remove_disk_store))
}

fn conflict(e: anyhow::Error) -> ApiError {
    ApiError::Conflict(format!("{e:#}"))
}

/// Notas de un nodo.
#[utoipa::path(get, path = "/api/nodes/{id}/notes", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = Notes),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
))]
async fn get_node_notes(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Notes>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    find_node(&s, &id)?;
    let notes = sqlx::query_scalar("SELECT notes FROM nodes WHERE id = ?")
        .bind(&id)
        .fetch_one(&s.pool)
        .await?;
    Ok(Json(Notes { notes }))
}

/// Cambia las notas de un nodo.
#[utoipa::path(put, path = "/api/nodes/{id}/notes", params(("id" = String, Path, description = "Id del nodo")), request_body = Notes, responses(
    (status = 200, body = Notes),
    (status = 400, description = "Demasiado largas"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn put_node_notes(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<Notes>,
) -> Result<Json<Notes>, ApiError> {
    u.require(Priv::SysModify, None)?;
    find_node(&s, &id)?;
    check_notes(&req)?;
    sqlx::query("UPDATE nodes SET notes = ? WHERE id = ?")
        .bind(&req.notes)
        .bind(&id)
        .execute(&s.pool)
        .await?;
    Ok(Json(req))
}

#[derive(Serialize, Deserialize, ToSchema, sqlx::FromRow)]
struct NodeOptions {
    /// Segundos que espera al arrancar antes de encender la primera VM: de 0 a 300.
    start_delay: u32,
    /// Dirección MAC para encenderlo por la red desde otro nodo; vacía, no se puede.
    wol_mac: String,
}

#[derive(Serialize, ToSchema)]
struct NodeOptionsView {
    #[serde(flatten)]
    options: NodeOptions,
    /// Sus tarjetas físicas; ninguna si no responde.
    nics: Vec<HostNic>,
}

async fn read_options(s: &AppState, id: &str) -> Result<NodeOptions, ApiError> {
    let row = sqlx::query_as("SELECT start_delay, wol_mac FROM nodes WHERE id = ?");
    Ok(row.bind(id).fetch_one(&s.pool).await?)
}

/// Opciones de un nodo.
#[utoipa::path(get, path = "/api/nodes/{id}/options", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = NodeOptionsView),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
))]
async fn get_node_options(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<NodeOptionsView>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let node = find_node(&s, &id)?;
    let info = match s.down.since(&id) {
        None => node.host_info().await.ok(),
        Some(_) => None,
    };
    Ok(Json(NodeOptionsView {
        options: read_options(&s, &id).await?,
        nics: info.map(|i| i.nics).unwrap_or_default(),
    }))
}

/// Cambia las opciones de un nodo, también si está apagado.
#[utoipa::path(put, path = "/api/nodes/{id}/options", params(("id" = String, Path, description = "Id del nodo")), request_body = NodeOptions, responses(
    (status = 204, description = "Cambiadas"),
    (status = 400, description = "Espera o MAC no válidas"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn put_node_options(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<NodeOptions>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    find_node(&s, &id)?;
    if req.start_delay > MAX_START_DELAY {
        return Err(validation("start_delay", "de 0 a 300 segundos"));
    }
    let mac = req.wol_mac.trim().to_ascii_lowercase();
    if !mac.is_empty() && parse_mac(&mac).is_none() {
        return Err(validation("wol_mac", "como aa:bb:cc:dd:ee:ff"));
    }
    sqlx::query("UPDATE nodes SET start_delay = ?, wol_mac = ? WHERE id = ?")
        .bind(req.start_delay)
        .bind(mac)
        .bind(&id)
        .execute(&s.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Enciende por la red un nodo apagado: el paquete lo mandan los que responden.
#[utoipa::path(post, path = "/api/nodes/{id}/wake", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 202, description = "Enviado. Nadie contesta a ese paquete: si se enciende, el nodo volverá a responder"),
    (status = 409, description = "No tiene MAC, ya responde, o ningún nodo pudo enviarlo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn wake_node(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    find_node(&s, &id)?;
    let mac = read_options(&s, &id).await?.wol_mac;
    if mac.is_empty() {
        return Err(ApiError::Conflict(
            "falta la dirección MAC de ese nodo: ponla en sus opciones".into(),
        ));
    }
    if s.down.since(&id).is_none() {
        return Err(ApiError::Conflict("ese nodo ya está encendido".into()));
    }
    let up = s
        .all_nodes()
        .into_iter()
        .filter(|(n, _)| *n != id && s.down.since(n).is_none());
    let sends = up.map(|(n, node)| {
        let mac = &mac;
        async move {
            let sent = tokio::time::timeout(crate::ha::BEAT_TIMEOUT, node.wake_host(mac)).await;
            match sent {
                Ok(Ok(())) => true,
                Ok(Err(e)) => {
                    tracing::warn!(node = %n, "encendido por la red: {e:#}");
                    false
                }
                Err(_) => false,
            }
        }
    });
    if !futures_util::future::join_all(sends).await.contains(&true) {
        return Err(ApiError::Conflict(
            "ningún nodo pudo enviar el paquete".into(),
        ));
    }
    tracing::info!(node = %id, "el usuario {} pidió encenderlo por la red", u.user_id);
    Ok(StatusCode::ACCEPTED)
}

#[derive(Serialize, ToSchema)]
struct HostsFile {
    text: String,
}

#[derive(Deserialize, ToSchema)]
struct SetHostsFile {
    /// Lo que había al empezar a editarlo: si ya no es eso, no se cambia.
    before: String,
    text: String,
}

/// El fichero `/etc/hosts` de un nodo.
#[utoipa::path(get, path = "/api/nodes/{id}/hosts", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = HostsFile),
    (status = 409, description = "El nodo no pudo leerlo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
))]
async fn get_hosts(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<HostsFile>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let text = find_node(&s, &id)?.hosts_file().await.map_err(conflict)?;
    Ok(Json(HostsFile { text }))
}

/// Cambia el fichero `/etc/hosts` de un nodo. No se pueden quitar las líneas que el equipo necesita.
#[utoipa::path(put, path = "/api/nodes/{id}/hosts", params(("id" = String, Path, description = "Id del nodo")), request_body = SetHostsFile, responses(
    (status = 200, body = HostsFile, description = "Como queda"),
    (status = 409, description = "Una línea no vale, falta una necesaria, o el fichero cambió mientras tanto"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn put_hosts(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<SetHostsFile>,
) -> Result<Json<HostsFile>, ApiError> {
    u.require(Priv::SysModify, None)?;
    let node = find_node(&s, &id)?;
    let set = node.set_hosts_file(&req.before, &req.text).await;
    set.map_err(conflict)?;
    let text = node.hosts_file().await.map_err(conflict)?;
    Ok(Json(HostsFile { text }))
}

async fn switch_service(
    s: AppState,
    u: AuthUser,
    (id, name): (String, String),
    on: bool,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let node = find_node(&s, &id)?;
    node.set_service(&name, on).await.map_err(conflict)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Enciende un servicio del sistema parado.
#[utoipa::path(post, path = "/api/nodes/{id}/services/{name}/start", params(("id" = String, Path, description = "Id del nodo"),
    ("name" = String, Path, description = "Unidad, como cron.service")), responses(
    (status = 204, description = "Hecho"),
    (status = 409, description = "No es de los que se pueden parar, o el nodo no pudo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn start_service(
    State(s): State<AppState>,
    u: AuthUser,
    Path(which): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    switch_service(s, u, which, true).await
}

/// Para un servicio del sistema hasta que se encienda o se reinicie el equipo. Nunca Nidal, el SSH ni la red.
#[utoipa::path(post, path = "/api/nodes/{id}/services/{name}/stop", params(("id" = String, Path, description = "Id del nodo"),
    ("name" = String, Path, description = "Unidad, como cron.service")), responses(
    (status = 204, description = "Hecho"),
    (status = 409, description = "No es de los que se pueden parar, o el nodo no pudo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn stop_service(
    State(s): State<AppState>,
    u: AuthUser,
    Path(which): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    switch_service(s, u, which, false).await
}

#[derive(Serialize, ToSchema)]
struct Changelog {
    /// Vacío si su versión no trae ninguno.
    text: String,
    /// Debian aún no ha publicado los de esta versión.
    unpublished: bool,
}

/// Qué cambia en un paquete desde la versión instalada. El nodo lo descarga de Debian.
#[utoipa::path(get, path = "/api/nodes/{id}/updates/{package}/changelog", params(("id" = String, Path, description = "Id del nodo"),
    ("package" = String, Path, description = "Paquete")), responses(
    (status = 200, body = Changelog),
    (status = 409, description = "No se pudo descargar"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
))]
async fn get_changelog(
    State(s): State<AppState>,
    u: AuthUser,
    Path((id, package)): Path<(String, String)>,
) -> Result<Json<Changelog>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let (text, unpublished) = match find_node(&s, &id)?.changelog(&package).await {
        Err(e) if e.is::<nidal_common::ChangesUnpublished>() => (String::new(), true),
        r => (r.map_err(conflict)?, false),
    };
    Ok(Json(Changelog { text, unpublished }))
}

/// Quita un pool de LVM-thin creado por Nidal, vacío, y deja su disco listo para usarlo en otra cosa.
#[utoipa::path(delete, path = "/api/nodes/{id}/thin-pools/{name}", params(("id" = String, Path, description = "Id del nodo"),
    ("name" = String, Path, description = "El de <name>/vms")), responses(
    (status = 204, description = "Quitado"),
    (status = 409, description = "Guarda algún disco, no lo creó Nidal, o el nodo no pudo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn remove_thin_pool(
    State(s): State<AppState>,
    u: AuthUser,
    Path((id, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    u.require(Priv::DatastoreAllocate, None)?;
    let node = find_node(&s, &id)?;
    if !is_hostname(&name) {
        return Err(validation("name", "ese pool no lo creó Nidal"));
    }
    let store = format!("{name}/vms");
    // Como al crear una VM: que no nazca una en él mientras tanto.
    let _creating = s.locks.lock(Uuid::nil()).await;
    let vms: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM instances WHERE store = ? AND COALESCE(node_id, 'local') = ?",
    )
    .bind(&store)
    .bind(&id)
    .fetch_one(&s.pool)
    .await?;
    if vms > 0 {
        return Err(ApiError::Conflict(format!(
            "{vms} VMs tienen sus discos en {store}: bórralas o muévelas antes"
        )));
    }
    node.remove_thin_pool(&name).await.map_err(conflict)?;
    forget_metrics(&s, &id, &store).await?;
    tracing::info!(node = %id, "el usuario {} quitó el pool {store}", u.user_id);
    Ok(StatusCode::NO_CONTENT)
}

async fn forget_metrics(s: &AppState, node: &str, store: &str) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM store_metrics WHERE store_id = ?")
        .bind(crate::metrics::store_key(Some(node), store))
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// Quita un almacén en un disco creado por Nidal, vacío, y deja su disco listo para usarlo en otra cosa. Para dejar de
/// usarlo sin tocar el disco está `DELETE /api/backup-stores/{name}`.
#[utoipa::path(delete, path = "/api/nodes/{id}/disk-stores/{name}", params(("id" = String, Path, description = "Id del nodo"),
    ("name" = String, Path, description = "Almacén")), responses(
    (status = 204, description = "Quitado"),
    (status = 409, description = "Guarda algo, no está montado, o el nodo no pudo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn remove_disk_store(
    State(s): State<AppState>,
    u: AuthUser,
    Path((id, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    u.require(Priv::DatastoreAllocate, None)?;
    let node = find_node(&s, &id)?;
    if disk_node(&s, &name).await?.as_ref() != Some(&id) {
        return Err(ApiError::NotFound(format!(
            "ese nodo no tiene el almacén {name}"
        )));
    }
    ensure_unused(&s, &name).await?;
    let (disk, enabled): (String, bool) =
        sqlx::query_as("SELECT disk, enabled FROM backup_stores WHERE name = ?")
            .bind(&name)
            .fetch_one(&s.pool)
            .await?;
    if !enabled {
        return Err(ApiError::Conflict(format!(
            "el almacén {name} está desactivado: actívalo para poder ver que está vacío"
        )));
    }
    let uuid = Uuid::parse_str(&disk).map_err(|e| ApiError::Internal(e.to_string()))?;
    // Desactivado, no empieza ninguna copia en él ni se vuelve a montar.
    let enable = async |on: bool| {
        let q = sqlx::query("UPDATE backup_stores SET enabled = ? WHERE name = ?");
        q.bind(on).bind(&name).execute(&s.pool).await
    };
    enable(false).await?;
    if let Err(e) = node.clear_disk_store(&name, uuid).await {
        enable(true).await?;
        s.stores_changed.notify_one();
        return Err(conflict(e));
    }
    sqlx::query("DELETE FROM backup_stores WHERE name = ?")
        .bind(&name)
        .execute(&s.pool)
        .await?;
    forget_metrics(&s, &id, &name).await?;
    tracing::info!(node = %id, "el usuario {} quitó el almacén {name}", u.user_id);
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use serde_json::{Value, json};

    use super::*;
    use crate::testutil::{FakeNode, TEST_KEY, TestApp};

    #[tokio::test]
    async fn notes_options_hosts_and_services_of_a_node() {
        let app = TestApp::new().await;
        let put = async |path: &str, body: Value| {
            app.call("PUT", &format!("/api/nodes/local/{path}"), Some(body))
                .await
        };
        assert_eq!(
            put("notes", json!({"notes": "Armario 2"})).await.0,
            StatusCode::OK
        );
        let (_, v) = app.call("GET", "/api/nodes/local/notes", None).await;
        assert_eq!(v["notes"], "Armario 2");
        let (_, v) = app.call("GET", "/api/notes", None).await;
        assert_eq!(v["notes"], "", "las del centro de datos son otras");
        let long = json!({"notes": "x".repeat(20_001)});
        assert_eq!(put("notes", long).await.0, StatusCode::BAD_REQUEST);

        for (delay, mac, ok) in [
            (300, "AA:bb:cc:dd:ee:ff", true),
            (301, "", false),
            (0, "aa:bb", false),
        ] {
            let (st, _) = put("options", json!({"start_delay": delay, "wol_mac": mac})).await;
            assert_eq!(st == StatusCode::NO_CONTENT, ok, "{delay} {mac}");
        }
        let (_, v) = app.call("GET", "/api/nodes/local/options", None).await;
        assert_eq!(
            (&v["start_delay"], &v["wol_mac"]),
            (&json!(300), &json!("aa:bb:cc:dd:ee:ff"))
        );
        assert_eq!(v["nics"][0]["name"], "eno1");

        let (_, v) = app.call("GET", "/api/nodes/local/hosts", None).await;
        let body = json!({"before": v["text"], "text": "127.0.0.1 localhost\n1.1.1.1 dns\n"});
        assert_eq!(put("hosts", body).await.0, StatusCode::OK);
        let stale = json!({"before": "otro", "text": ""});
        assert_eq!(put("hosts", stale).await.0, StatusCode::CONFLICT);

        let post = async |path: &str| {
            app.call("POST", &format!("/api/nodes/local/{path}"), None)
                .await
                .0
        };
        assert_eq!(
            post("services/cron.service/stop").await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            post("services/cron.service/start").await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            post("services/ssh.service/stop").await,
            StatusCode::CONFLICT
        );
        let (_, v) = app
            .call("GET", "/api/nodes/local/updates/libssl3t64/changelog", None)
            .await;
        assert_eq!(v["text"], "cambios de libssl3t64");
        assert_eq!(v["unpublished"], false);
        let (st, v) = app
            .call(
                "GET",
                "/api/nodes/local/updates/linux-nuevo/changelog",
                None,
            )
            .await;
        assert_eq!((st, &v["unpublished"]), (StatusCode::OK, &true.into()));

        // Quien solo mira no cambia nada, y quien no puede mirar no ve nada.
        let (_, other) = app.user_with_token("ana").await;
        for (m, path) in [
            ("GET", "notes"),
            ("GET", "options"),
            ("GET", "hosts"),
            ("POST", "wake"),
            ("POST", "services/cron.service/stop"),
            ("GET", "updates/x/changelog"),
            ("DELETE", "thin-pools/datos"),
            ("DELETE", "disk-stores/copias"),
        ] {
            let (st, _) = app
                .call_as(&other, m, &format!("/api/nodes/local/{path}"), None)
                .await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{m} {path}");
        }
    }

    #[tokio::test]
    async fn a_node_that_is_off_is_woken_by_the_others() {
        let app = TestApp::new().await;
        let other = Arc::new(FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        sqlx::query(
            "INSERT INTO nodes (id, name, url, created_at) VALUES ('n2', 'n2', 'https://n2', 0)",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        let wake = async || app.call("POST", "/api/nodes/n2/wake", None).await.0;
        assert_eq!(wake().await, StatusCode::CONFLICT, "sin MAC");
        let body = json!({"start_delay": 0, "wol_mac": "aa:bb:cc:dd:ee:02"});
        app.call("PUT", "/api/nodes/n2/options", Some(body)).await;
        assert_eq!(wake().await, StatusCode::CONFLICT, "encendido");
        app.state.down.set_for_test("n2", 5);
        assert_eq!(wake().await, StatusCode::ACCEPTED);
        let sent = "wake_host aa:bb:cc:dd:ee:02".to_owned();
        assert!(app.node.calls().contains(&sent));
        assert!(!other.calls().contains(&sent), "el apagado no puede");
        app.node.down.store(true, Ordering::SeqCst);
        assert_eq!(wake().await, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn only_an_empty_store_is_removed() {
        let app = TestApp::new().await;
        *app.node.thin_pools.lock().unwrap() = vec![nidal_common::ThinPool {
            name: "datos/vms".into(),
            size: 100 << 30,
            free: 100 << 30,
            ..Default::default()
        }];
        let vm = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 256, "ssh_keys": [TEST_KEY],
            "store": "datos/vms"});
        let (st, v) = app.call("POST", "/api/instances", Some(vm)).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let pool = async || {
            app.call("DELETE", "/api/nodes/local/thin-pools/datos", None)
                .await
                .0
        };
        assert_eq!(pool().await, StatusCode::CONFLICT);
        let removed = "remove_thin_pool datos".to_owned();
        assert!(!app.node.calls().contains(&removed));
        app.call("DELETE", "/api/instances/web", None).await;
        assert_eq!(pool().await, StatusCode::NO_CONTENT);
        assert!(app.node.calls().contains(&removed));

        let new = json!({"disk": "/dev/sda", "name": "copias"});
        app.call("POST", "/api/nodes/local/disk-stores", Some(new))
            .await;
        let store = async || {
            app.call("DELETE", "/api/nodes/local/disk-stores/copias", None)
                .await
                .0
        };
        let backup = "INSERT INTO backups (id, project_id, instance_name, created_at, size_bytes, file, vcpus, memory_mb, disk_gb, store)
                      SELECT 'b', id, 'web', 0, 1, 'b', 1, 512, 10, 'copias' FROM projects";
        sqlx::query(backup).execute(&app.pool).await.unwrap();
        assert_eq!(store().await, StatusCode::CONFLICT, "tiene copias");
        sqlx::query("DELETE FROM backups")
            .execute(&app.pool)
            .await
            .unwrap();
        // Si el nodo se niega, el almacén sigue como estaba.
        app.node.fail_mount.store(true, Ordering::SeqCst);
        assert_eq!(store().await, StatusCode::CONFLICT);
        let (_, v) = app.call("GET", "/api/backup-stores", None).await;
        assert_eq!(
            (&v[1]["name"], &v[1]["enabled"]),
            (&json!("copias"), &json!(true))
        );
        app.node.fail_mount.store(false, Ordering::SeqCst);
        assert_eq!(store().await, StatusCode::NO_CONTENT);
        assert_eq!(store().await, StatusCode::NOT_FOUND);
    }
}
