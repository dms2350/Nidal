//! Plano de control: API REST, autenticación, RBAC, tareas y scheduler.

pub mod api;
pub mod auth;
pub mod ca;
pub mod db;
pub mod error;
pub mod ha;
pub mod metrics;
pub mod perm;
pub mod reconcile;
pub mod remote;
pub mod tasks;
#[cfg(test)]
pub mod testutil;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use axum::{Json, Router, routing::get};
use nidal_common::{Health, NodeApi, VERSION};
use sqlx::SqlitePool;
use tokio::sync::OwnedMutexGuard;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

/// Candado por instancia: serializa las operaciones sobre una misma VM.
/// `Uuid::nil()` se usa como candado global de altas (IPAM).
// shortcut: las entradas del mapa no se liberan nunca; basta a escala de un nodo, limpiar al borrar la VM si crece.
#[derive(Default)]
pub struct Locks(Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>);

impl Locks {
    pub async fn lock(&self, id: Uuid) -> OwnedMutexGuard<()> {
        let m = {
            let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
            map.entry(id).or_default().clone()
        };
        m.lock_owned().await
    }

    /// Como `lock`, sin esperar: `None` si otra operación tiene la VM.
    pub fn try_lock(&self, id: Uuid) -> Option<OwnedMutexGuard<()>> {
        let m = {
            let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
            map.entry(id).or_default().clone()
        };
        m.try_lock_owned().ok()
    }
}

/// Límites configurables desde el servidor.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Tamaño máximo de una ISO subida o descargada.
    pub max_iso_bytes: u64,
    /// Tamaño máximo de un disco subido para importar (VMDK, OVA...).
    pub max_import_bytes: u64,
    /// Permite que las descargas por URL apunten a redes privadas (desactivado por defecto).
    pub allow_private_downloads: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_iso_bytes: 16 << 30,
            max_import_bytes: 256 << 30,
            allow_private_downloads: false,
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    /// El nodo local: imágenes, redes, métricas y lo que no es de una VM concreta.
    pub node: Arc<dyn NodeApi>,
    /// Todos los nodos por id (`local` incluido); las VMs se manejan con [`AppState::node_of`].
    pub nodes: Arc<RwLock<HashMap<String, Arc<dyn NodeApi>>>>,
    pub locks: Arc<Locks>,
    /// DNS que reciben las VMs.
    pub vm_dns: Vec<String>,
    pub tasks: Arc<tasks::TaskRegistry>,
    pub limits: Limits,
    pub metrics: Arc<metrics::Metrics>,
    /// VMs con un cliente de consola serie conectado (solo se admite uno).
    pub serial_in_use: Arc<Mutex<HashSet<Uuid>>>,
    /// Bridge de la red física que usa la red `lan` (modo puente).
    pub lan_bridge: String,
    /// Consulta de la última versión publicada (página "Acerca de").
    pub update_check: Arc<api::about::UpdateCheck>,
    /// Destino de avisos de la configuración del servidor; los demás están en `notify_targets`.
    pub notify_webhook: Option<String>,
    /// CA que firma los certificados de los nodos que se unen; sin ella no se admiten nodos.
    pub ca: Option<Arc<ca::ControlCa>>,
    /// Nodos remotos que no responden al latido (alta disponibilidad).
    pub down: Arc<ha::Down>,
    /// Despierta al bucle que los monta: hay uno nuevo o ha cambiado.
    pub stores_changed: Arc<tokio::sync::Notify>,
    /// Por qué no se pudo montar cada almacén la última vez, por (nodo, almacén).
    pub store_errors: Arc<Mutex<HashMap<(String, String), String>>>,
    /// VMs que se encenderán cuando pase la espera de la anterior.
    pub delayed: Arc<Mutex<HashSet<Uuid>>>,
    /// VMs a las que se está esperando para apagarse: avisar corta la espera y la corriente.
    pub stopping: Arc<Mutex<HashMap<Uuid, Arc<tokio::sync::Notify>>>>,
    /// Por qué falló el último envío a cada servidor de métricas, por id.
    pub metric_errors: Arc<Mutex<HashMap<String, String>>>,
    /// Autoridad y proveedores de DNS del certificado automático.
    pub acme: Arc<api::acme::Endpoints>,
    /// Certificados de la web.
    pub certificates: Option<Arc<api::certificate::Certificates>>,
    /// Carpeta de datos del servidor; sin ella, este equipo no se puede unir a otro Nidal.
    pub data_dir: Option<std::path::PathBuf>,
    /// Pide al servidor que vuelva a empezar, ya como nodo de otro.
    pub restart: Arc<tokio::sync::Notify>,
}

