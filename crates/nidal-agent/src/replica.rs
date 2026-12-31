//! Réplica de los discos de una VM en otro nodo (docs/fase58-plan.md).
//!
//! El origen exporta a `replicas/out-<id>/` los discos enteros o, si QEMU sabe qué cambió desde la
//! réplica anterior, solo eso. El control lo lleva a `replicas/<id>/in/` en el destino, que lo vuelca
//! sobre lo que ya tenía. Cada réplica tiene una marca: la siguiente dice de cuál parte.

use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use nidal_common::{
    BackupChain, MAX_DATA_DISKS, Progress, ReplicaDisk, ReplicaManifest, VM_STATE_FILES, is_vm_file,
};
use sha2::{Digest, Sha256};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::backup::{self, What, copy_to_temps, drop_bitmaps, phase};
use crate::delta;
use crate::qmp::Qmp;
use crate::storage::{
    StorageError, convert, copy_state, ignore_missing, instance_dir, qemu_img, sync,
};

/// Lo último que se escribe en cada carpeta: dice qué réplica es y qué ficheros tiene.
const MANIFEST: &str = ReplicaManifest::FILE;
/// Recibido entero y pendiente de volcar. Renombrar `in` a esta carpeta es el punto sin vuelta atrás.
const READY: &str = "ready";
const IN: &str = "in";

fn error(message: impl Into<String>) -> StorageError {
    std::io::Error::other(message.into()).into()
}

fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("replicas")
}

fn out_dir(data_dir: &Path, id: Uuid) -> PathBuf {
    root(data_dir).join(format!("out-{id}"))
}

fn replica_dir(data_dir: &Path, id: Uuid) -> PathBuf {
    root(data_dir).join(id.to_string())
}

fn disk_name(slot: u8) -> String {
    format!("disk{slot}.qcow2")
}

/// Crea la carpeta, que solo lee root: lleva las claves del TPM.
async fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut new = tokio::fs::DirBuilder::new();
    new.recursive(true).mode(0o700).create(dir).await
}

async fn remove_dir(dir: &Path) -> Result<(), StorageError> {
    ignore_missing(tokio::fs::remove_dir_all(dir).await)
}

/// Los mapas de cambios de las réplicas se llaman como los de una tarea de copias, la nula.
fn chain(base: Option<Uuid>) -> BackupChain {
    BackupChain {
        job: Uuid::nil(),
        base: base.map(|b| b.to_string()),
    }
}

/// Marca de una VM apagada: la misma mientras nadie toque sus ficheros.
async fn stopped_mark(vm: &Path, files: &[String]) -> Result<Uuid, StorageError> {
    let mut hash = Sha256::new();
    for file in files {
        let m = tokio::fs::metadata(vm.join(file)).await?;
        let (ino, len, at) = (m.ino(), m.len(), (m.mtime(), m.mtime_nsec()));
        hash.update(format!("{file} {ino} {len} {at:?}\n"));
    }
    let mut mark = [0; 16];
    mark.copy_from_slice(&hash.finalize()[..16]);
    Ok(Uuid::from_bytes(mark))
}

