//! `RemoteNode`: el `NodeApi` de un nodo secundario (`nidal-server --agent-only`) por HTTPS.
//!
//! El `reqwest::Client` llega ya hecho, con la CA del nodo y el certificado de cliente del
//! control (mTLS); aquí solo se traduce cada método a las rutas de `nidal_common::remote`.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Context;
use futures_util::TryStreamExt;
use nidal_common::{
    BackupChain, CALL_PATH, CONSOLE_PATH, CONSOLE_UPGRADE, Call, ConsoleKind, ConsoleQuery,
    ConsoleStream, DhcpHost, DownloadSpec, ExtraNic, FwDirection, HostCounters, HostDisk,
    HostFirewall, HostInfo, HostNetwork, HostSettings, HostSsh, HostUpdates, IMAGE_PATH,
    IMPORT_PATH, ISO_PATH, ImageInfo, ImageQuery, InstanceSpec, Limit, LiveResize, LogEntry,
    LogQuery, NetIface, NetPreview, NetworkSpec, NodeApi, ObservedState, PciDevice, PowerAction,
    Progress, Proxy, RemoteError, RuntimeInfo, S3Store, Service, SetHostSettings, SnapshotOp,
    SshChange, StopPlan, TASK_PATH, Task, TaskLine, Trial, TrialOp, TrialStatus, UpdateAction,
    UploadQuery, UsbDevice, VM_FILE_PATH, VM_FILE_SIZE, VmCounters, VmFileQuery, VmFirewall,
};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufReadExt, AsyncRead};
use tokio::sync::mpsc;
use uuid::Uuid;

pub struct RemoteNode {
    client: reqwest::Client,
    /// `https://host:puerto`, sin barra final.
    base: String,
}

impl RemoteNode {
    pub fn new(client: reqwest::Client, base: impl Into<String>) -> Self {
        let base = base.into().trim_end_matches('/').to_owned();
        Self { client, base }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    async fn call<T: DeserializeOwned>(&self, c: Call) -> anyhow::Result<T> {
        let res = self.client.post(self.url(CALL_PATH)).json(&c).send().await;
        decode(res).await
    }

    /// Ejecuta una tarea larga reenviando sus avances; devuelve el `bytes` de la línea `Done`.
    async fn task(&self, t: Task, progress: mpsc::Sender<Progress>) -> anyhow::Result<Option<u64>> {
        let res = self
            .client
            .post(self.url(TASK_PATH))
            .json(&t)
            .send()
            .await
            .context("el nodo no responde")?;
        if !res.status().is_success() {
            return Err(error_of(res).await);
        }
        let body = res.bytes_stream().map_err(std::io::Error::other);
        let mut lines = tokio_util::io::StreamReader::new(body).lines();
        while let Some(line) = lines.next_line().await? {
            if line.is_empty() {
                continue;
            }
            match serde_json::from_str(&line).context("línea de tarea no válida")? {
                TaskLine::Progress(p) => {
                    let _ = progress.send(p).await;
                }
                TaskLine::Done { bytes } => return Ok(bytes),
                TaskLine::Error(e) => return Err(e.into()),
            }
        }
        anyhow::bail!("el nodo cortó la tarea antes de terminar")
    }

    async fn upload<T: DeserializeOwned>(
        &self,
        path: &str,
        q: impl serde::Serialize,
        data: Box<dyn AsyncRead + Send + Unpin>,
    ) -> anyhow::Result<T> {
        let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(data));
        let res = self
            .client
            .post(self.url(path))
            .query(&q)
            .body(body)
            .send()
            .await;
        decode(res).await
    }

