//! Errores de la API: cuerpo JSON `{"error": ..., "fields": [...]}`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use nidal_common::FieldError;
use serde_json::json;
use tracing::error;

#[derive(Debug)]
pub enum ApiError {
    Unauthorized,
    Forbidden(String),
    NotFound(String),
    Validation(Vec<FieldError>),
    Conflict(String),
    TooLarge(String),
    Internal(String),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, body) = match self {
            ApiError::Unauthorized => (StatusCode::UNAUTHORIZED, json!({"error": "no autorizado"})),
            ApiError::Forbidden(m) => (StatusCode::FORBIDDEN, json!({"error": m})),
            ApiError::NotFound(m) => (StatusCode::NOT_FOUND, json!({"error": m})),
            ApiError::Conflict(m) => (StatusCode::CONFLICT, json!({"error": m})),
            ApiError::TooLarge(m) => (StatusCode::PAYLOAD_TOO_LARGE, json!({"error": m})),
            ApiError::Validation(f) => (
                StatusCode::BAD_REQUEST,
                json!({"error": "datos no válidos", "fields": f}),
            ),
            ApiError::Internal(m) => {
                // El detalle va al log, no al cliente.
                error!("error interno: {m}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error": "error interno (el detalle está en journalctl -u nidal-server)"}),
                )
            }
        };
        (status, Json(body)).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        // SQLITE_FULL: el usuario lo puede arreglar.
        if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("13") {
            error!("base de datos: {e}");
            return ApiError::Conflict(
                "el disco del nodo está lleno: no se ha guardado nada. Haz sitio y repítelo".into(),
            );
        }
        ApiError::Internal(e.to_string())
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        // El usuario lo puede arreglar: que lo lea.
        if let Some(e) = e.downcast_ref::<nidal_common::NoKvm>() {
            return ApiError::Conflict(e.to_string());
        }
        if let Some(e) = e.downcast_ref::<nidal_common::FolderError>() {
            return ApiError::Conflict(e.to_string());
        }
        if let Some(e) = e.downcast_ref::<nidal_common::ContainerError>() {
            return ApiError::Conflict(e.to_string());
        }
        ApiError::Internal(format!("{e:#}"))
    }
}

#[cfg(test)]
#[tokio::test]
async fn a_full_disk_is_told() {
    let app = crate::testutil::TestApp::new().await;
    let small = "PRAGMA max_page_count = 1";
    sqlx::query(small).execute(&app.pool).await.unwrap();
    let big = "UPDATE projects SET notes = hex(zeroblob(1000000))";
    let e = sqlx::query(big).execute(&app.pool).await.unwrap_err();
    let e = ApiError::from(e);
    assert!(
        matches!(&e, ApiError::Conflict(m) if m.contains("lleno")),
        "{e:?}"
    );
}

impl ApiError {
    /// Texto corto para el historial de una VM (sin el detalle de los errores internos).
    pub fn summary(&self) -> String {
        match self {
            ApiError::Unauthorized => "no autorizado".into(),
            ApiError::Forbidden(m)
            | ApiError::NotFound(m)
            | ApiError::Conflict(m)
            | ApiError::TooLarge(m) => m.clone(),
            ApiError::Validation(f) => {
                let fields: Vec<String> = f
                    .iter()
                    .map(|e| format!("{} ({})", e.field, e.message))
                    .collect();
                format!("datos no válidos: {}", fields.join(", "))
            }
            ApiError::Internal(_) => {
                "error interno (el detalle está en journalctl -u nidal-server)".into()
            }
        }
    }
}
