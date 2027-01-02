//! Agente de nodo: QEMU/QMP, netlink, almacenamiento, métricas y reconciliación.
//!
//! El agente no tiene estado propio: recibe la especificación completa en cada llamada y observa
//! el host (systemd, QMP, sistema de archivos).

mod anykey;
pub mod arp;
pub mod backup;
pub mod cloudinit;
mod containers;
pub mod ct_setup;
mod delta;
pub mod dhcp;
pub mod disks;
pub mod download;
pub mod firewall;
pub mod folders;
pub mod guard;
pub mod guests;
pub mod hibernate;
pub mod hostfw;
pub mod hostnet;
pub mod hosts;
pub mod hotplug;
pub mod import;
pub mod lvm;
pub mod metrics;
pub mod net;
pub mod pci;
pub mod qemu;
pub mod qga;
pub mod qmp;
pub mod remote;
mod replica;
pub mod s3;
pub mod services;
pub mod settings;
pub mod ssh;
pub mod storage;
pub mod systemd;
pub mod updates;
pub mod upgrade;
pub mod usb;
pub mod watchdog;

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, bail};
use nidal_common::{
    BackupChain, ConsoleKind, ConsoleStream, ContainerError, DhcpHost, DownloadSpec, ExtraNic,
    Firmware, HostCounters, HostDisk, HostFirewall, HostInfo, HostNetwork, HostSettings, HostSsh,
    HostUpdates, ImageFormat, ImageInfo, InstanceSpec, Limit, LiveResize, LogEntry, LogQuery,
    MAX_DATA_DISKS, MAX_EXTRA_NICS, MIGRATION_PORTS, MigrationStatus, NetIface, NetPreview,
    NetworkSpec, NicOptions, NodeApi, ObservedState, PciDevice, PowerAction, Progress, Proxy,
    REPLICA_PREFIX, RuntimeInfo, S3Store, SECURE_VARS, Service, SetHostSettings, ShutdownTimeout,
    SnapshotOp, SshChange, StopPlan, TPM_STATE, Trial, TrialOp, TrialStatus, UpdateAction,
    UsbDevice, VmCounters, VmFirewall, VmFolder, WatchdogState, disk_options_at,
    is_container_image, is_iso_name, is_snapshot_name, is_thin_pool, is_vm_file, nic_tap_name,
    validate_s3,
};
use qemu::{FirmwareCfg, QemuConfig};
use qmp::Qmp;
use serde_json::{Value, json};
use tokio::io::AsyncRead;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use uuid::Uuid;

/// Fichero en el directorio de ejecución de una VM arrancada con alta disponibilidad.
const HA_MARK: &str = "ha";

/// Estado del TPM en el destino de una migración en vivo hasta que se reanuda, junto a `TPM_STATE`.
/// En el directorio de ejecución, con el mismo nombre, una marca de que esta VM es ese destino.
const TPM_INCOMING: &str = "tpm.state.incoming";

/// Cuánto se espera a que el invitado suelte un disco o una tarjeta de red que se quita en caliente.
const UNPLUG_WAIT: Duration = Duration::from_secs(20);

/// De dónde se lee una copia: su carpeta y, si se bajó de un S3, la temporal que hay que conservar
/// mientras se use. El avance que queda va por el canal.
type OpenBackup = (PathBuf, Option<s3::Spool>, mpsc::Sender<Progress>);

pub struct Agent {
    data_dir: PathBuf,
    run_dir: PathBuf,
    arp: arp::ArpTable,
    /// Lo pone el autocerco; sin él (nodo del control), `None`.
    watchdog: Mutex<Option<WatchdogState>>,
    /// Almacenes S3 y sus claves: se los da el control y no se escriben en el disco.
    s3: Mutex<HashMap<String, S3Store>>,
    /// VMs a las que se les están cambiando los discos. Si el control se reinicia, un nodo sigue con lo que
    /// estaba haciendo y el control ya no lo sabe.
    working: Mutex<HashSet<Uuid>>,
    /// Turno para elegir el dispositivo y el rango de usuarios de un contenedor.
    devices: tokio::sync::Mutex<()>,
}

/// Turno de una VM en `Agent::working`; al soltarlo queda libre.
struct Working<'a>(&'a Agent, Uuid);

impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.0.working.lock().unwrap().remove(&self.1);
    }
}

impl Agent {
    pub fn new(data_dir: PathBuf, run_dir: PathBuf) -> Self {
        Agent {
            data_dir,
            run_dir,
            arp: arp::ArpTable::default(),
            watchdog: Mutex::new(None),
            s3: Mutex::default(),
            working: Mutex::default(),
            devices: Default::default(),
        }
    }

