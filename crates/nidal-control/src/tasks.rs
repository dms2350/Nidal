//! Tareas asíncronas con historial persistente: progreso, log acotado y cancelación.
//!
//! Solo son tareas las operaciones largas (`iso_download`, `disk_clone`); las operaciones de VM
//! siguen siendo síncronas. Una tarea cancelada termina en `failed` con `error = 'cancelada'`.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use nidal_common::{DEFAULT_PROJECT_ID, Progress};
use sqlx::SqlitePool;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tracing::error;
use uuid::Uuid;

use crate::AppState;
use crate::api::{instances::vm_label, notify};
use crate::auth::now;
use crate::error::ApiError;

/// Tope del log de una tarea; al pasarse se recorta por el principio.
pub const MAX_LOG_BYTES: usize = 64 * 1024;
const FLUSH_EVERY: Duration = Duration::from_secs(1);
const FLUSH_PERCENT_STEP: u8 = 5;

tokio::task_local! {
    /// Tarea que se está ejecutando y cuándo empezó, para el historial de la VM.
    pub static CURRENT: (Uuid, Instant);
}

pub type BoxFuture = Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>>;

/// Tareas en curso: lo que hace falta para abortarlas.
#[derive(Default)]
pub struct TaskRegistry(Mutex<HashMap<Uuid, AbortHandle>>);

impl TaskRegistry {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, AbortHandle>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Aborta el trabajo (suelta su futuro, con lo que se borran los parciales). `false` si ya no corre.
    pub fn abort(&self, id: Uuid) -> bool {
        self.map().remove(&id).map(|h| h.abort()).is_some()
    }
}

/// Añade `line` al log y lo recorta por el principio hasta [`MAX_LOG_BYTES`].
pub fn push_log(log: &mut String, line: &str) {
    log.push_str(line);
    log.push('\n');
    if log.len() > MAX_LOG_BYTES {
        let mut cut = log.len() - MAX_LOG_BYTES;
        while !log.is_char_boundary(cut) {
            cut += 1;
        }
        log.drain(..cut);
    }
}

/// Progreso y log pendientes de escribir, con límite de frecuencia.
struct Pending {
    percent: Option<u8>,
    written_percent: Option<u8>,
    log: String,
    dirty: bool,
    last_flush: Instant,
}

impl Pending {
    fn apply(&mut self, p: Progress) {
        match p {
            Progress::Percent(v) => {
                self.percent = Some(v.min(100));
                self.dirty = true;
            }
            Progress::Bytes(n) => {
                // Sin total conocido no hay porcentaje: solo una línea de log (limitada por el flush).
                push_log(&mut self.log, &format!("{n} bytes"));
                self.dirty = true;
            }
            Progress::Log(l) => {
                push_log(&mut self.log, &l);
                self.dirty = true;
            }
        }
    }

    /// Como mucho una escritura por segundo, o antes si el porcentaje avanza 5 puntos.
    fn due(&self) -> bool {
        self.dirty
            && (self.last_flush.elapsed() >= FLUSH_EVERY
                || self
                    .percent
                    .zip(self.written_percent)
                    .is_some_and(|(n, w)| n.abs_diff(w) >= FLUSH_PERCENT_STEP))
    }

    async fn flush(&mut self, pool: &SqlitePool, id: &str) {
        let pct = self.percent.map(i64::from);
        let r = sqlx::query!(
            "UPDATE tasks SET progress = COALESCE(?, progress), log = ? WHERE id = ? AND status = 'running'",
            pct,
            self.log,
            id
        )
        .execute(pool)
        .await;
        if let Err(e) = r {
            error!(task = id, "no se pudo guardar el progreso: {e}");
        }
        (self.written_percent, self.dirty, self.last_flush) = (self.percent, false, Instant::now());
    }
}

/// Datos de la tarea para el aviso si falla.
struct Notice {
    webhook: Option<String>,
    kind: String,
    target_id: Option<String>,
}

