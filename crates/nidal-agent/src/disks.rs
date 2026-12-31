//! Discos físicos del nodo: qué hay (`lsblk`), en qué se usan y su salud (`smartctl`), y estrenar uno
//! vacío como almacén.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, bail};
use futures_util::future::join_all;
use nidal_common::{DiskHealth, HostDisk, SmartValue, is_hostname};
use serde::Deserialize;
use serde_json::Value;
use tokio::process::Command;
use tokio::sync::{Mutex, MutexGuard};
use uuid::Uuid;

use crate::{backup, lvm};

/// Un disco averiado puede no contestar nunca: que no deje sin ver los demás.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Atributos de los SSD SATA cuyo valor normalizado es la vida que les queda, en %.
const LIFE_LEFT: [&str; 6] = [
    "Media_Wearout_Indicator",
    "Percent_Lifetime_Remain",
    "Percent_Life_Remaining",
    "Remaining_Lifetime_Perc",
    "SSD_Life_Left",
    "Wear_Leveling_Count",
];

#[derive(Deserialize)]
struct Lsblk {
    blockdevices: Vec<Block>,
}

#[derive(Deserialize)]
struct Block {
    path: String,
    #[serde(rename = "type")]
    kind: String,
    size: u64,
    model: Option<String>,
    serial: Option<String>,
    rota: bool,
    tran: Option<String>,
    pttype: Option<String>,
    fstype: Option<String>,
    #[serde(default)]
    mountpoints: Vec<Option<String>>,
    #[serde(default)]
    children: Vec<Block>,
}

impl Block {
    fn uses(&self, out: &mut Vec<String>) {
        let member = match self.fstype.as_deref() {
            Some("LVM2_member") => Some("LVM"),
            Some("linux_raid_member") => Some("RAID"),
            Some("zfs_member") => Some("ZFS"),
            _ => None,
        };
        let mounts = self.mountpoints.iter().flatten().map(|m| match m.as_str() {
            "[SWAP]" => "swap",
            m => m,
        });
        for u in member.into_iter().chain(mounts) {
            if !out.iter().any(|o| o == u) {
                out.push(u.to_owned());
            }
        }
        for c in &self.children {
            c.uses(out);
        }
    }
}

fn parse_lsblk(json: &[u8]) -> anyhow::Result<Vec<HostDisk>> {
    let list: Lsblk = serde_json::from_slice(json).context("salida de lsblk")?;
    let text = |s: Option<String>| s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    // Sin tamaño: lectores de tarjetas vacíos y `nbd` libres. `zram` es memoria.
    let physical = |b: &Block| b.kind == "disk" && b.size > 0 && !b.path.starts_with("/dev/zram");
    let disks = list.blockdevices.into_iter().filter(physical).map(|b| {
        let mut uses = vec![];
        b.uses(&mut uses);
        HostDisk {
            empty: uses.is_empty()
                && b.children.is_empty()
                && b.pttype.is_none()
                && b.fstype.is_none(),
            uses,
            path: b.path,
            model: text(b.model),
            serial: text(b.serial),
            size: b.size,
            rotational: b.rota,
            bus: b.tran,
            table: b.pttype,
            health: None,
        }
    });
    Ok(disks.collect())
}

/// Salud según `smartctl --json`; `None` si el disco no la dice (virtual, tras un RAID o dormido).
fn parse_smart(v: &Value) -> Option<DiskHealth> {
    let table = v["ata_smart_attributes"]["table"].as_array();
    let ata = table.into_iter().flatten().map(|a| SmartValue {
        id: a["id"].as_u64().and_then(|n| n.try_into().ok()),
        name: a["name"].as_str().unwrap_or_default().to_owned(),
        value: a["value"].as_u64(),
        worst: a["worst"].as_u64(),
        threshold: a["thresh"].as_u64(),
        raw: a["raw"]["string"].as_str().unwrap_or_default().to_owned(),
        failing: a["when_failed"] == "now",
    });
    let log = v["nvme_smart_health_information_log"].as_object();
    let nvme = log.into_iter().flatten().filter(|(_, n)| n.is_number());
    let nvme = nvme.map(|(name, n)| SmartValue {
        id: None,
        name: name.clone(),
        value: None,
        worst: None,
        threshold: None,
        raw: n.to_string(),
        failing: false,
    });
    let values: Vec<SmartValue> = ata.chain(nvme).collect();
    let life_left = values
        .iter()
        .find(|a| LIFE_LEFT.contains(&a.name.as_str()))
        .and_then(|a| a.value);
    let health = DiskHealth {
        passed: v["smart_status"]["passed"].as_bool(),
        temperature: v["temperature"]["current"].as_i64(),
        hours: v["power_on_time"]["hours"].as_u64(),
        wear_pct: v["nvme_smart_health_information_log"]["percentage_used"]
            .as_u64()
            .or(life_left.map(|left| 100u64.saturating_sub(left))),
        values,
    };
    (health.passed.is_some() || !health.values.is_empty()).then_some(health)
}