    /// Falla si ya hay algo cambiando los discos de la VM.
    fn work_on(&self, id: Uuid) -> anyhow::Result<Working<'_>> {
        if !self.working.lock().unwrap().insert(id) {
            bail!("los discos de la VM se están copiando en este nodo: espera a que acabe");
        }
        Ok(Working(self, id))
    }

    /// Empieza a aprender las IP de las VMs en redes puente (`observed_ips`).
    pub fn watch_arp(&self) {
        arp::spawn(self.arp.clone(), self.run_dir.join("arp.json"));
    }

    fn vm_run_dir(&self, id: Uuid) -> PathBuf {
        self.run_dir.join(id.to_string())
    }

    fn qga_sock(&self, id: Uuid) -> PathBuf {
        self.vm_run_dir(id).join("qga.sock")
    }

    async fn qmp(&self, id: Uuid) -> anyhow::Result<Qmp<UnixStream>> {
        // El de un contenedor es el del programa que sirve sus discos: entiende las órdenes de disco de QEMU.
        let sock = if self.is_container(id) {
            "disk-qmp.sock"
        } else {
            "qmp.sock"
        };
        Ok(Qmp::connect_unix(&self.vm_run_dir(id).join(sock)).await?)
    }

    async fn qmp_cmd(&self, id: Uuid, cmd: &str) -> anyhow::Result<Value> {
        Ok(self.qmp(id).await?.execute(cmd, None).await?)
    }

    /// Borra los parciales de subidas y descargas que cortó un reinicio y descongela las VMs
    /// que dejó a medias. Se llama antes de `reconcile`.
    pub async fn cleanup_partials(&self) -> anyhow::Result<()> {
        qga::thaw_leftovers(&self.run_dir);
        if let Err(e) = self.detach_leftovers().await {
            tracing::warn!("discos de contenedores a medias: {e:#}");
        }
        for id in systemd::list_active().await.unwrap_or_default() {
            if let Ok(mut qmp) = self.qmp(id).await
                && let Err(e) = backup::release_leftovers(&mut qmp).await
            {
                tracing::warn!(%id, "restos de una copia cortada: {e}");
            }
        }
        self.settle_hibernations().await?;
        replica::cleanup(&self.data_dir).await?;
        Ok(storage::cleanup_partials(&self.data_dir).await?)
    }

    fn s3_store(&self, name: &str) -> Option<S3Store> {
        self.s3.lock().unwrap().get(name).cloned()
    }

    /// Sustitutos de los discos de la última copia de la tarea `job` que se subió a un S3.
    fn s3_bases(&self, id: Uuid, job: Uuid) -> PathBuf {
        self.vm_run_dir(id).join(format!("s3-{job}"))
    }

    /// Copia de la VM, encendida o apagada, en la carpeta `dir`.
    #[allow(clippy::too_many_arguments)]
    async fn backup_to(
        &self,
        dir: &Path,
        id: Uuid,
        file: &str,
        chain: Option<&BackupChain>,
        skip: &[u8],
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        let mut slots = storage::vm_disks(&self.data_dir, id);
        slots.retain(|slot| !skip.contains(slot));
        let r = if systemd::is_active(id).await? {
            self.settle(id).await;
            backup::live(
                &storage::instance_dir(&self.data_dir, id),
                dir,
                self.qmp(id).await?,
                &self.qga_sock(id),
                &slots,
                file,
                chain,
                limit,
                progress,
            )
            .await
        } else {
            backup::offline(&self.data_dir, dir, id, file, &slots, limit, progress).await
        };
        r.map_err(image_err)
    }

    #[allow(clippy::too_many_arguments)]
    async fn backup_to_s3(
        &self,
        s3: &S3Store,
        id: Uuid,
        file: &str,
        chain: Option<&BackupChain>,
        skip: &[u8],
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        let spool = s3::Spool::new(&self.data_dir)?;
        let bases = chain.map(|c| self.s3_bases(id, c.job));
        if let (Some(bases), Some(base)) = (&bases, chain.and_then(|c| c.base.as_deref())) {
            s3::use_bases(bases, &spool.0, base).await?;
        }
        let made = backup::phase(&progress, 0, 50);
        let size = self
            .backup_to(&spool.0, id, file, chain, skip, limit, made)
            .await?;
        let _ = progress
            .send(Progress::Log("subiendo la copia".into()))
            .await;
        let up = backup::phase(&progress, 50, 100);
        s3::upload(s3, &spool.0, file, limit, &up).await?;
        // Sin ellos, la siguiente es completa.
        if let Some(bases) = bases.filter(|_| self.vm_run_dir(id).exists())
            && let Err(e) = s3::keep_bases(&spool.0, &bases, file).await
        {
            tracing::warn!("la próxima copia de {id} será completa: {e}");
        }
        Ok(size)
    }

    /// Deja a mano los ficheros `names` de una copia; con `chain`, también las copias en las que se
    /// apoyan. Los de un S3 se bajan.
    async fn open_backup(
        &self,
        store: &str,
        names: Vec<String>,
        chain: bool,
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<OpenBackup> {
        let Some(s3) = self.s3_store(store) else {
            let dir = backup::store_dir(&self.data_dir, store).await?;
            return Ok((dir, None, progress));
        };
        let spool = s3::Spool::new(&self.data_dir)?;
        let _ = progress
            .send(Progress::Log("bajando la copia".into()))
            .await;
        let down = backup::phase(&progress, 0, 50);
        s3::download(&s3, &spool.0, names, chain, limit, &down)
            .await
            .map_err(image_err)?;
        let rest = backup::phase(&progress, 50, 100);
        Ok((spool.0.clone(), Some(spool), rest))
    }

    /// Lo que una VM parada deja en el nodo, además de sus discos.
    async fn remove_run_dir(&self, id: Uuid) {
        for slot in 0..=MAX_EXTRA_NICS {
            if let Err(e) = net::drop_limit(&nic_tap_name(id, slot)).await {
                tracing::warn!(%id, slot, "límite de velocidad sin quitar: {e}");
            }
        }
        let _ = tokio::fs::remove_dir_all(self.vm_run_dir(id)).await;
    }

    /// De estas VMs, las que arrancaron con alta disponibilidad.
    fn ha_marked(&self, ids: Vec<Uuid>) -> Vec<Uuid> {
        ids.into_iter()
            .filter(|&id| self.vm_run_dir(id).join(HA_MARK).exists())
            .collect()
    }

    /// VMs HA encendidas en este nodo.
    async fn live_ha(&self) -> anyhow::Result<Vec<Uuid>> {
        Ok(self.ha_marked(systemd::list_active().await?))
    }

    /// Autocerco (v0.9): destruye las VMs HA vivas para que otro nodo pueda encenderlas sin que
    /// dos QEMU escriban el mismo disco. Devuelve las que destruyó.
    pub async fn fence_ha(&self) -> anyhow::Result<Vec<Uuid>> {
        let ids = self.live_ha().await?;
        for &id in &ids {
            self.destroy(id).await?;
        }
        Ok(ids)
    }

    /// Quita el disco de datos `slot` de una VM en marcha y espera a que QEMU lo suelte.
    async fn unplug_disk(&self, id: Uuid, slot: u8) -> anyhow::Result<()> {
        if !self.unplug(id, "data", slot).await? {
            bail!(
                "el sistema invitado no soltó el disco {slot} en {} s; no se ha borrado: desmóntalo e inténtalo otra vez, o apaga la VM",
                UNPLUG_WAIT.as_secs()
            )
        }
        Ok(())
    }

    /// ¿Sigue el invitado con el disco (`data`) o la tarjeta (`nic`) `slot`?
    async fn plugged(&self, id: Uuid, kind: &str, slot: u8) -> anyhow::Result<bool> {
        if kind == "data" {
            return hotplug::disk_plugged(&self.qmp_cmd(id, "query-block").await?, slot);
        }
        let info = hotplug::hmp(&mut self.qmp(id).await?, "info network").await?;
        hotplug::nic_plugged(&info, slot)
    }

    /// Pide al invitado que suelte un dispositivo (ver `plugged`). `false`: no lo hizo a tiempo.
    async fn unplug(&self, id: Uuid, kind: &str, slot: u8) -> anyhow::Result<bool> {
        if !self.plugged(id, kind, slot).await? {
            return Ok(true);
        }
        let args = json!({ "id": format!("{kind}{slot}") });
        let asked = self.qmp(id).await?.execute("device_del", Some(args)).await;
        // Una conexión por consulta: QEMU atiende a un solo cliente y el resto del agente espera.
        for _ in 0..UNPLUG_WAIT.as_secs() * 2 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if !self.plugged(id, kind, slot).await? {
                return Ok(true);
            }
        }
        // Repetir la orden con una expulsión pendiente también da error: solo importa si no salió.
        asked?;
        Ok(false)
    }

    /// Destino de una migración con TPM (docs/fase31-plan.md, D3): cuando QEMU ha cargado el estado,
    /// el del TPM releva al del origen. En cualquier otra VM no hace nada.
    async fn take_tpm(&self, id: Uuid) -> anyhow::Result<()> {
        let mark = self.vm_run_dir(id).join(TPM_INCOMING);
        if !tokio::fs::try_exists(&mark).await? {
            return Ok(());
        }
        let loaded = async {
            loop {
                let st = self.migration_status(id).await?;
                match st.status.as_str() {
                    "completed" => return anyhow::Ok(()),
                    "failed" => bail!(
                        "QEMU no pudo cargar la VM: {}",
                        st.error.unwrap_or_default()
                    ),
                    _ => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(20), loaded)
            .await
            .context("QEMU no terminó de cargar la VM en 20 s")??;
        let dir = storage::instance_dir(&self.data_dir, id);
        tokio::fs::rename(dir.join(TPM_INCOMING), dir.join(TPM_STATE)).await?;
        Ok(tokio::fs::remove_file(mark).await?)
    }

    /// Instantánea de los discos de una VM encendida. Con `ram` ya está parada, así que no hay nada
    /// que congelar, y se deja hecho el fichero de su RAM: sin acabar, delata que quedó a medias.
    async fn snapshot_live(&self, id: Uuid, name: &str, ram: bool) -> anyhow::Result<()> {
        let dir = storage::instance_dir(&self.data_dir, id);
        let disks = storage::vm_disks(&self.data_dir, id);
        for slot in &disks {
            storage::room_for_snapshot(&dir.join(format!("disk{slot}.qcow2"))).await?;
        }
        storage::save_snapshot_state(&dir, name).await?;
        // En una transacción: todos los discos del mismo instante, o ninguno.
        let actions: Vec<_> = disks
            .iter()
            .map(|slot| {
                serde_json::json!({
                    "type": "blockdev-snapshot-internal-sync",
                    "data": { "device": format!("disk{slot}"), "name": name }
                })
            })
            .collect();
        let args = serde_json::json!({ "actions": actions });
        let done = async {
            let mut qmp = self.qmp(id).await?;
            let run = qmp.execute("transaction", Some(args));
            if ram {
                let state = storage::snapshot_state_dir(&dir, name);
                hibernate::new_ram_file(&state.join(hibernate::RAM)).await?;
                run.await?;
            } else {
                qga::with_frozen_fs(&self.qga_sock(id), run).await.0?;
            }
            anyhow::Ok(())
        }
        .await;
        if done.is_err() {
            let _ = storage::drop_snapshot_state(&dir, name).await;
        }
        done
    }

    /// `limits`: el tope de vCPU y de RAM (MiB) en caliente; sin él, lo que tenga el host.
    async fn do_start(
        &self,
        spec: &InstanceSpec,
        incoming: bool,
        limits: Option<(u32, u32)>,
    ) -> anyhow::Result<()> {
        if !metrics::has_kvm(Path::new(metrics::KVM)) {
            return Err(nidal_common::NoKvm.into());
        }
        let id = spec.id;
        let _working = self.work_on(id)?;
        let (idir, rdir) = (
            storage::instance_dir(&self.data_dir, id),
            self.vm_run_dir(id),
        );
        self.remove_run_dir(id).await;
        tokio::fs::create_dir_all(&rdir).await?;
        lvm::activate(&idir).await?;
        // La marca vive en el directorio de ejecución (local y solo mientras corre la VM).
        if spec.ha {
            tokio::fs::write(rdir.join(HA_MARK), b"").await?;
        }
        let firmware = match spec.firmware {
            Firmware::Bios => FirmwareCfg::Bios,
            Firmware::Uefi if spec.secure_boot => {
                storage::ensure_secure_vars(&idir).await?;
                FirmwareCfg::Uefi {
                    code: storage::OVMF_CODE_SECURE.into(),
                    vars: idir.join(SECURE_VARS),
                    secure: true,
                }
            }
            Firmware::Uefi => FirmwareCfg::Uefi {
                code: storage::OVMF_CODE.into(),
                vars: idir.join("OVMF_VARS.fd"),
                secure: false,
            },
        };
        let images = self.data_dir.join("images");
        let cdrom = |n: &Option<String>| -> anyhow::Result<Option<PathBuf>> {
            match n {
                None => Ok(None),
                // El agente corre como root: el nombre acaba en una ruta.
                Some(n) if is_iso_name(n) => Ok(Some(images.join(n))),
                Some(n) => bail!("nombre de ISO no válido: {n:?}"),
            }
        };
        let cdroms = [cdrom(&spec.cdroms[0])?, cdrom(&spec.cdroms[1])?];
        let host_cpus = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
        let host_mb = tokio::fs::read_to_string("/proc/meminfo")
            .await
            .ok()
            .and_then(|s| metrics::parse_meminfo(&s))
            .map_or(0, |(total, _)| total >> 20);
        let (max_vcpus, max_memory_mb) = limits.unwrap_or((
            hotplug::max_vcpus(spec.vcpus, host_cpus),
            hotplug::max_memory_mb(spec.memory_mb, host_mb),
        ));
        let args = qemu::qemu_args(&QemuConfig {
            name: spec.name.clone(),
            cpu: spec.cpu.clone().unwrap_or_else(|| "host".into()),
            vcpus: spec.vcpus,
            memory_mb: spec.memory_mb,
            max_vcpus,
            max_memory_mb,
            firmware,
            disk: idir.join("disk0.qcow2"),
            seed: spec.uses_cloud_init().then(|| idir.join("seed.iso")),
            cdroms,
            tap: spec.tap_name(),
            mac: spec.nic.mac.clone(),
            disk_bus: spec.disk_bus,
            nic_model: spec.nic_model,
            display: spec.display,
            balloon: spec.balloon,
            rtc_local: spec.rtc_local,
            boot_order: spec.boot_order.clone(),
            data_disks: spec
                .data_disks
                .iter()
                .map(|&s| {
                    data_disk_path(&self.data_dir, id, s)
                        .map(|p| (s, p, spec.port_disks.contains(&s)))
                })
                .collect::<anyhow::Result<_>>()?,
            disk_options: spec.disk_options.clone(),
            extra_nics: spec
                .extra_nics
                .iter()
                .map(|n| (nic_tap_name(id, n.slot), n.clone()))
                .collect(),
            qmp_sock: rdir.join("qmp.sock"),
            serial_sock: rdir.join("serial.sock"),
            qga_sock: rdir.join("qga.sock"),
            vnc_sock: rdir.join("vnc.sock"),
            tpm_sock: spec.tpm.then(|| rdir.join(systemd::TPM_SOCK)),
            folders: spec
                .folders
                .iter()
                .enumerate()
                .map(|(n, f)| (f.name.clone(), rdir.join(systemd::folder_sock(n))))
                .collect(),
            incoming,
        })?;
        if spec.tpm {
            systemd::stop_tpm(id).await?;
            // De una migración que no llegó a reanudarse aquí.
            storage::ignore_missing(tokio::fs::remove_file(idir.join(TPM_INCOMING)).await)?;
            let state = if incoming {
                tokio::fs::write(rdir.join(TPM_INCOMING), b"").await?;
                TPM_INCOMING
            } else {
                TPM_STATE
            };
            systemd::start_tpm(id, &idir, state, &rdir).await?;
            if wait_for_socket(&rdir.join(systemd::TPM_SOCK))
                .await
                .is_err()
            {
                let log = systemd::last_log(&systemd::tpm_unit(id)).await;
                bail!("el TPM virtual no arrancó: {log}");
            }
        }
        if !spec.folders.is_empty() {
            systemd::stop_folders(id).await?;
        }
        for (n, f) in spec.folders.iter().enumerate() {
            if let Err(e) = self.start_folder(id, n, f, &rdir).await {
                let _ = systemd::stop_folders(id).await;
                return Err(nidal_common::FolderError(format!("{}: {e:#}", f.name)).into());
            }
        }
        let description = format!("Nidal VM {}", spec.name);
        systemd::start_unit(id, &description, spec.cpu_limit, &args).await?;
        let ready = async {
            wait_for_socket(&rdir.join("qmp.sock")).await?;
            let extra = spec.extra_nics.iter().map(|n| n.slot);
            for slot in std::iter::once(0).chain(extra) {
                let (bridge, options) = spec.nic_at(slot).context("falta una tarjeta")?;
                net::attach_tap(&nic_tap_name(id, slot), bridge).await?;
                // Antes de que la VM eche a andar.
                if options != NicOptions::default() {
                    self.apply_nic_options(id, slot, options).await?;
                }
            }
            // En una migración no hay: atan la VM a su nodo.
            if !spec.usb.is_empty() {
                usb::set(&mut self.qmp(id).await?, &spec.usb).await?;
            }
            anyhow::Ok(())
        }
        .await;
        if let Err(e) = ready {
            // Si QEMU ya terminó, su mensaje explica el fallo mejor que el síntoma.
            if !systemd::is_active(id).await.unwrap_or(true) {
                bail!(
                    "QEMU terminó al arrancar: {}",
                    systemd::last_log(&spec.unit_name()).await
                );
            }
            return Err(e);
        }
        let booted = hibernate::Booted {
            spec: spec.clone(),
            max_vcpus,
            max_memory_mb,
        };
        self.note_booted(&booted).await?;
        // El destino de una migración sigue parado: lo reanuda el control cuando acaba.
        if !incoming {
            self.qmp_cmd(id, "cont").await?;
        }
        Ok(())
    }

    async fn start_folder(
        &self,
        id: Uuid,
        n: usize,
        folder: &VmFolder,
        run_dir: &Path,
    ) -> anyhow::Result<()> {
        systemd::has_virtiofsd()?;
        // Otra vez: pudo cambiar desde que se añadió.
        folders::check(&folder.path, &self.data_dir)?;
        systemd::start_folder(id, n, folder, run_dir).await?;
        let sock = run_dir.join(systemd::folder_sock(n));
        if wait_for_socket(&sock).await.is_err() {
            let log = systemd::last_log(&systemd::folder_unit(id, n)).await;
            bail!("virtiofsd no arrancó: {log}");
        }
        Ok(())
    }

    async fn apply_nic_options(&self, id: Uuid, slot: u8, o: NicOptions) -> anyhow::Result<()> {
        net::limit_tap(&nic_tap_name(id, slot), o.rate_mbit).await?;
        hotplug::set_link(&mut self.qmp(id).await?, slot, !o.link_down).await
    }
}

/// Los errores de imagen esperables viajan como `ImageError` para que el control los traduzca a HTTP.
fn image_err(e: storage::StorageError) -> anyhow::Error {
    match e {
        storage::StorageError::Image(i) => i.into(),
        e => e.into(),
    }
}

/// Ruta del disco de datos `slot` (1 a 3); el agente corre como root, así que se valida.
fn data_disk_path(data_dir: &Path, id: Uuid, slot: u8) -> anyhow::Result<PathBuf> {
    if !(1..=MAX_DATA_DISKS).contains(&slot) {
        bail!("disco de datos {slot} fuera de rango");
    }
    Ok(storage::instance_dir(data_dir, id).join(format!("disk{slot}.qcow2")))
}

async fn wait_for_socket(path: &Path) -> anyhow::Result<()> {
    for _ in 0..100 {
        if tokio::fs::try_exists(path).await.unwrap_or(false) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    bail!("QEMU no creó {} en 5 s", path.display())
}

#[async_trait::async_trait]
impl NodeApi for Agent {
    async fn ensure_network(&self, net: &NetworkSpec) -> anyhow::Result<()> {
        net::ensure_bridge(net).await?;
        dhcp::ensure(&self.data_dir, net).await
    }

    async fn sync_networks(&self, nets: &[NetworkSpec]) -> anyhow::Result<()> {
        for bridge in net::unused_nat_bridges(nets).await? {
            dhcp::stop(&bridge).await?;
            net::remove_nat_bridge(&bridge).await?;
        }
        // Una red que falla no deja sin preparar a las demás.
        let mut result = Ok(());
        for n in nets {
            let r = async {
                net::ensure_nat_bridge(n).await?;
                dhcp::ensure(&self.data_dir, n).await
            };
            if let Err(e) = r.await {
                result = Err(e.context(format!("red {}", n.cidr)));
            }
        }
        result
    }

    async fn set_dhcp_hosts(&self, hosts: &[DhcpHost]) -> anyhow::Result<()> {
        dhcp::set_hosts(&self.data_dir, hosts).await
    }

    async fn apply_firewall(&self, vms: &[VmFirewall]) -> anyhow::Result<()> {
        Ok(firewall::apply(vms).await?)
    }

    async fn bridge_exists(&self, name: &str) -> anyhow::Result<bool> {
        Ok(net::bridge_exists(name).await)
    }

    async fn runtime_info(&self, id: Uuid) -> anyhow::Result<RuntimeInfo> {
        let Some(started_at) = systemd::started_at(id).await else {
            return Ok(RuntimeInfo::default());
        };
        if self.is_container(id) {
            return Ok(RuntimeInfo {
                started_at: Some(started_at),
                guest_agent: false,
                guest_ips: self.container_ips(id).await,
            });
        }
        let guest_ips = qga::guest_ips(&self.qga_sock(id)).await;
        Ok(RuntimeInfo {
            started_at: Some(started_at),
            guest_agent: guest_ips.is_some(),
            guest_ips: guest_ips.unwrap_or_default(),
        })
    }

    async fn host_just_booted(&self) -> anyhow::Result<bool> {
        // /run se vacía en cada arranque del host: si la marca no está, el host acaba de arrancar.
        tokio::fs::create_dir_all(&self.run_dir).await?;
        let marker = self.run_dir.join("host-booted");
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
        {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    async fn start_upgrade(&self, version: &str) -> anyhow::Result<()> {
        upgrade::start(&self.data_dir, version).await
    }

    async fn observed_ips(&self) -> anyhow::Result<HashMap<String, String>> {
        let t = self.arp.lock().unwrap();
        Ok(t.iter()
            .map(|(m, ip)| (m.clone(), ip.to_string()))
            .collect())
    }

    async fn list_images(&self) -> anyhow::Result<Vec<ImageInfo>> {
        Ok(storage::list_images(&self.data_dir).await?)
    }

    async fn create_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        let iso = spec.image_format == ImageFormat::Iso;
        // El disco de una VM no se monta nunca en el equipo.
        if spec.container.is_some() != is_container_image(&spec.image) {
            bail!("la imagen {} no sirve para esto", spec.image);
        }
        // El nombre acaba en una ruta: el control ya lo valida, pero el agente corre como root.
        if spec.image.is_empty() || spec.image.starts_with('.') || spec.image.contains('/') {
            bail!("nombre de imagen no válido: {:?}", spec.image);
        }
        let file = if iso {
            spec.image.clone()
        } else {
            format!("{}.qcow2", spec.image)
        };
        let base = self.data_dir.join("images").join(file);
        if !tokio::fs::try_exists(&base).await? {
            bail!("la imagen {} no existe", spec.image);
        }
        let dir = storage::instance_dir(&self.data_dir, spec.id);
        let result = async {
            match &spec.store {
                Some(pool) if is_thin_pool(pool) => {
                    lvm::check_pool(pool).await?;
                    tokio::fs::create_dir_all(&dir).await?;
                    lvm::set_pool(&dir, Some(pool)).await?;
                }
                Some(store) => {
                    let shared = backup::store_dir(&self.data_dir, store).await?;
                    storage::link_instance_dir(&self.data_dir, spec.id, &shared).await?;
                }
                None => tokio::fs::create_dir_all(&dir).await?,
            }
            if iso {
                // Sin imagen base ni seed: el sistema se instala desde el CD.
                storage::create_blank_disk(&dir.join("disk0.qcow2"), spec.disk_gb).await?;
                // La hora local es cosa de Windows: la pone el asistente al elegirlo.
                if spec.rtc_local {
                    anykey::mark(&dir).await?;
                }
            } else {
                storage::create_disk(&base, &dir.join("disk0.qcow2"), spec.disk_gb).await?;
                if spec.uses_cloud_init() {
                    cloudinit::build_seed(spec, &dir.join("seed.iso")).await?;
                }
            }
            if spec.firmware == Firmware::Uefi {
                storage::copy_ovmf_vars(&dir.join("OVMF_VARS.fd")).await?;
            }
            if let Some(ct) = &spec.container {
                self.first_setup(spec, ct).await?;
            }
            anyhow::Ok(())
        }
        .await;
        if result.is_err() {
            let _ = storage::remove_instance_dir(&self.data_dir, spec.id).await;
        }
        if spec.container.is_some() {
            return result
                .map_err(|e| ContainerError(format!("no se pudo crear el disco: {e:#}")).into());
        }
        result
    }

    async fn start(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        if systemd::is_active(spec.id).await? {
            bail!("la instancia {} ya está en ejecución", spec.id);
        }
        if let Some(ct) = &spec.container {
            let r = self.start_container(spec, ct).await;
            return r.map_err(|e| ContainerError(format!("no se pudo encender: {e:#}")).into());
        }
        // Con la RAM guardada, arrancarla de cero dejaría unos discos que ya no son los suyos.
        if self.has_saved_ram(spec.id).await? {
            bail!("la VM está hibernada");
        }
        // De una hibernación que cortó un apagón.
        self.drop_saved_ram(spec.id).await?;
        self.drop_partial_snapshots(spec.id).await?;
        if let Err(e) = self.do_start(spec, false, None).await {
            let _ = systemd::stop_unit(spec.id).await;
            return Err(e.context("no se pudo arrancar la instancia"));
        }
        let (id, dir) = (spec.id, storage::instance_dir(&self.data_dir, spec.id));
        let sock = self.vm_run_dir(id).join("qmp.sock");
        if let Err(e) = anykey::after_start(id, &dir, sock).await {
            tracing::warn!(%id, "primer encendido desde el CD: {e:#}");
        }
        Ok(())
    }

    async fn shutdown(&self, id: Uuid, timeout: Duration) -> anyhow::Result<()> {
        if !systemd::is_active(id).await? {
            return Ok(());
        }
        let container = self.is_container(id);
        let off = if container {
            self.halt_and_wait(id, timeout).await?
        } else {
            self.qmp_cmd(id, "system_powerdown").await?;
            systemd::wait_inactive(id, timeout).await?
        };
        if !off {
            return Err(ShutdownTimeout.into());
        }
        // Con el equipo apagándose, su unidad espera a la que ejecuta esto: la para systemd después.
        if container && !systemd::host_stopping().await {
            self.detach_disk(id).await?;
        }
        self.remove_run_dir(id).await;
        Ok(())
    }

    async fn destroy(&self, id: Uuid) -> anyhow::Result<()> {
        if self.is_container(id) {
            self.kill_container(id).await?;
        } else if systemd::is_active(id).await? {
            let _ = self.qmp_cmd(id, "quit").await;
            if !systemd::wait_inactive(id, Duration::from_secs(2)).await? {
                systemd::stop_unit(id).await?;
            }
        }
        if self.vm_run_dir(id).join(TPM_INCOMING).exists() {
            let state = storage::instance_dir(&self.data_dir, id).join(TPM_INCOMING);
            storage::ignore_missing(tokio::fs::remove_file(state).await)?;
        }
        self.remove_run_dir(id).await;
        Ok(())
    }

    async fn pause(&self, id: Uuid) -> anyhow::Result<()> {
        self.qmp_cmd(id, "stop").await.context("pause")?;
        Ok(())
    }

    async fn resume(&self, id: Uuid) -> anyhow::Result<()> {
        self.take_tpm(id).await?;
        let mut qmp = self.qmp(id).await.context("resume")?;
        // Desde aquí la VM escribe en sus discos: una RAM guardada ya no vale.
        self.drop_saved_ram(id).await?;
        qmp.execute("cont", None).await.context("resume")?;
        Ok(())
    }

    async fn hibernate(
        &self,
        spec: &InstanceSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.save_ram(spec, progress).await
    }

    async fn wake(&self, id: Uuid) -> anyhow::Result<()> {
        self.load_ram(id).await
    }

    async fn discard_hibernation(&self, id: Uuid) -> anyhow::Result<()> {
        if systemd::is_active(id).await? {
            bail!("la VM está en marcha");
        }
        self.drop_saved_ram(id).await
    }

    async fn reset(&self, id: Uuid) -> anyhow::Result<()> {
        self.qmp_cmd(id, "system_reset").await.context("reset")?;
        Ok(())
    }

    async fn delete_instance(&self, id: Uuid) -> anyhow::Result<()> {
        let _working = self.work_on(id)?;
        self.destroy(id).await?;
        Ok(storage::remove_instance_dir(&self.data_dir, id).await?)
    }

    async fn release_instance(&self, id: Uuid) -> anyhow::Result<()> {
        self.destroy(id).await?;
        if !storage::instance_dir(&self.data_dir, id).is_symlink() {
            return Ok(replica::set_aside(&self.data_dir, id).await?);
        }
        Ok(storage::unlink_instance_dir(&self.data_dir, id).await?)
    }

    async fn replica_export(
        &self,
        id: Uuid,
        base: Option<Uuid>,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        let slots = storage::vm_disks(&self.data_dir, id);
        let mut qmp = if systemd::is_active(id).await? {
            self.settle(id).await;
            Some(self.qmp(id).await?)
        } else {
            None
        };
        let qga = self.qga_sock(id);
        let live = qmp.as_mut().map(|q| (q, qga.as_path()));
        replica::export(&self.data_dir, id, &slots, base, live, progress)
            .await
            .map_err(image_err)
    }

    async fn replica_sums(
        &self,
        id: Uuid,
        slots: &[u8],
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        Ok(replica::sums(&self.data_dir, id, slots, progress).await?)
    }

    async fn replica_reduce(
        &self,
        id: Uuid,
        base: Uuid,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        Ok(replica::reduce(&self.data_dir, id, base, progress).await?)
    }

    async fn replica_sent(&self, id: Uuid, keep: Option<Uuid>) -> anyhow::Result<()> {
        replica::remove_export(&self.data_dir, id).await?;
        if systemd::is_active(id).await? {
            replica::forget(&mut self.qmp(id).await?, keep).await?;
        }
        Ok(())
    }

    async fn replica_mark(&self, id: Uuid) -> anyhow::Result<Option<Uuid>> {
        Ok(replica::mark(&self.data_dir, id).await?)
    }

    async fn replica_apply(
        &self,
        id: Uuid,
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        Ok(replica::apply(&self.data_dir, id).await?)
    }

    async fn replica_adopt(
        &self,
        spec: &InstanceSpec,
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        if systemd::is_active(spec.id).await? {
            bail!("la VM está en marcha en este nodo");
        }
        replica::adopt(&self.data_dir, spec.id).await?;
        if spec.uses_cloud_init() {
            let seed = storage::instance_dir(&self.data_dir, spec.id).join("seed.iso");
            cloudinit::build_seed(spec, &seed).await?;
        }
        Ok(())
    }

    async fn replica_delete(&self, id: Uuid) -> anyhow::Result<()> {
        Ok(replica::remove(&self.data_dir, id).await?)
    }

    async fn adopt_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        let Some(store) = &spec.store else {
            bail!(
                "la VM {} no tiene los discos en un almacén compartido",
                spec.id
            );
        };
        let shared = backup::store_dir(&self.data_dir, store).await?;
        if !tokio::fs::try_exists(shared.join("vms").join(spec.id.to_string())).await? {
            bail!(
                "el almacén {store} no tiene los discos de la VM {}",
                spec.id
            );
        }
        Ok(storage::link_instance_dir(&self.data_dir, spec.id, &shared).await?)
    }

    /// Destino de una migración en vivo: arranca QEMU esperando el estado y devuelve el puerto TCP
    /// donde escucha (lo elige el sistema). Si falla, no deja QEMU encendido.
    async fn start_incoming(&self, spec: &InstanceSpec) -> anyhow::Result<u16> {
        if systemd::is_active(spec.id).await? {
            bail!("la instancia {} ya está en ejecución", spec.id);
        }
        let r = async {
            self.do_start(spec, true, None).await?;
            let mut q = self.qmp(spec.id).await?;
            // El primero libre de unos pocos: así se pueden abrir en un cortafuegos.
            let (from, to) = (MIGRATION_PORTS.start(), MIGRATION_PORTS.end());
            let addr = json!({ "transport": "socket", "type": "inet", "host": "0.0.0.0",
                "port": from.to_string(), "to": to });
            let channels = json!({ "channels": [{ "channel-type": "main", "addr": addr }] });
            q.execute("migrate-incoming", Some(channels)).await?;
            net::ensure_host_migration_accept().await?;
            let info = q.execute("query-migrate", None).await?;
            qmp::incoming_port(&info).context("QEMU no dijo en qué puerto espera la migración")
        }
        .await;
        if r.is_err() {
            let _ = systemd::stop_unit(spec.id).await;
        }
        r
    }

    /// Origen: envía la VM al destino que espera en `host:port`. Vuelve en cuanto empieza.
    async fn migrate_to(
        &self,
        id: Uuid,
        host: IpAddr,
        port: u16,
        limit: Limit,
    ) -> anyhow::Result<()> {
        // `SocketAddr` pone los corchetes de IPv6; la IP ya validada no puede inyectar opciones.
        let uri = format!("tcp:{}", SocketAddr::new(host, port));
        let mut q = self.qmp(id).await?;
        // Siempre: puede quedar el de una migración anterior que falló.
        let speed = json!({ "max-bandwidth": limit.unwrap_or(hibernate::DEFAULT_BANDWIDTH) });
        q.execute("migrate-set-parameters", Some(speed)).await?;
        q.execute("migrate", Some(json!({ "uri": uri }))).await?;
        Ok(())
    }

    /// Progreso de la migración que sale de este nodo.
    async fn migration_status(&self, id: Uuid) -> anyhow::Result<MigrationStatus> {
        Ok(qmp::migration_status(
            &self.qmp_cmd(id, "query-migrate").await?,
        ))
    }

    async fn observe(&self, id: Uuid) -> anyhow::Result<ObservedState> {
        if !systemd::is_active(id).await? {
            return Ok(if self.has_saved_ram(id).await? {
                ObservedState::Hibernated
            } else {
                ObservedState::Stopped
            });
        }
        if self.is_container(id) {
            return Ok(ObservedState::Running);
        }
        let status = match self.qmp_cmd(id, "query-status").await {
            Ok(v) => v.get("status").and_then(Value::as_str).map(str::to_owned),
            Err(_) => None,
        };
        Ok(match status.as_deref() {
            Some("running") => ObservedState::Running,
            Some("paused") => ObservedState::Paused,
            _ => ObservedState::Error,
        })
    }

    async fn list_live(&self) -> anyhow::Result<Vec<Uuid>> {
        systemd::list_active().await
    }

    async fn host_info(&self) -> anyhow::Result<HostInfo> {
        let mut info = metrics::host_info().await?;
        info.watchdog = *self.watchdog.lock().unwrap();
        Ok(info)
    }

    async fn host_sample(&self) -> anyhow::Result<HostCounters> {
        metrics::host_counters(&self.data_dir).await
    }

    async fn sample(&self, id: Uuid) -> anyhow::Result<VmCounters> {
        if self.is_container(id) {
            return self.container_counters(id).await;
        }
        let stats =
            tokio::time::timeout(metrics::QMP_TIMEOUT, self.qmp_cmd(id, "query-blockstats"))
                .await
                .context("QMP no respondió a query-blockstats")??;
        metrics::vm_counters(id, &stats).await
    }

    async fn open_console(
        &self,
        id: Uuid,
        kind: ConsoleKind,
    ) -> anyhow::Result<Box<dyn ConsoleStream>> {
        if self.is_container(id) {
            if kind != ConsoleKind::Serial || !systemd::is_active(id).await? {
                bail!("el contenedor no está en marcha, o no tiene esa consola");
            }
            return self.container_console(id);
        }
        let sock = self.vm_run_dir(id).join(match kind {
            ConsoleKind::Serial => "serial.sock",
            ConsoleKind::Vnc => "vnc.sock",
        });
        if !tokio::fs::try_exists(&sock).await.unwrap_or(false) {
            bail!("la VM no está en ejecución");
        }
        let stream = tokio::time::timeout(Duration::from_secs(2), UnixStream::connect(&sock))
            .await
            .context("la consola no respondió en 2 s")??;
        Ok(Box::new(stream))
    }

    async fn change_cdrom(&self, id: Uuid, slot: u8, iso: Option<&str>) -> anyhow::Result<()> {
        if slot > 1 {
            bail!("ranura de CD no válida: {slot}");
        }
        if !systemd::is_active(id).await? {
            return Ok(());
        }
        let device = format!("cdrom{slot}");
        let mut qmp = self.qmp(id).await?;
        let args = match iso {
            Some(n) if is_iso_name(n) => serde_json::json!({
                "id": device,
                "filename": self.data_dir.join("images").join(n),
                "format": "raw",
            }),
            Some(n) => bail!("nombre de ISO no válido: {n:?}"),
            None => serde_json::json!({"id": device, "force": true}),
        };
        let cmd = if iso.is_some() {
            "blockdev-change-medium"
        } else {
            "eject"
        };
        qmp.execute(cmd, Some(args)).await?;
        Ok(())
    }

    async fn store_iso(
        &self,
        name: &str,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<u64> {
        storage::store_iso(&self.data_dir, name, data, max_bytes)
            .await
            .map_err(image_err)
    }

    async fn download_iso(
        &self,
        spec: &DownloadSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        let (bytes, token) = download::download(&self.data_dir, spec, progress.clone())
            .await
            .map_err(|e| match e {
                download::DownloadError::Storage(s) => image_err(s),
                e => e.into(),
            })?;
        if is_container_image(&spec.name) {
            self.build_template(token, &spec.name, progress).await?;
        }
        Ok(bytes)
    }

    async fn delete_image(&self, name: &str) -> anyhow::Result<()> {
        Ok(storage::delete_image(&self.data_dir, name).await?)
    }

    async fn resize_disk(&self, id: Uuid, size_gb: u32) -> anyhow::Result<()> {
        if systemd::is_active(id).await? {
            bail!("la instancia está en ejecución; detenla antes de agrandar su disco");
        }
        let disk = storage::instance_dir(&self.data_dir, id).join("disk0.qcow2");
        Ok(storage::resize_disk(&disk, size_gb).await?)
    }

    async fn create_data_disk(&self, id: Uuid, slot: u8, size_gb: u32) -> anyhow::Result<()> {
        let disk = data_disk_path(&self.data_dir, id, slot)?;
        if disk.exists() {
            bail!("la VM ya tiene el disco {slot}");
        }
        let r = async {
            storage::create_blank_disk(&disk, size_gb).await?;
            if !systemd::is_active(id).await? {
                return Ok(());
            }
            self.forget_booted(id).await?;
            hotplug::plug_disk(&mut self.qmp(id).await?, slot, &disk).await
        }
        .await;
        if r.is_err() {
            let _ = tokio::fs::remove_file(&disk).await;
            lvm::tidy(&storage::instance_dir(&self.data_dir, id)).await;
        }
        r
    }

    async fn format_data_disk(&self, id: Uuid, slot: u8) -> anyhow::Result<()> {
        if systemd::is_active(id).await? {
            bail!("apaga el contenedor para añadirle un disco");
        }
        let disk = data_disk_path(&self.data_dir, id, slot)?;
        let r = self.format_disk_of(id, &disk).await;
        r.map_err(|e| ContainerError(format!("no se pudo preparar el disco: {e:#}")).into())
    }

    async fn resize_data_disk(&self, id: Uuid, slot: u8, size_gb: u32) -> anyhow::Result<()> {
        let disk = data_disk_path(&self.data_dir, id, slot)?;
        if !systemd::is_active(id).await? {
            return Ok(storage::resize_disk(&disk, size_gb).await?);
        }
        lvm::grow(&disk, u64::from(size_gb) << 30).await?;
        let mut qmp = self.qmp(id).await?;
        tokio::time::timeout(
            Duration::from_secs(30),
            hotplug::grow_disk(&mut qmp, slot, size_gb),
        )
        .await
        .context("QMP no respondió en 30 s")?
    }

    async fn delete_data_disk(&self, id: Uuid, slot: u8) -> anyhow::Result<()> {
        let disk = data_disk_path(&self.data_dir, id, slot)?;
        if systemd::is_active(id).await? {
            self.forget_booted(id).await?;
            self.unplug_disk(id, slot).await?;
        }
        storage::ignore_missing(tokio::fs::remove_file(&disk).await)?;
        lvm::tidy(&storage::instance_dir(&self.data_dir, id)).await;
        Ok(())
    }

    async fn give_data_disk(&self, from: (Uuid, u8), to: (Uuid, u8)) -> anyhow::Result<()> {
        let old = data_disk_path(&self.data_dir, from.0, from.1)?;
        let new = data_disk_path(&self.data_dir, to.0, to.1)?;
        for id in [from.0, to.0] {
            if systemd::is_active(id).await? || self.has_saved_ram(id).await? {
                bail!("las dos VMs tienen que estar apagadas");
            }
        }
        Ok(storage::give_disk(&old, &new).await?)
    }

    async fn set_disk_options(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()> {
        // De un contenedor en marcha solo cambia si entra en las copias.
        if spec.container.is_some() || !systemd::is_active(spec.id).await? {
            return Ok(());
        }
        let options = disk_options_at(&spec.disk_options, slot);
        hotplug::limit_disk(&mut self.qmp(spec.id).await?, slot, &options).await
    }

    async fn set_stop_plan(&self, id: Uuid, plan: StopPlan) -> anyhow::Result<()> {
        self.write_stop_plan(id, plan).await
    }

    async fn set_cpu_limit(&self, id: Uuid, percent: Option<u32>) -> anyhow::Result<()> {
        if !systemd::is_active(id).await? {
            return Ok(());
        }
        systemd::set_cpu_limit(id, percent).await
    }

    async fn usb_devices(&self) -> anyhow::Result<Vec<UsbDevice>> {
        usb::list()
    }

    async fn pci_devices(&self) -> anyhow::Result<Vec<PciDevice>> {
        pci::list().await
    }

    async fn check_folder(&self, path: &str) -> anyhow::Result<()> {
        systemd::has_virtiofsd()?;
        folders::check(path, &self.data_dir)
    }

    async fn host_disks(&self) -> anyhow::Result<Vec<HostDisk>> {
        disks::list().await
    }

    async fn create_thin_pool(&self, disk: &str, name: &str) -> anyhow::Result<()> {
        disks::create_pool(disk, name).await
    }

    async fn format_disk(&self, disk: &str, uuid: Uuid) -> anyhow::Result<()> {
        disks::format(disk, uuid).await
    }

    async fn mount_disk_store(&self, name: &str, uuid: Uuid) -> anyhow::Result<()> {
        backup::mount_disk(&self.data_dir, name, uuid).await
    }

    async fn services(&self) -> anyhow::Result<Vec<Service>> {
        services::list().await
    }

    async fn restart_service(&self, name: &str) -> anyhow::Result<()> {
        services::restart(name).await
    }

    async fn set_service(&self, name: &str, on: bool) -> anyhow::Result<()> {
        services::set(name, on).await
    }

    async fn hosts_file(&self) -> anyhow::Result<String> {
        hosts::read().await
    }

    async fn set_hosts_file(&self, before: &str, text: &str) -> anyhow::Result<()> {
        hosts::write(before, text).await
    }

    async fn wake_host(&self, mac: &str) -> anyhow::Result<()> {
        hosts::wake(mac).await
    }

    async fn changelog(&self, package: &str) -> anyhow::Result<String> {
        updates::changelog(&self.data_dir, package).await
    }

    async fn remove_thin_pool(&self, name: &str) -> anyhow::Result<()> {
        disks::remove_pool(name).await
    }

    async fn clear_disk_store(&self, name: &str, uuid: Uuid) -> anyhow::Result<()> {
        disks::clear_store(&self.data_dir, name, uuid).await
    }

    async fn host_network(&self) -> anyhow::Result<HostNetwork> {
        hostnet::read().await
    }

    async fn preview_network(&self, new: &[NetIface]) -> anyhow::Result<NetPreview> {
        hostnet::preview(new).await
    }

    async fn apply_network(&self, new: &[NetIface]) -> anyhow::Result<Trial> {
        hostnet::apply(&self.data_dir, new).await
    }

    async fn host_firewall(&self) -> anyhow::Result<HostFirewall> {
        hostfw::read(&self.data_dir).await
    }

    async fn apply_host_firewall(&self, new: &HostFirewall) -> anyhow::Result<Trial> {
        hostfw::apply(&self.data_dir, new).await
    }

    async fn access_log(&self) -> anyhow::Result<Vec<LogEntry>> {
        hostfw::log().await
    }

    async fn trial_status(&self) -> anyhow::Result<Option<TrialStatus>> {
        guard::status(&self.data_dir)
    }

    async fn trial(&self, op: &TrialOp) -> anyhow::Result<()> {
        match op {
            TrialOp::Confirm(token) => guard::confirm(&self.data_dir, token.as_deref()),
            TrialOp::Undo => guard::cancel(&self.data_dir).await,
        }
    }

    async fn power(&self, action: PowerAction) -> anyhow::Result<()> {
        services::power(action).await
    }

    async fn host_settings(&self) -> anyhow::Result<HostSettings> {
        settings::read().await
    }

    async fn set_host_settings(&self, new: &SetHostSettings) -> anyhow::Result<()> {
        settings::write(new).await
    }

    async fn host_ssh(&self) -> anyhow::Result<Option<HostSsh>> {
        ssh::read().await
    }

    async fn change_ssh(&self, change: &SshChange) -> anyhow::Result<()> {
        ssh::change(change).await
    }

    async fn host_updates(&self) -> anyhow::Result<HostUpdates> {
        updates::list().await
    }

    async fn start_updates(&self, action: UpdateAction) -> anyhow::Result<()> {
        updates::start(&self.data_dir, action).await
    }

    async fn log(&self, query: &LogQuery) -> anyhow::Result<Vec<LogEntry>> {
        services::log(query).await
    }

    async fn set_usb(&self, id: Uuid, devices: &[String]) -> anyhow::Result<()> {
        if !systemd::is_active(id).await? {
            return Ok(());
        }
        usb::set(&mut self.qmp(id).await?, devices).await
    }

    async fn plug_nic(&self, id: Uuid, nic: &ExtraNic) -> anyhow::Result<()> {
        // El hueco acaba en el nombre del tap.
        if !(1..=MAX_EXTRA_NICS).contains(&nic.slot) {
            bail!("tarjeta {} fuera de rango", nic.slot);
        }
        self.forget_booted(id).await?;
        hotplug::plug_nic(&mut self.qmp(id).await?, nic, &nic_tap_name(id, nic.slot)).await
    }

    async fn unplug_nic(&self, id: Uuid, slot: u8) -> anyhow::Result<()> {
        if !systemd::is_active(id).await? {
            return Ok(());
        }
        self.forget_booted(id).await?;
        if !self.unplug(id, "nic", slot).await? {
            bail!(
                "el sistema invitado no soltó la tarjeta {slot} en {} s; inténtalo otra vez o apaga la VM",
                UNPLUG_WAIT.as_secs()
            )
        }
        hotplug::drop_netdev(&mut self.qmp(id).await?, slot).await;
        Ok(net::drop_limit(&nic_tap_name(id, slot)).await?)
    }

    async fn move_nic(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()> {
        let (bridge, options) = spec
            .nic_at(slot)
            .with_context(|| format!("la VM no tiene la tarjeta {slot}"))?;
        if !net::bridge_exists(bridge).await {
            bail!("este nodo no tiene el puente de red {bridge}");
        }
        if spec.container.is_some() {
            return self.live_container_nic(spec).await;
        }
        if slot == 0 && spec.uses_cloud_init() {
            let seed = storage::instance_dir(&self.data_dir, spec.id).join("seed.iso");
            cloudinit::build_seed(spec, &seed).await?;
        }
        if systemd::is_active(spec.id).await? {
            let tap = nic_tap_name(spec.id, slot);
            let mut qmp = self.qmp(spec.id).await?;
            hotplug::move_nic(&mut qmp, slot, &tap, bridge, !options.link_down).await?;
        }
        Ok(())
    }

    async fn write_cloud_init(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        if !spec.uses_cloud_init() {
            bail!("la VM no tiene disco cloud-init");
        }
        let seed = storage::instance_dir(&self.data_dir, spec.id).join("seed.iso");
        Ok(cloudinit::build_seed(spec, &seed).await?)
    }

    async fn set_nic_options(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()> {
        let (_, options) = spec
            .nic_at(slot)
            .with_context(|| format!("la VM no tiene la tarjeta {slot}"))?;
        if spec.container.is_some() {
            return self.live_container_nic(spec).await;
        }
        if systemd::is_active(spec.id).await? {
            return self.apply_nic_options(spec.id, slot, options).await;
        }
        // El disco cloud-init reconoce la tarjeta principal por su MAC.
        if slot == 0 && spec.uses_cloud_init() {
            let seed = storage::instance_dir(&self.data_dir, spec.id).join("seed.iso");
            cloudinit::build_seed(spec, &seed).await?;
        }
        Ok(())
    }

    async fn snapshot(&self, id: Uuid, op: SnapshotOp, name: &str) -> anyhow::Result<()> {
        // El agente corre como root: el nombre acaba en la línea de comandos de qemu-img.
        if !is_snapshot_name(name) {
            bail!("nombre de instantánea no válido");
        }
        if !systemd::is_active(id).await? {
            return Ok(storage::snapshot(&self.data_dir, id, op, name).await?);
        }
        let disks = storage::vm_disks(&self.data_dir, id)
            .into_iter()
            .map(|slot| format!("disk{slot}"));
        let dir = storage::instance_dir(&self.data_dir, id);
        let mut qmp = self.qmp(id).await?;
        match op {
            SnapshotOp::Create => {
                drop(qmp);
                self.settle(id).await;
                self.snapshot_live(id, name, false).await?;
            }
            SnapshotOp::Delete => {
                let blocks = backup::blocks(&mut qmp).await?;
                for device in disks {
                    let has = blocks
                        .as_array()
                        .and_then(|b| b.iter().find(|d| d["device"] == device.as_str()))
                        .and_then(|d| d["inserted"]["image"]["snapshots"].as_array())
                        .is_some_and(|s| s.iter().any(|s| s["name"] == name));
                    if has {
                        let args = serde_json::json!({ "device": device, "name": name });
                        qmp.execute("blockdev-snapshot-delete-internal-sync", Some(args))
                            .await?;
                    }
                }
                storage::drop_snapshot_state(&dir, name).await?;
            }
            SnapshotOp::Revert => bail!("apaga la VM antes de volver a una instantánea"),
        }
        Ok(())
    }

    async fn snapshot_ram(
        &self,
        spec: &InstanceSpec,
        name: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.take_ram_snapshot(spec, name, progress).await
    }

    async fn revert_ram(&self, spec: &InstanceSpec, name: &str) -> anyhow::Result<()> {
        self.revert_ram_snapshot(spec, name).await
    }

    async fn resize_live(&self, id: Uuid, change: &LiveResize) -> anyhow::Result<()> {
        if !systemd::is_active(id).await? {
            bail!("la VM no está en ejecución");
        }
        if self.is_container(id) {
            if change.disk_gb.is_some() {
                bail!("apaga el contenedor para ampliar su disco");
            }
            let c = change;
            return self
                .resize_container(id, c.vcpus, c.memory_mb, c.swap_mb)
                .await;
        }
        if let Some(gb) = change.disk_gb {
            let disk = storage::instance_dir(&self.data_dir, id).join("disk0.qcow2");
            lvm::grow(&disk, u64::from(gb) << 30).await?;
        }
        if change.vcpus.is_some() || change.memory_mb.is_some() {
            self.forget_booted(id).await?;
        }
        let mut qmp = self.qmp(id).await?;
        tokio::time::timeout(
            Duration::from_secs(30),
            hotplug::apply(&mut qmp, change.vcpus, change.memory_mb, change.disk_gb),
        )
        .await
        .context("QMP no respondió en 30 s")?
    }

    async fn clone_disk(
        &self,
        id: Uuid,
        image: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        if systemd::is_active(id).await? {
            bail!("la instancia está en ejecución; detenla antes de clonar su disco");
        }
        storage::clone_disk(&self.data_dir, id, image, progress)
            .await
            .map_err(image_err)
    }

    async fn move_disks(
        &self,
        id: Uuid,
        store: Option<&str>,
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        if systemd::is_active(id).await? {
            bail!("apaga la VM antes de mover sus discos");
        }
        let _working = self.work_on(id)?;
        let dir = storage::instance_dir(&self.data_dir, id);
        let (shared, pool) = match store {
            Some(pool) if is_thin_pool(pool) => {
                lvm::check_pool(pool).await?;
                (None, Some(pool))
            }
            Some(store) => (Some(backup::store_dir(&self.data_dir, store).await?), None),
            None => (None, None),
        };
        let to = store.unwrap_or("local");
        let _ = progress
            .send(Progress::Log(format!("copiando los discos a {to}")))
            .await;
        // Entre un pool y un NFS se pasa por la carpeta local del nodo.
        let mut moved = false;
        if pool.is_none() && lvm::pool_of(&dir).await?.is_some() {
            storage::move_to_pool(&self.data_dir, id, None, limit, progress.clone()).await?;
            moved = true;
        }
        if shared.is_some() || dir.is_symlink() || pool.is_none() && !moved {
            storage::move_instance_dir(&self.data_dir, id, shared.as_deref(), limit).await?;
        }
        if pool.is_some() {
            storage::move_to_pool(&self.data_dir, id, pool, limit, progress).await?;
        }
        Ok(())
    }

    async fn clone_vm_files(
        &self,
        src: Uuid,
        id: Uuid,
        linked: bool,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        if systemd::is_active(id).await? {
            bail!("la VM nueva debe estar apagada");
        }
        let _working = self.work_on(id)?;
        let qga = self.qga_sock(src);
        let live = if systemd::is_active(src).await? {
            if linked {
                bail!("un clon enlazado exige la VM origen apagada");
            }
            self.settle(src).await;
            Some((self.qmp(src).await?, qga.as_path()))
        } else {
            None
        };
        storage::clone_vm_files(&self.data_dir, src, id, linked, live, progress).await?;
        Ok(())
    }

    async fn read_vm_file(
        &self,
        id: Uuid,
        file: &str,
    ) -> anyhow::Result<(u64, Box<dyn AsyncRead + Send + Unpin>)> {
        if let Some(file) = file.strip_prefix(REPLICA_PREFIX) {
            let (size, f) = replica::open(&self.data_dir, id, file).await?;
            return Ok((size, Box::new(f)));
        }
        if !is_vm_file(file) {
            bail!("fichero de VM no válido: {file:?}");
        }
        if systemd::is_active(id).await? {
            bail!("apaga la VM antes de migrarla");
        }
        let (size, f) = storage::open_vm_file(&self.data_dir, id, file).await?;
        Ok((size, Box::new(f)))
    }

    async fn write_vm_file(
        &self,
        id: Uuid,
        file: &str,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<u64> {
        if let Some(file) = file.strip_prefix(REPLICA_PREFIX) {
            let dir = replica::incoming(&self.data_dir, id, file).await?;
            let done = storage::write_file(&dir, file, data, max_bytes).await;
            return done.map_err(image_err);
        }
        if !is_vm_file(file) {
            bail!("fichero de VM no válido: {file:?}");
        }
        if systemd::is_active(id).await? {
            bail!("la VM está encendida en este nodo");
        }
        storage::write_vm_file(&self.data_dir, id, file, data, max_bytes)
            .await
            .map_err(image_err)
    }

    async fn read_image(
        &self,
        name: &str,
    ) -> anyhow::Result<(u64, Box<dyn AsyncRead + Send + Unpin>)> {
        let (size, f) = storage::open_image(&self.data_dir, name)
            .await
            .map_err(image_err)?;
        Ok((size, Box::new(f)))
    }

    async fn stage_import(
        &self,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<Uuid> {
        import::stage(&self.data_dir, data, max_bytes)
            .await
            .map_err(image_err)
    }

    async fn import_disk(
        &self,
        token: Uuid,
        name: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        // Un qcow2 ya hecho solo llega de otro nodo: el control no deja subirlo con este nombre.
        if is_container_image(name) && !import::is_qcow2(&self.data_dir, token).await? {
            return self.build_template(token, name, progress).await;
        }
        import::import(&self.data_dir, token, name, progress)
            .await
            .map_err(image_err)
    }

    async fn backup(
        &self,
        id: Uuid,
        store: &str,
        file: &str,
        chain: Option<&BackupChain>,
        skip: &[u8],
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        if let Some(s3) = self.s3_store(store) {
            return self
                .backup_to_s3(&s3, id, file, chain, skip, limit, progress)
                .await;
        }
        let dir = backup::store_dir(&self.data_dir, store).await?;
        self.backup_to(&dir, id, file, chain, skip, limit, progress)
            .await
    }

    async fn has_backup_base(
        &self,
        id: Uuid,
        store: &str,
        chain: &BackupChain,
    ) -> anyhow::Result<bool> {
        if !systemd::is_active(id).await? {
            return Ok(false);
        }
        let s3 = self.s3_store(store);
        let dir = match s3 {
            Some(_) => self.s3_bases(id, chain.job),
            None => backup::store_dir(&self.data_dir, store).await?,
        };
        let blocks = backup::blocks(&mut self.qmp(id).await?).await?;
        let names: Vec<_> = storage::vm_disks(&self.data_dir, id)
            .into_iter()
            .filter_map(|slot| backup::base_of(&blocks, &dir, &format!("disk{slot}"), chain))
            .collect();
        // Lo que hay en el nodo son sustitutos: las copias pueden haberse borrado del bucket.
        Ok(!names.is_empty()
            && match s3 {
                Some(s3) => s3::all_there(&s3, &names).await?,
                None => true,
            })
    }

    async fn restore_backup(
        &self,
        id: Uuid,
        store: &str,
        file: &str,
        data_disks: &[u8],
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        if systemd::is_active(id).await? {
            bail!("apaga la VM antes de restaurar una copia");
        }
        let _working = self.work_on(id)?;
        let names = backup::files(file);
        let (dir, _spool, progress) = self
            .open_backup(store, names, true, limit, progress)
            .await?;
        backup::restore(&self.data_dir, &dir, id, file, data_disks, limit, progress)
            .await
            .map_err(image_err)
    }

    async fn backup_to_image(
        &self,
        store: &str,
        file: &str,
        name: &str,
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let names = vec![file.to_owned()];
        let (dir, _spool, progress) = self
            .open_backup(store, names, true, limit, progress)
            .await?;
        backup::to_image(&self.data_dir, &dir, file, name, limit, progress)
            .await
            .map_err(image_err)
    }

    async fn verify_backup(
        &self,
        store: &str,
        file: &str,
        data_disks: &[u8],
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let names = backup::files(file);
        let (dir, _spool, progress) = self
            .open_backup(store, names, false, None, progress)
            .await?;
        backup::verify(&dir, file, data_disks, progress)
            .await
            .map_err(image_err)
    }

    async fn delete_backup(&self, store: &str, file: &str) -> anyhow::Result<()> {
        if let Some(s3) = self.s3_store(store) {
            return Ok(s3::delete(&s3, file).await?);
        }
        let dir = backup::store_dir(&self.data_dir, store).await?;
        Ok(backup::delete(&dir, file).await?)
    }
    async fn mount_backup_store(
        &self,
        name: &str,
        server: &str,
        export: &str,
    ) -> anyhow::Result<()> {
        backup::mount_store(&self.data_dir, name, server, export).await
    }
    async fn set_proxy(&self, proxy: Option<&Proxy>) -> anyhow::Result<()> {
        nidal_common::set_proxy(proxy.cloned());
        updates::set_proxy(&self.data_dir, proxy).await
    }
    async fn set_s3_store(&self, name: &str, s3: &S3Store) -> anyhow::Result<()> {
        backup::check_store_name(name)?;
        // El control lo repite en cada vuelta: solo se prueba lo que cambia.
        if self.s3_store(name).as_ref() == Some(s3) {
            return Ok(());
        }
        let errors = validate_s3(s3);
        if let Some(e) = errors.first() {
            bail!("{}: {}", e.field, e.message);
        }
        s3::check(s3).await?;
        self.s3.lock().unwrap().insert(name.to_owned(), s3.clone());
        Ok(())
    }
    async fn mounted_stores(&self) -> anyhow::Result<HashMap<String, Option<(u64, u64)>>> {
        let mut all = backup::mounted(&self.data_dir).await?;
        all.extend(self.s3.lock().unwrap().keys().map(|n| (n.clone(), None)));
        Ok(all)
    }
    async fn unmount_backup_store(&self, name: &str) -> anyhow::Result<()> {
        self.s3.lock().unwrap().remove(name);
        backup::unmount_store(&self.data_dir, name).await
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::Instant;

    use nidal_common::{DiskOptions, NicSpec};

    use super::*;

    struct StopOnDrop(Uuid);
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            let _ = Command::new("systemctl")
                .args(["stop", &format!("nidal-vm-{}.service", self.0)])
                .output();
        }
    }

    /// Bridge de prueba, borrado al terminar.
    struct TestBridge(&'static str);
    impl TestBridge {
        fn new(name: &'static str) -> Self {
            sh(&format!(
                "ip link add {name} type bridge && ip link set {name} up"
            ));
            Self(name)
        }
    }
    impl Drop for TestBridge {
        fn drop(&mut self) {
            sh(&format!("ip link del {}", self.0));
        }
    }

    /// Pool de volúmenes finos en un fichero, borrado al terminar.
    struct TestPool(String);
    impl TestPool {
        /// `None` si el host no tiene LVM.
        fn new(img: &Path) -> Option<Self> {
            let dev = sh(&format!(
                "command -v lvcreate thin_check >/dev/null && modprobe dm-thin-pool && truncate -s 5G {0} && losetup -f --show {0}",
                img.display()
            ));
            if dev.is_empty() {
                return None;
            }
            let made = sh(&format!(
                "vgcreate -q nidaltest {dev} >&2 && lvcreate -q --type thin-pool -L 4G -n vms nidaltest >&2 && echo sí"
            ));
            let pool = Self(dev);
            assert_eq!(made, "sí");
            Some(pool)
        }
    }
    impl Drop for TestPool {
        fn drop(&mut self) {
            sh(&format!(
                "vgremove -q -ff -y nidaltest; pvremove -q -ff -y {0}; losetup -d {0}",
                self.0
            ));
        }
    }

    /// Un CD que se porta como el de Windows: cinco segundos para pulsar una tecla y, si se pulsa, lee
    /// 64 MB y se queda esperando una línea.
    fn press_any_key_iso(tmp: &Path, iso: &Path) {
        let boot = tmp.join("cd/boot/grub");
        std::fs::create_dir_all(&boot).unwrap();
        let menu = "serial --unit=0 --speed=115200\nterminal_input console\nterminal_output console serial\n\
             set timeout=5\nset r=TECLA\n\
             menuentry caduca { echo SIN-$r; sleep 600; }\n\
             menuentry instala --hotkey=a { echo CON-$r; sha256sum /grande; echo LISTO-$r; read x; }\n";
        std::fs::write(boot.join("grub.cfg"), menu).unwrap();
        let (cd, iso) = (tmp.join("cd"), iso.display());
        let made = sh(&format!(
            "head -c 64M /dev/urandom > {0}/grande && grub-mkrescue -o {iso} {0} >&2 && echo sí",
            cd.display()
        ));
        assert_eq!(made, "sí");
    }

    /// Lo que sale por el puerto serie hasta que aparece `mark`, y durante `extra` más.
    async fn serial_until(s: &mut UnixStream, mark: &str, extra: Duration) -> String {
        use tokio::io::AsyncReadExt;
        let (mut text, mut buf) = (String::new(), [0; 4096]);
        let mut until = tokio::time::Instant::now() + Duration::from_secs(50);
        let mut seen = false;
        while let Ok(n) = tokio::time::timeout_at(until, s.read(&mut buf)).await {
            let n = n.unwrap();
            assert!(n > 0, "puerto serie cerrado: {text}");
            text += &String::from_utf8_lossy(&buf[..n]);
            if !seen && text.contains(mark) {
                seen = true;
                until = tokio::time::Instant::now() + extra;
            }
        }
        assert!(seen, "no llegó {mark}: {text}");
        text
    }

    #[tokio::test]
    #[ignore = "requiere root, KVM y grub-mkrescue"]
    async fn windows_boots_from_its_cd_only_the_first_time() {
        use tokio::io::AsyncReadExt;
        let tmp = tempfile::tempdir().unwrap();
        let (data, run) = (tmp.path().join("data"), tmp.path().join("run"));
        std::fs::create_dir_all(data.join("images")).unwrap();
        if sh("command -v grub-mkrescue").is_empty() {
            eprintln!("sin grub-mkrescue: test omitido");
            return;
        }
        press_any_key_iso(tmp.path(), &data.join("images/win.iso"));
        let agent = Agent::new(data, run);
        let net = serde_json::json!({ "bridge": "nidalbr0", "gateway_cidr": "10.77.0.1/24", "cidr": "10.77.0.0/24", "dns": [] });
        let net: NetworkSpec = serde_json::from_value(net).unwrap();
        agent.ensure_network(&net).await.unwrap();
        let try_it = async |n: u8, firmware: &str, windows: bool| {
            let id = Uuid::new_v4();
            let _guard = StopOnDrop(id);
            let spec = serde_json::json!({
                "id": id, "name": format!("agent-tecla{n}"), "vcpus": 1, "memory_mb": 512,
                "firmware": firmware, "image": "win.iso", "image_format": "iso", "disk_gb": 1,
                "nic": { "mac": format!("52:54:00:aa:cc:0{n}"), "ip_cidr": null, "gateway": null, "dns": [], "bridge": "nidalbr0" },
                "user": "", "ssh_keys": [], "cdroms": ["win.iso", null], "disk_bus": "sata",
                "nic_model": "e1000", "rtc_local": windows,
            });
            let spec: InstanceSpec = serde_json::from_value(spec).unwrap();
            agent.create_instance(&spec).await.unwrap();
            agent.start(&spec).await.unwrap();
            let sock = agent.vm_run_dir(id).join("serial.sock");
            let mut serial = UnixStream::connect(&sock).await.unwrap();
            if windows {
                // Las pulsadas mientras empezaba a cargar las guarda el firmware y salen de golpe; después, ninguna.
                serial_until(&mut serial, "LISTO-TECLA", Duration::from_secs(1)).await;
                let mut late = [0; 64];
                let late = tokio::time::timeout(Duration::from_secs(3), serial.read(&mut late));
                assert!(late.await.is_err(), "{firmware}: se siguen pulsando teclas");
                // El reinicio de la instalación, y un segundo encendido.
                agent.reset(id).await.unwrap();
                serial_until(&mut serial, "SIN-TECLA", Duration::ZERO).await;
                agent.destroy(id).await.unwrap();
                agent.start(&spec).await.unwrap();
                serial = UnixStream::connect(&sock).await.unwrap();
            }
            serial_until(&mut serial, "SIN-TECLA", Duration::ZERO).await;
            agent.destroy(id).await.unwrap();
        };
        tokio::join!(
            try_it(1, "bios", true),
            try_it(2, "uefi", true),
            try_it(3, "bios", false)
        );
    }

    /// Una VM con los discos en volúmenes finos hace lo mismo que con ficheros, sin dejar volúmenes
    /// sueltos.
    #[tokio::test]
    #[ignore = "requiere root, KVM y LVM"]
    async fn thin_pool_disks() {
        let tmp = tempfile::tempdir().unwrap();
        let Some(_pool) = TestPool::new(&tmp.path().join("pv")) else {
            eprintln!("sin LVM: test omitido");
            return;
        };
        let (data, run) = (tmp.path().join("data"), tmp.path().join("run"));
        std::fs::create_dir_all(data.join("images")).unwrap();
        std::fs::write(data.join("images/min.iso"), vec![0; 1 << 20]).unwrap();
        let agent = Agent::new(data.clone(), run);
        let net = NetworkSpec {
            bridge: "nidalbr0".into(),
            gateway_cidr: "10.77.0.1/24".into(),
            cidr: "10.77.0.0/24".into(),
            dns: vec![],
        };
        agent.ensure_network(&net).await.unwrap();
        let pools = agent.host_info().await.unwrap().thin_pools;
        let pool = pools.iter().find(|p| p.name == "nidaltest/vms").unwrap();
        assert!(pool.size == 4 << 30 && pool.free > 3 << 30, "{pool:?}");

        let [id, copy, linked] = [(); 3].map(|()| Uuid::new_v4());
        let _guards = [id, copy, linked].map(StopOnDrop);
        let spec = |id: Uuid, store: Option<&str>| InstanceSpec {
            id,
            name: "agent-lvm".into(),
            vcpus: 1,
            memory_mb: 256,
            firmware: Firmware::Bios,
            image: "min.iso".into(),
            image_format: ImageFormat::Iso,
            cdroms: [None, None],
            disk_bus: Default::default(),
            nic_model: Default::default(),
            extra_nics: vec![],
            data_disks: vec![1],
            port_disks: vec![1],
            disk_options: vec![],
            store: store.map(str::to_owned),
            ha: false,
            cpu: None,
            tpm: false,
            secure_boot: false,
            display: Default::default(),
            balloon: false,
            cpu_limit: None,
            usb: vec![],
            folders: vec![],
            rtc_local: false,
            boot_order: vec![],
            guest_agent: false,
            container: None,
            root_hash: None,
            disk_gb: 1,
            nic: NicSpec {
                mac: "52:54:00:aa:bb:07".into(),
                ip_cidr: None,
                gateway: None,
                dns: vec![],
                bridge: "nidalbr0".into(),
                options: Default::default(),
            },
            user: String::new(),
            ssh_keys: vec![],
        };
        let progress = || {
            let (tx, mut rx) = mpsc::channel(64);
            tokio::spawn(async move { while rx.recv().await.is_some() {} });
            tx
        };
        let disk =
            |id: Uuid, n: u8| storage::instance_dir(&data, id).join(format!("disk{n}.qcow2"));
        let io = |disk: &Path, cmd: &str| {
            let ok = sh(&format!(
                "qemu-io -c '{cmd}' {} 2>&1 | grep -qiE 'fail|error|could not' && echo mal || echo bien",
                disk.display()
            ));
            ok == "bien"
        };
        let volumes = || sh("lvs --noheadings nidaltest | grep -c nidal-");

        let missing = spec(id, Some("nidaltest/otro"));
        assert!(agent.create_instance(&missing).await.is_err());
        assert!(!storage::instance_dir(&data, id).exists());

        let vm = spec(id, Some("nidaltest/vms"));
        agent.create_instance(&vm).await.unwrap();
        agent.create_data_disk(id, 1, 1).await.unwrap();
        assert!(lvm::is_volume(&disk(id, 0)) && lvm::is_volume(&disk(id, 1)));
        assert_eq!(volumes(), "2");

        // Reescribir casi todo el disco tras una instantánea no cabía en el volumen de partida.
        assert!(io(&disk(id, 0), "write -P 1 0 560M"));
        let snapshot = |op, name| agent.snapshot(id, op, name);
        snapshot(SnapshotOp::Create, "antes").await.unwrap();
        assert!(io(&disk(id, 0), "write -P 2 0 560M"));
        snapshot(SnapshotOp::Revert, "antes").await.unwrap();
        assert!(io(&disk(id, 0), "read -P 1 0 560M"));
        assert!(
            !io(&disk(id, 0), "read -P 2 0 560M"),
            "io no detecta fallos"
        );

        // Al disco local y de vuelta, con su instantánea.
        agent.move_disks(id, None, None, progress()).await.unwrap();
        assert!(!lvm::is_volume(&disk(id, 0)) && !disk(id, 0).is_symlink());
        assert_eq!(volumes(), "0");
        assert!(io(&disk(id, 0), "read -P 1 0 560M"));
        // Repetirlo no hace nada: el control pudo no enterarse.
        agent.move_disks(id, None, None, progress()).await.unwrap();
        assert!(io(&disk(id, 0), "read -P 1 0 560M"));
        let pool = Some("nidaltest/vms");
        agent.move_disks(id, pool, None, progress()).await.unwrap();
        assert_eq!(volumes(), "2");
        snapshot(SnapshotOp::Delete, "antes").await.unwrap();

        // Encendida: instantánea, disco nuevo, agrandar y clonar.
        agent.start(&vm).await.unwrap();
        // Con la RAM: vuelve a los discos del pool y sigue.
        agent.snapshot_ram(&vm, "ram", progress()).await.unwrap();
        agent.destroy(id).await.unwrap();
        assert!(io(&disk(id, 0), "write -P 7 0 8M"));
        agent.revert_ram(&vm, "ram").await.unwrap();
        assert!(io(&disk(id, 0), "read -P 1 0 560M"));
        agent.wake(id).await.unwrap();
        snapshot(SnapshotOp::Delete, "ram").await.unwrap();
        snapshot(SnapshotOp::Create, "viva").await.unwrap();
        agent.create_data_disk(id, 2, 1).await.unwrap();
        assert_eq!(volumes(), "3");
        agent.resize_data_disk(id, 1, 2).await.unwrap();
        let hmp = async |cmd: &str| {
            let mut qmp = agent.qmp(id).await.unwrap();
            hotplug::hmp(&mut qmp, cmd).await.unwrap()
        };
        let out = hmp("qemu-io disk1 \"write -P 3 1500M 64M\"").await;
        assert!(!out.contains("fail"), "{out}");
        agent.create_instance(&spec(copy, pool)).await.unwrap();
        agent
            .clone_vm_files(id, copy, false, progress())
            .await
            .unwrap();
        // Los tres de la copia; el disco vacío con el que nació, no.
        assert_eq!(volumes(), "6");
        assert!(io(&disk(copy, 0), "read -P 1 0 560M"));
        assert!(io(&disk(copy, 1), "read -P 3 1500M 64M"));
        agent.destroy(id).await.unwrap();
        snapshot(SnapshotOp::Delete, "viva").await.unwrap();
        agent.delete_data_disk(id, 2).await.unwrap();
        assert_eq!(volumes(), "5");

        // Copia y restauración.
        agent
            .backup(id, "local", "c.qcow2", None, &[], None, progress())
            .await
            .unwrap();
        assert!(io(&disk(id, 0), "write -P 9 0 8M"));
        agent
            .restore_backup(id, "local", "c.qcow2", &[1], None, progress())
            .await
            .unwrap();
        assert!(io(&disk(id, 0), "read -P 1 0 560M"));
        assert!(lvm::is_volume(&disk(id, 0)));
        assert_eq!(volumes(), "5");

        // Clon enlazado, y el fichero que viaja al migrar.
        agent.create_instance(&spec(linked, pool)).await.unwrap();
        agent
            .clone_vm_files(id, linked, true, progress())
            .await
            .unwrap();
        assert!(io(&disk(linked, 0), "read -P 1 0 560M"));
        agent.start(&spec(linked, pool)).await.unwrap();
        // LVM no deja borrar un volumen abierto: los de la VM siguen en su sitio.
        lvm::tidy(&storage::instance_dir(&data, linked)).await;
        agent.destroy(linked).await.unwrap();
        let (size, _) = agent.read_vm_file(linked, "disk1.qcow2").await.unwrap();
        assert!((64 << 20..200 << 20).contains(&size), "{size}");

        // Un disco que pasa a otra VM es ya suyo: ni se pierde con la vieja ni sobra en la nueva.
        assert!(io(&disk(copy, 1), "write -P 5 0 8M"));
        assert!(agent.give_data_disk((copy, 1), (id, 1)).await.is_err());
        agent.give_data_disk((copy, 1), (id, 3)).await.unwrap();
        assert!(disk(copy, 1).symlink_metadata().is_err());
        lvm::tidy(&storage::instance_dir(&data, id)).await;
        let before: u32 = volumes().parse().unwrap();
        // `copy` se queda con dos: el del sistema y el 2.
        agent.delete_instance(copy).await.unwrap();
        assert_eq!(volumes().parse::<u32>().unwrap(), before - 2);
        assert!(io(&disk(id, 3), "read -P 5 0 8M"));

        for vm in [linked, copy, id] {
            agent.delete_instance(vm).await.unwrap();
            assert!(!storage::instance_dir(&data, vm).exists());
        }
        assert_eq!(volumes(), "0");
    }

    /// Solo se cercan las VMs con la marca HA en su directorio de ejecución.
    #[test]
    fn only_ha_marked_vms_are_fenced() {
        let dir = tempfile::tempdir().unwrap();
        let agent = Agent::new(dir.path().join("data"), dir.path().join("run"));
        let (ha, plain) = (Uuid::new_v4(), Uuid::new_v4());
        for id in [ha, plain] {
            std::fs::create_dir_all(agent.vm_run_dir(id)).unwrap();
        }
        std::fs::write(agent.vm_run_dir(ha).join(HA_MARK), b"").unwrap();
        assert_eq!(agent.ha_marked(vec![ha, plain]), [ha]);
    }

    fn sh(cmd: &str) -> String {
        let o = Command::new("sh").args(["-c", cmd]).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    }

    async fn wait_ssh_port(ip: &str) {
        for _ in 0..120 {
            if tokio::time::timeout(
                Duration::from_secs(1),
                tokio::net::TcpStream::connect((ip, 22)),
            )
            .await
            .is_ok_and(|r| r.is_ok())
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        panic!("la VM no abrió el puerto 22 en 60 s");
    }

    /// Migra la VM a un destino que solo guarda lo que recibe; el origen queda en pausa. A 64 MiB/s, que se
    /// comprueban.
    async fn send_to_memory(agent: &Agent, id: Uuid) -> Vec<u8> {
        let dest = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = dest.local_addr().unwrap();
        const LIMIT: usize = 64 << 20;
        let start = std::time::Instant::now();
        agent
            .migrate_to(id, addr.ip(), addr.port(), Some(LIMIT as u64))
            .await
            .unwrap();
        let (mut from, _) = dest.accept().await.unwrap();
        let mut sent = vec![];
        tokio::io::AsyncReadExt::read_to_end(&mut from, &mut sent)
            .await
            .unwrap();
        let took = start.elapsed().as_secs_f64();
        let least = sent.len() as f64 / LIMIT as f64;
        assert!(took > least * 0.8, "{took} s, y a ese límite son {least} s");
        for _ in 0..50 {
            if agent.migration_status(id).await.unwrap().status == "completed" {
                return sent;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("la migración no acabó");
    }

    /// Necesita root, KVM, systemd y la imagen en `NIDAL_TEST_IMAGE`.
    #[tokio::test]
    #[ignore = "requiere root, KVM y NIDAL_TEST_IMAGE"]
    async fn lifecycle() {
        let image = std::env::var("NIDAL_TEST_IMAGE").expect("NIDAL_TEST_IMAGE");
        let tmp = tempfile::tempdir().unwrap();
        let (data, run) = (tmp.path().join("data"), tmp.path().join("run"));
        std::fs::create_dir_all(data.join("images")).unwrap();
        std::os::unix::fs::symlink(&image, data.join("images/debian-13.qcow2")).unwrap();
        let agent = Agent::new(data.clone(), run.clone());

        agent
            .ensure_network(&NetworkSpec {
                bridge: "nidalbr0".into(),
                gateway_cidr: "10.77.0.1/24".into(),
                cidr: "10.77.0.0/24".into(),
                dns: vec![],
            })
            .await
            .unwrap();
        assert_eq!(agent.list_images().await.unwrap()[0].name, "debian-13");

        let id = Uuid::new_v4();
        let _guard = StopOnDrop(id);
        let key = tmp.path().join("key").display().to_string();
        sh(&format!("ssh-keygen -q -t ed25519 -N '' -f {key}"));
        let spec = InstanceSpec {
            id,
            name: "agent-test".into(),
            vcpus: 1,
            memory_mb: 512,
            firmware: Firmware::Bios,
            image: "debian-13".into(),
            image_format: ImageFormat::Qcow2,
            cdroms: [None, None],
            disk_bus: Default::default(),
            nic_model: Default::default(),
            extra_nics: vec![],
            data_disks: vec![],
            port_disks: vec![],
            disk_options: vec![],
            store: None,
            ha: false,
            cpu: None,
            tpm: true,
            secure_boot: false,
            // Sin gráfica y con balón también se migra y se hiberna.
            display: nidal_common::Display::None,
            balloon: true,
            cpu_limit: Some(150),
            usb: vec![],
            folders: vec![],
            rtc_local: false,
            boot_order: vec![],
            guest_agent: false,
            container: None,
            root_hash: None,
            disk_gb: 10,
            nic: NicSpec {
                mac: "52:54:00:aa:bb:01".into(),
                ip_cidr: Some("10.77.0.50/24".into()),
                gateway: Some("10.77.0.1".into()),
                dns: vec!["1.1.1.1".into()],
                bridge: "nidalbr0".into(),
                options: Default::default(),
            },
            user: "nidal".into(),
            ssh_keys: vec![std::fs::read_to_string(format!("{key}.pub")).unwrap()],
        };

        // (a)
        agent.create_instance(&spec).await.unwrap();
        agent.start(&spec).await.unwrap();
        if let Ok(log) = std::env::var("NIDAL_TEST_SERIAL_LOG") {
            // Diagnóstico opcional: vuelca la consola serie del primer arranque.
            let sock = run.join(id.to_string()).join("serial.sock");
            let _ = Command::new("sh")
                .args(["-c", &format!("nc -U {} > {log} &", sock.display())])
                .spawn();
        }
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Running);
        assert_eq!(sh(&format!("systemctl is-active nidal-vm-{id}")), "active");
        assert_eq!(sh(&format!("systemctl is-active nidal-tpm-{id}")), "active");

        // T29: contadores del cgroup y de QMP
        let first = agent.sample(id).await.unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let second = agent.sample(id).await.unwrap();
        assert!(second.cpu_usec > first.cpu_usec, "{first:?} -> {second:?}");
        assert!(second.mem_bytes > 0);
        assert!(agent.host_sample().await.unwrap().mem_total > 0);
        assert!(!agent.host_info().await.unwrap().kernel.is_empty());

        // T30: el VNC por socket Unix habla RFB
        let mut vnc = agent.open_console(id, ConsoleKind::Vnc).await.unwrap();
        let mut banner = [0u8; 12];
        tokio::io::AsyncReadExt::read_exact(&mut vnc, &mut banner)
            .await
            .unwrap();
        assert_eq!(&banner, b"RFB 003.008\n");
        drop(vnc);
        assert!(agent.list_live().await.unwrap().contains(&id));
        let pid = sh(&format!(
            "systemctl show nidal-vm-{id}.service -p MainPID --value"
        ));
        let cgroup = sh(&format!("ps -o cgroup= -p {pid}"));
        assert!(
            cgroup.contains(&format!("nidal-vm-{id}.service")),
            "{cgroup}"
        );

        // (b)
        agent.pause(id).await.unwrap();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Paused);
        agent.resume(id).await.unwrap();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Running);

        // (c) el invitado debe haber arrancado para atender ACPI
        wait_ssh_port("10.77.0.50").await;

        // Migración en vivo con TPM (docs/fase31-plan.md, D5)
        let guest = |cmd: &str| {
            sh(&format!(
                "ssh -i {key} -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
                 -o ConnectTimeout=5 -o ConnectionAttempts=5 -o LogLevel=ERROR nidal@10.77.0.50 '{cmd}'"
            ))
        };
        let tpm_and_boot =
            "cat /proc/sys/kernel/random/boot_id /sys/class/tpm/tpm0/pcr-sha256/[0-7]";
        // El puerto abre antes de que el invitado acepte sesiones: se espera a la primera.
        let mut before = guest(tpm_and_boot);
        for _ in 0..30 {
            if !before.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            before = guest(tpm_and_boot);
        }
        assert_eq!(before.lines().count(), 9, "{before}");
        // El arranque se midió: los PCR de un TPM nuevo están a cero.
        let pcr0 = before.lines().nth(1).unwrap();
        assert!(pcr0.chars().any(|c| c != '0'), "{before}");
        // Límite de CPU: el del arranque, en marcha y sin él.
        let quota = || {
            sh(&format!(
                "systemctl show nidal-vm-{id} -p CPUQuotaPerSecUSec --value"
            ))
        };
        assert_eq!(quota(), "1.500000s");
        agent.set_cpu_limit(id, None).await.unwrap();
        assert_eq!(quota(), "infinity");
        agent.set_cpu_limit(id, Some(70)).await.unwrap();
        assert_eq!(quota(), "700ms");
        // Balón: lo que el invitado suelta deja de ocupar en el nodo.
        let rss_mb = || {
            sh(&format!("ps -o rss= -p {pid}"))
                .trim()
                .parse::<u64>()
                .unwrap()
                >> 10
        };
        guest("head -c 150M /dev/zero > /dev/shm/b");
        let full = rss_mb();
        guest("rm /dev/shm/b");
        for _ in 0..20 {
            if rss_mb() + 100 < full {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert!(rss_mb() + 100 < full, "{full} -> {} MiB", rss_mb());
        // Si el destino falla, la VM sigue en el origen.
        send_to_memory(&agent, id).await;
        agent.resume(id).await.unwrap();
        assert_eq!(guest(tpm_and_boot), before);

        let sent = send_to_memory(&agent, id).await;
        agent.destroy(id).await.unwrap();
        let state = storage::instance_dir(&data, id).join(TPM_STATE);
        let incoming = state.with_file_name(TPM_INCOMING);
        // Un destino que no llega a recibirla no toca el TPM del origen ni deja restos.
        std::fs::write(&state, "del origen").unwrap();
        agent.start_incoming(&spec).await.unwrap();
        agent.destroy(id).await.unwrap();
        assert!(!incoming.exists());
        assert_eq!(std::fs::read(&state).unwrap(), b"del origen");

        let port = agent.start_incoming(&spec).await.unwrap();
        let mut to = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        tokio::io::AsyncWriteExt::write_all(&mut to, &sent)
            .await
            .unwrap();
        drop(to);
        // El destino dice que la cargó antes de reanudarla (docs/fase32-plan.md, D6).
        let loaded = async {
            while agent.migration_status(id).await.unwrap().status != "completed" {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), loaded)
            .await
            .unwrap();
        agent.resume(id).await.unwrap();
        assert!(!incoming.exists());
        assert!(std::fs::metadata(&state).unwrap().len() > 1000);
        assert_eq!(guest(tpm_and_boot), before);

        // Hibernar (docs/fase46-plan.md, D13 a D18): sigue donde estaba, con lo que tenía en memoria.
        guest("echo en-memoria > /dev/shm/x");
        // Al descartar la RAM se pierde lo que no esté en el disco, también las claves de SSH nuevas.
        guest("sudo sync");
        let (tx, mut rx) = mpsc::channel(8);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        agent.hibernate(&spec, tx.clone()).await.unwrap();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Hibernated);
        let ram = state.with_file_name("hibernate.ram");
        let mode = std::os::unix::fs::MetadataExt::mode(&std::fs::metadata(&ram).unwrap());
        assert_eq!(mode & 0o777, 0o600);
        assert!(agent.start(&spec).await.is_err());
        // Una RAM estropeada no arranca la VM ni se pierde.
        let good = tmp.path().join("ram");
        std::fs::copy(&ram, &good).unwrap();
        std::fs::write(&ram, "roto").unwrap();
        agent.wake(id).await.unwrap_err();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Hibernated);
        std::fs::copy(&good, &ram).unwrap();
        agent.wake(id).await.unwrap();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Running);
        assert_eq!(guest(tpm_and_boot), before);
        assert_eq!(guest("cat /dev/shm/x"), "en-memoria");
        assert!(!ram.exists() && !ram.with_extension("json").exists());

        // Instantánea con RAM (docs/fase48-plan.md, D17 a D20): la VM sigue, y volver la deja en aquel momento.
        agent
            .snapshot_ram(&spec, "con-ram", tx.clone())
            .await
            .unwrap();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Running);
        assert_eq!(guest(tpm_and_boot), before);
        let saved = state
            .with_file_name("snapshots")
            .join("con-ram/hibernate.ram");
        let mode = std::os::unix::fs::MetadataExt::mode(&std::fs::metadata(&saved).unwrap());
        assert_eq!(mode & 0o777, 0o600);
        // Dos veces: la primera vuelta no gasta la memoria guardada.
        for _ in 0..2 {
            assert_eq!(guest("cat /dev/shm/x"), "en-memoria");
            guest("sudo touch /var/nueva && echo otra > /dev/shm/x && sudo sync");
            agent.destroy(id).await.unwrap();
            let mut other = spec.clone();
            other.memory_mb += 1024;
            let e = agent.revert_ram(&other, "con-ram").await.unwrap_err();
            assert!(e.is::<nidal_common::StaleRam>(), "{e:#}");
            assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Stopped);
            // El nombre no lo ve el invitado.
            other = spec.clone();
            other.name = "otro-nombre".into();
            agent.revert_ram(&other, "con-ram").await.unwrap();
            assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Hibernated);
            agent.wake(id).await.unwrap();
            assert_eq!(guest(tpm_and_boot), before);
            assert_eq!(guest("ls /var/nueva 2>/dev/null || echo no"), "no");
        }
        // Cortada a medias: la VM sigue y no quedan restos.
        agent.pause(id).await.unwrap();
        agent.snapshot_live(id, "cortada", true).await.unwrap();
        agent.cleanup_partials().await.unwrap();
        assert_eq!(guest("cat /dev/shm/x"), "en-memoria");
        let blocks = agent.qmp_cmd(id, "query-block").await.unwrap().to_string();
        assert!(blocks.contains("con-ram") && !blocks.contains("cortada"));
        agent
            .snapshot(id, SnapshotOp::Delete, "con-ram")
            .await
            .unwrap();
        assert!(!saved.exists());

        // El agente se reinició a medias: sin la RAM entera, la VM sigue; con ella, queda hibernada.
        agent.pause(id).await.unwrap();
        std::fs::write(&ram, "a medias").unwrap();
        agent.cleanup_partials().await.unwrap();
        assert!(!ram.exists());
        assert_eq!(guest("cat /dev/shm/x"), "en-memoria");
        std::fs::write(ram.with_extension("json"), "{}").unwrap();
        agent.cleanup_partials().await.unwrap();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Hibernated);
        agent.discard_hibernation(id).await.unwrap();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Stopped);

        // Con el hardware cambiado en marcha no se puede, y la VM ni se entera.
        agent.start(&spec).await.unwrap();
        wait_ssh_port("10.77.0.50").await;
        agent.create_data_disk(id, 1, 1).await.unwrap();
        let e = agent.hibernate(&spec, tx).await.unwrap_err();
        assert!(e.to_string().contains("reiníciala"), "{e:#}");
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Running);

        agent.shutdown(id, Duration::from_secs(60)).await.unwrap();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Stopped);
        assert_ne!(sh(&format!("systemctl is-active nidal-vm-{id}")), "active");
        // El TPM acaba con su VM y deja el estado en su carpeta.
        let tpm = format!("systemctl is-active nidal-tpm-{id}");
        for _ in 0..20 {
            if sh(&tpm) != "active" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_ne!(sh(&tpm), "active");
        assert!(std::fs::metadata(&state).unwrap().len() > 1000);

        // (d)
        agent.start(&spec).await.unwrap();
        assert_eq!(
            quota(),
            "1.500000s",
            "el límite cambiado en marcha no se queda"
        );
        let t = Instant::now();
        agent.destroy(id).await.unwrap();
        assert!(
            t.elapsed() < Duration::from_secs(2),
            "destroy tardó {:?}",
            t.elapsed()
        );
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Stopped);

        // (e)
        agent.delete_instance(id).await.unwrap();
        assert!(!storage::instance_dir(&data, id).exists());
    }

    /// Una VM sin disco cloud: arranca con una ISO mínima y se le cambia el CD en caliente.
    #[tokio::test]
    #[ignore = "requiere root, KVM y xorriso"]
    async fn iso_vm_and_hot_cdrom_change() {
        let tmp = tempfile::tempdir().unwrap();
        let (data, run) = (tmp.path().join("data"), tmp.path().join("run"));
        let images = data.join("images");
        std::fs::create_dir_all(&images).unwrap();
        std::fs::create_dir(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("src/hola"), "hola").unwrap();
        for name in ["min.iso", "otra.iso"] {
            assert_eq!(
                sh(&format!(
                    "xorriso -as mkisofs -quiet -o {} {} >/dev/null 2>&1; echo $?",
                    images.join(name).display(),
                    tmp.path().join("src").display()
                )),
                "0"
            );
        }
        let agent = Agent::new(data.clone(), run);
        agent
            .ensure_network(&NetworkSpec {
                bridge: "nidalbr0".into(),
                gateway_cidr: "10.77.0.1/24".into(),
                cidr: "10.77.0.0/24".into(),
                dns: vec![],
            })
            .await
            .unwrap();
        let id = Uuid::new_v4();
        let _guard = StopOnDrop(id);
        let spec = InstanceSpec {
            id,
            name: "agent-iso".into(),
            vcpus: 1,
            memory_mb: 256,
            firmware: Firmware::Bios,
            image: "min.iso".into(),
            image_format: ImageFormat::Iso,
            cdroms: [Some("min.iso".into()), None],
            // Como un Windows importado de VMware: SATA y e1000.
            disk_bus: nidal_common::DiskBus::Sata,
            nic_model: nidal_common::NicModel::E1000,
            extra_nics: vec![],
            data_disks: vec![1],
            port_disks: vec![],
            disk_options: vec![(
                1,
                DiskOptions {
                    cache: nidal_common::DiskCache::None,
                    discard: false,
                    ssd: true,
                    write_iops: Some(5000),
                    ..Default::default()
                },
            )],
            store: None,
            ha: false,
            cpu: None,
            tpm: false,
            secure_boot: false,
            display: nidal_common::Display::Virtio,
            balloon: false,
            cpu_limit: None,
            usb: vec![],
            folders: vec![],
            rtc_local: false,
            boot_order: vec![],
            guest_agent: false,
            container: None,
            root_hash: None,
            disk_gb: 1,
            nic: NicSpec {
                mac: "52:54:00:aa:bb:02".into(),
                ip_cidr: Some("10.77.0.51/24".into()),
                gateway: Some("10.77.0.1".into()),
                dns: vec![],
                bridge: "nidalbr0".into(),
                options: Default::default(),
            },
            user: String::new(),
            ssh_keys: vec![],
        };
        agent.create_instance(&spec).await.unwrap();
        assert!(!storage::instance_dir(&data, id).join("seed.iso").exists());
        // Disco de datos apoyado en una base y con datos propios encima.
        let base = images.join("base.qcow2");
        let disk1 = storage::instance_dir(&data, id).join("disk1.qcow2");
        sh(&format!(
            "set -e; qemu-img create -q -f qcow2 {b} 64M; qemu-io -c 'write -P 1 0 8M' {b} >/dev/null; \
             qemu-img create -q -f qcow2 -F qcow2 -b {b} {d} 128M; \
             qemu-io -c 'write -P 2 4M 8M' -c 'write -P 3 100M 1M' {d} >/dev/null",
            b = base.display(),
            d = disk1.display()
        ));
        // parada: no hace nada y no falla
        agent.change_cdrom(id, 0, None).await.unwrap();
        agent.start(&spec).await.unwrap();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Running);

        // Opciones de disco: al arrancar y, los límites, en marcha.
        let options = async |slot: u8| {
            let blk = agent.qmp_cmd(id, "query-block").await.unwrap();
            let device = format!("disk{slot}");
            let disk = blk
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["device"] == device);
            let i = &disk.unwrap()["inserted"];
            (
                i["cache"]["direct"].as_bool().unwrap(),
                i["bps_rd"].as_u64().unwrap(),
                i["iops_wr"].as_u64().unwrap(),
            )
        };
        assert_eq!(options(0).await, (false, 0, 0));
        assert_eq!(options(1).await, (true, 0, 5000));
        let mut limits = spec.clone();
        limits.disk_options[0].1.write_iops = None;
        limits.disk_options[0].1.read_mbps = Some(700);
        agent.set_disk_options(&limits, 1).await.unwrap();
        assert_eq!(options(1).await, (true, 700_000_000, 0));

        // Canal del Guest Agent creado; la ISO no lo trae: "sin agente" a tiempo, no un error.
        let t0 = std::time::Instant::now();
        let rt = agent.runtime_info(id).await.unwrap();
        assert!(t0.elapsed() < Duration::from_secs(4), "{:?}", t0.elapsed());
        let started = rt.started_at.expect("started_at");
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert!(
            (unix - 120..=unix).contains(&started),
            "{started} vs {unix}"
        );
        assert!(!rt.guest_agent && rt.guest_ips.is_empty(), "{rt:?}");
        assert!(agent.vm_run_dir(id).join("qga.sock").exists());

        // Instantáneas en caliente (QMP) de los dos discos SATA; volver exige la VM apagada.
        agent
            .snapshot(id, SnapshotOp::Create, "en-marcha")
            .await
            .unwrap();
        assert!(
            agent
                .snapshot(id, SnapshotOp::Revert, "en-marcha")
                .await
                .is_err()
        );
        let snaps = |disk: u8| {
            let agent = &agent;
            async move {
                let blk = agent.qmp_cmd(id, "query-block").await.unwrap();
                let blk = blk.as_array().unwrap();
                let device = format!("disk{disk}");
                let disk = blk.iter().find(|d| d["device"] == device).unwrap();
                disk["inserted"]["image"]["snapshots"].clone()
            }
        };
        for disk in [0, 1] {
            assert_eq!(snaps(disk).await[0]["name"], "en-marcha", "disco {disk}");
        }
        // Una anterior a la v0.18 solo está en el disco del sistema: también se borra.
        let mut qmp = agent.qmp(id).await.unwrap();
        let old = serde_json::json!({ "device": "disk0", "name": "vieja" });
        qmp.execute("blockdev-snapshot-internal-sync", Some(old))
            .await
            .unwrap();
        drop(qmp);
        for name in ["en-marcha", "vieja"] {
            agent.snapshot(id, SnapshotOp::Delete, name).await.unwrap();
        }
        for disk in [0, 1] {
            assert!(snaps(disk).await[0].is_null(), "disco {disk}");
        }

        // Copia en caliente (blockdev-backup): la VM sigue en marcha y QEMU suelta el temporal.
        let (tx, mut rx) = mpsc::channel(64);
        let seen = tokio::spawn(async move {
            let mut n = 0;
            while rx.recv().await.is_some() {
                n += 1;
            }
            n
        });
        // Una que se corta a medias no impide la siguiente.
        let cut = agent.backup(
            id,
            "local",
            "cortada.qcow2",
            None,
            &[],
            Some(1 << 16),
            tx.clone(),
        );
        let cut = tokio::time::timeout(Duration::from_secs(2), cut).await;
        assert!(cut.is_err(), "acabó antes de cortarla: {cut:?}");
        let size = agent
            .backup(id, "local", "en-marcha.qcow2", None, &[], None, tx)
            .await
            .unwrap();
        assert!(size > 0);
        assert!(seen.await.unwrap() > 0, "sin avance");
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Running);
        let blk = agent.qmp_cmd(id, "query-named-block-nodes").await.unwrap();
        assert!(!blk.to_string().contains("nidal-backup"), "{blk}");
        let mut left: Vec<_> = std::fs::read_dir(data.join("backups"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "en-marcha.disk1.qcow2",
                "en-marcha.qcow2",
                "en-marcha.sha256"
            ]
        );
        // La copia del disco de datos es entera: lo escrito y lo que lee de su base.
        assert_eq!(
            sh(&format!(
                "qemu-img compare -U {} {} >/dev/null; echo $?",
                disk1.display(),
                data.join("backups/en-marcha.disk1.qcow2").display()
            )),
            "0"
        );

        // Copias incrementales: la primera es completa; las siguientes, solo lo que cambia.
        let job = Uuid::new_v4();
        let chain = |base: Option<&str>| nidal_common::BackupChain {
            job,
            base: base.map(str::to_owned),
        };
        let write = |cmd: &str| {
            let args = json!({ "command-line": format!("qemu-io disk1 \"{cmd}\"") });
            let agent = &agent;
            async move {
                let mut qmp = agent.qmp(id).await.unwrap();
                qmp.execute("human-monitor-command", Some(args))
                    .await
                    .unwrap()
            }
        };
        let incremental = |file: &'static str, base: Option<&'static str>| {
            let (agent, chain) = (&agent, chain(base));
            async move {
                let (tx, mut rx) = mpsc::channel(64);
                tokio::spawn(async move { while rx.recv().await.is_some() {} });
                agent
                    .backup(id, "local", file, Some(&chain), &[], None, tx)
                    .await
            }
        };
        let same = |file: &str| {
            let other = data.join("backups").join(file);
            sh(&format!(
                "qemu-img compare -U {} {} >/dev/null; echo $?",
                disk1.display(),
                other.display()
            ))
        };
        incremental("i1.qcow2", None).await.unwrap();
        assert!(
            agent
                .has_backup_base(id, "local", &chain(Some("i1.qcow2")))
                .await
                .unwrap()
        );
        for no in [None, Some("en-marcha.qcow2")] {
            let has = agent.has_backup_base(id, "local", &chain(no)).await;
            assert!(!has.unwrap(), "{no:?}");
        }
        // Datos nuevos, y ceros donde había datos: los ceros también tienen que ir en la copia.
        write("write -P 7 30M 1M").await;
        write("write -z 1M 1M").await;
        // Una que falla (nombre cogido) no pierde la cuenta de lo cambiado.
        std::fs::write(data.join("backups/i2.disk1.qcow2"), b"x").unwrap();
        incremental("i2.qcow2", Some("i1.qcow2")).await.unwrap_err();
        std::fs::remove_file(data.join("backups/i2.disk1.qcow2")).unwrap();
        write("write -P 8 40M 1M").await;
        incremental("i2.qcow2", Some("i1.qcow2")).await.unwrap();
        assert_eq!(same("i2.disk1.qcow2"), "0");
        let info = sh(&format!(
            "qemu-img info {}/backups/i2.disk1.qcow2",
            data.display()
        ));
        assert!(info.contains("backing file: i1.disk1.qcow2"), "{info}");
        // Solo lleva los 3 MiB cambiados.
        let map: Value = serde_json::from_str(&sh(&format!(
            "qemu-img map --output=json {}/backups/i2.disk1.qcow2",
            data.display()
        )))
        .unwrap();
        let own = map.as_array().unwrap().iter().filter(|m| m["depth"] == 0);
        let own: u64 = own.map(|m| m["length"].as_u64().unwrap()).sum();
        assert_eq!(own, 3 << 20, "{map}");
        // Las instantáneas en caliente no estorban a la cuenta de lo cambiado.
        agent
            .snapshot(id, SnapshotOp::Create, "con-mapa")
            .await
            .unwrap();
        write("write -P 9 110M 64k").await;
        agent
            .snapshot(id, SnapshotOp::Delete, "con-mapa")
            .await
            .unwrap();
        incremental("i3.qcow2", Some("i2.qcow2")).await.unwrap();
        assert_eq!(same("i3.disk1.qcow2"), "0");
        assert_ne!(same("i2.disk1.qcow2"), "0", "no lleva lo escrito después");
        // Un solo mapa por disco, el de la última copia. Sin fichero o mapa de la base: completa.
        let blk = agent.qmp_cmd(id, "query-block").await.unwrap().to_string();
        assert_eq!(blk.matches(&format!("nidal-{job}-i3")).count(), 2, "{blk}");
        assert_eq!(blk.matches(&format!("nidal-{job}")).count(), 2, "{blk}");
        incremental("i4.qcow2", Some("i1.qcow2")).await.unwrap();
        assert_eq!(same("i4.disk1.qcow2"), "0");
        let info = sh(&format!(
            "qemu-img info {}/backups/i4.disk1.qcow2",
            data.display()
        ));
        assert!(!info.contains("backing file"), "{info}");
        for file in ["i1.qcow2", "i2.qcow2", "i3.qcow2", "i4.qcow2"] {
            let (tx, mut rx) = mpsc::channel(64);
            tokio::spawn(async move { while rx.recv().await.is_some() {} });
            agent.verify_backup("local", file, &[1], tx).await.unwrap();
        }
        for file in ["i1.qcow2", "i2.qcow2", "i3.qcow2", "i4.qcow2"] {
            agent.delete_backup("local", file).await.unwrap();
        }
        assert_eq!(std::fs::read_dir(data.join("backups")).unwrap().count(), 3);

        // Lo mismo en un S3 (docs/fase42-plan.md), sin tener en el nodo la copia anterior.
        if let Ok(endpoint) = std::env::var("NIDAL_TEST_S3") {
            let mut s3 = S3Store {
                target: nidal_common::S3Target {
                    endpoint,
                    region: "us-east-1".into(),
                    bucket: "copias".into(),
                    prefix: format!("prueba/{job}"),
                    access_key: "clave".into(),
                },
                secret_key: "otra".into(),
            };
            let e = agent.set_s3_store("nube", &s3).await.unwrap_err();
            assert!(format!("{e:#}").contains("SignatureDoesNotMatch"), "{e:#}");
            s3.secret_key = "secreto-de-prueba".into();
            agent.set_s3_store("nube", &s3).await.unwrap();
            let progress = || {
                let (tx, mut rx) = mpsc::channel(64);
                tokio::spawn(async move { while rx.recv().await.is_some() {} });
                tx
            };
            let up = async |file: &str, base: Option<&str>| {
                let chain = chain(base);
                agent
                    .backup(id, "nube", file, Some(&chain), &[], None, progress())
                    .await
            };
            let image = async |file: &str, name: &str| {
                agent
                    .backup_to_image("nube", file, name, None, progress())
                    .await
                    .unwrap();
                sh(&format!(
                    "qemu-img compare -U {} {}/images/{name}.qcow2 >/dev/null; echo $?",
                    disk1.display(),
                    data.display()
                ))
            };
            let full = up("s1.qcow2", None).await.unwrap();
            write("write -P 11 50M 1M").await;
            write("write -z 30M 1M").await;
            let base = chain(Some("s1.qcow2"));
            assert!(agent.has_backup_base(id, "nube", &base).await.unwrap());
            let size = up("s2.qcow2", Some("s1.qcow2")).await.unwrap();
            assert!(size < full, "{size} < {full}");
            assert_eq!(image("s2.disk1.qcow2", "desde-s2").await, "0");
            write("write -P 12 60M 1M").await;
            up("s3.qcow2", Some("s2.qcow2")).await.unwrap();
            assert_eq!(image("s3.disk1.qcow2", "desde-s3").await, "0");
            for file in ["s1.qcow2", "s2.qcow2", "s3.qcow2"] {
                agent
                    .verify_backup("nube", file, &[1], progress())
                    .await
                    .unwrap();
            }
            // Si no se puede subir, falla y no queda nada a medias; la siguiente es completa.
            let good = s3.clone();
            s3.secret_key = "caducada".into();
            agent.s3.lock().unwrap().insert("nube".into(), s3);
            up("mal.qcow2", Some("s3.qcow2")).await.unwrap_err();
            agent.s3.lock().unwrap().insert("nube".into(), good);
            up("s4.qcow2", Some("s3.qcow2")).await.unwrap();
            // Restaurar la última de una cadena en la carpeta de otra VM.
            let other = Uuid::new_v4();
            let other_dir = storage::instance_dir(&data, other);
            std::fs::create_dir_all(&other_dir).unwrap();
            for file in ["s3.qcow2", "s4.qcow2"] {
                agent
                    .restore_backup(other, "nube", file, &[1], None, progress())
                    .await
                    .unwrap();
                let same = format!(
                    "qemu-img compare -U {} {}/disk1.qcow2 >/dev/null; echo $?",
                    disk1.display(),
                    other_dir.display()
                );
                assert_eq!(sh(&same), "0", "{file}");
            }
            std::fs::remove_dir_all(&other_dir).unwrap();
            // Borrada del bucket: ni sirve de base ni pasa la comprobación.
            agent.delete_backup("nube", "s4.qcow2").await.unwrap();
            agent.delete_backup("nube", "s4.qcow2").await.unwrap();
            let base = chain(Some("s4.qcow2"));
            assert!(!agent.has_backup_base(id, "nube", &base).await.unwrap());
            let e = agent.verify_backup("nube", "s4.qcow2", &[1], progress());
            let e = e.await.unwrap_err();
            assert!(
                matches!(e.downcast_ref(), Some(nidal_common::ImageError::BadDisk(_))),
                "{e:#}"
            );
            for file in ["s1.qcow2", "s2.qcow2", "s3.qcow2"] {
                agent.delete_backup("nube", file).await.unwrap();
            }
            for name in ["desde-s2", "desde-s3"] {
                agent.delete_image(name).await.unwrap();
            }
            agent.unmount_backup_store("nube").await.unwrap();
            assert!(up("s5.qcow2", None).await.is_err(), "ya no hay almacén");
            // Sin carpetas temporales olvidadas.
            assert_eq!(std::fs::read_dir(data.join("backups")).unwrap().count(), 3);
        } else {
            eprintln!("sin NIDAL_TEST_S3: copias en S3 sin probar");
        }

        // Clonado en caliente: los dos discos en una transacción, cada uno con su base.
        let copy = Uuid::new_v4();
        let copy_dir = storage::instance_dir(&data, copy);
        std::fs::create_dir_all(&copy_dir).unwrap();
        let (tx, mut rx) = mpsc::channel(64);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        assert!(
            agent
                .clone_vm_files(id, copy, true, tx.clone())
                .await
                .is_err(),
            "enlazado con la origen encendida"
        );
        agent.clone_vm_files(id, copy, false, tx).await.unwrap();
        assert_eq!(agent.observe(id).await.unwrap(), ObservedState::Running);
        let blk = agent.qmp_cmd(id, "query-named-block-nodes").await.unwrap();
        assert!(!blk.to_string().contains("clone-"), "{blk}");
        let jobs = agent.qmp_cmd(id, "query-jobs").await.unwrap();
        assert_eq!(jobs, serde_json::json!([]));
        // Compara el contenido (no solo la cabecera): los datos escritos y lo que se lee de la base.
        for (disk, backing) in [("disk0.qcow2", None), ("disk1.qcow2", Some(&base))] {
            let (from, to) = (
                storage::instance_dir(&data, id).join(disk),
                copy_dir.join(disk),
            );
            assert_eq!(
                sh(&format!(
                    "qemu-img compare -U {} {} >/dev/null; echo $?",
                    from.display(),
                    to.display()
                )),
                "0",
                "{disk}"
            );
            let info = sh(&format!("qemu-img info {}", to.display()));
            assert_eq!(
                info.lines()
                    .find_map(|l| l.strip_prefix("backing file: "))
                    .map(str::to_owned),
                backing.map(|b| b.display().to_string()),
                "{disk}"
            );
        }
        assert_eq!(std::fs::read_dir(&copy_dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&copy_dir).unwrap();
        assert!(
            agent
                .restore_backup(
                    id,
                    "local",
                    "en-marcha.qcow2",
                    &[1],
                    None,
                    mpsc::channel(4).0
                )
                .await
                .is_err()
        );

        let inserted = |slot: u8| {
            let agent = &agent;
            async move {
                let v = agent.qmp_cmd(id, "query-block").await.unwrap();
                let dev = v
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|d| d["device"] == format!("cd{slot}"))
                    .cloned()
                    .unwrap_or_else(|| panic!("sin cd{slot} en {v}"));
                dev["inserted"]["file"].as_str().map(str::to_owned)
            }
        };
        assert_eq!(
            inserted(0).await.as_deref(),
            images.join("min.iso").to_str()
        );
        assert_eq!(inserted(1).await, None);
        agent.change_cdrom(id, 1, Some("otra.iso")).await.unwrap();
        assert_eq!(
            inserted(1).await.as_deref(),
            images.join("otra.iso").to_str()
        );
        agent.change_cdrom(id, 0, None).await.unwrap();
        assert_eq!(inserted(0).await, None);
        assert!(agent.change_cdrom(id, 2, None).await.is_err());
        assert!(agent.change_cdrom(id, 0, Some("../x.iso")).await.is_err());

        let mut vnc = agent.open_console(id, ConsoleKind::Vnc).await.unwrap();
        let mut banner = [0u8; 12];
        tokio::io::AsyncReadExt::read_exact(&mut vnc, &mut banner)
            .await
            .unwrap();
        assert_eq!(&banner, b"RFB 003.008\n");

        // Recursos en caliente: +1 vCPU, +128 MiB de RAM y +1 GiB de disco sin parar la VM.
        let change = LiveResize {
            vcpus: Some(2),
            memory_mb: Some(384),
            swap_mb: None,
            disk_gb: Some(2),
        };
        agent.resize_live(id, &change).await.unwrap();
        // Repetirlo no añade nada más.
        agent.resize_live(id, &change).await.unwrap();
        let cpus = agent.qmp_cmd(id, "query-cpus-fast").await.unwrap();
        assert_eq!(cpus.as_array().unwrap().len(), 2);
        let mem = agent
            .qmp_cmd(id, "query-memory-size-summary")
            .await
            .unwrap();
        assert_eq!(
            mem["base-memory"].as_u64().unwrap() + mem["plugged-memory"].as_u64().unwrap(),
            384 << 20
        );
        let blk = agent.qmp_cmd(id, "query-block").await.unwrap();
        let disk = blk
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["device"] == "disk0")
            .unwrap();
        assert_eq!(
            disk["inserted"]["image"]["virtual-size"].as_u64(),
            Some(2 << 30)
        );
        // SATA no admite discos en caliente: ni entran, ni salen, ni queda el fichero.
        assert!(agent.create_data_disk(id, 2, 1).await.is_err());
        assert!(!data_disk_path(&data, id, 2).unwrap().exists());
        assert!(agent.delete_data_disk(id, 1).await.is_err());
        assert!(disk1.exists());
        // Una tarjeta en caliente no depende del bus de los discos: su tap queda en el bridge.
        let nic = nidal_common::ExtraNic {
            slot: 1,
            mac: "52:54:00:aa:bb:03".into(),
            bridge: "nidalbr0".into(),
            model: nidal_common::NicModel::E1000,
            port: true,
            options: Default::default(),
        };
        agent.plug_nic(id, &nic).await.unwrap();
        let tap = nic_tap_name(id, 1);
        assert!(sh(&format!("ip link show {tap}")).contains("master nidalbr0"));
        assert!(agent.plug_nic(id, &nic).await.is_err(), "hueco ocupado");
        assert!(sh(&format!("ip link show {tap}")).contains("master nidalbr0"));
        // Cambia de bridge en caliente; a uno que no existe, se queda donde estaba.
        let _br = TestBridge::new("nidaltest1");
        let mut moved = spec.clone();
        moved.extra_nics = vec![nidal_common::ExtraNic {
            bridge: "nidaltest1".into(),
            ..nic.clone()
        }];
        agent.move_nic(&moved, 1).await.unwrap();
        assert!(sh(&format!("ip link show {tap}")).contains("master nidaltest1"));
        // Desconectada y con límite, en marcha; moverla no le pone el cable ni le quita el límite.
        let limited = || {
            sh(&format!(
                "tc qdisc show dev {tap}; tc qdisc show dev {} 2>/dev/null",
                tap.replacen("nv", "ni", 1)
            ))
            .matches("rate 50Mbit")
            .count()
        };
        moved.extra_nics[0].options = nidal_common::NicOptions {
            link_down: true,
            rate_mbit: Some(50),
        };
        agent.set_nic_options(&moved, 1).await.unwrap();
        agent.set_nic_options(&moved, 1).await.unwrap();
        assert_eq!(limited(), 2);
        moved.extra_nics[0].bridge = "nidalbr0".into();
        agent.move_nic(&moved, 1).await.unwrap();
        assert_eq!(limited(), 2);
        moved.extra_nics[0].options = Default::default();
        agent.set_nic_options(&moved, 1).await.unwrap();
        assert_eq!(limited(), 0);
        assert!(
            agent.set_nic_options(&moved, 2).await.is_err(),
            "no la tiene"
        );
        moved.nic.bridge = "noexiste0".into();
        assert!(agent.move_nic(&moved, 0).await.is_err());
        let main = sh(&format!("ip link show {}", nic_tap_name(id, 0)));
        assert!(main.contains("master nidalbr0"), "{main}");
        // Si no se puede conectar, no queda su tap.
        let bad = nidal_common::ExtraNic {
            slot: 2,
            bridge: "noexiste0".into(),
            ..nic
        };
        assert!(agent.plug_nic(id, &bad).await.is_err());
        assert_eq!(
            sh(&format!("ip link show {} 2>/dev/null", nic_tap_name(id, 2))),
            ""
        );
        agent.unplug_nic(id, 2).await.unwrap();
        // Un disco de datos crece en marcha y apagado, y no se reduce de ninguna de las dos formas.
        agent.resize_data_disk(id, 1, 2).await.unwrap();
        assert!(agent.resize_data_disk(id, 1, 1).await.is_err());
        assert!(agent.resize_data_disk(id, 2, 2).await.is_err(), "no existe");
        let blk = agent.qmp_cmd(id, "query-block").await.unwrap();
        let mut disks = blk.as_array().unwrap().iter();
        let disk = disks.find(|d| d["device"] == "disk1").unwrap();
        assert_eq!(
            disk["inserted"]["image"]["virtual-size"].as_u64(),
            Some(2 << 30)
        );
        let odd = LiveResize {
            memory_mb: Some(400),
            ..LiveResize::default()
        };
        assert!(
            agent.resize_live(id, &odd).await.is_err(),
            "no múltiplo de 128 MiB"
        );

        // T35: clonar el disco exige la VM parada
        let (tx, _rx) = mpsc::channel(64);
        assert!(agent.clone_disk(id, "tpl", tx.clone()).await.is_err());
        agent.destroy(id).await.unwrap();
        agent.resize_data_disk(id, 1, 3).await.unwrap();
        assert!(agent.resize_data_disk(id, 1, 2).await.is_err());
        assert_eq!(
            sh(&format!(
                "qemu-io -c 'read -P 2 4M 8M' -c 'read -P 3 100M 1M' -c 'read -P 0 2500M 1M' {} >/dev/null 2>&1; echo $?",
                disk1.display()
            )),
            "0"
        );
        agent.clone_disk(id, "tpl", tx).await.unwrap();
        assert!(images.join("tpl.qcow2").exists());
        agent.delete_instance(id).await.unwrap();
    }
}
