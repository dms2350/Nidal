//! Utilidades de test: un nodo falso programable y una app completa sobre SQLite en memoria.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use nidal_common::{
    BackupChain, ConsoleKind, ConsoleStream, DhcpHost, DownloadSpec, HostCounters, HostDisk,
    HostDns, HostFirewall, HostInfo, HostNetwork, HostNic, HostSettings, HostSsh, HostUpdates,
    ImageError, ImageFormat, ImageInfo, InstanceSpec, Limit, LiveResize, LogEntry, LogQuery,
    NetIface, NetPreview, NetworkSpec, NodeApi, ObservedState, PciDevice, PowerAction, Progress,
    Proxy, REPLICA_PREFIX, ReplicaDisk, ReplicaManifest, RuntimeInfo, S3Store, Service,
    SetHostSettings, ShutdownTimeout, SnapshotOp, SshChange, StaleRam, StopPlan, Trial, TrialOp,
    TrialStatus, UpdateAction, UpdateState, UsbDevice, VmCounters, VmFirewall, WatchdogState,
};
use serde_json::Value;
use sqlx::SqlitePool;
use sqlx::sqlite::SqlitePoolOptions;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{Notify, mpsc};
use tower::ServiceExt;
use uuid::Uuid;

use crate::{AppState, auth, db};

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Servidor que recibe los avisos: su URL y los cuerpos que van llegando.
pub async fn webhook() -> (String, mpsc::Receiver<Value>) {
    let (tx, rx) = mpsc::channel(8);
    let hook = Router::new().route(
        "/hook",
        axum::routing::post(move |axum::Json(v): axum::Json<Value>| async move {
            tx.send(v).await.ok();
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, hook).await });
    (url, rx)
}

/// Nodo en memoria: sin KVM ni root. Los campos públicos permiten programar su comportamiento.
#[derive(Default)]
pub struct FakeNode {
    pub vms: Mutex<HashMap<Uuid, ObservedState>>,
    pub images: Mutex<Vec<ImageInfo>>,
    pub calls: Mutex<Vec<String>>,
    /// Últimas redes internas recibidas.
    pub networks: Mutex<Vec<NetworkSpec>>,
    pub fail_networks: AtomicBool,
    /// Últimas reservas de DHCP recibidas.
    pub dhcp: Mutex<Vec<DhcpHost>>,
    /// El próximo `set_dhcp_hosts` espera a `release`.
    pub slow_dhcp: AtomicBool,
    /// Último cortafuegos aplicado: (VM, número de reglas).
    pub firewall: Mutex<Vec<(Uuid, usize)>>,
    /// Último cambio en caliente recibido.
    pub live_resize: Mutex<Option<LiveResize>>,
    /// El host tiene el bridge de la red `lan`.
    pub lan_bridge: AtomicBool,
    /// `observed_ips`: MAC → IP vista en la red.
    pub seen_ips: Mutex<HashMap<String, String>>,
    pub fail_start: AtomicBool,
    /// El host no tiene `/dev/kvm`.
    pub no_kvm: AtomicBool,
    /// `release_instance` falla.
    pub fail_release: AtomicBool,
    /// `migration_status` da `failed`.
    pub fail_migration: AtomicBool,
    /// QEMU sabe qué cambió desde la copia anterior.
    pub backup_base: AtomicBool,
    /// `verify_backup` da por dañada la copia de este fichero.
    pub bad_backup: Mutex<Option<String>>,
    /// `plug_nic` y `unplug_nic` fallan.
    pub fail_plug: AtomicBool,
    /// Nodo caído: `list_live` falla (el latido lo da por caído).
    pub down: AtomicBool,
    /// Le quedan 2 GiB de disco y 100 MiB de RAM libres.
    pub full: AtomicBool,
    pub watchdog: Mutex<Option<WatchdogState>>,
    pub thin_pools: Mutex<Vec<nidal_common::ThinPool>>,
    /// `mount_backup_store` falla (el NAS no responde).
    pub fail_mount: AtomicBool,
    /// `mounted_stores`: almacenes montados y su espacio.
    pub mounted: Mutex<HashMap<String, Option<(u64, u64)>>>,
    /// `move_disks` a este almacén falla.
    pub full_store: Mutex<Option<String>>,
    /// Nombres de las VMs arrancadas, en orden.
    pub started: Mutex<Vec<String>>,
    /// `host_just_booted` devuelve esto (y lo pone a `false`, como la marca en /run).
    pub host_booted: AtomicBool,
    /// IPs del Guest Agent; `None` = sin agente.
    pub guest_ips: Mutex<Option<Vec<String>>>,
    pub shutdown_times_out: AtomicBool,
    /// `download_iso` y `clone_disk` fallan.
    pub fail_download: AtomicBool,
    /// `download_iso` y `clone_disk` esperan a `release` (para probar cancelaciones).
    pub slow_download: AtomicBool,
    /// Ficheros de cada VM (`read_vm_file` y `write_vm_file`); sin entrada se lee el nombre.
    pub vm_files: Mutex<HashMap<(Uuid, String), Vec<u8>>>,
    /// `replica_export` da discos enteros aunque el destino ya tenga una réplica.
    pub lost_map: AtomicBool,
    /// Marca de la réplica que tiene de cada VM.
    pub replicas: Mutex<HashMap<Uuid, Uuid>>,
    pub release: Notify,
    ticks: AtomicU64,
}

impl FakeNode {
    pub fn set_state(&self, id: Uuid, st: ObservedState) {
        guard(&self.vms).insert(id, st);
    }

    pub fn observe_state(&self, id: Uuid) -> ObservedState {
        guard(&self.vms)
            .get(&id)
            .copied()
            .unwrap_or(ObservedState::Stopped)
    }

