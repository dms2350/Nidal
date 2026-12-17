//! Imágenes: se registran en la DB por la reconciliación; la API solo las lista.

use axum::Json;
use axum::extract::State;
use nidal_common::DEFAULT_PROJECT_ID;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list_images))
}

#[derive(Serialize, ToSchema)]
pub struct ImageView {
    id: String,
    name: String,
    format: String,
    size_bytes: i64,
}

#[utoipa::path(get, path = "/api/images", responses(
    (status = 200, body = Vec<ImageView>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_images(
    State(s): State<AppState>,
    _u: AuthUser,
) -> Result<Json<Vec<ImageView>>, ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows = sqlx::query_as!(
        ImageView,
        "SELECT id, name, format, size_bytes FROM images WHERE project_id = ? ORDER BY name",
        project
    )
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(rows))
}
