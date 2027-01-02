//! Almacenamiento en directorio: imágenes base, overlays qcow2 y VARS de OVMF.
//!
//! Disposición bajo `data_dir`: `images/<nombre>.qcow2`, `images/<nombre>.iso` e `instances/<uuid>/...`.
//! Los binarios del host se lanzan con argumentos separados, nunca a través de una shell.

use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nidal_common::{
    ImageError, ImageFormat, ImageInfo, Limit, MAX_DATA_DISKS, Pace, Progress, SECURE_VARS,
    SnapshotOp, TPM_STATE, VM_STATE_FILES, is_container_image, is_image_name, is_iso_name,
};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::backup::Temp;
use crate::lvm;
use crate::qmp::Qmp;

pub const OVMF_CODE: &str = "/usr/share/OVMF/OVMF_CODE_4M.fd";
pub const OVMF_VARS: &str = "/usr/share/OVMF/OVMF_VARS_4M.fd";
/// Firmware que exige SMM y variables con las claves de Microsoft y Secure Boot activado.
pub const OVMF_CODE_SECURE: &str = "/usr/share/OVMF/OVMF_CODE_4M.secboot.fd";
const OVMF_VARS_SECURE: &str = "/usr/share/OVMF/OVMF_VARS_4M.ms.fd";

/// En la carpeta de la VM: una subcarpeta por instantánea con sus variables UEFI y su TPM.
pub(crate) const SNAPSHOTS_DIR: &str = "snapshots";

const GIB: u64 = 1 << 30;

/// Lo que las copias dejan siempre libre: un disco lleno para todas las VMs que escriben en él.
const DISK_RESERVE: u64 = GIB;
/// Cada cuánto se mira, durante una copia, que el disco no se esté llenando.
const SPACE_CHECK: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("qemu-img falló ({status}): {stderr}")]
    QemuImg {
        status: std::process::ExitStatus,
        stderr: String,
    },
    #[error(transparent)]
    Image(#[from] ImageError),
    #[error("salida de qemu-img no válida: {0}")]
    Json(#[from] serde_json::Error),
    #[error("el disco pedido ({requested_gb} GB) es menor que la imagen base ({base_bytes} bytes)")]
    DiskTooSmall { requested_gb: u32, base_bytes: u64 },
    #[error("{0}")]
    NoSpace(String),
    #[error("S3: {0}")]
    S3(String),
}

#[derive(Debug, Deserialize)]
struct ImgInfo {
    #[serde(rename = "virtual-size")]
    virtual_size: u64,
    #[serde(rename = "backing-filename")]
    backing: Option<PathBuf>,
    #[serde(default)]
    snapshots: Vec<SnapshotInfo>,
}

#[derive(Debug, Deserialize)]
struct SnapshotInfo {
    name: String,
}

pub(crate) async fn qemu_img(args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, StorageError> {
    let out = Command::new("qemu-img").args(args).output().await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(StorageError::QemuImg {
            status: out.status,
            stderr,
        });
    }
    Ok(out.stdout)
}

async fn img_info(path: &Path) -> Result<ImgInfo, StorageError> {
    let out = qemu_img(&["info".as_ref(), "--output=json".as_ref(), path.as_os_str()]).await?;
    Ok(serde_json::from_slice(&out)?)
}

/// Error si en `dir`, una carpeta o un volumen fino (cuenta su pool), no caben `need` bytes más
/// dejando `DISK_RESERVE`.
pub(crate) async fn ensure_space(dir: &Path, need: u64) -> Result<(), StorageError> {
    let free = if lvm::is_volume(dir) {
        lvm::free(dir).await?
    } else {
        let space = crate::metrics::disk_space(dir).await;
        space
            .map_err(|e| std::io::Error::other(format!("{e:#}")))?
            .1
    };
    if need.saturating_add(DISK_RESERVE) <= free {
        return Ok(());
    }
    let gib = |n: u64| n as f64 / GIB as f64;
    let (dir, free) = (dir.display(), gib(free));
    Err(StorageError::NoSpace(if need == 0 {
        format!("operación cancelada: en {dir} solo quedan {free:.1} GB libres")
    } else {
        format!(
            "no cabe: hacen falta {:.1} GB en {dir} y quedan {free:.1} GB libres (se deja siempre 1 GB)",
            gib(need)
        )
    }))
}

/// Bytes que ocupará `src` convertido a qcow2; con `own`, sin contar su disco base. `None` si no se
/// puede saber.
pub(crate) async fn copied_size(src: &Path, fmt: Option<&OsStr>, own: bool) -> Option<u64> {
    let source = if own {
        let file = serde_json::json!({ "driver": lvm::driver(src), "filename": src.to_str()? });
        let top = serde_json::json!({ "driver": "qcow2", "file": file, "backing": null });
        format!("json:{top}").into()
    } else {
        src.as_os_str().to_owned()
    };
    // -U: el disco puede estar en uso.
    let mut args: Vec<&OsStr> = ["measure", "-U", "--output=json", "-O", "qcow2"]
        .map(OsStr::new)
        .to_vec();
    if let Some(fmt) = fmt {
        args.extend([OsStr::new("-f"), fmt]);
    }
    args.push(&source);
    let v: serde_json::Value = serde_json::from_slice(&qemu_img(&args).await.ok()?).ok()?;
    let required = v["required"].as_u64()?;
    if v["fully-allocated"].as_u64() == Some(required) {
        // Un VHDX no dice qué partes usa y sale como lleno: cuenta lo que ocupa el fichero.
        let used = tokio::fs::metadata(src).await.ok()?.blocks() * 512;
        return Some(used.min(required));
    }
    Some(required)
}

pub(crate) async fn virtual_size(path: &Path) -> Result<u64, StorageError> {
    Ok(img_info(path).await?.virtual_size)
}

/// Lista `images/`: las qcow2 (`<nombre>.qcow2`, tamaño virtual) y las ISO (`<nombre>.iso`,
/// tamaño del fichero). Se ignoran los parciales (empiezan por `.`) y las qcow2 con nombre `.iso`.
pub async fn list_images(data_dir: &Path) -> Result<Vec<ImageInfo>, StorageError> {
    let mut dir = match tokio::fs::read_dir(data_dir.join("images")).await {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut images = vec![];
    while let Some(entry) = dir.next_entry().await? {
        let path = entry.path();
        let Some(file) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if file.starts_with('.') {
            continue;
        }
        let info = if is_iso_name(file) {
            let size_bytes = entry.metadata().await?.len();
            (file.to_owned(), size_bytes, ImageFormat::Iso)
        } else if let Some(name) = file.strip_suffix(".qcow2").filter(|n| !n.ends_with(".iso")) {
            // Una a medio copiar a mano, o rota, no debe dejar al nodo sin las demás.
            let size = match virtual_size(&path).await {
                Ok(size) => size,
                Err(e) => {
                    tracing::warn!("{} no se puede leer y no sale: {e}", path.display());
                    continue;
                }
            };
            let format = if is_container_image(name) {
                ImageFormat::Container
            } else {
                ImageFormat::Qcow2
            };
            (name.to_owned(), size, format)
        } else {
            continue;
        };
        images.push(ImageInfo {
            name: info.0,
            path,
            size_bytes: info.1,
            format: info.2,
        });
    }
    images.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(images)
}

/// Si los discos de la VM van en un pool, crea el volumen de `disk`, un disco suyo aún sin crear;
/// si no, nada: `qemu-img` creará el fichero.
pub(crate) async fn prepare(disk: &Path, size: u64) -> Result<(), StorageError> {
    match lvm::pool_of(disk.parent().unwrap_or(disk)).await? {
        Some(pool) => lvm::create(&pool, disk, size).await,
        None => Ok(()),
    }
}

/// Crea un overlay qcow2 de `size_gb` GiB sobre `base`.
pub async fn create_disk(base: &Path, dst: &Path, size_gb: u32) -> Result<(), StorageError> {
    let base_bytes = virtual_size(base).await?;
    if u64::from(size_gb) * GIB < base_bytes {
        return Err(StorageError::DiskTooSmall {
            requested_gb: size_gb,
            base_bytes,
        });
    }
    prepare(dst, u64::from(size_gb) * GIB).await?;
    let size = format!("{size_gb}G");
    qemu_img(&[
        "create".as_ref(),
        "-f".as_ref(),
        "qcow2".as_ref(),
        "-F".as_ref(),
        "qcow2".as_ref(),
        "-b".as_ref(),
        base.as_os_str(),
        dst.as_os_str(),
        size.as_ref(),
    ])
    .await?;
    Ok(())
}

pub async fn copy_ovmf_vars(dst: &Path) -> Result<(), StorageError> {
    tokio::fs::copy(OVMF_VARS, dst).await?;
    Ok(())
}

/// Crea las variables de Secure Boot de la VM si no las tiene ya.
pub async fn ensure_secure_vars(dir: &Path) -> Result<(), StorageError> {
    let dst = dir.join(SECURE_VARS);
    if tokio::fs::try_exists(&dst).await? {
        return Ok(());
    }
    // Vía un temporal: unas variables a medias dejarían la VM sin arrancar.
    let tmp = dir.join(format!(".{SECURE_VARS}.part-{}", Uuid::new_v4()));
    let r = async {
        tokio::fs::copy(OVMF_VARS_SECURE, &tmp).await?;
        tokio::fs::rename(&tmp, &dst).await
    }
    .await;
    if r.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    Ok(r?)
}

/// Copia un fichero de `VM_STATE_FILES`, que la VM puede estar escribiendo: lo da por bueno cuando
/// dos lecturas seguidas coinciden. Solo lo lee root: el TPM guarda claves.
pub async fn copy_state(src: &Path, dst: &Path) -> Result<(), StorageError> {
    let mut data = tokio::fs::read(src).await?;
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let again = tokio::fs::read(src).await?;
        if again == data {
            let mut new = tokio::fs::OpenOptions::new();
            let mut out = new
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(dst)
                .await?;
            out.write_all(&data).await?;
            return Ok(out.sync_all().await?);
        }
        data = again;
    }
    Err(std::io::Error::other(format!("{} no deja de cambiar", src.display())).into())
}

/// Disco vacío para una VM que arranca desde ISO.
pub async fn create_blank_disk(dst: &Path, size_gb: u32) -> Result<(), StorageError> {
    prepare(dst, u64::from(size_gb) * GIB).await?;
    let size = format!("{size_gb}G");
    qemu_img(&[
        "create".as_ref(),
        "-f".as_ref(),
        "qcow2".as_ref(),
        dst.as_os_str(),
        size.as_ref(),
    ])
    .await?;
    Ok(())
}

/// ¿No se ha escrito nada en él? Vale también con la VM en marcha.
pub(crate) async fn is_blank(disk: &Path) -> Result<bool, StorageError> {
    #[derive(Deserialize)]
    struct Extent {
        data: bool,
    }
    let args = ["map", "-U", "--output=json"].map(OsStr::new);
    let out = qemu_img(&[&args[..], &[disk.as_os_str()]].concat()).await?;
    let extents: Vec<Extent> = serde_json::from_slice(&out)?;
    Ok(extents.iter().all(|e| !e.data))
}

/// Agranda un disco; sin `--shrink`, `qemu-img` rechaza reducirlo.
pub async fn resize_disk(disk: &Path, size_gb: u32) -> Result<(), StorageError> {
    lvm::grow(disk, u64::from(size_gb) * GIB).await?;
    let size = format!("{size_gb}G");
    qemu_img(&["resize".as_ref(), disk.as_os_str(), size.as_ref()]).await?;
    Ok(())
}

/// Extrae el porcentaje de una línea de `qemu-img convert -p`, p. ej. `    (45.00/100%)`.
pub(crate) fn parse_convert_progress(line: &str) -> Option<u8> {
    let inner = line.trim().strip_prefix('(')?.strip_suffix("/100%)")?;
    let v: f32 = inner.parse().ok()?;
    (0.0..=100.0).contains(&v).then_some(v as u8)
}

/// `qemu-img convert -p <args>` (los dos últimos, origen y destino), con el avance en `progress`.
/// A `limit` bytes del disco por segundo. Se niega si el resultado no cabe, y se corta si el disco se va llenando. Cancelar la tarea
/// (soltar el futuro) mata a qemu-img.
pub(crate) async fn convert(
    args: &[&std::ffi::OsStr],
    limit: Limit,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    use std::process::Stdio;
    let [opts @ .., src, dst] = args else {
        return Err(std::io::Error::other("faltan el origen y el destino").into());
    };
    let dst = Path::new(dst);
    let dir = if lvm::is_volume(dst) {
        dst
    } else {
        dst.parent().unwrap_or(Path::new("."))
    };
    let has = |opt: &str| opts.iter().any(|a| *a == opt);
    let fmt = opts.iter().position(|a| *a == "-f").map(|i| opts[i + 1]);
    // Comprimida no se sabe cuánto ocupará: solo se vigila.
    let need = if has("-c") {
        None
    } else {
        copied_size(Path::new(src), fmt, has("-B")).await
    };
    ensure_space(dir, need.unwrap_or(0)).await?;
    let rate = limit.map(|l| format!("-r{l}"));
    let mut child = Command::new("qemu-img")
        .args(["convert", "-p"])
        .args(rate)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("sin stdout"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("sin stderr"))?;
    let errors = tokio::spawn(async move {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s).await;
        s
    });
    // qemu-img separa los avances con `\r`, sin salto de línea.
    let (mut buf, mut chunk) = (String::new(), [0u8; 256]);
    let mut check = tokio::time::interval(SPACE_CHECK);
    loop {
        let n = tokio::select! {
            n = stdout.read(&mut chunk) => n?,
            _ = check.tick() => {
                ensure_space(dir, 0).await?;
                continue;
            }
        };
        if n == 0 {
            break;
        }
        buf.push_str(&String::from_utf8_lossy(&chunk[..n]));
        while let Some(i) = buf.find(['\r', '\n']) {
            if let Some(p) = parse_convert_progress(&buf[..i]) {
                let _ = progress.send(Progress::Percent(p)).await;
            }
            buf.drain(..=i);
        }
    }
    let status = child.wait().await?;
    if !status.success() {
        let stderr = errors.await.unwrap_or_default().trim().to_owned();
        return Err(StorageError::QemuImg { status, stderr });
    }
    // qemu-img no lo hace, y quien llama puede borrar después el origen.
    sync(dst).await
}