    /// `GET` de un fichero con su tamaño en la cabecera `VM_FILE_SIZE`.
    async fn download(
        &self,
        path: &str,
        q: impl serde::Serialize,
    ) -> anyhow::Result<(u64, Box<dyn AsyncRead + Send + Unpin>)> {
        let res = self
            .client
            .get(self.url(path))
            .query(&q)
            .send()
            .await
            .context("el nodo no responde")?;
        if !res.status().is_success() {
            return Err(error_of(res).await);
        }
        let size = res
            .headers()
            .get(VM_FILE_SIZE)
            .and_then(|h| h.to_str().ok()?.parse().ok())
            .context("el nodo no dio el tamaño del fichero")?;
        let body = res.bytes_stream().map_err(std::io::Error::other);
        Ok((size, Box::new(tokio_util::io::StreamReader::new(body))))
    }
}

async fn decode<T: DeserializeOwned>(res: reqwest::Result<reqwest::Response>) -> anyhow::Result<T> {
    let res = res.context("el nodo no responde")?;
    if !res.status().is_success() {
        return Err(error_of(res).await);
    }
    res.json().await.context("respuesta del nodo no válida")
}

/// El `RemoteError` del cuerpo, o un error genérico con el estado si no lo trae.
async fn error_of(res: reqwest::Response) -> anyhow::Error {
    let status = res.status();
    let body = res.bytes().await.unwrap_or_default();
    match serde_json::from_slice::<RemoteError>(&body) {
        Ok(e) => e.into(),
        Err(_) => anyhow::anyhow!(
            "el nodo respondió {status}: {}",
            String::from_utf8_lossy(&body)
        ),
    }
}

