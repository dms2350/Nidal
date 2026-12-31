//! Importar discos de otros hipervisores como imágenes qcow2 de la biblioteca: VMDK u OVA
//! (VMware), VHDX y VHD (Hyper-V), qcow2 y raw.
//!
//! El agente corre como root y el fichero lo sube un usuario: antes de convertirlo se comprueba
//! que el disco no apunte a otros ficheros del host (el disco base de un qcow2 o las extensiones
//! de un VMDK), que `qemu-img` leería y copiaría en la imagen.

use std::path::{Path, PathBuf};

use nidal_common::{ImageError, Progress, is_image_name};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::storage::{Partial, StorageError, convert, ensure_space, qemu_img};

fn bad(msg: &str) -> StorageError {
    ImageError::BadDisk(msg.into()).into()
}

/// Fichero subido a la espera de convertirse. Contiene `.part-`: si un reinicio corta la
/// importación, `cleanup_partials` lo borra.
pub(crate) fn staged(data_dir: &Path, token: Uuid) -> PathBuf {
    data_dir
        .join("images")
        .join(format!(".import.part-{token}"))
}

/// Guarda el fichero subido (hasta `max` bytes) y devuelve su identificador.
pub async fn stage<R: AsyncRead + Unpin>(
    data_dir: &Path,
    reader: R,
    max: u64,
) -> Result<Uuid, StorageError> {
    tokio::fs::create_dir_all(data_dir.join("images")).await?;
    let token = Uuid::new_v4();
    let part = Partial(staged(data_dir, token));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part.0)
        .await?;
    let n = tokio::io::copy(&mut reader.take(max.saturating_add(1)), &mut file).await?;
    if n > max {
        return Err(ImageError::TooLarge.into());
    }
    if n == 0 {
        return Err(bad("el fichero está vacío"));
    }
    file.sync_all().await?;
    // Se queda en disco hasta `import`, que lo borra al terminar.
    std::mem::forget(part);
    Ok(token)
}

