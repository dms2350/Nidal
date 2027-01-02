//! Llamadas del `NodeApi` entre el plano de control y un nodo secundario (`--agent-only`).
//!
//! Un único `POST /node/v1/call` con la llamada en JSON; responde el resultado en JSON o un
//! `RemoteError`. Las tareas largas van por `POST /node/v1/task` y responden NDJSON con
//! líneas `TaskLine`. Las subidas (`ISO_PATH`, `IMPORT_PATH`) llevan el fichero en el cuerpo y
//! los datos en la query (`UploadQuery`); la consola (`CONSOLE_PATH`, `ConsoleQuery`) es un
//! `GET` con `Upgrade: nidal-console` que, tras el 101, deja los bytes en crudo.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    BackupChain, ChangesUnpublished, ConsoleKind, ContainerError, DhcpHost, DownloadSpec, ExtraNic,
    FolderError, HostFirewall, ImageError, InstanceSpec, Limit, LiveResize, LogQuery, NetIface,
    NetworkSpec, NoKvm, PowerAction, Progress, Proxy, S3Store, SetHostSettings, ShutdownTimeout,
    SnapshotOp, SshChange, StaleRam, StopPlan, TrialOp, UpdateAction, VmFirewall,
};

pub const CALL_PATH: &str = "/node/v1/call";
pub const TASK_PATH: &str = "/node/v1/task";
pub const ISO_PATH: &str = "/node/v1/iso";
pub const IMPORT_PATH: &str = "/node/v1/import";
pub const CONSOLE_PATH: &str = "/node/v1/console";
/// Protocolo de la cabecera `Upgrade` de la consola.
pub const CONSOLE_UPGRADE: &str = "nidal-console";

/// Query de `ISO_PATH` (con `name`) y de `IMPORT_PATH` (sin él).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UploadQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub max_bytes: u64,
}

