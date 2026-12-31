//! Rutas HTTP del `NodeApi` para `nidal-server --agent-only` (el mTLS lo pone el servidor).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{
    Json, Router,
    routing::{get, post},
};
use futures_util::TryStreamExt;
use hyper_util::rt::TokioIo;
use nidal_common::{
    CALL_PATH, CONSOLE_PATH, CONSOLE_UPGRADE, Call, ConsoleQuery, IMAGE_PATH, IMPORT_PATH,
    ISO_PATH, ImageQuery, NodeApi, Progress, RemoteError, TASK_PATH, Task, TaskLine, UploadQuery,
    VM_FILE_PATH, VM_FILE_SIZE, VmFileQuery, WatchdogState,
};
use serde_json::{Value, to_value as v};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;

use crate::watchdog::Watchdog;

pub fn router(node: Arc<dyn NodeApi>) -> Router {
    Router::new()
        .route(CALL_PATH, post(call))
        .route(TASK_PATH, post(task))
        .route(ISO_PATH, post(store_iso))
        .route(IMPORT_PATH, post(stage_import))
        .route(CONSOLE_PATH, get(console))
        .route(VM_FILE_PATH, get(read_vm_file).post(write_vm_file))
        .route(IMAGE_PATH, get(read_image))
        .with_state(node)
}

/// Autocerco (v0.9): sin ninguna llamada del control en este tiempo, el agente destruye sus VMs
/// HA. El control las enciende en otro nodo pasado el doble.
pub const FENCE_AFTER: Duration = Duration::from_secs(60);

/// Lo que el autocerco deja al latido del control (cada 10 s, hasta 5 de espera) cuando el agente
/// vuelve. Más retrasaría el watchdog por encima de los 120 s del control.
const RESUME_GRACE: Duration = Duration::from_secs(15);

/// Hora del último contacto, en segundos desde el arranque del host, en el directorio de ejecución.
const CONTACT_FILE: &str = "contact";

/// `router` más el autocerco, para `--agent-only`. `watchdog`: dispositivo que reinicia el host si
/// el autocerco no funciona.
pub fn router_with_fence(agent: Arc<crate::Agent>, watchdog: Option<PathBuf>) -> Router {
    let last = Arc::new(Mutex::new(restore_contact(&agent.run_dir)));
    let dog = watchdog.map(Watchdog::new);
    tokio::spawn(fence_loop(agent.clone(), last.clone(), dog));
    track_contact(router(agent), last)
}

fn uptime() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/uptime").ok()?;
    s.split_whitespace().next()?.parse().ok()
}

fn save_contact(run_dir: &Path, silent: Duration) {
    let Some(up) = uptime() else { return };
    let at = up - silent.as_secs_f64();
    if let Err(e) = std::fs::write(run_dir.join(CONTACT_FILE), at.to_string()) {
        tracing::warn!("no se pudo guardar la hora del último contacto: {e}");
    }
}

/// Último contacto antes de reiniciarse el agente, para que la cuenta del autocerco no empiece de
/// cero. Sin él (primer arranque del host), ahora.
fn restore_contact(run_dir: &Path) -> Instant {
    let now = Instant::now();
    let saved = std::fs::read_to_string(run_dir.join(CONTACT_FILE))
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .zip(uptime())
        // Negativo: el fichero es de antes de reiniciar el host.
        .and_then(|(at, up)| Duration::try_from_secs_f64(up - at).ok());
    let Some(silent) = saved else {
        save_contact(run_dir, Duration::ZERO);
        return now;
    };
    let silent = if silent < FENCE_AFTER {
        silent.min(FENCE_AFTER - RESUME_GRACE)
    } else {
        silent
    };
    now.checked_sub(silent).unwrap_or(now)
}

/// Cuándo tienen que estar muertas las VMs HA de este nodo si el agente ya no va a volver; `None` en
/// el nodo del control, que no tiene autocerco.
pub(crate) fn fence_deadline(run_dir: &Path) -> Option<Instant> {
    let fenced = run_dir.join(CONTACT_FILE).exists();
    fenced.then(|| restore_contact(run_dir) + FENCE_AFTER)
}

