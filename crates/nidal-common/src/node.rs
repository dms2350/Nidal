//! Frontera entre el plano de control y el agente del nodo.

use std::collections::HashMap;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::{
    ConsoleKind, DhcpHost, DownloadSpec, ExtraNic, HostCounters, HostDisk, HostFirewall, HostInfo,
    HostNetwork, HostSettings, HostSsh, HostUpdates, ImageInfo, InstanceSpec, Limit, LiveResize,
    LogEntry, LogQuery, NetIface, NetPreview, NetworkSpec, ObservedState, PciDevice, PowerAction,
    Progress, Proxy, RuntimeInfo, Service, SetHostSettings, SnapshotOp, SshChange, StopPlan, Trial,
    TrialOp, TrialStatus, UpdateAction, UsbDevice, VmCounters, VmFirewall,
};

/// Copia incremental de una tarea programada (docs/fase33-plan.md).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BackupChain {
    /// Cada tarea programada lleva su propia cuenta de lo que cambia.
    pub job: Uuid,
    /// Fichero de la copia anterior de la tarea; sin él, la copia es completa.
    pub base: Option<String>,
}

/// Qué lleva una réplica (docs/fase58-plan.md): lo escribe el nodo de origen y viaja con sus ficheros.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReplicaManifest {
    pub mark: Uuid,
    /// La réplica sobre la que se vuelcan los discos que solo traen lo cambiado.
    pub base: Option<Uuid>,
    pub disks: Vec<ReplicaDisk>,
    /// Los de `VM_STATE_FILES` que tiene la VM.
    pub state: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReplicaDisk {
    pub slot: u8,
    /// Entero, o solo lo que cambió desde `base`.
    pub full: bool,
}

impl ReplicaManifest {
    pub const FILE: &str = "manifest.json";
    /// Detrás del nombre de un disco: el fichero con la huella de cada uno de sus bloques.
    pub const SUMS: &str = ".sums";

    /// Los ficheros de la réplica, sin el propio manifiesto.
    pub fn files(&self) -> Vec<String> {
        let disks = self.disks.iter().map(|d| format!("disk{}.qcow2", d.slot));
        disks.chain(self.state.iter().cloned()).collect()
    }
}

/// Bucket S3 donde guardar copias, sin la clave secreta: lo que enseña la API.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct S3Target {
    /// p. ej. `https://s3.eu-west-1.amazonaws.com`.
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    /// Carpeta dentro del bucket; vacía, la raíz.
    #[serde(default)]
    pub prefix: String,
    pub access_key: String,
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct S3Store {
    #[serde(flatten)]
    pub target: S3Target,
    pub secret_key: String,
}

/// Sin la clave secreta, que si no acabaría en los registros.
impl std::fmt::Debug for S3Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.target.fmt(f)
    }
}

/// El invitado no se apagó dentro del plazo (`NodeApi::shutdown`); el control lo traduce a 409.
#[derive(Debug, thiserror::Error)]
#[error("el invitado no se apagó dentro del plazo")]
pub struct ShutdownTimeout;

/// El hardware de la VM cambió desde la instantánea (`NodeApi::revert_ram`); el control lo traduce a 409.
#[derive(Debug, thiserror::Error)]
#[error(
    "el hardware de la VM ha cambiado desde la instantánea y su memoria ya no vale: vuelve solo a sus discos"
)]
pub struct StaleRam;

/// El nodo no tiene `/dev/kvm`: ninguna VM puede arrancar en él; el control lo traduce a 409.
#[derive(Debug, thiserror::Error)]
#[error(
    "este equipo no puede encender VMs: falta /dev/kvm. La virtualización está desactivada en la BIOS o UEFI \
     (se llama SVM en AMD y VT-x en Intel), o el módulo kvm no se ha cargado"
)]
pub struct NoKvm;

/// Debian aún no ha publicado los cambios de esa versión de un paquete; el control lo cuenta como aviso.
#[derive(Debug, thiserror::Error)]
#[error("Debian aún no ha publicado los cambios de esta versión")]
pub struct ChangesUnpublished;

/// La VM no puede arrancar por una carpeta compartida (se borró, falta `virtiofsd`); el control lo
/// traduce a 409.
#[derive(Debug, thiserror::Error)]
#[error("carpeta compartida {0}")]
pub struct FolderError(pub String);

