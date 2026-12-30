//! USB del nodo: qué hay enchufado (sysfs) y pasarlo a una VM en marcha (`usb-host`).

use std::path::Path;

use anyhow::{Context, bail};
use nidal_common::{UsbDevice, is_usb_ref};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::qmp::Qmp;

/// Puertos del controlador de la VM para esto: el 1 es del puntero. Sin decir el puerto, QEMU pone un
/// concentrador USB 1.1 al llegar al último, y lo que cuelga de él va lento o no funciona.
const PORTS: [&str; 3] = ["2", "3", "4"];

/// Clase de los concentradores: no se pasan.
const HUB: &str = "09";

/// Lo que el nodo tiene montado o usa como intercambio: `mayor:menor` y nombre del dispositivo.
pub(crate) struct Mounted {
    numbers: Vec<String>,
    names: Vec<String>,
}

impl Mounted {
    pub(crate) fn now() -> std::io::Result<Self> {
        let mounts = std::fs::read_to_string("/proc/self/mountinfo")?;
        let swaps = std::fs::read_to_string("/proc/swaps").unwrap_or_default();
        Ok(Self::parse(&mounts, &swaps))
    }

    pub(crate) fn parse(mountinfo: &str, swaps: &str) -> Self {
        let source = |l: &str| {
            let (_, tail) = l.split_once(" - ")?;
            tail.split_whitespace().nth(1).map(str::to_owned)
        };
        let swaps = swaps.lines().filter_map(|l| l.split_whitespace().next());
        Self {
            numbers: mountinfo
                .lines()
                .filter_map(|l| l.split_whitespace().nth(2).map(str::to_owned))
                .collect(),
            names: mountinfo
                .lines()
                .filter_map(source)
                .chain(swaps.map(str::to_owned))
                .filter_map(|s| s.strip_prefix("/dev/").map(str::to_owned))
                .collect(),
        }
    }
}

fn read(p: &Path) -> Option<String> {
    let s = std::fs::read_to_string(p).ok()?;
    Some(s.trim().to_owned()).filter(|s| !s.is_empty())
}

pub(crate) fn entries(dir: &Path) -> Vec<std::fs::DirEntry> {
    std::fs::read_dir(dir)
        .map(|d| d.flatten().collect())
        .unwrap_or_default()
}

/// ¿Usa el nodo un disco (montado, intercambio, LVM o RAID) o una tarjeta de red de este dispositivo?
pub(crate) fn in_use(sys: &Path, device: &Path, mounted: &Mounted) -> bool {
    let of_device = |e: &std::fs::DirEntry| {
        std::fs::canonicalize(e.path()).is_ok_and(|real| real.starts_with(device))
    };
    let disk = entries(&sys.join("class/block")).iter().any(|e| {
        of_device(e)
            && (read(&e.path().join("dev")).is_some_and(|n| mounted.numbers.contains(&n))
                || mounted
                    .names
                    .contains(&e.file_name().to_string_lossy().into())
                || !entries(&e.path().join("holders")).is_empty())
    });
    disk || entries(&sys.join("class/net")).iter().any(|e| {
        of_device(e)
            && (e.path().join("master").exists()
                || read(&e.path().join("operstate")).as_deref() == Some("up"))
    })
}

fn list_in(sys: &Path, mounted: &Mounted) -> Vec<UsbDevice> {
    let mut out: Vec<UsbDevice> = entries(&sys.join("bus/usb/devices"))
        .iter()
        .filter_map(|e| {
            let port = e.file_name().into_string().ok()?;
            // Ni los controladores (`usb1`) ni las interfaces (`1-2:1.0`).
            if !is_usb_ref(&port) || port.contains(':') {
                return None;
            }
            let dir = std::fs::canonicalize(e.path()).ok()?;
            let attr = |name: &str| read(&dir.join(name));
            if attr("bDeviceClass").as_deref() == Some(HUB) {
                return None;
            }
            let name = [attr("manufacturer"), attr("product")];
            Some(UsbDevice {
                id: format!("{}:{}", attr("idVendor")?, attr("idProduct")?),
                name: name.into_iter().flatten().collect::<Vec<_>>().join(" "),
                in_use: in_use(sys, &dir, mounted),
                port,
            })
        })
        .collect();
    out.sort_by(|a, b| a.port.cmp(&b.port));
    out
}

pub fn list() -> anyhow::Result<Vec<UsbDevice>> {
    Ok(list_in(Path::new("/sys"), &Mounted::now()?))
}

/// `id` del dispositivo en QEMU, que no admite dos puntos.
fn qemu_id(device: &str) -> String {
    format!("usb-{}", device.replace(':', "-"))
}

/// Argumentos de `device_add`. Si no está enchufado, QEMU lo espera.
fn device_args(device: &str, port: &str) -> anyhow::Result<Value> {
    if !is_usb_ref(device) {
        bail!("dispositivo USB no válido: {device:?}");
    }
    let mut args = json!({ "driver": "usb-host", "id": qemu_id(device), "port": port });
    if let Some((vendor, product)) = device.split_once(':') {
        args["vendorid"] = u16::from_str_radix(vendor, 16)?.into();
        args["productid"] = u16::from_str_radix(product, 16)?.into();
    } else if let Some((bus, path)) = device.split_once('-') {
        args["hostbus"] = bus.parse::<u8>()?.into();
        args["hostport"] = path.into();
    }
    Ok(args)
}

