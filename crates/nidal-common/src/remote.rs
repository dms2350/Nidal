//! Llamadas del `NodeApi` entre el plano de control y un nodo secundario (`--agent-only`).
//!
//! Un único `POST /node/v1/call` con la llamada en JSON; responde el resultado en JSON o un
//! `RemoteError`. Faltan los métodos con flujo (consola, subidas y tareas con progreso).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    DhcpHost, ImageError, InstanceSpec, LiveResize, NetworkSpec, ShutdownTimeout, SnapshotOp,
    VmFirewall,
};

pub const CALL_PATH: &str = "/node/v1/call";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "args", rename_all = "snake_case")]
pub enum Call {
    EnsureNetwork(NetworkSpec),
    SetDhcpHosts(Vec<DhcpHost>),
    ApplyFirewall(Vec<VmFirewall>),
    BridgeExists(String),
    ObservedIps,
    RuntimeInfo(Uuid),
    HostJustBooted,
    StartUpgrade(String),
    ListImages,
    CreateInstance(InstanceSpec),
    Start(InstanceSpec),
    Shutdown {
        id: Uuid,
        timeout_ms: u64,
    },
    Destroy(Uuid),
    Pause(Uuid),
    Resume(Uuid),
    DeleteInstance(Uuid),
    Observe(Uuid),
    ListLive,
    HostInfo,
    HostSample,
    Sample(Uuid),
    ChangeCdrom {
        id: Uuid,
        slot: u8,
        iso: Option<String>,
    },
    DeleteImage(String),
    ResizeDisk {
        id: Uuid,
        size_gb: u32,
    },
    CreateDataDisk {
        id: Uuid,
        slot: u8,
        size_gb: u32,
    },
    DeleteDataDisk {
        id: Uuid,
        slot: u8,
    },
    ResizeLive {
        id: Uuid,
        change: LiveResize,
    },
    Snapshot {
        id: Uuid,
        op: SnapshotOp,
        name: String,
    },
    DeleteBackup(String),
}

/// Error de una llamada remota: conserva los tipos que el control recupera con `downcast_ref`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemoteError {
    ShutdownTimeout,
    Image { error: ImageError },
    Other { message: String },
}

impl From<&anyhow::Error> for RemoteError {
    fn from(e: &anyhow::Error) -> Self {
        if e.downcast_ref::<ShutdownTimeout>().is_some() {
            RemoteError::ShutdownTimeout
        } else if let Some(error) = e.downcast_ref::<ImageError>() {
            RemoteError::Image {
                error: error.clone(),
            }
        } else {
            RemoteError::Other {
                message: format!("{e:#}"),
            }
        }
    }
}

impl From<RemoteError> for anyhow::Error {
    fn from(e: RemoteError) -> Self {
        match e {
            RemoteError::ShutdownTimeout => ShutdownTimeout.into(),
            RemoteError::Image { error } => error.into(),
            RemoteError::Other { message } => anyhow::anyhow!(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_and_errors_round_trip() {
        let id = Uuid::nil();
        let call = Call::Shutdown {
            id,
            timeout_ms: 5000,
        };
        let json = serde_json::to_value(&call).unwrap();
        assert_eq!(json["method"], "shutdown");
        assert_eq!(serde_json::from_value::<Call>(json).unwrap(), call);
        let unit = serde_json::to_string(&Call::ListImages).unwrap();
        assert_eq!(
            serde_json::from_str::<Call>(&unit).unwrap(),
            Call::ListImages
        );

        let back = |e: anyhow::Error| -> anyhow::Error {
            let json = serde_json::to_string(&RemoteError::from(&e)).unwrap();
            serde_json::from_str::<RemoteError>(&json).unwrap().into()
        };
        assert!(back(ShutdownTimeout.into()).is::<ShutdownTimeout>());
        let e = back(ImageError::BadDisk("roto".into()).into());
        assert_eq!(
            e.downcast_ref::<ImageError>(),
            Some(&ImageError::BadDisk("roto".into()))
        );
        let e = back(anyhow::anyhow!("fuera").context("dentro"));
        assert_eq!(e.to_string(), "dentro: fuera");
    }
}