/// Espera a que un fichero, una carpeta (sus entradas) o un volumen esté de verdad en el disco.
pub(crate) async fn sync(path: &Path) -> Result<(), StorageError> {
    Ok(tokio::fs::File::open(path).await?.sync_all().await?)
}

/// ¿Se apoya este disco en el de una plantilla (`../<plantilla>/diskN.qcow2`)?
async fn is_linked(path: &Path) -> Result<bool, StorageError> {
    let backing = img_info(path).await?.backing;
    Ok(backing.is_some_and(|b| b.starts_with("..")))
}

/// Copia el disco `src` en `dst` sin disco base ni instantáneas.
async fn flatten(src: &Path, dst: &Path, limit: Limit) -> Result<(), StorageError> {
    // Sin receptor: los avances se descartan sin esperar.
    let (tx, _) = mpsc::channel(1);
    let args = [
        "-O".as_ref(),
        "qcow2".as_ref(),
        src.as_os_str(),
        dst.as_os_str(),
    ];
    convert(&args, limit, tx).await
}

/// Abre `instances/<id>/<file>` para copiarlo a otro nodo. `disk0.qcow2`, los discos apoyados en
/// una plantilla y los que están en un volumen se aplanan antes en un temporal que se borra en cuanto está abierto (el descriptor sigue valiendo). El llamador
/// valida `file` y comprueba que la unidad está inactiva.
/// shortcut: aplanar no informa de su avance; si un disco grande tarda, pasarle el `progress`.
pub async fn open_vm_file(
    data_dir: &Path,
    id: Uuid,
    file: &str,
) -> Result<(u64, tokio::fs::File), StorageError> {
    let dir = instance_dir(data_dir, id);
    let path = dir.join(file);
    if file == TPM_STATE {
        // Si la VM aún no ha arrancado no existe: viaja vacío y swtpm lo inicializa.
        let mut new = tokio::fs::OpenOptions::new();
        new.append(true).create(true).open(&path).await?;
    }
    if file == SECURE_VARS {
        ensure_secure_vars(&dir).await?;
    }
    let flat = file == "disk0.qcow2"
        || lvm::is_volume(&path)
        || file.ends_with(".qcow2") && is_linked(&path).await?;
    let f = if flat {
        let tmp = dir.join(format!(".{file}.part-{}", Uuid::new_v4()));
        let flat = flatten(&path, &tmp, None).await;
        let f = tokio::fs::File::open(&tmp).await;
        let _ = tokio::fs::remove_file(&tmp).await;
        flat?;
        f?
    } else {
        tokio::fs::File::open(path).await?
    };
    Ok((f.metadata().await?.len(), f))
}

/// Sustituye `instances/<id>/<file>` por `data` (vía un temporal). La VM tiene que existir.
pub async fn write_vm_file(
    data_dir: &Path,
    id: Uuid,
    file: &str,
    data: Box<dyn AsyncRead + Send + Unpin>,
    max_bytes: u64,
) -> Result<u64, StorageError> {
    let dir = instance_dir(data_dir, id);
    if !tokio::fs::try_exists(&dir).await? {
        return Err(std::io::Error::other("la VM no existe en este nodo").into());
    }
    write_file(&dir, file, data, max_bytes).await
}

/// Sustituye `dir/<file>` por `data`, vía un temporal.
pub(crate) async fn write_file(
    dir: &Path,
    file: &str,
    data: Box<dyn AsyncRead + Send + Unpin>,
    max_bytes: u64,
) -> Result<u64, StorageError> {
    // El control pasa en `max_bytes` lo que ocupa el fichero.
    ensure_space(dir, max_bytes).await?;
    let tmp = dir.join(format!(".{file}.part-{}", Uuid::new_v4()));
    let r = async {
        let mut out = tokio::fs::File::create(&tmp).await?;
        let n = tokio::io::copy(&mut data.take(max_bytes + 1), &mut out).await?;
        if n > max_bytes {
            return Err(ImageError::TooLarge.into());
        }
        out.sync_all().await?;
        tokio::fs::rename(&tmp, dir.join(file)).await?;
        // El control borrará el del otro nodo.
        sync(dir).await?;
        Ok(n)
    }
    .await;
    if r.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    r
}

/// Junto a los discos de un contenedor. Los de la v0.65 lo ganan al encenderse.
pub(crate) const IS_CONTAINER: &str = "contenedor";

async fn is_container_dir(dir: &Path) -> Result<bool, StorageError> {
    if tokio::fs::try_exists(dir.join(IS_CONTAINER)).await? {
        return Ok(true);
    }
    let base = img_info(&dir.join("disk0.qcow2")).await?.backing;
    let base = base.as_deref().and_then(Path::file_stem);
    Ok(base.is_some_and(|n| is_container_image(&n.to_string_lossy())))
}

/// Guarda el disco de una VM parada como imagen qcow2 plana (`images/<name>.qcow2`).
/// El llamador comprueba que la unidad está inactiva.
pub async fn clone_disk(
    data_dir: &Path,
    id: Uuid,
    name: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    // El disco de una VM no puede pasar por plantilla de contenedor: esas se montan en el equipo.
    let container = is_container_dir(&instance_dir(data_dir, id)).await?;
    if !is_image_name(name) || name.ends_with(".iso") || is_container_image(name) != container {
        return Err(ImageError::InvalidName.into());
    }
    let dst = data_dir.join("images").join(format!("{name}.qcow2"));
    if tokio::fs::try_exists(&dst).await? {
        return Err(ImageError::AlreadyExists.into());
    }
    tokio::fs::create_dir_all(data_dir.join("images")).await?;
    let part = Partial::new(data_dir, &format!("{name}.qcow2"));
    let src = instance_dir(data_dir, id).join("disk0.qcow2");
    convert(
        &[
            "-O".as_ref(),
            "qcow2".as_ref(),
            src.as_os_str(),
            part.0.as_os_str(),
        ],
        None,
        progress,
    )
    .await?;
    match tokio::fs::hard_link(&part.0, &dst).await {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(ImageError::AlreadyExists.into())
        }
        r => Ok(r?),
    }
}