/// Prepara en `replicas/out-<id>/` lo que le falta a un destino que tiene la réplica `base`, y
/// devuelve lo que ocupa. Con la VM apagada y sin cambios desde `base` no prepara nada: 0. `live` es el
/// QMP y el socket del Guest Agent de una VM en marcha.
pub(crate) async fn export(
    data_dir: &Path,
    id: Uuid,
    slots: &[u8],
    base: Option<Uuid>,
    live: Option<(&mut Qmp<UnixStream>, &Path)>,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    let (vm, out) = (instance_dir(data_dir, id), out_dir(data_dir, id));
    if crate::lvm::pool_of(&vm).await?.is_some() || vm.is_symlink() {
        return Err(error(
            "solo se replican las VMs con los discos en la carpeta local del nodo",
        ));
    }
    remove_dir(&out).await?;
    let state: Vec<String> = VM_STATE_FILES
        .into_iter()
        .filter(|f| vm.join(f).exists())
        .map(str::to_owned)
        .collect();
    let done = async {
        let (mark, disks) = match live {
            Some((qmp, qga)) => {
                private_dir(&out).await?;
                for file in &state {
                    copy_state(&vm.join(file), &out.join(file)).await?;
                }
                let mark = Uuid::new_v4();
                let disks = export_live(&out, slots, base, mark, qmp, qga, &progress).await?;
                (mark, disks)
            }
            None => {
                let disks = slots.iter().copied().map(disk_name);
                let files: Vec<_> = disks.chain(state.clone()).collect();
                let mark = stopped_mark(&vm, &files).await?;
                if base == Some(mark) {
                    return Ok(0);
                }
                private_dir(&out).await?;
                for file in &state {
                    copy_state(&vm.join(file), &out.join(file)).await?;
                }
                let mut disks = vec![];
                for (i, &slot) in slots.iter().enumerate() {
                    let (src, dst) = (vm.join(disk_name(slot)), out.join(disk_name(slot)));
                    let args = [
                        OsStr::new("-O"),
                        "qcow2".as_ref(),
                        src.as_ref(),
                        dst.as_ref(),
                    ];
                    let (from, to) = (i * 100 / slots.len(), (i + 1) * 100 / slots.len());
                    convert(&args, None, phase(&progress, from as u8, to as u8)).await?;
                    disks.push(ReplicaDisk { slot, full: true });
                }
                (mark, disks)
            }
        };
        let manifest = ReplicaManifest {
            mark,
            base: base.filter(|_| disks.iter().any(|d| !d.full)),
            disks,
            state,
        };
        let mut size = 0;
        for file in manifest.files() {
            size += tokio::fs::metadata(out.join(file)).await?.len();
        }
        tokio::fs::write(out.join(MANIFEST), serde_json::to_vec(&manifest)?).await?;
        Ok(size)
    }
    .await;
    if done.is_err() {
        remove_dir(&out).await?;
    }
    done
}

async fn export_live(
    out: &Path,
    slots: &[u8],
    base: Option<Uuid>,
    mark: Uuid,
    qmp: &mut Qmp<UnixStream>,
    qga: &Path,
    progress: &mpsc::Sender<Progress>,
) -> Result<Vec<ReplicaDisk>, StorageError> {
    // Los de réplicas que no llegaron: el destino sigue en `base`.
    forget(qmp, base).await?;
    let (chain, mark) = (chain(base), mark.to_string());
    let devices: Vec<_> = slots.iter().map(|slot| format!("disk{slot}")).collect();
    let what = What::Since(&chain, &mark);
    let prefix = "nidal-replica";
    let copied = copy_to_temps(out, qmp, qga, &devices, prefix, what, None, progress).await;
    if copied.is_err() {
        let _ = forget(qmp, base).await;
    }
    let mut disks = vec![];
    for (&slot, (tmp, known)) in slots.iter().zip(copied?) {
        tokio::fs::rename(&tmp.0, out.join(disk_name(slot))).await?;
        let full = known.is_none();
        disks.push(ReplicaDisk { slot, full });
    }
    Ok(disks)
}

/// QEMU deja de apuntar lo que cambia desde cualquier réplica que no sea `keep`.
pub(crate) async fn forget(
    qmp: &mut Qmp<UnixStream>,
    keep: Option<Uuid>,
) -> Result<(), StorageError> {
    let kept = keep.map(|mark| backup::bitmap(&chain(None), &mark.to_string()));
    drop_bitmaps(qmp, &chain(None), |name| Some(name) != kept.as_deref())
        .await
        .map_err(|e| error(e.to_string()))
}

/// Borra lo exportado: ya llegó, o no va a llegar.
pub(crate) async fn remove_export(data_dir: &Path, id: Uuid) -> Result<(), StorageError> {
    remove_dir(&out_dir(data_dir, id)).await
}

/// Las huellas de los bloques de `diskN.qcow2`.
fn sums_name(slot: u8) -> String {
    disk_name(slot) + ReplicaManifest::SUMS
}

