//! Discos físicos del nodo: qué hay (`lsblk`), en qué se usan y su salud (`smartctl`). Solo lee.

use std::time::Duration;

use anyhow::{Context, bail};
use futures_util::future::join_all;
use nidal_common::{DiskHealth, HostDisk, SmartValue};
use serde::Deserialize;
use serde_json::Value;
use tokio::process::Command;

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
            uses,
            empty: b.children.is_empty() && b.pttype.is_none() && b.fstype.is_none(),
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

pub async fn list() -> anyhow::Result<Vec<HostDisk>> {
    let columns = "PATH,TYPE,SIZE,MODEL,SERIAL,ROTA,TRAN,PTTYPE,FSTYPE,MOUNTPOINTS";
    let out = run("lsblk", &["--json", "--bytes", "-o", columns]).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("lsblk falló: {}", stderr.trim());
    }
    let mut disks = parse_lsblk(&out.stdout)?;
    let found = join_all(disks.iter().map(|d| health(&d.path))).await;
    for (d, h) in disks.iter_mut().zip(found) {
        d.health = h;
    }
    Ok(disks)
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
            block("/dev/nbd0", "disk", 0, Value::Null, json!([null])),
            block("/dev/zram0", "disk", 9, json!("swap"), json!(["[SWAP]"])),
            block("/dev/sr0", "rom", 9, Value::Null, json!([null])),
        ]});
        let disks = parse_lsblk(all.to_string().as_bytes()).unwrap();
        let paths: Vec<_> = disks.iter().map(|d| (d.path.as_str(), d.empty)).collect();
        assert_eq!(
            paths,
            [("/dev/sda", false), ("/dev/sdb", true), ("/dev/sdc", false)]
        );
        assert_eq!(disks[0].uses, ["LVM", "/", "/srv", "swap"]);
        assert_eq!(disks[0].model.as_deref(), Some("Disco X"));
        assert_eq!(disks[0].serial, None);
        assert!(disks[2].uses.is_empty());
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