/// Discos de la VM: el del sistema (0) y los de datos que tenga.
pub fn vm_disks(data_dir: &Path, id: Uuid) -> Vec<u8> {
    let dir = instance_dir(data_dir, id);
    (0..=MAX_DATA_DISKS)
        // Sin seguir el enlace: un volumen inactivo es un error, no un disco que falta.
        .filter(|slot| {
            *slot == 0
                || dir
                    .join(format!("disk{slot}.qcow2"))
                    .symlink_metadata()
                    .is_ok()
        })
        .collect()
}

async fn snapshot_names(disk: &Path) -> Result<Vec<String>, StorageError> {
    let info = img_info(disk).await?;
    Ok(info.snapshots.into_iter().map(|s| s.name).collect())
}

async fn img_snapshot(disk: &Path, flag: &str, name: &str) -> Result<(), StorageError> {
    qemu_img(&[
        "snapshot".as_ref(),
        flag.as_ref(),
        name.as_ref(),
        disk.as_os_str(),
    ])
    .await?;
    Ok(())
}

/// Antes de una instantánea: el disco podrá reescribirse entero sin perder lo que ella guarda. Solo
/// hace falta en un volumen; un fichero crece solo.
pub(crate) async fn room_for_snapshot(disk: &Path) -> Result<(), StorageError> {
    if !lvm::is_volume(disk) {
        return Ok(());
    }
    // -U: la VM puede tenerlo abierto.
    let args = ["info", "-U", "--output=json"].map(OsStr::new);
    let info = qemu_img(&[&args[..], &[disk.as_os_str()]].concat()).await?;
    let info: ImgInfo = serde_json::from_slice(&info)?;
    lvm::grow(disk, info.virtual_size).await
}

/// Borra todas las instantáneas de un disco de una VM apagada.
pub(crate) async fn drop_snapshots(disk: &Path) -> Result<(), StorageError> {
    for name in snapshot_names(disk).await? {
        img_snapshot(disk, "-d", &name).await?;
    }
    Ok(())
}

/// Variables UEFI, TPM y RAM de la instantánea `name`, en la carpeta `vm` de la VM.
pub(crate) fn snapshot_state_dir(vm: &Path, name: &str) -> PathBuf {
    vm.join(SNAPSHOTS_DIR).join(name)
}

/// Guarda las variables UEFI y el TPM que tenga la VM para la instantánea `name`, sustituyendo los
/// restos de otra que no llegó a hacerse.
pub(crate) async fn save_snapshot_state(vm: &Path, name: &str) -> Result<(), StorageError> {
    drop_snapshot_state(vm, name).await?;
    let to = snapshot_state_dir(vm, name);
    let r = async {
        tokio::fs::create_dir_all(&to).await?;
        for state in VM_STATE_FILES {
            let src = vm.join(state);
            if tokio::fs::try_exists(&src).await? {
                copy_state(&src, &to.join(state)).await?;
            }
        }
        Ok(())
    }
    .await;
    if r.is_err() {
        let _ = drop_snapshot_state(vm, name).await;
    }
    r
}

pub(crate) async fn drop_snapshot_state(vm: &Path, name: &str) -> Result<(), StorageError> {
    ignore_missing(tokio::fs::remove_dir_all(snapshot_state_dir(vm, name)).await)
}

/// Borra el estado de todas las instantáneas de la VM.
pub(crate) async fn drop_all_snapshot_state(vm: &Path) -> Result<(), StorageError> {
    ignore_missing(tokio::fs::remove_dir_all(vm.join(SNAPSHOTS_DIR)).await)
}

/// Instantánea interna de todos los discos con la VM apagada (`qemu-img snapshot -c/-a/-d`), junto
/// con las variables UEFI y el TPM. Volver y borrar actúan sobre los discos que la tienen; volver
/// exige que la tenga el del sistema, y deja como esté el estado que ella no lleve.
pub async fn snapshot(
    data_dir: &Path,
    id: Uuid,
    op: SnapshotOp,
    name: &str,
) -> Result<(), StorageError> {
    let dir = instance_dir(data_dir, id);
    let mut with = vec![];
    let mut without = vec![];
    for slot in vm_disks(data_dir, id) {
        let disk = dir.join(format!("disk{slot}.qcow2"));
        if snapshot_names(&disk).await?.iter().any(|n| n == name) {
            with.push((slot, disk));
        } else {
            without.push((slot, disk));
        }
    }
    // Preparado antes de tocar los discos: sin sitio, la VM sigue como estaba.
    let mut state_back = vec![];
    let flag = match op {
        SnapshotOp::Create => {
            // qemu-img admite dos con el mismo nombre, y volver usaría la vieja.
            if let Some((slot, _)) = with.first() {
                return Err(std::io::Error::other(format!(
                    "el disco {slot} ya tiene una instantánea {name}"
                ))
                .into());
            }
            for (_, disk) in &without {
                room_for_snapshot(disk).await?;
            }
            save_snapshot_state(&dir, name).await?;
            for (i, (_, disk)) in without.iter().enumerate() {
                if let Err(e) = img_snapshot(disk, "-c", name).await {
                    let _ = drop_snapshot_state(&dir, name).await;
                    for (_, done) in &without[..i] {
                        let _ = img_snapshot(done, "-d", name).await;
                    }
                    return Err(e);
                }
            }
            return Ok(());
        }
        SnapshotOp::Revert => {
            if with.first().is_none_or(|(slot, _)| *slot != 0) {
                return Err(std::io::Error::other(format!(
                    "el disco del sistema no tiene la instantánea {name}"
                ))
                .into());
            }
            for state in VM_STATE_FILES {
                let src = snapshot_state_dir(&dir, name).join(state);
                if tokio::fs::try_exists(&src).await? {
                    let tmp = Temp::new(&dir, state);
                    copy_state(&src, &tmp.0).await?;
                    state_back.push((tmp, dir.join(state)));
                }
            }
            "-a"
        }
        SnapshotOp::Delete => "-d",
    };
    for (_, disk) in &with {
        img_snapshot(disk, flag, name).await?;
    }
    for (tmp, dst) in &state_back {
        tokio::fs::rename(&tmp.0, dst).await?;
    }
    if op == SnapshotOp::Delete {
        drop_snapshot_state(&dir, name).await?;
    }
    Ok(())
}

pub fn instance_dir(data_dir: &Path, id: Uuid) -> PathBuf {
    data_dir.join("instances").join(id.to_string())
}

/// Con discos en un almacén compartido montado en `shared`, `instances/<id>` es un enlace a
/// `<shared>/vms/<id>` (docs/fase8-plan.md, D2): el resto del agente no distingue.
pub async fn link_instance_dir(
    data_dir: &Path,
    id: Uuid,
    shared: &Path,
) -> Result<(), StorageError> {
    let target = shared.join("vms").join(id.to_string());
    tokio::fs::create_dir_all(&target).await?;
    tokio::fs::create_dir_all(data_dir.join("instances")).await?;
    tokio::fs::symlink(&target, instance_dir(data_dir, id)).await?;
    Ok(())
}

/// Borra `instances/<id>` y, si es un enlace a un almacén compartido, también su destino; si no
/// existe no es un error.
pub async fn remove_instance_dir(data_dir: &Path, id: Uuid) -> Result<(), StorageError> {
    let dir = instance_dir(data_dir, id);
    if let Ok(target) = tokio::fs::read_link(&dir).await {
        ignore_missing(tokio::fs::remove_dir_all(target).await)?;
        return ignore_missing(tokio::fs::remove_file(&dir).await);
    }
    // Antes que la carpeta: su marca dice que hay volúmenes que borrar.
    lvm::remove(&dir, true).await?;
    ignore_missing(tokio::fs::remove_dir_all(dir).await)
}

/// Quita el enlace `instances/<id>` sin tocar los discos del almacén; si no existe no es un
/// error. Se niega con un directorio local: sus discos solo viven en este nodo.
pub async fn unlink_instance_dir(data_dir: &Path, id: Uuid) -> Result<(), StorageError> {
    let dir = instance_dir(data_dir, id);
    match tokio::fs::symlink_metadata(&dir).await {
        Ok(m) if !m.file_type().is_symlink() => Err(std::io::Error::other(format!(
            "{} no es un enlace a un almacén compartido",
            dir.display()
        ))
        .into()),
        _ => ignore_missing(tokio::fs::remove_file(&dir).await),
    }
}

/// Pasa el disco `from` de una VM a `to`, en la carpeta de otra del mismo almacén, sin copiarlo.
pub async fn give_disk(from: &Path, to: &Path) -> Result<(), StorageError> {
    // `rename` borraría el que hubiera. Sin seguir el enlace: un volumen inactivo también cuenta.
    if tokio::fs::symlink_metadata(to).await.is_ok() {
        return Err(std::io::Error::other(format!("{} ya existe", to.display())).into());
    }
    if tokio::fs::symlink_metadata(from).await?.is_symlink() {
        lvm::give(from, to).await?;
    } else {
        tokio::fs::rename(from, to).await?;
    }
    for dir in [to.parent(), from.parent()].into_iter().flatten() {
        sync(dir).await?;
    }
    Ok(())
}

