//! Tipos de dominio: DTO de la API y especificaciones que recibe el agente.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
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
    /// Apagada, con su RAM guardada en el disco.
    Hibernated,
    Error,
}

impl ObservedState {
    /// QEMU no está en marcha. Solo con `Stopped` se pueden cambiar los discos o el hardware.
    pub fn is_off(self) -> bool {
        matches!(self, Self::Stopped | Self::Hibernated)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    #[default]
    Qcow2,
    Iso,
    /// Plantilla de contenedor: un qcow2 con el sistema ya extraído.
    Container,
}

/// Cómo acaba el nombre de una plantilla de contenedor.
pub const CONTAINER_SUFFIX: &str = ".ct";

/// Lo que un contenedor tiene y una VM no.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct ContainerConfig {
    /// Contenedores dentro del contenedor; también lo necesitan los systemd recientes. Por defecto sí.
    pub nesting: bool,
    /// Memoria de intercambio del nodo que puede usar, además de su RAM.
    pub swap_mb: u32,
    /// IPv6: fija con prefijo, `none` para no tener, o `null` para la que dé la red.
    pub ip6: Option<String>,
    /// Puerta de enlace de la IPv6 fija.
    pub gateway6: Option<String>,
    /// Servidores DNS, hasta tres; vacío, los de la red.
    pub dns: Vec<String>,
    /// Dominio de búsqueda.
    pub search: Option<String>,
}

impl Default for ContainerConfig {
    fn default() -> Self {
        Self {
            nesting: true,
            swap_mb: 512,
            ip6: None,
            gateway6: None,
            dns: vec![],
            search: None,
        }
    }
}

/// Cuerpo de `POST /api/containers`.
#[derive(Clone, Deserialize, ToSchema)]
pub struct CreateContainerRequest {
    pub name: Option<String>,
    /// Plantilla: una imagen con formato `container`.
    pub template: String,
    pub vcpus: u32,
    /// Desde 64.
    pub memory_mb: u32,
    /// Por defecto 8.
    pub disk_gb: Option<u32>,
    /// Contraseña de root, de 5 a 128 caracteres. Hace falta esta o alguna clave SSH. No se guarda.
    #[serde(default)]
    pub password: Option<String>,
    /// Claves SSH de root. Con ellas se instala el servidor SSH en el primer arranque (necesita Internet).
    #[serde(default)]
    pub ssh_keys: Vec<String>,
    /// Por defecto `default`, la interna con NAT.
    #[serde(default)]
    pub network: Option<String>,
    /// IP fija con prefijo, solo en una red puente; con `gateway`. Sin ella, por DHCP.
    #[serde(default)]
    pub ip: Option<String>,
    #[serde(default)]
    pub gateway: Option<String>,
    #[serde(default)]
    pub config: ContainerConfig,
    #[serde(default)]
    pub node: Option<String>,
    /// Almacén de su disco, como el de una VM.
    #[serde(default)]
    pub store: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Encenderlo al arrancar el host; por defecto sí.
    #[serde(default)]
    pub autostart: Option<bool>,
    #[serde(default)]
    pub start_order: Option<u32>,
    /// Encenderlo al terminar de crearlo; por defecto sí.
    #[serde(default)]
    pub start: Option<bool>,
    #[serde(default)]
    pub number: Option<u32>,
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
    /// Con una imagen cloud deben venir claves; con una ISO se ignoran.
    #[serde(default)]
    pub ssh_keys: Vec<String>,
    /// ISO opcional para la segunda unidad de CD (p. ej. virtio-win).
    #[serde(default)]
    pub extra_iso: Option<String>,
    /// Red: `default` (interna con NAT y DHCP de Nidal, por defecto) o `lan` (puente a la red física).
    #[serde(default)]
    pub network: Option<String>,
    /// IP fija con prefijo (p. ej. `192.168.1.50/24`), solo en una red puente; con `gateway`.
    /// Sin ella la VM pide la IP por DHCP al router.
    #[serde(default)]
    pub ip: Option<String>,
    #[serde(default)]
    pub gateway: Option<String>,
    /// Encenderla al arrancar el host; por defecto sí.
    #[serde(default)]
    pub autostart: Option<bool>,
    /// Por defecto virtio; SATA para discos importados sin drivers virtio (Windows de VMware).
    #[serde(default)]
    pub disk_bus: Option<DiskBus>,
    /// Por defecto virtio; e1000 o vmxnet3 para sistemas sin drivers virtio.
    #[serde(default)]
    pub nic_model: Option<NicModel>,
    /// Nodo donde crearla; sin él, el de más memoria libre que tenga la imagen.
    #[serde(default)]
    pub node: Option<String>,
    /// Almacén NFS (`GET /api/backup-stores`) o pool de volúmenes finos del nodo
    /// (`GET /api/thin-pools`) donde guardar los discos; sin él, el disco local del nodo. Con
    /// discos compartidos (NFS) la VM se puede migrar sin copiarlos.
    #[serde(default)]
    pub store: Option<String>,
    /// Modelo de CPU (`GET`: uno de `host`, `qemu64`, `Nehalem`, `Haswell-noTSX`, `EPYC`); por defecto
    /// `host`. Uno genérico permite migrar en vivo entre nodos con CPUs distintas.
    #[serde(default)]
    pub cpu: Option<String>,
    /// TPM 2.0 virtual; por defecto no.
    #[serde(default)]
    pub tpm: bool,
    /// Secure Boot con las claves de Microsoft; exige `firmware: uefi`. Por defecto no.
    #[serde(default)]
    pub secure_boot: bool,
    /// Instalar `qemu-guest-agent` en el primer arranque, con cloud-init (necesita Internet); por
    /// defecto sí. Sin claves o desde una ISO no hay cloud-init y no cuenta.
    #[serde(default)]
    pub guest_agent: Option<bool>,
    /// Encenderla al terminar de crearla; por defecto sí.
    #[serde(default)]
    pub start: Option<bool>,
    /// Orden de arranque con el host: menor antes; por defecto 0.
    #[serde(default)]
    pub start_order: Option<u32>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Alta disponibilidad; al crearla exige los discos en un almacén compartido (`store`). Por defecto no.
    #[serde(default)]
    pub ha: bool,
    /// Discos de datos, vacíos: como mucho 3.
    #[serde(default)]
    pub data_disks: Vec<AddDiskRequest>,
    /// Tarjetas de red además de la principal: como mucho 7.
    #[serde(default)]
    pub extra_nics: Vec<AddNicRequest>,
    /// Dar a la VM la hora local del nodo en vez de UTC, como espera Windows. Por defecto no.
    #[serde(default)]
    pub rtc_local: bool,
    /// Segundos que tiene el sistema de la VM para apagarse cuando se le pide; de 10 a 300, por defecto 30.
    #[serde(default)]
    pub shutdown_timeout: Option<u32>,
    /// Número corto, uno libre desde 100; sin él, el siguiente al más alto que se ha usado.
    #[serde(default)]
    pub number: Option<u32>,
}

