//! Copias de seguridad en un bucket S3 (docs/fase42-plan.md): se hacen en una carpeta temporal del
//! nodo y se suben con `rclone`; para usarlas, se bajan a otra.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use nidal_common::{ImageError, Limit, Progress, S3Store};
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::backup::{backups_dir, files, is_backup_file};
use crate::storage::{StorageError, ensure_space, ignore_missing, qemu_img, virtual_size};

/// Carpeta temporal que se borra al soltarla. Contiene `.part-` (la limpia `cleanup_partials`).
pub struct Spool(pub PathBuf);

impl Spool {
    pub fn new(data_dir: &Path) -> std::io::Result<Self> {
        let dir = backups_dir(data_dir);
        std::fs::create_dir_all(&dir)?;
        let dir = dir.join(format!(".s3.part-{}", Uuid::new_v4()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Spool(dir))
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Carpeta del bucket donde van las copias, para `rclone`.
fn remote(s3: &S3Store) -> String {
    let t = &s3.target;
    format!(":s3:{}/{}", t.bucket, t.prefix)
}

/// Ejecuta `rclone` con las claves de `s3` en el entorno y `input` en su entrada; devuelve su salida.
async fn rclone(
    s3: &S3Store,
    args: &[&str],
    input: &str,
    progress: Option<&mpsc::Sender<Progress>>,
) -> Result<Vec<u8>, StorageError> {
    let t = &s3.target;
    let aws = t.endpoint.trim_end_matches('/').ends_with(".amazonaws.com");
    let mut cmd = Command::new("rclone");
    cmd.args(args)
        .args(["--use-json-log", "--stats=1s", "--stats-log-level=NOTICE"])
        .arg("--contimeout=15s")
        .env("RCLONE_CONFIG", "/dev/null")
        .env("RCLONE_S3_PROVIDER", if aws { "AWS" } else { "Other" })
        .env("RCLONE_S3_ENDPOINT", &t.endpoint)
        .env("RCLONE_S3_REGION", &t.region)
        .env("RCLONE_S3_ACCESS_KEY_ID", &t.access_key)
        .env("RCLONE_S3_SECRET_ACCESS_KEY", &s3.secret_key)
        .env("RCLONE_S3_NO_CHECK_BUCKET", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if aws {
        // Los buckets de AWS con las ACL desactivadas, lo normal, no admiten otra.
        cmd.env("RCLONE_S3_ACL", "bucket-owner-full-control");
    }
    if let Some(p) = nidal_common::proxy_for(&t.endpoint).await
        && let Ok(url) = p.url()
    {
        cmd.env("HTTPS_PROXY", &url)
            .env("HTTP_PROXY", &url)
            .env("NO_PROXY", "");
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| StorageError::S3(format!("no se pudo ejecutar rclone: {e}")))?;
    let (Some(mut stdin), Some(mut stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(std::io::Error::other("rclone sin tuberías").into());
    };
    // Si termina antes de leerla, el motivo lo da su salida de error.
    let _ = stdin.write_all(input.as_bytes()).await;
    drop(stdin);
    let mut out = vec![];
    let log = async {
        let (mut lines, mut why, mut last) = (BufReader::new(stderr).lines(), String::new(), 0);
        while let Some(line) = lines.next_line().await? {
            match log_line(&line) {
                Log::Error(e) => why = e,
                Log::Percent(p) if p != last => {
                    last = p;
                    if let Some(tx) = progress {
                        let _ = tx.send(Progress::Percent(p)).await;
                    }
                }
                _ => {}
            }
        }
        std::io::Result::Ok(why)
    };
    let (why, read) = tokio::join!(log, stdout.read_to_end(&mut out));
    read?;
    let why = why?;
    if !child.wait().await?.success() {
        let (endpoint, bucket) = (&t.endpoint, &t.bucket);
        return Err(StorageError::S3(format!(
            "bucket {bucket} de {endpoint}: {why}"
        )));
    }
    Ok(out)
}

#[derive(Debug, PartialEq)]
enum Log {
    Error(String),
    Percent(u8),
    Other,
}

/// Una línea de la salida de error de `rclone --use-json-log`; los fallos fatales van sin JSON.
fn log_line(line: &str) -> Log {
    let first = |s: &str| s.lines().next().unwrap_or_default().trim().to_owned();
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        // `<fecha> Failed to <orden>: <motivo>`; las líneas que siguen no lo explican.
        let why = line.split_once(" Failed to ").map(|(_, why)| why);
        return why.map_or(Log::Other, |why| {
            Log::Error(first(why.split_once(": ").map_or(why, |(_, why)| why)))
        });
    };
    if matches!(v["level"].as_str(), Some("error" | "critical" | "fatal")) {
        return Log::Error(first(v["msg"].as_str().unwrap_or_default()));
    }
    let n = |k: &str| v["stats"][k].as_u64();
    match (n("bytes"), n("totalBytes")) {
        (Some(done), Some(total)) if total > 0 => Log::Percent((done * 100 / total).min(100) as u8),
        _ => Log::Other,
    }
}

/// Comprueba que se puede escribir y borrar en el almacén.
pub async fn check(s3: &S3Store) -> Result<(), StorageError> {
    let file = format!(
        "{}/.nidal-{}",
        remote(s3).trim_end_matches('/'),
        Uuid::new_v4()
    );
    let quick = ["--retries=1", "--low-level-retries=2"];
    let r = tokio::time::timeout(Duration::from_secs(60), async {
        rclone(s3, &["rcat", &file, quick[0], quick[1]], "nidal", None).await?;
        rclone(s3, &["deletefile", &file, quick[0], quick[1]], "", None).await
    });
    match r.await {
        Ok(r) => r.map(drop),
        Err(_) => Err(StorageError::S3(format!(
            "{} no responde",
            s3.target.endpoint
        ))),
    }
}

/// Sin unidad, rclone lo toma por KiB.
fn bwlimit(limit: Limit) -> String {
    format!("--bwlimit={}B", limit.unwrap_or(0))
}

const ONLY: [&str; 2] = ["--files-from-raw", "-"];

#[derive(Deserialize)]
struct Size {
    count: usize,
    bytes: u64,
}

async fn size(s3: &S3Store, names: &[String]) -> Result<Size, StorageError> {
    let args = ["size", "--json", &remote(s3), ONLY[0], ONLY[1]];
    Ok(serde_json::from_slice(
        &rclone(s3, &args, &names.join("\n"), None).await?,
    )?)
}

/// ¿Están todos estos ficheros en el almacén?
pub async fn all_there(s3: &S3Store, names: &[String]) -> Result<bool, StorageError> {
    Ok(size(s3, names).await?.count == names.len())
}

/// Sube los ficheros de la copia `file` que hay en `dir`. Si falla o se cancela, borra lo subido.
pub async fn upload(
    s3: &S3Store,
    dir: &Path,
    file: &str,
    limit: Limit,
    progress: &mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    struct Undo(Option<(S3Store, String)>);
    impl Drop for Undo {
        fn drop(&mut self) {
            if let Some((s3, file)) = self.0.take() {
                tokio::spawn(async move {
                    if let Err(e) = delete(&s3, &file).await {
                        tracing::warn!("no se borró lo que se subió de la copia {file}: {e}");
                    }
                });
            }
        }
    }
    let mut names = files(file);
    names.retain(|n| dir.join(n).exists());
    let mut undo = Undo(Some((s3.clone(), file.to_owned())));
    let args = [
        "copy",
        &dir.to_string_lossy(),
        &remote(s3),
        ONLY[0],
        ONLY[1],
        &bwlimit(limit),
    ];
    rclone(s3, &args, &names.join("\n"), Some(progress)).await?;
    undo.0 = None;
    Ok(())
}

/// Borra los ficheros de una copia; si no existen no es un error.
pub async fn delete(s3: &S3Store, file: &str) -> Result<(), StorageError> {
    if !is_backup_file(file) {
        return Err(ImageError::InvalidName.into());
    }
    let args = ["delete", &remote(s3), ONLY[0], ONLY[1]];
    rclone(s3, &args, &files(file).join("\n"), None).await?;
    Ok(())
}

/// Baja a `dir` los ficheros `names` que existan. Con `chain`, también las copias en las que se
/// apoyan; si no, deja en su lugar un qcow2 vacío, que basta para abrirlos.
pub async fn download(
    s3: &S3Store,
    dir: &Path,
    mut names: Vec<String>,
    chain: bool,
    limit: Limit,
    progress: &mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    while !names.is_empty() {
        ensure_space(dir, size(s3, &names).await?.bytes).await?;
        let args = [
            "copy",
            &remote(s3),
            &dir.to_string_lossy(),
            ONLY[0],
            ONLY[1],
            &bwlimit(limit),
        ];
        rclone(s3, &args, &names.join("\n"), Some(progress)).await?;
        let mut bases = vec![];
        for name in names.iter().filter(|n| is_backup_file(n)) {
            let path = dir.join(name);
            // Uno que falta lo echará de menos quien lo use.
            if !path.exists() {
                continue;
            }
            let Some(base) = backing(&path).await? else {
                continue;
            };
            if dir.join(&base).exists() || bases.contains(&base) {
                continue;
            }
            if chain {
                bases.push(base);
            } else {
                stub(&dir.join(base), virtual_size(&path).await?).await?;
            }
        }
        names = bases;
    }
    Ok(())
}

/// Copia en la que se apoya la del fichero `path`. `ImageError::BadDisk` si no es un qcow2 o lee
/// cualquier otro fichero: quien pueda escribir en el almacén no debe poder leer los del nodo.
pub(crate) async fn backing(path: &Path) -> Result<Option<String>, StorageError> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let bad = |why: &str| StorageError::from(ImageError::BadDisk(format!("{name}: {why}")));
    let args = ["info", "-f", "qcow2", "--output=json"].map(<_ as AsRef<std::ffi::OsStr>>::as_ref);
    let info = match qemu_img(&[&args[..], &[path.as_os_str()]].concat()).await {
        Err(StorageError::QemuImg { stderr, .. }) => {
            return Err(bad(stderr.lines().next().unwrap_or("no es un qcow2")));
        }
        r => r?,
    };
    let info: Value = serde_json::from_slice(&info)?;
    if info["format-specific"]["data"].get("data-file").is_some() {
        return Err(bad("guarda los datos en un fichero aparte"));
    }
    match info.get("backing-filename").map(Value::as_str) {
        None => Ok(None),
        Some(Some(base)) if is_backup_file(base) => Ok(Some(base.to_owned())),
        _ => Err(bad("se apoya en un fichero que no es una copia")),
    }
}

/// qcow2 vacío que hace las veces de una copia que está en el bucket.
async fn stub(path: &Path, size: u64) -> Result<(), StorageError> {
    let args = ["create", "-q", "-f", "qcow2"].map(<_ as AsRef<std::ffi::OsStr>>::as_ref);
    let size = size.to_string();
    qemu_img(&[&args[..], &[path.as_os_str(), size.as_ref()]].concat()).await?;
    Ok(())
}

/// Copia a `spool` los sustitutos de los discos de la copia `base` que haya en `bases`.
pub async fn use_bases(bases: &Path, spool: &Path, base: &str) -> Result<(), StorageError> {
    for name in files(base) {
        ignore_missing(
            tokio::fs::copy(bases.join(&name), spool.join(&name))
                .await
                .map(drop),
        )?;
    }
    Ok(())
}

/// Deja en `bases` solo los sustitutos de los discos de la copia `file` de `spool`: en ellos se
/// apoyará la siguiente.
pub async fn keep_bases(spool: &Path, bases: &Path, file: &str) -> Result<(), StorageError> {
    ignore_missing(tokio::fs::remove_dir_all(bases).await)?;
    tokio::fs::create_dir_all(bases).await?;
    for name in files(file).iter().filter(|n| is_backup_file(n)) {
        let disk = spool.join(name);
        if disk.exists() {
            stub(&bases.join(name), virtual_size(&disk).await?).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_log_of_rclone() {
        let stats =
            r#"{"level":"warning","msg":"\nTransferred","stats":{"bytes":25,"totalBytes":100}}"#;
        assert_eq!(log_line(stats), Log::Percent(25));
        let empty = r#"{"level":"warning","stats":{"bytes":0,"totalBytes":0}}"#;
        assert_eq!(log_line(empty), Log::Other);
        let error = r#"{"level":"error","msg":"SignatureDoesNotMatch: mal\n\tstatus code: 403"}"#;
        assert_eq!(
            log_line(error),
            Log::Error("SignatureDoesNotMatch: mal".into())
        );
        let fatal = "2026/12/23 02:47:09 Failed to copy: NoSuchBucket: no";
        assert_eq!(log_line(fatal), Log::Error("NoSuchBucket: no".into()));
        assert_eq!(log_line("\tstatus code: 403, request id: "), Log::Other);
    }

    #[tokio::test]
    async fn downloaded_disks_only_read_other_backups() {
        if std::process::Command::new("qemu-img")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("sin qemu-img: test omitido");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = |n: &str| tmp.path().join(n);
        stub(&path("base.qcow2"), 1 << 20).await.unwrap();
        assert_eq!(backing(&path("base.qcow2")).await.unwrap(), None);
        let on = async |base: &str, opts: &str| {
            let args = ["create", "-q", "-u", "-f", "qcow2", "-F", "qcow2", "-b"];
            let top = path("top.qcow2");
            let mut all: Vec<&std::ffi::OsStr> = args.map(<_ as AsRef<_>>::as_ref).to_vec();
            all.push(base.as_ref());
            if !opts.is_empty() {
                all.extend(["-o", opts].map(<_ as AsRef<std::ffi::OsStr>>::as_ref));
            }
            all.extend([top.as_os_str(), "1M".as_ref()]);
            qemu_img(&all).await.unwrap();
            backing(&top).await
        };
        assert_eq!(
            on("base.qcow2", "").await.unwrap().as_deref(),
            Some("base.qcow2")
        );
        let is_bad = |r| {
            matches!(
                r,
                Err::<Option<String>, _>(StorageError::Image(ImageError::BadDisk(_)))
            )
        };
        assert!(is_bad(on("/etc/shadow", "").await));
        assert!(is_bad(on("../base.qcow2", "").await));
        let data = format!("data_file={}", path("datos").display());
        assert!(is_bad(on("base.qcow2", &data).await));
        std::fs::write(path("raw.qcow2"), vec![0; 4096]).unwrap();
        assert!(is_bad(backing(&path("raw.qcow2")).await));
    }
}
