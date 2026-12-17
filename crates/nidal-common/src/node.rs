//! Frontera entre el plano de control y el agente del nodo.

use std::time::Duration;

use uuid::Uuid;

use crate::{ImageInfo, InstanceSpec, NetworkSpec, ObservedState};

/// El invitado no se apagó dentro del plazo (`NodeApi::shutdown`); el control lo traduce a 409.
#[derive(Debug, thiserror::Error)]
#[error("el invitado no se apagó dentro del plazo")]
pub struct ShutdownTimeout;

#[async_trait::async_trait]
pub trait NodeApi: Send + Sync {
    async fn ensure_network(&self, net: &NetworkSpec) -> anyhow::Result<()>;
    async fn list_images(&self) -> anyhow::Result<Vec<ImageInfo>>;
    /// Crea disco, seed (y VARS de OVMF si es UEFI).
    async fn create_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()>;
    async fn start(&self, spec: &InstanceSpec) -> anyhow::Result<()>;
    /// Apagado ACPI; error si el invitado no se apaga dentro de `timeout`.
    async fn shutdown(&self, id: Uuid, timeout: Duration) -> anyhow::Result<()>;
    async fn destroy(&self, id: Uuid) -> anyhow::Result<()>;
    async fn pause(&self, id: Uuid) -> anyhow::Result<()>;
    async fn resume(&self, id: Uuid) -> anyhow::Result<()>;
    /// Borra los archivos de la instancia.
    async fn delete_instance(&self, id: Uuid) -> anyhow::Result<()>;
    async fn observe(&self, id: Uuid) -> anyhow::Result<ObservedState>;
    async fn list_live(&self) -> anyhow::Result<Vec<Uuid>>;
}