/// Ficheros de una VM (`NodeApi::read_vm_file` con `GET`, `write_vm_file` con `POST` y el
/// fichero en el cuerpo). El `GET` da el tamaño en la cabecera `VM_FILE_SIZE`.
pub const VM_FILE_PATH: &str = "/node/v1/vm-file";
pub const VM_FILE_SIZE: &str = "x-nidal-size";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VmFileQuery {
    pub id: Uuid,
    pub file: String,
    /// Solo al escribir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

/// `GET` del fichero de una imagen (`NodeApi::read_image`), con el tamaño en `VM_FILE_SIZE`.
pub const IMAGE_PATH: &str = "/node/v1/image";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageQuery {
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ConsoleQuery {
    pub id: Uuid,
    pub kind: ConsoleKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "args", rename_all = "snake_case")]
pub enum Call {
    EnsureNetwork(NetworkSpec),
    SyncNetworks(Vec<NetworkSpec>),
    SetDhcpHosts(Vec<DhcpHost>),
    ApplyFirewall(Vec<VmFirewall>),
    /// Como `ApplyFirewall`, con reglas de salida: un nodo anterior a la v0.28 la rechaza en vez
    /// de tomarlas por reglas de entrada.
    ApplyFirewallOut(Vec<VmFirewall>),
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
    Reset(Uuid),
    /// Nuevas en la v0.46.3, como `Task::Hibernate`: un nodo anterior las rechaza.
    Wake(Uuid),
    DiscardHibernation(Uuid),
    DeleteInstance(Uuid),
    ReleaseInstance(Uuid),
    AdoptInstance(InstanceSpec),
    StartIncoming(InstanceSpec),
    /// Como `StartIncoming`, de una VM con TPM: un nodo anterior a la v0.31 la rechaza en vez de abrir
    /// el estado que aún usa el origen.
    StartIncomingTpm(InstanceSpec),
    MigrateTo {
        id: Uuid,
        host: std::net::IpAddr,
        port: u16,
        /// Como los demás `limit`, nuevo en la v0.60: un nodo anterior va sin límite.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Limit,
    },
    MigrationStatus(Uuid),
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
    ResizeDataDisk {
        id: Uuid,
        slot: u8,
        size_gb: u32,
    },
    DeleteDataDisk {
        id: Uuid,
        slot: u8,
    },
    PlugNic {
        id: Uuid,
        nic: ExtraNic,
    },
    UnplugNic {
        id: Uuid,
        slot: u8,
    },
    MoveNic {
        spec: InstanceSpec,
        slot: u8,
    },
    /// Nueva en la v0.47.4: un nodo anterior la rechaza.
    GiveDataDisk {
        from: (Uuid, u8),
        to: (Uuid, u8),
    },
    /// Nueva en la v0.48.1: un nodo anterior la rechaza.
    WriteCloudInit {
        spec: InstanceSpec,
    },
    /// Nueva en la v0.47.3: un nodo anterior la rechaza.
    SetCpuLimit {
        id: Uuid,
        percent: Option<u32>,
    },
    /// Nueva en la v0.48.3: un nodo anterior la rechaza.
    SetStopPlan {
        id: Uuid,
        plan: StopPlan,
    },
    /// Nuevas en la v0.47.5: un nodo anterior las rechaza.
    UsbDevices,
    SetUsb {
        id: Uuid,
        devices: Vec<String>,
    },
    /// Nuevas en la v0.59: un nodo anterior las rechaza.
    PciDevices,
    CheckFolder(String),
    /// Nueva en la v0.49.1: un nodo anterior la rechaza.
    HostDisks,
    /// Nueva en la v0.50.3: un nodo anterior la rechaza.
    CreateThinPool {
        disk: String,
        name: String,
    },
    /// Nuevas en la v0.50.4: un nodo anterior las rechaza.
    FormatDisk {
        disk: String,
        uuid: Uuid,
    },
    MountDiskStore {
        name: String,
        uuid: Uuid,
    },
    /// Nuevas en la v0.49.2: un nodo anterior las rechaza.
    Services,
    RestartService(String),
    Log(LogQuery),
    /// Nueva en la v0.49.3: un nodo anterior la rechaza.
    Power(PowerAction),
    /// Nuevas en la v0.49.4: un nodo anterior las rechaza.
    HostSettings,
    SetHostSettings(SetHostSettings),
    /// Nuevas en la v0.52.3: un nodo anterior las rechaza.
    HostSsh,
    ChangeSsh(SshChange),
    /// Nuevas en la v0.49.5: un nodo anterior las rechaza.
    HostUpdates,
    StartUpdates(UpdateAction),
    /// Nueva en la v0.47.2: un nodo anterior la rechaza.
    SetDiskOptions {
        spec: InstanceSpec,
        slot: u8,
    },
    /// Nueva en la v0.47.1: un nodo anterior la rechaza.
    SetNicOptions {
        spec: InstanceSpec,
        slot: u8,
    },
    ResizeLive {
        id: Uuid,
        change: LiveResize,
    },
    // Los nombres `*Disks` son nuevos en la v0.18: un nodo anterior, que solo guardaba el disco del
    // sistema, rechaza la orden en vez de hacerla a medias.
    SnapshotDisks {
        id: Uuid,
        op: SnapshotOp,
        name: String,
    },
    /// Nueva en la v0.48.4: un nodo anterior la rechaza.
    RevertRam {
        spec: InstanceSpec,
        name: String,
    },
    DeleteBackup {
        store: String,
        file: String,
    },
    HasBackupBase {
        id: Uuid,
        store: String,
        chain: BackupChain,
    },
    MountBackupStore {
        name: String,
        server: String,
        export: String,
    },
    /// Nueva en la v0.42: un nodo anterior la rechaza.
    SetS3Store {
        name: String,
        s3: S3Store,
    },
    UnmountBackupStore(String),
    /// Nueva en la v0.60: un nodo anterior la rechaza.
    SetProxy(Option<Proxy>),
    /// Nueva en la v0.50.0: un nodo anterior la rechaza.
    MountedStores,
    /// Nuevas en la v0.58.0: un nodo anterior las rechaza.
    ReplicaSent {
        id: Uuid,
        keep: Option<Uuid>,
    },
    ReplicaMark(Uuid),
    ReplicaDelete(Uuid),
    /// Nuevas en la v0.63: un nodo anterior las rechaza.
    HostsFile,
    SetHostsFile {
        before: String,
        text: String,
    },
    SetService {
        name: String,
        on: bool,
    },
    Changelog(String),
    WakeHost(String),
    RemoveThinPool(String),
    ClearDiskStore {
        name: String,
        uuid: Uuid,
    },
    /// Nuevas en la v0.64: un nodo anterior las rechaza.
    HostNetwork,
    PreviewNetwork(Vec<NetIface>),
    ApplyNetwork(Vec<NetIface>),
    HostFirewall,
    ApplyHostFirewall(HostFirewall),
    AccessLog,
    TrialStatus,
    Trial(TrialOp),
    /// Nuevas en la v0.65: un nodo anterior las rechaza, en vez de tomar el contenedor por una VM.
    CreateContainer(InstanceSpec),
    /// Nueva en la v0.66: un nodo anterior la rechaza.
    FormatDataDisk {
        id: Uuid,
        slot: u8,
    },
    StartContainer(InstanceSpec),
}

/// Métodos del `NodeApi` que informan de su avance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "args", rename_all = "snake_case")]
pub enum Task {
    DownloadIso(DownloadSpec),
    ImportDisk {
        token: Uuid,
        name: String,
    },
    BackupDisks {
        id: Uuid,
        store: String,
        file: String,
        /// Discos que no se copian.
        #[serde(default)]
        skip: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Limit,
    },
    /// Nueva en la v0.33: un nodo anterior la rechaza.
    BackupIncremental {
        id: Uuid,
        store: String,
        file: String,
        chain: BackupChain,
        #[serde(default)]
        skip: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Limit,
    },
    RestoreDisks {
        id: Uuid,
        store: String,
        file: String,
        data_disks: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Limit,
    },
    BackupToImage {
        store: String,
        file: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Limit,
    },
    /// Nueva en la v0.34: un nodo anterior la rechaza.
    VerifyBackup {
        store: String,
        file: String,
        data_disks: Vec<u8>,
    },
    Hibernate(Box<InstanceSpec>),
    /// Nueva en la v0.48.4: un nodo anterior la rechaza.
    SnapshotRam {
        spec: Box<InstanceSpec>,
        name: String,
    },
    /// Nuevas en la v0.58.0: un nodo anterior las rechaza.
    ReplicaExport {
        id: Uuid,
        base: Option<Uuid>,
    },
    ReplicaSums {
        id: Uuid,
        slots: Vec<u8>,
    },
    ReplicaReduce {
        id: Uuid,
        base: Uuid,
    },
    ReplicaApply(Uuid),
    ReplicaAdopt(Box<InstanceSpec>),
    CloneDisk {
        id: Uuid,
        image: String,
    },
    MoveDisks {
        id: Uuid,
        store: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Limit,
    },
    CloneVmFiles {
        src: Uuid,
        id: Uuid,
        #[serde(default)]
        linked: bool,
    },
}

/// Una línea de la respuesta de una `Task`: avances y, al final, `Done` o `Error`.
/// `bytes` lleva el tamaño que devuelven `download_iso` y `backup`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskLine {
    Progress(Progress),
    Done { bytes: Option<u64> },
    Error(RemoteError),
}