#[async_trait::async_trait]
impl NodeApi for RemoteNode {
    async fn ensure_network(&self, net: &NetworkSpec) -> anyhow::Result<()> {
        self.call(Call::EnsureNetwork(net.clone())).await
    }
    async fn sync_networks(&self, nets: &[NetworkSpec]) -> anyhow::Result<()> {
        self.call(Call::SyncNetworks(nets.to_vec())).await
    }
    async fn set_dhcp_hosts(&self, hosts: &[DhcpHost]) -> anyhow::Result<()> {
        self.call(Call::SetDhcpHosts(hosts.to_vec())).await
    }
    async fn apply_firewall(&self, vms: &[VmFirewall]) -> anyhow::Result<()> {
        let out = vms
            .iter()
            .flat_map(|v| &v.rules)
            .any(|r| r.direction == FwDirection::Out);
        let call = if out {
            Call::ApplyFirewallOut
        } else {
            Call::ApplyFirewall
        };
        self.call(call(vms.to_vec())).await
    }
    async fn bridge_exists(&self, name: &str) -> anyhow::Result<bool> {
        self.call(Call::BridgeExists(name.to_owned())).await
    }
    async fn observed_ips(&self) -> anyhow::Result<HashMap<String, String>> {
        self.call(Call::ObservedIps).await
    }
    async fn runtime_info(&self, id: Uuid) -> anyhow::Result<RuntimeInfo> {
        self.call(Call::RuntimeInfo(id)).await
    }
    async fn host_just_booted(&self) -> anyhow::Result<bool> {
        self.call(Call::HostJustBooted).await
    }
    async fn start_upgrade(&self, version: &str) -> anyhow::Result<()> {
        self.call(Call::StartUpgrade(version.to_owned())).await
    }
    async fn list_images(&self) -> anyhow::Result<Vec<ImageInfo>> {
        self.call(Call::ListImages).await
    }
    async fn create_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        let call = match spec.container {
            Some(_) => Call::CreateContainer,
            None => Call::CreateInstance,
        };
        self.call(call(spec.clone())).await
    }
    async fn format_data_disk(&self, id: Uuid, slot: u8) -> anyhow::Result<()> {
        self.call(Call::FormatDataDisk { id, slot }).await
    }
    async fn start(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        let call = match spec.container {
            Some(_) => Call::StartContainer,
            None => Call::Start,
        };
        self.call(call(spec.clone())).await
    }
    async fn shutdown(&self, id: Uuid, timeout: Duration) -> anyhow::Result<()> {
        let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        self.call(Call::Shutdown { id, timeout_ms }).await
    }
    async fn destroy(&self, id: Uuid) -> anyhow::Result<()> {
        self.call(Call::Destroy(id)).await
    }
    async fn pause(&self, id: Uuid) -> anyhow::Result<()> {
        self.call(Call::Pause(id)).await
    }
    async fn resume(&self, id: Uuid) -> anyhow::Result<()> {
        self.call(Call::Resume(id)).await
    }
    async fn reset(&self, id: Uuid) -> anyhow::Result<()> {
        self.call(Call::Reset(id)).await
    }
    async fn hibernate(
        &self,
        spec: &InstanceSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.task(Task::Hibernate(Box::new(spec.clone())), progress)
            .await?;
        Ok(())
    }
    async fn wake(&self, id: Uuid) -> anyhow::Result<()> {
        self.call(Call::Wake(id)).await
    }
    async fn discard_hibernation(&self, id: Uuid) -> anyhow::Result<()> {
        self.call(Call::DiscardHibernation(id)).await
    }
    async fn delete_instance(&self, id: Uuid) -> anyhow::Result<()> {
        self.call(Call::DeleteInstance(id)).await
    }
    async fn release_instance(&self, id: Uuid) -> anyhow::Result<()> {
        self.call(Call::ReleaseInstance(id)).await
    }
    async fn adopt_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        self.call(Call::AdoptInstance(spec.clone())).await
    }
    async fn start_incoming(&self, spec: &InstanceSpec) -> anyhow::Result<u16> {
        let call = if spec.tpm {
            Call::StartIncomingTpm
        } else {
            Call::StartIncoming
        };
        self.call(call(spec.clone())).await
    }
    async fn migrate_to(
        &self,
        id: Uuid,
        host: std::net::IpAddr,
        port: u16,
        limit: Limit,
    ) -> anyhow::Result<()> {
        let call = Call::MigrateTo {
            id,
            host,
            port,
            limit,
        };
        self.call(call).await
    }
    async fn migration_status(&self, id: Uuid) -> anyhow::Result<nidal_common::MigrationStatus> {
        self.call(Call::MigrationStatus(id)).await
    }
    async fn observe(&self, id: Uuid) -> anyhow::Result<ObservedState> {
        self.call(Call::Observe(id)).await
    }
    async fn list_live(&self) -> anyhow::Result<Vec<Uuid>> {
        self.call(Call::ListLive).await
    }
    async fn host_info(&self) -> anyhow::Result<HostInfo> {
        self.call(Call::HostInfo).await
    }
    async fn host_sample(&self) -> anyhow::Result<HostCounters> {
        self.call(Call::HostSample).await
    }
    async fn sample(&self, id: Uuid) -> anyhow::Result<VmCounters> {
        self.call(Call::Sample(id)).await
    }
    async fn open_console(
        &self,
        id: Uuid,
        kind: ConsoleKind,
    ) -> anyhow::Result<Box<dyn ConsoleStream>> {
        let res = self
            .client
            .get(self.url(CONSOLE_PATH))
            .query(&ConsoleQuery { id, kind })
            .header("connection", "upgrade")
            .header("upgrade", CONSOLE_UPGRADE)
            .send()
            .await
            .context("el nodo no responde")?;
        if res.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
            return Err(error_of(res).await);
        }
        Ok(Box::new(res.upgrade().await?))
    }
    async fn change_cdrom(&self, id: Uuid, slot: u8, iso: Option<&str>) -> anyhow::Result<()> {
        let iso = iso.map(str::to_owned);
        self.call(Call::ChangeCdrom { id, slot, iso }).await
    }
    async fn store_iso(
        &self,
        name: &str,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<u64> {
        let q = UploadQuery {
            name: Some(name.to_owned()),
            max_bytes,
        };
        self.upload(ISO_PATH, q, data).await
    }
    async fn download_iso(
        &self,
        spec: &DownloadSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        let bytes = self.task(Task::DownloadIso(spec.clone()), progress).await?;
        bytes.context("el nodo no dijo el tamaño de la ISO")
    }
    async fn delete_image(&self, name: &str) -> anyhow::Result<()> {
        self.call(Call::DeleteImage(name.to_owned())).await
    }
    async fn resize_disk(&self, id: Uuid, size_gb: u32) -> anyhow::Result<()> {
        self.call(Call::ResizeDisk { id, size_gb }).await
    }
    async fn create_data_disk(&self, id: Uuid, slot: u8, size_gb: u32) -> anyhow::Result<()> {
        self.call(Call::CreateDataDisk { id, slot, size_gb }).await
    }
    async fn resize_data_disk(&self, id: Uuid, slot: u8, size_gb: u32) -> anyhow::Result<()> {
        self.call(Call::ResizeDataDisk { id, slot, size_gb }).await
    }
    async fn give_data_disk(&self, from: (Uuid, u8), to: (Uuid, u8)) -> anyhow::Result<()> {
        self.call(Call::GiveDataDisk { from, to }).await
    }
    async fn delete_data_disk(&self, id: Uuid, slot: u8) -> anyhow::Result<()> {
        self.call(Call::DeleteDataDisk { id, slot }).await
    }
    async fn plug_nic(&self, id: Uuid, nic: &ExtraNic) -> anyhow::Result<()> {
        let nic = nic.clone();
        self.call(Call::PlugNic { id, nic }).await
    }
    async fn unplug_nic(&self, id: Uuid, slot: u8) -> anyhow::Result<()> {
        self.call(Call::UnplugNic { id, slot }).await
    }
    async fn move_nic(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()> {
        let spec = spec.clone();
        self.call(Call::MoveNic { spec, slot }).await
    }
    async fn usb_devices(&self) -> anyhow::Result<Vec<UsbDevice>> {
        self.call(Call::UsbDevices).await
    }
    async fn pci_devices(&self) -> anyhow::Result<Vec<PciDevice>> {
        self.call(Call::PciDevices).await
    }
    async fn check_folder(&self, path: &str) -> anyhow::Result<()> {
        self.call(Call::CheckFolder(path.to_owned())).await
    }
    async fn host_disks(&self) -> anyhow::Result<Vec<HostDisk>> {
        self.call(Call::HostDisks).await
    }
    async fn create_thin_pool(&self, disk: &str, name: &str) -> anyhow::Result<()> {
        let (disk, name) = (disk.to_owned(), name.to_owned());
        self.call(Call::CreateThinPool { disk, name }).await
    }
    async fn format_disk(&self, disk: &str, uuid: Uuid) -> anyhow::Result<()> {
        let disk = disk.to_owned();
        self.call(Call::FormatDisk { disk, uuid }).await
    }
    async fn mount_disk_store(&self, name: &str, uuid: Uuid) -> anyhow::Result<()> {
        let name = name.to_owned();
        self.call(Call::MountDiskStore { name, uuid }).await
    }
    async fn services(&self) -> anyhow::Result<Vec<Service>> {
        self.call(Call::Services).await
    }
    async fn restart_service(&self, name: &str) -> anyhow::Result<()> {
        self.call(Call::RestartService(name.to_owned())).await
    }
    async fn set_service(&self, name: &str, on: bool) -> anyhow::Result<()> {
        let name = name.to_owned();
        self.call(Call::SetService { name, on }).await
    }
    async fn hosts_file(&self) -> anyhow::Result<String> {
        self.call(Call::HostsFile).await
    }
    async fn set_hosts_file(&self, before: &str, text: &str) -> anyhow::Result<()> {
        let (before, text) = (before.to_owned(), text.to_owned());
        self.call(Call::SetHostsFile { before, text }).await
    }
    async fn wake_host(&self, mac: &str) -> anyhow::Result<()> {
        self.call(Call::WakeHost(mac.to_owned())).await
    }
    async fn changelog(&self, package: &str) -> anyhow::Result<String> {
        self.call(Call::Changelog(package.to_owned())).await
    }
    async fn remove_thin_pool(&self, name: &str) -> anyhow::Result<()> {
        self.call(Call::RemoveThinPool(name.to_owned())).await
    }
    async fn clear_disk_store(&self, name: &str, uuid: Uuid) -> anyhow::Result<()> {
        let name = name.to_owned();
        self.call(Call::ClearDiskStore { name, uuid }).await
    }
    async fn host_network(&self) -> anyhow::Result<HostNetwork> {
        self.call(Call::HostNetwork).await
    }
    async fn preview_network(&self, new: &[NetIface]) -> anyhow::Result<NetPreview> {
        self.call(Call::PreviewNetwork(new.to_vec())).await
    }
    async fn apply_network(&self, new: &[NetIface]) -> anyhow::Result<Trial> {
        self.call(Call::ApplyNetwork(new.to_vec())).await
    }
    async fn host_firewall(&self) -> anyhow::Result<HostFirewall> {
        self.call(Call::HostFirewall).await
    }
    async fn apply_host_firewall(&self, new: &HostFirewall) -> anyhow::Result<Trial> {
        self.call(Call::ApplyHostFirewall(new.clone())).await
    }
    async fn access_log(&self) -> anyhow::Result<Vec<LogEntry>> {
        self.call(Call::AccessLog).await
    }
    async fn trial_status(&self) -> anyhow::Result<Option<TrialStatus>> {
        self.call(Call::TrialStatus).await
    }
    async fn trial(&self, op: &TrialOp) -> anyhow::Result<()> {
        self.call(Call::Trial(op.clone())).await
    }
    async fn power(&self, action: PowerAction) -> anyhow::Result<()> {
        self.call(Call::Power(action)).await
    }
    async fn host_settings(&self) -> anyhow::Result<HostSettings> {
        self.call(Call::HostSettings).await
    }
    async fn set_host_settings(&self, new: &SetHostSettings) -> anyhow::Result<()> {
        self.call(Call::SetHostSettings(new.clone())).await
    }
    async fn host_ssh(&self) -> anyhow::Result<Option<HostSsh>> {
        self.call(Call::HostSsh).await
    }
    async fn change_ssh(&self, change: &SshChange) -> anyhow::Result<()> {
        self.call(Call::ChangeSsh(change.clone())).await
    }
    async fn host_updates(&self) -> anyhow::Result<HostUpdates> {
        self.call(Call::HostUpdates).await
    }
    async fn start_updates(&self, action: UpdateAction) -> anyhow::Result<()> {
        self.call(Call::StartUpdates(action)).await
    }
    async fn log(&self, query: &LogQuery) -> anyhow::Result<Vec<LogEntry>> {
        self.call(Call::Log(query.clone())).await
    }
    async fn set_usb(&self, id: Uuid, devices: &[String]) -> anyhow::Result<()> {
        let devices = devices.to_vec();
        self.call(Call::SetUsb { id, devices }).await
    }
    async fn set_stop_plan(&self, id: Uuid, plan: StopPlan) -> anyhow::Result<()> {
        self.call(Call::SetStopPlan { id, plan }).await
    }
    async fn set_cpu_limit(&self, id: Uuid, percent: Option<u32>) -> anyhow::Result<()> {
        self.call(Call::SetCpuLimit { id, percent }).await
    }
    async fn set_disk_options(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()> {
        let spec = spec.clone();
        self.call(Call::SetDiskOptions { spec, slot }).await
    }
    async fn write_cloud_init(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        let spec = spec.clone();
        self.call(Call::WriteCloudInit { spec }).await
    }
    async fn set_nic_options(&self, spec: &InstanceSpec, slot: u8) -> anyhow::Result<()> {
        let spec = spec.clone();
        self.call(Call::SetNicOptions { spec, slot }).await
    }
    async fn resize_live(&self, id: Uuid, change: &LiveResize) -> anyhow::Result<()> {
        let change = change.clone();
        self.call(Call::ResizeLive { id, change }).await
    }
    async fn snapshot(&self, id: Uuid, op: SnapshotOp, name: &str) -> anyhow::Result<()> {
        let name = name.to_owned();
        self.call(Call::SnapshotDisks { id, op, name }).await
    }
    async fn snapshot_ram(
        &self,
        spec: &InstanceSpec,
        name: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let (spec, name) = (Box::new(spec.clone()), name.to_owned());
        self.task(Task::SnapshotRam { spec, name }, progress)
            .await?;
        Ok(())
    }
    async fn revert_ram(&self, spec: &InstanceSpec, name: &str) -> anyhow::Result<()> {
        let (spec, name) = (spec.clone(), name.to_owned());
        self.call(Call::RevertRam { spec, name }).await
    }
    async fn stage_import(
        &self,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<Uuid> {
        let q = UploadQuery {
            name: None,
            max_bytes,
        };
        self.upload(IMPORT_PATH, q, data).await
    }
    async fn import_disk(
        &self,
        token: Uuid,
        name: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let name = name.to_owned();
        self.task(Task::ImportDisk { token, name }, progress)
            .await?;
        Ok(())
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
        let (store, file, skip) = (store.to_owned(), file.to_owned(), skip.to_vec());
        let t = match chain.cloned() {
            None => Task::BackupDisks {
                id,
                store,
                file,
                skip,
                limit,
            },
            Some(chain) => Task::BackupIncremental {
                id,
                store,
                file,
                chain,
                skip,
                limit,
            },
        };
        let bytes = self.task(t, progress).await?;
        bytes.context("el nodo no dijo el tamaño de la copia")
    }
    async fn has_backup_base(
        &self,
        id: Uuid,
        store: &str,
        chain: &BackupChain,
    ) -> anyhow::Result<bool> {
        self.call(Call::HasBackupBase {
            id,
            store: store.to_owned(),
            chain: chain.clone(),
        })
        .await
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
        let t = Task::RestoreDisks {
            limit,
            id,
            store: store.to_owned(),
            file: file.to_owned(),
            data_disks: data_disks.to_vec(),
        };
        self.task(t, progress).await?;
        Ok(())
    }
    async fn backup_to_image(
        &self,
        store: &str,
        file: &str,
        name: &str,
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let t = Task::BackupToImage {
            limit,
            store: store.to_owned(),
            file: file.to_owned(),
            name: name.to_owned(),
        };
        self.task(t, progress).await?;
        Ok(())
    }
    async fn verify_backup(
        &self,
        store: &str,
        file: &str,
        data_disks: &[u8],
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let t = Task::VerifyBackup {
            store: store.to_owned(),
            file: file.to_owned(),
            data_disks: data_disks.to_vec(),
        };
        self.task(t, progress).await?;
        Ok(())
    }
    async fn delete_backup(&self, store: &str, file: &str) -> anyhow::Result<()> {
        self.call(Call::DeleteBackup {
            store: store.to_owned(),
            file: file.to_owned(),
        })
        .await
    }
    async fn mount_backup_store(
        &self,
        name: &str,
        server: &str,
        export: &str,
    ) -> anyhow::Result<()> {
        self.call(Call::MountBackupStore {
            name: name.to_owned(),
            server: server.to_owned(),
            export: export.to_owned(),
        })
        .await
    }
    async fn set_proxy(&self, proxy: Option<&Proxy>) -> anyhow::Result<()> {
        self.call(Call::SetProxy(proxy.cloned())).await
    }
    async fn set_s3_store(&self, name: &str, s3: &S3Store) -> anyhow::Result<()> {
        self.call(Call::SetS3Store {
            name: name.to_owned(),
            s3: s3.clone(),
        })
        .await
    }
    async fn mounted_stores(&self) -> anyhow::Result<HashMap<String, Option<(u64, u64)>>> {
        self.call(Call::MountedStores).await
    }
    async fn unmount_backup_store(&self, name: &str) -> anyhow::Result<()> {
        self.call(Call::UnmountBackupStore(name.to_owned())).await
    }
    async fn replica_export(
        &self,
        id: Uuid,
        base: Option<Uuid>,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        let bytes = self
            .task(Task::ReplicaExport { id, base }, progress)
            .await?;
        bytes.context("el nodo no dijo lo que ocupa la réplica")
    }

    async fn replica_sums(
        &self,
        id: Uuid,
        slots: &[u8],
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let slots = slots.to_vec();
        self.task(Task::ReplicaSums { id, slots }, progress)
            .await
            .map(drop)
    }

    async fn replica_reduce(
        &self,
        id: Uuid,
        base: Uuid,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<u64> {
        let bytes = self
            .task(Task::ReplicaReduce { id, base }, progress)
            .await?;
        bytes.context("el nodo no dijo lo que ocupa la réplica")
    }

    async fn replica_sent(&self, id: Uuid, keep: Option<Uuid>) -> anyhow::Result<()> {
        self.call(Call::ReplicaSent { id, keep }).await
    }

    async fn replica_mark(&self, id: Uuid) -> anyhow::Result<Option<Uuid>> {
        self.call(Call::ReplicaMark(id)).await
    }

    async fn replica_apply(
        &self,
        id: Uuid,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.task(Task::ReplicaApply(id), progress).await.map(drop)
    }

    async fn replica_adopt(
        &self,
        spec: &InstanceSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let task = Task::ReplicaAdopt(Box::new(spec.clone()));
        self.task(task, progress).await.map(drop)
    }

    async fn replica_delete(&self, id: Uuid) -> anyhow::Result<()> {
        self.call(Call::ReplicaDelete(id)).await
    }

    async fn clone_disk(
        &self,
        id: Uuid,
        image: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let image = image.to_owned();
        self.task(Task::CloneDisk { id, image }, progress).await?;
        Ok(())
    }

    async fn move_disks(
        &self,
        id: Uuid,
        store: Option<&str>,
        limit: Limit,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let store = store.map(str::to_owned);
        self.task(Task::MoveDisks { limit, id, store }, progress)
            .await?;
        Ok(())
    }

    async fn clone_vm_files(
        &self,
        src: Uuid,
        id: Uuid,
        linked: bool,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        self.task(Task::CloneVmFiles { src, id, linked }, progress)
            .await?;
        Ok(())
    }

    async fn read_vm_file(
        &self,
        id: Uuid,
        file: &str,
    ) -> anyhow::Result<(u64, Box<dyn AsyncRead + Send + Unpin>)> {
        let q = VmFileQuery {
            id,
            file: file.to_owned(),
            max_bytes: None,
        };
        self.download(VM_FILE_PATH, q).await
    }

    async fn read_image(
        &self,
        name: &str,
    ) -> anyhow::Result<(u64, Box<dyn AsyncRead + Send + Unpin>)> {
        let q = ImageQuery {
            name: name.to_owned(),
        };
        self.download(IMAGE_PATH, q).await
    }

    async fn write_vm_file(
        &self,
        id: Uuid,
        file: &str,
        data: Box<dyn AsyncRead + Send + Unpin>,
        max_bytes: u64,
    ) -> anyhow::Result<u64> {
        let q = VmFileQuery {
            id,
            file: file.to_owned(),
            max_bytes: Some(max_bytes),
        };
        self.upload(VM_FILE_PATH, q, data).await
    }
}