/// Los números de VM que se pueden pedir.
pub const VM_NUMBERS: std::ops::RangeInclusive<u32> = 100..=999_999_999;

/// Cuerpo de `PATCH /api/instances/{id}`: lo que falte no cambia. Con la VM encendida solo se
/// puede aumentar (la RAM en múltiplos de 128 MiB); para reducir CPU o RAM hay que apagarla.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UpdateInstanceRequest {
    /// Nombre nuevo, en cualquier estado de la VM; el del sistema instalado no cambia.
    pub name: Option<String>,
    pub vcpus: Option<u32>,
    pub memory_mb: Option<u32>,
    /// Solo puede crecer: reducir un disco rompería el sistema de ficheros del invitado.
    pub disk_gb: Option<u32>,
    /// Notas libres (cualquier estado de la VM).
    pub notes: Option<String>,
    /// Reemplaza todas las etiquetas.
    pub tags: Option<Vec<String>>,
    /// Encenderla al arrancar el host.
    pub autostart: Option<bool>,
    /// Orden de arranque con el host: menor antes.
    pub start_order: Option<u32>,
    /// Al arrancar el host, segundos que se espera desde que se enciende esta VM hasta encender la
    /// siguiente del mismo nodo; de 0 a 3600.
    pub start_delay: Option<u32>,
    /// Segundos que tiene el sistema de la VM para apagarse cuando se le pide; de 10 a 300.
    pub shutdown_timeout: Option<u32>,
    /// Protección contra borrado.
    pub protection: Option<bool>,
    /// Alta disponibilidad: solo con discos compartidos y la VM apagada.
    pub ha: Option<bool>,
    /// Modelo de CPU; solo con la VM apagada.
    pub cpu: Option<String>,
    /// TPM 2.0 virtual; solo con la VM apagada. Quitarlo no borra sus claves.
    pub tpm: Option<bool>,
    /// Secure Boot; solo con la VM apagada y con firmware UEFI.
    pub secure_boot: Option<bool>,
    /// Tarjeta gráfica; solo con la VM apagada.
    pub display: Option<Display>,
    /// Devolver al nodo la RAM que el invitado tiene libre; solo con la VM apagada.
    pub balloon: Option<bool>,
    /// Límite de CPU en % de un núcleo (150, núcleo y medio), de 10 a 6400; 0 lo quita. Cambia en marcha.
    pub cpu_limit: Option<u32>,
    /// Dar a la VM la hora local del nodo en vez de UTC; solo con la VM apagada.
    pub rtc_local: Option<bool>,
    /// Orden de arranque: `disk0` a `disk3`, `cd0`, `cd1` y `net0` a `net7`; los que falten van detrás.
    /// Vacía, el de siempre (`disk0`, `cd0`). Solo con la VM apagada.
    pub boot_order: Option<Vec<String>>,
    /// Los USB del nodo que usa la VM, hasta 3: `fabricante:producto` (046d:c31c) o `bus-puerto` (1-2.3).
    /// Reemplaza la lista entera y cambia en marcha. Añadir uno exige también Sys.Modify.
    pub usb: Option<Vec<String>>,
    /// Carpetas compartidas de su nodo que usa la VM, hasta 4. Reemplaza la lista entera; solo con la VM
    /// apagada. Añadir una, o dejar escribir en ella, exige también Sys.Modify.
    pub folders: Option<Vec<FolderUse>>,
    /// Plantilla: no se enciende y sirve para clonar; solo con la VM apagada.
    pub template: Option<bool>,
    /// Solo en un contenedor: reemplaza lo suyo. El intercambio cambia en marcha; lo demás, al encenderlo otra vez.
    pub container: Option<ContainerConfig>,
}

impl UpdateInstanceRequest {
    /// ¿Cambia CPU, RAM o disco? (lo demás se puede cambiar en cualquier estado).
    pub fn changes_resources(&self) -> bool {
        self.vcpus.is_some() || self.memory_mb.is_some() || self.disk_gb.is_some()
    }
}

/// Usuario y claves que cloud-init pone en la VM. Sin claves, la VM no usa cloud-init.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CloudInit {
    pub user: String,
    pub ssh_keys: Vec<String>,
}

