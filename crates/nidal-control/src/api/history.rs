//! Historial de acciones de cada VM y sus datos en vivo (tiempo encendida, IPs del Guest Agent).

use std::time::Instant;

use axum::Json;
use axum::extract::{Path, Query, State};
use nidal_common::{DEFAULT_PROJECT_ID, InstanceEvent, RuntimeInfo};
use serde::{Deserialize, Serialize};
use tracing::error;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::api::instances::resolve_as;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;
use crate::tasks;

/// Entradas que devuelve el historial (las más recientes).
const HISTORY_LIMIT: i64 = 100;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_events))
        .routes(routes!(list_all_events))
        .routes(routes!(get_runtime))
}

/// Apunta una acción sobre la VM. `user = None`: la hizo Nidal solo. No falla: el historial no
/// debe romper la acción que describe.
pub async fn record<T>(
    s: &AppState,
    id: Uuid,
    user: Option<&AuthUser>,
    action: &str,
    result: &Result<T, ApiError>,
) {
    let err = result.as_ref().err().map(ApiError::summary);
    let since = user.map(|u| u.since);
    save(s, id, user.map(|u| u.user_id.as_str()), action, err, since).await;
}

/// Como `record`, con el id de usuario y el error ya en texto (tareas en segundo plano).
pub async fn record_as(
    s: &AppState,
    id: Uuid,
    user_id: Option<&str>,
    action: &str,
    err: Option<String>,
) {
    save(s, id, user_id, action, err, None).await;
}

/// Dentro de una tarea, el enlace a ella y lo que lleva; si no, lo que haya pasado desde `since`.
async fn save(
    s: &AppState,
    id: Uuid,
    user_id: Option<&str>,
    action: &str,
    err: Option<String>,
    since: Option<Instant>,
) {
    let task = tasks::CURRENT.try_with(|t| *t).ok();
    let since = task.map(|(_, start)| start).or(since);
    let ms = since.map(|t| i64::try_from(t.elapsed().as_millis()).unwrap_or(i64::MAX));
    let (sid, at) = (id.to_string(), now());
    if let Err(e) = sqlx::query(
        "INSERT INTO instance_events (project_id, instance_id, at, action, user_id, error, ms, task_id)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(sid)
    .bind(at)
    .bind(action)
    .bind(user_id)
    .bind(err)
    .bind(ms)
    .bind(task.map(|(id, _)| id.to_string()))
    .execute(&s.pool)
    .await
    {
        error!(%id, "no se pudo guardar en el historial: {e}");
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct EventFilter {
    /// Desde este momento (segundos Unix).
    since: Option<i64>,
    /// Hasta este momento, incluido (segundos Unix).
    until: Option<i64>,
    /// Acción exacta, como `start` o `snapshot`.
    action: Option<String>,
    /// Parte del nombre de quien la hizo; las de Nidal solo cuentan como `Nidal`.
    user: Option<String>,
    /// `true`, solo las que fallaron; `false`, solo las que salieron bien.
    failed: Option<bool>,
}

/// Cuándo, acción, quién, error, duración y tarea.
type EventRow = (
    i64,
    String,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
);

#[utoipa::path(get, path = "/api/instances/{id}/events", params(("id" = String, Path, description = "UUID, número o nombre"), EventFilter), responses(
    (status = 200, body = Vec<InstanceEvent>, description = "Las 100 acciones más recientes que cumplen el filtro, de la última a la primera"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn list_events(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Query(f): Query<EventFilter>,
) -> Result<Json<Vec<InstanceEvent>>, ApiError> {
    let sid = resolve_as(&s, &u, &key, Priv::VmAudit).await?.to_string();
    // La tarea, solo si `GET /api/tasks/{id}` se la daría.
    let rows: Vec<EventRow> = sqlx::query_as(
        "SELECT e.at, e.action, u.username, e.error, e.ms, t.id
         FROM instance_events e LEFT JOIN users u ON u.id = e.user_id
              LEFT JOIN tasks t ON t.id = e.task_id AND (?1 OR t.user_id = ?2)
         WHERE e.instance_id = ?3 AND (?4 IS NULL OR e.at >= ?4) AND (?5 IS NULL OR e.at <= ?5)
               AND (?6 IS NULL OR e.action = ?6)
               AND (?7 IS NULL OR instr(lower(COALESCE(u.username, 'Nidal')), lower(?7)) > 0)
               AND (?8 IS NULL OR (e.error IS NOT NULL) = ?8)
         ORDER BY e.id DESC LIMIT ?9",
    )
    .bind(u.can(Priv::SysAudit, None))
    .bind(&u.user_id)
    .bind(sid)
    .bind(f.since)
    .bind(f.until)
    .bind(f.action)
    .bind(f.user)
    .bind(f.failed)
    .bind(HISTORY_LIMIT)
    .fetch_all(&s.pool)
    .await?;
    let view = |(at, action, user, error, ms, task_id)| InstanceEvent {
        at,
        action,
        user,
        error,
        ms,
        task_id,
    };
    Ok(Json(rows.into_iter().map(view).collect()))
}

/// Una acción sobre una VM, en el registro de todas.
#[derive(Serialize, ToSchema, sqlx::FromRow)]
pub struct EventEntry {
    /// Crece con cada entrada.
    pub id: i64,
    /// Segundos Unix.
    pub at: i64,
    pub action: String,
    pub instance_id: String,
    pub instance_name: String,
    /// Nombre del nodo donde está ahora la VM.
    pub node: String,
    /// `null` si la hizo Nidal solo.
    pub user: Option<String>,
    /// `null` si salió bien.
    pub error: Option<String>,
}

#[utoipa::path(get, path = "/api/events", responses(
    (status = 200, body = Vec<EventEntry>, description = "Las 100 acciones más recientes sobre las VMs que puedes ver, de la última a la primera"),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_all_events(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<EventEntry>>, ApiError> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM instances WHERE project_id = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .fetch_all(&s.pool)
        .await?;
    let mine: Vec<_> = ids
        .into_iter()
        .filter(|id| u.can(Priv::VmAudit, Some(id)))
        .collect();
    let rows = sqlx::query_as(
        "SELECT e.id, e.at, e.action, e.instance_id, i.name AS instance_name,
                COALESCE(n.name, i.node_id, 'local') AS node, u.username AS user, e.error
         FROM instance_events e JOIN instances i ON i.id = e.instance_id
              LEFT JOIN nodes n ON n.id = i.node_id LEFT JOIN users u ON u.id = e.user_id
         WHERE e.instance_id IN (SELECT value FROM json_each(?)) ORDER BY e.id DESC LIMIT ?",
    )
    .bind(serde_json::json!(mine).to_string())
    .bind(HISTORY_LIMIT)
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(rows))
}

#[utoipa::path(get, path = "/api/instances/{id}/runtime", params(("id" = String, Path, description = "UUID, número o nombre")), responses(
    (status = 200, body = RuntimeInfo, description = "Puede tardar hasta 2 s si la VM no tiene Guest Agent"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn get_runtime(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<RuntimeInfo>, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmAudit).await?;
    Ok(Json(s.node_of(id).await?.runtime_info(id).await?))
}