async fn run(program: &str, args: &[&str]) -> anyhow::Result<std::process::Output> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .kill_on_drop(true)
        .output();
    tokio::time::timeout(TIMEOUT, out)
        .await
        .with_context(|| format!("{program} no responde"))?
        .with_context(|| format!("no se pudo ejecutar {program}"))
}

async fn health(path: &str) -> Option<DiskHealth> {
    // `standby`: no despertar un disco parado solo para mirarlo.
    let args = ["--json=c", "-n", "standby", "-H", "-A", path];
    match run("smartctl", &args).await {
        // Su código de salida habla del estado del disco: no es un error.
        Ok(out) => parse_smart(&serde_json::from_slice(&out.stdout).ok()?),
        Err(e) => {
            tracing::warn!("salud de {path}: {e:#}");
            None
        }
    }
}

/// `only`: solo esos discos; vacío, todos.
async fn lsblk(only: &[&str]) -> anyhow::Result<Vec<u8>> {
    let columns = "PATH,TYPE,SIZE,MODEL,SERIAL,ROTA,TRAN,PTTYPE,FSTYPE,MOUNTPOINTS";
    // Sin `--tree`, y sin la columna NAME, la lista sale plana: las particiones no cuelgan de su disco.
    let args = ["--json", "--tree", "--bytes", "-o", columns];
    let out = run("lsblk", &[&args, only].concat()).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("lsblk falló: {}", stderr.trim());
    }
    Ok(out.stdout)
}

pub async fn list() -> anyhow::Result<Vec<HostDisk>> {
    let mut disks = parse_lsblk(&lsblk(&[]).await?)?;
    let found = join_all(disks.iter().map(|d| health(&d.path))).await;
    for (d, h) in disks.iter_mut().zip(found) {
        d.health = h;
    }
    Ok(disks)
}

static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

/// Reserva el disco `path` para estrenarlo. Se vuelve a mirar aquí que está vacío: desde que se eligió
/// en la web pueden haberlo usado, o ser ya otro disco.
async fn claim(path: &str) -> anyhow::Result<MutexGuard<'static, ()>> {
    let one = ONE_AT_A_TIME.lock().await;
    let disks = parse_lsblk(&lsblk(&[]).await?)?;
    match disks.iter().find(|d| d.path == path) {
        None => bail!("este nodo no tiene el disco {path}"),
        Some(d) if !d.empty => bail!("el disco {path} no está vacío"),
        Some(_) => Ok(one),
    }
}

/// Estrena el disco `path` como pool de volúmenes finos `<name>/vms`.
pub async fn create_pool(path: &str, name: &str) -> anyhow::Result<()> {
    if !is_hostname(name) {
        bail!("nombre no válido: {name:?}");
    }
    let _one = claim(path).await?;
    pool_on(path, name).await
}

/// Los almacenes de Nidal van en un disco entero: en una partición, lo hizo otro.
async fn whole_disk(path: &str) -> anyhow::Result<()> {
    let disks = parse_lsblk(&lsblk(&[]).await?)?;
    if !disks.iter().any(|d| d.path == path) {
        bail!("{path} no es un disco entero: ese almacén no lo creó Nidal");
    }
    Ok(())
}

/// Quita el pool `<name>/vms`, vacío, y deja su disco como nuevo.
pub async fn remove_pool(name: &str) -> anyhow::Result<()> {
    // Va en una expresión de LVM.
    if !is_hostname(name) {
        bail!("nombre no válido: {name:?}");
    }
    let _one = ONE_AT_A_TIME.lock().await;
    let disk = lvm::remove_pool(name, whole_disk).await?;
    tracing::info!("quitado el pool {name}/vms de {disk}");
    Ok(())
}

/// Quita el almacén `name`, vacío, y deja su disco como nuevo.
pub async fn clear_store(data_dir: &Path, name: &str, uuid: Uuid) -> anyhow::Result<()> {
    let _one = ONE_AT_A_TIME.lock().await;
    let disk = clear_mounted(data_dir, name, uuid, whole_disk).await?;
    tracing::info!("quitado el almacén {name} de {disk}");
    Ok(())
}