/// Instancia tal como la devuelve la API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Instance {
    pub id: Uuid,
    /// Número corto, único en todo el centro de datos; vale donde se pide el UUID o el nombre.
    pub number: u32,
    pub name: String,
    pub vcpus: u32,
    pub memory_mb: u32,
    pub disk_gb: u32,
    pub firmware: Firmware,
    pub image: String,
    pub image_format: ImageFormat,
    /// Dos ranuras de CD (nombres de ISO); `null` si está vacía.
    pub cdroms: Vec<Option<String>>,
    pub mac: String,
    /// IP de la VM; `null` en una red puente si aún no se ha visto tráfico suyo.
    pub ip: Option<String>,
    /// De dónde sale `ip`; `null` si no hay IP.
    pub ip_source: Option<IpSource>,
    /// Prefijo y puerta de enlace de una IP fija (asignada o estática), para configurarla a mano.
    pub ip_prefix: Option<u8>,
    pub gateway: Option<String>,
    pub network: String,
    pub desired_state: DesiredState,
    pub observed_state: ObservedState,
    pub notes: String,
    pub tags: Vec<String>,
    pub autostart: bool,
    pub start_order: u32,
    /// Segundos de espera, al arrancar el host, antes de encender la siguiente.
    pub start_delay: u32,
    /// Segundos que tiene el sistema de la VM para apagarse.
    pub shutdown_timeout: u32,
    /// Protegida contra borrado: no se puede borrar ni quitarle discos.
    pub protection: bool,
    pub disk_bus: DiskBus,
    pub nic_model: NicModel,
    /// La tarjeta principal tiene el cable desconectado.
    pub nic_link_down: bool,
    /// Límite de la tarjeta principal en Mbit/s, en cada sentido; `null`, sin límite.
    pub nic_rate_mbit: Option<u32>,
    /// Tarjetas de red además de la principal.
    pub extra_nics: Vec<ExtraNicView>,
    /// Discos de datos; entran en instantáneas y copias, como el del sistema.
    pub data_disks: Vec<DataDiskView>,
    /// Opciones del disco del sistema.
    pub disk_options: DiskOptions,
    /// CPU y RAM que tiene la VM en marcha (`null` si está apagada). Si difieren de `vcpus` y
    /// `memory_mb`, el cambio está pendiente y se aplica al apagarla y encenderla.
    pub booted_vcpus: Option<u32>,
    pub booted_memory_mb: Option<u32>,
    /// Id del nodo donde vive (`local` en el nodo del plano de control).
    pub node: String,
    /// Nombre de ese nodo: quien no puede ver los nodos solo lo recibe aquí.
    pub node_name: String,
    /// Almacén de sus discos: `local` (el disco del nodo) o un NFS compartido.
    pub store: String,
    /// Alta disponibilidad: si su nodo cae, se enciende en otro.
    pub ha: bool,
    /// ¿Se copian sus discos a otro nodo cada poco? (`/api/replicas`)
    pub replicated: bool,
    /// Modelo de CPU (`host` = la del nodo).
    pub cpu: String,
    /// TPM 2.0 virtual.
    pub tpm: bool,
    /// Secure Boot.
    pub secure_boot: bool,
    pub display: Display,
    /// Devuelve al nodo la RAM que el invitado tiene libre.
    pub balloon: bool,
    /// Límite de CPU en % de un núcleo; `null`, sin límite.
    pub cpu_limit: Option<u32>,
    /// El reloj de la VM va en la hora local del nodo, no en UTC.
    pub rtc_local: bool,
    /// Orden de arranque; vacío, el disco del sistema y el CD 0.
    pub boot_order: Vec<String>,
    /// USB del nodo que usa: `fabricante:producto` o `bus-puerto`.
    pub usb: Vec<String>,
    /// Carpetas compartidas de su nodo que usa. Dentro: `mount -t virtiofs <name> <carpeta>`.
    pub folders: Vec<FolderUse>,
    /// Plantilla: no se enciende; sirve de origen para clonar.
    pub template: bool,
    /// Clon enlazado: la plantilla en cuyos discos se apoyan los suyos.
    pub linked_to: Option<Uuid>,
    /// Es un contenedor, con lo suyo; `null` en una VM.
    pub container: Option<ContainerConfig>,
}

/// Tarjeta de red adicional de una VM (la principal va en los campos de `Instance`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ExtraNicView {
    /// 1 a 7: orden dentro de la VM (la principal es la 0).
    pub slot: u8,
    pub network: String,
    pub mac: String,
    /// Asignada por Nidal en la red NAT; en la red lan la da el router por DHCP.
    pub ip: Option<String>,
    pub model: NicModel,
    /// Con el cable desconectado.
    pub link_down: bool,
    /// Límite en Mbit/s, en cada sentido; `null`, sin límite.
    pub rate_mbit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DataDiskView {
    /// 1 a 3 (el 0 es el disco del sistema).
    pub slot: u8,
    pub size_gb: u32,
    #[serde(default)]
    pub options: DiskOptions,
}

/// Cuándo da QEMU por escrito un dato y si pasa por la memoria del nodo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DiskCache {
    /// Por la memoria del nodo; llega al disco cuando el invitado lo pide.
    #[default]
    Writeback,
    /// Directo al disco, sin la memoria del nodo.
    None,
    /// Se lee de la memoria del nodo y cada escritura espera al disco.
    Writethrough,
    /// Sin la memoria del nodo y cada escritura espera al disco.
    Directsync,
}

/// Opciones de un disco. Lo que falte, por defecto.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct DiskOptions {
    pub cache: DiskCache,
    /// Devolver al nodo el espacio que el invitado libera.
    pub discard: bool,
    /// Que el invitado lo vea como SSD; solo con el bus SATA.
    pub ssd: bool,
    /// Entra en las copias de seguridad; el del sistema, siempre.
    pub backup: bool,
    /// Límites, en MB por segundo (1 a 100000); `null`, sin límite.
    pub read_mbps: Option<u32>,
    pub write_mbps: Option<u32>,
    /// Límites, en operaciones por segundo (1 a 1000000); `null`, sin límite.
    pub read_iops: Option<u32>,
    pub write_iops: Option<u32>,
    /// En un disco de datos de un contenedor, la carpeta donde se monta. En una VM no hay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount: Option<String>,
    /// En un disco de datos de un contenedor, montarlo sin poder escribir.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

impl Default for DiskOptions {
    fn default() -> Self {
        Self {
            cache: DiskCache::default(),
            discard: true,
            ssd: false,
            backup: true,
            read_mbps: None,
            write_mbps: None,
            read_iops: None,
            write_iops: None,
            mount: None,
            read_only: false,
        }
    }
}

impl DiskOptions {
    /// ¿Se diferencian solo en lo que cambia con la VM en marcha?
    pub fn same_device(&self, other: &Self) -> bool {
        (self.cache, self.discard, self.ssd) == (other.cache, other.discard, other.ssd)
            && (&self.mount, self.read_only) == (&other.mount, other.read_only)
    }
}

