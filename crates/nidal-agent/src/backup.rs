//! Copias de seguridad del disco de cada VM (`backups/<fichero>.qcow2`, comprimidas y sin disco
//! base) y su vuelta: restaurar sobre la VM o convertirlas en imagen.
//!
//! Con la VM encendida, QEMU copia un instante del disco sin pararla (`blockdev-backup`) a un
//! qcow2 temporal, que después se comprime; apagada, basta `qemu-img convert`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use nidal_common::{ImageError, Progress, is_image_name};
use serde_json::{Value, json};
use tokio::net::UnixStream;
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
    data_dir: &Path,
    src: &Path,
    file: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    let dir = backups_dir(data_dir);
    let tmp = Temp::new(&dir, file);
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

/// Copia de una VM apagada. Devuelve el tamaño del fichero.
pub async fn offline(
    data_dir: &Path,
    id: Uuid,
    file: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    check_file(file)?;
    tokio::fs::create_dir_all(backups_dir(data_dir)).await?;
    let disk = instance_dir(data_dir, id).join("disk0.qcow2");
    compress(data_dir, &disk, file, progress).await
}

/// Copia de una VM encendida, sin pararla. `qmp` es su socket QMP.
pub async fn live(
    data_dir: &Path,
    mut qmp: Qmp<UnixStream>,
    file: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    check_file(file)?;
    let dir = backups_dir(data_dir);
    tokio::fs::create_dir_all(&dir).await?;
    let qerr = |e: crate::qmp::QmpError| StorageError::Io(std::io::Error::other(e.to_string()));
    let blocks = qmp.execute("query-block", None).await.map_err(qerr)?;
    let size = blocks
        .as_array()
        .and_then(|b| b.iter().find(|d| d["device"] == "disk0"))
        .and_then(|d| d["inserted"]["image"]["virtual-size"].as_u64())
        .ok_or_else(|| std::io::Error::other("la VM no tiene disco disk0"))?;
    let tmp = Temp::new(&dir, &format!("{file}.live"));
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
    let copied = copy_live(&mut qmp, &phase(&progress, 0, 50)).await;
    // Pase lo que pase, QEMU suelta el fichero temporal.
    let _ = qmp
        .execute("job-dismiss", Some(json!({ "id": "nidal-backup" })))
        .await;
    let _ = qmp
        .execute("blockdev-del", Some(json!({ "node-name": "nidal-backup" })))
        .await;
    copied?;
    compress(data_dir, &tmp.0, file, phase(&progress, 50, 100)).await
}

/// Lanza `blockdev-backup` y espera a que acabe, informando del avance.
async fn copy_live(
    qmp: &mut Qmp<UnixStream>,
    progress: &mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let qerr = |e: crate::qmp::QmpError| StorageError::Io(std::io::Error::other(e.to_string()));
    let args = json!({
        "job-id": "nidal-backup",
        "device": "disk0",
        "target": "nidal-backup",
        "sync": "full",
        "auto-dismiss": false
    });
    qmp.execute("blockdev-backup", Some(args))
        .await
        .map_err(qerr)?;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let jobs = qmp.execute("query-jobs", None).await.map_err(qerr)?;
        let job = jobs
            .as_array()
            .and_then(|j| j.iter().find(|j| j["id"] == "nidal-backup"))
            .cloned()
            .unwrap_or(Value::Null);
        match job_state(&job) {
            JobState::Running(p) => {
                let _ = progress.send(Progress::Percent(p)).await;
            }
            JobState::Done => return Ok(()),
            JobState::Failed(e) => return Err(std::io::Error::other(e).into()),
        }
    }
}

#[derive(Debug, PartialEq)]
enum JobState {
    Running(u8),
    Done,
    Failed(String),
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

fn backup_path(data_dir: &Path, file: &str) -> Result<PathBuf, StorageError> {
    check_file(file)?;
    let p = backups_dir(data_dir).join(file);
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
    id: Uuid,
    file: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let src = backup_path(data_dir, file)?;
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
    file: &str,
    name: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let src = backup_path(data_dir, file)?;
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
pub async fn delete(data_dir: &Path, file: &str) -> Result<(), StorageError> {
    check_file(file)?;
    match tokio::fs::remove_file(backups_dir(data_dir).join(file)).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let size = offline(data, id, "vm-1.qcow2", tx.clone()).await.unwrap();
        assert!(size > 0);
        assert!(matches!(
            offline(data, id, "vm-1.qcow2", tx.clone()).await,
            Err(StorageError::Image(ImageError::AlreadyExists))
        ));
        std::fs::remove_file(&disk).unwrap();
        restore(data, id, "vm-1.qcow2", tx.clone()).await.unwrap();
        assert!(disk.exists());
        to_image(data, "vm-1.qcow2", "desde-copia", tx.clone())
            .await
            .unwrap();
        assert!(data.join("images/desde-copia.qcow2").exists());
        assert!(restore(data, id, "no-existe.qcow2", tx).await.is_err());
        delete(data, "vm-1.qcow2").await.unwrap();
        delete(data, "vm-1.qcow2").await.unwrap();
        // Sin temporales olvidados.
        let left: Vec<_> = std::fs::read_dir(backups_dir(data)).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
    }
}