impl AppState {
    pub fn new(pool: SqlitePool, node: Arc<dyn NodeApi>, vm_dns: Vec<String>) -> Self {
        AppState {
            pool,
            nodes: Arc::new(RwLock::new(HashMap::from([(
                "local".to_owned(),
                node.clone(),
            )]))),
            node,
            locks: Arc::default(),
            vm_dns,
            tasks: Arc::default(),
            limits: Limits::default(),
            metrics: Arc::default(),
            serial_in_use: Arc::default(),
            lan_bridge: "br0".into(),
            update_check: Arc::default(),
            notify_webhook: None,
            ca: None,
            down: Arc::default(),
            stores_changed: Arc::default(),
            store_errors: Arc::default(),
            delayed: Arc::default(),
            stopping: Arc::default(),
            metric_errors: Arc::default(),
            acme: Arc::default(),
            certificates: None,
            data_dir: None,
            restart: Arc::default(),
        }
    }

    /// Mete en `nodes` un [`remote::RemoteNode`] por cada nodo unido (fila de `nodes` con URL).
    /// Sin CA no hay identidad con la que hablar a los agentes y no se carga ninguno.
    pub async fn load_remote_nodes(&self) -> Result<(), sqlx::Error> {
        let Some(ca) = &self.ca else {
            return Ok(());
        };
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT id, url FROM nodes WHERE url IS NOT NULL")
                .fetch_all(&self.pool)
                .await?;
        let mut nodes = self.nodes.write().unwrap();
        for (id, url) in rows {
            nodes.insert(
                id,
                Arc::new(remote::RemoteNode::new(ca.client.clone(), url)),
            );
        }
        Ok(())
    }

    /// Todos los nodos (el local incluido), por id; copia para no tener el cerrojo en un await.
    pub fn all_nodes(&self) -> Vec<(String, Arc<dyn NodeApi>)> {
        let mut v: Vec<_> = self
            .nodes
            .read()
            .unwrap()
            .iter()
            .map(|(id, n)| (id.clone(), n.clone()))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// Nombre del nodo `id` para los mensajes; el propio id si no está dado de alta.
    pub async fn node_name(&self, id: &str) -> String {
        sqlx::query_scalar("SELECT name FROM nodes WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| id.to_owned())
    }

    /// El nodo donde vive la instancia `id` (columna `instances.node_id`).
    pub async fn node_of(&self, id: Uuid) -> Result<Arc<dyn NodeApi>, error::ApiError> {
        let node_id: Option<String> =
            sqlx::query_scalar("SELECT node_id FROM instances WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await?;
        // Sin fila (creación o borrado a medias) se usa el local, que es donde se crean hoy.
        let node_id = node_id.unwrap_or_else(|| "local".to_owned());
        self.nodes
            .read()
            .unwrap()
            .get(&node_id)
            .cloned()
            .ok_or_else(|| error::ApiError::Internal(format!("nodo desconocido: {node_id}")))
    }
}

#[derive(OpenApi)]
// ConsoleKind solo aparece como parámetro de ruta: utoipa no lo registra solo y el $ref quedaría roto.
#[openapi(
    info(title = "Nidal API"),
    components(schemas(nidal_common::ConsoleKind))
)]
struct ApiDoc;

fn api_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .routes(routes!(health))
        .merge(auth::routes())
        .merge(api::routes())
}

/// Especificación OpenAPI de la API (sin estado: no hace falta una DB para generarla).
pub fn openapi() -> utoipa::openapi::OpenApi {
    api_router().split_for_parts().1
}

/// Lo que cambia algo va en su propia tarea: si el cliente corta la conexión (cierra la pestaña, Ctrl+C),
/// axum abandona el manejador donde esté, y una VM a medio crear, encender o borrar se quedaría así.
/// El login no: lo puede pedir cualquiera, y abandonado seguiría en la cola y dejaría una sesión sin dueño.
async fn finish_writes(req: Request, next: Next) -> Response {
    if req.method().is_safe() || req.uri().path() == "/api/auth/login" {
        return next.run(req).await;
    }
    match tokio::spawn(next.run(req)).await {
        Ok(res) => res,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

pub fn router(state: AppState) -> Router {
    let (router, api) = api_router().split_for_parts();
    router
        .route("/api/openapi.json", get(move || async move { Json(api) }))
        .layer(axum::middleware::from_fn(finish_writes))
        .with_state(state)
}

#[utoipa::path(get, path = "/api/health", responses((status = 200, body = Health)))]
async fn health() -> Json<Health> {
    Json(Health {
        status: "ok".into(),
        version: VERSION.into(),
    })
}

#[cfg(test)]
mod openapi_tests {
    /// `web/src/lib/api/openapi.json` alimenta los tipos TypeScript: debe coincidir con la API real.
    #[test]
    fn versioned_openapi_is_current() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../web/src/lib/api/openapi.json"
        );
        let current = serde_json::to_string_pretty(&super::openapi()).unwrap();
        let versioned = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            versioned.replace("\r\n", "\n").trim_end() == current,
            "web/src/lib/api/openapi.json está desactualizado; regenéralo con:\n  \
             cargo run -q -p nidal-server -- --print-openapi > web/src/lib/api/openapi.json"
        );
    }
}