/// Mueve los ficheros de una VM apagada a `shared/vms/<id>` (un almacén compartido montado) o,
/// con `None`, a la carpeta local del nodo. Copia primero a un temporal y solo al final cambia el
/// enlace y borra el origen: si la copia falla, la VM sigue intacta donde estaba. Los discos apoyados
/// en una plantilla llegan aplanados: fuera de su almacén no la encontrarían.
pub async fn move_instance_dir(
    data_dir: &Path,
    id: Uuid,
    shared: Option<&Path>,
    limit: Limit,
) -> Result<(), StorageError> {
    let dir = instance_dir(data_dir, id);
    let link = tokio::fs::read_link(&dir).await.ok();
    let src = link.clone().unwrap_or_else(|| dir.clone());
    let (tmp, dst) = match shared {
        Some(shared) => {
            let vms = shared.join("vms");
            (vms.join(format!(".{id}.partial")), vms.join(id.to_string()))
        }
        None => (
            data_dir.join("instances").join(format!(".{id}.partial")),
            dir.clone(),
        ),
    };
    // Un movimiento que acabó sin que el control se enterara: así lo apunta al repetirlo.
    if link.is_none() && shared.is_none() || link.as_deref() == Some(dst.as_path()) {
        return Ok(());
    }
    if shared.is_some() && tokio::fs::try_exists(&dst).await? {
        return Err(std::io::Error::other(format!("{} ya existe", dst.display())).into());
    }
    ignore_missing(tokio::fs::remove_dir_all(&tmp).await)?;
    let parent = tmp.parent().unwrap_or(data_dir);
    tokio::fs::create_dir_all(parent).await?;
    let du = Command::new("du").args(["-s", "-B1"]).arg(&src).output();
    let du = du.await?.stdout;
    let used = String::from_utf8_lossy(&du);
    let used = used.split_whitespace().next().and_then(|n| n.parse().ok());
    ensure_space(parent, used.unwrap_or(0)).await?;
    if let Err(e) = copy_dir(&src, &tmp, limit).await {
        ignore_missing(tokio::fs::remove_dir_all(&tmp).await)?;
        return Err(e);
    }
    let old = data_dir.join("instances").join(format!(".{id}.old"));
    let ready = async {
        flatten_linked(&src, &tmp, limit).await?;
        sync_tree(&tmp).await?;
        // La VM está en su sitio: es un resto de otra vez que no se pudo borrar.
        ignore_missing(tokio::fs::remove_dir_all(&old).await)?;
        // Lo que puede fallar por la red, antes de tocar el origen.
        if dst != dir {
            tokio::fs::rename(&tmp, &dst).await?;
        }
        Ok(())
    }
    .await;
    if let Err(e) = ready {
        ignore_missing(tokio::fs::remove_dir_all(&tmp).await)?;
        return Err(e);
    }
    // El origen (la carpeta o su enlace) se aparta antes de poner el destino en su sitio, y vuelve si
    // eso falla.
    let swapped = async {
        tokio::fs::rename(&dir, &old).await?;
        let placed = if dst == dir {
            tokio::fs::rename(&tmp, &dir).await
        } else {
            tokio::fs::symlink(&dst, &dir).await
        };
        if placed.is_err() {
            tokio::fs::rename(&old, &dir).await?;
        }
        placed
    }
    .await;
    if let Err(e) = swapped {
        let copy = if dst == dir { &tmp } else { &dst };
        ignore_missing(tokio::fs::remove_dir_all(copy).await)?;
        return Err(e.into());
    }
    sync(&data_dir.join("instances")).await?;
    // Los discos ya están en su sitio: un resto del origen no es un fallo. De un enlace, `old` es solo
    // el enlace.
    for left in link.as_ref().into_iter().chain([&old]) {
        if let Err(e) = ignore_missing(tokio::fs::remove_dir_all(left).await) {
            tracing::warn!("queda {} sin borrar: {e}", left.display());
        }
    }
    Ok(())
}

/// Copia la carpeta `src`, con todo lo que tiene, en `dst`, que no existe. No conserva el dueño: un NFS
/// con root_squash no deja cambiarlo.
async fn copy_dir(src: &Path, dst: &Path, limit: Limit) -> Result<(), StorageError> {
    if limit.is_some() {
        return Ok(copy_paced(src, dst, &mut Pace::new(limit)).await?);
    }
    let out = Command::new("cp")
        .args(["-r", "--sparse=always", "--preserve=mode,timestamps"])
        .args([src, dst])
        .output()
        .await?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(std::io::Error::other(format!("cp falló: {}", why.trim())).into());
    }
    Ok(())
}

/// Lo mismo que ese `cp`, que no sabe ir despacio.
async fn copy_paced(src: &Path, dst: &Path, pace: &mut Pace) -> std::io::Result<()> {
    let meta = tokio::fs::symlink_metadata(src).await?;
    if meta.is_dir() {
        tokio::fs::create_dir(dst).await?;
        let mut dir = tokio::fs::read_dir(src).await?;
        while let Some(entry) = dir.next_entry().await? {
            Box::pin(copy_paced(
                &entry.path(),
                &dst.join(entry.file_name()),
                pace,
            ))
            .await?;
        }
        return tokio::fs::set_permissions(dst, meta.permissions()).await;
    }
    if !meta.is_file() {
        let why = format!("{} no es un fichero", src.display());
        return Err(std::io::Error::other(why));
    }
    let mut from = tokio::fs::File::open(src).await?;
    let mut new = tokio::fs::OpenOptions::new();
    let mut to = new
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dst)
        .await?;
    // Un bloque de ceros se deja como hueco: el tamaño de un clúster de qcow2.
    let (mut buf, mut len) = (vec![0; 64 << 10], 0);
    loop {
        let n = from.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        len += n as u64;
        if buf[..n].iter().all(|b| *b == 0) {
            to.seek(std::io::SeekFrom::Current(n as i64)).await?;
        } else {
            to.write_all(&buf[..n]).await?;
            pace.spend(n).await;
        }
    }
    to.flush().await?;
    to.set_len(len).await?;
    let to = to.into_std().await;
    to.set_permissions(meta.permissions())?;
    to.set_times(std::fs::FileTimes::new().set_modified(meta.modified()?))
}

/// Espera a que esté en el disco todo lo escrito en el sistema de ficheros de `dir`.
async fn sync_tree(dir: &Path) -> Result<(), StorageError> {
    let out = Command::new("sync").arg("-f").arg(dir).output().await?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(std::io::Error::other(format!("sync falló: {}", why.trim())).into());
    }
    Ok(())
}

/// Hasta dónde llegan los datos de un qcow2 guardado en un volumen, que es mayor.
async fn image_end(disk: &Path) -> Result<u64, StorageError> {
    // Sin mirar cómo termina: también falla si solo sobran bloques, que no es un daño.
    let out = Command::new("qemu-img")
        .args(["check", "--output=json", "-f", "qcow2"])
        .arg(disk)
        .output()
        .await?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    v["image-end-offset"].as_u64().ok_or_else(|| {
        let why = String::from_utf8_lossy(&out.stderr);
        std::io::Error::other(format!("{}: {}", disk.display(), why.trim())).into()
    })
}

/// Pasa los discos de una VM apagada, con los ficheros en la carpeta local del nodo, a volúmenes de
/// `pool` o, con `None`, de vuelta a ficheros. Cada qcow2 se copia tal cual, con sus instantáneas;
/// los apoyados en una plantilla, aplanados. Hasta tener todas las copias la VM sigue intacta.
pub async fn move_to_pool(
    data_dir: &Path,
    id: Uuid,
    pool: Option<&str>,
    limit: Limit,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let dir = instance_dir(data_dir, id);
    if lvm::pool_of(&dir).await?.as_deref() == pool {
        return Ok(());
    }
    let r = async {
        let mut ready = vec![];
        for slot in vm_disks(data_dir, id) {
            let file = format!("disk{slot}.qcow2");
            let (src, tmp) = (dir.join(&file), Temp::new(&dir, &file));
            let linked = is_linked(&src).await?;
            let size = virtual_size(&src).await?;
            let volume = lvm::is_volume(&src);
            let end = if volume {
                image_end(&src).await?
            } else {
                tokio::fs::metadata(&src).await?.len()
            };
            if let Some(pool) = pool {
                // Lo ya escrito puede ser de instantáneas: aparte queda sitio para el disco entero.
                lvm::create(pool, &tmp.0, size + if linked { 0 } else { end }).await?;
            }
            let place = if pool.is_some() { &tmp.0 } else { &dir };
            ensure_space(place, end).await?;
            if linked {
                flatten(&src, &tmp.0, limit).await?;
            } else {
                let file = serde_json::json!({ "driver": lvm::driver(&src), "filename": src });
                let mut raw = serde_json::json!({ "driver": "raw", "file": file });
                if volume {
                    raw["size"] = end.into();
                }
                let raw = format!("json:{raw}");
                let mut args: Vec<&OsStr> = vec!["-O".as_ref(), "raw".as_ref()];
                if pool.is_some() {
                    args.push("-n".as_ref());
                }
                args.extend([raw.as_ref(), tmp.0.as_os_str()]);
                convert(&args, limit, progress.clone()).await?;
            }
            ready.push((tmp, src));
        }
        for (tmp, disk) in &ready {
            tokio::fs::rename(&tmp.0, disk).await?;
        }
        lvm::set_pool(&dir, pool).await
    }
    .await;
    lvm::tidy(&dir).await;
    r
}

/// Sustituye en `dst`, copia de la carpeta de VM `src`, los discos enlazados por su versión plana.
async fn flatten_linked(src: &Path, dst: &Path, limit: Limit) -> Result<(), StorageError> {
    let mut dir = tokio::fs::read_dir(src).await?;
    while let Some(entry) = dir.next_entry().await? {
        let (name, path) = (entry.file_name(), entry.path());
        let disk = name
            .to_str()
            .is_some_and(|f| nidal_common::is_vm_file(f) && f.ends_with(".qcow2"));
        if disk && is_linked(&path).await? {
            flatten(&path, &dst.join(name), limit).await?;
        }
    }
    Ok(())
}