/// Las opciones del disco `slot` en una lista que solo lleva las de los que no van por defecto.
pub fn disk_options_at(all: &[(u8, DiskOptions)], slot: u8) -> DiskOptions {
    let found = all.iter().find(|(s, _)| *s == slot);
    found.map(|(_, o)| o.clone()).unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AddDiskRequest {
    /// 1 a 2048.
    pub size_gb: u32,
    /// Solo en un contenedor, y obligatoria: la carpeta donde se monta, como `/srv/datos`.
    #[serde(default)]
    pub mount: Option<String>,
    /// Solo en un contenedor.
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct GiveDiskRequest {
    /// UUID o nombre de la VM que se queda con el disco.
    pub to: String,
}

/// Lo que falte no cambia.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ChangeDiskRequest {
    /// Tamaño nuevo, 1 a 2048; nunca menor que el actual.
    pub size_gb: Option<u32>,
    /// Reemplaza todas las opciones. La caché, el espacio libre y SSD, solo con la VM apagada.
    pub options: Option<DiskOptions>,
}

/// Como mucho 3 discos de datos: con SATA, el AHCI de q35 tiene 6 puertos (2 CD y el sistema).
pub const MAX_DATA_DISKS: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AddNicRequest {
    /// Red: `default` (NAT) o `lan`.
    pub network: String,
    #[serde(default)]
    pub model: NicModel,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ChangeNicRequest {
    /// Red en la que queda: `default` (NAT) o `lan`.
    pub network: String,
    /// IP fija con prefijo (`192.168.1.50/24`), solo en `lan` y en la tarjeta principal. Sin ella, por DHCP.
    pub ip: Option<String>,
    /// Puerta de enlace de la IP fija.
    pub gateway: Option<String>,
    /// Desconectar el cable (`true`) o conectarlo; sin él, no cambia.
    pub link_down: Option<bool>,
    /// Límite de velocidad en Mbit/s, en cada sentido: 1 a 100000, o 0 para quitarlo; sin él, no cambia.
    pub rate_mbit: Option<u32>,
    /// MAC nueva (`52:54:00:12:34:56`), con la VM apagada; sin ella, no cambia.
    pub mac: Option<String>,
}

/// Datos en vivo de una VM encendida (`GET /api/instances/{id}/runtime`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RuntimeInfo {
    /// Cuándo arrancó (segundos Unix); `null` si está apagada.
    pub started_at: Option<i64>,
    /// ¿Respondió el QEMU Guest Agent del invitado?
    pub guest_agent: bool,
    /// IPs que el Guest Agent ve en el invitado (IPv4 e IPv6, sin las de loopback).
    pub guest_ips: Vec<String>,
}

/// Estado de una migración en vivo, según `query-migrate` de QEMU en el origen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationStatus {
    /// `none`, `setup`, `active`, `completed`, `failed`, `cancelled`...
    pub status: String,
    /// Bytes de RAM enviados y total de RAM del invitado.
    pub transferred: u64,
    pub total: u64,
    /// Motivo del fallo, si QEMU lo da.
    pub error: Option<String>,
}

/// Una acción sobre una VM, para su historial.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InstanceEvent {
    /// Segundos Unix.
    pub at: i64,
    pub action: String,
    /// `null` si la hizo Nidal solo (autoarranque, apagado desde el invitado).
    pub user: Option<String>,
    /// `null` si salió bien.
    pub error: Option<String>,
    /// Lo que tardó, en milisegundos; `null` si no se sabe.
    pub ms: Option<i64>,
    /// Tarea que la hizo, si fue una y puedes verla: ahí está su registro.
    pub task_id: Option<String>,
}

/// Origen de la IP de una instancia.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum IpSource {
    /// La reservó Nidal en su red interna (fija).
    Assigned,
    /// IP fija elegida al crear la VM en una red puente.
    Static,
    /// Vista en el tráfico de la VM (la dio el DHCP del router; puede cambiar).
    Observed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NicSpec {
    pub mac: String,
    /// IP con prefijo, p. ej. `10.77.0.2/24`; `None` en una red puente (la IP llega por DHCP).
    pub ip_cidr: Option<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    pub bridge: String,
    #[serde(default)]
    pub options: NicOptions,
}

/// Lo que cambia en una tarjeta de red sin que la VM se reinicie, además de su red.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NicOptions {
    pub link_down: bool,
    /// Mbit/s en cada sentido.
    pub rate_mbit: Option<u32>,
}

/// Con la VM encendida la RAM crece en bloques de este tamaño (Linux la añade en bloques de 128 MiB).
pub const MEM_STEP_MB: u32 = 128;

/// Valores nuevos (solo los que aumentan) para una VM en marcha.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveResize {
    pub vcpus: Option<u32>,
    pub memory_mb: Option<u32>,
    pub disk_gb: Option<u32>,
    /// Solo en un contenedor, que también admite reducir lo demás.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_mb: Option<u32>,
}

/// Cómo se apaga una VM cuando se apaga su nodo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopPlan {
    /// El orden de arranque: al apagar, al revés.
    pub order: u32,
    /// Lo que se espera a su sistema antes de cortarla.
    pub secs: u32,
}

impl Default for StopPlan {
    fn default() -> Self {
        StopPlan { order: 0, secs: 30 }
    }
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
    pub image_format: ImageFormat,
    pub disk_gb: u32,
    pub nic: NicSpec,
    pub user: String,
    pub ssh_keys: Vec<String>,
    /// Nombres de ISO en las dos unidades de CD.
    pub cdroms: [Option<String>; 2],
    pub disk_bus: DiskBus,
    pub nic_model: NicModel,
    #[serde(default)]
    pub extra_nics: Vec<ExtraNic>,
    /// Huecos (1 a 3) de los discos de datos: `disk<N>.qcow2` en el directorio de la VM.
    #[serde(default)]
    pub data_disks: Vec<u8>,
    /// Los de `data_disks` que van en un puerto PCIe propio (con virtio, se quitan en caliente); los
    /// demás son anteriores a la v0.20 y siguen en el bus raíz.
    #[serde(default)]
    pub port_disks: Vec<u8>,
    /// Por hueco (0, el del sistema), las opciones de los discos que no las llevan por defecto.
    #[serde(default)]
    pub disk_options: Vec<(u8, DiskOptions)>,
    /// Almacén NFS con los ficheros de la VM, o pool de volúmenes finos (`grupo/pool`) con sus
    /// discos; `None`, el disco local del nodo.
    #[serde(default)]
    pub store: Option<String>,
    /// Alta disponibilidad: el agente la cerca (la destruye) si pierde el contacto con el control.
    #[serde(default)]
    pub ha: bool,
    /// Modelo de CPU de QEMU; `None`, `host`.
    #[serde(default)]
    pub cpu: Option<String>,
    /// TPM 2.0 virtual, con su estado en `TPM_STATE`.
    #[serde(default)]
    pub tpm: bool,
    /// Secure Boot, con sus variables UEFI en `SECURE_VARS`.
    #[serde(default)]
    pub secure_boot: bool,
    #[serde(default)]
    pub display: Display,
    /// Dispositivo de balón con `free-page-reporting`.
    #[serde(default)]
    pub balloon: bool,
    /// % de un núcleo.
    #[serde(default)]
    pub cpu_limit: Option<u32>,
    #[serde(default)]
    pub usb: Vec<String>,
    #[serde(default)]
    pub folders: Vec<VmFolder>,
    #[serde(default)]
    pub rtc_local: bool,
    #[serde(default)]
    pub boot_order: Vec<String>,
    /// cloud-init instala `qemu-guest-agent` en el primer arranque.
    #[serde(default)]
    pub guest_agent: bool,
    /// Es un contenedor y no una VM. A un nodo se le manda con `Call::CreateContainer` y `Call::StartContainer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<ContainerConfig>,
    /// Solo al crear un contenedor: el resumen de la contraseña de root. No se guarda en ningún sitio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_hash: Option<String>,
}