/// Deja la VM con los dispositivos `want` y ninguno más.
pub async fn set<S: AsyncRead + AsyncWrite + Unpin>(
    qmp: &mut Qmp<S>,
    want: &[String],
) -> anyhow::Result<()> {
    let args = json!({ "path": "/machine/peripheral" });
    let all = qmp.execute("qom-list", Some(args)).await?;
    let now: Vec<&str> = all
        .as_array()
        .context("qom-list no devolvió una lista")?
        .iter()
        .filter_map(|d| d["name"].as_str())
        .filter(|n| n.starts_with("usb-"))
        .collect();
    let mut taken = vec![];
    for id in &now {
        if want.iter().any(|d| qemu_id(d) == *id) {
            let args = json!({ "path": format!("/machine/peripheral/{id}"), "property": "port" });
            let port = qmp.execute("qom-get", Some(args)).await?;
            taken.push(port.as_str().unwrap_or_default().to_owned());
        } else {
            qmp.execute("device_del", Some(json!({ "id": id }))).await?;
        }
    }
    let new: Vec<&String> = want
        .iter()
        .filter(|d| !now.contains(&qemu_id(d).as_str()))
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    let host = list()?;
    for device in new {
        // QEMU se lo quitaría al nodo sin preguntar.
        if host.iter().any(|h| h.in_use && h.matches(device)) {
            bail!("el nodo está usando el dispositivo USB {device}");
        }
        let port = PORTS
            .into_iter()
            .find(|p| !taken.iter().any(|t| t == p))
            .context("la VM no tiene más puertos USB libres")?;
        qmp.execute("device_add", Some(device_args(device, port)?))
            .await
            .with_context(|| format!("no se pudo conectar el USB {device}"))?;
        taken.push(port.to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn lists_devices_and_marks_what_the_node_uses() {
        let tmp = tempfile::tempdir().unwrap();
        let sys = tmp.path();
        let write = |path: &str, text: &str| {
            let p = sys.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        for d in ["bus/usb/devices", "class/block", "class/net"] {
            std::fs::create_dir_all(sys.join(d)).unwrap();
        }
        // Un concentrador con cuatro discos y una red, y un teclado sin nombre.
        for (dev, class, id, name) in [
            ("1-1", "09", "1d6b:0002", "Hub"),
            ("1-1.1", "00", "0781:5581", "Montado"),
            ("1-1.2", "00", "0781:5582", "Libre"),
            ("1-1.3", "00", "0781:5583", "LVM"),
            ("1-1.4", "00", "0781:5584", "Swap"),
            ("1-1.5", "00", "0bda:8153", "Red"),
            ("2-3", "00", "046d:c31c", ""),
        ] {
            let dir = if dev.starts_with("1-1.") {
                format!("devices/usb1/1-1/{dev}")
            } else {
                format!("devices/{dev}")
            };
            let (vendor, product) = id.split_once(':').unwrap();
            for (f, v) in [
                ("bDeviceClass", class),
                ("idVendor", vendor),
                ("idProduct", product),
                ("product", name),
            ] {
                write(&format!("{dir}/{f}"), &format!("{v}\n"));
            }
            symlink(sys.join(&dir), sys.join("bus/usb/devices").join(dev)).unwrap();
        }
        for other in ["usb1", "1-1:1.0"] {
            std::fs::create_dir(sys.join("bus/usb/devices").join(other)).unwrap();
        }
        for (class, dev, name, file, value) in [
            ("block", "1-1.1", "sda1", "dev", "8:1"),
            ("block", "1-1.2", "sdb", "dev", "8:16"),
            ("block", "1-1.3", "sdc", "holders/dm-0", ""),
            ("block", "1-1.4", "sdd2", "dev", "8:50"),
            ("net", "1-1.5", "eth1", "operstate", "up"),
        ] {
            let dir = format!("devices/usb1/1-1/{dev}/{dev}:1.0/{name}");
            write(&format!("{dir}/{file}"), value);
            symlink(sys.join(dir), sys.join("class").join(class).join(name)).unwrap();
        }
        let mounted = Mounted::parse(
            "36 25 8:1 / /mnt rw - ext4 /dev/sda1 rw\n37 25 0:5 / /dev rw - devtmpfs udev rw\n",
            "Filename Type Size Used Priority\n/dev/sdd2 partition 1 0 -2\n",
        );
        let got: Vec<_> = list_in(sys, &mounted)
            .into_iter()
            .map(|d| (d.port, d.id, d.name, d.in_use))
            .collect();
        let want = [
            ("1-1.1", "0781:5581", "Montado", true),
            ("1-1.2", "0781:5582", "Libre", false),
            ("1-1.3", "0781:5583", "LVM", true),
            ("1-1.4", "0781:5584", "Swap", true),
            ("1-1.5", "0bda:8153", "Red", true),
            ("2-3", "046d:c31c", "", false),
        ]
        .map(|(p, i, n, u)| (p.to_owned(), i.to_owned(), n.to_owned(), u));
        assert_eq!(got, want);
    }

    #[test]
    fn device_args_by_id_and_by_port() {
        assert_eq!(
            device_args("046d:c31c", "2").unwrap(),
            json!({"driver": "usb-host", "id": "usb-046d-c31c", "port": "2", "vendorid": 0x046d, "productid": 0xc31c})
        );
        assert_eq!(
            device_args("1-2.3", "4").unwrap(),
            json!({"driver": "usb-host", "id": "usb-1-2.3", "port": "4", "hostbus": 1, "hostport": "2.3"})
        );
        assert!(device_args("1-2,x=y", "2").is_err());
    }
}