/// Destino: deja en `replicas/out-<id>/`, para el origen, las huellas de sus discos `slots`.
pub(crate) async fn sums(
    data_dir: &Path,
    id: Uuid,
    slots: &[u8],
    progress: mpsc::Sender<Progress>,
) -> Result<(), StorageError> {
    let (dir, out) = (replica_dir(data_dir, id), out_dir(data_dir, id));
    settle(&dir).await?;
    remove_dir(&out).await?;
    private_dir(&out).await?;
    for &slot in slots {
        let disk = dir.join(disk_name(slot));
        delta::sums(&disk, &out.join(sums_name(slot)), progress.clone()).await?;
    }
    Ok(())
}

/// Origen: con las huellas recibidas de la réplica `base`, deja en los discos exportados enteros solo los
/// bloques distintos. Devuelve lo que ocupa ahora lo exportado.
pub(crate) async fn reduce(
    data_dir: &Path,
    id: Uuid,
    base: Uuid,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, StorageError> {
    let (out, here) = (out_dir(data_dir, id), replica_dir(data_dir, id));
    let mut manifest = read_manifest(&out)
        .await?
        .ok_or_else(|| error("no hay ninguna réplica preparada"))?;
    for disk in manifest.disks.iter_mut().filter(|d| d.full) {
        let sums = here.join(IN).join(sums_name(disk.slot));
        if !sums.exists() {
            continue;
        }
        let whole = out.join(disk_name(disk.slot));
        let less = out.join(format!("less{}.qcow2", disk.slot));
        delta::reduce(&whole, &sums, &less, progress.clone()).await?;
        tokio::fs::rename(&less, &whole).await?;
        disk.full = false;
        manifest.base = Some(base);
    }
    remove_dir(&here.join(IN)).await?;
    // Solo si no guardaba nada más.
    let _ = tokio::fs::remove_dir(&here).await;
    tokio::fs::write(out.join(MANIFEST), serde_json::to_vec(&manifest)?).await?;
    let mut size = 0;
    for file in manifest.files() {
        size += tokio::fs::metadata(out.join(file)).await?.len();
    }
    Ok(size)
}

fn check_file(file: &str) -> Result<(), StorageError> {
    let sums = file.strip_suffix(ReplicaManifest::SUMS);
    let sums = sums.is_some_and(|f| f.ends_with(".qcow2") && is_vm_file(f));
    if file == MANIFEST || sums || is_vm_file(file) {
        Ok(())
    } else {
        Err(error(format!("fichero de réplica no válido: {file:?}")))
    }
}

/// Abre uno de los ficheros exportados.
pub(crate) async fn open(
    data_dir: &Path,
    id: Uuid,
    file: &str,
) -> Result<(u64, tokio::fs::File), StorageError> {
    check_file(file)?;
    let f = tokio::fs::File::open(out_dir(data_dir, id).join(file)).await?;
    Ok((f.metadata().await?.len(), f))
}

/// Carpeta del destino donde se recibe `file`.
pub(crate) async fn incoming(
    data_dir: &Path,
    id: Uuid,
    file: &str,
) -> Result<PathBuf, StorageError> {
    check_file(file)?;
    let dir = replica_dir(data_dir, id).join(IN);
    private_dir(&dir).await?;
    Ok(dir)
}

async fn read_manifest(dir: &Path) -> Result<Option<ReplicaManifest>, StorageError> {
    match tokio::fs::read(dir.join(MANIFEST)).await {
        Ok(json) => Ok(Some(serde_json::from_slice(&json)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Marca de la réplica que hay en este nodo; sin ella, o si le falta un fichero, `None`.
pub(crate) async fn mark(data_dir: &Path, id: Uuid) -> Result<Option<Uuid>, StorageError> {
    let dir = replica_dir(data_dir, id);
    if let Some(ready) = read_manifest(&dir.join(READY)).await? {
        return Ok(Some(ready.mark));
    }
    let now = read_manifest(&dir).await?;
    let whole = |m: &ReplicaManifest| m.files().iter().all(|f| dir.join(f).exists());
    Ok(now.filter(whole).map(|m| m.mark))
}

/// Da por buena la réplica recibida en `in/`. Hasta que está todo comprobado, la buena es la anterior;
/// desde entonces, un corte no la rompe: se acaba de volcar en la siguiente llamada.
pub(crate) async fn apply(data_dir: &Path, id: Uuid) -> Result<(), StorageError> {
    accept(data_dir, id).await?;
    settle(&replica_dir(data_dir, id)).await
}

async fn accept(data_dir: &Path, id: Uuid) -> Result<(), StorageError> {
    let dir = replica_dir(data_dir, id);
    settle(&dir).await?;
    let new = dir.join(IN);
    let manifest = read_manifest(&new)
        .await?
        .ok_or_else(|| error("la réplica no ha llegado entera"))?;
    let partial = manifest.disks.iter().any(|d| !d.full);
    if partial && (manifest.base.is_none() || mark(data_dir, id).await? != manifest.base) {
        return Err(error(
            "los cambios recibidos no parten de la réplica que hay en este nodo",
        ));
    }
    for file in manifest.files() {
        check_file(&file)?;
        sync(&new.join(file)).await?;
    }
    for disk in manifest.disks.iter().filter(|d| !d.full) {
        let name = disk_name(disk.slot);
        let (under, over) = (format!("../{name}"), new.join(&name));
        let args = ["rebase", "-u", "-f", "qcow2", "-F", "qcow2", "-b", &under].map(OsStr::new);
        qemu_img(&[&args[..], &[over.as_os_str()]].concat()).await?;
        sync(&over).await?;
    }
    sync(&new.join(MANIFEST)).await?;
    sync(&new).await?;
    tokio::fs::rename(&new, dir.join(READY)).await?;
    sync(&dir).await
}

/// Acaba de volcar lo que haya en `ready/`. Cada paso se puede repetir.
async fn settle(dir: &Path) -> Result<(), StorageError> {
    let ready = dir.join(READY);
    let Some(manifest) = read_manifest(&ready).await? else {
        // Sin su manifiesto, que es lo último que se mueve, ya no queda nada que volcar.
        return remove_dir(&ready).await;
    };
    for disk in &manifest.disks {
        let name = disk_name(disk.slot);
        let (new, old) = (ready.join(&name), dir.join(&name));
        if !new.exists() {
            continue; // Volcado antes del corte.
        }
        if disk.full {
            tokio::fs::rename(&new, &old).await?;
            continue;
        }
        // -d: sin vaciar `new`, que se borra cuando lo volcado está en el disco.
        let args = ["commit", "-q", "-d", "-f", "qcow2"].map(OsStr::new);
        qemu_img(&[&args[..], &[new.as_os_str()]].concat()).await?;
        sync(&old).await?;
        tokio::fs::remove_file(&new).await?;
    }
    for file in &manifest.state {
        let new = ready.join(file);
        if new.exists() {
            tokio::fs::rename(new, dir.join(file)).await?;
        }
    }
    let files = manifest.files();
    let all = (0..=MAX_DATA_DISKS).map(disk_name);
    for file in all.chain(VM_STATE_FILES.map(str::to_owned)) {
        if !files.contains(&file) {
            ignore_missing(tokio::fs::remove_file(dir.join(file)).await)?;
        }
    }
    sync(dir).await?;
    tokio::fs::rename(ready.join(MANIFEST), dir.join(MANIFEST)).await?;
    sync(dir).await?;
    remove_dir(&ready).await
}

/// Convierte la réplica en la VM `id` de este nodo, apagada. Si aquí ya había una carpeta suya, la aparta.
pub(crate) async fn adopt(data_dir: &Path, id: Uuid) -> Result<(), StorageError> {
    let dir = replica_dir(data_dir, id);
    settle(&dir).await?;
    if mark(data_dir, id).await?.is_none() {
        return Err(error("este nodo no tiene una réplica entera de la VM"));
    }
    set_aside(data_dir, id).await?;
    remove_dir(&dir.join(IN)).await?;
    let vm = instance_dir(data_dir, id);
    let instances = vm.parent().unwrap_or(data_dir);
    tokio::fs::create_dir_all(instances).await?;
    tokio::fs::rename(&dir, &vm).await?;
    ignore_missing(tokio::fs::remove_file(vm.join(MANIFEST)).await)?;
    sync(instances).await
}

/// Borra la réplica; si no la hay no es un error.
pub(crate) async fn remove(data_dir: &Path, id: Uuid) -> Result<(), StorageError> {
    remove_dir(&replica_dir(data_dir, id)).await
}

/// Aparta la carpeta local de una VM apagada que ahora vive en otro nodo: `replaced/<id>-<n>`. Nunca borra
/// sus discos, que pueden tener lo que no llegó a la réplica.
pub(crate) async fn set_aside(data_dir: &Path, id: Uuid) -> Result<(), StorageError> {
    let vm = instance_dir(data_dir, id);
    if !vm.exists() {
        return Ok(());
    }
    let old = data_dir.join("replaced");
    private_dir(&old).await?;
    let mut names = (1..).map(|n| old.join(format!("{id}-{n}")));
    let to = names.find(|p| !p.exists()).unwrap_or_default();
    tokio::fs::rename(&vm, &to).await?;
    tracing::warn!(%id, "los discos de la VM se quedan en {}", to.display());
    sync(&old).await
}

/// Al arrancar el agente: lo que se estaba exportando o recibiendo ya no sirve.
pub(crate) async fn cleanup(data_dir: &Path) -> Result<(), StorageError> {
    let mut dirs = match tokio::fs::read_dir(root(data_dir)).await {
        Ok(dirs) => dirs,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    while let Some(d) = dirs.next_entry().await? {
        if d.file_name().to_string_lossy().starts_with("out-") {
            remove_dir(&d.path()).await?;
        } else {
            remove_dir(&d.path().join(IN)).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command};

    use serde_json::json;

    use super::*;

    struct Kill(Child);

    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn run(cmd: &str, args: &[&str]) -> bool {
        let out = Command::new(cmd).args(args).output().unwrap();
        if !out.status.success() {
            eprintln!("{cmd} {args:?}: {out:?}");
        }
        out.status.success()
    }

    fn progress() -> mpsc::Sender<Progress> {
        mpsc::channel(1).0
    }

    /// Lo que hace el control: llevar los ficheros de un nodo a otro, el manifiesto al final.
    async fn carry(src: &Path, dst: &Path, id: Uuid) -> ReplicaManifest {
        let m = read_manifest(&out_dir(src, id)).await.unwrap().unwrap();
        for file in m.files().iter().map(String::as_str).chain([MANIFEST]) {
            let (size, f) = open(src, id, file).await.unwrap();
            let dir = incoming(dst, id, file).await.unwrap();
            crate::storage::write_file(&dir, file, Box::new(f), size)
                .await
                .unwrap();
        }
        m
    }

    /// Con QEMU de verdad, sin KVM: entera, solo los cambios, un envío perdido, un corte al volcar y la VM apagada.
    #[tokio::test]
    async fn a_replica_follows_the_disks_of_a_vm() {
        if Command::new("qemu-system-x86_64")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("sin QEMU: test omitido");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (src, dst) = (tmp.path().join("a"), tmp.path().join("b"));
        let id = Uuid::new_v4();
        let vm = instance_dir(&src, id);
        std::fs::create_dir_all(&vm).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        let s = |p: &Path| p.to_str().unwrap().to_owned();
        let (base, d0, d1) = (
            s(&src.join("base")),
            s(&vm.join("disk0.qcow2")),
            s(&vm.join("disk1.qcow2")),
        );
        assert!(run(
            "qemu-img",
            &["create", "-q", "-f", "qcow2", &base, "64M"]
        ));
        assert!(run("qemu-io", &["-c", "write -P 1 0 8M", &base]));
        assert!(run(
            "qemu-img",
            &[
                "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", &base, &d0, "128M"
            ]
        ));
        assert!(run(
            "qemu-img",
            &["create", "-q", "-f", "qcow2", &d1, "64M"]
        ));
        std::fs::write(vm.join("tpm.state"), b"uno").unwrap();

        let sock = tmp.path().join("qmp");
        let mut cmd = Command::new("qemu-system-x86_64");
        cmd.args([
            "-machine",
            "none",
            "-nodefaults",
            "-display",
            "none",
            "-qmp",
        ])
        .arg(format!("unix:{},server=on,wait=off", sock.display()));
        for (i, d) in [&d0, &d1].iter().enumerate() {
            cmd.args([
                "-drive",
                &format!("if=none,id=disk{i},format=qcow2,discard=unmap,file={d}"),
            ]);
        }
        let mut qemu = Kill(cmd.spawn().unwrap());
        for _ in 0..100 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let mut qmp = Qmp::connect_unix(&sock).await.unwrap();
        let qga = tmp.path().join("no-hay");
        macro_rules! io {
            ($disk:literal, $($cmd:literal),+) => {$(
                let line = format!("qemu-io {} \"{}\"", $disk, $cmd);
                let out = qmp
                    .execute("human-monitor-command", Some(json!({ "command-line": line })))
                    .await
                    .unwrap();
                assert!(!out.to_string().contains("rror"), "{out}");
            )+};
        }
        macro_rules! export {
            ($base:expr) => {
                export(&src, id, &[0, 1], $base, Some((&mut qmp, &qga)), progress())
                    .await
                    .unwrap()
            };
        }
        let same = |dir: &Path| {
            ["disk0.qcow2", "disk1.qcow2"].iter().all(|d| {
                run(
                    "qemu-img",
                    &["compare", "-U", &s(&vm.join(d)), &s(&dir.join(d))],
                )
            })
        };
        let there = replica_dir(&dst, id);

        // La primera, entera.
        io!("disk0", "write -P 2 4M 8M", "write -P 3 100M 4M");
        io!("disk1", "write -P 4 0 16M");
        assert_eq!(mark(&dst, id).await.unwrap(), None);
        let first = export!(None);
        let m = carry(&src, &dst, id).await;
        assert!(m.base.is_none() && m.disks.iter().all(|d| d.full), "{m:?}");
        apply(&dst, id).await.unwrap();
        assert_eq!(mark(&dst, id).await.unwrap(), Some(m.mark));
        assert!(same(&there));

        // Solo lo que cambió, también lo que ahora son ceros: no puede reaparecer lo de antes.
        io!(
            "disk0",
            "write -P 5 20M 1M",
            "write -z 4M 2M",
            "write -z 0 1M",
            "discard 100M 1M",
            "flush"
        );
        std::fs::write(vm.join("tpm.state"), b"dos").unwrap();
        let second = export!(Some(m.mark));
        assert!(second < first / 4, "{second} de {first}");
        let m2 = carry(&src, &dst, id).await;
        assert!(
            m2.base == Some(m.mark) && m2.disks.iter().all(|d| !d.full),
            "{m2:?}"
        );
        apply(&dst, id).await.unwrap();
        assert!(same(&there));
        assert_eq!(std::fs::read(there.join("tpm.state")).unwrap(), b"dos");

        // Una que no llega: la siguiente lleva también lo suyo.
        io!("disk1", "write -P 6 1M 1M");
        export!(Some(m2.mark));
        io!("disk0", "write -P 7 60M 1M");
        export!(Some(m2.mark));
        let m3 = carry(&src, &dst, id).await;
        // Corte con un disco volcado y sin borrar, y el otro sin volcar.
        accept(&dst, id).await.unwrap();
        assert!(!same(&there));
        assert!(run(
            "qemu-img",
            &["commit", "-q", "-d", &s(&there.join("ready/disk0.qcow2"))]
        ));
        assert_eq!(mark(&dst, id).await.unwrap(), Some(m3.mark));
        settle(&there).await.unwrap();
        assert!(same(&there) && !there.join(READY).exists());
        // El destino la tiene: solo queda el mapa que parte de ella.
        forget(&mut qmp, Some(m3.mark)).await.unwrap();
        remove_export(&src, id).await.unwrap();
        let blocks = qmp.execute("query-block", None).await.unwrap().to_string();
        assert_eq!(blocks.matches("nidal-0000").count(), 2, "{blocks}");

        // Cambios sobre otra réplica: se rechazan y la que hay no se toca.
        io!("disk0", "write -P 8 70M 1M");
        export!(Some(m3.mark));
        carry(&src, &dst, id).await;
        let mut wrong = read_manifest(&there.join(IN)).await.unwrap().unwrap();
        wrong.base = Some(m.mark);
        std::fs::write(
            there.join(IN).join(MANIFEST),
            serde_json::to_vec(&wrong).unwrap(),
        )
        .unwrap();
        assert!(apply(&dst, id).await.is_err());
        assert_eq!(mark(&dst, id).await.unwrap(), Some(m3.mark));
        // Un disco más grande; después, una marca que QEMU no conoce y un disco menos.
        io!("disk0", "flush");
        qmp.execute(
            "block_resize",
            Some(json!({ "device": "disk0", "size": 256u64 << 20 })),
        )
        .await
        .unwrap();
        io!("disk0", "write -P 9 200M 1M");
        export!(Some(m3.mark));
        let m4 = carry(&src, &dst, id).await;
        apply(&dst, id).await.unwrap();
        assert!(same(&there), "{m4:?}");
        export(
            &src,
            id,
            &[0],
            Some(Uuid::new_v4()),
            Some((&mut qmp, &qga)),
            progress(),
        )
        .await
        .unwrap();
        let m5 = carry(&src, &dst, id).await;
        assert!(
            m5.disks
                == [ReplicaDisk {
                    slot: 0,
                    full: true
                }],
            "{m5:?}"
        );
        apply(&dst, id).await.unwrap();
        assert!(!there.join("disk1.qcow2").exists());

        // Apagada: entera una vez, y nada mientras no cambie.
        drop(qmp);
        qemu.0.kill().unwrap();
        qemu.0.wait().unwrap();
        let off = |base| export(&src, id, &[0, 1], base, None, progress());
        assert!(off(Some(m5.mark)).await.unwrap() > 0);
        let m6 = carry(&src, &dst, id).await;
        apply(&dst, id).await.unwrap();
        assert!(same(&there));
        assert_eq!(off(Some(m6.mark)).await.unwrap(), 0);
        assert!(!out_dir(&src, id).exists());
        assert!(run("qemu-io", &["-c", "write -P 1 0 1M", &d1]));
        assert!(off(Some(m6.mark)).await.unwrap() > 0);

        // Entera por estar apagada, pero con las huellas del destino viaja solo lo distinto: datos, ceros
        // donde había datos, y lo nuevo de un disco que ha crecido.
        assert!(run(
            "qemu-io",
            &[
                "-c",
                "write -P 3 5M 300k",
                "-c",
                "write -z 8M 1M",
                "-c",
                "discard 10M 1M",
                &d1
            ]
        ));
        assert!(run("qemu-img", &["resize", "-q", &d1, "80M"]));
        assert!(run("qemu-io", &["-c", "write -P 7 79M 1M", &d1]));
        let whole = off(Some(m6.mark)).await.unwrap();
        sums(&dst, id, &[0, 1], progress()).await.unwrap();
        for slot in [0, 1] {
            let (size, f) = open(&dst, id, &sums_name(slot)).await.unwrap();
            let dir = incoming(&src, id, &sums_name(slot)).await.unwrap();
            crate::storage::write_file(&dir, &sums_name(slot), Box::new(f), size)
                .await
                .unwrap();
        }
        let less = reduce(&src, id, m6.mark, progress()).await.unwrap();
        assert!(less < whole / 3, "{less} de {whole}");
        assert!(
            !replica_dir(&src, id).exists(),
            "las huellas ya no hacen falta"
        );
        let m7 = carry(&src, &dst, id).await;
        assert!(
            m7.base == Some(m6.mark) && m7.disks.iter().all(|d| !d.full),
            "{m7:?}"
        );
        apply(&dst, id).await.unwrap();
        assert!(same(&there));
        assert_eq!(off(Some(m7.mark)).await.unwrap(), 0);

        // Encender la réplica: es la VM del destino, y la carpeta que hubiera se aparta.
        std::fs::create_dir_all(instance_dir(&dst, id)).unwrap();
        std::fs::write(instance_dir(&dst, id).join("vieja"), b"").unwrap();
        adopt(&dst, id).await.unwrap();
        let now = instance_dir(&dst, id);
        assert!(now.join("disk1.qcow2").exists() && !now.join(MANIFEST).exists());
        assert!(dst.join(format!("replaced/{id}-1/vieja")).exists());
        assert!(adopt(&dst, id).await.is_err(), "ya no hay réplica");
        assert!(
            now.join("disk0.qcow2").exists(),
            "un segundo intento no aparta la VM"
        );
        cleanup(&src).await.unwrap();
        assert!(!out_dir(&src, id).exists());
        assert!(open(&src, id, "../x").await.is_err());
    }
}