/// Tarjeta adicional tal como la necesita el agente.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraNic {
    pub slot: u8,
    pub mac: String,
    pub bridge: String,
    pub model: NicModel,
    /// En un puerto PCIe propio (se quita en caliente); `false`, en el bus raíz, como antes de la v0.21.
    #[serde(default)]
    pub port: bool,
    #[serde(default)]
    pub options: NicOptions,
}

impl InstanceSpec {
    /// Bridge y opciones de la tarjeta `slot` (0, la principal).
    pub fn nic_at(&self, slot: u8) -> Option<(&str, NicOptions)> {
        if slot == 0 {
            return Some((&self.nic.bridge, self.nic.options));
        }
        let nic = self.extra_nics.iter().find(|n| n.slot == slot)?;
        Some((&nic.bridge, nic.options))
    }

    /// Nombre del tap: `nv` + 12 hex del id (14 caracteres, bajo el límite de 15 de IFNAMSIZ).
    pub fn tap_name(&self) -> String {
        tap_name(self.id)
    }

    pub fn unit_name(&self) -> String {
        unit_name(self.id)
    }

    /// Imagen cloud con claves: lleva disco cloud-init. Sin claves (p. ej. un disco importado de
    /// VMware) arranca tal cual.
    pub fn uses_cloud_init(&self) -> bool {
        self.image_format == ImageFormat::Qcow2 && !self.ssh_keys.is_empty()
    }
}

pub fn tap_name(id: Uuid) -> String {
    format!("nv{}", &id.simple().to_string()[..12])
}

/// Tap de la tarjeta `slot`: la 0 es `tap_name`; las demás le añaden un dígito (15 caracteres,
/// el máximo de IFNAMSIZ).
pub fn nic_tap_name(id: Uuid, slot: u8) -> String {
    match slot {
        0 => tap_name(id),
        s => format!("{}{s}", tap_name(id)),
    }
}

/// Como mucho 7 tarjetas extra: el dígito del tap va de 1 a 7.
pub const MAX_EXTRA_NICS: u8 = 7;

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
    /// DNS que el DHCP anuncia a las VMs.
    pub dns: Vec<String>,
}

/// Principio del nombre del bridge de las redes internas que se crean aparte de `default`.
pub const NAT_BRIDGE_PREFIX: &str = "nidaln";

/// Bridge de la red interna `id`: no se reutiliza al borrarla y crear otra.
pub fn nat_bridge(id: Uuid) -> String {
    format!("{NAT_BRIDGE_PREFIX}{:08x}", id.as_fields().0)
}

/// Reserva de DHCP: la IP que la IPAM dio a una MAC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DhcpHost {
    pub mac: String,
    pub ip: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ImageInfo {
    pub name: String,
    #[schema(value_type = String)]
    pub path: PathBuf,
    pub size_bytes: u64,
    pub format: ImageFormat,
}

/// Tipo de consola de una VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ConsoleKind {
    Serial,
    Vnc,
}

/// Contadores acumulados de una VM (las tasas las calcula el control).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct VmCounters {
    pub cpu_usec: u64,
    pub mem_bytes: u64,
    pub disk_rd_bytes: u64,
    pub disk_wr_bytes: u64,
    pub net_rx_bytes: u64,
    pub net_tx_bytes: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct HostCounters {
    pub cpu_busy_ticks: u64,
    pub cpu_total_ticks: u64,
    pub mem_total: u64,
    pub mem_available: u64,
    pub disk_total: u64,
    pub disk_available: u64,
    pub load1: f64,
    /// CPUs del host; 0 si su agente es anterior a la v0.44.
    #[serde(default)]
    pub cpus: u32,
    /// Segundos que lleva encendido el host; 0 si su agente es anterior a la v0.44.
    #[serde(default)]
    pub uptime_secs: u64,
    /// Lo que sigue es 0 si su agente es anterior a la v0.49. Ticks esperando al disco.
    #[serde(default)]
    pub iowait_ticks: u64,
    #[serde(default)]
    pub load5: f64,
    #[serde(default)]
    pub load15: f64,
    #[serde(default)]
    pub swap_total: u64,
    #[serde(default)]
    pub swap_free: u64,
    /// Bytes de sus tarjetas físicas.
    #[serde(default)]
    pub net_rx_bytes: u64,
    #[serde(default)]
    pub net_tx_bytes: u64,
    /// `null` si el kernel no la mide o el agente es anterior a la v0.63.
    #[serde(default)]
    pub pressure: Option<Pressure>,
}

/// Qué parte de los últimos 10 segundos, en %, hubo algo parado por falta de un recurso (PSI de Linux). Con `_full`,
/// estaba parado todo a la vez.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Pressure {
    pub cpu: f64,
    pub io: f64,
    pub io_full: f64,
    pub memory: f64,
    pub memory_full: f64,
}

/// Tarjeta de red física de un nodo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostNic {
    pub name: String,
    pub mac: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostInfo {
    pub hostname: String,
    pub cpus: u32,
    pub kernel: String,
    pub qemu_version: String,
    pub agent_version: String,
    /// `null`: el nodo del control, que no se cerca, o un agente anterior a la v0.37.
    #[serde(default)]
    pub watchdog: Option<WatchdogState>,
    /// Pools de volúmenes finos de LVM activos; ninguno en un agente anterior a la v0.41.
    #[serde(default)]
    pub thin_pools: Vec<ThinPool>,
    /// Modelo de la CPU; vacío si no se sabe o el agente es anterior a la v0.49.
    #[serde(default)]
    pub cpu_model: String,
    /// Zócalos con CPU; 0 si no se sabe.
    #[serde(default)]
    pub sockets: u32,
    /// Arrancó con UEFI; `false`, con BIOS; `null`, un agente anterior a la v0.49.
    #[serde(default)]
    pub uefi: Option<bool>,
    /// Tiene `/dev/kvm`; sin él no puede encender VMs. `null`, un agente anterior a la v0.57.2.
    #[serde(default)]
    pub kvm: Option<bool>,
    /// Tarjetas físicas; ninguna en un agente anterior a la v0.63.
    #[serde(default)]
    pub nics: Vec<HostNic>,
}

/// Pool de volúmenes finos de LVM de un nodo.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ThinPool {
    /// `grupo/pool`: lo que se pone en `store`.
    pub name: String,
    /// Bytes.
    pub size: u64,
    /// Bytes que quedan hasta que se llenen los datos o los metadatos, lo que llegue antes.
    pub free: u64,
    /// Lo que sigue es 0 en un agente anterior a la v0.63. Bytes con datos.
    #[serde(default)]
    pub used: u64,
    /// Bytes para los metadatos, y los usados. Si se llenan, el pool deja de admitir cambios.
    #[serde(default)]
    pub meta_size: u64,
    #[serde(default)]
    pub meta_used: u64,
    /// Discos de VMs que hay en él.
    #[serde(default)]
    pub volumes: u32,
}