async fn run(
    pool: SqlitePool,
    id: Uuid,
    job: BoxFuture,
    mut rx: mpsc::Receiver<Progress>,
    notice: Notice,
) {
    let sid = id.to_string();
    let mut job = job;
    let mut pending = Pending {
        percent: None,
        written_percent: None,
        log: String::new(),
        dirty: false,
        last_flush: Instant::now(),
    };
    let mut closed = false;
    let result = loop {
        tokio::select! {
            r = &mut job => break r,
            msg = rx.recv(), if !closed => match msg {
                Some(p) => {
                    pending.apply(p);
                    if pending.due() {
                        pending.flush(&pool, &sid).await;
                    }
                }
                None => closed = true,
            },
        }
    };
    while let Ok(p) = rx.try_recv() {
        pending.apply(p);
    }
    let t = now();
    let done = match &result {
        Ok(()) => {
            sqlx::query!(
                "UPDATE tasks SET status = 'succeeded', progress = 100, log = ?, finished_at = ? WHERE id = ? AND status = 'running'",
                pending.log, t, sid
            )
            .execute(&pool)
            .await
        }
        Err(e) => {
            let msg = format!("{e:#}");
            let target = match &notice.target_id {
                Some(id) => vm_label(&pool, id).await,
                None => "-".into(),
            };
            push_log(&mut pending.log, &format!("error: {msg}"));
            sqlx::query!(
                "UPDATE tasks SET status = 'failed', error = ?, log = ?, finished_at = ? WHERE id = ? AND status = 'running'",
                msg, pending.log, t, sid
            )
            .execute(&pool)
            .await
            // Sin filas cambiadas la tarea ya estaba cerrada (cancelada a mano): no se avisa.
            .inspect(|r| {
                if r.rows_affected() == 1 {
                    let body = serde_json::json!({
                        "event": "task_failed",
                        "task_id": sid,
                        "kind": notice.kind,
                        "target_id": notice.target_id,
                        "error": msg,
                        "text": format!("Nidal: falló la tarea {} de {target}: {msg}", notice.kind),
                    });
                    tokio::spawn(notify::broadcast(pool.clone(), notice.webhook.clone(), body));
                }
            })
        }
    };
    if let Err(e) = done {
        error!(task = sid, "no se pudo cerrar la tarea: {e}");
    }
}

/// Apunta en «Tareas» algo ya hecho, para que se vea quién lo hizo. Un fallo solo queda en el log.
pub async fn record(s: &AppState, user_id: &str, kind: &str, target_id: &str, log: &str) {
    let t = now();
    let done = sqlx::query(
        "INSERT INTO tasks (id, project_id, kind, target_id, status, progress, log, user_id, created_at, started_at, finished_at)
         VALUES (?1, ?2, ?3, ?4, 'succeeded', 100, ?5, ?6, ?7, ?7, ?7)",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(kind)
    .bind(target_id)
    .bind(log)
    .bind(user_id)
    .bind(t)
    .execute(&s.pool)
    .await;
    if let Err(e) = done {
        error!("no se pudo apuntar {kind} ({log}): {e}");
    }
}

/// Registra la tarea como `running` y ejecuta `job` en segundo plano. Devuelve su id.
pub async fn spawn<F>(
    s: &AppState,
    user_id: Option<&str>,
    kind: &str,
    target_id: Option<&str>,
    job: F,
) -> Result<Uuid, ApiError>
where
    F: FnOnce(mpsc::Sender<Progress>) -> BoxFuture,
{
    let id = Uuid::new_v4();
    let (sid, project, t) = (id.to_string(), DEFAULT_PROJECT_ID.to_string(), now());
    sqlx::query!(
        "INSERT INTO tasks (id, project_id, kind, target_id, status, user_id, created_at, started_at)
         VALUES (?, ?, ?, ?, 'running', ?, ?, ?)",
        sid, project, kind, target_id, user_id, t, t
    )
    .execute(&s.pool)
    .await?;

    let (tx, rx) = mpsc::channel(32);
    let fut = job(tx);
    let (pool, registry) = (s.pool.clone(), s.tasks.clone());
    let notice = Notice {
        webhook: s.notify_webhook.clone(),
        kind: kind.to_string(),
        target_id: target_id.map(str::to_string),
    };
    let mut map = s.tasks.map();
    // El mapa queda bloqueado hasta insertar el AbortHandle: si el trabajo acaba al instante, su
    // `remove` espera y no deja una entrada huérfana.
    let work = CURRENT.scope((id, Instant::now()), run(pool, id, fut, rx, notice));
    let handle = tokio::spawn(async move {
        work.await;
        registry.map().remove(&id);
    });
    map.insert(id, handle.abort_handle());
    Ok(id)
}

/// No se cancelan: el nodo seguiría trabajando en los discos o en la RAM de la VM con su candado ya
/// suelto y la base de datos sin enterarse.
const UNSTOPPABLE: [&str; 6] = [
    "vm_hibernate",
    "vm_snapshot",
    "vm_migrate_live",
    "vm_move_store",
    "vm_ha_recover",
    "restore",
];

/// Cancela una tarea en curso. `Ok(false)` si ya había terminado (la API lo traduce a 409).
pub async fn cancel(s: &AppState, id: Uuid) -> Result<bool, ApiError> {
    let (sid, t) = (id.to_string(), now());
    let kind: Option<String> = sqlx::query_scalar(
        "SELECT kind FROM tasks WHERE id = ? AND status IN ('queued', 'running')",
    )
    .bind(&sid)
    .fetch_optional(&s.pool)
    .await?;
    if kind.is_some_and(|k| UNSTOPPABLE.contains(&k.as_str())) {
        return Err(ApiError::Conflict(
            "esta tarea no se puede cancelar: la VM quedaría a medias".into(),
        ));
    }
    // Primero la base de datos: el cierre normal de la tarea solo escribe si sigue `running`.
    let done = sqlx::query!(
        "UPDATE tasks SET status = 'failed', error = 'cancelada', finished_at = ? WHERE id = ? AND status IN ('queued', 'running')",
        t, sid
    )
    .execute(&s.pool)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    s.tasks.abort(id);
    Ok(true)
}

/// VMs que estaba creando una tarea que cortó el reinicio: tienen fila, pero no todos sus datos.
pub async fn unfinished_vms(pool: &SqlitePool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT i.id FROM tasks t JOIN instances i ON i.id = t.target_id
         WHERE t.status IN ('queued', 'running') AND t.kind IN ('vm_clone', 'backup_to_vm')",
    )
    .fetch_all(pool)
    .await
}

