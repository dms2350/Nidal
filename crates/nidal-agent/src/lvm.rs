//! Discos en volúmenes finos de LVM (docs/fase41-plan.md): cada `diskN.qcow2` de la VM es un
//! enlace a un volumen `nidal-<vm>-<azar>` que lleva dentro el qcow2.

use std::ffi::OsStr;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use nidal_common::{ThinPool, is_thin_pool};
use serde::Deserialize;
use tokio::process::Command;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::storage::{StorageError, ignore_missing, sync};

/// En la carpeta de la VM: el pool donde nacen sus discos.
const POOL: &str = ".nidal-pool";
/// En la carpeta de la VM: tiene, o tuvo a medias, algún volumen.
const VOLUMES: &str = ".nidal-volumes";

/// Quitar un pool espera a que nadie esté creando volúmenes, y no deja empezar.
static VOLUMES_LOCK: RwLock<()> = RwLock::const_new(());

/// `host_info` no puede quedarse esperando a un disco que no contesta.
const LIST_TIMEOUT: Duration = Duration::from_secs(3);

fn other(msg: String) -> StorageError {
    std::io::Error::other(msg).into()
}

async fn lvm<A: AsRef<OsStr>>(program: &str, args: &[A]) -> Result<String, StorageError> {
    let out = Command::new(program)
        .args(args)
        // Ante una pregunta (¿borrar lo que hay en el disco?), la respuesta es no.
        .stdin(Stdio::null())
        .env("LC_ALL", "C")
        .env("LVM_SUPPRESS_FD_WARNINGS", "1")
        // Cancelar una tarea no puede cortar un cambio de LVM a medias.
        .kill_on_drop(program == "lvs")
        .output()
        .await
        .map_err(|e| other(format!("no se pudo ejecutar {program}: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(other(format!("{program} falló: {}", stderr.trim())));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Salida de `lvs --reportformat json`: todos los valores son cadenas.
#[derive(Deserialize)]
struct Report {
    report: Vec<Lvs>,
}

#[derive(Deserialize)]
struct Lvs {
    lv: Vec<Lv>,
}

#[derive(Deserialize)]
struct Lv {
    vg_name: String,
    lv_name: String,
    #[serde(default)]
    lv_size: String,
    #[serde(default)]
    data_percent: String,
    #[serde(default)]
    metadata_percent: String,
    #[serde(default)]
    lv_metadata_size: String,
    #[serde(default)]
    thin_count: String,
    #[serde(default)]
    segtype: String,
}

fn parse_lvs(json: &str) -> Result<Vec<Lv>, StorageError> {
    let r: Report = serde_json::from_str(json)?;
    Ok(r.report.into_iter().flat_map(|r| r.lv).collect())
}

async fn lvs(columns: &str, select: &str) -> Result<Vec<Lv>, StorageError> {
    let args = "--reportformat json --units b --nosuffix -o".split(' ');
    let args: Vec<_> = args.chain([columns, "-S", select]).collect();
    parse_lvs(&lvm("lvs", &args).await?)
}

/// Pools de un listado. Libre es lo que queda hasta que se llene lo primero, datos o metadatos; uno
/// inactivo no dice cuánto lleva usado y no cuenta.
fn thin_pools(lvs: Vec<Lv>) -> Vec<ThinPool> {
    lvs.into_iter()
        .filter_map(|lv| {
            let size: u64 = lv.lv_size.parse().ok()?;
            let data: f64 = lv.data_percent.parse().ok()?;
            let meta = lv.metadata_percent.parse().unwrap_or(0.0);
            let used = data.max(meta);
            let meta_size: u64 = lv.lv_metadata_size.parse().unwrap_or(0);
            let part = |size: u64, pct: f64| (size as f64 * pct / 100.0) as u64;
            let name = format!("{}/{}", lv.vg_name, lv.lv_name);
            is_thin_pool(&name).then(|| ThinPool {
                name,
                size,
                free: (size as f64 * (1.0 - used / 100.0)).max(0.0) as u64,
                used: part(size, data),
                meta_size,
                meta_used: part(meta_size, meta),
                volumes: lv.thin_count.parse().unwrap_or(0),
            })
        })
        .collect()
}

/// Pools de volúmenes finos del nodo; ninguno si no tiene LVM.
pub async fn pools() -> Vec<ThinPool> {
    let columns =
        "vg_name,lv_name,lv_size,data_percent,metadata_percent,lv_metadata_size,thin_count";
    match tokio::time::timeout(LIST_TIMEOUT, lvs(columns, "segtype=thin-pool")).await {
        Ok(Ok(found)) => thin_pools(found),
        Ok(Err(e)) => {
            tracing::debug!("sin pools de LVM: {e}");
            vec![]
        }
        Err(_) => {
            tracing::warn!("LVM no responde");
            vec![]
        }
    }
}

/// Hace del disco `disk`, ya comprobado que está vacío, el grupo `group` con un pool, `vms`.
pub async fn create_pool(disk: &str, group: &str) -> Result<(), StorageError> {
    // Sin `-y`: LVM también mira el disco, y se niega si encuentra algo.
    lvm("vgcreate", &["-q", group, disk]).await?;
    // Lo que queda libre deja crecer los metadatos si algún día se llenan.
    let args = "-q -y --type thin-pool -l 95%FREE -n vms".split(' ');
    let made = lvm("lvcreate", &args.chain([group]).collect::<Vec<_>>()).await;
    if made.is_err() {
        // El grupo se acaba de crear aquí: el disco vuelve a quedar vacío.
        let _ = lvm("vgremove", &["-q", "-f", "-y", group]).await;
        let _ = lvm("pvremove", &["-q", disk]).await;
    }
    made.map(drop)
}

/// El disco del grupo `group`, si es de los que hace `create_pool` y no guarda nada.
async fn empty_group(group: &str) -> Result<String, StorageError> {
    let all = lvs("vg_name,lv_name,segtype", &format!("vg_name={group}")).await?;
    let args = ["--noheadings", "-o", "pv_name", "-S"];
    let disks = lvm("pvs", &[&args[..], &[&format!("vg_name={group}")]].concat()).await?;
    let disks: Vec<&str> = disks.split_whitespace().collect();
    let pool = |lv: &Lv| lv.lv_name == "vms" && lv.segtype == "thin-pool";
    match (&disks[..], all.iter().any(pool), all.len()) {
        ([disk], true, 1) => Ok((*disk).to_owned()),
        ([_], true, n) => Err(other(format!(
            "el pool {group}/vms guarda {} volúmenes: borra o mueve antes esas VMs",
            n - 1
        ))),
        _ => Err(other(format!("{group}/vms no es un pool creado por Nidal"))),
    }
}

/// Deshace `create_pool` y devuelve el disco, que queda vacío. `check` puede negarse al ver cuál es.
pub async fn remove_pool(
    group: &str,
    check: impl AsyncFnOnce(&str) -> anyhow::Result<()>,
) -> anyhow::Result<String> {
    let _alone = VOLUMES_LOCK.write().await;
    let disk = empty_group(group).await?;
    check(&disk).await?;
    lvm("lvremove", &["-q", "-f", "-y", &format!("{group}/vms")]).await?;
    lvm("vgremove", &["-q", group]).await?;
    lvm("pvremove", &["-q", &disk]).await?;
    Ok(disk)
}

/// ¿Es el disco un volumen (o un enlace a uno) y no un fichero?
pub fn is_volume(disk: &Path) -> bool {
    std::fs::metadata(disk).is_ok_and(|m| m.file_type().is_block_device())
}

/// Driver de QEMU para abrir `disk`.
pub fn driver(disk: &Path) -> &'static str {
    if is_volume(disk) {
        "host_device"
    } else {
        "file"
    }
}

/// Bytes libres en el pool del volumen al que apunta `disk`.
pub async fn free(disk: &Path) -> Result<u64, StorageError> {
    let volume = tokio::fs::read_link(disk).await?;
    let args = ["--noheadings", "-o", "vg_name,pool_lv", "--separator", "/"].map(OsStr::new);
    let out = lvm("lvs", &[&args[..], &[volume.as_os_str()]].concat()).await?;
    let pool = out.trim();
    let found = pools().await.into_iter().find(|p| p.name == pool);
    found
        .map(|p| p.free)
        .ok_or_else(|| other(format!("no se sabe cuánto queda en el pool {pool}")))
}

/// Pool donde nacen los discos de la VM de la carpeta `vm`.
pub async fn pool_of(vm: &Path) -> Result<Option<String>, StorageError> {
    match tokio::fs::read_to_string(vm.join(POOL)).await {
        Ok(pool) => Ok(Some(pool)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Cambia el pool de la VM; con `None`, sus discos nuevos serán ficheros.
pub async fn set_pool(vm: &Path, pool: Option<&str>) -> Result<(), StorageError> {
    match pool {
        Some(pool) => Ok(tokio::fs::write(vm.join(POOL), pool).await?),
        None => ignore_missing(tokio::fs::remove_file(vm.join(POOL)).await),
    }
}

/// Error si el nodo no tiene ese pool activo.
pub async fn check_pool(pool: &str) -> Result<(), StorageError> {
    if is_thin_pool(pool) && pools().await.iter().any(|p| p.name == pool) {
        return Ok(());
    }
    Err(other(format!(
        "este nodo no tiene el pool {pool}, o no está activo"
    )))
}

/// Lo que puede ocupar un qcow2 de `size` bytes con sus metadatos, sin instantáneas. En sectores enteros, que es lo que
/// admite LVM: un fichero puede acabar a mitad de uno.
fn room(size: u64) -> u64 {
    (size + size / 256 + (64 << 20)).next_multiple_of(4096)
}

/// Crea en `pool` un volumen donde cabe un qcow2 de `size` bytes y lo enlaza en `link`, en la
/// carpeta de su VM.
pub async fn create(pool: &str, link: &Path, size: u64) -> Result<(), StorageError> {
    if !is_thin_pool(pool) {
        return Err(other(format!("pool no válido: {pool:?}")));
    }
    let _shared = VOLUMES_LOCK.read().await;
    let vm = link.parent().unwrap_or(link);
    let random = &Uuid::new_v4().simple().to_string()[..8];
    let name = format!("{}{random}", prefix(vm)?);
    // Antes que el volumen: si esto se corta a medias, se borrará con la VM.
    tokio::fs::write(vm.join(VOLUMES), b"").await?;
    let size = format!("{}b", room(size));
    let args = ["-q", "-y", "-V", &size, "-T", pool, "-n", &name];
    lvm("lvcreate", &args).await?;
    let group = pool.split('/').next().unwrap_or_default();
    let volume = format!("/dev/{group}/{name}");
    if let Err(e) = tokio::fs::symlink(&volume, link).await {
        let _ = lvm("lvremove", &["-q", "-f", "-y", &volume]).await;
        return Err(e.into());
    }
    Ok(())
}

/// Da al volumen `disk` sitio para `size` bytes más; si es un fichero, nada que hacer.
pub async fn grow(disk: &Path, size: u64) -> Result<(), StorageError> {
    if !is_volume(disk) {
        return Ok(());
    }
    let volume = tokio::fs::read_link(disk).await?;
    let more = format!("+{}b", room(size));
    let args = ["-q".as_ref(), "-L".as_ref(), more.as_ref()];
    lvm("lvextend", &[&args[..], &[volume.as_os_str()]].concat()).await?;
    Ok(())
}

/// El volumen al que apunta `from`, en la carpeta de su VM, pasa a ser de la VM de la carpeta de `to`
/// y se enlaza ahí. Se corte donde se corte, un enlace u otro lleva a los datos.
pub async fn give(from: &Path, to: &Path) -> Result<(), StorageError> {
    let vm = to.parent().unwrap_or(to);
    let old = tokio::fs::read_link(from).await?;
    let suffix = old.to_str().and_then(|n| n.rsplit('-').next());
    let name = format!("{}{}", prefix(vm)?, suffix.unwrap_or_default());
    let new = old.with_file_name(name);
    tokio::fs::write(vm.join(VOLUMES), b"").await?;
    tokio::fs::symlink(&new, to).await?;
    sync(vm).await?;
    if let Err(e) = lvm(
        "lvrename",
        &["-q".as_ref(), old.as_os_str(), new.as_os_str()],
    )
    .await
    {
        ignore_missing(tokio::fs::remove_file(to).await)?;
        return Err(e);
    }
    Ok(tokio::fs::remove_file(from).await?)
}

/// Principio del nombre de los volúmenes de la VM de la carpeta `vm`. Va en una expresión regular de
/// LVM y decide qué se borra: solo vale un UUID.
fn prefix(vm: &Path) -> Result<String, StorageError> {
    let id = vm.file_name().and_then(OsStr::to_str);
    let id = id.and_then(|id| Uuid::parse_str(id).ok());
    let id = id.ok_or_else(|| other(format!("no es la carpeta de una VM: {}", vm.display())))?;
    Ok(format!("nidal-{id}-"))
}

/// Volúmenes de la VM de la carpeta `vm` (ninguno si nunca los tuvo: ni llama a LVM), como `/dev/<grupo>/<nombre>`.
async fn volumes(vm: &Path) -> Result<Vec<PathBuf>, StorageError> {
    if !tokio::fs::try_exists(vm.join(VOLUMES)).await? {
        return Ok(vec![]);
    }
    let found = lvs("vg_name,lv_name", &format!("lv_name=~^{}", prefix(vm)?)).await?;
    let path = |lv: Lv| PathBuf::from(format!("/dev/{}/{}", lv.vg_name, lv.lv_name));
    Ok(found.into_iter().map(path).collect())
}

/// Activa los volúmenes de la VM.
pub async fn activate(vm: &Path) -> Result<(), StorageError> {
    for volume in volumes(vm).await? {
        lvm("lvchange", &["-ay".as_ref(), volume.as_os_str()]).await?;
    }
    Ok(())
}

/// Borra los volúmenes de la VM a los que no apunta ningún enlace de su carpeta; con `all`, todos.
/// LVM se niega si QEMU tiene uno abierto.
pub async fn remove(vm: &Path, all: bool) -> Result<(), StorageError> {
    let volumes = volumes(vm).await?;
    let mut used = vec![];
    if !volumes.is_empty() && !all {
        let mut dir = tokio::fs::read_dir(vm).await?;
        while let Some(entry) = dir.next_entry().await? {
            used.extend(tokio::fs::read_link(entry.path()).await);
        }
        // Un corte de luz no puede dejar los enlaces de antes apuntando a volúmenes ya borrados.
        sync(vm).await?;
    }
    for volume in volumes {
        if !used.contains(&volume) {
            let args = ["-q".as_ref(), "-f".as_ref(), "-y".as_ref()];
            lvm("lvremove", &[&args[..], &[volume.as_os_str()]].concat()).await?;
        }
    }
    Ok(())
}

/// Tras cambiar discos, borra los volúmenes que sobran. Si falla, se borrarán en la siguiente vez.
pub async fn tidy(vm: &Path) {
    if let Err(e) = remove(vm, false).await {
        tracing::warn!("quedan volúmenes sin usar de {}: {e}", vm.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_are_whole_sectors() {
        for size in [0, 1, 512, 1_075_839_001, 5 << 30] {
            assert!(
                room(size) > size && room(size).is_multiple_of(512),
                "{size}"
            );
        }
    }

    #[test]
    fn reads_pools_from_lvs() {
        let json = r#"{"report": [{"lv": [
            {"vg_name":"vg0", "lv_name":"vms", "lv_size":"1000", "data_percent":"25.00", "metadata_percent":"10.00"},
            {"vg_name":"vg0", "lv_name":"meta", "lv_size":"1000", "data_percent":"25.00", "metadata_percent":"90.00"},
            {"vg_name":"vg0", "lv_name":"parado", "lv_size":"1000", "data_percent":"", "metadata_percent":""}
        ]}]}"#;
        let found = thin_pools(parse_lvs(json).unwrap());
        let found: Vec<_> = found.iter().map(|p| (p.name.as_str(), p.free)).collect();
        assert_eq!(found, [("vg0/vms", 750), ("vg0/meta", 99)]);
    }

    #[test]
    fn only_a_uuid_selects_volumes() {
        let id = Uuid::new_v4();
        let dir = Path::new("/var/lib/nidal/instances").join(id.to_string());
        assert_eq!(prefix(&dir).unwrap(), format!("nidal-{id}-"));
        for bad in ["/", "/x/.*", "/var/lib/nidal/instances"] {
            assert!(prefix(Path::new(bad)).is_err(), "{bad}");
        }
    }
}