/// Disco físico de un nodo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostDisk {
    /// `/dev/sda`.
    pub path: String,
    pub model: Option<String>,
    pub serial: Option<String>,
    /// En bytes.
    pub size: u64,
    /// Gira: no es un SSD.
    pub rotational: bool,
    /// `sata`, `nvme`, `usb`...
    pub bus: Option<String>,
    /// Tabla de particiones: `gpt` o `dos`.
    pub table: Option<String>,
    /// Dónde está montado, `swap`, `LVM`, `RAID` o `ZFS`.
    pub uses: Vec<String>,
    /// Sin particiones ni datos reconocibles.
    pub empty: bool,
    /// `None` si no la dice: un disco virtual, tras un RAID por hardware o dormido.
    pub health: Option<DiskHealth>,
}

/// Lo que un disco dice de sí mismo (S.M.A.R.T.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiskHealth {
    /// `false`: el disco avisa de que falla o va a fallar.
    pub passed: Option<bool>,
    /// En °C.
    pub temperature: Option<i64>,
    /// Horas encendido.
    pub hours: Option<u64>,
    /// Vida gastada de un SSD, en %; puede pasar de 100.
    pub wear_pct: Option<u64>,
    pub values: Vec<SmartValue>,
}

/// Una línea de los datos S.M.A.R.T.; un NVMe solo tiene nombre y dato.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SmartValue {
    pub id: Option<u8>,
    pub name: String,
    /// Normalizado por el fabricante: cuanto más bajo, peor.
    pub value: Option<u64>,
    pub worst: Option<u64>,
    /// Con el valor igual o por debajo, el disco se da por malo.
    pub threshold: Option<u64>,
    pub raw: String,
    pub failing: bool,
}

/// Servicio de Nidal en un nodo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Service {
    /// Unidad de systemd.
    pub name: String,
    pub description: String,
    /// El de systemd: `active`, `inactive`, `failed`...
    pub state: String,
    /// Desde cuándo está así (segundos Unix).
    pub since: Option<i64>,
    pub restartable: bool,
    /// Se puede parar y encender: sin él se sigue pudiendo entrar al equipo.
    #[serde(default)]
    pub stoppable: bool,
    /// Es del sistema, no de Nidal.
    #[serde(default)]
    pub system: bool,
}

/// Qué hacer con el equipo entero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum PowerAction {
    Reboot,
    Shutdown,
}

/// Hora y DNS de un nodo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostSettings {
    pub timezone: String,
    /// Las que conoce ese equipo.
    pub timezones: Vec<String>,
    /// Su reloj (segundos Unix).
    pub now: i64,
    /// El reloj está en hora con un servidor de Internet.
    pub synced: bool,
    /// `null` si el equipo no usa systemd-resolved: ahí no se puede cambiar desde Nidal.
    pub dns: Option<HostDns>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostDns {
    /// Los elegidos, como mucho tres. Vacío: los que da la red.
    pub servers: Vec<String>,
    /// Dominio que se añade a los nombres sin puntos; solo con servidores elegidos.
    pub search: Option<String>,
    /// Los que da la red. Al cambiar el DNS no se mira.
    #[serde(default)]
    pub automatic: Vec<String>,
}

/// Lo que falte se queda como está.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SetHostSettings {
    pub timezone: Option<String>,
    pub dns: Option<HostDns>,
}

/// Cómo entra root por SSH en un nodo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostSsh {
    /// Le vale su contraseña, además de las llaves.
    pub password: bool,
    pub keys: Vec<SshKey>,
}

/// Llave pública que puede entrar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SshKey {
    /// La huella en hexadecimal.
    pub id: String,
    pub kind: String,
    /// Como la enseña `ssh-keygen -l`.
    pub fingerprint: String,
    pub comment: String,
    /// La creó Nidal: al crear otra, deja de valer.
    pub nidal: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum TrialKind {
    Network,
    Firewall,
}

/// Un cambio recién puesto a prueba.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Trial {
    /// Para confirmarlo sin sesión, desde la dirección nueva.
    pub token: String,
    /// Los que hay para confirmarlo.
    pub seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TrialStatus {
    pub kind: TrialKind,
    /// Segundos que quedan para confirmarlo; 0, se está deshaciendo o ya se deshizo.
    pub left: u64,
    /// Se deshizo solo.
    pub undone: bool,
    /// Por qué, si no fue por falta de confirmación.
    pub why: Option<String>,
}

/// Qué se hace con el cambio a prueba.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrialOp {
    /// Con la clave, solo si es la suya.
    Confirm(Option<String>),
    Undo,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum NetKind {
    /// Tarjeta física.
    #[default]
    Nic,
    Bridge,
    /// Unión de tarjetas.
    Bond,
    Vlan,
}

/// Una interfaz de red del equipo, como se quiere que esté.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NetIface {
    pub name: String,
    pub kind: NetKind,
    /// Pide la dirección al router.
    #[serde(default)]
    pub dhcp: bool,
    /// Fijas, con prefijo: `192.168.1.10/24`, `fd00::10/64`.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// Puertas de enlace, una por familia.
    #[serde(default)]
    pub gateways: Vec<String>,
    #[serde(default)]
    pub dns: Vec<String>,
    /// Lo que une un puente o una unión de tarjetas.
    #[serde(default)]
    pub ports: Vec<String>,
    /// De una unión: `active-backup`, `802.3ad`…
    #[serde(default)]
    pub bond_mode: Option<String>,
    /// De una unión con reparto: `layer2`, `layer2+3` o `layer3+4`.
    #[serde(default)]
    pub hash_policy: Option<String>,
    /// Etiqueta de una VLAN, de 1 a 4094, y sobre qué interfaz va.
    #[serde(default)]
    pub vlan: Option<u16>,
    #[serde(default)]
    pub parent: Option<String>,
    /// De 1280 a 65520; sin él, el de la tarjeta.
    #[serde(default)]
    pub mtu: Option<u32>,
    #[serde(default)]
    pub comment: String,
}

/// Cómo está ahora una interfaz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NetLive {
    pub name: String,
    pub mac: String,
    /// Encendida y con cable.
    pub up: bool,
    pub addresses: Vec<String>,
    /// El puente o la unión de la que forma parte.
    pub master: Option<String>,
}

