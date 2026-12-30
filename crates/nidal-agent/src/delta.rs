//! En qué bloques se diferencian un disco y su réplica en otro nodo, sin llevar ninguno de los dos entero
//! (docs/fase58-plan.md): el destino da la huella de cada bloque y el origen manda los que no coinciden.
//!
//! Los qcow2 se leen y se escriben con `qemu-nbd`, por un socket privado.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use nidal_common::Progress;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader, BufWriter};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

use crate::storage::{StorageError, ensure_space, qemu_img, virtual_size};

const BLOCK: u64 = 256 << 10;
/// La de un bloque de ceros, que no se calcula: casi todos los de un disco medio vacío.
const ZERO: Sum = [0; 32];
type Sum = [u8; 32];
static ZEROS: [u8; BLOCK as usize] = [0; BLOCK as usize];

fn bad(what: &str) -> StorageError {
    std::io::Error::other(format!("qemu-nbd: {what}")).into()
}

/// Un qcow2 abierto con `qemu-nbd`, que acaba al soltarlo.
struct Nbd {
    qemu: Child,
    sock: UnixStream,
    size: u64,
}

impl Nbd {
    async fn open(disk: &Path, write: bool) -> Result<Nbd, StorageError> {
        let path = disk.with_extension("nbd");
        let _ = tokio::fs::remove_file(&path).await;
        let mut cmd = Command::new("qemu-nbd");
        cmd.args(["-f", "qcow2", "-k"]).arg(&path);
        if !write {
            cmd.arg("-r");
        }
        let mut qemu = cmd
            .arg(disk)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut tries = 0;
        let mut sock = loop {
            if let Ok(sock) = UnixStream::connect(&path).await {
                break sock;
            }
            if qemu.try_wait()?.is_some() || tries == 200 {
                let _ = qemu.start_kill();
                let out = qemu.wait_with_output().await?;
                return Err(bad(String::from_utf8_lossy(&out.stderr).trim()));
            }
            tries += 1;
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let _ = tokio::fs::remove_file(&path).await;
        // Saludo «fixed newstyle» y la única exportación, sin nombre.
        let mut hello = [0; 18];
        sock.read_exact(&mut hello).await?;
        if &hello[..16] != b"NBDMAGICIHAVEOPT" || hello[17] & 3 != 3 {
            return Err(bad("saludo desconocido"));
        }
        sock.write_u32(3).await?;
        sock.write_all(b"IHAVEOPT\0\0\0\x01\0\0\0\0").await?;
        let size = sock.read_u64().await?;
        sock.read_u16().await?;
        Ok(Nbd { qemu, sock, size })
    }

    async fn ask(&mut self, kind: u16, at: u64, len: u32, data: &[u8]) -> Result<(), StorageError> {
        let mut req = Vec::with_capacity(28);
        req.extend(0x2560_9513_u32.to_be_bytes());
        req.extend(0_u16.to_be_bytes());
        req.extend(kind.to_be_bytes());
        req.extend(0_u64.to_be_bytes());
        req.extend(at.to_be_bytes());
        req.extend(len.to_be_bytes());
        self.sock.write_all(&req).await?;
        self.sock.write_all(data).await?;
        let mut reply = [0; 16];
        self.sock.read_exact(&mut reply).await?;
        match reply {
            [0x67, 0x44, 0x66, 0x98, 0, 0, 0, 0, ..] => Ok(()),
            _ => Err(bad("error al leer o escribir el disco")),
        }
    }

    async fn read(&mut self, at: u64, buf: &mut [u8]) -> Result<(), StorageError> {
        self.ask(0, at, buf.len() as u32, &[]).await?;
        self.sock.read_exact(buf).await?;
        Ok(())
    }

    async fn write(&mut self, at: u64, data: &[u8]) -> Result<(), StorageError> {
        self.ask(1, at, data.len() as u32, data).await
    }

    /// Lleva todo al disco y espera a que QEMU cierre el fichero.
    async fn close(mut self) -> Result<(), StorageError> {
        self.ask(3, 0, 0, &[]).await?;
        drop(self.sock);
        match self.qemu.wait().await?.success() {
            true => Ok(()),
            false => Err(bad("no cerró bien el disco")),
        }
    }
}

#[derive(Deserialize)]
struct Extent {
    start: u64,
    length: u64,
    zero: bool,
}

/// Recorre un disco dando la huella de cada bloque.
struct Blocks {
    disk: Nbd,
    /// Lo que no son ceros, en orden.
    extents: std::iter::Peekable<std::vec::IntoIter<Extent>>,
    at: u64,
    buf: Vec<u8>,
}

impl Blocks {
    async fn open(path: &Path) -> Result<Blocks, StorageError> {
        let args = ["map", "-f", "qcow2", "--output=json"].map(OsStr::new);
        let map = qemu_img(&[&args[..], &[path.as_os_str()]].concat()).await?;
        let mut extents: Vec<Extent> = serde_json::from_slice(&map)?;
        extents.retain(|e| !e.zero);
        Ok(Blocks {
            disk: Nbd::open(path, false).await?,
            extents: extents.into_iter().peekable(),
            at: 0,
            buf: vec![],
        })
    }

