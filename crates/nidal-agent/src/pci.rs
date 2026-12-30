//! Dispositivos PCI del nodo (sysfs y la base de datos de udev), solo para verlos (docs/fase59-plan.md).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Context;
use nidal_common::PciDevice;

use crate::usb::{Mounted, entries, in_use};

/// `udevadm info --query=property` de varios dispositivos: cada uno empieza por su `DEVPATH`.
fn parse(udev: &str) -> Vec<HashMap<&str, &str>> {
    let mut out: Vec<HashMap<&str, &str>> = vec![];
    for (key, value) in udev.lines().filter_map(|l| l.split_once('=')) {
        if key == "DEVPATH" {
            out.push(HashMap::new());
        }
        if let Some(d) = out.last_mut() {
            d.insert(key, value);
        }
    }
    out
}

fn list_in(sys: &Path, udev: &str, mounted: &Mounted) -> Vec<PciDevice> {
    let mut out: Vec<PciDevice> = parse(udev)
        .iter()
        .filter_map(|d| {
            let get = |key: &str| d.get(key).copied().unwrap_or_default().to_owned();
            let address = get("PCI_SLOT_NAME");
            let dir = sys.join("bus/pci/devices").join(&address);
            let real = std::fs::canonicalize(&dir).ok()?;
            let group = std::fs::read_link(dir.join("iommu_group")).ok();
            let subclass = get("ID_PCI_SUBCLASS_FROM_DATABASE");
            Some(PciDevice {
                id: get("PCI_ID").to_lowercase(),
                vendor: get("ID_VENDOR_FROM_DATABASE"),
                name: get("ID_MODEL_FROM_DATABASE"),
                class: match subclass.is_empty() {
                    true => get("ID_PCI_CLASS_FROM_DATABASE"),
                    false => subclass,
                },
                driver: get("DRIVER"),
                iommu_group: group.and_then(|g| g.file_name()?.to_str()?.parse().ok()),
                in_use: in_use(sys, &real, mounted),
                address,
            })
        })
        .collect();
    out.sort_by(|a, b| a.address.cmp(&b.address));
    out
}

pub async fn list() -> anyhow::Result<Vec<PciDevice>> {
    let sys = Path::new("/sys");
    let devices = entries(&sys.join("bus/pci/devices"));
    // Sin ninguno, `udevadm` fallaría.
    if devices.is_empty() {
        return Ok(vec![]);
    }
    let out = tokio::process::Command::new("udevadm")
        .args(["info", "--query=property"])
        .args(devices.iter().map(|d| d.path()))
        .output()
        .await
        .context("no se pudo ejecutar udevadm")?;
    anyhow::ensure!(
        out.status.success(),
        "udevadm falló: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(list_in(
        sys,
        &String::from_utf8_lossy(&out.stdout),
        &Mounted::now()?,
    ))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn devices_with_their_group() {
        let tmp = tempfile::tempdir().unwrap();
        let sys = tmp.path().canonicalize().unwrap();
        for d in ["bus/pci/devices", "class/net", "kernel/iommu_groups/14"] {
            std::fs::create_dir_all(sys.join(d)).unwrap();
        }
        for address in ["0000:01:00.0", "0000:02:00.0"] {
            let dir = sys.join("devices/pci0000:00").join(address);
            std::fs::create_dir_all(dir.join("net/eno1")).unwrap();
            symlink(&dir, sys.join("bus/pci/devices").join(address)).unwrap();
        }
        let net = sys.join("devices/pci0000:00/0000:02:00.0/net/eno1");
        std::fs::write(net.join("operstate"), "up\n").unwrap();
        symlink(&net, sys.join("class/net/eno1")).unwrap();
        symlink(
            sys.join("kernel/iommu_groups/14"),
            sys.join("bus/pci/devices/0000:01:00.0/iommu_group"),
        )
        .unwrap();
        let udev = "DEVPATH=/devices/pci0000:00/0000:02:00.0\nPCI_ID=10EC:8168\nPCI_SLOT_NAME=0000:02:00.0\n\
                    DEVPATH=/devices/pci0000:00/0000:01:00.0\nDRIVER=nouveau\nPCI_ID=10DE:1C82\nPCI_SLOT_NAME=0000:01:00.0\n\
                    ID_PCI_CLASS_FROM_DATABASE=Display controller\nID_PCI_SUBCLASS_FROM_DATABASE=VGA compatible controller\n\
                    ID_VENDOR_FROM_DATABASE=NVIDIA Corporation\nID_MODEL_FROM_DATABASE=GP107 [GeForce GTX 1050 Ti]\n\
                    DEVPATH=/devices/pci0000:00/0000:03:00.0\nPCI_SLOT_NAME=0000:03:00.0\n";
        let list = list_in(&sys, udev, &Mounted::parse("", ""));
        assert_eq!(list.len(), 2, "el que ya no está no sale: {list:?}");
        assert_eq!(
            list[0],
            PciDevice {
                address: "0000:01:00.0".into(),
                id: "10de:1c82".into(),
                vendor: "NVIDIA Corporation".into(),
                name: "GP107 [GeForce GTX 1050 Ti]".into(),
                class: "VGA compatible controller".into(),
                driver: "nouveau".into(),
                iommu_group: Some(14),
                in_use: false,
            }
        );
        assert_eq!((list[1].iommu_group, list[1].in_use), (None, true));
    }

    #[tokio::test]
    #[ignore = "usa los dispositivos del equipo"]
    async fn real_devices() {
        let list = list().await.unwrap();
        println!("{list:#?}");
        assert!(list.iter().all(|d| d.id.len() == 9));
    }
}
