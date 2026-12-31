//! Copias de seguridad de los discos de cada VM (un `.qcow2` por disco, comprimido y sin disco
//! base; `backup_disk_file` da su nombre), con sus variables UEFI y su TPM (`backup_state_file`), y
//! su vuelta: restaurar sobre la VM o convertirlas en imagen.
//!
//! Con la VM encendida, QEMU copia un instante de los discos sin pararla (`blockdev-backup`) a
//! qcow2 temporales, que después se comprimen; apagada, basta `qemu-img convert`. El clonado de una
//! VM encendida usa el mismo mecanismo (`clone_disks`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use futures_util::future::join_all;
use nidal_common::{
    BackupChain, ImageError, Limit, MAX_DATA_DISKS, Progress, VM_STATE_FILES, backup_disk_file,
    backup_state_file, is_container_image, is_export, is_hostname, is_image_name, is_server,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::download::hex;
use crate::lvm;
use crate::qmp::Qmp;
use crate::storage::{
    StorageError, convert, copied_size, copy_state, drop_all_snapshot_state, drop_snapshots,
    ensure_space, instance_dir, prepare, qemu_img, virtual_size, vm_disks,
};

/// Lo que se espera a que un servidor NFS diga cuánto le queda; el control espera 5 s.
const SPACE_TIMEOUT: Duration = Duration::from_secs(3);

/// El control puede pedir montar o desmontar dos veces a la vez, y se montaría uno encima del otro.
static MOUNT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Nombre de fichero de copia aceptable: sin rutas y acabado en `.qcow2`.
pub fn is_backup_file(name: &str) -> bool {
    is_image_name(name) && name.ends_with(".qcow2")
}

pub fn backups_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("backups")
}

/// Punto de montaje del almacén NFS `name` (docs/fase5-plan.md, D2).
pub fn store_mount_dir(data_dir: &Path, name: &str) -> PathBuf {
    data_dir.join("backup-stores").join(name)
}

/// `true` si `path` es un punto de montaje según `mountinfo` (formato de
/// `/proc/self/mountinfo`: el quinto campo, con espacios y barras escapados en octal).
pub fn is_mount_point(mountinfo: &str, path: &Path) -> bool {
    let want: String = path
        .to_string_lossy()
        .chars()
        .map(|c| match c {
            ' ' => "\\040".to_owned(),
            '\t' => "\\011".to_owned(),
            '\n' => "\\012".to_owned(),
            '\\' => "\\134".to_owned(),
            c => c.to_string(),
        })
        .collect();
    mountinfo
        .lines()
        .any(|l| l.split(' ').nth(4) == Some(want.as_str()))
}

async fn is_mounted(dir: &Path) -> std::io::Result<bool> {
    let info = tokio::fs::read_to_string("/proc/self/mountinfo").await?;
    Ok(is_mount_point(&info, dir))
}

/// Origen de `mount -t nfs`: `servidor:/export`, con corchetes si el servidor es IPv6.
fn nfs_source(server: &str, export: &str) -> String {
    if server.contains(':') {
        format!("[{server}]:{export}")
    } else {
        format!("{server}:{export}")
    }
}

pub(crate) fn check_store_name(name: &str) -> anyhow::Result<()> {
    ensure!(
        is_hostname(name) && name != "local",
        "nombre de almacén no válido: {name}"
    );
    Ok(())
}

/// Monta el almacén si no lo está ya.
pub async fn mount_store(
    data_dir: &Path,
    name: &str,
    server: &str,
    export: &str,
) -> anyhow::Result<()> {
    check_store_name(name)?;
    ensure!(
        is_server(server) && is_export(export),
        "servidor o export NFS no válido"
    );
    // retry=0 y el límite de tiempo: un NAS caído no deja colgado al reconciliador.
    let options = "nosuid,nodev,noexec,retry=0";
    mount(data_dir, name, "nfs", options, &nfs_source(server, export)).await
}

/// Monta como almacén el disco con ese UUID, si no lo está ya.
pub async fn mount_disk(data_dir: &Path, name: &str, uuid: Uuid) -> anyhow::Result<()> {
    check_store_name(name)?;
    let src = format!("UUID={uuid}");
    mount(data_dir, name, "ext4", "nosuid,nodev,noexec", &src).await
}