    /// Dónde empieza el siguiente bloque y su huella; su contenido queda en `buf`.
    async fn next(&mut self) -> Result<Option<(u64, Sum)>, StorageError> {
        let at = self.at;
        if at >= self.disk.size {
            return Ok(None);
        }
        self.at += BLOCK;
        let len = BLOCK.min(self.disk.size - at) as usize;
        self.buf.clear();
        self.buf.extend_from_slice(&ZEROS[..len]);
        while self.extents.next_if(|e| e.start + e.length <= at).is_some() {}
        if self.extents.peek().is_none_or(|e| e.start >= self.at) {
            return Ok(Some((at, ZERO)));
        }
        self.disk.read(at, &mut self.buf).await?;
        if self.buf == ZEROS[..self.buf.len()] {
            return Ok(Some((at, ZERO)));
        }
        Ok(Some((at, Sha256::digest(&self.buf).into())))
    }
}

/// Escribe en `out` la huella de cada bloque de `disk`.
pub(crate) async fn sums(
    disk: &Path,
    out: &Path,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let mut blocks = Blocks::open(disk).await?;
    let mut out = BufWriter::new(tokio::fs::File::create(out).await?);
    let mut last = 0;
    while let Some((at, sum)) = blocks.next().await? {
        out.write_all(&sum).await?;
        report(at, blocks.disk.size, &mut last, &progress).await;
    }
    Ok(out.flush().await?)
}

/// Crea en `out` un qcow2 solo con los bloques de `disk` cuya huella no es la de `sums`. Lo que falte en
/// `sums`, de un disco que ha crecido, eran ceros.
pub(crate) async fn reduce(
    disk: &Path,
    sums: &Path,
    out: &Path,
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let size = virtual_size(disk).await?.to_string();
    let args = ["create", "-q", "-f", "qcow2"].map(OsStr::new);
    qemu_img(&[&args[..], &[out.as_os_str(), size.as_ref()]].concat()).await?;
    let dir = out.parent().unwrap_or(out);
    let mut blocks = Blocks::open(disk).await?;
    let mut new = Nbd::open(out, true).await?;
    let mut sums = BufReader::new(tokio::fs::File::open(sums).await?);
    let (mut last, mut ended) = (0, false);
    while let Some((at, sum)) = blocks.next().await? {
        let mut old = ZERO;
        if !ended && let Err(e) = sums.read_exact(&mut old).await {
            if e.kind() != std::io::ErrorKind::UnexpectedEof {
                return Err(e.into());
            }
            (old, ended) = (ZERO, true);
        }
        if sum != old {
            new.write(at, &blocks.buf).await?;
        }
        if report(at, blocks.disk.size, &mut last, &progress).await {
            ensure_space(dir, 0).await?;
        }
    }
    new.close().await
}

/// Informa del avance; `true` si ha cambiado.
async fn report(at: u64, size: u64, last: &mut u8, progress: &mpsc::Sender<Progress>) -> bool {
    let pct = (at.saturating_mul(100) / size.max(1)) as u8;
    if pct == *last {
        return false;
    }
    *last = pct;
    let _ = progress.send(Progress::Percent(pct)).await;
    true
}
