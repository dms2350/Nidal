//! API de tareas: historial, detalle con log y cancelación.

use axum::Json;
use axum::extract::{Path, Query, State};
use nidal_common::DEFAULT_PROJECT_ID;
use serde::{Deserialize, Serialize};
use sqlx::AssertSqlSafe;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::instances::resolve;
use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;
use crate::tasks;

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_tasks))
        .routes(routes!(get_task))
        .routes(routes!(cancel_task))
}

/// Respuesta de las operaciones que lanzan una tarea (202).
#[derive(Serialize, ToSchema)]
pub struct TaskRef {
    pub task_id: String,
}

const COLUMNS: &str =
    "t.id, t.kind, t.target_id, COALESCE(i.name, j.name) AS target_name, i.number AS target_number,
    t.status, t.progress, t.error, u.username AS user, t.created_at, t.started_at, t.finished_at";
const TABLES: &str =
    "tasks t LEFT JOIN users u ON u.id = t.user_id LEFT JOIN instances i ON i.id = t.target_id
    LEFT JOIN backup_jobs j ON j.id = t.target_id";

#[derive(Serialize, ToSchema, sqlx::FromRow)]
pub struct TaskView {
    id: String,
    /// Qué hace: `iso_download`, `vm_clone`, `backup`…
    kind: String,
    target_id: Option<String>,
    /// Nombre de la VM o de la copia programada, si aún existe.
    target_name: Option<String>,
    /// Número de la VM, si es de una y aún existe.
    target_number: Option<u32>,
    /// `queued`, `running`, `succeeded` o `failed`.
    status: String,
    /// 0..100; `null` si se desconoce.
    progress: Option<i64>,
    error: Option<String>,
    user: Option<String>,
    created_at: i64,
    started_at: Option<i64>,
    finished_at: Option<i64>,
    /// Solo en el detalle.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[sqlx(default)]
    log: Option<String>,
}

#[derive(Deserialize, IntoParams)]
struct ListParams {
    /// Máximo de tareas (1 a 200; 50 por defecto).
    limit: Option<i64>,
    /// Empezadas desde este momento (segundos Unix).
    since: Option<i64>,
    /// Empezadas hasta este momento, incluido (segundos Unix).
    until: Option<i64>,
    kind: Option<String>,
    /// `queued`, `running`, `succeeded` o `failed`.
    status: Option<String>,
    /// Parte del nombre de quien la lanzó; `Nidal`, las que lanzó él solo.
    user: Option<String>,
    /// UUID, número o nombre de una VM.
    vm: Option<String>,
    /// Id de un nodo: solo las de VMs que están ahora en él.
    node: Option<String>,
}

#[utoipa::path(get, path = "/api/tasks", params(ListParams), responses(
    (status = 200, body = Vec<TaskView>, description = "Las más recientes primero, sin el log"),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_tasks(
    State(s): State<AppState>,
    u: AuthUser,
    Query(p): Query<ListParams>,
) -> Result<Json<Vec<TaskView>>, ApiError> {
    // Sin Sys.Audit, cada uno ve solo sus tareas.
    let all = u.can(Priv::SysAudit, None);
    let vm = match &p.vm {
        Some(key) => Some(resolve(&s, key).await?.to_string()),
        None => None,
    };
    let rows = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {TABLES}
         WHERE t.project_id = ?1 AND (?2 OR t.user_id = ?3)
               AND (?4 IS NULL OR COALESCE(t.started_at, t.created_at) >= ?4)
               AND (?5 IS NULL OR COALESCE(t.started_at, t.created_at) <= ?5)
               AND (?6 IS NULL OR t.kind = ?6) AND (?7 IS NULL OR t.status = ?7)
               AND (?8 IS NULL OR instr(lower(COALESCE(u.username, 'Nidal')), lower(?8)) > 0)
               AND (?9 IS NULL OR t.target_id = ?9)
               AND (?10 IS NULL OR COALESCE(i.node_id, 'local') = ?10 AND i.id IS NOT NULL)
         ORDER BY t.created_at DESC, t.rowid DESC LIMIT ?11"
    )))
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(all)
    .bind(&u.user_id)
    .bind(p.since)
    .bind(p.until)
    .bind(p.kind)
    .bind(p.status)
    .bind(p.user)
    .bind(vm)
    .bind(p.node)
    .bind(p.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT))
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(rows))
}