async fn mount(
    data_dir: &Path,
    name: &str,
    fs: &str,
    options: &str,
    src: &str,
) -> anyhow::Result<()> {
    let _guard = MOUNT_LOCK.lock().await;
    let dir = store_mount_dir(data_dir, name);
    if is_mounted(&dir).await? {
        return Ok(());
    }
    tokio::fs::create_dir_all(&dir).await?;
    let mount = Command::new("mount")
        .args(["-t", fs, "-o", options, src])
        .arg(&dir)
        .kill_on_drop(true)
        .output();
    let Ok(out) = tokio::time::timeout(Duration::from_secs(30), mount).await else {
        bail!("el almacén {name} ({src}) no responde");
    };
    let out = out?;
    if !out.status.success() {
        bail!(
            "no se pudo montar el almacén {name} ({src}): {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Carpeta del almacén `store`: `backups/` si es `local`; si no, su punto de montaje, que
/// tiene que estar montado (nunca se escribe en la carpeta vacía de debajo, D6).
pub async fn store_dir(data_dir: &Path, store: &str) -> anyhow::Result<PathBuf> {
    if store == "local" {
        return Ok(backups_dir(data_dir));
    }
    check_store_name(store)?;
    let dir = store_mount_dir(data_dir, store);
    ensure!(
        is_mounted(&dir).await?,
        "el almacén de copias {store} no está montado"
    );
    Ok(dir)
}

/// Almacenes montados, con lo que les cabe y lo que les queda; `None` si su servidor no contesta.
pub async fn mounted(data_dir: &Path) -> anyhow::Result<HashMap<String, Option<(u64, u64)>>> {
    let mut names = vec![];
    // Listar la carpeta de los puntos de montaje no pregunta nada a los servidores.
    match tokio::fs::read_dir(data_dir.join("backup-stores")).await {
        Ok(mut dirs) => {
            while let Some(d) = dirs.next_entry().await? {
                names.extend(d.file_name().into_string().ok());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let info = tokio::fs::read_to_string("/proc/self/mountinfo").await?;
    names.retain(|n| is_mount_point(&info, &store_mount_dir(data_dir, n)));
    let ask = names.into_iter().map(|name| async {
        let dir = store_mount_dir(data_dir, &name);
        let space = tokio::time::timeout(SPACE_TIMEOUT, crate::metrics::disk_space(&dir)).await;
        (name, space.ok().and_then(Result::ok))
    });
    Ok(join_all(ask).await.into_iter().collect())
}

/// Desmonta el almacén y borra su carpeta vacía; si no estaba montado no es un error.
pub async fn unmount_store(data_dir: &Path, name: &str) -> anyhow::Result<()> {
    check_store_name(name)?;
    let _guard = MOUNT_LOCK.lock().await;
    let dir = store_mount_dir(data_dir, name);
    if is_mounted(&dir).await? {
        let umount = |args: &[&str]| {
            let out = Command::new("umount")
                .args(args)
                .arg(&dir)
                .kill_on_drop(true)
                .output();
            tokio::time::timeout(Duration::from_secs(10), out)
        };
        // Sin contestar en ese plazo, el servidor está caído: solo entonces se fuerza, porque
        // forzarlo corta lo que se esté escribiendo.
        let out = match umount(&[]).await {
            Ok(out) => out?,
            // Soltado: lo que esperaba era despedirse del servidor.
            Err(_) if !is_mounted(&dir).await? => return Ok(()),
            Err(_) => umount(&["-f"])
                .await
                .with_context(|| format!("el servidor de {name} no responde al desmontarlo"))??,
        };
        if !out.status.success() {
            bail!(
                "no se pudo desmontar el almacén {name}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    }
    // Solo borra la carpeta si está vacía: nunca lo que quede dentro.
    let _ = tokio::fs::remove_dir(&dir).await;
    Ok(())
}

/// Fichero temporal que se borra al soltarlo. Contiene `.part-` (lo limpia `cleanup_partials`).
pub(crate) struct Temp(pub PathBuf);

impl Temp {
    pub fn new(dir: &Path, name: &str) -> Self {
        Temp(dir.join(format!(".{name}.part-{}", Uuid::new_v4())))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn check_file(name: &str) -> Result<(), StorageError> {
    if is_backup_file(name) {
        Ok(())
    } else {
        Err(ImageError::InvalidName.into())
    }
}

/// Reenvía el avance de una fase a `out`, en el tramo `from..to` del total.
pub(crate) fn phase(out: &mpsc::Sender<Progress>, from: u8, to: u8) -> mpsc::Sender<Progress> {
    let (tx, mut rx) = mpsc::channel(16);
    let out = out.clone();
    tokio::spawn(async move {
        while let Some(p) = rx.recv().await {
            let p = match p {
                Progress::Percent(p) => {
                    Progress::Percent(from + (u16::from(to - from) * u16::from(p) / 100) as u8)
                }
                other => other,
            };
            let _ = out.send(p).await;
        }
    });
    tx
}

/// Publica `tmp` como `backups/<file>` sin pisar nada y devuelve su tamaño.
async fn publish(tmp: &Temp, dst: &Path) -> Result<u64, StorageError> {
    match tokio::fs::hard_link(&tmp.0, dst).await {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(ImageError::AlreadyExists.into());
        }
        r => r?,
    }
    Ok(tokio::fs::metadata(dst).await?.len())
}

/// Extensión del fichero con la suma SHA-256 de los demás de la copia, en el formato de `sha256sum`.
const SUMS: &str = "sha256";

async fn sha256(path: &Path, progress: &mpsc::Sender<Progress>) -> std::io::Result<String> {
    let mut f = tokio::fs::File::open(path).await?;
    let total = f.metadata().await?.len().max(1);
    let (mut hasher, mut buf) = (Sha256::new(), vec![0; 1 << 20]);
    let (mut done, mut last) = (0, 0);
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            return Ok(hex(&hasher.finalize()));
        }
        hasher.update(&buf[..n]);
        done += n as u64;
        let pct = (done * 100 / total).min(100) as u8;
        if pct != last {
            last = pct;
            let _ = progress.send(Progress::Percent(pct)).await;
        }
    }
}

/// Avance del elemento `i` de `n`.
fn part(out: &mpsc::Sender<Progress>, i: usize, n: usize) -> mpsc::Sender<Progress> {
    phase(out, (i * 100 / n) as u8, ((i + 1) * 100 / n) as u8)
}

/// Temporales con las variables UEFI y el TPM que haya, y el nombre definitivo de cada uno.
type State = Vec<(Temp, PathBuf)>;

/// Prepara en `dir` la copia `file` de las variables UEFI y el TPM de la VM de la carpeta `vm`.
async fn save_state(vm: &Path, dir: &Path, file: &str) -> Result<State, StorageError> {
    let mut ready = vec![];
    for state in VM_STATE_FILES {
        let src = vm.join(state);
        if tokio::fs::try_exists(&src).await? {
            let name = backup_state_file(file, state);
            let tmp = Temp::new(dir, &name);
            copy_state(&src, &tmp.0).await?;
            ready.push((tmp, dir.join(name)));
        }
    }
    Ok(ready)
}

/// Copia comprimida de `disks` (hueco, fichero y copia de `dir` en la que se apoya, si es
/// incremental: discos de la VM o temporales de la copia en caliente). La publica junto con
/// `ready` y las sumas de todos (`SUMS`), todos los ficheros o ninguno, y devuelve lo que ocupan.
async fn compress(
    dir: &Path,
    disks: &[(u8, &Path, Option<&str>)],
    mut ready: State,
    file: &str,
    limit: Limit,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    let mut sums = String::new();
    for (tmp, dst) in &ready {
        let name = dst.file_name().unwrap_or_default().to_string_lossy();
        sums += &format!("{}  {name}\n", sha256(&tmp.0, &progress).await?);
    }
    for (i, (slot, src, base)) in disks.iter().enumerate() {
        let name = backup_disk_file(file, *slot);
        let tmp = Temp::new(dir, &name);
        let mut args: Vec<&std::ffi::OsStr> = vec!["-c".as_ref(), "-O".as_ref(), "qcow2".as_ref()];
        if let Some(base) = base {
            args.extend(["-F", "qcow2", "-B", base].map(<_ as AsRef<std::ffi::OsStr>>::as_ref));
        }
        args.extend([src.as_os_str(), tmp.0.as_os_str()]);
        let progress = part(&progress, i, disks.len());
        convert(&args, limit, phase(&progress, 0, 90)).await?;
        let sum = sha256(&tmp.0, &phase(&progress, 90, 100)).await?;
        sums += &format!("{sum}  {name}\n");
        ready.push((tmp, dir.join(name)));
    }
    let name = backup_state_file(file, SUMS);
    let tmp = Temp::new(dir, &name);
    tokio::fs::write(&tmp.0, sums).await?;
    ready.push((tmp, dir.join(name)));
    let mut size = 0;
    for (i, (tmp, dst)) in ready.iter().enumerate() {
        match publish(tmp, dst).await {
            Ok(n) => size += n,
            Err(e) => {
                for (_, done) in &ready[..i] {
                    let _ = tokio::fs::remove_file(done).await;
                }
                return Err(e);
            }
        }
    }
    Ok(size)
}

/// Copia de los discos `slots` de una VM apagada en la carpeta del almacén `dir`. Devuelve lo que ocupa.
pub async fn offline(
    data_dir: &Path,
    dir: &Path,
    id: Uuid,
    file: &str,
    slots: &[u8],
    limit: Limit,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    check_file(file)?;
    tokio::fs::create_dir_all(dir).await?;
    let from = instance_dir(data_dir, id);
    let paths: Vec<_> = slots
        .iter()
        .copied()
        .map(|slot| (slot, from.join(format!("disk{slot}.qcow2"))))
        .collect();
    let disks: Vec<_> = paths.iter().map(|(n, p)| (*n, p.as_path(), None)).collect();
    let state = save_state(&from, dir, file).await?;
    compress(dir, &disks, state, file, limit, progress).await
}

/// Copia de los discos `slots` de una VM encendida, sin pararla y todos del mismo instante; las
/// variables UEFI y el TPM, de justo antes. `vm` es su carpeta, `qmp` su socket QMP y `qga` el de su
/// Guest Agent. Con `chain`, cada disco se apoya en la copia anterior si QEMU sabe qué cambió desde
/// ella.
#[allow(clippy::too_many_arguments)]
pub async fn live(
    vm: &Path,
    dir: &Path,
    mut qmp: Qmp<UnixStream>,
    qga: &Path,
    slots: &[u8],
    file: &str,
    chain: Option<&BackupChain>,
    limit: Limit,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    check_file(file)?;
    tokio::fs::create_dir_all(dir).await?;
    let state = save_state(vm, dir, file).await?;
    let devices: Vec<_> = slots.iter().map(|slot| format!("disk{slot}")).collect();
    let what = chain.map_or(What::Full, |chain| What::Chain(chain, file));
    let done = async {
        let temps = copy_to_temps(
            dir,
            &mut qmp,
            qga,
            &devices,
            "nidal-backup",
            what,
            limit,
            &phase(&progress, 0, 50),
        )
        .await?;
        let disks: Vec<_> = slots
            .iter()
            .zip(&temps)
            .map(|(slot, (tmp, base))| (*slot, tmp.0.as_path(), base.as_deref()))
            .collect();
        let progress = phase(&progress, 50, 100);
        compress(dir, &disks, state, file, limit, progress).await
    }
    .await;
    if let Some(chain) = chain {
        // Si falló, la siguiente copia sigue partiendo de la última buena.
        let new = bitmap(chain, file);
        let old = |name: &str| (name == new) != done.is_ok();
        if let Err(e) = drop_bitmaps(&mut qmp, chain, old).await {
            tracing::warn!("no se quitaron los mapas de cambios que sobran: {e}");
        }
    }
    done
}

/// Nombre del mapa de bits con lo que cambió en un disco desde la copia `file`.
pub(crate) fn bitmap(chain: &BackupChain, file: &str) -> String {
    format!("nidal-{}-{file}", chain.job)
}

/// `query-block`. El programa que sirve los discos de un contenedor lo da vacío: los suyos son nodos con ese nombre.
pub(crate) async fn blocks(qmp: &mut Qmp<UnixStream>) -> Result<Value, crate::qmp::QmpError> {
    let blocks = qmp.execute("query-block", None).await?;
    if blocks.as_array().is_some_and(|b| !b.is_empty()) {
        return Ok(blocks);
    }
    let nodes = qmp.execute("query-named-block-nodes", None).await?;
    Ok(as_devices(&nodes))
}

fn as_devices(nodes: &Value) -> Value {
    let disk = |n: &&Value| {
        let slot = n["node-name"].as_str().and_then(|n| n.strip_prefix("disk"));
        slot.is_some_and(|s| s.parse::<u8>().is_ok())
    };
    let nodes = nodes.as_array().into_iter().flatten().filter(disk);
    nodes
        .map(|n| json!({ "device": n["node-name"], "inserted": n }))
        .collect()
}

/// Mapas de bits de `device` según `query-block`.
fn bitmaps<'a>(blocks: &'a Value, device: &str) -> impl Iterator<Item = &'a str> {
    blocks
        .as_array()
        .and_then(|b| b.iter().find(|d| d["device"] == device))
        .and_then(|d| d["inserted"]["dirty-bitmaps"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|b| b["name"].as_str())
}

/// Fichero de la copia anterior en la que se puede apoyar la de `device`: está en `dir` y QEMU
/// sabe qué cambió desde ella.
pub fn base_of(blocks: &Value, dir: &Path, device: &str, chain: &BackupChain) -> Option<String> {
    let base = chain.base.as_deref()?;
    check_file(base).ok()?;
    let known = bitmap(chain, base);
    let slot = device.strip_prefix("disk")?.parse().ok()?;
    let file = backup_disk_file(base, slot);
    (bitmaps(blocks, device).any(|b| b == known) && dir.join(&file).exists()).then_some(file)
}

/// Quita de todos los discos los mapas de la tarea de `chain` que cumplan `which`.
pub(crate) async fn drop_bitmaps(
    qmp: &mut Qmp<UnixStream>,
    chain: &BackupChain,
    which: impl Fn(&str) -> bool,
) -> Result<(), crate::qmp::QmpError> {
    let blocks = blocks(qmp).await?;
    let prefix = bitmap(chain, "");
    for device in blocks.as_array().into_iter().flatten() {
        let device = device["device"].as_str().unwrap_or_default();
        for name in bitmaps(&blocks, device).filter(|b| b.starts_with(&prefix) && which(b)) {
            let args = json!({ "node": device, "name": name });
            qmp.execute("block-dirty-bitmap-remove", Some(args)).await?;
        }
    }
    Ok(())
}

/// Copia los discos `files` (`diskN.qcow2`) de una VM encendida a la carpeta `to` de la VM `id`,
/// todos en el mismo instante. Cada copia sigue apoyada en la misma base que su origen: solo se
/// copia lo que la VM escribió. `qmp` y `qga` son los sockets QMP y del Guest Agent de la VM origen.
pub async fn clone_disks(
    to: &Path,
    id: Uuid,
    mut qmp: Qmp<UnixStream>,
    qga: &Path,
    files: &[String],
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let devices: Vec<_> = files
        .iter()
        .map(|f| f.trim_end_matches(".qcow2").to_owned())
        .collect();
    let prefix = format!("clone-{}", &id.simple().to_string()[..12]);
    let temps = copy_to_temps(
        to,
        &mut qmp,
        qga,
        &devices,
        &prefix,
        What::Top,
        None,
        &progress,
    )
    .await?;
    for ((tmp, _), file) in temps.iter().zip(files) {
        tokio::fs::rename(&tmp.0, to.join(file)).await?;
    }
    Ok(())
}

/// Qué lleva cada copia de `copy_to_temps`.
#[derive(Clone, Copy)]
pub(crate) enum What<'a> {
    /// El disco entero. El temporal se apoya en la base de la VM: quien lo pide lo aplana.
    Full,
    /// Lo que la VM escribió, apoyado en la misma base que su origen.
    Top,
    /// Lo que cambió desde la copia anterior, apoyado en ella; si no se sabe, el disco entero. QEMU
    /// empieza a apuntar lo que cambia desde esta copia, la del fichero dado.
    Chain(&'a BackupChain, &'a str),
    /// Como `Chain`, sin apoyarse en ningún fichero: la réplica anterior está en otro nodo.
    Since(&'a BackupChain, &'a str),
}

/// Copia a temporales de `dir` los discos `devices` de una VM encendida, todos en el mismo
/// instante, y hace que QEMU los suelte pase lo que pase. Devuelve cada temporal con el fichero en
/// el que se apoya (en `Since`, la réplica de la que parte). `prefix` distingue los nodos de QEMU de cada
/// operación. `limit` es el de todos juntos.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn copy_to_temps(
    dir: &Path,
    qmp: &mut Qmp<UnixStream>,
    qga: &Path,
    devices: &[String],
    prefix: &str,
    what: What<'_>,
    limit: Limit,
    progress: &mpsc::Sender<Progress>,
) -> Result<Vec<(Temp, Option<String>)>, StorageError> {
    let qerr = |e: crate::qmp::QmpError| StorageError::Io(std::io::Error::other(e.to_string()));
    release_leftovers(qmp).await.map_err(qerr)?;
    let blocks = blocks(qmp).await.map_err(qerr)?;
    let mut temps = vec![];
    let mut targets = vec![];
    let mut need = 0;
    // Los mapas nuevos van antes que las copias, que ponen un filtro encima de cada disco.
    let (mut marks, mut copies) = (vec![], vec![]);
    let copied = async {
        for device in devices {
            let image = blocks
                .as_array()
                .and_then(|b| b.iter().find(|d| d["device"] == device.as_str()))
                .map(|d| &d["inserted"]["image"])
                .ok_or_else(|| {
                    std::io::Error::other(format!("la VM no tiene el disco {device}"))
                })?;
            let size = image["virtual-size"].as_u64().ok_or_else(|| {
                std::io::Error::other(format!("QEMU no da el tamaño de {device}"))
            })?;
            let tmp = Temp::new(dir, &format!("{prefix}-{device}"));
            prepare(&tmp.0, size).await?;
            let size = size.to_string();
            let mut args: Vec<&std::ffi::OsStr> = vec![
                "create".as_ref(),
                "-q".as_ref(),
                "-f".as_ref(),
                "qcow2".as_ref(),
            ];
            let base = match what {
                What::Full => None,
                What::Top => image["backing-filename"].as_str().map(str::to_owned),
                What::Chain(chain, _) => base_of(&blocks, dir, device, chain),
                What::Since(chain, _) => chain.base.clone().filter(|base| {
                    let known = bitmap(chain, base);
                    bitmaps(&blocks, device).any(|b| b == known)
                }),
            };
            // Un disco entero que después se aplana se copia sin su base, apoyado en ella: QEMU se salta lo
            // que la VM no ha escrito, que con `full` recorre y descuenta del límite como si fueran datos.
            let whole = base.is_none() && matches!(what, What::Full | What::Chain(..));
            let top = whole || matches!(what, What::Top);
            let under = match what {
                What::Since(..) => None,
                _ if whole => ["full-backing-filename", "backing-filename"]
                    .iter()
                    .find_map(|k| image[*k].as_str()),
                _ => base.as_deref(),
            };
            if let Some(under) = under {
                args.extend(
                    ["-F", "qcow2", "-b", under].map(<_ as AsRef<std::ffi::OsStr>>::as_ref),
                );
            }
            // De una copia incremental no se sabe cuánto ocupará: solo se vigila.
            if (top || base.is_none())
                && let Some(src) = image["filename"].as_str()
            {
                need += copied_size(Path::new(src), None, top).await.unwrap_or(0);
            }
            args.extend([tmp.0.as_os_str(), size.as_ref()]);
            qemu_img(&args).await?;
            // Los nombres de nodo de QEMU no pasan de 31 caracteres.
            let target = format!("{prefix}-{device}");
            let node = json!({
                "driver": "qcow2",
                "node-name": target,
                "file": { "driver": lvm::driver(&tmp.0), "filename": tmp.0.to_string_lossy() }
            });
            qmp.execute("blockdev-add", Some(node))
                .await
                .map_err(qerr)?;
            let mut copy = json!({
                "job-id": target,
                "device": device,
                "target": target,
                "sync": if top { "top" } else { "full" },
                "auto-dismiss": false
            });
            if let Some(limit) = limit {
                // shortcut: a partes iguales; repartir lo que deja un disco que acaba antes si se nota.
                copy["speed"] = (limit / devices.len() as u64).max(1).into();
            }
            if let What::Chain(chain, file) | What::Since(chain, file) = what {
                marks.push(json!({ "type": "block-dirty-bitmap-add", "data": {
                    "node": device, "name": bitmap(chain, file)
                }}));
                if let Some(old) = chain.base.as_deref().filter(|_| base.is_some()) {
                    copy["sync"] = "bitmap".into();
                    copy["bitmap"] = bitmap(chain, old).into();
                    // El mapa viejo no se toca hasta que la copia esté publicada.
                    copy["bitmap-mode"] = "never".into();
                }
            }
            copies.push(json!({ "type": "blockdev-backup", "data": copy }));
            targets.push(target);
            temps.push((tmp, base));
        }
        // En un clon, las copias pueden ir a un pool: todas al mismo.
        let place = match temps.first() {
            Some((tmp, _)) if lvm::is_volume(&tmp.0) => tmp.0.as_path(),
            _ => dir,
        };
        ensure_space(place, need).await?;
        marks.append(&mut copies);
        copy_live(place, qmp, qga, marks, &targets, progress).await
    }
    .await;
    for target in &targets {
        release_target(qmp, target).await;
    }
    copied?;
    Ok(temps)
}

/// Lanza `actions` (las copias a los nodos `targets`) en una transacción, para que todas sean del
/// mismo instante (con el invitado congelado, si tiene Guest Agent), y espera a que acaben,
/// informando del avance y cuidando de que no llenen el disco de `dir`.
async fn copy_live(
    dir: &Path,
    qmp: &mut Qmp<UnixStream>,
    qga: &Path,
    actions: Vec<Value>,
    targets: &[String],
    progress: &mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let qerr = |e: crate::qmp::QmpError| StorageError::Io(std::io::Error::other(e.to_string()));
    let start = qmp.execute("transaction", Some(json!({ "actions": actions })));
    let (started, frozen) = crate::qga::with_frozen_fs(qga, start).await;
    started.map_err(qerr)?;
    let how = if frozen {
        "sistemas de ficheros del invitado congelados al fijar el instante de la copia"
    } else {
        "sin Guest Agent que congele el invitado: los discos quedan como tras un corte de luz"
    };
    let _ = progress.send(Progress::Log(how.into())).await;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let jobs = qmp.execute("query-jobs", None).await.map_err(qerr)?;
        match jobs_state(&jobs, targets.iter().map(String::as_str)) {
            JobState::Running(p) => {
                let _ = progress.send(Progress::Percent(p)).await;
                ensure_space(dir, 0).await?;
            }
            JobState::Done => return Ok(()),
            JobState::Failed(e) => return Err(std::io::Error::other(e).into()),
        }
    }
}

/// Prefijos de los destinos que se dan a QEMU: de una copia, una réplica o un clon.
const TARGETS: [&str; 3] = ["nidal-backup-", "nidal-replica-", "clone-"];

/// Hace que QEMU suelte los destinos de una copia que se cortó al reiniciarse Nidal: seguiría escribiendo en
/// un fichero ya borrado, y la copia siguiente fallaría. Con el turno de la VM, no hay ninguna en marcha.
pub(crate) async fn release_leftovers(
    qmp: &mut Qmp<UnixStream>,
) -> Result<(), crate::qmp::QmpError> {
    let args = json!({ "flat": true });
    let nodes = qmp.execute("query-named-block-nodes", Some(args)).await?;
    for node in nodes.as_array().into_iter().flatten() {
        let name = node["node-name"].as_str().unwrap_or_default();
        if TARGETS.iter().any(|t| name.starts_with(t)) {
            tracing::warn!("QEMU suelta {name}, de una copia que se cortó");
            release_target(qmp, name).await;
        }
    }
    Ok(())
}

/// Hace que QEMU suelte el destino `target` de una copia, cancelándola si sigue en marcha (otra de
/// la misma transacción falló). El trabajo se llama igual que el nodo.
async fn release_target(qmp: &mut Qmp<UnixStream>, target: &str) {
    let _ = qmp
        .execute("job-cancel", Some(json!({ "id": target })))
        .await;
    for _ in 0..20 {
        let _ = qmp
            .execute("job-dismiss", Some(json!({ "id": target })))
            .await;
        match qmp
            .execute("blockdev-del", Some(json!({ "node-name": target })))
            .await
        {
            // Aún en uso (la cancelación no ha terminado) o QEMU ocupado con los discos.
            Err(crate::qmp::QmpError::Command { .. } | crate::qmp::QmpError::Timeout(_)) => {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            _ => return,
        }
    }
    tracing::warn!("QEMU no suelta el destino de la copia {target}");
}

#[derive(Debug, PartialEq)]
enum JobState {
    Running(u8),
    Done,
    Failed(String),
}

/// Estado conjunto de los trabajos `ids` de `query-jobs`: falla si falla uno y acaba con el último.
fn jobs_state<'a>(jobs: &Value, ids: impl Iterator<Item = &'a str>) -> JobState {
    let (mut sum, mut total, mut done) = (0, 0, 0);
    for id in ids {
        let job = jobs
            .as_array()
            .and_then(|j| j.iter().find(|j| j["id"] == id))
            .unwrap_or(&Value::Null);
        total += 1;
        match job_state(job) {
            JobState::Running(p) => sum += u32::from(p),
            JobState::Done => {
                sum += 100;
                done += 1;
            }
            failed => return failed,
        }
    }
    if done == total {
        return JobState::Done;
    }
    JobState::Running((sum / total) as u8)
}

/// Estado de un trabajo de `query-jobs` (`Null` = desapareció).
fn job_state(job: &Value) -> JobState {
    if job.is_null() {
        return JobState::Failed("el trabajo de copia desapareció".into());
    }
    if job["status"] == "concluded" {
        return match job["error"].as_str() {
            Some(e) => JobState::Failed(format!("la copia falló: {e}")),
            None => JobState::Done,
        };
    }
    let (cur, total) = (
        job["current-progress"].as_u64().unwrap_or(0),
        job["total-progress"].as_u64().unwrap_or(0),
    );
    let pct = (cur * 100).checked_div(total).unwrap_or(0);
    JobState::Running(pct.min(99) as u8)
}

/// La copia `file` de `dir`, si está y se apoya solo en otras copias de la carpeta: quien pueda escribir en
/// el almacén no debe poder leer los ficheros del nodo.
async fn backup_path(dir: &Path, file: &str) -> Result<PathBuf, StorageError> {
    check_file(file)?;
    let p = dir.join(file);
    if !p.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no existe la copia {file}"),
        )
        .into());
    }
    // Más de las que guarda una tarea: solo para no dar vueltas en una cadena que se muerde la cola.
    const LONGEST: usize = 10_000;
    let mut next = Some(file.to_owned());
    for _ in 0..LONGEST {
        let Some(name) = next else { return Ok(p) };
        next = crate::s3::backing(&dir.join(name)).await?;
    }
    Err(ImageError::BadDisk(format!("{file}: la cadena de copias no acaba")).into())
}

/// Vuelve a los de la copia el disco del sistema y los de datos `data_disks` de una VM apagada
/// (quedan sin disco base ni instantáneas); si falta alguno, no toca nada. Los demás discos solo
/// pierden sus instantáneas, que sin las de los restaurados ya no sirven. Las variables UEFI y el TPM
/// vuelven si la copia los lleva (las anteriores a la v0.26, no); si no, se quedan los de la VM.
pub async fn restore(
    data_dir: &Path,
    store: &Path,
    id: Uuid,
    file: &str,
    data_disks: &[u8],
    limit: Limit,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    check_file(file)?;
    if data_disks.iter().any(|n| !(1..=MAX_DATA_DISKS).contains(n)) {
        return Err(std::io::Error::other("disco de datos fuera de rango").into());
    }
    let slots = [&[0], data_disks].concat();
    let mut sources = vec![];
    for slot in &slots {
        sources.push(backup_path(store, &backup_disk_file(file, *slot)).await?);
    }
    let dir = instance_dir(data_dir, id);
    let mut ready = vec![];
    for (i, (slot, src)) in slots.iter().zip(&sources).enumerate() {
        let disk = format!("disk{slot}.qcow2");
        let tmp = Temp::new(&dir, &disk);
        prepare(&tmp.0, virtual_size(src).await?).await?;
        convert(
            &[
                "-O".as_ref(),
                "qcow2".as_ref(),
                src.as_os_str(),
                tmp.0.as_os_str(),
            ],
            limit,
            part(&progress, i, slots.len()),
        )
        .await?;
        ready.push((tmp, dir.join(disk)));
    }
    for state in VM_STATE_FILES {
        let src = store.join(backup_state_file(file, state));
        if tokio::fs::try_exists(&src).await? {
            let tmp = Temp::new(&dir, state);
            copy_state(&src, &tmp.0).await?;
            ready.push((tmp, dir.join(state)));
        } else if tokio::fs::try_exists(dir.join(state)).await? {
            let log = format!("la copia no lleva {state}: se queda el de la VM");
            let _ = progress.send(Progress::Log(log)).await;
        }
    }
    for slot in vm_disks(data_dir, id) {
        if !slots.contains(&slot) {
            drop_snapshots(&dir.join(format!("disk{slot}.qcow2"))).await?;
        }
    }
    // Seguidos: un corte entre medias dejaría discos de dos momentos.
    for (tmp, disk) in &ready {
        std::fs::rename(&tmp.0, disk)?;
    }
    drop_all_snapshot_state(&dir).await?;
    lvm::tidy(&dir).await;
    Ok(())
}

/// Convierte la copia en la imagen `images/<name>.qcow2` (para crear otra VM con ella).
pub async fn to_image(
    data_dir: &Path,
    store: &Path,
    file: &str,
    name: &str,
    limit: Limit,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let src = backup_path(store, file).await?;
    // El disco de una VM no puede pasar por plantilla de contenedor: esas se montan en el equipo.
    if !is_image_name(name) || name.ends_with(".iso") || is_container_image(name) {
        return Err(ImageError::InvalidName.into());
    }
    let images = data_dir.join("images");
    tokio::fs::create_dir_all(&images).await?;
    let dst = images.join(format!("{name}.qcow2"));
    if dst.exists() {
        return Err(ImageError::AlreadyExists.into());
    }
    let tmp = Temp::new(&images, &format!("{name}.qcow2"));
    convert(
        &[
            "-O".as_ref(),
            "qcow2".as_ref(),
            src.as_os_str(),
            tmp.0.as_os_str(),
        ],
        limit,
        progress,
    )
    .await?;
    publish(&tmp, &dst).await.map(drop)
}

/// Comprueba que los ficheros de la copia están y no han cambiado: la estructura de cada qcow2 y, si
/// la copia lleva sumas (desde la v0.34), la de cada fichero. Dañada, `ImageError::BadDisk`.
pub async fn verify(
    dir: &Path,
    file: &str,
    data_disks: &[u8],
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    check_file(file)?;
    let bad = |e: String| StorageError::from(ImageError::BadDisk(e));
    let disks: Vec<_> = [&[0], data_disks]
        .concat()
        .into_iter()
        .map(|slot| backup_disk_file(file, slot))
        .collect();
    for name in &disks {
        let path = dir.join(name);
        let args = ["check", "-q", "-f", "qcow2"].map(<_ as AsRef<std::ffi::OsStr>>::as_ref);
        match qemu_img(&[&args[..], &[path.as_os_str()]].concat()).await {
            // 3: sobran bloques sin usar, que no es un daño.
            Err(StorageError::QemuImg { status, .. }) if status.code() == Some(3) => {}
            Err(StorageError::QemuImg { status, stderr }) if status.code().is_some() => {
                let why = stderr.lines().next().unwrap_or("estructura dañada");
                return Err(bad(format!("{name}: {why}")));
            }
            r => drop(r?),
        }
    }
    let sums = match tokio::fs::read_to_string(dir.join(backup_state_file(file, SUMS))).await {
        Ok(sums) => sums,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let log = "la copia no lleva sumas (es anterior a la v0.34): solo se ha comprobado la estructura de sus discos";
            let _ = progress.send(Progress::Log(log.into())).await;
            return Ok(());
        }
        Err(e) => return Err(bad(format!("no se leen las sumas de la copia: {e}"))),
    };
    let sums: Vec<_> = sums.lines().filter_map(|l| l.split_once("  ")).collect();
    let state = VM_STATE_FILES.map(|state| backup_state_file(file, state));
    let listed = |name: &String| sums.iter().any(|(_, n)| n == name);
    // Los nombres vienen de un fichero del almacén: solo valen los de esta copia.
    let ours = |name: &str| disks.iter().chain(&state).any(|n| n == name);
    if !disks.iter().all(listed) || !sums.iter().all(|(_, n)| ours(n)) {
        return Err(bad("el fichero de sumas de la copia está dañado".into()));
    }
    for (i, (sum, name)) in sums.iter().enumerate() {
        let got = sha256(&dir.join(name), &part(&progress, i, sums.len()))
            .await
            .map_err(|e| bad(format!("{name}: no se puede leer: {e}")))?;
        if got != *sum {
            return Err(bad(format!("{name}: no es como cuando se hizo la copia")));
        }
    }
    Ok(())
}