async fn clear_mounted(
    data_dir: &Path,
    name: &str,
    uuid: Uuid,
    check: impl AsyncFnOnce(&str) -> anyhow::Result<()>,
) -> anyhow::Result<String> {
    let dir = backup::store_dir(data_dir, name).await?;
    let mut entries = tokio::fs::read_dir(&dir).await?;
    while let Some(e) = entries.next_entry().await? {
        // La que crea `mkfs`.
        if e.file_name() != "lost+found" {
            let file = e.file_name();
            bail!("el almacén {name} no está vacío: tiene {}", file.display());
        }
    }
    // Con la carpeta abierta no se podría desmontar.
    drop(entries);
    let out = run("findmnt", &["-rno", "SOURCE,UUID", &dir.to_string_lossy()]).await?;
    let out = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut found = out.split_whitespace();
    let disk = found.next().unwrap_or_default().to_owned();
    if found.next() != Some(uuid.to_string().as_str()) {
        bail!("en {} está montado otro disco", dir.display());
    }
    check(&disk).await?;
    backup::unmount_store(data_dir, name).await?;
    let out = run("wipefs", &["-q", "-a", &disk]).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("no se pudo vaciar {disk}: {}", stderr.trim());
    }
    Ok(disk)
}

/// Estrena el disco `path` con un sistema de ficheros, sin particiones.
pub async fn format(path: &str, uuid: Uuid) -> anyhow::Result<()> {
    let _one = claim(path).await?;
    format_blank(path, uuid).await
}

async fn format_blank(path: &str, uuid: Uuid) -> anyhow::Result<()> {
    check_blank(path).await?;
    // Sin límite de tiempo: en un disco grande tarda. `-m 0`: solo escribe root, sobra la reserva.
    let out = Command::new("mkfs.ext4")
        .args(["-q", "-m", "0", "-U", &uuid.to_string(), path])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .await
        .context("no se pudo ejecutar mkfs.ext4")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("no se pudo dar formato a {path}: {}", stderr.trim());
    }
    Ok(())
}

async fn pool_on(path: &str, name: &str) -> anyhow::Result<()> {
    check_blank(path).await?;
    Ok(lvm::create_pool(path, name).await?)
}

