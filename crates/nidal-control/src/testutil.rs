//! Utilidades de test: un nodo falso programable y una app completa sobre SQLite en memoria.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use nidal_common::{ImageInfo, InstanceSpec, NetworkSpec, NodeApi, ObservedState, ShutdownTimeout};
use serde_json::Value;
use sqlx::SqlitePool;
use sqlx::sqlite::SqlitePoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use crate::{AppState, auth, db};

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Nodo en memoria: sin KVM ni root. Los campos públicos permiten programar su comportamiento.
#[derive(Default)]
pub struct FakeNode {
    pub vms: Mutex<HashMap<Uuid, ObservedState>>,
    pub images: Mutex<Vec<ImageInfo>>,
    pub calls: Mutex<Vec<String>>,
    pub fail_start: AtomicBool,
    pub shutdown_times_out: AtomicBool,
}

impl FakeNode {
    pub fn set_state(&self, id: Uuid, st: ObservedState) {
        guard(&self.vms).insert(id, st);
    }

    pub fn observe_state(&self, id: Uuid) -> ObservedState {
        guard(&self.vms)
            .get(&id)
            .copied()
            .unwrap_or(ObservedState::Stopped)
    }

    pub fn calls(&self) -> Vec<String> {
        guard(&self.calls).clone()
    }

    fn record(&self, call: &str) {
        guard(&self.calls).push(call.to_owned());
    }
}

#[async_trait::async_trait]
impl NodeApi for FakeNode {
    async fn ensure_network(&self, _net: &NetworkSpec) -> anyhow::Result<()> {
        self.record("ensure_network");
        Ok(())
    }

    async fn list_images(&self) -> anyhow::Result<Vec<ImageInfo>> {
        Ok(guard(&self.images).clone())
    }

    async fn create_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        self.record("create_instance");
        guard(&self.vms).insert(spec.id, ObservedState::Stopped);
        Ok(())
    }

    async fn start(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        self.record("start");
        if self.fail_start.load(Ordering::SeqCst) {
            anyhow::bail!("fallo programado");
        }
        guard(&self.vms).insert(spec.id, ObservedState::Running);
        Ok(())
    }

    async fn shutdown(&self, id: Uuid, _timeout: Duration) -> anyhow::Result<()> {
        self.record("shutdown");
        if self.shutdown_times_out.load(Ordering::SeqCst) {
            return Err(ShutdownTimeout.into());
        }
        guard(&self.vms).insert(id, ObservedState::Stopped);
        Ok(())
    }

    async fn destroy(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("destroy");
        guard(&self.vms).insert(id, ObservedState::Stopped);
        Ok(())
    }

    async fn pause(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("pause");
        guard(&self.vms).insert(id, ObservedState::Paused);
        Ok(())
    }

    async fn resume(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("resume");
        guard(&self.vms).insert(id, ObservedState::Running);
        Ok(())
    }

    async fn delete_instance(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("delete_instance");
        guard(&self.vms).remove(&id);
        Ok(())
    }

    async fn observe(&self, id: Uuid) -> anyhow::Result<ObservedState> {
        Ok(guard(&self.vms)
            .get(&id)
            .copied()
            .unwrap_or(ObservedState::Stopped))
    }

    async fn list_live(&self) -> anyhow::Result<Vec<Uuid>> {
        Ok(guard(&self.vms)
            .iter()
            .filter(|(_, st)| matches!(st, ObservedState::Running | ObservedState::Paused))
            .map(|(id, _)| *id)
            .collect())
    }
}

pub const TEST_TOKEN: &str = "nidal_test_token";
pub const TEST_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAItest test@nidal";

pub struct TestApp {
    pub router: Router,
    pub state: AppState,
    pub node: Arc<FakeNode>,
    pub pool: SqlitePool,
}

impl TestApp {
    /// DB en memoria con migraciones, usuario `admin`, un token de API conocido y la imagen `debian-13`.
    pub async fn new() -> Self {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        db::migrate(&pool).await.unwrap();
        auth::bootstrap_admin(&pool, Some("secreto".into()))
            .await
            .unwrap();
        let user = sqlx::query_scalar::<_, String>("SELECT id FROM users")
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO api_tokens (id, project_id, user_id, name, token_hash, created_at)
             VALUES ('t1', ?, ?, 'test', ?, 0)",
        )
        .bind(nidal_common::DEFAULT_PROJECT_ID.to_string())
        .bind(user)
        .bind(auth::sha256_hex(TEST_TOKEN))
        .execute(&pool)
        .await
        .unwrap();
        let app = TestApp::bare(pool).await;
        app.add_image("debian-13").await;
        app
    }

    /// Sin usuarios ni imágenes (para los tests de auth).
    pub async fn bare(pool: SqlitePool) -> Self {
        let node = Arc::new(FakeNode::default());
        let state = AppState::new(pool.clone(), node.clone(), vec!["1.1.1.1".into()]);
        TestApp {
            router: crate::router(state.clone()),
            state,
            node,
            pool,
        }
    }

    pub async fn add_image(&self, name: &str) {
        sqlx::query(
            "INSERT INTO images (id, project_id, name, format, path, size_bytes, created_at)
             VALUES (?, ?, ?, 'qcow2', ?, 1, 0)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(nidal_common::DEFAULT_PROJECT_ID.to_string())
        .bind(name)
        .bind(format!("images/{name}.qcow2"))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Petición con el token de prueba.
    pub async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (st, _, v) = self
            .raw(
                method,
                uri,
                Some(("authorization", &format!("Bearer {TEST_TOKEN}"))),
                body,
            )
            .await;
        (st, v)
    }

    pub async fn raw(
        &self,
        method: &str,
        uri: &str,
        header: Option<(&str, &str)>,
        body: Option<Value>,
    ) -> (StatusCode, axum::http::HeaderMap, Value) {
        let mut b = Request::builder().method(method).uri(uri);
        if body.is_some() {
            b = b.header("content-type", "application/json");
        }
        if let Some((k, v)) = header {
            b = b.header(k, v);
        }
        let req = b
            .body(body.map_or_else(Body::empty, |v| Body::from(v.to_string())))
            .unwrap();
        let res = self.router.clone().oneshot(req).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (
            status,
            headers,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}
