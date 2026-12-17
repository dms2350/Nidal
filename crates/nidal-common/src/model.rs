//! Tipos de dominio: DTO de la API y especificaciones que recibe el agente.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Proyecto `default`, insertado por la migración inicial.
pub const DEFAULT_PROJECT_ID: Uuid = Uuid::from_u128(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Firmware {
    #[default]
    Bios,
    Uefi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DesiredState {
    Running,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ObservedState {
    Running,
    Stopped,
    Paused,
    Error,
}

/// Cuerpo de `POST /api/instances`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CreateInstanceRequest {
    pub name: Option<String>,
    pub image: String,
    pub vcpus: u32,
    pub memory_mb: u32,
    /// Por defecto 10.
    pub disk_gb: Option<u32>,
    /// Por defecto BIOS.
    pub firmware: Option<Firmware>,
    /// Usuario de la VM; por defecto `nidal`.
    pub user: Option<String>,
    pub ssh_keys: Vec<String>,
}

/// Instancia tal como la devuelve la API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Instance {
    pub id: Uuid,
    pub name: String,
    pub vcpus: u32,
    pub memory_mb: u32,
    pub firmware: Firmware,
    pub image: String,
    pub ip: String,
    pub desired_state: DesiredState,
    pub observed_state: ObservedState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NicSpec {
    pub mac: String,
    /// IP con prefijo, p. ej. `10.77.0.2/24`.
    pub ip_cidr: String,
    pub gateway: String,
    pub dns: Vec<String>,
    pub bridge: String,
}

/// Especificación completa de una instancia: el agente no guarda estado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceSpec {
    pub id: Uuid,
    pub name: String,
    pub vcpus: u32,
    pub memory_mb: u32,
    pub firmware: Firmware,
    pub image: String,
    pub disk_gb: u32,
    pub nic: NicSpec,
    pub user: String,
    pub ssh_keys: Vec<String>,
}

impl InstanceSpec {
    /// Nombre del tap: `nv` + 12 hex del id (14 caracteres, bajo el límite de 15 de IFNAMSIZ).
    pub fn tap_name(&self) -> String {
        tap_name(self.id)
    }

    pub fn unit_name(&self) -> String {
        unit_name(self.id)
    }
}

pub fn tap_name(id: Uuid) -> String {
    format!("nv{}", &id.simple().to_string()[..12])
}

pub fn unit_name(id: Uuid) -> String {
    format!("nidal-vm-{id}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSpec {
    pub bridge: String,
    /// IP del gateway con prefijo, p. ej. `10.77.0.1/24`.
    pub gateway_cidr: String,
    /// Subred, p. ej. `10.77.0.0/24`.
    pub cidr: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ImageInfo {
    pub name: String,
    #[schema(value_type = String)]
    pub path: PathBuf,
    pub size_bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_names() {
        let id = Uuid::parse_str("12345678-9abc-def0-1234-56789abcdef0").unwrap();
        assert_eq!(tap_name(id), "nv123456789abc");
        assert_eq!(tap_name(id).len(), 14);
        assert_eq!(
            unit_name(id),
            "nidal-vm-12345678-9abc-def0-1234-56789abcdef0"
        );
    }

    #[test]
    fn states_serialize_lowercase() {
        assert_eq!(serde_json::to_string(&Firmware::Uefi).unwrap(), "\"uefi\"");
        assert_eq!(
            serde_json::to_string(&ObservedState::Paused).unwrap(),
            "\"paused\""
        );
    }
}