/// Convierte el fichero subido en `images/<name>.qcow2`. El fichero subido se borra al terminar,
/// salga bien o no.
pub async fn import(
    data_dir: &Path,
    token: Uuid,
    name: &str,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let upload = Partial(staged(data_dir, token));
    if !is_image_name(name) || name.ends_with(".iso") {
        return Err(ImageError::InvalidName.into());
    }
    let dst = data_dir.join("images").join(format!("{name}.qcow2"));
    if tokio::fs::try_exists(&dst).await? {
        return Err(ImageError::AlreadyExists.into());
    }
    if !tokio::fs::try_exists(&upload.0).await? {
        return Err(bad("no hay ningún fichero subido con ese identificador"));
    }
    let disk = if is_tar(&upload.0).await? {
        Some(extract_vmdk(&upload.0).await?)
    } else {
        None
    };
    let src = disk.as_ref().map_or(&upload.0, |d| &d.0);
    let info = qemu_img(&["info".as_ref(), "--output=json".as_ref(), src.as_os_str()])
        .await
        .map_err(|e| match e {
            StorageError::QemuImg { stderr, .. } => {
                bad(&format!("no se reconoce el disco: {stderr}"))
            }
            e => e,
        })?;
    let fmt =
        check_info(&serde_json::from_slice(&info)?, &src.to_string_lossy()).map_err(|m| bad(&m))?;
    if fmt == "raw"
        && let Some(what) = not_a_disk(src).await?
    {
        return Err(bad(what));
    }
    let part = Partial::new(data_dir, &format!("{name}.qcow2"));
    convert(
        &[
            "-f".as_ref(),
            fmt.as_ref(),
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

pub(crate) async fn is_qcow2(data_dir: &Path, token: Uuid) -> std::io::Result<bool> {
    let mut head = [0; 4];
    let mut file = tokio::fs::File::open(staged(data_dir, token)).await?;
    Ok(file.read_exact(&mut head).await.is_ok() && &head == b"QFI\xfb")
}

/// Para `qemu-img`, lo que no conoce es un disco raw: lo que seguro que no lo es, y qué hacer.
async fn not_a_disk(path: &Path) -> Result<Option<&'static str>, StorageError> {
    const PACKED: [&[u8]; 5] = [
        b"\x1f\x8b",
        b"\xfd7zXZ\0",
        b"\x28\xb5\x2f\xfd",
        b"BZh",
        b"PK\x03\x04",
    ];
    let mut head = vec![];
    let file = tokio::fs::File::open(path).await?;
    file.take(16).read_to_end(&mut head).await?;
    let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
    Ok(if PACKED.iter().any(|p| head.starts_with(p)) {
        Some("el disco está comprimido: descomprímelo antes")
    } else if text.starts_with("<!doctype") || text.starts_with("<html") {
        Some("es una página web, no un disco: comprueba la dirección")
    } else {
        None
    })
}

/// Una OVA es un tar (cabecera `ustar` en el byte 257).
async fn is_tar(path: &Path) -> Result<bool, StorageError> {
    let mut head = [0u8; 262];
    let mut f = tokio::fs::File::open(path).await?;
    Ok(f.read_exact(&mut head).await.is_ok() && &head[257..262] == b"ustar")
}

/// Saca el disco `.vmdk` de una OVA a un fichero aparte (junto al subido, que se borra después).
async fn extract_vmdk(ova: &Path) -> Result<Partial, StorageError> {
    let list = Command::new("tar").arg("-tf").arg(ova).output().await?;
    if !list.status.success() {
        return Err(bad("la OVA no es un archivo tar válido"));
    }
    let names = String::from_utf8_lossy(&list.stdout);
    let disks: Vec<&str> = names
        .lines()
        .filter(|m| m.to_ascii_lowercase().ends_with(".vmdk") && !m.split('/').any(|c| c == ".."))
        .collect();
    let member = match disks[..] {
        [] => return Err(bad("la OVA no contiene ningún disco .vmdk")),
        [one] => one,
        // Una imagen es un solo disco: quedarse con el primero perdería los demás sin avisar.
        _ => {
            return Err(bad(&format!(
                "la OVA trae {} discos y una imagen es uno solo: extráelos (tar -xf) y sube cada .vmdk por separado ({})",
                disks.len(),
                disks[..disks.len().min(8)].join(", ")
            )));
        }
    };
    if let Some(dir) = ova.parent() {
        ensure_space(dir, tokio::fs::metadata(ova).await?.len()).await?;
    }
    // `with_extension` quitaría `part-<token>`: todas las importaciones usarían el mismo fichero.
    let mut out = ova.as_os_str().to_owned();
    out.push(".disk");
    let out = Partial(out.into());
    let file = std::fs::File::create(&out.0)?;
    // -O: el contenido va a la salida estándar, nunca a una ruta elegida por el archivo.
    let status = Command::new("tar")
        .args(["--no-wildcards", "-xOf"])
        .arg(ova)
        .arg("--")
        .arg(member)
        .stdout(file)
        .status()
        .await?;
    if !status.success() {
        return Err(bad("no se pudo extraer el disco de la OVA"));
    }
    Ok(out)
}

/// Formato del disco según `qemu-img info`, si es de los admitidos y no lee otros ficheros.
fn check_info(info: &Value, path: &str) -> Result<&'static str, String> {
    let fmt = match info["format"].as_str() {
        Some("vmdk") => "vmdk",
        Some("qcow2") => "qcow2",
        Some("vhdx") => "vhdx",
        Some("vpc") => "vpc",
        Some("raw") => "raw",
        other => {
            return Err(format!(
                "formato de disco no admitido ({}); usa VMDK, OVA, VHDX, VHD, qcow2 o raw",
                other.unwrap_or("desconocido")
            ));
        }
    };
    if info.get("backing-filename").is_some() || info.get("full-backing-filename").is_some() {
        return Err(
            "el disco depende de otro (un disco base o una instantánea): expórtalo como un disco independiente"
                .into(),
        );
    }
    let data = &info["format-specific"]["data"];
    if fmt == "qcow2" && data.get("data-file").is_some() {
        return Err("el qcow2 guarda los datos en un fichero aparte".into());
    }
    if fmt == "vmdk" {
        let single = matches!(
            data["create-type"].as_str(),
            Some("monolithicSparse" | "streamOptimized")
        );
        let extents = data["extents"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        if !single || extents.iter().any(|e| e["filename"] != path) {
            return Err(
                "el VMDK está dividido en varios ficheros o tiene el descriptor aparte: exporta la VM como OVA o como un único .vmdk"
                    .into(),
            );
        }
    }
    Ok(fmt)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn rejects_disks_that_read_other_host_files() {
        let p = "/var/lib/nidal/images/.import.part-x";
        let vmdk = |create: &str, extent: &str| {
            json!({"format": "vmdk", "format-specific": {"type": "vmdk", "data": {
                "create-type": create, "extents": [{"filename": extent, "format": "SPARSE"}]}}})
        };
        assert_eq!(check_info(&vmdk("monolithicSparse", p), p), Ok("vmdk"));
        assert_eq!(check_info(&vmdk("streamOptimized", p), p), Ok("vmdk"));
        assert!(check_info(&vmdk("monolithicSparse", "/etc/shadow"), p).is_err());
        assert!(check_info(&vmdk("monolithicFlat", p), p).is_err());
        assert!(
            check_info(
                &json!({"format": "qcow2", "backing-filename": "/etc/shadow"}),
                p
            )
            .is_err()
        );
        assert!(
            check_info(
                &json!({"format": "qcow2", "format-specific": {"data": {"data-file": "/x"}}}),
                p
            )
            .is_err()
        );
        assert_eq!(check_info(&json!({"format": "qcow2"}), p), Ok("qcow2"));
        assert_eq!(check_info(&json!({"format": "vhdx"}), p), Ok("vhdx"));
        assert!(check_info(&json!({"format": "luks"}), p).is_err());
        assert!(check_info(&json!({}), p).is_err());
    }

    /// Con qemu-img y tar reales: VMDK suelto, OVA y un descriptor VMDK que apunta a otro fichero.
    #[tokio::test]
    async fn imports_vmdk_and_ova_and_refuses_external_extents() {
        let have = |c: &str| {
            std::process::Command::new(c)
                .arg("--version")
                .output()
                .is_ok()
        };
        if !have("qemu-img") || !have("tar") {
            eprintln!("sin qemu-img o tar: test omitido");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (data, work) = (tmp.path().join("data"), tmp.path().join("work"));
        std::fs::create_dir_all(&work).unwrap();
        let sh = |cmd: &str| {
            let ok = std::process::Command::new("sh")
                .args(["-c", cmd])
                .current_dir(&work)
                .status()
                .unwrap()
                .success();
            assert!(ok, "{cmd}");
        };
        sh("qemu-img create -q -f vmdk -o subformat=streamOptimized disk.vmdk 64M");
        sh("echo '<Envelope/>' > vm.ovf && tar -cf vm.ova vm.ovf disk.vmdk");
        std::fs::write(
            work.join("evil.vmdk"),
            "# Disk DescriptorFile\nversion=1\nCID=fffffffe\nparentCID=ffffffff\ncreateType=\"monolithicFlat\"\nRW 128 FLAT \"/etc/hostname\" 0\n",
        )
        .unwrap();
        let up = |file: &str| {
            let (data, path) = (data.clone(), work.join(file));
            async move {
                let f = tokio::fs::File::open(path).await.unwrap();
                stage(&data, f, 1 << 30).await.unwrap()
            }
        };
        let (tx, _rx) = mpsc::channel(64);
        let t = up("disk.vmdk").await;
        import(&data, t, "de-vmdk", tx.clone()).await.unwrap();
        let t = up("vm.ova").await;
        import(&data, t, "de-ova", tx.clone()).await.unwrap();
        let t = up("evil.vmdk").await;
        let err = import(&data, t, "mala", tx.clone()).await.unwrap_err();
        assert!(
            matches!(err, StorageError::Image(ImageError::BadDisk(_))),
            "{err}"
        );
        // Con dos discos no se queda con el primero en silencio.
        sh("cp disk.vmdk datos.vmdk && tar -cf dos.ova vm.ovf disk.vmdk datos.vmdk");
        let t = up("dos.ova").await;
        let err = import(&data, t, "dos", tx.clone()).await.unwrap_err();
        assert!(err.to_string().contains("disk.vmdk, datos.vmdk"), "{err}");
        for (file, start) in [
            ("disco.raw.xz", &b"\xfd7zXZ\0\0\0"[..]),
            ("pagina.img", b"<!DOCTYPE html>"),
        ] {
            let mut bytes = start.to_vec();
            bytes.resize(4096, 0);
            std::fs::write(work.join(file), bytes).unwrap();
            let t = up(file).await;
            let err = import(&data, t, "x", tx.clone()).await.unwrap_err();
            assert!(matches!(err, StorageError::Image(ImageError::BadDisk(_))));
        }
        // Dos OVAs a la vez: cada una saca su disco a un fichero propio.
        let (a, b) = (up("vm.ova").await, up("vm.ova").await);
        let (a, b) = (Partial(staged(&data, a)), Partial(staged(&data, b)));
        let (disk_a, disk_b) = (extract_vmdk(&a.0).await, extract_vmdk(&b.0).await);
        assert_ne!(disk_a.unwrap().0, disk_b.unwrap().0);
        drop((a, b));
        let mut names: Vec<String> = std::fs::read_dir(data.join("images"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        // Sin restos: los ficheros subidos y extraídos se borran.
        assert_eq!(names, ["de-ova.qcow2", "de-vmdk.qcow2"]);
        let too_big = stage(&data, &b"12345"[..], 4).await.unwrap_err();
        assert!(matches!(too_big, StorageError::Image(ImageError::TooLarge)));
    }
}