fn parse_id(id: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(id).map_err(|_| ApiError::NotFound(format!("tarea {id} no encontrada")))
}

#[utoipa::path(get, path = "/api/tasks/{id}", params(("id" = String, Path, description = "UUID de la tarea")), responses(
    (status = 200, body = TaskView, description = "Con el log"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn get_task(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<TaskView>, ApiError> {
    let all = u.can(Priv::SysAudit, None);
    let task = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS}, t.log FROM {TABLES} WHERE t.id = ? AND t.project_id = ? AND (? OR t.user_id = ?)"
    )))
    .bind(parse_id(&id)?.to_string())
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(all)
    .bind(&u.user_id)
    .fetch_optional(&s.pool)
    .await?;
    task.map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("tarea {id} no encontrada")))
}

#[utoipa::path(post, path = "/api/tasks/{id}/cancel", params(("id" = String, Path, description = "UUID de la tarea")), responses(
    (status = 200, body = TaskView, description = "Cancelada: `failed` con error `cancelada`"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Ya había terminado, o es de las que no se pueden dejar a medias (migrar en vivo, mover discos, restaurar, recuperar por HA)"),
))]
async fn cancel_task(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<TaskView>, ApiError> {
    let uuid = parse_id(&id)?;
    let owner = sqlx::query_scalar!(r#"SELECT user_id FROM tasks WHERE id = ?"#, id)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("tarea {id} no encontrada")))?;
    // Cada uno cancela las suyas; las de otros, con Sys.Modify.
    if owner.as_deref() != Some(u.user_id.as_str()) {
        if !u.can(Priv::SysAudit, None) {
            return Err(ApiError::NotFound(format!("tarea {id} no encontrada")));
        }
        u.require(Priv::SysModify, None)?;
    }
    if !tasks::cancel(&s, uuid).await? {
        return Err(ApiError::Conflict("la tarea ya terminó".into()));
    }
    get_task(State(s), u, Path(id)).await
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use crate::testutil::{TEST_KEY, TestApp};

    #[tokio::test]
    async fn tasks_are_filtered() {
        let app = TestApp::new().await;
        let vm = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 256, "ssh_keys": [TEST_KEY]});
        let (_, vm) = app.call("POST", "/api/instances", Some(vm)).await;
        for (id, kind, target, status, user, at) in [
            ("a", "backup", vm["id"].as_str(), "succeeded", "admin", 100),
            ("b", "backup", None, "failed", "admin", 200),
            ("c", "iso_download", Some("x.iso"), "succeeded", "", 300),
        ] {
            sqlx::query(
                "INSERT INTO tasks (id, project_id, kind, target_id, status, log, user_id, created_at, started_at)
                 VALUES (?1, (SELECT id FROM projects), ?2, ?3, ?4, 'hola', (SELECT id FROM users WHERE username = ?5), 0, ?6)",
            )
            .bind(id)
            .bind(kind)
            .bind(target)
            .bind(status)
            .bind(user)
            .bind(at)
            .execute(&app.pool)
            .await
            .unwrap();
        }
        for (query, ids) in [
            ("", "a,b,c"),
            ("since=200", "b,c"),
            ("until=200", "a,b"),
            ("kind=backup&status=failed", "b"),
            ("user=adm", "a,b"),
            ("user=nidal", "c"),
            ("vm=100", "a"),
            ("vm=web&since=101", ""),
            ("node=local", "a"),
            ("node=n2", ""),
        ] {
            let (st, v) = app.call("GET", &format!("/api/tasks?{query}"), None).await;
            assert_eq!(st, StatusCode::OK, "{query}: {v}");
            let list = v.as_array().unwrap();
            let mut got: Vec<_> = list.iter().map(|t| t["id"].as_str().unwrap()).collect();
            got.sort();
            assert_eq!(got.join(","), ids, "{query}");
            assert!(list.iter().all(|t| t.get("log").is_none()));
        }
        let (st, _) = app.call("GET", "/api/tasks?vm=999", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (_, v) = app.call("GET", "/api/tasks?vm=100", None).await;
        assert_eq!(
            (&v[0]["target_name"], &v[0]["target_number"]),
            (&json!("web"), &json!(100))
        );
    }
}