/// Todos los ficheros que puede tener una copia.
pub fn files(file: &str) -> Vec<String> {
    let disks = (0..=MAX_DATA_DISKS).map(|slot| backup_disk_file(file, slot));
    let state = VM_STATE_FILES.map(|state| backup_state_file(file, state));
    disks
        .chain(state)
        .chain([backup_state_file(file, SUMS)])
        .collect()
}

/// Borra los ficheros de una copia; si no existen no es un error.
pub async fn delete(dir: &Path, file: &str) -> Result<(), StorageError> {
    check_file(file)?;
    for name in files(file) {
        match tokio::fs::remove_file(dir.join(name)).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_points_come_from_mountinfo() {
        let info = "22 1 8:2 / / rw,relatime shared:1 - ext4 /dev/sda2 rw\n\
            40 22 0:45 / /var/lib/nidal/backup-stores/nas rw shared:30 - nfs4 nas:/srv rw\n\
            41 22 0:46 / /mnt/con\\040espacio rw - nfs4 nas:/x rw\n";
        let d = Path::new("/var/lib/nidal");
        assert!(is_mount_point(info, &store_mount_dir(d, "nas")));
        assert!(!is_mount_point(info, &store_mount_dir(d, "otro")));
        assert!(!is_mount_point(
            info,
            Path::new("/var/lib/nidal/backup-stores")
        ));
        assert!(is_mount_point(info, Path::new("/mnt/con espacio")));
        assert!(is_mount_point(info, Path::new("/")));
        assert_eq!(nfs_source("fd00::5", "/srv"), "[fd00::5]:/srv");
        assert_eq!(nfs_source("nas.lan", "/srv"), "nas.lan:/srv");
    }

    #[tokio::test]
    async fn store_dirs_must_be_local_or_mounted() {
        let d = Path::new("/var/lib/nidal-no-existe");
        assert_eq!(store_dir(d, "local").await.unwrap(), backups_dir(d));
        let e = store_dir(d, "nas").await.unwrap_err().to_string();
        assert!(e.contains("no está montado"), "{e}");
        assert!(store_dir(d, "../x").await.is_err());
    }

    #[test]
    fn reads_backup_job_states() {
        let running = json!({"id": "nidal-backup", "status": "running", "current-progress": 30, "total-progress": 120});
        assert_eq!(job_state(&running), JobState::Running(25));
        assert_eq!(
            job_state(&json!({"status": "created"})),
            JobState::Running(0)
        );
        assert_eq!(job_state(&json!({"status": "concluded"})), JobState::Done);
        assert!(matches!(
            job_state(&json!({"status": "concluded", "error": "No space left"})),
            JobState::Failed(e) if e.contains("No space")
        ));
        assert!(matches!(job_state(&Value::Null), JobState::Failed(_)));
    }

    #[test]
    fn backup_file_names() {
        assert!(is_backup_file("web-20261220-030000-ab12cd.qcow2"));
        for bad in ["../x.qcow2", "x.iso", ".x.qcow2", "a/b.qcow2", "x"] {
            assert!(!is_backup_file(bad), "{bad}");
        }
    }

    /// Con qemu-img real: copia de una VM apagada, restaurar y convertir en imagen.
    #[tokio::test]
    async fn offline_backup_restore_and_image() {
        if std::process::Command::new("qemu-img")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("sin qemu-img: test omitido");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let id = Uuid::new_v4();
        let disk = instance_dir(data, id).join("disk0.qcow2");
        std::fs::create_dir_all(disk.parent().unwrap()).unwrap();
        crate::storage::create_blank_disk(&disk, 1).await.unwrap();
        let (tx, mut rx) = mpsc::channel(64);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        // Otro almacén es solo otra carpeta.
        let store = &data.join("otro-almacen");
        let size = offline(
            data,
            store,
            id,
            "vm-1.qcow2",
            &vm_disks(data, id),
            None,
            tx.clone(),
        )
        .await
        .unwrap();
        assert!(size > 0);
        assert!(matches!(
            offline(
                data,
                store,
                id,
                "vm-1.qcow2",
                &vm_disks(data, id),
                None,
                tx.clone()
            )
            .await,
            Err(StorageError::Image(ImageError::AlreadyExists))
        ));
        std::fs::remove_file(&disk).unwrap();
        restore(data, store, id, "vm-1.qcow2", &[], None, tx.clone())
            .await
            .unwrap();
        assert!(disk.exists());

        // Con discos de datos: un fichero por disco, y restaurar devuelve también el que se quitó.
        let data_disk = |slot: u8| instance_dir(data, id).join(format!("disk{slot}.qcow2"));
        crate::storage::create_blank_disk(&data_disk(2), 1)
            .await
            .unwrap();
        let io = |cmd: &str, disk: &Path| {
            let out = std::process::Command::new("qemu-io")
                .args(["-c", cmd])
                .arg(disk)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        io("write -P 5 0 1M", &data_disk(2));
        // Una copia que se apoya en algo de fuera de su carpeta no se usa.
        std::fs::write(tmp.path().join("secreto"), vec![9; 1 << 20]).unwrap();
        for (n, (fmt, base)) in [("raw", "../secreto"), ("qcow2", "/etc/passwd")]
            .iter()
            .enumerate()
        {
            let name = format!("malo-{n}.qcow2");
            let out = std::process::Command::new("qemu-img")
                .args([
                    "create", "-q", "-u", "-f", "qcow2", "-F", fmt, "-b", base, &name, "1M",
                ])
                .current_dir(store)
                .status()
                .unwrap();
            assert!(out.success());
            let r = restore(data, store, id, &name, &[], None, tx.clone()).await;
            assert!(
                matches!(r, Err(StorageError::Image(ImageError::BadDisk(_)))),
                "{name}: {r:?}"
            );
            std::fs::remove_file(store.join(name)).unwrap();
        }
        // Las variables UEFI y el TPM van en la copia y vuelven con ella; lo que no lleva, se queda.
        let state = |name: &str| instance_dir(data, id).join(name);
        std::fs::write(state("OVMF_VARS.fd"), b"entonces").unwrap();
        std::fs::write(state("tpm.state"), b"claves").unwrap();
        // Si un nombre está cogido, no se publica ninguno.
        std::fs::write(store.join("vm-2.disk2.qcow2"), b"x").unwrap();
        assert!(
            offline(
                data,
                store,
                id,
                "vm-2.qcow2",
                &vm_disks(data, id),
                None,
                tx.clone()
            )
            .await
            .is_err()
        );
        assert!(!store.join("vm-2.qcow2").exists());
        std::fs::remove_file(store.join("vm-2.disk2.qcow2")).unwrap();
        offline(
            data,
            store,
            id,
            "vm-2.qcow2",
            &vm_disks(data, id),
            None,
            tx.clone(),
        )
        .await
        .unwrap();
        let mode = std::fs::metadata(store.join("vm-2.tpm.state")).unwrap();
        // Comprobar: entera pasa; con un byte cambiado, sin un fichero o con otro nombre en las
        // sumas, no. Sin sumas (copias antiguas) solo cuenta la estructura.
        let check = || verify(store, "vm-2.qcow2", &[2], tx.clone());
        let damaged = async |what: &str| {
            let r = check().await;
            assert!(
                matches!(r, Err(StorageError::Image(ImageError::BadDisk(_)))),
                "{what}: {r:?}"
            );
        };
        check().await.unwrap();
        for name in ["vm-2.disk2.qcow2", "vm-2.tpm.state"] {
            let good = std::fs::read(store.join(name)).unwrap();
            let mut wrong = good.clone();
            *wrong.last_mut().unwrap() ^= 1;
            std::fs::write(store.join(name), wrong).unwrap();
            damaged(name).await;
            std::fs::remove_file(store.join(name)).unwrap();
            damaged(name).await;
            std::fs::write(store.join(name), good).unwrap();
        }
        let sums = std::fs::read_to_string(store.join("vm-2.sha256")).unwrap();
        assert_eq!(sums.lines().count(), 4, "{sums}");
        let other = sums.replace("vm-2.tpm.state", "../vm-2.tpm.state");
        std::fs::write(store.join("vm-2.sha256"), other).unwrap();
        damaged("nombre de fuera").await;
        std::fs::remove_file(store.join("vm-2.sha256")).unwrap();
        check().await.unwrap();
        let disk2 = std::fs::read(store.join("vm-2.disk2.qcow2")).unwrap();
        std::fs::write(store.join("vm-2.disk2.qcow2"), &disk2[..1 << 16]).unwrap();
        damaged("solo la cabecera, sin sumas").await;
        std::fs::write(store.join("vm-2.disk2.qcow2"), disk2).unwrap();
        std::fs::write(store.join("vm-2.sha256"), sums).unwrap();
        check().await.unwrap();

        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode.permissions()) & 0o777,
            0o600
        );
        std::fs::write(state("OVMF_VARS.fd"), b"ahora").unwrap();
        std::fs::remove_file(state("tpm.state")).unwrap();
        std::fs::write(state("OVMF_VARS.ms.fd"), b"de la VM").unwrap();
        std::fs::remove_file(data_disk(2)).unwrap();
        // Uno añadido después de la copia se queda, pero sin sus instantáneas.
        crate::storage::create_blank_disk(&data_disk(1), 1)
            .await
            .unwrap();
        io("write -P 6 0 1M", &data_disk(1));
        let snap = nidal_common::SnapshotOp::Create;
        crate::storage::snapshot(data, id, snap, "s").await.unwrap();
        assert!(
            restore(data, store, id, "vm-2.qcow2", &[2, 3], None, tx.clone())
                .await
                .is_err(),
            "falta el fichero del disco 3"
        );
        assert!(!data_disk(2).exists(), "no se tocó nada");
        assert_eq!(std::fs::read(state("OVMF_VARS.fd")).unwrap(), b"ahora");
        restore(data, store, id, "vm-2.qcow2", &[2], None, tx.clone())
            .await
            .unwrap();
        assert!(!io("read -P 5 0 1M", &data_disk(2)).contains("failed"));
        for (name, want) in [
            ("OVMF_VARS.fd", &b"entonces"[..]),
            ("tpm.state", b"claves"),
            ("OVMF_VARS.ms.fd", b"de la VM"),
        ] {
            assert_eq!(std::fs::read(state(name)).unwrap(), want, "{name}");
        }
        assert!(!io("read -P 6 0 1M", &data_disk(1)).contains("failed"));
        assert!(!state("snapshots").exists(), "se fueron con los discos");
        crate::storage::snapshot(data, id, snap, "s").await.unwrap();
        delete(store, "vm-2.qcow2").await.unwrap();
        to_image(data, store, "vm-1.qcow2", "desde-copia", None, tx.clone())
            .await
            .unwrap();
        assert!(data.join("images/desde-copia.qcow2").exists());
        assert!(
            restore(data, store, id, "no-existe.qcow2", &[], None, tx)
                .await
                .is_err()
        );
        delete(store, "vm-1.qcow2").await.unwrap();
        delete(store, "vm-1.qcow2").await.unwrap();
        // Sin temporales olvidados.
        let left: Vec<_> = std::fs::read_dir(store).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
    }
}