    pub fn calls(&self) -> Vec<String> {
        guard(&self.calls).clone()
    }

    fn record(&self, call: &str) {
        guard(&self.calls).push(call.to_owned());
    }

    fn note_limit(&self, limit: Limit) {
        if let Some(limit) = limit {
            self.record(&format!("límite {limit}"));
        }
    }

    pub fn add_image(&self, name: &str, format: ImageFormat, size_bytes: u64) {
        let path = format!("/images/{name}").into();
        guard(&self.images).push(ImageInfo {
            name: name.to_owned(),
            path,
            size_bytes,
            format,
        });
    }

    async fn long_job(&self, progress: &mpsc::Sender<Progress>) -> anyhow::Result<()> {
        if self.slow_download.load(Ordering::SeqCst) {
            self.release.notified().await;
        }
        if self.fail_download.load(Ordering::SeqCst) {
            anyhow::bail!("fallo programado");
        }
        let _ = progress.send(Progress::Log("empieza".into())).await;
        let _ = progress.send(Progress::Percent(50)).await;
        let _ = progress.send(Progress::Percent(100)).await;
        Ok(())
    }
}

#[async_trait::async_trait]
impl NodeApi for FakeNode {
    async fn ensure_network(&self, _net: &NetworkSpec) -> anyhow::Result<()> {
        self.record("ensure_network");
        Ok(())
    }

    async fn sync_networks(&self, nets: &[NetworkSpec]) -> anyhow::Result<()> {
        if self.fail_networks.load(Ordering::SeqCst) {
            anyhow::bail!("fallo programado");
        }
        *guard(&self.networks) = nets.to_vec();
        Ok(())
    }

    async fn set_dhcp_hosts(&self, hosts: &[DhcpHost]) -> anyhow::Result<()> {
        self.record("set_dhcp_hosts");
        if self.slow_dhcp.swap(false, Ordering::SeqCst) {
            self.release.notified().await;
        }
        *guard(&self.dhcp) = hosts.to_vec();
        Ok(())
    }

    async fn apply_firewall(&self, vms: &[VmFirewall]) -> anyhow::Result<()> {
        self.record("apply_firewall");
        *guard(&self.firewall) = vms.iter().map(|v| (v.id, v.rules.len())).collect();
        Ok(())
    }

    async fn bridge_exists(&self, _name: &str) -> anyhow::Result<bool> {
        Ok(self.lan_bridge.load(Ordering::SeqCst))
    }

    async fn observed_ips(&self) -> anyhow::Result<HashMap<String, String>> {
        Ok(guard(&self.seen_ips).clone())
    }

    async fn runtime_info(&self, id: Uuid) -> anyhow::Result<RuntimeInfo> {
        if self.observe_state(id) != ObservedState::Running {
            return Ok(RuntimeInfo::default());
        }
        let ips = guard(&self.guest_ips).clone();
        Ok(RuntimeInfo {
            started_at: Some(1_000),
            guest_agent: ips.is_some(),
            guest_ips: ips.unwrap_or_default(),
        })
    }

    async fn snapshot(&self, id: Uuid, op: SnapshotOp, name: &str) -> anyhow::Result<()> {
        self.record(&format!("snapshot {op:?} {name}"));
        if op == SnapshotOp::Revert && self.observe_state(id) != ObservedState::Stopped {
            anyhow::bail!("apaga la VM antes de volver a una instantánea");
        }
        Ok(())
    }

    async fn snapshot_ram(
        &self,
        _spec: &InstanceSpec,
        name: &str,
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.record(&format!("snapshot_ram {name}"));
        anyhow::ensure!(
            !self.fail_migration.load(Ordering::SeqCst),
            "fallo programado"
        );
        Ok(())
    }

    async fn revert_ram(&self, spec: &InstanceSpec, name: &str) -> anyhow::Result<()> {
        self.record(&format!("revert_ram {name}"));
        if spec.memory_mb == 4096 {
            return Err(StaleRam.into());
        }
        guard(&self.vms).insert(spec.id, ObservedState::Hibernated);
        Ok(())
    }

    async fn host_just_booted(&self) -> anyhow::Result<bool> {
        Ok(self.host_booted.swap(false, Ordering::SeqCst))
    }

    async fn start_upgrade(&self, _version: &str) -> anyhow::Result<()> {
        self.record("start_upgrade");
        Ok(())
    }

    async fn list_images(&self) -> anyhow::Result<Vec<ImageInfo>> {
        Ok(guard(&self.images).clone())
    }

