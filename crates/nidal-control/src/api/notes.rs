//! Notas libres del centro de datos (página Notas de la web).

use axum::Json;
use axum::extract::State;
use nidal_common::{DEFAULT_PROJECT_ID, FieldError};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;

const MAX_CHARS: usize = 20_000;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_notes, put_notes))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Notes {
    pub notes: String,
}

#[utoipa::path(get, path = "/api/notes", responses(
    (status = 200, body = Notes),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn get_notes(State(s): State<AppState>, u: AuthUser) -> Result<Json<Notes>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let notes: String = sqlx::query_scalar("SELECT notes FROM projects WHERE id = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .fetch_one(&s.pool)
        .await?;
    Ok(Json(Notes { notes }))
}

#[utoipa::path(put, path = "/api/notes", request_body = Notes, responses(
    (status = 200, body = Notes),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 400, description = "Demasiado largas"),
))]
async fn put_notes(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<Notes>,
) -> Result<Json<Notes>, ApiError> {
    u.require(Priv::SysModify, None)?;
    check_notes(&req)?;
    sqlx::query("UPDATE projects SET notes = ? WHERE id = ?")
        .bind(&req.notes)
        .bind(DEFAULT_PROJECT_ID.to_string())
        .execute(&s.pool)
        .await?;
    Ok(Json(req))
}

pub(super) fn check_notes(req: &Notes) -> Result<(), ApiError> {
    if req.notes.chars().count() > MAX_CHARS {
        return Err(ApiError::Validation(vec![FieldError {
            field: "notes",
            message: format!("como mucho {MAX_CHARS} caracteres"),
        }]));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use crate::testutil::TestApp;

    #[tokio::test]
    async fn notes_are_saved_and_need_permissions() {
        let app = TestApp::new().await;
        let (st, v) = app.call("GET", "/api/notes", None).await;
        assert_eq!((st, &v["notes"]), (StatusCode::OK, &json!("")));

        let (st, _) = app
            .call(
                "PUT",
                "/api/notes",
                Some(json!({"notes": "Rack 2: SAI nuevo"})),
            )
            .await;
        assert_eq!(st, StatusCode::OK);
        let (_, v) = app.call("GET", "/api/notes", None).await;
        assert_eq!(v["notes"], "Rack 2: SAI nuevo");

        let long = "x".repeat(super::MAX_CHARS + 1);
        let (st, _) = app
            .call("PUT", "/api/notes", Some(json!({"notes": long})))
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (_, token) = app.user_with_token("ana").await;
        let (st, _) = app.call_as(&token, "GET", "/api/notes", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _) = app
            .call_as(&token, "PUT", "/api/notes", Some(json!({"notes": ""})))
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
}