/// Al arrancar, nada de lo que figura en curso sigue corriendo.
pub async fn fail_interrupted(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    let t = now();
    let done = sqlx::query!(
        "UPDATE tasks SET status = 'failed', error = 'interrumpida por reinicio del servidor', finished_at = ? WHERE status IN ('queued', 'running')",
        t
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::*;
    use crate::testutil::TestApp;

    async fn admin(app: &TestApp) -> String {
        sqlx::query_scalar::<_, String>("SELECT id FROM users")
            .fetch_one(&app.pool)
            .await
            .unwrap()
    }

    async fn task(app: &TestApp, id: Uuid) -> Value {
        let (st, v) = app.call("GET", &format!("/api/tasks/{id}"), None).await;
        assert_eq!(st, axum::http::StatusCode::OK);
        v
    }

    /// Espera a que la tarea deje de estar `running`.
    async fn finished(app: &TestApp, id: Uuid) -> Value {
        for _ in 0..200 {
            let v = task(app, id).await;
            if v["status"] != "running" {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("la tarea no terminó");
    }

    #[tokio::test]
    async fn successful_job_ends_succeeded_at_100() {
        let app = TestApp::new().await;
        let user = admin(&app).await;
        let id = spawn(
            &app.state,
            Some(&user),
            "iso_download",
            Some("x.iso"),
            |tx| {
                Box::pin(async move {
                    tx.send(Progress::Log("hola".into())).await.ok();
                    tx.send(Progress::Percent(50)).await.ok();
                    Ok(())
                })
            },
        )
        .await
        .unwrap();
        let v = finished(&app, id).await;
        assert_eq!(v["status"], "succeeded");
        assert_eq!(v["progress"], 100);
        assert!(v["log"].as_str().unwrap().contains("hola"));
        assert_eq!(
            (v["kind"].as_str(), v["user"].as_str()),
            (Some("iso_download"), Some("admin"))
        );
        assert!(v["started_at"].is_i64() && v["finished_at"].is_i64());
        assert!(app.state.tasks.map().is_empty());
    }

    #[tokio::test]
    async fn failing_job_ends_failed_with_the_message() {
        let app = TestApp::new().await;
        let user = admin(&app).await;
        let id = spawn(&app.state, Some(&user), "disk_clone", None, |_| {
            Box::pin(async { anyhow::bail!("disco lleno") })
        })
        .await
        .unwrap();
        let v = finished(&app, id).await;
        assert_eq!(
            (v["status"].as_str(), v["error"].as_str()),
            (Some("failed"), Some("disco lleno"))
        );
    }

    #[tokio::test]
    async fn failing_job_posts_to_the_webhook() {
        let (url, mut rx) = crate::testutil::webhook().await;
        let mut app = TestApp::new().await;
        app.state.notify_webhook = Some(url);
        let id = spawn(&app.state, None, "backup", Some("vm1"), |_| {
            Box::pin(async { anyhow::bail!("disco lleno") })
        })
        .await
        .unwrap();
        let v = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(v["event"], "task_failed");
        assert_eq!(v["task_id"], id.to_string());
        assert_eq!(
            (v["kind"].as_str(), v["error"].as_str()),
            (Some("backup"), Some("disco lleno"))
        );
        assert!(v["text"].as_str().unwrap().contains("vm1"));
    }

    /// Restaurar, migrar en vivo o mover discos no se dejan a medias.
    #[tokio::test]
    async fn a_task_on_the_disks_of_a_vm_cannot_be_cancelled() {
        let app = TestApp::new().await;
        for kind in UNSTOPPABLE {
            let id = spawn(&app.state, None, kind, None, |_| {
                Box::pin(std::future::pending())
            })
            .await
            .unwrap();
            let (st, _) = app
                .call("POST", &format!("/api/tasks/{id}/cancel"), None)
                .await;
            assert_eq!(st, axum::http::StatusCode::CONFLICT);
            assert_eq!(task(&app, id).await["status"], "running");
        }
    }

    #[tokio::test]
    async fn cancel_aborts_the_job_and_a_second_cancel_is_409() {
        let app = TestApp::new().await;
        let user = admin(&app).await;
        let dropped = Arc::new(tokio::sync::Notify::new());
        struct OnDrop(Arc<tokio::sync::Notify>);
        impl Drop for OnDrop {
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }
        let d = dropped.clone();
        let id = spawn(&app.state, Some(&user), "iso_download", None, move |_tx| {
            Box::pin(async move {
                let _guard = OnDrop(d);
                std::future::pending::<()>().await;
                Ok(())
            })
        })
        .await
        .unwrap();
        let uri = format!("/api/tasks/{id}/cancel");
        let (st, _) = app.call("POST", &uri, None).await;
        assert_eq!(st, axum::http::StatusCode::OK);
        // el futuro del trabajo se suelta (así se borran los parciales)
        tokio::time::timeout(Duration::from_secs(2), dropped.notified())
            .await
            .expect("el trabajo no se abortó");
        let v = task(&app, id).await;
        assert_eq!(
            (v["status"].as_str(), v["error"].as_str()),
            (Some("failed"), Some("cancelada"))
        );
        let (st, _) = app.call("POST", &uri, None).await;
        assert_eq!(st, axum::http::StatusCode::CONFLICT);
        let (st, _) = app
            .call(
                "POST",
                &format!("/api/tasks/{}/cancel", Uuid::new_v4()),
                None,
            )
            .await;
        assert_eq!(st, axum::http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn log_is_capped_at_64_kib_keeping_the_tail() {
        let mut log = String::new();
        for i in 0..5000 {
            push_log(&mut log, &format!("línea {i} {}", "é".repeat(20)));
        }
        assert!(log.len() <= MAX_LOG_BYTES, "{}", log.len());
        assert!(log.ends_with(&format!("línea 4999 {}\n", "é".repeat(20))));
        assert!(!log.contains("línea 0 "));
    }

    #[tokio::test]
    async fn log_written_to_the_db_stays_capped() {
        let app = TestApp::new().await;
        let user = admin(&app).await;
        let id = spawn(&app.state, Some(&user), "iso_download", None, |tx| {
            Box::pin(async move {
                for i in 0..3000 {
                    tx.send(Progress::Log(format!("{i} {}", "x".repeat(60))))
                        .await
                        .ok();
                }
                Ok(())
            })
        })
        .await
        .unwrap();
        let v = finished(&app, id).await;
        assert!(v["log"].as_str().unwrap().len() <= MAX_LOG_BYTES);
    }

    #[tokio::test]
    async fn boot_drops_vms_that_were_being_created() {
        let app = TestApp::new().await;
        let create = async |name: &str| {
            let body = json!({"name": name, "image": "debian-13", "vcpus": 1, "memory_mb": 512, "start": false});
            let (_, v) = app.call("POST", "/api/instances", Some(body)).await;
            v["id"].as_str().unwrap().to_owned()
        };
        let (cut, done, other) = (
            create("cortada").await,
            create("hecha").await,
            create("otra").await,
        );
        let forever = |_| -> BoxFuture { Box::pin(std::future::pending()) };
        let quick = |_| -> BoxFuture { Box::pin(async { Ok(()) }) };
        spawn(&app.state, None, "vm_clone", Some(&cut), forever)
            .await
            .unwrap();
        let id = spawn(&app.state, None, "backup_to_vm", Some(&done), quick)
            .await
            .unwrap();
        finished(&app, id).await;
        // Una restauración cortada no borra la VM.
        spawn(&app.state, None, "restore", Some(&other), forever)
            .await
            .unwrap();
        crate::reconcile::reconcile(&app.state, true).await.unwrap();
        let names = async || -> Vec<String> {
            let sql = "SELECT name FROM instances ORDER BY name";
            sqlx::query_scalar(sql).fetch_all(&app.pool).await.unwrap()
        };
        for _ in 0..100 {
            if names().await.len() == 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(names().await, ["hecha", "otra"]);
    }

    #[tokio::test]
    async fn boot_marks_running_tasks_as_interrupted() {
        let app = TestApp::new().await;
        let user = admin(&app).await;
        let id = spawn(&app.state, Some(&user), "iso_download", None, |_| {
            Box::pin(std::future::pending())
        })
        .await
        .unwrap();
        crate::reconcile::reconcile(&app.state, true).await.unwrap();
        let v = task(&app, id).await;
        assert_eq!(v["status"], "failed");
        assert!(v["error"].as_str().unwrap().contains("reinicio"));
        let (_, list) = app.call("GET", "/api/tasks?limit=5", None).await;
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert!(list[0].get("log").is_none(), "el listado no lleva el log");
    }
}
