//! Tipos compartidos entre el servidor, el agente y la CLI.

mod model;
mod node;
mod validate;

pub use model::*;
pub use node::{ConsoleStream, ImageError, NodeApi, ShutdownTimeout};
pub use validate::{
    FieldError, download_url, is_image_name, is_iso_name, is_public_ip, is_snapshot_name, validate,
    validate_download_url, validate_update,
};

use serde::{Deserialize, Serialize};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Respuesta de `GET /api/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Health {
    pub status: String,
    pub version: String,
}