/// `lsblk` dice lo que udev vio al conectar el disco; esto lo lee ahora.
async fn check_blank(path: &str) -> anyhow::Result<()> {
    let out = run("wipefs", &["--noheadings", "--output", "TYPE", path]).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("no se pudo leer el disco {path}: {}", stderr.trim());
    }
    let found = String::from_utf8_lossy(&out.stdout);
    let found: Vec<_> = found.split_whitespace().collect();
    if !found.is_empty() {
        bail!("el disco {path} no está vacío: tiene {}", found.join(", "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lists_disks_and_what_they_are_used_for() {
        let block = |path: &str, kind: &str, size: u64, fs: Value, mounts: Value| {
            json!({ "path": path, "type": kind, "size": size, "model": null, "serial": null,
                "rota": false, "tran": null, "pttype": null, "fstype": fs, "mountpoints": mounts })
        };
        let mut sda = block("/dev/sda", "disk", 500, Value::Null, json!([null]));
        sda["model"] = json!("Disco X  ");
        sda["serial"] = json!(" ");
        sda["pttype"] = json!("gpt");
        let mut pv = block(
            "/dev/sda2",
            "part",
            400,
            json!("LVM2_member"),
            json!([null]),
        );
        pv["children"] = json!([
            block(
                "/dev/mapper/a",
                "lvm",
                1,
                json!("ext4"),
                json!(["/", "/srv"])
            ),
            block("/dev/mapper/b", "lvm", 1, json!("swap"), json!(["[SWAP]"])),
            block("/dev/mapper/c", "lvm", 1, json!("ext4"), json!(["/"])),
        ]);
        sda["children"] = json!([pv]);
        let all = json!({ "blockdevices": [
            sda,
            block("/dev/sdb", "disk", 500, Value::Null, json!([null])),
            block("/dev/sdc", "disk", 500, json!("ext4"), json!([null])),
            block("/dev/sdd", "disk", 500, json!("linux_raid_member"), json!([null])),
            block("/dev/nbd0", "disk", 0, Value::Null, json!([null])),
            block("/dev/zram0", "disk", 9, json!("swap"), json!(["[SWAP]"])),
            block("/dev/sr0", "rom", 9, Value::Null, json!([null])),
        ]});
        let disks = parse_lsblk(all.to_string().as_bytes()).unwrap();
        let paths: Vec<_> = disks.iter().map(|d| (d.path.as_str(), d.empty)).collect();
        assert_eq!(
            paths,
            [
                ("/dev/sda", false),
                ("/dev/sdb", true),
                ("/dev/sdc", false),
                ("/dev/sdd", false)
            ]
        );
        assert_eq!(disks[0].uses, ["LVM", "/", "/srv", "swap"]);
        assert_eq!(disks[0].model.as_deref(), Some("Disco X"));
        assert_eq!(disks[0].serial, None);
        assert!(disks[2].uses.is_empty());
        assert_eq!(disks[3].uses, ["RAID"]);
    }

    /// Con el `lsblk` de verdad: tres discos de prueba en ficheros.
    #[tokio::test]
    #[ignore = "requiere root, dispositivos loop y LVM"]
    async fn real_disks_with_partitions_or_lvm_are_not_empty() {
        fn sh(script: &str) -> String {
            let out = std::process::Command::new("sh")
                .args(["-ec", script])
                .output()
                .unwrap();
            assert!(out.status.success(), "{script}: {out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        }
        struct Loops(Vec<String>, String);
        impl Drop for Loops {
            fn drop(&mut self) {
                let (mount, vg) = (format!("{}/m", self.1), VG);
                let _ = std::process::Command::new("sh")
                    .arg("-c")
                    .arg(format!(
                        "umount {mount}; vgremove -qfy {vg}; losetup -d {}",
                        self.0.join(" ")
                    ))
                    .output();
            }
        }
        const VG: &str = "nidalprueba";
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display().to_string();
        let mut loops = Loops(vec![], d.clone());
        for (name, table) in [
            ("vacio", ""),
            ("partes", "printf 'label: gpt\n,20M,U\n,,L\n' | sfdisk -q"),
            ("lvm", ""),
        ] {
            sh(&format!("truncate -s 64M {d}/{name}"));
            if !table.is_empty() {
                sh(&format!("{table} {d}/{name}"));
            }
            loops.0.push(sh(&format!("losetup -Pf --show {d}/{name}")));
        }
        let [empty, parts, lvm] = &loops.0[..] else {
            unreachable!()
        };
        sh(&format!(
            "udevadm settle; mkfs.ext4 -q {parts}p2; mkdir {d}/m; mount {parts}p2 {d}/m
             vgcreate -q {VG} {lvm}; lvcreate -q -an -Zn -L 8M -n a {VG}; udevadm settle"
        ));
        let out = lsblk(&[empty, parts, lvm]).await.unwrap();
        // Para `lsblk` son «loop», y aquí solo cuentan los discos.
        let out = String::from_utf8(out).unwrap();
        let disks = parse_lsblk(out.replace("\"loop\"", "\"disk\"").as_bytes()).unwrap();
        let got: Vec<_> = disks.iter().map(|d| (d.empty, d.uses.clone())).collect();
        assert_eq!(
            got,
            [
                (true, vec![]),
                (false, vec![format!("{d}/m")]),
                (false, vec!["LVM".to_owned()])
            ],
            "{out}"
        );
    }

    /// Uno vacío pasa a ser un pool o una carpeta que Nidal ve; uno con datos, o donde no cabe, se queda como estaba.
    #[tokio::test]
    #[ignore = "requiere root, dispositivos loop y LVM"]
    async fn only_an_empty_disk_becomes_a_store() {
        const VG: &str = "nidalestreno";
        fn sh(script: &str) -> String {
            let out = std::process::Command::new("sh")
                .args(["-c", script])
                .output();
            String::from_utf8(out.unwrap().stdout)
                .unwrap()
                .trim()
                .to_owned()
        }
        struct Loop(String);
        impl Drop for Loop {
            fn drop(&mut self) {
                sh(&format!("vgremove -qfy {VG}; losetup -d {}", self.0));
            }
        }
        if sh("command -v lvcreate thin_check && modprobe dm-thin-pool && echo sí").is_empty() {
            eprintln!("sin LVM: test omitido");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let disk = |name: &str, size: &str| {
            let file = dir.path().join(name).display().to_string();
            let dev = sh(&format!(
                "truncate -s {size} {file} && losetup -f --show {file}"
            ));
            assert!(dev.starts_with("/dev/loop"), "{dev}");
            Loop(dev)
        };
        let signatures = |d: &Loop| sh(&format!("wipefs --noheadings --output TYPE {}", d.0));

        let used = disk("con-datos", "64M");
        sh(&format!("mkfs.ext4 -q {}", used.0));
        let e = pool_on(&used.0, VG).await.unwrap_err().to_string();
        assert!(e.contains("ext4"), "{e}");
        assert!(lvm::create_pool(&used.0, VG).await.is_err(), "LVM tampoco");
        assert_eq!(signatures(&used), "ext4");

        let tiny = disk("enano", "5M");
        pool_on(&tiny.0, VG).await.unwrap_err();
        assert_eq!(signatures(&tiny), "", "sin restos de LVM");

        let empty = disk("vacio", "1G");
        pool_on(&empty.0, VG).await.unwrap();
        let pools = lvm::pools().await;
        let pool = pools.iter().find(|p| p.name == format!("{VG}/vms"));
        assert!(pool.is_some_and(|p| p.free > 800 << 20), "{pools:?}");
        pool_on(&empty.0, "otro").await.unwrap_err();

        let (folder, id) = (disk("carpeta", "64M"), Uuid::new_v4());
        format_blank(&used.0, id).await.unwrap_err();
        format_blank(&folder.0, id).await.unwrap();
        let data = dir.path().join("datos");
        for _ in 0..2 {
            crate::backup::mount_disk(&data, "copias", id)
                .await
                .unwrap();
        }
        let mounted = crate::backup::mounted(&data).await.unwrap();
        assert!(mounted["copias"].is_some_and(|(total, _)| total > 50 << 20));
        assert!(crate::backup::store_dir(&data, "copias").await.is_ok());
        // Quitar un almacén: solo vacío, y su disco vuelve a servir.
        let any = async |_: &str| anyhow::Ok(());
        let file = data.join("backup-stores/copias/x.qcow2");
        std::fs::write(&file, "x").unwrap();
        let e = clear_mounted(&data, "copias", id, any).await.unwrap_err();
        assert!(e.to_string().contains("x.qcow2"), "{e}");
        std::fs::remove_file(&file).unwrap();
        assert!(
            clear_store(&data, "copias", id).await.is_err(),
            "un loop no es un disco"
        );
        clear_mounted(&data, "copias", Uuid::new_v4(), any)
            .await
            .unwrap_err();
        assert_eq!(signatures(&folder), "ext4");
        clear_mounted(&data, "copias", id, any).await.unwrap();
        assert_eq!(signatures(&folder), "");
        sh(&format!("lvcreate -qy -V 8M -T {VG}/vms -n uno"));
        let e = lvm::remove_pool(VG, any).await.unwrap_err().to_string();
        assert!(e.contains("guarda 1 volúmenes"), "{e}");
        sh(&format!("lvremove -qfy {VG}/uno"));
        assert!(remove_pool(VG).await.is_err(), "un loop no es un disco");
        lvm::remove_pool(VG, any).await.unwrap();
        assert_eq!(signatures(&empty), "");
        let gone = crate::backup::mount_disk(&data, "copias", Uuid::new_v4()).await;
        assert!(gone.is_err(), "sin el disco no se monta nada");
        assert!(crate::backup::store_dir(&data, "copias").await.is_err());

        // Para `lsblk` un loop no es un disco.
        let e = create_pool(&empty.0, VG).await.unwrap_err().to_string();
        assert!(e.contains("no tiene el disco"), "{e}");
        assert!(create_pool("/dev/sda", "-y").await.is_err());
    }

    #[test]
    fn reads_the_health_of_sata_and_nvme_disks() {
        let sata = parse_smart(&json!({
            "smart_status": { "passed": false },
            "temperature": { "current": 41 },
            "power_on_time": { "hours": 12000 },
            "ata_smart_attributes": { "table": [
                { "id": 5, "name": "Reallocated_Sector_Ct", "value": 1, "worst": 1, "thresh": 10,
                  "when_failed": "now", "raw": { "value": 900, "string": "900" } },
                { "id": 177, "name": "Wear_Leveling_Count", "value": 88, "worst": 88, "thresh": 0,
                  "when_failed": "", "raw": { "value": 120, "string": "120" } },
            ]},
        }))
        .unwrap();
        assert_eq!((sata.passed, sata.wear_pct), (Some(false), Some(12)));
        assert_eq!((sata.temperature, sata.hours), (Some(41), Some(12000)));
        let failing: Vec<_> = sata.values.iter().map(|v| v.failing).collect();
        assert_eq!(failing, [true, false]);

        let nvme = parse_smart(&json!({
            "smart_status": { "passed": true, "nvme": { "value": 0 } },
            "nvme_smart_health_information_log": {
                "percentage_used": 3, "media_errors": 0, "temperature_sensors": [40, 50] },
        }))
        .unwrap();
        assert_eq!((nvme.passed, nvme.wear_pct), (Some(true), Some(3)));
        assert_eq!(nvme.values.len(), 2, "las listas no son un valor");

        let none = json!({ "smartctl": { "exit_status": 2 }, "device": { "name": "/dev/sda" } });
        assert_eq!(parse_smart(&none), None);
    }
}