/// Apunta en `last` la hora de cada petición (solo el control puede llamar: mTLS).
fn track_contact(r: Router, last: Arc<Mutex<Instant>>) -> Router {
    r.layer(axum::middleware::map_request(move |req: Request| {
        *last.lock().unwrap() = Instant::now();
        std::future::ready(req)
    }))
}

async fn fence_loop(
    agent: Arc<crate::Agent>,
    last: Arc<Mutex<Instant>>,
    mut dog: Option<Watchdog>,
) {
    let mut term = signal(SignalKind::terminate()).expect("manejador de SIGTERM");
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    // Solo se guarda un contacto nuevo: el restaurado lleva el margen de `RESUME_GRACE`.
    let mut saved = *last.lock().unwrap();
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = term.recv() => {
                let Some(dog) = dog.as_mut().filter(|d| d.armed()) else { continue };
                if crate::systemd::host_stopping().await {
                    // systemd apaga las VMs con sus plazos: no hay que cortarle.
                    dog.disarm();
                    return;
                }
                tracing::warn!(
                    "hay VMs HA encendidas: si nidal-server no vuelve en 40 s, el watchdog reinicia el host"
                );
                continue;
            }
        }
        let contact = *last.lock().unwrap();
        let silent = contact.elapsed();
        if contact != saved {
            save_contact(&agent.run_dir, silent);
            saved = contact;
        }
        fence_step(&agent, silent, dog.as_mut()).await;
        let state = dog.as_ref().map_or(WatchdogState::Off, Watchdog::state);
        *agent.watchdog.lock().unwrap() = Some(state);
    }
}

async fn fence_step(agent: &crate::Agent, silent: Duration, dog: Option<&mut Watchdog>) {
    if silent >= FENCE_AFTER {
        // Si QEMU no termina, esto se atasca, nadie renueva el watchdog y el host se reinicia.
        match agent.fence_ha().await {
            Ok(ids) => {
                for id in ids {
                    tracing::warn!(%id, "autocerco: {}s sin noticias del control", silent.as_secs());
                }
            }
            Err(e) => tracing::error!("autocerco: {e:#}"),
        }
    } else if let Some(dog) = &dog {
        dog.pet();
    }
    let Some(dog) = dog else { return };
    // Sin respuesta de systemd, el watchdog se queda como estaba.
    match tokio::time::timeout(Duration::from_secs(10), agent.live_ha()).await {
        Ok(Ok(ids)) if ids.is_empty() => dog.disarm(),
        Ok(Ok(_)) => dog.arm(),
        Ok(Err(e)) => tracing::error!("watchdog: {e:#}"),
        Err(_) => tracing::error!("watchdog: systemd no responde"),
    }
}

/// Responde NDJSON: una `TaskLine` por línea, la última `Done` o `Error`.
/// shortcut: si el control corta la conexión la tarea sigue hasta el final; cancelar llegará con M4.
async fn task(State(node): State<Arc<dyn NodeApi>>, Json(t): Json<Task>) -> Response {
    let (out, lines) = mpsc::channel::<TaskLine>(16);
    tokio::spawn(async move {
        let (ptx, mut prx) = mpsc::channel(16);
        let run = run_task(node.as_ref(), t, ptx);
        tokio::pin!(run);
        let result = loop {
            tokio::select! {
                Some(p) = prx.recv() => { let _ = out.send(TaskLine::Progress(p)).await; }
                r = &mut run => break r,
            }
        };
        while let Ok(p) = prx.try_recv() {
            let _ = out.send(TaskLine::Progress(p)).await;
        }
        let last = match result {
            Ok(bytes) => TaskLine::Done { bytes },
            Err(e) => {
                tracing::warn!("tarea remota fallida: {e:#}");
                TaskLine::Error(RemoteError::from(&e))
            }
        };
        let _ = out.send(last).await;
    });
    let body = futures_util::stream::unfold(lines, |mut rx| async move {
        let mut buf = serde_json::to_vec(&rx.recv().await?).ok()?;
        buf.push(b'\n');
        Some((Ok::<_, std::convert::Infallible>(buf), rx))
    });
    (
        [("content-type", "application/x-ndjson")],
        Body::from_stream(body),
    )
        .into_response()
}

