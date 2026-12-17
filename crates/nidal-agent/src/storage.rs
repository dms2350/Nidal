//! Almacenamiento en directorio: imágenes base, overlays qcow2 y VARS de OVMF.
//!
//! Disposición bajo `data_dir`: `images/<nombre>.qcow2` e `instances/<uuid>/...`.
//! Los binarios del host se lanzan con argumentos separados, nunca a través de una shell.

use std::path::{Path, PathBuf};

use nidal_common::ImageInfo;
use serde::Deserialize;
use tokio::process::Command;
use uuid::Uuid;

pub const OVMF_CODE: &str = "/usr/share/OVMF/OVMF_CODE_4M.fd";
pub const OVMF_VARS: &str = "/usr/share/OVMF/OVMF_VARS_4M.fd";

const GIB: u64 = 1 << 30;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("qemu-img falló ({status}): {stderr}")]
    QemuImg {
        status: std::process::ExitStatus,
        stderr: String,
    },
    #[error("salida de qemu-img no válida: {0}")]
    Json(#[from] serde_json::Error),
    #[error(
        "el disco pedido ({requested_gb} GiB) es menor que la imagen base ({base_bytes} bytes)"
    )]
    DiskTooSmall { requested_gb: u32, base_bytes: u64 },
}

#[derive(Debug, Deserialize)]
struct ImgInfo {
    #[serde(rename = "virtual-size")]
    virtual_size: u64,
}

async fn qemu_img(args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, StorageError> {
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

async fn virtual_size(path: &Path) -> Result<u64, StorageError> {
    let out = qemu_img(&["info".as_ref(), "--output=json".as_ref(), path.as_os_str()]).await?;
    Ok(serde_json::from_slice::<ImgInfo>(&out)?.virtual_size)
}

/// Lista `images/*.qcow2`; el tamaño es el virtual.
pub async fn list_images(data_dir: &Path) -> Result<Vec<ImageInfo>, StorageError> {
    let mut dir = match tokio::fs::read_dir(data_dir.join("images")).await {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut images = vec![];
    while let Some(entry) = dir.next_entry().await? {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "qcow2")
            && let Some(name) = path.file_stem().and_then(|s| s.to_str())
        {
            let size_bytes = virtual_size(&path).await?;
            images.push(ImageInfo {
                name: name.to_owned(),
                path,
                size_bytes,
            });
        }
    }
    images.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(images)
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

pub fn instance_dir(data_dir: &Path, id: Uuid) -> PathBuf {
    data_dir.join("instances").join(id.to_string())
}

/// Borra `instances/<id>`; si no existe no es un error.
pub async fn remove_instance_dir(data_dir: &Path, id: Uuid) -> Result<(), StorageError> {
    match tokio::fs::remove_dir_all(instance_dir(data_dir, id)).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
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
}