/// La red de un equipo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostNetwork {
    /// Por qué no se puede cambiar desde Nidal; `null`, se puede.
    pub read_only: Option<String>,
    pub ifaces: Vec<NetIface>,
    pub live: Vec<NetLive>,
}

/// Un fichero que cambiaría.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FilePreview {
    pub path: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// Qué haría un cambio de red.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NetPreview {
    pub files: Vec<FilePreview>,
    /// VMs que se quedarían sin red: están en un puente que desaparece.
    pub cut_vms: u32,
}

/// Quién puede entrar en el equipo. En cada lista, direcciones o redes; vacía, cualquiera.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostFirewall {
    pub enabled: bool,
    /// A la web y la API; en otro nodo, el centro de datos.
    #[serde(default)]
    pub web: Vec<String>,
    #[serde(default)]
    pub ssh: Vec<String>,
    /// A las migraciones en vivo que llegan.
    #[serde(default)]
    pub nodes: Vec<String>,
    /// Apuntar en el registro lo que se rechaza.
    #[serde(default)]
    pub log: bool,
}

/// Puertos en los que un nodo espera una migración en vivo.
pub const MIGRATION_PORTS: std::ops::RangeInclusive<u16> = 49152..=49215;

/// Comentario de la llave que crea Nidal: por él la reconoce.
pub const NIDAL_SSH_KEY: &str = "llave-creada-por-nidal";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SshChange {
    Password(bool),
    AddKey(String),
    /// La pública de una creada por Nidal: sustituye a la anterior.
    NidalKey(String),
    /// Por su `id`.
    RemoveKey(String),
}

/// Actualizaciones de Debian de un nodo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostUpdates {
    /// Primero las de seguridad.
    pub packages: Vec<PackageUpdate>,
    /// Cuándo se buscaron por última vez (segundos Unix).
    pub checked_at: Option<i64>,
    /// Algo ya instalado, como un kernel, espera a que se reinicie el equipo.
    pub reboot_required: bool,
    pub state: UpdateState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PackageUpdate {
    pub name: String,
    /// `null` si es un paquete nuevo, como cada kernel.
    pub current: Option<String>,
    pub new: String,
    pub summary: String,
    pub security: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum UpdateState {
    Idle,
    Running,
    /// La última búsqueda o instalación falló: el motivo está en el registro de `nidal-apt`.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum UpdateAction {
    /// Mirar si las hay.
    Refresh,
    /// Instalarlas todas.
    Install,
}

/// Qué líneas del registro de un nodo se piden.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LogQuery {
    /// Unidad de systemd, con `*` si se quiere; sin ella, todo el equipo.
    pub unit: Option<String>,
    /// Solo avisos y errores.
    #[serde(default)]
    pub warnings: bool,
    /// Desde este momento (segundos Unix).
    pub since: Option<i64>,
    /// Hasta este momento, incluido (segundos Unix).
    pub until: Option<i64>,
}

/// Una línea del registro de un nodo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LogEntry {
    /// Segundos Unix.
    pub at: i64,
    /// La de syslog: hasta 3 es un error y 4 un aviso.
    pub priority: u8,
    /// Servicio de Nidal o programa que la escribió.
    pub source: String,
    pub message: String,
}

/// Carpeta compartida de un nodo, en una VM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FolderUse {
    pub name: String,
    #[serde(default)]
    pub read_only: bool,
}

/// Lo mismo, tal como la necesita el agente.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmFolder {
    pub name: String,
    pub path: String,
    pub read_only: bool,
}

/// Dispositivo PCI de un nodo. Los textos, vacíos si no se saben.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PciDevice {
    /// `dominio:bus:dispositivo.función`.
    pub address: String,
    /// `fabricante:modelo`, en hexadecimal.
    pub id: String,
    pub vendor: String,
    pub name: String,
    pub class: String,
    /// Controlador que lo usa en el nodo.
    pub driver: String,
    /// Los de un mismo grupo solo se pueden dar juntos a una VM; `null` si el nodo no tiene IOMMU.
    pub iommu_group: Option<u32>,
    /// De él cuelga un disco o una red que el nodo está usando.
    pub in_use: bool,
}

/// Dispositivo USB enchufado en un nodo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UsbDevice {
    /// `bus-puerto`: dónde está enchufado.
    pub port: String,
    /// `fabricante:producto`, en hexadecimal.
    pub id: String,
    /// Lo que dice ser; vacío si no lo dice.
    pub name: String,
    /// Lo usa el nodo (un disco montado, su red): no se puede pasar a una VM.
    pub in_use: bool,
}

impl UsbDevice {
    /// ¿Es el que nombra `device`, por su puerto o por su fabricante y producto?
    pub fn matches(&self, device: &str) -> bool {
        self.port == device || self.id == device
    }
}

/// Watchdog de un nodo secundario (`NIDAL_WATCHDOG`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum WatchdogState {
    /// Sin configurar.
    Off,
    /// El dispositivo existe; no cuenta porque no hay VMs HA encendidas.
    Idle,
    /// Contando.
    Armed,
    /// No existe o no se pudo usar: el registro del nodo dice por qué.
    Failed,
}

/// Descarga por URL de una ISO o, si `name` no acaba en `.iso`, de un disco que se convierte como al importarlo. La
/// valida el control y la vuelve a comprobar el agente.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadSpec {
    pub url: String,
    pub name: String,
    pub sha256: Option<String>,
    /// En vez de `sha256`, la URL del fichero `SHA256SUMS` o `SHA512SUMS` donde está la suma del que se descarga.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sums: Option<String>,
    pub max_bytes: u64,
    /// Permite destinos en redes privadas (`--allow-private-downloads`).
    pub allow_private: bool,
}

/// Avance de una operación larga.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Progress {
    Percent(u8),
    Bytes(u64),
    Log(String),
}

/// Cómo ve el invitado el disco: virtio (rápido, necesita drivers en Windows) o SATA (lo ve
/// cualquier sistema; para discos importados de VMware sin drivers virtio).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DiskBus {
    #[default]
    Virtio,
    Sata,
}

/// Tarjeta gráfica: la estándar (la ve cualquier sistema), virtio (más resoluciones; en Windows
/// necesita su driver) o ninguna, solo con la consola serie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Display {
    #[default]
    Std,
    Virtio,
    None,
}

/// Tarjeta de red emulada: virtio, Intel e1000 (con drivers en casi cualquier sistema), Intel
/// e1000e o VMware vmxnet3 (el driver que traen las VMs importadas de ESXi).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum NicModel {
    #[default]
    Virtio,
    E1000,
    E1000e,
    Vmxnet3,
}

