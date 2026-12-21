//! Alta disponibilidad (v0.9, `docs/fase9-plan.md`): latido a los nodos remotos.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::AppState;
use crate::auth::now;

/// Cada cuánto se llama a cada nodo remoto (D4). Muy por debajo del autocerco del agente (60 s).
const BEAT: Duration = Duration::from_secs(10);
/// Una llamada más lenta cuenta como fallo.
const BEAT_TIMEOUT: Duration = Duration::from_secs(5);

/// Nodos que no responden: id → desde cuándo (segundos Unix). Sin entrada, en línea.
#[derive(Default)]
pub struct Down(Mutex<HashMap<String, i64>>);

impl Down {
    pub fn since(&self, node: &str) -> Option<i64> {
        self.0.lock().unwrap().get(node).copied()
    }
}

/// Una vuelta del latido. El nodo local es el propio control: nunca se da por caído.
pub async fn beat(s: &AppState) {
    for (id, node) in s.all_nodes() {
        if id == "local" {
            continue;
        }
        let ok = matches!(
            tokio::time::timeout(BEAT_TIMEOUT, node.list_live()).await,
            Ok(Ok(_))
        );
        let mut down = s.down.0.lock().unwrap();
        match (ok, down.contains_key(&id)) {
            (true, true) => {
                down.remove(&id);
                info!(node = %id, "el nodo vuelve a responder");
            }
            (false, false) => {
                down.insert(id.clone(), now());
                warn!(node = %id, "el nodo no responde");
            }
            _ => {}
        }
    }
}

pub fn spawn_heartbeat(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(BEAT);
        loop {
            tick.tick().await;
            beat(&state).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use axum::http::StatusCode;

    use super::*;
    use crate::testutil::{FakeNode, TestApp};

    /// Un nodo que no responde sale caído en `GET /api/nodes` y vuelve en cuanto responde.
    #[tokio::test]
    async fn heartbeat_marks_nodes_down_and_back() {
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
        let online = |v: &serde_json::Value| {
            v.as_array()
                .unwrap()
                .iter()
                .map(|n| (n["id"].as_str().unwrap().to_owned(), n["online"] == true))
                .collect::<Vec<_>>()
        };
        n2.down.store(true, Ordering::SeqCst);
        beat(&app.state).await;
        let first = app.state.down.since("n2").unwrap();
        beat(&app.state).await;
        assert_eq!(app.state.down.since("n2"), Some(first), "no se reinicia");
        let (st, v) = app.call("GET", "/api/nodes", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(online(&v), [("local".into(), true), ("n2".into(), false)]);
        n2.down.store(false, Ordering::SeqCst);
        beat(&app.state).await;
        let (_, v) = app.call("GET", "/api/nodes", None).await;
        assert_eq!(online(&v), [("local".into(), true), ("n2".into(), true)]);
    }
}