    async fn create_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        if spec.container.is_some() {
            let hash = spec.root_hash.as_deref().unwrap_or("-");
            self.record(&format!("create_container {}", &hash[..hash.len().min(3)]));
        }
        match &spec.store {
            Some(st) => self.record(&format!("create_instance en {st}")),
            None => self.record("create_instance"),
        }
        guard(&self.vms).insert(spec.id, ObservedState::Stopped);
        Ok(())
    }

    async fn format_data_disk(&self, _id: Uuid, slot: u8) -> anyhow::Result<()> {
        self.record(&format!("format_data_disk {slot}"));
        Ok(())
    }

    async fn start(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        self.record("start");
        if let Some(cpu) = &spec.cpu {
            self.record(&format!("start con cpu {cpu}"));
        }
        if spec.tpm {
            self.record("start con tpm");
        }
        if spec.balloon || spec.cpu_limit.is_some() || spec.display != Default::default() {
            self.record(&format!(
                "start con {:?} {} {:?}",
                spec.display, spec.balloon, spec.cpu_limit
            ));
        }
        if spec.rtc_local || !spec.boot_order.is_empty() {
            let order = spec.boot_order.join(" ");
            self.record(&format!(
                "start con reloj local {} y orden {order}",
                spec.rtc_local
            ));
        }
        if !spec.usb.is_empty() {
            self.record(&format!("start con usb {}", spec.usb.join(" ")));
        }
        for f in &spec.folders {
            self.record(&format!(
                "start con carpeta {} {} {}",
                f.name, f.path, f.read_only
            ));
        }
        if spec.secure_boot {
            self.record("start con secure boot");
        }
        if self.no_kvm.load(Ordering::SeqCst) {
            return Err(anyhow::Error::from(nidal_common::NoKvm).context("no se pudo arrancar"));
        }
        if self.fail_start.load(Ordering::SeqCst) {
            anyhow::bail!("fallo programado");
        }
        guard(&self.vms).insert(spec.id, ObservedState::Running);
        guard(&self.started).push(spec.name.clone());
        Ok(())
    }

    async fn shutdown(&self, id: Uuid, timeout: Duration) -> anyhow::Result<()> {
        self.record("shutdown");
        // Un invitado que no atiende: como el agente, espera hasta el plazo o hasta que se corte.
        if timeout > Duration::from_secs(30) {
            let end = tokio::time::Instant::now() + timeout;
            while self.observe_state(id) != ObservedState::Stopped {
                anyhow::ensure!(tokio::time::Instant::now() < end, ShutdownTimeout);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            return Ok(());
        }
        if self.shutdown_times_out.load(Ordering::SeqCst) {
            return Err(ShutdownTimeout.into());
        }
        guard(&self.vms).insert(id, ObservedState::Stopped);
        Ok(())
    }

    async fn destroy(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("destroy");
        guard(&self.vms).insert(id, ObservedState::Stopped);
        Ok(())
    }

    async fn pause(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("pause");
        guard(&self.vms).insert(id, ObservedState::Paused);
        Ok(())
    }

    async fn resume(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("resume");
        guard(&self.vms).insert(id, ObservedState::Running);
        Ok(())
    }

    async fn reset(&self, _id: Uuid) -> anyhow::Result<()> {
        self.record("reset");
        Ok(())
    }

    async fn hibernate(
        &self,
        spec: &InstanceSpec,
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.record("hibernate");
        anyhow::ensure!(
            !self.fail_migration.load(Ordering::SeqCst),
            "fallo programado"
        );
        guard(&self.vms).insert(spec.id, ObservedState::Hibernated);
        Ok(())
    }

    async fn wake(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("wake");
        guard(&self.vms).insert(id, ObservedState::Running);
        Ok(())
    }

    async fn discard_hibernation(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("discard_hibernation");
        guard(&self.vms).insert(id, ObservedState::Stopped);
        Ok(())
    }

    async fn delete_instance(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("delete_instance");
        guard(&self.vms).remove(&id);
        Ok(())
    }

    async fn release_instance(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("release_instance");
        anyhow::ensure!(
            !self.fail_release.load(Ordering::SeqCst),
            "fallo programado"
        );
        guard(&self.vms).remove(&id);
        Ok(())
    }

    async fn adopt_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        self.record("adopt_instance");
        guard(&self.vms).insert(spec.id, ObservedState::Stopped);
        Ok(())
    }

    async fn start_incoming(&self, spec: &InstanceSpec) -> anyhow::Result<u16> {
        self.record("start_incoming");
        guard(&self.vms).insert(spec.id, ObservedState::Paused);
        Ok(4444)
    }

    async fn migrate_to(
        &self,
        _id: Uuid,
        host: std::net::IpAddr,
        port: u16,
        limit: Limit,
    ) -> anyhow::Result<()> {
        self.note_limit(limit);
        self.record(&format!("migrate_to {host}:{port}"));
        Ok(())
    }

    async fn migration_status(&self, _id: Uuid) -> anyhow::Result<nidal_common::MigrationStatus> {
        Ok(if self.fail_migration.load(Ordering::SeqCst) {
            nidal_common::MigrationStatus {
                status: "failed".into(),
                error: Some("fallo programado".into()),
                ..Default::default()
            }
        } else {
            nidal_common::MigrationStatus {
                status: "completed".into(),
                transferred: 100,
                total: 100,
                error: None,
            }
        })
    }

    async fn observe(&self, id: Uuid) -> anyhow::Result<ObservedState> {
        Ok(guard(&self.vms)
            .get(&id)
            .copied()
            .unwrap_or(ObservedState::Stopped))
    }

    async fn list_live(&self) -> anyhow::Result<Vec<Uuid>> {
        if self.down.load(Ordering::SeqCst) {
            anyhow::bail!("nodo caído");
        }
        Ok(guard(&self.vms)
            .iter()
            .filter(|(_, st)| matches!(st, ObservedState::Running | ObservedState::Paused))
            .map(|(id, _)| *id)
            .collect())
    }

    async fn host_info(&self) -> anyhow::Result<HostInfo> {
        Ok(HostInfo {
            hostname: "fake".into(),
            cpus: 4,
            kernel: "6.0-fake".into(),
            qemu_version: "QEMU emulator version 0.0.0".into(),
            agent_version: "test".into(),
            watchdog: *guard(&self.watchdog),
            thin_pools: guard(&self.thin_pools).clone(),
            cpu_model: "fake".into(),
            sockets: 1,
            uefi: Some(true),
            kvm: Some(!self.no_kvm.load(Ordering::SeqCst)),
            nics: vec![HostNic {
                name: "eno1".into(),
                mac: "aa:bb:cc:dd:ee:01".into(),
            }],
        })
    }

    async fn host_sample(&self) -> anyhow::Result<HostCounters> {
        let full = self.full.load(Ordering::SeqCst);
        let n = self.ticks.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(HostCounters {
            pressure: Some(Default::default()),
            cpu_busy_ticks: 50 * n,
            cpu_total_ticks: 100 * n,
            mem_total: 8 << 30,
            mem_available: if full { 100 << 20 } else { 6 << 30 },
            disk_total: 100 << 30,
            disk_available: if full { 2 << 30 } else { 60 << 30 },
            load1: 0.5,
            cpus: 4,
            uptime_secs: 3600,
            ..Default::default()
        })
    }

    async fn sample(&self, _id: Uuid) -> anyhow::Result<VmCounters> {
        // Crecen en cada llamada.
        let n = self.ticks.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(VmCounters {
            cpu_usec: 1_000_000 * n,
            mem_bytes: 512 << 20,
            disk_rd_bytes: 4096 * n,
            disk_wr_bytes: 8192 * n,
            net_rx_bytes: 1000 * n,
            net_tx_bytes: 2000 * n,
        })
    }

    /// El extremo remoto hace eco de lo que recibe.
    async fn open_console(
        &self,
        _id: Uuid,
        _kind: ConsoleKind,
    ) -> anyhow::Result<Box<dyn ConsoleStream>> {
        self.record("open_console");
        let (client, server) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let (mut r, mut w) = tokio::io::split(server);
            let _ = tokio::io::copy(&mut r, &mut w).await;
        });
        Ok(Box::new(client))
    }

    async fn change_cdrom(&self, _id: Uuid, _slot: u8, _iso: Option<&str>) -> anyhow::Result<()> {
        self.record("change_cdrom");
        Ok(())
    }

    async fn store_iso(
        &self,
        name: &str,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<u64> {
        self.record("store_iso");
        if guard(&self.images).iter().any(|i| i.name == name) {
            return Err(ImageError::AlreadyExists.into());
        }
        let mut buf = vec![];
        data.take(max_bytes + 1).read_to_end(&mut buf).await?;
        if buf.len() as u64 > max_bytes {
            return Err(ImageError::TooLarge.into());
        }
        self.add_image(name, ImageFormat::Iso, buf.len() as u64);
        Ok(buf.len() as u64)
    }

    async fn download_iso(
        &self,
        spec: &DownloadSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        self.record("download_iso");
        self.long_job(&progress).await?;
        let format = match spec.name.ends_with(".iso") {
            true => ImageFormat::Iso,
            false => ImageFormat::Qcow2,
        };
        self.add_image(&spec.name, format, 1024);
        Ok(1024)
    }

    async fn delete_image(&self, name: &str) -> anyhow::Result<()> {
        self.record("delete_image");
        guard(&self.images).retain(|i| i.name != name);
        Ok(())
    }

    async fn resize_disk(&self, _id: Uuid, _size_gb: u32) -> anyhow::Result<()> {
        self.record("resize_disk");
        Ok(())
    }

    async fn create_data_disk(&self, _id: Uuid, slot: u8, _size_gb: u32) -> anyhow::Result<()> {
        self.record(&format!("create_data_disk {slot}"));
        Ok(())
    }

    async fn resize_data_disk(&self, _id: Uuid, slot: u8, size_gb: u32) -> anyhow::Result<()> {
        self.record(&format!("resize_data_disk {slot} a {size_gb}"));
        Ok(())
    }

    async fn give_data_disk(&self, from: (Uuid, u8), to: (Uuid, u8)) -> anyhow::Result<()> {
        self.record(&format!("give_data_disk {} a {}", from.1, to.1));
        anyhow::ensure!(!self.fail_plug.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn delete_data_disk(&self, _id: Uuid, slot: u8) -> anyhow::Result<()> {
        self.record(&format!("delete_data_disk {slot}"));
        Ok(())
    }

    async fn plug_nic(&self, _id: Uuid, nic: &nidal_common::ExtraNic) -> anyhow::Result<()> {
        self.record(&format!("plug_nic {} en {}", nic.slot, nic.bridge));
        anyhow::ensure!(!self.fail_plug.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn unplug_nic(&self, _id: Uuid, slot: u8) -> anyhow::Result<()> {
        self.record(&format!("unplug_nic {slot}"));
        anyhow::ensure!(!self.fail_plug.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn move_nic(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()> {
        let bridge = spec.nic_at(slot).unwrap().0;
        self.record(&format!("move_nic {slot} a {bridge}"));
        anyhow::ensure!(!self.fail_plug.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn services(&self) -> anyhow::Result<Vec<Service>> {
        Ok(vec![Service {
            name: "nidal-server.service".into(),
            description: "Nidal".into(),
            state: "active".into(),
            since: Some(1),
            restartable: true,
            stoppable: false,
            system: false,
        }])
    }

    async fn restart_service(&self, name: &str) -> anyhow::Result<()> {
        self.record(&format!("restart_service {name}"));
        Ok(())
    }

    async fn set_service(&self, name: &str, on: bool) -> anyhow::Result<()> {
        self.record(&format!("set_service {name} {on}"));
        anyhow::ensure!(name == "cron.service", "{name} no se puede parar");
        Ok(())
    }

    async fn hosts_file(&self) -> anyhow::Result<String> {
        Ok("127.0.0.1 localhost\n".into())
    }

    async fn set_hosts_file(&self, before: &str, text: &str) -> anyhow::Result<()> {
        self.record(&format!("set_hosts_file {text}"));
        anyhow::ensure!(before == self.hosts_file().await?, "el fichero ha cambiado");
        Ok(())
    }

    async fn wake_host(&self, mac: &str) -> anyhow::Result<()> {
        self.record(&format!("wake_host {mac}"));
        anyhow::ensure!(!self.down.load(Ordering::SeqCst), "nodo caído");
        Ok(())
    }

    async fn changelog(&self, package: &str) -> anyhow::Result<String> {
        if package == "linux-nuevo" {
            return Err(nidal_common::ChangesUnpublished.into());
        }
        Ok(format!("cambios de {package}"))
    }

    async fn remove_thin_pool(&self, name: &str) -> anyhow::Result<()> {
        self.record(&format!("remove_thin_pool {name}"));
        Ok(())
    }

    async fn clear_disk_store(&self, name: &str, _uuid: Uuid) -> anyhow::Result<()> {
        self.record(&format!("clear_disk_store {name}"));
        anyhow::ensure!(!self.fail_mount.load(Ordering::SeqCst), "no está vacío");
        Ok(())
    }

    async fn host_network(&self) -> anyhow::Result<HostNetwork> {
        let br0 = NetIface {
            name: "br0".into(),
            kind: nidal_common::NetKind::Bridge,
            addresses: vec!["192.168.1.10/24".into()],
            ..Default::default()
        };
        let live = nidal_common::NetLive {
            name: "br0".into(),
            mac: "aa:bb:cc:dd:ee:01".into(),
            up: true,
            addresses: br0.addresses.clone(),
            master: None,
        };
        Ok(HostNetwork {
            read_only: None,
            ifaces: vec![br0],
            live: vec![live],
        })
    }

    async fn preview_network(&self, new: &[NetIface]) -> anyhow::Result<NetPreview> {
        anyhow::ensure!(
            !new.is_empty(),
            "el equipo se quedaría sin ninguna dirección"
        );
        Ok(NetPreview {
            files: vec![],
            cut_vms: 0,
        })
    }

    async fn apply_network(&self, new: &[NetIface]) -> anyhow::Result<Trial> {
        self.record(&format!("apply_network {}", new.len()));
        Ok(Trial {
            token: "clave".into(),
            seconds: 60,
        })
    }

    async fn host_firewall(&self) -> anyhow::Result<HostFirewall> {
        Ok(HostFirewall::default())
    }

    async fn apply_host_firewall(&self, new: &HostFirewall) -> anyhow::Result<Trial> {
        self.record(&format!("apply_host_firewall {}", new.web.join(",")));
        Ok(Trial {
            token: "clave".into(),
            seconds: 60,
        })
    }

    async fn access_log(&self) -> anyhow::Result<Vec<LogEntry>> {
        Ok(vec![])
    }

    async fn trial_status(&self) -> anyhow::Result<Option<TrialStatus>> {
        Ok(None)
    }

    async fn trial(&self, op: &TrialOp) -> anyhow::Result<()> {
        self.record(&format!("trial {op:?}"));
        let good = !matches!(op, TrialOp::Confirm(Some(t)) if t != "clave");
        anyhow::ensure!(good, "esa clave no es la de este cambio");
        Ok(())
    }

    async fn power(&self, action: PowerAction) -> anyhow::Result<()> {
        self.record(&format!("power {action:?}"));
        Ok(())
    }

    async fn host_settings(&self) -> anyhow::Result<HostSettings> {
        Ok(HostSettings {
            timezone: "Europe/Madrid".into(),
            timezones: vec!["America/Bogota".into(), "Europe/Madrid".into()],
            now: 1,
            synced: true,
            dns: Some(HostDns::default()),
        })
    }

    async fn set_host_settings(&self, new: &SetHostSettings) -> anyhow::Result<()> {
        self.record(&format!(
            "set_host_settings {}",
            serde_json::to_string(new)?
        ));
        Ok(())
    }

    async fn host_ssh(&self) -> anyhow::Result<Option<HostSsh>> {
        Ok(Some(HostSsh {
            password: false,
            keys: vec![],
        }))
    }

    async fn change_ssh(&self, change: &SshChange) -> anyhow::Result<()> {
        self.record(&format!("change_ssh {change:?}"));
        Ok(())
    }

    async fn host_updates(&self) -> anyhow::Result<HostUpdates> {
        Ok(HostUpdates {
            packages: vec![],
            checked_at: None,
            reboot_required: true,
            state: UpdateState::Idle,
        })
    }

    async fn start_updates(&self, action: UpdateAction) -> anyhow::Result<()> {
        self.record(&format!("start_updates {action:?}"));
        Ok(())
    }

    async fn log(&self, query: &LogQuery) -> anyhow::Result<Vec<LogEntry>> {
        Ok(vec![LogEntry {
            at: 1,
            priority: 6,
            source: "nidal-server".into(),
            message: format!("{query:?}"),
        }])
    }

    async fn host_disks(&self) -> anyhow::Result<Vec<HostDisk>> {
        Ok(vec![HostDisk {
            path: "/dev/sda".into(),
            model: None,
            serial: None,
            size: 1 << 40,
            rotational: true,
            bus: None,
            table: None,
            uses: vec![],
            empty: true,
            health: None,
        }])
    }

    async fn create_thin_pool(&self, disk: &str, name: &str) -> anyhow::Result<()> {
        self.record(&format!("create_thin_pool {disk} {name}"));
        anyhow::ensure!(disk == "/dev/sda", "el disco {disk} no está vacío");
        Ok(())
    }

    async fn format_disk(&self, disk: &str, _uuid: Uuid) -> anyhow::Result<()> {
        self.record(&format!("format_disk {disk}"));
        anyhow::ensure!(disk == "/dev/sda", "el disco {disk} no está vacío");
        Ok(())
    }

    async fn mount_disk_store(&self, name: &str, _uuid: Uuid) -> anyhow::Result<()> {
        self.record(&format!("mount_disk_store {name}"));
        anyhow::ensure!(!self.fail_mount.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn usb_devices(&self) -> anyhow::Result<Vec<UsbDevice>> {
        let device = |port: &str, id: &str, in_use| UsbDevice {
            port: port.into(),
            id: id.into(),
            name: "Prueba".into(),
            in_use,
        };
        Ok(vec![
            device("1-2", "046d:c31c", false),
            device("1-3", "0781:5581", true),
        ])
    }

    async fn pci_devices(&self) -> anyhow::Result<Vec<PciDevice>> {
        Ok(vec![PciDevice {
            address: "0000:01:00.0".into(),
            id: "10de:1c82".into(),
            vendor: "Prueba".into(),
            name: "Gráfica".into(),
            class: "VGA compatible controller".into(),
            driver: "nouveau".into(),
            iommu_group: Some(14),
            in_use: false,
        }])
    }

    async fn check_folder(&self, path: &str) -> anyhow::Result<()> {
        self.record(&format!("check_folder {path}"));
        anyhow::ensure!(!self.fail_plug.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn set_usb(&self, _id: Uuid, devices: &[String]) -> anyhow::Result<()> {
        self.record(&format!("set_usb {}", devices.join(" ")));
        anyhow::ensure!(!self.fail_plug.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn write_cloud_init(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        self.record(&format!(
            "write_cloud_init {} {}",
            spec.user,
            spec.ssh_keys.len()
        ));
        anyhow::ensure!(!self.fail_plug.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn set_stop_plan(&self, _id: Uuid, plan: StopPlan) -> anyhow::Result<()> {
        self.record(&format!("set_stop_plan {} {}", plan.order, plan.secs));
        Ok(())
    }

    async fn set_cpu_limit(&self, _id: Uuid, percent: Option<u32>) -> anyhow::Result<()> {
        self.record(&format!("set_cpu_limit {percent:?}"));
        anyhow::ensure!(!self.fail_plug.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn set_disk_options(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()> {
        let o = nidal_common::disk_options_at(&spec.disk_options, slot);
        self.record(&format!(
            "set_disk_options {slot}: {:?} {:?}",
            o.cache, o.read_mbps
        ));
        anyhow::ensure!(!self.fail_plug.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn set_nic_options(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()> {
        let o = spec.nic_at(slot).unwrap().1;
        let (cable, rate) = (
            if o.link_down { "fuera" } else { "puesto" },
            o.rate_mbit.unwrap_or(0),
        );
        self.record(&format!("set_nic_options {slot}: {cable}, {rate}"));
        anyhow::ensure!(!self.fail_plug.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn resize_live(&self, _id: Uuid, change: &LiveResize) -> anyhow::Result<()> {
        self.record("resize_live");
        *guard(&self.live_resize) = Some(change.clone());
        Ok(())
    }

    async fn clone_disk(
        &self,
        _id: Uuid,
        image: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.record("clone_disk");
        self.long_job(&progress).await?;
        self.add_image(image, ImageFormat::Qcow2, 1024);
        Ok(())
    }

    async fn move_disks(
        &self,
        _id: Uuid,
        store: Option<&str>,
        limit: Limit,
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.note_limit(limit);
        self.record(&format!("move_disks a {}", store.unwrap_or("local")));
        let full = guard(&self.full_store).clone();
        anyhow::ensure!(store.is_none() || store != full.as_deref(), "no cabe");
        Ok(())
    }

    async fn clone_vm_files(
        &self,
        src: Uuid,
        _id: Uuid,
        linked: bool,
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let how = if linked { " enlazado" } else { "" };
        self.record(&format!("clone_vm_files de {src}{how}"));
        Ok(())
    }

    async fn replica_export(
        &self,
        id: Uuid,
        base: Option<Uuid>,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        self.record("replica_export");
        // Como el de verdad, más avances de los que caben en el canal.
        for p in 0..20 {
            let _ = progress.send(Progress::Percent(p)).await;
        }
        if self.observe_state(id) != ObservedState::Running
            && base.is_some()
            && !self.lost_map.load(Ordering::SeqCst)
        {
            return Ok(0);
        }
        let manifest = ReplicaManifest {
            mark: Uuid::new_v4(),
            base,
            disks: vec![ReplicaDisk {
                slot: 0,
                full: base.is_none() || self.lost_map.load(Ordering::SeqCst),
            }],
            state: vec![],
        };
        let file = format!("{REPLICA_PREFIX}{}", ReplicaManifest::FILE);
        guard(&self.vm_files).insert((id, file), serde_json::to_vec(&manifest)?);
        Ok(if base.is_some() { 10 } else { 1000 })
    }

    async fn replica_sums(
        &self,
        _id: Uuid,
        slots: &[u8],
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.record(&format!("replica_sums {slots:?}"));
        Ok(())
    }

    async fn replica_reduce(
        &self,
        id: Uuid,
        base: Uuid,
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        self.record("replica_reduce");
        let file = format!("{REPLICA_PREFIX}{}", ReplicaManifest::FILE);
        let mut files = guard(&self.vm_files);
        let json = files.get_mut(&(id, file)).unwrap();
        let mut manifest: ReplicaManifest = serde_json::from_slice(json)?;
        manifest.base = Some(base);
        manifest.disks[0].full = false;
        *json = serde_json::to_vec(&manifest)?;
        Ok(20)
    }

    async fn replica_sent(&self, _id: Uuid, keep: Option<Uuid>) -> anyhow::Result<()> {
        self.record(if keep.is_some() {
            "replica_sent"
        } else {
            "replica_sent nada"
        });
        Ok(())
    }

    async fn replica_mark(&self, id: Uuid) -> anyhow::Result<Option<Uuid>> {
        if self.down.load(Ordering::SeqCst) {
            anyhow::bail!("el nodo no responde");
        }
        Ok(guard(&self.replicas).get(&id).copied())
    }

    async fn replica_apply(
        &self,
        id: Uuid,
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.record("replica_apply");
        let file = format!("{REPLICA_PREFIX}{}", ReplicaManifest::FILE);
        let json = guard(&self.vm_files).get(&(id, file)).cloned();
        let json = json.ok_or_else(|| anyhow::anyhow!("sin manifiesto"))?;
        let manifest: ReplicaManifest = serde_json::from_slice(&json)?;
        guard(&self.replicas).insert(id, manifest.mark);
        Ok(())
    }

    async fn replica_adopt(
        &self,
        spec: &InstanceSpec,
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.record("replica_adopt");
        if guard(&self.replicas).remove(&spec.id).is_none() {
            anyhow::bail!("este nodo no tiene una réplica entera de la VM");
        }
        guard(&self.vms).insert(spec.id, ObservedState::Stopped);
        Ok(())
    }

    async fn replica_delete(&self, id: Uuid) -> anyhow::Result<()> {
        self.record("replica_delete");
        guard(&self.replicas).remove(&id);
        Ok(())
    }

    async fn read_vm_file(
        &self,
        id: Uuid,
        file: &str,
    ) -> anyhow::Result<(u64, Box<dyn AsyncRead + Send + Unpin>)> {
        self.record("read_vm_file");
        let data = guard(&self.vm_files)
            .get(&(id, file.to_owned()))
            .cloned()
            .unwrap_or_else(|| file.as_bytes().to_vec());
        Ok((data.len() as u64, Box::new(std::io::Cursor::new(data))))
    }

    async fn write_vm_file(
        &self,
        id: Uuid,
        file: &str,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<u64> {
        self.record("write_vm_file");
        let mut buf = vec![];
        data.take(max_bytes + 1).read_to_end(&mut buf).await?;
        if buf.len() as u64 > max_bytes {
            return Err(ImageError::TooLarge.into());
        }
        let n = buf.len() as u64;
        guard(&self.vm_files).insert((id, file.to_owned()), buf);
        Ok(n)
    }

    async fn read_image(
        &self,
        name: &str,
    ) -> anyhow::Result<(u64, Box<dyn AsyncRead + Send + Unpin>)> {
        self.record("read_image");
        if !guard(&self.images).iter().any(|i| i.name == name) {
            anyhow::bail!("la imagen {name} no existe");
        }
        let data = name.as_bytes().to_vec();
        Ok((data.len() as u64, Box::new(std::io::Cursor::new(data))))
    }

    async fn stage_import(
        &self,
        mut data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<Uuid> {
        self.record("stage_import");
        let mut buf = vec![];
        tokio::io::AsyncReadExt::read_to_end(&mut data, &mut buf).await?;
        if buf.len() as u64 > max_bytes {
            return Err(ImageError::TooLarge.into());
        }
        Ok(Uuid::new_v4())
    }

    async fn import_disk(
        &self,
        _token: Uuid,
        name: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.record("import_disk");
        self.long_job(&progress).await?;
        self.add_image(name, ImageFormat::Qcow2, 1024);
        Ok(())
    }

    async fn backup(
        &self,
        _id: Uuid,
        store: &str,
        file: &str,
        chain: Option<&BackupChain>,
        skip: &[u8],
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        self.note_limit(limit);
        self.record(&format!("backup {}", in_store(store, file)));
        if !skip.is_empty() {
            self.record(&format!("backup sin {skip:?}"));
        }
        if let Some(chain) = chain {
            self.record(&format!("incremental {file} sobre {:?}", chain.base));
        }
        self.long_job(&progress).await?;
        Ok(4096)
    }

    async fn has_backup_base(
        &self,
        _id: Uuid,
        _store: &str,
        _chain: &BackupChain,
    ) -> anyhow::Result<bool> {
        Ok(self.backup_base.load(Ordering::SeqCst))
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
        self.note_limit(limit);
        self.record(&format!("restore {}", in_store(store, file)));
        self.record(&format!("restore discos {data_disks:?}"));
        if self.observe_state(id) != ObservedState::Stopped {
            anyhow::bail!("apaga la VM antes de restaurar una copia");
        }
        self.long_job(&progress).await
    }

    async fn backup_to_image(
        &self,
        store: &str,
        file: &str,
        name: &str,
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.note_limit(limit);
        self.record(&format!("backup_to_image {}", in_store(store, file)));
        self.long_job(&progress).await?;
        self.add_image(name, ImageFormat::Qcow2, 1024);
        Ok(())
    }

    async fn verify_backup(
        &self,
        store: &str,
        file: &str,
        _data_disks: &[u8],
        _progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.record(&format!("verify_backup {}", in_store(store, file)));
        if self.down.load(Ordering::SeqCst) {
            anyhow::bail!("el nodo no responde");
        }
        if self.bad_backup.lock().unwrap().as_deref() == Some(file) {
            return Err(ImageError::BadDisk(format!("{file}: roto")).into());
        }
        Ok(())
    }

    async fn delete_backup(&self, store: &str, file: &str) -> anyhow::Result<()> {
        self.record(&format!("delete_backup {}", in_store(store, file)));
        Ok(())
    }

    async fn mount_backup_store(
        &self,
        name: &str,
        server: &str,
        export: &str,
    ) -> anyhow::Result<()> {
        self.record(&format!("mount_backup_store {name} {server}:{export}"));
        anyhow::ensure!(!self.fail_mount.load(Ordering::SeqCst), "fallo programado");
        Ok(())
    }

    async fn set_proxy(&self, proxy: Option<&Proxy>) -> anyhow::Result<()> {
        if let Some(proxy) = proxy {
            self.record(&format!("set_proxy {proxy:?}"));
        }
        Ok(())
    }

    async fn set_s3_store(&self, name: &str, s3: &S3Store) -> anyhow::Result<()> {
        self.record(&format!("set_s3_store {name} {}", s3.target.bucket));
        if s3.secret_key == "mala" {
            anyhow::bail!("SignatureDoesNotMatch");
        }
        Ok(())
    }

    async fn mounted_stores(&self) -> anyhow::Result<HashMap<String, Option<(u64, u64)>>> {
        Ok(guard(&self.mounted).clone())
    }

    async fn unmount_backup_store(&self, name: &str) -> anyhow::Result<()> {
        self.record(&format!("unmount_backup_store {name}"));
        Ok(())
    }
}

/// Cómo registra el `FakeNode` una copia: el fichero solo si está en `local`, si no `almacén/fichero`.
fn in_store(store: &str, file: &str) -> String {
    if store == "local" {
        file.to_owned()
    } else {
        format!("{store}/{file}")
    }
}

pub const TEST_TOKEN: &str = "nidal_test_token";
pub const TEST_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAItest test@nidal";

pub struct TestApp {
    pub router: Router,
    pub state: AppState,
    pub node: Arc<FakeNode>,
    pub pool: SqlitePool,
}

impl TestApp {
    /// DB en memoria con migraciones, usuario `admin`, un token de API conocido y la imagen `debian-13`.
    pub async fn new() -> Self {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        db::migrate(&pool).await.unwrap();
        auth::bootstrap_admin(&pool, Some("secreto".into()))
            .await
            .unwrap();
        let user = sqlx::query_scalar::<_, String>("SELECT id FROM users")
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO api_tokens (id, project_id, user_id, name, token_hash, created_at)
             VALUES ('t1', ?, ?, 'test', ?, 0)",
        )
        .bind(nidal_common::DEFAULT_PROJECT_ID.to_string())
        .bind(user)
        .bind(auth::sha256_hex(TEST_TOKEN))
        .execute(&pool)
        .await
        .unwrap();
        let app = TestApp::bare(pool).await;
        app.add_image("debian-13").await;
        app
    }

    /// Sin usuarios ni imágenes (para los tests de auth).
    pub async fn bare(pool: SqlitePool) -> Self {
        let node = Arc::new(FakeNode::default());
        let state = AppState::new(pool.clone(), node.clone(), vec!["1.1.1.1".into()]);
        TestApp {
            router: crate::router(state.clone()),
            state,
            node,
            pool,
        }
    }

    pub async fn add_image(&self, name: &str) {
        self.node.add_image(name, ImageFormat::Qcow2, 1);
        sqlx::query(
            "INSERT INTO images (id, project_id, name, format, path, size_bytes, created_at)
             VALUES (?, ?, ?, 'qcow2', ?, 1, 0)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(nidal_common::DEFAULT_PROJECT_ID.to_string())
        .bind(name)
        .bind(format!("images/{name}.qcow2"))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Registra una ISO en la DB y en el nodo.
    pub async fn add_iso(&self, name: &str) {
        self.node.add_image(name, ImageFormat::Iso, 1);
        sqlx::query(
            "INSERT INTO images (id, project_id, name, format, path, size_bytes, created_at)
             VALUES (?, ?, ?, 'iso', ?, 1, 0)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(nidal_common::DEFAULT_PROJECT_ID.to_string())
        .bind(name)
        .bind(format!("images/{name}"))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Petición con el token de prueba.
    pub async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (st, _, v) = self
            .raw(
                method,
                uri,
                Some(("authorization", &format!("Bearer {TEST_TOKEN}"))),
                body,
            )
            .await;
        (st, v)
    }

    /// Petición con otro token (de otro usuario).
    pub async fn call_as(
        &self,
        token: &str,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (st, _, v) = self
            .raw(
                method,
                uri,
                Some(("authorization", &format!("Bearer {token}"))),
                body,
            )
            .await;
        (st, v)
    }

    /// Crea un usuario por la API y le da un token de API; devuelve (id, token).
    pub async fn user_with_token(&self, username: &str) -> (String, String) {
        let (st, v) = self
            .call(
                "POST",
                "/api/users",
                Some(serde_json::json!({"username": username, "password": "contraseña"})),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let id = v["id"].as_str().unwrap().to_owned();
        let token = format!("nidal_{username}");
        sqlx::query(
            "INSERT INTO api_tokens (id, project_id, user_id, name, token_hash, created_at)
             VALUES (?, ?, ?, 'test', ?, 0)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(nidal_common::DEFAULT_PROJECT_ID.to_string())
        .bind(&id)
        .bind(auth::sha256_hex(&token))
        .execute(&self.pool)
        .await
        .unwrap();
        (id, token)
    }

    /// Petición con el token de prueba y un cuerpo binario (subidas).
    pub async fn call_raw(&self, method: &str, uri: &str, body: Vec<u8>) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {TEST_TOKEN}"))
            .header("content-type", "application/octet-stream")
            .body(axum::body::Body::from(body))
            .unwrap();
        let res = self.router.clone().oneshot(req).await.unwrap();
        let st = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    pub async fn raw(
        &self,
        method: &str,
        uri: &str,
        header: Option<(&str, &str)>,
        body: Option<Value>,
    ) -> (StatusCode, axum::http::HeaderMap, Value) {
        let mut b = Request::builder().method(method).uri(uri);
        if body.is_some() {
            b = b.header("content-type", "application/json");
        }
        if let Some((k, v)) = header {
            b = b.header(k, v);
        }
        let req = b
            .body(body.map_or_else(Body::empty, |v| Body::from(v.to_string())))
            .unwrap();
        let res = self.router.clone().oneshot(req).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (
            status,
            headers,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}
