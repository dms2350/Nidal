//! API de tareas: historial, detalle con log y cancelación.

use axum::Json;
use axum::extract::{Path, Query, State};
use nidal_common::DEFAULT_PROJECT_ID;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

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

#[derive(Serialize, ToSchema)]
pub struct TaskView {
    id: String,
    /// `iso_download`, `disk_clone` o `disk_import`.
    kind: String,
    target_id: Option<String>,
    /// Nombre de la VM o de la copia programada, si aún existe.
    target_name: Option<String>,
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
    log: Option<String>,
}

#[derive(Deserialize, IntoParams)]
struct ListParams {
    /// Máximo de tareas (1 a 200; 50 por defecto).
    limit: Option<i64>,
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
    let (project, limit) = (
        DEFAULT_PROJECT_ID.to_string(),
        p.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT),
    );
    let rows = sqlx::query!(
        r#"SELECT t.id AS "id!", t.kind AS "kind!", t.target_id, COALESCE(i.name, j.name) AS "target_name?: String", t.status AS "status!", t.progress,
                  t.error, u.username AS "user?", t.created_at AS "created_at!", t.started_at, t.finished_at
           FROM tasks t LEFT JOIN users u ON u.id = t.user_id LEFT JOIN instances i ON i.id = t.target_id
                LEFT JOIN backup_jobs j ON j.id = t.target_id
           WHERE t.project_id = ? AND (? OR t.user_id = ?)
           ORDER BY t.created_at DESC, t.rowid DESC LIMIT ?"#,
        project,
        all,
        u.user_id,
        limit
    )
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| TaskView {
                id: r.id,
                kind: r.kind,
                target_id: r.target_id,
                target_name: r.target_name,
                status: r.status,
                progress: r.progress,
                error: r.error,
                user: r.user,
                created_at: r.created_at,
                started_at: r.started_at,
                finished_at: r.finished_at,
                log: None,
            })
            .collect(),
    ))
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
    let (sid, project) = (parse_id(&id)?.to_string(), DEFAULT_PROJECT_ID.to_string());
    let r = sqlx::query!(
        r#"SELECT t.id AS "id!", t.kind AS "kind!", t.target_id, COALESCE(i.name, j.name) AS "target_name?: String", t.status AS "status!", t.progress,
                  t.error, u.username AS "user?", t.created_at AS "created_at!", t.started_at, t.finished_at,
                  t.log AS "log!"
           FROM tasks t LEFT JOIN users u ON u.id = t.user_id LEFT JOIN instances i ON i.id = t.target_id
                LEFT JOIN backup_jobs j ON j.id = t.target_id
           WHERE t.id = ? AND t.project_id = ? AND (? OR t.user_id = ?)"#,
        sid,
        project,
        all,
        u.user_id
    )
    .fetch_optional(&s.pool)
    .await?
    .ok_or_else(|| ApiError::NotFound(format!("tarea {id} no encontrada")))?;
    Ok(Json(TaskView {
        id: r.id,
        kind: r.kind,
        target_id: r.target_id,
        target_name: r.target_name,
        status: r.status,
        progress: r.progress,
        error: r.error,
        user: r.user,
        created_at: r.created_at,
        started_at: r.started_at,
        finished_at: r.finished_at,
        log: Some(r.log),
    }))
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
