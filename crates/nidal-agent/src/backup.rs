//! Copias de seguridad del disco de cada VM (`backups/<fichero>.qcow2`, comprimidas y sin disco
//! base) y su vuelta: restaurar sobre la VM o convertirlas en imagen.
//!
//! Con la VM encendida, QEMU copia un instante del disco sin pararla (`blockdev-backup`) a un
//! qcow2 temporal, que después se comprime; apagada, basta `qemu-img convert`. El clonado de una VM
//! encendida usa el mismo mecanismo (`clone_disks`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, ensure};
use nidal_common::{ImageError, Progress, is_export, is_hostname, is_image_name, is_server};
use serde_json::{Value, json};
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::qmp::Qmp;
use crate::storage::{StorageError, convert, instance_dir, qemu_img};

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

fn check_store_name(name: &str) -> anyhow::Result<()> {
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
    let dir = store_mount_dir(data_dir, name);
    if is_mounted(&dir).await? {
        return Ok(());
    }
    tokio::fs::create_dir_all(&dir).await?;
    let src = nfs_source(server, export);
    // retry=0 y el límite de tiempo: un NAS caído no deja colgado al reconciliador.
    let mount = Command::new("mount")
        .args(["-t", "nfs", "-o", "nosuid,nodev,noexec,retry=0", &src])
        .arg(&dir)
        .kill_on_drop(true)
        .output();
    let Ok(out) = tokio::time::timeout(Duration::from_secs(30), mount).await else {
        bail!("el servidor NFS de {name} ({src}) no responde");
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

/// Desmonta el almacén y borra su carpeta vacía; si no estaba montado no es un error.
pub async fn unmount_store(data_dir: &Path, name: &str) -> anyhow::Result<()> {
    check_store_name(name)?;
    let dir = store_mount_dir(data_dir, name);
    if is_mounted(&dir).await? {
        let out = Command::new("umount").arg(&dir).output().await?;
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
struct Temp(PathBuf);

impl Temp {
    fn new(dir: &Path, name: &str) -> Self {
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
fn phase(out: &mpsc::Sender<Progress>, from: u8, to: u8) -> mpsc::Sender<Progress> {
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

/// Copia comprimida de `src` (disco de la VM o temporal de la copia en caliente).
async fn compress(
    dir: &Path,
    src: &Path,
    file: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    let tmp = Temp::new(dir, file);
    convert(
        &[
            "-c".as_ref(),
            "-O".as_ref(),
            "qcow2".as_ref(),
            src.as_os_str(),
            tmp.0.as_os_str(),
        ],
        progress,
    )
    .await?;
    publish(&tmp, &dir.join(file)).await
}

/// Copia de una VM apagada en la carpeta del almacén `dir`. Devuelve el tamaño del fichero.
pub async fn offline(
    data_dir: &Path,
    dir: &Path,
    id: Uuid,
    file: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    check_file(file)?;
    tokio::fs::create_dir_all(dir).await?;
    let disk = instance_dir(data_dir, id).join("disk0.qcow2");
    compress(dir, &disk, file, progress).await
}

/// Copia de una VM encendida, sin pararla. `qmp` es su socket QMP y `qga` el de su Guest Agent.
pub async fn live(
    dir: &Path,
    mut qmp: Qmp<UnixStream>,
    qga: &Path,
    file: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    check_file(file)?;
    tokio::fs::create_dir_all(dir).await?;
    let qerr = |e: crate::qmp::QmpError| StorageError::Io(std::io::Error::other(e.to_string()));
    let blocks = qmp.execute("query-block", None).await.map_err(qerr)?;
    let size = blocks
        .as_array()
        .and_then(|b| b.iter().find(|d| d["device"] == "disk0"))
        .and_then(|d| d["inserted"]["image"]["virtual-size"].as_u64())
        .ok_or_else(|| std::io::Error::other("la VM no tiene disco disk0"))?;
    let tmp = Temp::new(dir, &format!("{file}.live"));
    qemu_img(&[
        "create".as_ref(),
        "-q".as_ref(),
        "-f".as_ref(),
        "qcow2".as_ref(),
        tmp.0.as_os_str(),
        size.to_string().as_ref(),
    ])
    .await?;
    let node = json!({
        "driver": "qcow2",
        "node-name": "nidal-backup",
        "file": { "driver": "file", "filename": tmp.0.to_string_lossy() }
    });
    qmp.execute("blockdev-add", Some(node))
        .await
        .map_err(qerr)?;
    let copied = copy_live(
        &mut qmp,
        qga,
        &[("disk0".into(), "nidal-backup".into())],
        "full",
        &phase(&progress, 0, 50),
    )
    .await;
    // Pase lo que pase, QEMU suelta el fichero temporal.
    release_target(&mut qmp, "nidal-backup").await;
    copied?;
    compress(dir, &tmp.0, file, phase(&progress, 50, 100)).await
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
    let qerr = |e: crate::qmp::QmpError| StorageError::Io(std::io::Error::other(e.to_string()));
    let blocks = qmp.execute("query-block", None).await.map_err(qerr)?;
    let mut temps = vec![];
    let mut copies = vec![];
    let copied = async {
        for file in files {
            let device = file.trim_end_matches(".qcow2");
            let image = blocks
                .as_array()
                .and_then(|b| b.iter().find(|d| d["device"] == device))
                .map(|d| &d["inserted"]["image"])
                .ok_or_else(|| {
                    std::io::Error::other(format!("la VM no tiene el disco {device}"))
                })?;
            let size = image["virtual-size"]
                .as_u64()
                .ok_or_else(|| std::io::Error::other(format!("QEMU no da el tamaño de {device}")))?
                .to_string();
            let tmp = Temp::new(to, file);
            let mut args: Vec<&std::ffi::OsStr> = vec![
                "create".as_ref(),
                "-q".as_ref(),
                "-f".as_ref(),
                "qcow2".as_ref(),
            ];
            if let Some(base) = image["backing-filename"].as_str() {
                args.extend(["-F", "qcow2", "-b", base].map(<_ as AsRef<std::ffi::OsStr>>::as_ref));
            }
            args.extend([tmp.0.as_os_str(), size.as_ref()]);
            qemu_img(&args).await?;
            // Los nombres de nodo de QEMU no pasan de 31 caracteres.
            let target = format!("clone-{device}-{}", &id.simple().to_string()[..12]);
            let node = json!({
                "driver": "qcow2",
                "node-name": target,
                "file": { "driver": "file", "filename": tmp.0.to_string_lossy() }
            });
            temps.push(tmp);
            qmp.execute("blockdev-add", Some(node))
                .await
                .map_err(qerr)?;
            copies.push((device.to_owned(), target));
        }
        copy_live(&mut qmp, qga, &copies, "top", &progress).await
    }
    .await;
    for (_, target) in &copies {
        release_target(&mut qmp, target).await;
    }
    copied?;
    for (tmp, file) in temps.iter().zip(files) {
        tokio::fs::rename(&tmp.0, to.join(file)).await?;
    }
    Ok(())
}

/// Copia a la vez cada (disco, nodo de destino) con `blockdev-backup`, en una transacción para que
/// todas sean del mismo instante (con el invitado congelado, si tiene Guest Agent), y espera a que
/// acaben, informando del avance.
async fn copy_live(
    qmp: &mut Qmp<UnixStream>,
    qga: &Path,
    copies: &[(String, String)],
    sync: &str,
    progress: &mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let qerr = |e: crate::qmp::QmpError| StorageError::Io(std::io::Error::other(e.to_string()));
    let actions: Vec<Value> = copies
        .iter()
        .map(|(device, target)| {
            json!({ "type": "blockdev-backup", "data": {
                "job-id": target,
                "device": device,
                "target": target,
                "sync": sync,
                "auto-dismiss": false
            }})
        })
        .collect();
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
        match jobs_state(&jobs, copies.iter().map(|(_, target)| target.as_str())) {
            JobState::Running(p) => {
                let _ = progress.send(Progress::Percent(p)).await;
            }
            JobState::Done => return Ok(()),
            JobState::Failed(e) => return Err(std::io::Error::other(e).into()),
        }
    }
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
            // Aún en uso: la cancelación no ha terminado.
            Err(crate::qmp::QmpError::Command { .. }) => {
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

fn backup_path(dir: &Path, file: &str) -> Result<PathBuf, StorageError> {
    check_file(file)?;
    let p = dir.join(file);
    if !p.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no existe la copia {file}"),
        )
        .into());
    }
    Ok(p)
}

/// Vuelve el disco de una VM apagada al de la copia (queda sin disco base ni instantáneas).
pub async fn restore(
    data_dir: &Path,
    store: &Path,
    id: Uuid,
    file: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let src = backup_path(store, file)?;
    let dir = instance_dir(data_dir, id);
    let tmp = Temp::new(&dir, "disk0.qcow2");
    convert(
        &[
            "-O".as_ref(),
            "qcow2".as_ref(),
            src.as_os_str(),
            tmp.0.as_os_str(),
        ],
        progress,
    )
    .await?;
    tokio::fs::rename(&tmp.0, dir.join("disk0.qcow2")).await?;
    Ok(())
}

/// Convierte la copia en la imagen `images/<name>.qcow2` (para crear otra VM con ella).
pub async fn to_image(
    data_dir: &Path,
    store: &Path,
    file: &str,
    name: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let src = backup_path(store, file)?;
    if !is_image_name(name) || name.ends_with(".iso") {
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
        progress,
    )
    .await?;
    publish(&tmp, &dst).await.map(drop)
}

/// Borra el fichero de una copia; si no existe no es un error.
pub async fn delete(dir: &Path, file: &str) -> Result<(), StorageError> {
    check_file(file)?;
    match tokio::fs::remove_file(dir.join(file)).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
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
        let (tx, _rx) = mpsc::channel(64);
        // Otro almacén es solo otra carpeta.
        let store = &data.join("otro-almacen");
        let size = offline(data, store, id, "vm-1.qcow2", tx.clone())
            .await
            .unwrap();
        assert!(size > 0);
        assert!(matches!(
            offline(data, store, id, "vm-1.qcow2", tx.clone()).await,
            Err(StorageError::Image(ImageError::AlreadyExists))
        ));
        std::fs::remove_file(&disk).unwrap();
        restore(data, store, id, "vm-1.qcow2", tx.clone())
            .await
            .unwrap();
        assert!(disk.exists());
        to_image(data, store, "vm-1.qcow2", "desde-copia", tx.clone())
            .await
            .unwrap();
        assert!(data.join("images/desde-copia.qcow2").exists());
        assert!(
            restore(data, store, id, "no-existe.qcow2", tx)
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