/// Error de una llamada remota: conserva los tipos que el control recupera con `downcast_ref`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemoteError {
    ShutdownTimeout,
    StaleRam,
    /// Nuevo en la v0.57.2.
    NoKvm,
    /// Nuevo en la v0.68.1.
    ChangesUnpublished,
    /// Nuevo en la v0.59.
    Folder {
        message: String,
    },
    /// Nuevo en la v0.65.
    Container {
        message: String,
    },
    Image {
        error: ImageError,
    },
    Other {
        message: String,
    },
}

impl From<&anyhow::Error> for RemoteError {
    fn from(e: &anyhow::Error) -> Self {
        if e.downcast_ref::<ShutdownTimeout>().is_some() {
            RemoteError::ShutdownTimeout
        } else if e.downcast_ref::<StaleRam>().is_some() {
            RemoteError::StaleRam
        } else if e.downcast_ref::<NoKvm>().is_some() {
            RemoteError::NoKvm
        } else if e.downcast_ref::<ChangesUnpublished>().is_some() {
            RemoteError::ChangesUnpublished
        } else if let Some(FolderError(message)) = e.downcast_ref() {
            RemoteError::Folder {
                message: message.clone(),
            }
        } else if let Some(ContainerError(message)) = e.downcast_ref() {
            RemoteError::Container {
                message: message.clone(),
            }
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
            RemoteError::StaleRam => StaleRam.into(),
            RemoteError::NoKvm => NoKvm.into(),
            RemoteError::ChangesUnpublished => ChangesUnpublished.into(),
            RemoteError::Folder { message } => FolderError(message).into(),
            RemoteError::Container { message } => ContainerError(message).into(),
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
        assert!(back(StaleRam.into()).is::<StaleRam>());
        // Aunque el agente le ponga contexto.
        let e = anyhow::Error::from(NoKvm).context("no se pudo arrancar");
        assert!(back(e).is::<NoKvm>());
        assert!(back(ChangesUnpublished.into()).is::<ChangesUnpublished>());
        let e = back(anyhow::Error::from(FolderError("fotos: no está".into())).context("x"));
        assert_eq!(e.to_string(), "carpeta compartida fotos: no está");
        assert!(e.is::<FolderError>());
        let e = back(ContainerError("sin sitio".into()).into());
        assert!(e.is::<ContainerError>() && e.to_string() == "sin sitio");
        let e = back(ImageError::BadDisk("roto".into()).into());
        assert_eq!(
            e.downcast_ref::<ImageError>(),
            Some(&ImageError::BadDisk("roto".into()))
        );
        let e = back(anyhow::anyhow!("fuera").context("dentro"));
        assert_eq!(e.to_string(), "dentro: fuera");

        for line in [
            TaskLine::Progress(Progress::Percent(40)),
            TaskLine::Done { bytes: Some(7) },
            TaskLine::Error(RemoteError::ShutdownTimeout),
        ] {
            let json = serde_json::to_string(&line).unwrap();
            assert_eq!(serde_json::from_str::<TaskLine>(&json).unwrap(), line);
        }
    }
}
