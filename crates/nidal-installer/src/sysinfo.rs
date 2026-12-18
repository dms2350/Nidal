//! Detección de discos (`lsblk -J`) e interfaces (`/sys/class/net` + `ip -j`).

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

use serde::Deserialize;

pub const MIN_DISK_BYTES: u64 = 16 << 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    pub path: String,
    pub size: u64,
    pub fstype: Option<String>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub model: String,
    pub serial: String,
    pub transport: String,
    pub partitions: Vec<Partition>,
}

impl Disk {
    pub fn size_gb(&self) -> String {
        format!("{:.1} GB", self.size as f64 / 1e9)
    }
    /// "Samsung SSD 870, 512.1 GB, serie S6..." para la confirmación de borrado.
    pub fn describe(&self) -> String {
        let model = if self.model.is_empty() {
            "disco sin modelo"
        } else {
            &self.model
        };
        if self.serial.is_empty() {
            format!("{model}, {}", self.size_gb())
        } else {
            format!("{model}, {}, serie {}", self.size_gb(), self.serial)
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SysError {
    #[error("salida de {0} no válida: {1}")]
    Parse(&'static str, String),
    #[error("no se pudo ejecutar {0}: {1}")]
    Run(&'static str, String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Flag {
    B(bool),
    S(String),
}
fn flag(f: &Option<Flag>) -> bool {
    match f {
        Some(Flag::B(b)) => *b,
        Some(Flag::S(s)) => s == "1",
        None => false,
    }
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Size {
    N(u64),
    S(String),
}

#[derive(Deserialize)]
struct Dev {
    name: String,
    path: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    size: Option<Size>,
    model: Option<String>,
    serial: Option<String>,
    tran: Option<String>,
    ro: Option<Flag>,
    fstype: Option<String>,
    label: Option<String>,
    #[serde(default)]
    mountpoints: Vec<Option<String>>,
    #[serde(default)]
    children: Vec<Dev>,
}
#[derive(Deserialize)]
struct Lsblk {
    blockdevices: Vec<Dev>,
}

impl Dev {
    fn bytes(&self) -> u64 {
        match &self.size {
            Some(Size::N(n)) => *n,
            Some(Size::S(s)) => s.parse().unwrap_or(0),
            None => 0,
        }
    }
    fn path(&self) -> String {
        self.path
            .clone()
            .unwrap_or_else(|| format!("/dev/{}", self.name))
    }
    fn busy(&self) -> bool {
        self.mountpoints.iter().flatten().any(|m| !m.is_empty())
            || self.children.iter().any(Dev::busy)
    }
    fn contains(&self, path: &str) -> bool {
        self.path() == path || self.children.iter().any(|c| c.contains(path))
    }
    fn parts(&self, out: &mut Vec<Partition>) {
        for c in &self.children {
            out.push(Partition {
                path: c.path(),
                size: c.bytes(),
                fstype: c.fstype.clone(),
                label: c.label.clone(),
            });
            c.parts(out);
        }
    }
}

/// Discos donde se puede instalar: `TYPE=disk`, escribibles, de al menos 16 GiB, sin nada
/// montado y que no contengan el medio live (`live_source`, p. ej. `/dev/sdb1`).
pub fn parse_lsblk(json: &str, live_source: Option<&str>) -> Result<Vec<Disk>, SysError> {
    let l: Lsblk =
        serde_json::from_str(json).map_err(|e| SysError::Parse("lsblk", e.to_string()))?;
    let mut out = vec![];
    for d in l.blockdevices.iter().filter(|d| d.kind == "disk") {
        if flag(&d.ro) || d.bytes() < MIN_DISK_BYTES || d.busy() {
            continue;
        }
        if live_source.is_some_and(|s| d.contains(s)) {
            continue;
        }
        let mut partitions = vec![];
        d.parts(&mut partitions);
        out.push(Disk {
            name: d.name.clone(),
            path: d.path(),
            size: d.bytes(),
            model: d.model.clone().unwrap_or_default().trim().to_string(),
            serial: d.serial.clone().unwrap_or_default().trim().to_string(),
            transport: d.tran.clone().unwrap_or_default(),
            partitions,
        });
    }
    Ok(out)
}

fn run(prog: &'static str, args: &[&str]) -> Result<String, SysError> {
    let o = Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| SysError::Run(prog, e.to_string()))?;
    if !o.status.success() {
        return Err(SysError::Run(
            prog,
            String::from_utf8_lossy(&o.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Discos candidatos del sistema en ejecución.
pub fn list_disks() -> Result<Vec<Disk>, SysError> {
    let json = run(
        "lsblk",
        &[
            "-J",
            "-b",
            "-o",
            "NAME,PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,RM,RO,PKNAME,FSTYPE,LABEL,MOUNTPOINTS",
        ],
    )?;
    // Sin medio live (instalación de pruebas) findmnt falla y no se excluye nada más.
    let live = run("findmnt", &["-no", "SOURCE", "/run/live/medium"]).ok();
    parse_lsblk(&json, live.as_deref().map(str::trim))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    pub name: String,
    pub mac: String,
    pub carrier: bool,
    pub operstate: String,
    /// `a.b.c.d/p`
    pub ipv4: Vec<String>,
}

/// Interfaces físicas (con `device/`) bajo `sys_root` (normalmente `/sys/class/net`), por nombre.
pub fn list_ifaces_in(sys_root: &Path, addrs: &HashMap<String, Vec<String>>) -> Vec<Iface> {
    let read = |d: &Path, f: &str| {
        std::fs::read_to_string(d.join(f))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let mut v: Vec<Iface> = std::fs::read_dir(sys_root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("device").exists())
        .map(|e| {
            let (p, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
            Iface {
                mac: read(&p, "address"),
                carrier: read(&p, "carrier") == "1",
                operstate: read(&p, "operstate"),
                ipv4: addrs.get(&name).cloned().unwrap_or_default(),
                name,
            }
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// `ip -j addr` -> IPv4 por interfaz.
pub fn parse_ip_addr(json: &str) -> Result<HashMap<String, Vec<String>>, SysError> {
    #[derive(Deserialize)]
    struct Info {
        family: String,
        local: String,
        prefixlen: u8,
    }
    #[derive(Deserialize)]
    struct If {
        ifname: String,
        #[serde(default)]
        addr_info: Vec<Info>,
    }
    let v: Vec<If> =
        serde_json::from_str(json).map_err(|e| SysError::Parse("ip", e.to_string()))?;
    Ok(v.into_iter()
        .map(|i| {
            let a = i
                .addr_info
                .into_iter()
                .filter(|a| a.family == "inet")
                .map(|a| format!("{}/{}", a.local, a.prefixlen))
                .collect();
            (i.ifname, a)
        })
        .collect())
}

pub fn list_ifaces() -> Vec<Iface> {
    let addrs = run("ip", &["-j", "addr"])
        .ok()
        .and_then(|j| parse_ip_addr(&j).ok())
        .unwrap_or_default();
    list_ifaces_in(Path::new("/sys/class/net"), &addrs)
}

/// La primera interfaz con enlace, por orden de nombre (la lista ya viene ordenada).
pub fn auto_iface(v: &[Iface]) -> Option<&Iface> {
    v.iter().find(|i| i.carrier)
}

/// Puerta de enlace por defecto y DNS del DHCP del live, para rellenar la red estática.
pub fn live_gateway() -> Option<String> {
    #[derive(Deserialize)]
    struct R {
        gateway: Option<String>,
    }
    let v: Vec<R> =
        serde_json::from_str(&run("ip", &["-j", "-4", "route", "show", "default"]).ok()?).ok()?;
    v.into_iter().find_map(|r| r.gateway)
}

pub fn live_dns() -> Vec<String> {
    // El live puede no usar resolved: entonces el DHCP escribe /etc/resolv.conf.
    ["/run/systemd/resolve/resolv.conf", "/etc/resolv.conf"]
        .iter()
        .map(|p| parse_nameservers(&std::fs::read_to_string(p).unwrap_or_default()))
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

fn parse_nameservers(conf: &str) -> Vec<String> {
    conf.lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("nameserver")
                .map(|s| s.trim().to_string())
        })
        .filter(|s| {
            s.parse::<std::net::Ipv4Addr>()
                .is_ok_and(|ip| !ip.is_loopback())
        })
        .take(3)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LSBLK: &str = include_str!("../tests/fixtures/lsblk-sata-usb-live.json");
    const IP: &str = include_str!("../tests/fixtures/ip-addr.json");

    #[test]
    fn nameservers_skip_loopback_and_ipv6() {
        let conf = "# x\nnameserver 127.0.0.53\nnameserver 172.28.112.1\nnameserver ::1\n nameserver 8.8.8.8\n";
        assert_eq!(parse_nameservers(conf), ["172.28.112.1", "8.8.8.8"]);
    }

    #[test]
    fn candidates_exclude_live_mounted_small_ro_and_non_disks() {
        let d = parse_lsblk(LSBLK, Some("/dev/sdb1")).unwrap();
        let names: Vec<_> = d.iter().map(|d| d.name.as_str()).collect();
        // sdb: medio live; sdc: montado; vdb: < 16 GiB; sdd: solo lectura; sr0 y loop0: no son discos.
        assert_eq!(names, ["sda", "nvme0n1", "vda"]);
        let sda = &d[0];
        assert_eq!(sda.partitions.len(), 2);
        assert_eq!(sda.partitions[0].fstype.as_deref(), Some("vfat"));
        assert_eq!(sda.partitions[0].label.as_deref(), Some("EFI"));
        assert_eq!(d[2].serial, "nidaltest");
        assert!(
            sda.describe().contains("Samsung SSD 870") && sda.describe().contains("S6PXNX0T123456")
        );
    }

    #[test]
    fn live_medium_as_whole_disk_or_mounted_part_is_excluded() {
        // Aunque lsblk no marque montaje, el origen de /run/live/medium excluye su disco.
        let d = parse_lsblk(LSBLK, Some("/dev/sda")).unwrap();
        assert!(!d.iter().any(|d| d.name == "sda"));
        // El medio en sdb1 está montado: sdb queda fuera también sin findmnt.
        let d = parse_lsblk(LSBLK, None).unwrap();
        assert!(!d.iter().any(|d| d.name == "sdb"));
    }

    #[test]
    fn old_lsblk_string_numbers() {
        let j = r#"{"blockdevices":[{"name":"vda","type":"disk","size":"21474836480","ro":"0","mountpoints":[null]}]}"#;
        let d = parse_lsblk(j, None).unwrap();
        assert_eq!((d[0].path.as_str(), d[0].size), ("/dev/vda", 21474836480));
        assert!(parse_lsblk("no json", None).is_err());
    }

    #[test]
    fn ifaces_from_fake_sysfs() {
        let t = tempfile::tempdir().unwrap();
        for (n, phys, carrier, mac) in [
            ("enp2s0", true, "0", "aa:00"),
            ("enp1s0", true, "1", "bb:11"),
            ("lo", false, "1", "00:00"),
            ("nidalbr0", false, "1", "cc:22"),
        ] {
            let d = t.path().join(n);
            std::fs::create_dir_all(&d).unwrap();
            if phys {
                std::fs::create_dir(d.join("device")).unwrap();
            }
            std::fs::write(d.join("carrier"), format!("{carrier}\n")).unwrap();
            std::fs::write(d.join("address"), format!("{mac}\n")).unwrap();
            std::fs::write(d.join("operstate"), "up\n").unwrap();
        }
        let addrs = parse_ip_addr(IP).unwrap();
        let v = list_ifaces_in(t.path(), &addrs);
        assert_eq!(
            v.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            ["enp1s0", "enp2s0"]
        );
        assert_eq!(v[0].ipv4, ["192.168.1.50/24"]);
        assert_eq!(auto_iface(&v).unwrap().name, "enp1s0");
        assert!(auto_iface(&v[1..]).is_none());
    }
}