async fn run_task(
    node: &dyn NodeApi,
    t: Task,
    p: mpsc::Sender<Progress>,
) -> anyhow::Result<Option<u64>> {
    match t {
        Task::DownloadIso(spec) => return Ok(Some(node.download_iso(&spec, p).await?)),
        Task::BackupDisks {
            id,
            store,
            file,
            skip,
            limit,
        } => {
            return Ok(Some(
                node.backup(id, &store, &file, None, &skip, limit, p)
                    .await?,
            ));
        }
        Task::BackupIncremental {
            id,
            store,
            file,
            chain,
            skip,
            limit,
        } => {
            return Ok(Some(
                node.backup(id, &store, &file, Some(&chain), &skip, limit, p)
                    .await?,
            ));
        }
        Task::ImportDisk { token, name } => node.import_disk(token, &name, p).await?,
        Task::RestoreDisks {
            id,
            store,
            file,
            data_disks,
            limit,
        } => {
            node.restore_backup(id, &store, &file, &data_disks, limit, p)
                .await?
        }
        Task::BackupToImage {
            store,
            file,
            name,
            limit,
        } => node.backup_to_image(&store, &file, &name, limit, p).await?,
        Task::VerifyBackup {
            store,
            file,
            data_disks,
        } => node.verify_backup(&store, &file, &data_disks, p).await?,
        Task::Hibernate(spec) => node.hibernate(&spec, p).await?,
        Task::SnapshotRam { spec, name } => node.snapshot_ram(&spec, &name, p).await?,
        Task::ReplicaExport { id, base } => {
            return Ok(Some(node.replica_export(id, base, p).await?));
        }
        Task::ReplicaSums { id, slots } => node.replica_sums(id, &slots, p).await?,
        Task::ReplicaReduce { id, base } => {
            return Ok(Some(node.replica_reduce(id, base, p).await?));
        }
        Task::ReplicaApply(id) => node.replica_apply(id, p).await?,
        Task::ReplicaAdopt(spec) => node.replica_adopt(&spec, p).await?,
        Task::CloneDisk { id, image } => node.clone_disk(id, &image, p).await?,
        Task::MoveDisks { id, store, limit } => {
            node.move_disks(id, store.as_deref(), limit, p).await?
        }
        Task::CloneVmFiles { src, id, linked } => node.clone_vm_files(src, id, linked, p).await?,
    }
    Ok(None)
}

/// En su propia tarea: si el control corta la conexión, la orden no se queda a medias.
async fn call(State(node): State<Arc<dyn NodeApi>>, Json(c): Json<Call>) -> Response {
    let run = tokio::spawn(async move { dispatch(node.as_ref(), c).await });
    reply(run.await.unwrap_or_else(|e| Err(e.into())))
}

fn reply(r: anyhow::Result<Value>) -> Response {
    match r {
        Ok(value) => Json(value).into_response(),
        Err(e) => {
            tracing::warn!("llamada remota fallida: {e:#}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(RemoteError::from(&e)),
            )
                .into_response()
        }
    }
}

fn body_reader(body: Body) -> Box<dyn tokio::io::AsyncRead + Send + Unpin> {
    let stream = body.into_data_stream().map_err(std::io::Error::other);
    Box::new(tokio_util::io::StreamReader::new(stream))
}

