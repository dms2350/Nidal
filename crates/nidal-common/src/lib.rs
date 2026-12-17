//! Tipos compartidos entre el servidor, el agente y la CLI.

mod model;
mod node;
mod validate;

pub use model::*;
pub use node::{NodeApi, ShutdownTimeout};
pub use validate::{FieldError, validate};

use serde::{Deserialize, Serialize};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Respuesta de `GET /api/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Health {
    pub status: String,
    pub version: String,
}