/// Copia los ficheros de la VM `src` a la carpeta, ya creada, de la VM `id`. Un disco apoyado en
/// una imagen base sigue apoyado en ella: solo se copia lo que la VM escribió. Con `linked`, los
/// discos nacen vacíos y apoyados en los de `src` (docs/fase13-plan.md, D2). Con `src` encendida,
/// `live` son sus sockets QMP y del Guest Agent, y es QEMU quien copia los discos
/// (docs/fase16-plan.md).
pub async fn clone_vm_files(
    data_dir: &Path,
    src: Uuid,
    id: Uuid,
    linked: bool,
    live: Option<(Qmp<UnixStream>, &Path)>,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let (from, to) = (instance_dir(data_dir, src), instance_dir(data_dir, id));
    let mut live_disks = vec![];
    let mut dir = tokio::fs::read_dir(&from).await?;
    while let Some(entry) = dir.next_entry().await? {
        let name = entry.file_name();
        let Some(file) = name.to_str().filter(|f| nidal_common::is_vm_file(f)) else {
            continue;
        };
        let _ = progress
            .send(Progress::Log(format!("copiando {file}")))
            .await;
        if live.is_some() && file.ends_with(".qcow2") {
            live_disks.push(file.to_owned());
            continue;
        }
        let path = entry.path();
        let tmp = to.join(format!(".{file}.part-{}", Uuid::new_v4()));
        let copied = async {
            if !file.ends_with(".qcow2") {
                return copy_state(&path, &tmp).await;
            }
            if linked {
                prepare(&tmp, virtual_size(&path).await?).await?;
                let base = format!("../{src}/{file}");
                qemu_img(&[
                    "create".as_ref(),
                    "-f".as_ref(),
                    "qcow2".as_ref(),
                    "-F".as_ref(),
                    "qcow2".as_ref(),
                    "-b".as_ref(),
                    base.as_ref(),
                    tmp.as_os_str(),
                ])
                .await?;
                return Ok(());
            }
            let info = img_info(&path).await?;
            prepare(&tmp, info.virtual_size).await?;
            let backing = info.backing;
            let mut args: Vec<&std::ffi::OsStr> = vec!["-O".as_ref(), "qcow2".as_ref()];
            if let Some(b) = &backing {
                args.extend([
                    "-B".as_ref(),
                    b.as_os_str(),
                    "-F".as_ref(),
                    "qcow2".as_ref(),
                ]);
            }
            args.extend([path.as_os_str(), tmp.as_os_str()]);
            convert(&args, None, progress.clone()).await
        }
        .await;
        if let Err(e) = copied {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        tokio::fs::rename(&tmp, to.join(file)).await?;
    }
    if let Some((qmp, qga)) = live {
        crate::backup::clone_disks(&to, id, qmp, qga, &live_disks, progress).await?;
    }
    // Los discos con los que se creó la VM.
    lvm::tidy(&to).await;
    Ok(())
}

pub(crate) fn ignore_missing(r: std::io::Result<()>) -> Result<(), StorageError> {
    match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Fichero temporal de `images/` que se borra al soltarlo (error, cancelación o éxito tras el
/// `hard_link`). Los parciales empiezan por `.` y contienen `.part-`.
pub(crate) struct Partial(pub PathBuf);

impl Partial {
    pub fn new(data_dir: &Path, name: &str) -> Self {
        Partial(
            data_dir
                .join("images")
                .join(format!(".{name}.part-{}", Uuid::new_v4())),
        )
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Firmas de la zona de descriptores de volumen (sector 16): ISO 9660 o UDF.
pub(crate) fn check_iso_signature(path: &Path) -> Result<(), StorageError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let mut sig = [0u8; 5];
    let ok = f.seek(SeekFrom::Start(0x8001)).is_ok() && f.read_exact(&mut sig).is_ok();
    if ok && [b"CD001", b"BEA01", b"NSR02", b"NSR03"].contains(&&sig) {
        Ok(())
    } else {
        Err(ImageError::NotAnIso.into())
    }
}

/// Publica el parcial como `images/<name>` sin pisar nada: `hard_link` falla si ya existe.
pub(crate) async fn publish(
    data_dir: &Path,
    part: &Partial,
    name: &str,
) -> Result<(), StorageError> {
    let p = part.0.clone();
    tokio::task::spawn_blocking(move || check_iso_signature(&p))
        .await
        .map_err(std::io::Error::other)??;
    match tokio::fs::hard_link(&part.0, data_dir.join("images").join(name)).await {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(ImageError::AlreadyExists.into())
        }
        r => Ok(r?),
    }
}

/// Guarda una ISO: valida el nombre (el agente corre como root), limita el tamaño, comprueba la
/// firma y la publica de forma atómica. Devuelve los bytes escritos.
pub async fn store_iso<R: AsyncRead + Unpin>(
    data_dir: &Path,
    name: &str,
    reader: R,
    max: u64,
) -> Result<u64, StorageError> {
    if !is_iso_name(name) {
        return Err(ImageError::InvalidName.into());
    }
    let images = data_dir.join("images");
    tokio::fs::create_dir_all(&images).await?;
    if tokio::fs::try_exists(images.join(name)).await? {
        return Err(ImageError::AlreadyExists.into());
    }
    let part = Partial::new(data_dir, name);
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part.0)
        .await?;
    let n = tokio::io::copy(&mut reader.take(max.saturating_add(1)), &mut file).await?;
    if n > max {
        return Err(ImageError::TooLarge.into());
    }
    file.sync_all().await?;
    drop(file);
    publish(data_dir, &part, name).await?;
    Ok(n)
}

/// Fichero de una imagen: `images/<nombre>` si es ISO, `images/<nombre>.qcow2` si no.
fn image_file(data_dir: &Path, name: &str) -> Result<PathBuf, StorageError> {
    if !is_image_name(name) {
        return Err(ImageError::InvalidName.into());
    }
    let file = if is_iso_name(name) {
        name.to_owned()
    } else {
        format!("{name}.qcow2")
    };
    Ok(data_dir.join("images").join(file))
}

/// Abre una imagen para copiarla a otro nodo.
pub async fn open_image(
    data_dir: &Path,
    name: &str,
) -> Result<(u64, tokio::fs::File), StorageError> {
    let f = tokio::fs::File::open(image_file(data_dir, name)?).await?;
    Ok((f.metadata().await?.len(), f))
}

/// Borra una imagen. Idempotente.
pub async fn delete_image(data_dir: &Path, name: &str) -> Result<(), StorageError> {
    match tokio::fs::remove_file(image_file(data_dir, name)?).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Borra los parciales que dejó un reinicio a mitad de una subida o descarga.
pub async fn cleanup_partials(data_dir: &Path) -> Result<(), StorageError> {
    private_dirs(data_dir).await?;
    settle_moves(&data_dir.join("instances")).await?;
    let mut dirs = vec![data_dir.join("images"), data_dir.join("backups")];
    let mut vms = tokio::fs::read_dir(data_dir.join("instances")).await?;
    while let Some(vm) = vms.next_entry().await? {
        // Las que son un enlace están en un NFS, que puede no contestar.
        if vm.file_type().await?.is_dir() {
            dirs.push(vm.path());
        }
    }
    for path in dirs {
        let mut dir = match tokio::fs::read_dir(&path).await {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        let mut cleaned = false;
        while let Some(entry) = dir.next_entry().await? {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') && name.contains(".part-") {
                if entry.file_type().await?.is_dir() {
                    tokio::fs::remove_dir_all(entry.path()).await?;
                } else {
                    tokio::fs::remove_file(entry.path()).await?;
                }
                cleaned = true;
            }
        }
        if cleaned && path.starts_with(data_dir.join("instances")) {
            // Los temporales de una VM con sus discos en un pool son volúmenes.
            lvm::tidy(&path).await;
        }
    }
    Ok(())
}

/// Los discos de las VMs y las imágenes, solo para root: `qemu-img` los crea legibles para todos, y
/// `data_dir` se puede atravesar.
async fn private_dirs(data_dir: &Path) -> Result<(), StorageError> {
    use std::os::unix::fs::PermissionsExt;
    for sub in ["images", "instances"] {
        let dir = data_dir.join(sub);
        tokio::fs::create_dir_all(&dir).await?;
        let only_root = std::fs::Permissions::from_mode(0o700);
        tokio::fs::set_permissions(&dir, only_root).await?;
    }
    Ok(())
}

/// Acaba los `move_instance_dir` que cortó un reinicio: `.<id>.old` es el origen, ya apartado. Si la VM no
/// llegó a su sitio nuevo, vuelve al de antes; si llegó, sobra.
async fn settle_moves(instances: &Path) -> Result<(), StorageError> {
    let mut dir = tokio::fs::read_dir(instances).await?;
    while let Some(entry) = dir.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        let id = |suffix| name.strip_prefix('.')?.strip_suffix(suffix);
        if let Some(id) = id(".old") {
            let place = instances.join(id);
            // Sin seguir el enlace: el NFS al que apunta aún no está montado.
            if tokio::fs::symlink_metadata(&place).await.is_ok() {
                remove_any(&entry.path()).await?;
            } else {
                tracing::warn!("la VM {id} vuelve a donde estaba: se cortó al mover sus discos");
                tokio::fs::rename(entry.path(), &place).await?;
            }
        } else if id(".partial").is_some() {
            remove_any(&entry.path()).await?;
        }
    }
    Ok(())
}

/// Borra una carpeta entera o, de un enlace, solo el enlace.
async fn remove_any(path: &Path) -> std::io::Result<()> {
    if tokio::fs::symlink_metadata(path).await?.is_dir() {
        tokio::fs::remove_dir_all(path).await
    } else {
        tokio::fs::remove_file(path).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Los tests que necesitan `qemu-img` salen pronto (sin fallar) si el host no lo tiene.
    fn have_qemu_img() -> bool {
        let ok = std::process::Command::new("qemu-img")
            .arg("--version")
            .output()
            .is_ok();
        if !ok {
            eprintln!("qemu-img no está instalado: test omitido");
        }
        ok
    }

    async fn make_base(dir: &Path, name: &str, size: &str) -> PathBuf {
        let p = dir.join(name);
        qemu_img(&[
            "create".as_ref(),
            "-f".as_ref(),
            "qcow2".as_ref(),
            p.as_os_str(),
            size.as_ref(),
        ])
        .await
        .unwrap();
        p
    }

    #[tokio::test]
    async fn copies_that_do_not_fit_are_refused() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let base = make_base(tmp.path(), "base", "64M").await;
        let raw = tmp.path().join("raw");
        std::fs::write(&raw, vec![1; 8 << 20]).unwrap();
        let args = [
            OsStr::new("-O"),
            "qcow2".as_ref(),
            raw.as_ref(),
            base.as_ref(),
        ];
        let (progress, _) = mpsc::channel(1);
        convert(&args, None, progress).await.unwrap();
        let top = tmp.path().join("top.qcow2");
        create_disk(&base, &top, 1).await.unwrap();
        // Con la base cuentan sus 8 MiB; sin ella, el disco está vacío.
        assert!(copied_size(&top, None, false).await.unwrap() > 8 << 20);
        assert!(copied_size(&top, None, true).await.unwrap() < 4 << 20);
        assert_eq!(
            copied_size(&tmp.path().join("nada"), None, false).await,
            None
        );

        ensure_space(tmp.path(), 1).await.unwrap();
        let e = ensure_space(tmp.path(), 1 << 60).await.unwrap_err();
        assert!(e.to_string().starts_with("no cabe"), "{e}");
    }

    /// En un disco de 1,3 GiB: 700 MiB se rechazan de entrada; comprimidos no se sabe si caben, así
    /// que empiezan y se cortan al bajar de 1 GiB libre.
    #[tokio::test]
    #[ignore = "requiere root"]
    async fn a_copy_that_fills_the_disk_is_stopped() {
        struct Mount(PathBuf);
        impl Drop for Mount {
            fn drop(&mut self) {
                let _ = std::process::Command::new("umount").arg(&self.0).status();
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let small = tmp.path().join("small");
        std::fs::create_dir(&small).unwrap();
        let mount = ["-t", "tmpfs", "-o", "size=1300M", "tmpfs"];
        let mut cmd = std::process::Command::new("mount");
        assert!(cmd.args(mount).arg(&small).status().unwrap().success());
        let _mount = Mount(small.clone());
        // Datos al azar: comprimirlos no los encoge.
        let raw = tmp.path().join("raw");
        let mut random =
            std::io::Read::take(std::fs::File::open("/dev/urandom").unwrap(), 700 << 20);
        std::io::copy(&mut random, &mut std::fs::File::create(&raw).unwrap()).unwrap();
        let dst = small.join("dst.qcow2");
        let plain = [
            OsStr::new("-O"),
            "qcow2".as_ref(),
            raw.as_ref(),
            dst.as_ref(),
        ];
        let (progress, _) = mpsc::channel(1);
        let e = convert(&plain, None, progress)
            .await
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("no cabe"), "{e}");
        assert!(!dst.exists());
        let packed = [&[OsStr::new("-c")], &plain[..]].concat();
        let (progress, _) = mpsc::channel(1);
        let e = convert(&packed, None, progress)
            .await
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("operación cancelada"), "{e}");
    }

    #[tokio::test]
    async fn overlay_has_backing_and_size() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let base = make_base(tmp.path(), "base.qcow2", "64M").await;
        let dst = tmp.path().join("disk0.qcow2");
        create_disk(&base, &dst, 1).await.unwrap();

        let out = qemu_img(&["info".as_ref(), "--output=json".as_ref(), dst.as_os_str()])
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["virtual-size"], GIB);
        assert_eq!(v["backing-filename"], base.to_str().unwrap());
    }

    #[tokio::test]
    async fn clone_keeps_the_base_image_and_drops_snapshots() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (src, id) = (Uuid::new_v4(), Uuid::new_v4());
        let (from, to) = (instance_dir(tmp.path(), src), instance_dir(tmp.path(), id));
        tokio::fs::create_dir_all(&from).await.unwrap();
        tokio::fs::create_dir_all(&to).await.unwrap();
        let base = make_base(tmp.path(), "base.qcow2", "64M").await;
        create_disk(&base, &from.join("disk0.qcow2"), 1)
            .await
            .unwrap();
        create_blank_disk(&from.join("disk1.qcow2"), 2)
            .await
            .unwrap();
        tokio::fs::write(from.join("OVMF_VARS.fd"), b"vars")
            .await
            .unwrap();
        tokio::fs::write(from.join("seed.iso"), b"origen")
            .await
            .unwrap();
        snapshot(tmp.path(), src, SnapshotOp::Create, "antes")
            .await
            .unwrap();

        let (tx, mut rx) = mpsc::channel(8);
        let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
        clone_vm_files(tmp.path(), src, id, false, None, tx)
            .await
            .unwrap();
        drain.await.unwrap();

        let disk = to.join("disk0.qcow2");
        let info = img_info(&disk).await.unwrap();
        assert_eq!(info.backing.as_deref(), Some(base.as_path()));
        assert_eq!(info.virtual_size, GIB);
        let list = qemu_img(&["snapshot".as_ref(), "-l".as_ref(), disk.as_os_str()])
            .await
            .unwrap();
        assert!(!String::from_utf8_lossy(&list).contains("antes"));
        let data = img_info(&to.join("disk1.qcow2")).await.unwrap();
        assert_eq!((data.virtual_size, data.backing), (2 * GIB, None));
        assert_eq!(std::fs::read(to.join("OVMF_VARS.fd")).unwrap(), b"vars");
        // El seed es el de la VM nueva, y no quedan parciales.
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 3);
    }

    #[tokio::test]
    async fn linked_clone_reads_the_template_and_moves_flat() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (tpl, id, copy) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        for vm in [tpl, id, copy] {
            tokio::fs::create_dir_all(instance_dir(tmp.path(), vm))
                .await
                .unwrap();
        }
        // Un disco de sistema y uno de datos con una marca escrita en la plantilla.
        let raw = tmp.path().join("raw");
        let mut data = vec![0u8; 4 << 20];
        data[..5].copy_from_slice(b"nidal");
        tokio::fs::write(&raw, &data).await.unwrap();
        for file in ["disk0.qcow2", "disk1.qcow2"] {
            let disk = instance_dir(tmp.path(), tpl).join(file);
            qemu_img(&[
                "convert".as_ref(),
                "-O".as_ref(),
                "qcow2".as_ref(),
                raw.as_os_str(),
                disk.as_os_str(),
            ])
            .await
            .unwrap();
        }
        let clone = async |src, dst, linked| {
            let (tx, _) = mpsc::channel(1);
            clone_vm_files(tmp.path(), src, dst, linked, None, tx)
                .await
                .unwrap();
        };
        clone(tpl, id, true).await;
        // El clonado completo de un clon enlazado sigue apoyado en la misma plantilla.
        clone(id, copy, false).await;
        let base = PathBuf::from(format!("../{tpl}/disk1.qcow2"));
        for vm in [id, copy] {
            let disk = instance_dir(tmp.path(), vm).join("disk1.qcow2");
            assert_eq!(img_info(&disk).await.unwrap().backing, Some(base.clone()));
        }

        // Hacia otro nodo, también el disco de datos sale aplanado.
        let (_, mut f) = open_vm_file(tmp.path(), id, "disk1.qcow2").await.unwrap();
        let sent = tmp.path().join("sent.qcow2");
        let mut out = tokio::fs::File::create(&sent).await.unwrap();
        tokio::io::copy(&mut f, &mut out).await.unwrap();
        out.sync_all().await.unwrap();
        assert_eq!(img_info(&sent).await.unwrap().backing, None);

        // En otro almacén, sin la plantilla, el disco conserva los datos.
        let shared = tmp.path().join("nas");
        move_instance_dir(tmp.path(), id, Some(&shared), None)
            .await
            .unwrap();
        remove_instance_dir(tmp.path(), tpl).await.unwrap();
        for file in ["disk0.qcow2", "disk1.qcow2"] {
            let disk = instance_dir(tmp.path(), id).join(file);
            assert_eq!(img_info(&disk).await.unwrap().backing, None);
            let back = tmp.path().join("back");
            qemu_img(&[
                "convert".as_ref(),
                "-O".as_ref(),
                "raw".as_ref(),
                disk.as_os_str(),
                back.as_os_str(),
            ])
            .await
            .unwrap();
            assert_eq!(tokio::fs::read(&back).await.unwrap(), data);
        }
    }

    #[tokio::test]
    async fn resize_grows_but_never_shrinks() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let disk = tmp.path().join("disk0.qcow2");
        create_blank_disk(&disk, 1).await.unwrap();
        resize_disk(&disk, 2).await.unwrap();
        assert_eq!(virtual_size(&disk).await.unwrap(), 2 * GIB);
        assert!(resize_disk(&disk, 1).await.is_err());
        assert_eq!(virtual_size(&disk).await.unwrap(), 2 * GIB);
    }

    #[tokio::test]
    async fn smaller_than_base_is_rejected() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let base = make_base(tmp.path(), "base.qcow2", "2G").await;
        let err = create_disk(&base, &tmp.path().join("d.qcow2"), 1)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            StorageError::DiskTooSmall {
                requested_gb: 1,
                ..
            }
        ));
        assert!(!tmp.path().join("d.qcow2").exists());
    }

    #[tokio::test]
    async fn lists_only_qcow2_images() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        assert!(list_images(tmp.path()).await.unwrap().is_empty());
        let images = tmp.path().join("images");
        tokio::fs::create_dir(&images).await.unwrap();
        make_base(&images, "debian-13.qcow2", "64M").await;
        tokio::fs::write(images.join("notes.txt"), b"x")
            .await
            .unwrap();
        let list = list_images(tmp.path()).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].name.as_str(), list[0].size_bytes),
            ("debian-13", 64 << 20)
        );
    }

    #[tokio::test]
    async fn remove_instance_dir_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let dir = instance_dir(tmp.path(), id);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join("disk0.qcow2"), b"x")
            .await
            .unwrap();
        remove_instance_dir(tmp.path(), id).await.unwrap();
        assert!(!dir.exists());
        remove_instance_dir(tmp.path(), id).await.unwrap();
    }

    #[tokio::test]
    async fn shared_instance_dir_is_a_link_and_removal_follows_it() {
        let (tmp, nfs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let id = Uuid::new_v4();
        link_instance_dir(tmp.path(), id, nfs.path()).await.unwrap();
        let dir = instance_dir(tmp.path(), id);
        tokio::fs::write(dir.join("disk0.qcow2"), b"x")
            .await
            .unwrap();
        let target = nfs.path().join("vms").join(id.to_string());
        assert!(target.join("disk0.qcow2").exists());
        remove_instance_dir(tmp.path(), id).await.unwrap();
        assert!(!target.exists() && dir.symlink_metadata().is_err());
        assert!(nfs.path().join("vms").exists());
    }

    #[tokio::test]
    async fn move_goes_local_to_shared_to_shared_and_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (data, id) = (tmp.path(), Uuid::new_v4());
        let dir = instance_dir(data, id);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join("disk0.qcow2"), b"x")
            .await
            .unwrap();
        move_instance_dir(data, id, None, None).await.unwrap();
        assert!(dir.is_dir(), "ya en local: no toca nada");
        for (shared, limit) in [(a.path(), None), (b.path(), Some(1 << 30))] {
            move_instance_dir(data, id, Some(shared), limit)
                .await
                .unwrap();
            let target = shared.join("vms").join(id.to_string());
            assert_eq!(tokio::fs::read_link(&dir).await.unwrap(), target);
            assert_eq!(std::fs::read(dir.join("disk0.qcow2")).unwrap(), b"x");
        }
        move_instance_dir(data, id, Some(b.path()), None)
            .await
            .unwrap();
        assert_eq!(std::fs::read(dir.join("disk0.qcow2")).unwrap(), b"x");
        assert!(
            !a.path().join("vms").join(id.to_string()).exists(),
            "a vacío"
        );
        move_instance_dir(data, id, None, None).await.unwrap();
        assert!(!dir.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(dir.join("disk0.qcow2")).unwrap(), b"x");
        assert!(
            !b.path().join("vms").join(id.to_string()).exists(),
            "b vacío"
        );
        let left: Vec<_> = std::fs::read_dir(data.join("instances")).unwrap().collect();
        assert_eq!(left.len(), 1, "sin temporales");
    }

    #[tokio::test]
    async fn a_restart_settles_what_was_cut() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let vms = tmp.path().join("instances");
        let [moved, cut, linked] = [(); 3].map(|()| Uuid::new_v4().to_string());
        let write = |dir: String, text: &str| {
            std::fs::create_dir_all(vms.join(&dir)).unwrap();
            std::fs::write(vms.join(&dir).join("disk0.qcow2"), text).unwrap();
        };
        // Acabó de moverse, se cortó entre los dos cambios de nombre, y otra que ahora es un enlace a un NFS.
        write(moved.clone(), "nuevo");
        write(format!(".{moved}.old"), "viejo");
        write(format!(".{cut}.old"), "bueno");
        write(format!(".{cut}.partial"), "copia");
        write(format!(".{linked}.old"), "viejo");
        std::os::unix::fs::symlink("/no/montado", vms.join(&linked)).unwrap();
        std::fs::write(vms.join(&moved).join(".disk0.qcow2.part-1"), "resto").unwrap();
        cleanup_partials(tmp.path()).await.unwrap();
        let disk = |id: &str| std::fs::read_to_string(vms.join(id).join("disk0.qcow2")).unwrap();
        assert_eq!((disk(&moved), disk(&cut)), ("nuevo".into(), "bueno".into()));
        assert_eq!(files(&vms).len(), 3, "{:?}", files(&vms));
        assert_eq!(files(&vms.join(&moved)), ["disk0.qcow2"]);
        let mode = std::fs::metadata(&vms).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[tokio::test]
    async fn a_paced_copy_is_the_same_and_takes_its_time() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (src, dst) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::create_dir_all(src.join("snapshots/uno")).unwrap();
        // Datos, un hueco grande y un final que no llega a un bloque.
        let mut disk = vec![7u8; 3 << 20];
        disk.resize(40 << 20, 0);
        disk.extend(b"fin");
        disk.resize(disk.len() + 100, 0);
        std::fs::write(src.join("disk0.qcow2"), &disk).unwrap();
        std::fs::write(src.join("snapshots/uno/ram"), b"ram").unwrap();
        std::fs::write(src.join("tpm.state"), b"").unwrap();
        let private = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(src.join("tpm.state"), private).unwrap();
        let start = std::time::Instant::now();
        copy_dir(&src, &dst, Some(2 << 20)).await.unwrap();
        let took = start.elapsed();
        assert!((1400..6000).contains(&took.as_millis()), "{took:?}");
        assert!(std::fs::read(dst.join("disk0.qcow2")).unwrap() == disk);
        assert_eq!(
            std::fs::read(dst.join("snapshots/uno/ram")).unwrap(),
            b"ram"
        );
        let (old, new) = ["a/tpm.state", "b/tpm.state"]
            .map(|f| std::fs::metadata(tmp.path().join(f)).unwrap())
            .into();
        assert_eq!((new.mode() & 0o777, new.mtime()), (0o600, old.mtime()));
        let used = std::fs::metadata(dst.join("disk0.qcow2")).unwrap().blocks() * 512;
        assert!(used < 8 << 20, "sin huecos: {used}");
    }

    #[tokio::test]
    async fn a_move_that_fails_leaves_the_vm_where_it_was() {
        let (tmp, nas) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (data, id) = (tmp.path(), Uuid::new_v4());
        let dir = instance_dir(data, id);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        std::fs::write(dir.join("disk0.qcow2"), b"x").unwrap();
        // Un enlace roto no «existe» al comprobar el destino, pero impide poner ahí la carpeta.
        let target = nas.path().join("vms").join(id.to_string());
        std::fs::create_dir(nas.path().join("vms")).unwrap();
        std::os::unix::fs::symlink("/no/existe", &target).unwrap();
        assert!(
            move_instance_dir(data, id, Some(nas.path()), None)
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(dir.join("disk0.qcow2")).unwrap(), b"x");

        // Un resto de otra vez no estorba.
        std::fs::remove_file(&target).unwrap();
        std::fs::create_dir(data.join("instances").join(format!(".{id}.old"))).unwrap();
        move_instance_dir(data, id, Some(nas.path()), None)
            .await
            .unwrap();
        assert_eq!(std::fs::read(target.join("disk0.qcow2")).unwrap(), b"x");
        let left = std::fs::read_dir(data.join("instances")).unwrap().count();
        assert_eq!(left, 1, "sin temporales");
    }

    #[tokio::test]
    async fn a_given_disk_changes_folder_and_never_replaces_another() {
        let tmp = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|d| tmp.path().join(d));
        for dir in [&a, &b] {
            std::fs::create_dir(dir).unwrap();
            std::fs::write(dir.join("disk1.qcow2"), dir.to_str().unwrap()).unwrap();
        }
        let from = a.join("disk1.qcow2");
        assert!(give_disk(&from, &b.join("disk1.qcow2")).await.is_err());
        give_disk(&from, &b.join("disk2.qcow2")).await.unwrap();
        assert!(!from.exists());
        for (disk, was) in [("disk1.qcow2", &b), ("disk2.qcow2", &a)] {
            let text = std::fs::read_to_string(b.join(disk)).unwrap();
            assert_eq!(text, was.to_str().unwrap());
        }
        assert!(give_disk(&from, &b.join("disk3.qcow2")).await.is_err());
    }

    #[tokio::test]
    async fn unlink_keeps_the_shared_disks_and_refuses_a_local_dir() {
        let (tmp, nfs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let id = Uuid::new_v4();
        link_instance_dir(tmp.path(), id, nfs.path()).await.unwrap();
        let dir = instance_dir(tmp.path(), id);
        tokio::fs::write(dir.join("disk0.qcow2"), b"x")
            .await
            .unwrap();
        unlink_instance_dir(tmp.path(), id).await.unwrap();
        assert!(dir.symlink_metadata().is_err());
        let target = nfs.path().join("vms").join(id.to_string());
        assert!(target.join("disk0.qcow2").exists());
        unlink_instance_dir(tmp.path(), id).await.unwrap();
        // Otro nodo la adopta: vuelve a enlazar los mismos discos.
        link_instance_dir(tmp.path(), id, nfs.path()).await.unwrap();
        assert!(dir.join("disk0.qcow2").exists());
        let local = Uuid::new_v4();
        tokio::fs::create_dir_all(instance_dir(tmp.path(), local))
            .await
            .unwrap();
        assert!(unlink_instance_dir(tmp.path(), local).await.is_err());
    }

    /// ISO sintética: 40 KiB con la firma `CD001` en 0x8001.
    fn fake_iso() -> Vec<u8> {
        let mut v = vec![0u8; 40 * 1024];
        v[0x8001..0x8006].copy_from_slice(b"CD001");
        v
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    #[tokio::test]
    async fn store_iso_saves_and_lists() {
        let tmp = tempfile::tempdir().unwrap();
        let iso = fake_iso();
        let n = store_iso(tmp.path(), "alpine.iso", &iso[..], 1 << 20)
            .await
            .unwrap();
        assert_eq!(n, iso.len() as u64);
        let list = list_images(tmp.path()).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].name.as_str(), list[0].format, list[0].size_bytes),
            ("alpine.iso", ImageFormat::Iso, n)
        );
        assert_eq!(files(&tmp.path().join("images")), ["alpine.iso"]);
        let (size, mut f) = open_image(tmp.path(), "alpine.iso").await.unwrap();
        let mut back = vec![];
        tokio::io::AsyncReadExt::read_to_end(&mut f, &mut back)
            .await
            .unwrap();
        assert_eq!((size, back), (n, iso.to_vec()));
        assert!(open_image(tmp.path(), "../etc/passwd").await.is_err());
        assert!(open_image(tmp.path(), "nada.iso").await.is_err());
    }

    #[tokio::test]
    async fn store_iso_rejects_big_unsigned_bad_names_and_duplicates() {
        let tmp = tempfile::tempdir().unwrap();
        let images = tmp.path().join("images");
        let iso = fake_iso();
        let err = |r: Result<u64, StorageError>| match r {
            Err(StorageError::Image(e)) => e,
            other => panic!("se esperaba un ImageError, hay {other:?}"),
        };

        // (b) demasiado grande: sin ficheros
        let r = store_iso(tmp.path(), "a.iso", &iso[..], 1000).await;
        assert_eq!(err(r), ImageError::TooLarge);
        assert!(files(&images).is_empty());
        // (c) sin firma
        let r = store_iso(tmp.path(), "a.iso", &b"hola"[..], 1 << 20).await;
        assert_eq!(err(r), ImageError::NotAnIso);
        assert!(files(&images).is_empty());
        // (d) nombres
        for bad in ["../x.iso", ".x.iso", "x.qcow2", "a/b.iso"] {
            let r = store_iso(tmp.path(), bad, &iso[..], 1 << 20).await;
            assert_eq!(err(r), ImageError::InvalidName, "{bad}");
        }
        // (e) duplicado
        store_iso(tmp.path(), "a.iso", &iso[..], 1 << 20)
            .await
            .unwrap();
        let r = store_iso(tmp.path(), "a.iso", &iso[..], 1 << 20).await;
        assert_eq!(err(r), ImageError::AlreadyExists);
        assert_eq!(files(&images), ["a.iso"]);
    }

    #[tokio::test]
    async fn udf_signatures_are_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        for (i, sig) in [b"BEA01", b"NSR02", b"NSR03"].into_iter().enumerate() {
            let mut iso = fake_iso();
            iso[0x8001..0x8006].copy_from_slice(sig);
            store_iso(tmp.path(), &format!("w{i}.iso"), &iso[..], 1 << 20)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn delete_image_and_cleanup_partials() {
        let tmp = tempfile::tempdir().unwrap();
        let images = tmp.path().join("images");
        store_iso(tmp.path(), "a.iso", &fake_iso()[..], 1 << 20)
            .await
            .unwrap();
        std::fs::write(images.join("b.qcow2"), b"x").unwrap();
        std::fs::write(images.join(".a.iso.part-1"), b"x").unwrap();
        std::fs::write(images.join(".b.qcow2.part-2"), b"x").unwrap();
        std::fs::write(images.join(".oculto"), b"x").unwrap();

        // (f) solo los parciales
        cleanup_partials(tmp.path()).await.unwrap();
        assert_eq!(files(&images), [".oculto", "a.iso", "b.qcow2"]);
        // los parciales no se listan
        std::fs::write(images.join(".c.iso.part-3"), fake_iso()).unwrap();
        assert!(
            list_images(tmp.path())
                .await
                .unwrap()
                .iter()
                .all(|i| i.name != ".c.iso.part-3")
        );

        delete_image(tmp.path(), "a.iso").await.unwrap();
        delete_image(tmp.path(), "a.iso").await.unwrap(); // idempotente
        delete_image(tmp.path(), "b").await.unwrap();
        assert!(!images.join("a.iso").exists() && !images.join("b.qcow2").exists());
        for bad in ["../x", ".oculto", ""] {
            assert!(delete_image(tmp.path(), bad).await.is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_broken_image_does_not_hide_the_others() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        store_iso(tmp.path(), "a.iso", &fake_iso()[..], 1 << 20)
            .await
            .unwrap();
        std::fs::write(tmp.path().join("images/rota.qcow2"), b"QFI\xfb\0\0\0\x09").unwrap();
        let list = list_images(tmp.path()).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "a.iso");
    }

    #[tokio::test]
    async fn qcow2_named_iso_is_not_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let images = tmp.path().join("images");
        std::fs::create_dir(&images).unwrap();
        std::fs::write(images.join("x.iso.qcow2"), b"no es qcow2").unwrap();
        assert!(list_images(tmp.path()).await.unwrap().is_empty());
    }

    #[test]
    fn convert_progress_lines() {
        assert_eq!(parse_convert_progress("    (45.00/100%)"), Some(45));
        assert_eq!(parse_convert_progress("(100.00/100%)"), Some(100));
        assert_eq!(parse_convert_progress("(0.00/100%)"), Some(0));
        assert_eq!(parse_convert_progress("basura"), None);
        assert_eq!(parse_convert_progress("(150.00/100%)"), None);
    }

    #[tokio::test]
    async fn vm_files_travel_flattened_to_another_data_dir() {
        if !have_qemu_img() {
            return;
        }
        let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let id = Uuid::new_v4();
        let dir = instance_dir(src.path(), id);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let base = make_base(src.path(), "base.qcow2", "64M").await;
        create_disk(&base, &dir.join("disk0.qcow2"), 1)
            .await
            .unwrap();
        std::fs::write(dir.join("OVMF_VARS.fd"), b"vars").unwrap();

        // sin la VM creada en el destino no se escribe nada
        let (_, f) = open_vm_file(src.path(), id, "OVMF_VARS.fd").await.unwrap();
        assert!(
            write_vm_file(dst.path(), id, "OVMF_VARS.fd", Box::new(f), 10)
                .await
                .is_err()
        );
        tokio::fs::create_dir_all(instance_dir(dst.path(), id))
            .await
            .unwrap();

        let (size, f) = open_vm_file(src.path(), id, "disk0.qcow2").await.unwrap();
        let n = write_vm_file(dst.path(), id, "disk0.qcow2", Box::new(f), size)
            .await
            .unwrap();
        assert_eq!(n, size);
        let disk = instance_dir(dst.path(), id).join("disk0.qcow2");
        let out = qemu_img(&["info".as_ref(), "--output=json".as_ref(), disk.as_os_str()])
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert!(v.get("backing-filename").is_none(), "{v}");
        assert_eq!(v["virtual-size"], GIB);

        // demasiado grande: error y sin temporales
        let (_, f) = open_vm_file(src.path(), id, "OVMF_VARS.fd").await.unwrap();
        let e = write_vm_file(dst.path(), id, "OVMF_VARS.fd", Box::new(f), 3).await;
        assert!(matches!(e, Err(StorageError::Image(ImageError::TooLarge))));
        let mut names: Vec<_> = std::fs::read_dir(instance_dir(dst.path(), id))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["disk0.qcow2"]);
        // el temporal del origen tampoco queda
        assert!(std::fs::read_dir(&dir).unwrap().count() == 2);

        // Con Secure Boot y sin arrancar aún, viajan las variables de fábrica.
        let (size, _) = open_vm_file(src.path(), id, SECURE_VARS).await.unwrap();
        assert_eq!(size, std::fs::metadata(OVMF_VARS_SECURE).unwrap().len());

        // Con TPM y sin arrancar aún, su estado viaja vacío.
        let (size, f) = open_vm_file(src.path(), id, TPM_STATE).await.unwrap();
        write_vm_file(dst.path(), id, TPM_STATE, Box::new(f), size)
            .await
            .unwrap();
        assert_eq!(size, 0);
        assert!(instance_dir(dst.path(), id).join(TPM_STATE).exists());
    }

    #[tokio::test]
    async fn clone_flattens_the_overlay_and_never_overwrites() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let id = Uuid::new_v4();
        tokio::fs::create_dir_all(data.join("images"))
            .await
            .unwrap();
        tokio::fs::create_dir_all(instance_dir(data, id))
            .await
            .unwrap();
        let base = make_base(&data.join("images"), "base.qcow2", "64M").await;
        create_disk(&base, &instance_dir(data, id).join("disk0.qcow2"), 1)
            .await
            .unwrap();

        let (tx, mut rx) = mpsc::channel(64);
        clone_disk(data, id, "tpl", tx.clone()).await.unwrap();
        let mut last = None;
        while let Ok(Progress::Percent(p)) = rx.try_recv() {
            last = Some(p);
        }
        assert_eq!(last, Some(100));
        let out = qemu_img(&[
            "info".as_ref(),
            "--output=json".as_ref(),
            data.join("images/tpl.qcow2").as_os_str(),
        ])
        .await
        .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert!(v.get("backing-filename").is_none(), "{v}");
        // sin parciales y sin pisar
        let again = clone_disk(data, id, "tpl", tx.clone()).await.unwrap_err();
        assert!(matches!(
            again,
            StorageError::Image(ImageError::AlreadyExists)
        ));
        for bad in ["../x", "a.iso", ".h"] {
            let e = clone_disk(data, id, bad, tx.clone()).await.unwrap_err();
            assert!(
                matches!(e, StorageError::Image(ImageError::InvalidName)),
                "{bad}"
            );
        }
        let mut names: Vec<_> = std::fs::read_dir(data.join("images"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["base.qcow2", "tpl.qcow2"]);
    }

    #[tokio::test]
    async fn blank_disk_has_no_backing() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dst = tmp.path().join("d.qcow2");
        create_blank_disk(&dst, 1).await.unwrap();
        let out = qemu_img(&["info".as_ref(), "--output=json".as_ref(), dst.as_os_str()])
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["virtual-size"], GIB);
        assert!(v.get("backing-filename").is_none());
    }

    #[tokio::test]
    async fn offline_snapshots_create_revert_delete() {
        if !have_qemu_img() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let dir = instance_dir(tmp.path(), id);
        std::fs::create_dir_all(&dir).unwrap();
        let disk = |slot: u8| dir.join(format!("disk{slot}.qcow2"));
        for slot in [0, 1] {
            create_blank_disk(&disk(slot), 1).await.unwrap();
        }
        let names = |slot: u8| {
            let disk = disk(slot);
            async move { snapshot_names(&disk).await.unwrap() }
        };
        // Lo que se lee del principio del disco.
        let filled = |slot: u8, pattern: &str| {
            std::process::Command::new("qemu-io")
                .args(["-c", &format!("read -P {pattern} 0 1M")])
                .arg(disk(slot))
                .output()
                .is_ok_and(|o| !String::from_utf8_lossy(&o.stdout).contains("failed"))
        };
        // El estado de fuera de los discos: el TPM llega después de la instantánea.
        let (vars, tpm) = (dir.join("OVMF_VARS.fd"), dir.join(TPM_STATE));
        std::fs::write(&vars, b"entonces").unwrap();
        snapshot(tmp.path(), id, SnapshotOp::Create, "antes")
            .await
            .unwrap();
        std::fs::write(&vars, b"ahora").unwrap();
        std::fs::write(&tpm, b"claves").unwrap();
        assert_eq!(
            (names(0).await, names(1).await),
            (vec!["antes".into()], vec!["antes".into()])
        );
        assert!(
            snapshot(tmp.path(), id, SnapshotOp::Create, "antes")
                .await
                .is_err(),
            "nombre repetido"
        );
        assert_eq!(names(0).await.len(), 1);
        // Un disco añadido después no la tiene: volver no lo toca.
        create_blank_disk(&disk(2), 1).await.unwrap();
        for slot in 0..3 {
            let out = std::process::Command::new("qemu-io")
                .args(["-c", "write -P 7 0 1M"])
                .arg(disk(slot))
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        snapshot(tmp.path(), id, SnapshotOp::Revert, "antes")
            .await
            .unwrap();
        assert!(filled(0, "0") && filled(1, "0") && filled(2, "7"));
        assert_eq!(std::fs::read(&vars).unwrap(), b"entonces");
        assert_eq!(std::fs::read(&tpm).unwrap(), b"claves", "no lo llevaba");
        assert!(
            snapshot(tmp.path(), id, SnapshotOp::Revert, "no-existe")
                .await
                .is_err()
        );
        snapshot(tmp.path(), id, SnapshotOp::Delete, "antes")
            .await
            .unwrap();
        assert!(names(0).await.is_empty() && names(1).await.is_empty());
        let saved = || files(&dir.join(SNAPSHOTS_DIR));
        assert!(saved().is_empty(), "{:?}", saved());
        // Si un disco falla, los anteriores no se quedan con la instantánea.
        std::fs::write(disk(3), b"no es un qcow2").unwrap();
        assert!(
            snapshot(tmp.path(), id, SnapshotOp::Create, "rota")
                .await
                .is_err()
        );
        assert!(names(0).await.is_empty() && saved().is_empty());
        assert!(files(&dir).iter().all(|f| !f.contains(".part-")));
    }
}