/// Instantánea de todos los discos de una VM (interna de cada qcow2).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InstanceSnapshot {
    pub name: String,
    pub description: String,
    pub created_at: i64,
    /// Se hizo con la VM encendida: sin Guest Agent, el disco queda como tras un corte de luz.
    pub vm_running: bool,
    /// Lleva también la memoria: al volver, la VM sigue donde estaba.
    pub ram: bool,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CreateSnapshotRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Guarda también la memoria de la VM, que tiene que estar en marcha.
    #[serde(default)]
    pub ram: bool,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct UpdateSnapshotRequest {
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotOp {
    Create,
    /// Vuelve el disco al estado de la instantánea (solo con la VM apagada).
    Revert,
    Delete,
}

/// Copia de seguridad de los discos de una VM (un qcow2 comprimido por disco).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BackupView {
    pub id: Uuid,
    /// `None` si la VM ya no existe (la copia se puede convertir en imagen).
    pub instance_id: Option<Uuid>,
    pub instance_name: String,
    /// Número que tenía la VM; sin él, la copia es anterior a la v0.63 y la VM ya no existía.
    pub instance_number: Option<u32>,
    pub created_at: i64,
    pub size_bytes: u64,
    /// La hizo una tarea programada (su nombre) o alguien a mano (`None`).
    pub job: Option<String>,
    pub vcpus: u32,
    pub memory_mb: u32,
    pub disk_gb: u32,
    /// Discos de datos que lleva; vacío en las copias anteriores a la v0.18.
    pub data_disks: Vec<DataDiskView>,
    /// Almacén donde está (`local` o un NFS).
    pub store: String,
    /// Id del nodo que la hizo: una de `local` solo está en él.
    pub node: String,
    /// Copia de la que parte, si es incremental: hace falta para restaurarla.
    pub base: Option<Uuid>,
    /// Cuándo se comprobó por última vez.
    pub verified_at: Option<i64>,
    /// Por qué está dañada (ella o una de las que parte), según esa comprobación.
    pub verify_error: Option<String>,
    pub notes: String,
    /// No se puede borrar, ni la borra su tarea al sobrar.
    pub protected: bool,
}

/// Tarea programada de copias: ciertos días a cierta hora (del servidor), de todas las VMs o de
/// las elegidas, guardando las `keep_last` más recientes de cada una y las que digan los periodos.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BackupJob {
    pub id: Uuid,
    pub name: String,
    /// Días de la semana, 0 = domingo … 6 = sábado.
    pub days: Vec<u8>,
    /// `HH:MM`, hora local del servidor.
    pub time: String,
    /// Vacío = todas las VMs.
    pub instances: Vec<Uuid>,
    pub keep_last: u32,
    /// Además de las últimas, la más reciente de cada uno de tantos días anteriores con copia.
    pub keep_daily: u32,
    /// Lo mismo, por semanas (de lunes a domingo).
    pub keep_weekly: u32,
    /// Lo mismo, por meses.
    pub keep_monthly: u32,
    pub enabled: bool,
    /// `null` si no se ha ejecutado nunca.
    pub last_run_at: Option<i64>,
    /// Cuándo le toca; `null` si no está activa.
    pub next_run_at: Option<i64>,
    /// Almacén donde se guardan sus copias.
    pub store: String,
    /// Guarda solo lo que cambió desde la copia anterior, si la VM no se ha apagado entre las dos.
    pub incremental: bool,
    /// Al acabar, comprueba sus copias nuevas y las que llevan casi una semana sin comprobar.
    pub verify: bool,
    /// Límite de velocidad en MiB/s; sin él, el del centro de datos; 0, sin límite.
    pub limit_mib: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct BackupJobRequest {
    pub name: String,
    pub days: Vec<u8>,
    pub time: String,
    #[serde(default)]
    pub instances: Vec<Uuid>,
    pub keep_last: u32,
    #[serde(default)]
    pub keep_daily: u32,
    #[serde(default)]
    pub keep_weekly: u32,
    #[serde(default)]
    pub keep_monthly: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Almacén de destino; sin él, `local`.
    #[serde(default = "local_store")]
    pub store: String,
    #[serde(default)]
    pub incremental: bool,
    #[serde(default)]
    pub verify: bool,
    /// Límite de velocidad en MiB/s; sin él, el del centro de datos; 0, sin límite.
    #[serde(default)]
    pub limit_mib: Option<u32>,
}

fn yes() -> bool {
    true
}

fn local_store() -> String {
    "local".into()
}

/// Qué hace una regla del cortafuegos con el tráfico que coincide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum FwAction {
    Accept,
    Drop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum FwProto {
    Any,
    Tcp,
    Udp,
    /// ICMP e ICMPv6 (ping).
    Icmp,
}

/// Sentido del tráfico, visto desde la VM.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum FwDirection {
    /// Lo que llega a la VM.
    #[default]
    In,
    /// Lo que la VM abre hacia fuera.
    Out,
}

/// Regla del cortafuegos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FirewallRule {
    /// Desactivada se guarda, pero no se aplica.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Entrada (`in`, por defecto) o salida (`out`).
    #[serde(default)]
    pub direction: FwDirection,
    pub action: FwAction,
    pub proto: FwProto,
    /// Puerto o rango (`22`, `8000-8100`); solo con tcp o udp. Vacío = todos.
    #[serde(default)]
    pub port: Option<String>,
    /// Red de origen IPv4 (`192.168.1.0/24` o una IP) o una lista de direcciones (`@oficina`); solo en reglas de entrada. Vacío = cualquiera.
    #[serde(default)]
    pub source: Option<String>,
    /// Red de destino IPv4 o lista de direcciones; solo en reglas de salida. Vacío = cualquiera.
    #[serde(default)]
    pub dest: Option<String>,
    #[serde(default)]
    pub comment: String,
}

/// Cortafuegos de una VM. Las reglas se miran en orden y gana la primera que coincide. Activo, de
/// entrada pasa lo que responde a conexiones de la VM, lo que permitan las reglas y nada más; de
/// salida pasa todo menos lo que bloqueen las reglas.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Firewall {
    pub enabled: bool,
    pub rules: Vec<FirewallRule>,
    /// Grupos de reglas que se miran detrás de las propias, en este orden.
    #[serde(default)]
    pub groups: Vec<String>,
}

/// Lo que el agente aplica: el cortafuegos activo de cada VM.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VmFirewall {
    pub id: Uuid,
    pub rules: Vec<FirewallRule>,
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
