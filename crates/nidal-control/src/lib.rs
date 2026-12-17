//! Plano de control: API REST, autenticación, RBAC, tareas y scheduler.

pub mod api;
pub mod auth;
pub mod db;
pub mod error;
pub mod reconcile;
pub mod tasks;
#[cfg(test)]
pub mod testutil;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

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
}

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub node: Arc<dyn NodeApi>,
    pub locks: Arc<Locks>,
    /// DNS que reciben las VMs.
    pub vm_dns: Vec<String>,
    pub tasks: Arc<tasks::TaskRegistry>,
}

impl AppState {
    pub fn new(pool: SqlitePool, node: Arc<dyn NodeApi>, vm_dns: Vec<String>) -> Self {
        AppState {
            pool,
            node,
            locks: Arc::default(),
            vm_dns,
            tasks: Arc::default(),
        }
    }
}

#[derive(OpenApi)]
#[openapi(info(title = "Nidal API"))]
struct ApiDoc;

pub fn router(state: AppState) -> Router {
    let (router, api) = OpenApiRouter::with_openapi(ApiDoc::openapi())
        .routes(routes!(health))
        .merge(auth::routes())
        .merge(api::routes())
        .split_for_parts();
    router
        .route("/api/openapi.json", get(move || async move { Json(api) }))
        .with_state(state)
}

#[utoipa::path(get, path = "/api/health", responses((status = 200, body = Health)))]
async fn health() -> Json<Health> {
    Json(Health {
        status: "ok".into(),
        version: VERSION.into(),
    })
}