/// Un contenedor no se puede crear o encender, y por qué; el control lo traduce a 409.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ContainerError(pub String);

/// Errores de imagen que el control traduce a códigos HTTP (se recuperan con `downcast_ref`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize)]
pub enum ImageError {
    #[error("nombre de imagen no válido")]
    InvalidName,
    #[error("la imagen ya existe")]
    AlreadyExists,
    #[error("la imagen supera el tamaño máximo")]
    TooLarge,
    #[error("el contenido no es una ISO (ISO 9660 o UDF)")]
    NotAnIso,
    #[error("{0}")]
    BadDisk(String),
}

/// Flujo bidireccional hacia el socket serie o VNC de una VM.
pub trait ConsoleStream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> ConsoleStream for T {}

#[async_trait::async_trait]
pub trait NodeApi: Send + Sync {
    async fn ensure_network(&self, net: &NetworkSpec) -> anyhow::Result<()>;
    /// Redes internas además de `default` (todas): crea las que faltan y quita las que sobran.
    async fn sync_networks(&self, nets: &[NetworkSpec]) -> anyhow::Result<()>;
    /// Reservas del DHCP de la red interna (todas: reemplaza las anteriores).
    async fn set_dhcp_hosts(&self, hosts: &[DhcpHost]) -> anyhow::Result<()>;
    /// Deja el cortafuegos de entrada de estas VMs (las demás, sin filtrar).
    async fn apply_firewall(&self, vms: &[VmFirewall]) -> anyhow::Result<()>;
    /// ¿Existe en el host un bridge con ese nombre? (red `lan` en modo puente).
    async fn bridge_exists(&self, name: &str) -> anyhow::Result<bool>;
    /// MAC → IPv4 que el host ha visto usar a cada VM (ARP); sirve en redes puente.
    async fn observed_ips(&self) -> anyhow::Result<HashMap<String, String>>;
    /// Desde cuándo está encendida y qué IPs ve su Guest Agent (si responde).
    async fn runtime_info(&self, id: Uuid) -> anyhow::Result<RuntimeInfo>;
    /// `true` la primera vez que se pregunta tras arrancar el host (no tras reiniciar Nidal).
    async fn host_just_booted(&self) -> anyhow::Result<bool>;
    /// Descarga el paquete de esa versión publicada y lanza su instalación (reinicia el servidor).
    async fn start_upgrade(&self, version: &str) -> anyhow::Result<()>;
    async fn list_images(&self) -> anyhow::Result<Vec<ImageInfo>>;
    /// Crea disco, seed (y VARS de OVMF si es UEFI).
    async fn create_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()>;
    async fn start(&self, spec: &InstanceSpec) -> anyhow::Result<()>;
    /// Apagado ACPI; error si el invitado no se apaga dentro de `timeout`.
    async fn shutdown(&self, id: Uuid, timeout: Duration) -> anyhow::Result<()>;
    async fn destroy(&self, id: Uuid) -> anyhow::Result<()>;
    async fn pause(&self, id: Uuid) -> anyhow::Result<()>;
    async fn resume(&self, id: Uuid) -> anyhow::Result<()>;
    /// Reinicio en seco, como el botón de reset: el invitado no se entera y QEMU sigue siendo el mismo.
    async fn reset(&self, id: Uuid) -> anyhow::Result<()>;
    /// Guarda la RAM de una VM en marcha con sus discos y la apaga. Si falla, la VM sigue en marcha.
    async fn hibernate(
        &self,
        spec: &InstanceSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Enciende una VM hibernada donde se quedó, con el hardware que tenía. Si falla, sigue hibernada.
    async fn wake(&self, id: Uuid) -> anyhow::Result<()>;
    /// Olvida la RAM de una VM hibernada, que queda apagada como tras un corte de corriente.
    async fn discard_hibernation(&self, id: Uuid) -> anyhow::Result<()>;
    /// Borra los archivos de la instancia.
    async fn delete_instance(&self, id: Uuid) -> anyhow::Result<()>;
    /// Para la VM y la suelta sin borrar sus discos, que ahora son de otro nodo: de un almacén compartido
    /// quita solo el enlace (docs/fase8-plan.md, D3); unos locales los aparta en `replaced/`.
    async fn release_instance(&self, id: Uuid) -> anyhow::Result<()>;
    /// Enlaza los discos que la VM ya tiene en su almacén compartido, sin crear ninguno.
    async fn adopt_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()>;
    /// Prepara la réplica de una VM para un nodo que ya tiene la `base` y devuelve lo que ocupa; 0 si no ha
    /// cambiado nada. Se lee con `read_vm_file` y se escribe en el destino con `write_vm_file`, con
    /// `REPLICA_PREFIX` delante de cada nombre.
    async fn replica_export(
        &self,
        id: Uuid,
        base: Option<Uuid>,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64>;
    /// Destino: prepara las huellas de los discos `slots` de la réplica que tiene, para compararlos sin
    /// llevarlos enteros. Se leen como sus ficheros, con `ReplicaManifest::SUMS` detrás.
    async fn replica_sums(
        &self,
        id: Uuid,
        slots: &[u8],
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Origen: con las huellas recibidas de la réplica `base`, quita de lo preparado lo que el destino ya
    /// tiene. Devuelve lo que ocupa ahora.
    async fn replica_reduce(
        &self,
        id: Uuid,
        base: Uuid,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64>;
    /// Origen: borra lo preparado y apunta lo que cambia solo desde la réplica `keep`.
    async fn replica_sent(&self, id: Uuid, keep: Option<Uuid>) -> anyhow::Result<()>;
    /// Destino: qué réplica entera de la VM tiene.
    async fn replica_mark(&self, id: Uuid) -> anyhow::Result<Option<Uuid>>;
    /// Destino: da por buena la réplica recibida.
    async fn replica_apply(&self, id: Uuid, progress: mpsc::Sender<Progress>)
    -> anyhow::Result<()>;
    /// Destino: convierte la réplica en la VM, apagada.
    async fn replica_adopt(
        &self,
        spec: &InstanceSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Destino: borra la réplica; si no la tiene no es un error.
    async fn replica_delete(&self, id: Uuid) -> anyhow::Result<()>;
    /// Destino de una migración en vivo: arranca la VM (ya adoptada) parada, esperando el estado,
    /// y devuelve el puerto TCP donde escucha.
    async fn start_incoming(&self, spec: &InstanceSpec) -> anyhow::Result<u16>;
    /// Origen: empieza a enviar la VM al destino que espera en `host:port`.
    async fn migrate_to(
        &self,
        id: Uuid,
        host: std::net::IpAddr,
        port: u16,
        limit: Limit,
    ) -> anyhow::Result<()>;
    /// Progreso de la migración que sale de este nodo.
    async fn migration_status(&self, id: Uuid) -> anyhow::Result<crate::MigrationStatus>;
    async fn observe(&self, id: Uuid) -> anyhow::Result<ObservedState>;
    async fn list_live(&self) -> anyhow::Result<Vec<Uuid>>;

    async fn host_info(&self) -> anyhow::Result<HostInfo>;
    async fn host_sample(&self) -> anyhow::Result<HostCounters>;
    async fn sample(&self, id: Uuid) -> anyhow::Result<VmCounters>;
    async fn open_console(
        &self,
        id: Uuid,
        kind: ConsoleKind,
    ) -> anyhow::Result<Box<dyn ConsoleStream>>;
    /// Si la VM no está viva, no hace nada (se aplica en el próximo start).
    async fn change_cdrom(&self, id: Uuid, slot: u8, iso: Option<&str>) -> anyhow::Result<()>;
    /// Guarda una ISO; los errores esperables son `ImageError`.
    async fn store_iso(
        &self,
        name: &str,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<u64>;
    async fn download_iso(
        &self,
        spec: &DownloadSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64>;
    /// Borra la imagen; si no existe no es un error.
    async fn delete_image(&self, name: &str) -> anyhow::Result<()>;
    /// Agranda el disco de una VM parada; `qemu-img` se niega a reducirlo.
    async fn resize_disk(&self, id: Uuid, size_gb: u32) -> anyhow::Result<()>;
    /// Crea el disco de datos vacío `disk<slot>.qcow2`; con la VM en marcha (virtio), se lo conecta.
    async fn create_data_disk(&self, id: Uuid, slot: u8, size_gb: u32) -> anyhow::Result<()>;
    /// Agranda un disco de datos, con la VM encendida o parada; nunca lo reduce.
    async fn resize_data_disk(&self, id: Uuid, slot: u8, size_gb: u32) -> anyhow::Result<()>;
    /// Borra el disco de datos; con la VM en marcha espera antes a que el invitado lo suelte. Si no
    /// existe no es un error.
    async fn delete_data_disk(&self, id: Uuid, slot: u8) -> anyhow::Result<()>;
    /// Pasa el disco de datos de `from` (VM y hueco) al hueco libre de `to`: dos VMs apagadas del mismo
    /// almacén. No copia nada.
    async fn give_data_disk(&self, from: (Uuid, u8), to: (Uuid, u8)) -> anyhow::Result<()>;
    /// Aplica las opciones que dice `spec` al disco `slot`; a una VM en marcha, solo los límites.
    async fn set_disk_options(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()>;
    /// Límite de CPU de una VM en marcha, en % de un núcleo; `None` lo quita. Parada, no hace nada:
    /// lo pone el arranque.
    async fn set_cpu_limit(&self, id: Uuid, percent: Option<u32>) -> anyhow::Result<()>;
    /// Cómo apagar esta VM en marcha si se apaga el nodo. Parada, no hace nada.
    async fn set_stop_plan(&self, id: Uuid, plan: StopPlan) -> anyhow::Result<()>;
    async fn usb_devices(&self) -> anyhow::Result<Vec<UsbDevice>>;
    async fn pci_devices(&self) -> anyhow::Result<Vec<PciDevice>>;
    /// ¿Puede compartir esa carpeta con una VM? El error dice por qué no.
    async fn check_folder(&self, path: &str) -> anyhow::Result<()>;
    /// Discos físicos, con su salud. Tarda lo que tarden en contestar, como mucho unos segundos.
    async fn host_disks(&self) -> anyhow::Result<Vec<HostDisk>>;
    /// Hace del disco `disk` un pool de volúmenes finos, `<name>/vms`. Se niega si no está vacío.
    async fn create_thin_pool(&self, disk: &str, name: &str) -> anyhow::Result<()>;
    /// Da al disco `disk` un sistema de ficheros con ese UUID. Se niega si no está vacío.
    async fn format_disk(&self, disk: &str, uuid: Uuid) -> anyhow::Result<()>;
    /// Quita el pool `<name>/vms` que hizo `create_thin_pool` y deja su disco vacío. Se niega si guarda algo.
    async fn remove_thin_pool(&self, name: &str) -> anyhow::Result<()>;
    /// Desmonta el almacén que hizo `format_disk` y deja su disco vacío. Se niega si guarda algo.
    async fn clear_disk_store(&self, name: &str, uuid: Uuid) -> anyhow::Result<()>;
    /// Monta como almacén de copias el sistema de ficheros con ese UUID, si no lo está ya.
    async fn mount_disk_store(&self, name: &str, uuid: Uuid) -> anyhow::Result<()>;
    /// Servicios de Nidal en el nodo, sin los de cada VM.
    async fn services(&self) -> anyhow::Result<Vec<Service>>;
    /// Reinicia uno de ellos sin tocar las VMs. El de Nidal se reinicia después de contestar.
    async fn restart_service(&self, name: &str) -> anyhow::Result<()>;
    /// Enciende o para uno de los que se pueden parar. Al reiniciar el equipo vuelve a como estaba.
    async fn set_service(&self, name: &str, on: bool) -> anyhow::Result<()>;
    /// El fichero `/etc/hosts`.
    async fn hosts_file(&self) -> anyhow::Result<String>;
    /// Lo cambia, ya comprobado, si sigue siendo `before`.
    async fn set_hosts_file(&self, before: &str, text: &str) -> anyhow::Result<()>;
    /// Enciende por la red el equipo con esa dirección MAC.
    async fn wake_host(&self, mac: &str) -> anyhow::Result<()>;
    /// La red del propio equipo.
    async fn host_network(&self) -> anyhow::Result<HostNetwork>;
    /// Qué cambiaría con esta red; el error dice por qué no vale.
    async fn preview_network(&self, new: &[NetIface]) -> anyhow::Result<NetPreview>;
    /// La pone a prueba (docs/fase64-plan.md): sin confirmarla, se deshace sola.
    async fn apply_network(&self, new: &[NetIface]) -> anyhow::Result<Trial>;
    /// Quién puede entrar en el propio equipo.
    async fn host_firewall(&self) -> anyhow::Result<HostFirewall>;
    /// Lo pone a prueba, como la red.
    async fn apply_host_firewall(&self, new: &HostFirewall) -> anyhow::Result<Trial>;
    /// Las últimas conexiones que rechazó.
    async fn access_log(&self) -> anyhow::Result<Vec<LogEntry>>;
    /// El cambio a prueba, o el último si se deshizo solo.
    async fn trial_status(&self) -> anyhow::Result<Option<TrialStatus>>;
    async fn trial(&self, op: &TrialOp) -> anyhow::Result<()>;
    /// Reinicia o apaga el equipo después de contestar; antes, systemd apaga las VMs en su orden.
    async fn power(&self, action: PowerAction) -> anyhow::Result<()>;
    /// Hora y DNS del equipo.
    async fn host_settings(&self) -> anyhow::Result<HostSettings>;
    /// Cambia lo que venga, ya comprobado.
    async fn set_host_settings(&self, new: &SetHostSettings) -> anyhow::Result<()>;
    /// Cómo entra root por SSH. `None` si el equipo no tiene servidor SSH.
    async fn host_ssh(&self) -> anyhow::Result<Option<HostSsh>>;
    async fn change_ssh(&self, change: &SshChange) -> anyhow::Result<()>;
    /// Actualizaciones de Debian pendientes, según la última vez que se miró.
    async fn host_updates(&self) -> anyhow::Result<HostUpdates>;
    /// Qué cambia en un paquete respecto al instalado. Lo descarga de Debian.
    async fn changelog(&self, package: &str) -> anyhow::Result<String>;
    /// Las busca o las instala, en segundo plano.
    async fn start_updates(&self, action: UpdateAction) -> anyhow::Result<()>;
    /// Las últimas 500 líneas del registro del equipo que cumplen el filtro, en orden.
    async fn log(&self, query: &LogQuery) -> anyhow::Result<Vec<LogEntry>>;
    /// Deja una VM en marcha con esos USB del nodo y ninguno más. Parada, no hace nada: los conecta el
    /// arranque.
    async fn set_usb(&self, id: Uuid, devices: &[String]) -> anyhow::Result<()>;
    /// Conecta una tarjeta de red adicional a una VM en marcha.
    async fn plug_nic(&self, id: Uuid, nic: &ExtraNic) -> anyhow::Result<()>;
    /// Quita la tarjeta adicional `slot` de una VM en marcha y espera a que el invitado la suelte. Si
    /// no la tiene no es un error.
    async fn unplug_nic(&self, id: Uuid, slot: u8) -> anyhow::Result<()>;
    /// Lleva la tarjeta `slot` al bridge que dice `spec`, con la VM encendida o parada. La principal de
    /// una imagen cloud recibe además un disco cloud-init con su red nueva.
    async fn move_nic(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()>;
    /// Rehace el disco cloud-init con lo que dice `spec`, con la VM encendida o parada: el invitado lo
    /// lee en su próximo arranque.
    async fn write_cloud_init(&self, spec: &InstanceSpec) -> anyhow::Result<()>;
    /// Aplica las opciones y la MAC que dice `spec` a la tarjeta `slot`. La MAC, solo con la VM parada.
    async fn set_nic_options(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()>;
    /// Añade vCPU, RAM o disco a una VM en marcha, sin reiniciarla.
    async fn resize_live(&self, id: Uuid, change: &LiveResize) -> anyhow::Result<()>;
    /// Instantánea de todos los discos, las variables UEFI y el TPM: crear y borrar valen en caliente; volver, solo con la VM
    /// apagada. Volver y borrar actúan sobre los discos que la tienen.
    async fn snapshot(&self, id: Uuid, op: SnapshotOp, name: &str) -> anyhow::Result<()>;
    /// Instantánea con la RAM de una VM en marcha, que se para mientras se escribe.
    async fn snapshot_ram(
        &self,
        spec: &InstanceSpec,
        name: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Vuelve a una instantánea con RAM: la VM, apagada, queda hibernada en aquel momento. `StaleRam`
    /// si su hardware ya no es el de entonces; no cambia nada.
    async fn revert_ram(&self, spec: &InstanceSpec, name: &str) -> anyhow::Result<()>;
    /// Recibe el fichero de un disco a importar (VMDK, OVA, VHDX...); devuelve su identificador.
    async fn stage_import(
        &self,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<Uuid>;
    /// Deja listo para montar un disco de datos recién creado de un contenedor.
    async fn format_data_disk(&self, id: Uuid, slot: u8) -> anyhow::Result<()>;
    /// Convierte el fichero recibido en la imagen qcow2 `name`; los errores esperables son `ImageError`.
    async fn import_disk(
        &self,
        token: Uuid,
        name: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Copia de todos los discos de la VM (encendida o apagada) en el almacén `store` (`local` es
    /// `backups/`; los demás, montados por NFS): el del sistema en `<file>` y los de datos al lado
    /// (`backup_disk_file`), con las variables UEFI y el TPM (`backup_state_file`); devuelve lo que
    /// ocupan. Con `chain` y la VM encendida, los discos con lo cambiado desde `chain.base` se apoyan
    /// en esa copia, y QEMU empieza a apuntar lo que cambia desde esta.
    #[allow(clippy::too_many_arguments)]
    async fn backup(
        &self,
        id: Uuid,
        store: &str,
        file: &str,
        chain: Option<&BackupChain>,
        skip: &[u8],
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64>;
    /// `true` si algún disco de la VM puede copiarse solo con lo cambiado desde `chain.base`.
    async fn has_backup_base(
        &self,
        id: Uuid,
        store: &str,
        chain: &BackupChain,
    ) -> anyhow::Result<bool>;
    /// Vuelve a los de la copia el disco del sistema y los de datos `data_disks` de una VM apagada;
    /// sus demás discos se quedan como están, sin instantáneas. Vuelven también las variables UEFI y
    /// el TPM si la copia los lleva.
    async fn restore_backup(
        &self,
        id: Uuid,
        store: &str,
        file: &str,
        data_disks: &[u8],
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Convierte un fichero de una copia en la imagen qcow2 `name`.
    async fn backup_to_image(
        &self,
        store: &str,
        file: &str,
        name: &str,
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Comprueba que los discos de una copia (el del sistema y `data_disks`), sus variables UEFI y su
    /// TPM están y no han cambiado. Dañada, `ImageError::BadDisk`; con otro error, no se sabe.
    async fn verify_backup(
        &self,
        store: &str,
        file: &str,
        data_disks: &[u8],
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Borra los ficheros de una copia; si no existen no es un error.
    async fn delete_backup(&self, store: &str, file: &str) -> anyhow::Result<()>;
    /// Monta por NFS el almacén de copias `name` (`servidor:export`) si no lo está ya.
    async fn mount_backup_store(
        &self,
        name: &str,
        server: &str,
        export: &str,
    ) -> anyhow::Result<()>;
    /// Da al nodo el almacén S3 `name` y sus claves. Si es nuevo o ha cambiado, falla si no se puede
    /// escribir y borrar en él.
    async fn set_s3_store(&self, name: &str, s3: &S3Store) -> anyhow::Result<()>;
    /// Proxy con el que el nodo sale a internet; `None`, ninguno.
    async fn set_proxy(&self, proxy: Option<&Proxy>) -> anyhow::Result<()>;
    /// Los que tiene montados o de los que tiene las claves (sin `local`), con lo que les cabe y lo que
    /// les queda, en bytes. Sin ello, un S3, que no lo dice, o un NFS que no contesta.
    async fn mounted_stores(&self) -> anyhow::Result<HashMap<String, Option<(u64, u64)>>>;
    /// Desmonta u olvida el almacén `name`; si no lo tenía no es un error.
    async fn unmount_backup_store(&self, name: &str) -> anyhow::Result<()>;
    /// Guarda el disco de una VM parada como imagen qcow2 plana.
    async fn clone_disk(
        &self,
        id: Uuid,
        image: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Mueve los discos de una VM apagada al almacén compartido `store` (montado en el nodo) o,
    /// con `None`, a la carpeta local del nodo.
    async fn move_disks(
        &self,
        id: Uuid,
        store: Option<&str>,
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Copia los discos, las variables UEFI y el TPM de la VM `src` a la VM `id`, ya creada en este nodo. El
    /// disco del sistema sigue apoyado en su imagen base; las instantáneas no se copian. Con `src`
    /// encendida, todos los discos son del mismo instante, sin pararla. Con `linked`, que exige
    /// `src` apagada, no copia los discos: los de `id` quedan apoyados en los de `src`.
    async fn clone_vm_files(
        &self,
        src: Uuid,
        id: Uuid,
        linked: bool,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()>;
    /// Abre un fichero (`is_vm_file`) de una VM apagada para copiarlo a otro nodo; devuelve su
    /// tamaño y su contenido. `disk0.qcow2` sale aplanado, sin disco base ni instantáneas.
    async fn read_vm_file(
        &self,
        id: Uuid,
        file: &str,
    ) -> anyhow::Result<(u64, Box<dyn AsyncRead + Send + Unpin>)>;
    /// Sustituye un fichero (`is_vm_file`) de una VM apagada ya creada en este nodo; devuelve los
    /// bytes escritos. Más de `max_bytes` es `ImageError::TooLarge`.
    async fn write_vm_file(
        &self,
        id: Uuid,
        file: &str,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<u64>;
    /// Abre el fichero de la imagen `name` para copiarla a otro nodo; devuelve su tamaño y su
    /// contenido. Si no existe es un error.
    async fn read_image(
        &self,
        name: &str,
    ) -> anyhow::Result<(u64, Box<dyn AsyncRead + Send + Unpin>)>;
}

/// Estado del TPM virtual, en la carpeta de la VM.
pub const TPM_STATE: &str = "tpm.state";

/// Variables UEFI con Secure Boot, aparte de las normales: ponerlo o quitarlo no pierde ninguna.
pub const SECURE_VARS: &str = "OVMF_VARS.ms.fd";

/// Lo que una VM guarda fuera de sus discos: las variables UEFI y el TPM. Cada una tiene solo los
/// ficheros que usa o ha usado.
pub const VM_STATE_FILES: [&str; 3] = ["OVMF_VARS.fd", SECURE_VARS, TPM_STATE];

/// Delante del nombre de un fichero de VM: el de su réplica.
pub const REPLICA_PREFIX: &str = "replica/";

/// Ficheros de una VM que se copian al migrarla: sus discos, las variables UEFI y el TPM.
pub fn is_vm_file(name: &str) -> bool {
    VM_STATE_FILES.contains(&name)
        || (0..=crate::MAX_DATA_DISKS).any(|slot| name == format!("disk{slot}.qcow2"))
}

/// Fichero de la copia `file` con el disco `slot`: el del sistema (0) es `file`; los de datos van
/// al lado, `<copia>.diskN.qcow2`.
pub fn backup_disk_file(file: &str, slot: u8) -> String {
    if slot == 0 {
        return file.to_owned();
    }
    let stem = file.strip_suffix(".qcow2").unwrap_or(file);
    format!("{stem}.disk{slot}.qcow2")
}

/// Fichero de la copia `file` con `state`, uno de `VM_STATE_FILES`: `<copia>.<state>`.
pub fn backup_state_file(file: &str, state: &str) -> String {
    let stem = file.strip_suffix(".qcow2").unwrap_or(file);
    format!("{stem}.{state}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_disk_of_a_backup_has_its_file() {
        assert_eq!(super::backup_disk_file("vm-1.qcow2", 0), "vm-1.qcow2");
        assert_eq!(super::backup_disk_file("vm-1.qcow2", 2), "vm-1.disk2.qcow2");
        assert_eq!(
            super::backup_state_file("vm-1.qcow2", super::TPM_STATE),
            "vm-1.tpm.state"
        );
    }

    #[test]
    fn vm_files_are_disks_uefi_vars_and_tpm_only() {
        for ok in [
            "disk0.qcow2",
            "disk3.qcow2",
            "OVMF_VARS.fd",
            "OVMF_VARS.ms.fd",
            "tpm.state",
        ] {
            assert!(super::is_vm_file(ok), "{ok}");
        }
        for bad in [
            "disk4.qcow2",
            "seed.iso",
            "../disk0.qcow2",
            "disk0.qcow2/x",
            "",
        ] {
            assert!(!super::is_vm_file(bad), "{bad}");
        }
    }
}