async fn store_iso(
    State(node): State<Arc<dyn NodeApi>>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> Response {
    let Some(name) = q.name else {
        return reply(Err(anyhow::anyhow!("falta el nombre de la ISO")));
    };
    let r = node.store_iso(&name, body_reader(body), q.max_bytes).await;
    reply(r.and_then(|n| Ok(v(n)?)))
}

async fn stage_import(
    State(node): State<Arc<dyn NodeApi>>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> Response {
    let r = node.stage_import(body_reader(body), q.max_bytes).await;
    reply(r.and_then(|t| Ok(v(t)?)))
}

async fn read_vm_file(
    State(node): State<Arc<dyn NodeApi>>,
    Query(q): Query<VmFileQuery>,
) -> Response {
    match node.read_vm_file(q.id, &q.file).await {
        Ok((size, data)) => (
            [(VM_FILE_SIZE, size.to_string())],
            Body::from_stream(tokio_util::io::ReaderStream::new(data)),
        )
            .into_response(),
        Err(e) => reply(Err(e)),
    }
}

async fn read_image(State(node): State<Arc<dyn NodeApi>>, Query(q): Query<ImageQuery>) -> Response {
    match node.read_image(&q.name).await {
        Ok((size, data)) => (
            [(VM_FILE_SIZE, size.to_string())],
            Body::from_stream(tokio_util::io::ReaderStream::new(data)),
        )
            .into_response(),
        Err(e) => reply(Err(e)),
    }
}

async fn write_vm_file(
    State(node): State<Arc<dyn NodeApi>>,
    Query(q): Query<VmFileQuery>,
    body: Body,
) -> Response {
    let Some(max_bytes) = q.max_bytes else {
        return reply(Err(anyhow::anyhow!("falta max_bytes")));
    };
    let r = node
        .write_vm_file(q.id, &q.file, body_reader(body), max_bytes)
        .await;
    reply(r.and_then(|n| Ok(v(n)?)))
}

/// Abre la consola antes de responder (así los fallos llegan como `RemoteError`) y, tras el
/// 101, copia bytes en ambos sentidos hasta que uno de los dos lados cierre.
async fn console(
    State(node): State<Arc<dyn NodeApi>>,
    Query(q): Query<ConsoleQuery>,
    mut req: Request,
) -> Response {
    let wants = req.headers().get("upgrade").and_then(|h| h.to_str().ok());
    if !wants.is_some_and(|p| p.eq_ignore_ascii_case(CONSOLE_UPGRADE)) {
        return (StatusCode::BAD_REQUEST, "falta Upgrade: nidal-console").into_response();
    }
    let mut stream = match node.open_console(q.id, q.kind).await {
        Ok(s) => s,
        Err(e) => return reply(Err(e)),
    };
    let upgrade = hyper::upgrade::on(&mut req);
    tokio::spawn(async move {
        match upgrade.await {
            Ok(up) => {
                let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(up), &mut stream).await;
            }
            Err(e) => tracing::warn!("la consola remota no pudo cambiar de protocolo: {e}"),
        }
    });
    (
        StatusCode::SWITCHING_PROTOCOLS,
        [("connection", "upgrade"), ("upgrade", CONSOLE_UPGRADE)],
    )
        .into_response()
}

async fn dispatch(node: &dyn NodeApi, c: Call) -> anyhow::Result<Value> {
    Ok(match c {
        Call::EnsureNetwork(n) => v(node.ensure_network(&n).await?)?,
        Call::SyncNetworks(n) => v(node.sync_networks(&n).await?)?,
        Call::SetDhcpHosts(h) => v(node.set_dhcp_hosts(&h).await?)?,
        Call::ApplyFirewall(f) | Call::ApplyFirewallOut(f) => v(node.apply_firewall(&f).await?)?,
        Call::BridgeExists(name) => v(node.bridge_exists(&name).await?)?,
        Call::ObservedIps => v(node.observed_ips().await?)?,
        Call::RuntimeInfo(id) => v(node.runtime_info(id).await?)?,
        Call::HostJustBooted => v(node.host_just_booted().await?)?,
        Call::StartUpgrade(ver) => v(node.start_upgrade(&ver).await?)?,
        Call::ListImages => v(node.list_images().await?)?,
        Call::CreateInstance(s) | Call::CreateContainer(s) => v(node.create_instance(&s).await?)?,
        Call::FormatDataDisk { id, slot } => v(node.format_data_disk(id, slot).await?)?,
        Call::Start(s) | Call::StartContainer(s) => v(node.start(&s).await?)?,
        Call::Shutdown { id, timeout_ms } => {
            v(node.shutdown(id, Duration::from_millis(timeout_ms)).await?)?
        }
        Call::Destroy(id) => v(node.destroy(id).await?)?,
        Call::Pause(id) => v(node.pause(id).await?)?,
        Call::Resume(id) => v(node.resume(id).await?)?,
        Call::Reset(id) => v(node.reset(id).await?)?,
        Call::Wake(id) => v(node.wake(id).await?)?,
        Call::DiscardHibernation(id) => v(node.discard_hibernation(id).await?)?,
        Call::DeleteInstance(id) => v(node.delete_instance(id).await?)?,
        Call::ReleaseInstance(id) => v(node.release_instance(id).await?)?,
        Call::AdoptInstance(s) => v(node.adopt_instance(&s).await?)?,
        Call::StartIncoming(s) | Call::StartIncomingTpm(s) => v(node.start_incoming(&s).await?)?,
        Call::MigrateTo {
            id,
            host,
            port,
            limit,
        } => v(node.migrate_to(id, host, port, limit).await?)?,
        Call::MigrationStatus(id) => v(node.migration_status(id).await?)?,
        Call::Observe(id) => v(node.observe(id).await?)?,
        Call::ListLive => v(node.list_live().await?)?,
        Call::HostInfo => v(node.host_info().await?)?,
        Call::HostSample => v(node.host_sample().await?)?,
        Call::Sample(id) => v(node.sample(id).await?)?,
        Call::ChangeCdrom { id, slot, iso } => {
            v(node.change_cdrom(id, slot, iso.as_deref()).await?)?
        }
        Call::DeleteImage(name) => v(node.delete_image(&name).await?)?,
        Call::ResizeDisk { id, size_gb } => v(node.resize_disk(id, size_gb).await?)?,
        Call::CreateDataDisk { id, slot, size_gb } => {
            v(node.create_data_disk(id, slot, size_gb).await?)?
        }
        Call::ResizeDataDisk { id, slot, size_gb } => {
            v(node.resize_data_disk(id, slot, size_gb).await?)?
        }
        Call::GiveDataDisk { from, to } => v(node.give_data_disk(from, to).await?)?,
        Call::DeleteDataDisk { id, slot } => v(node.delete_data_disk(id, slot).await?)?,
        Call::PlugNic { id, nic } => v(node.plug_nic(id, &nic).await?)?,
        Call::UnplugNic { id, slot } => v(node.unplug_nic(id, slot).await?)?,
        Call::MoveNic { spec, slot } => v(node.move_nic(&spec, slot).await?)?,
        Call::WriteCloudInit { spec } => v(node.write_cloud_init(&spec).await?)?,
        Call::UsbDevices => v(node.usb_devices().await?)?,
        Call::PciDevices => v(node.pci_devices().await?)?,
        Call::CheckFolder(path) => v(node.check_folder(&path).await?)?,
        Call::HostDisks => v(node.host_disks().await?)?,
        Call::CreateThinPool { disk, name } => v(node.create_thin_pool(&disk, &name).await?)?,
        Call::FormatDisk { disk, uuid } => v(node.format_disk(&disk, uuid).await?)?,
        Call::MountDiskStore { name, uuid } => v(node.mount_disk_store(&name, uuid).await?)?,
        Call::Services => v(node.services().await?)?,
        Call::RestartService(name) => v(node.restart_service(&name).await?)?,
        Call::SetService { name, on } => v(node.set_service(&name, on).await?)?,
        Call::HostsFile => v(node.hosts_file().await?)?,
        Call::SetHostsFile { before, text } => v(node.set_hosts_file(&before, &text).await?)?,
        Call::WakeHost(mac) => v(node.wake_host(&mac).await?)?,
        Call::Changelog(package) => v(node.changelog(&package).await?)?,
        Call::RemoveThinPool(name) => v(node.remove_thin_pool(&name).await?)?,
        Call::ClearDiskStore { name, uuid } => v(node.clear_disk_store(&name, uuid).await?)?,
        Call::HostNetwork => v(node.host_network().await?)?,
        Call::PreviewNetwork(new) => v(node.preview_network(&new).await?)?,
        Call::ApplyNetwork(new) => v(node.apply_network(&new).await?)?,
        Call::HostFirewall => v(node.host_firewall().await?)?,
        Call::ApplyHostFirewall(new) => v(node.apply_host_firewall(&new).await?)?,
        Call::AccessLog => v(node.access_log().await?)?,
        Call::TrialStatus => v(node.trial_status().await?)?,
        Call::Trial(op) => v(node.trial(&op).await?)?,
        Call::Power(action) => v(node.power(action).await?)?,
        Call::HostSettings => v(node.host_settings().await?)?,
        Call::SetHostSettings(new) => v(node.set_host_settings(&new).await?)?,
        Call::HostSsh => v(node.host_ssh().await?)?,
        Call::ChangeSsh(change) => v(node.change_ssh(&change).await?)?,
        Call::HostUpdates => v(node.host_updates().await?)?,
        Call::StartUpdates(action) => v(node.start_updates(action).await?)?,
        Call::Log(query) => v(node.log(&query).await?)?,
        Call::SetUsb { id, devices } => v(node.set_usb(id, &devices).await?)?,
        Call::SetStopPlan { id, plan } => v(node.set_stop_plan(id, plan).await?)?,
        Call::SetCpuLimit { id, percent } => v(node.set_cpu_limit(id, percent).await?)?,
        Call::SetDiskOptions { spec, slot } => v(node.set_disk_options(&spec, slot).await?)?,
        Call::SetNicOptions { spec, slot } => v(node.set_nic_options(&spec, slot).await?)?,
        Call::ResizeLive { id, change } => v(node.resize_live(id, &change).await?)?,
        Call::SnapshotDisks { id, op, name } => v(node.snapshot(id, op, &name).await?)?,
        Call::RevertRam { spec, name } => v(node.revert_ram(&spec, &name).await?)?,
        Call::DeleteBackup { store, file } => v(node.delete_backup(&store, &file).await?)?,
        Call::HasBackupBase { id, store, chain } => {
            v(node.has_backup_base(id, &store, &chain).await?)?
        }
        Call::MountBackupStore {
            name,
            server,
            export,
        } => v(node.mount_backup_store(&name, &server, &export).await?)?,
        Call::SetS3Store { name, s3 } => v(node.set_s3_store(&name, &s3).await?)?,
        Call::MountedStores => v(node.mounted_stores().await?)?,
        Call::ReplicaSent { id, keep } => v(node.replica_sent(id, keep).await?)?,
        Call::ReplicaMark(id) => v(node.replica_mark(id).await?)?,
        Call::ReplicaDelete(id) => v(node.replica_delete(id).await?)?,
        Call::SetProxy(proxy) => v(node.set_proxy(proxy.as_ref()).await?)?,
        Call::UnmountBackupStore(name) => v(node.unmount_backup_store(&name).await?)?,
    })
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    use super::*;
    use crate::Agent;

    async fn post_call(app: Router, call: &Call) -> (StatusCode, Value) {
        let req = Request::post(CALL_PATH)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(call).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        let status = res.status();
        let body = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    /// Cada petición del control renueva la hora del último contacto.
    #[tokio::test]
    async fn requests_refresh_the_last_contact() {
        let dir = tempfile::tempdir().unwrap();
        let node = Arc::new(Agent::new(dir.path().join("data"), dir.path().join("run")));
        let old = Instant::now() - FENCE_AFTER * 2;
        let last = Arc::new(Mutex::new(old));
        post_call(track_contact(router(node), last.clone()), &Call::ListImages).await;
        assert!(last.lock().unwrap().elapsed() < FENCE_AFTER);
    }

    /// El silencio sobrevive al reinicio del agente, con un margen que no se guarda.
    #[test]
    fn a_restart_keeps_the_silence() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path();
        let restored = || restore_contact(run).elapsed().as_secs();
        assert!(fence_deadline(run).is_none(), "nodo del control");
        assert_eq!(restored(), 0, "sin fichero, ahora");
        assert!(fence_deadline(run).unwrap() <= Instant::now() + FENCE_AFTER);
        assert!(run.join(CONTACT_FILE).exists());
        for (silent, expected) in [(30, 30), (55, 45), (90, 90)] {
            save_contact(run, Duration::from_secs(silent));
            for _ in 0..2 {
                let got = restored();
                assert!((expected..expected + 3).contains(&got), "{silent}: {got}");
            }
        }
        let future = uptime().unwrap() + 1000.0;
        std::fs::write(run.join(CONTACT_FILE), future.to_string()).unwrap();
        assert_eq!(restored(), 0, "de antes de reiniciar el host");
    }

    #[test]
    fn a_missing_watchdog_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("watchdog");
        let mut dog = Watchdog::new(dev.clone());
        assert_eq!(dog.state(), WatchdogState::Failed);
        std::fs::write(&dev, b"").unwrap();
        assert_eq!(dog.state(), WatchdogState::Idle);
        // Existe, pero no es un watchdog.
        dog.arm();
        assert_eq!(dog.state(), WatchdogState::Failed);
    }

    #[tokio::test]
    async fn answers_results_and_typed_errors() {
        let dir = tempfile::tempdir().unwrap();
        let node = Arc::new(Agent::new(dir.path().join("data"), dir.path().join("run")));
        let (status, body) = post_call(router(node.clone()), &Call::ListImages).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, serde_json::json!([]));

        let (status, body) = post_call(router(node), &Call::DeleteImage("../x".into())).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let err: RemoteError = serde_json::from_value(body).unwrap();
        assert!(matches!(
            err,
            RemoteError::Image { .. } | RemoteError::Other { .. }
        ));
    }

    #[tokio::test]
    async fn a_call_finishes_even_if_the_control_hangs_up() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        let node = Arc::new(Agent::new(dir.path().join("data"), run.clone()));
        // Crea la carpeta y, después, la marca: se corta entre las dos.
        let call = Box::pin(post_call(router(node), &Call::HostJustBooted));
        assert!(futures_util::FutureExt::now_or_never(call).is_none());
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if run.join("host-booted").exists() {
                return;
            }
        }
        panic!("la orden se quedó a medias");
    }

    #[tokio::test]
    async fn uploads_store_isos_and_stage_imports() {
        let dir = tempfile::tempdir().unwrap();
        let node = Arc::new(Agent::new(dir.path().join("data"), dir.path().join("run")));
        let mut iso = vec![0u8; 40 << 10];
        iso[0x8001..0x8006].copy_from_slice(b"CD001");
        let post = |uri: String, body: Vec<u8>| {
            let app = router(node.clone());
            async move {
                let req = Request::post(uri).body(Body::from(body)).unwrap();
                let res = app.oneshot(req).await.unwrap();
                let status = res.status();
                let body = axum::body::to_bytes(res.into_body(), 1 << 20)
                    .await
                    .unwrap();
                (status, serde_json::from_slice::<Value>(&body).unwrap())
            }
        };
        let (status, body) = post(
            format!("{ISO_PATH}?name=a.iso&max_bytes=1048576"),
            iso.clone(),
        )
        .await;
        assert_eq!(
            (status, body),
            (StatusCode::OK, serde_json::json!(iso.len()))
        );

        let (status, body) = post(format!("{ISO_PATH}?name=a.iso&max_bytes=1048576"), iso).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(matches!(
            serde_json::from_value(body).unwrap(),
            RemoteError::Image { .. }
        ));

        let (status, body) = post(
            format!("{IMPORT_PATH}?max_bytes=1048576"),
            b"disco".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_value::<uuid::Uuid>(body).unwrap();
    }

    /// Necesita root, systemd y el módulo softdog, que aquí avisa en el registro en vez de reiniciar.
    /// Sin el módulo (o si ya está en uso) no comprueba nada.
    #[tokio::test]
    #[ignore = "requiere root y softdog"]
    async fn watchdog_covers_live_ha_vms() {
        let sh = |cmd: &str| {
            let o = std::process::Command::new("sh")
                .args(["-c", cmd])
                .output()
                .unwrap();
            o.status
                .success()
                .then(|| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        };
        if sh("[ ! -e /dev/watchdog ] && modprobe softdog soft_noboot=1 && udevadm settle")
            .is_none()
        {
            eprintln!("sin softdog: prueba omitida");
            return;
        }
        let state = || sh("cat /sys/class/watchdog/watchdog0/state").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let agent = Agent::new(dir.path().join("data"), dir.path().join("run"));
        let id = uuid::Uuid::new_v4();
        let vm = dir.path().join("run").join(id.to_string());
        let start = || {
            std::fs::create_dir_all(&vm).unwrap();
            std::fs::write(vm.join(crate::HA_MARK), b"").unwrap();
            sh(&format!(
                "systemd-run --collect --unit=nidal-vm-{id} sleep 600"
            ))
            .unwrap();
        };
        let mut dog = Watchdog::new("/dev/watchdog".into());

        fence_step(&agent, Duration::ZERO, Some(&mut dog)).await;
        assert_eq!(state(), "inactive", "sin VMs HA no cuenta");
        start();
        fence_step(&agent, Duration::ZERO, Some(&mut dog)).await;
        assert_eq!(state(), "active");
        assert_eq!(dog.state(), WatchdogState::Armed);
        assert_eq!(
            sh("cat /sys/class/watchdog/watchdog0/timeout").unwrap(),
            "40"
        );
        fence_step(&agent, FENCE_AFTER, Some(&mut dog)).await;
        assert!(!crate::systemd::is_active(id).await.unwrap(), "cercada");
        assert_eq!(state(), "inactive", "cerco hecho: no hay que reiniciar");

        // El agente muere con la VM encendida: la cuenta sigue y vence.
        start();
        fence_step(&agent, Duration::ZERO, Some(&mut dog)).await;
        drop(dog);
        assert_eq!(state(), "active");
        tokio::time::sleep(Duration::from_secs(43)).await;
        let log = sh("dmesg | grep softdog | tail -n 1").unwrap();
        assert!(log.contains("Triggered"), "{log}");

        // Vuelve, y al apagarse la VM lo para.
        let mut dog = Watchdog::new("/dev/watchdog".into());
        fence_step(&agent, Duration::ZERO, Some(&mut dog)).await;
        assert!(dog.armed());
        crate::systemd::stop_unit(id).await.unwrap();
        fence_step(&agent, Duration::ZERO, Some(&mut dog)).await;
        assert_eq!(state(), "inactive");
        sh("modprobe -r softdog").unwrap();
    }

    /// La consola necesita un servidor de verdad: `oneshot` no hace el cambio de protocolo.
    #[tokio::test]
    async fn console_upgrades_and_bridges_bytes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4();
        let vm = dir.path().join("run").join(id.to_string());
        std::fs::create_dir_all(&vm).unwrap();
        let serial = tokio::net::UnixListener::bind(vm.join("serial.sock")).unwrap();
        tokio::spawn(async move {
            let (mut s, _) = serial.accept().await.unwrap();
            let (mut r, mut w) = s.split();
            tokio::io::copy(&mut r, &mut w).await.unwrap();
        });
        let node = Arc::new(Agent::new(dir.path().join("data"), dir.path().join("run")));
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        tokio::spawn(axum::serve(tcp, router(node)).into_future());

        let client = reqwest::Client::new();
        let url = |id: uuid::Uuid| format!("http://{addr}{CONSOLE_PATH}?id={id}&kind=serial");
        let res = client
            .get(url(id))
            .header("connection", "upgrade")
            .header("upgrade", CONSOLE_UPGRADE)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SWITCHING_PROTOCOLS);
        let mut up = res.upgrade().await.unwrap();
        up.write_all(b"hola").await.unwrap();
        let mut buf = [0u8; 4];
        up.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"hola");

        let res = client
            .get(url(uuid::Uuid::new_v4()))
            .header("connection", "upgrade")
            .header("upgrade", CONSOLE_UPGRADE)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let res = client.get(url(id)).send().await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn tasks_stream_ndjson_ending_in_error() {
        let dir = tempfile::tempdir().unwrap();
        let node = Arc::new(Agent::new(dir.path().join("data"), dir.path().join("run")));
        let task = Task::BackupToImage {
            limit: None,
            store: "local".into(),
            file: "no-existe.qcow2".into(),
            name: "x.qcow2".into(),
        };
        let req = Request::post(TASK_PATH)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&task).unwrap()))
            .unwrap();
        let res = router(node).oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()["content-type"], "application/x-ndjson");
        let body = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let lines: Vec<TaskLine> = body
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_slice(l).unwrap())
            .collect();
        assert!(
            matches!(lines.last(), Some(TaskLine::Error(_))),
            "{lines:?}"
        );
    }
}
