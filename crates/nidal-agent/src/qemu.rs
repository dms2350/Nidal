//! Generador tipado de la línea de comandos de QEMU.
//!
//! Conjunto cerrado de dispositivos; ningún campo de texto libre llega a la línea de comandos
//! sin validar (el agente corre como root).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirmwareCfg {
    Bios,
    Uefi { code: PathBuf, vars: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QemuConfig {
    pub name: String,
    pub vcpus: u32,
    pub memory_mb: u32,
    pub firmware: FirmwareCfg,
    pub disk: PathBuf,
    pub seed: PathBuf,
    pub tap: String,
    pub mac: String,
    pub qmp_sock: PathBuf,
    pub serial_sock: PathBuf,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum QemuError {
    #[error("{field}: valor no válido para la línea de comandos de QEMU: {value:?}")]
    InvalidValue { field: &'static str, value: String },
}

/// Los valores de las opciones de QEMU se separan con ','; una ruta con ',' inyectaría opciones.
fn text<'a>(field: &'static str, v: &'a str) -> Result<&'a str, QemuError> {
    if v.is_empty() || v.contains(',') || v.chars().any(char::is_control) {
        return Err(QemuError::InvalidValue {
            field,
            value: v.into(),
        });
    }
    Ok(v)
}

/// Además de lo anterior, absoluta: así QEMU no puede interpretarla como `json:` o `nbd:`.
fn path<'a>(field: &'static str, p: &'a Path) -> Result<&'a str, QemuError> {
    let s = p.to_str().unwrap_or("");
    if !p.is_absolute() {
        return Err(QemuError::InvalidValue {
            field,
            value: p.to_string_lossy().into(),
        });
    }
    text(field, s)
}

fn is_mac(s: &str) -> bool {
    let parts: Vec<&str> = s.split(':').collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Argumentos de `qemu-system-x86_64`, en orden fijo. La VM arranca congelada (`-S`).
pub fn qemu_args(cfg: &QemuConfig) -> Result<Vec<String>, QemuError> {
    let name = text("name", &cfg.name)?;
    let tap = text("tap", &cfg.tap)?;
    if !is_mac(&cfg.mac) {
        return Err(QemuError::InvalidValue {
            field: "mac",
            value: cfg.mac.clone(),
        });
    }
    let (disk, seed) = (path("disk", &cfg.disk)?, path("seed", &cfg.seed)?);
    let (qmp, serial) = (
        path("qmp_sock", &cfg.qmp_sock)?,
        path("serial_sock", &cfg.serial_sock)?,
    );

    let mut a: Vec<String> = [
        "-name".into(),
        format!("guest={name}"),
        "-no-user-config".into(),
        "-nodefaults".into(),
        "-machine".into(),
        // smm=off: con SMM el arranque BIOS de Debian 13 se reinicia en bucle bajo KVM anidado (WSL2).
        "q35,accel=kvm,smm=off".into(),
        "-cpu".into(),
        "host".into(),
        "-smp".into(),
        cfg.vcpus.to_string(),
        "-m".into(),
        cfg.memory_mb.to_string(),
        "-display".into(),
        "none".into(),
        "-S".into(),
        "-qmp".into(),
        format!("unix:{qmp},server=on,wait=off"),
        "-chardev".into(),
        format!("socket,id=serial0,path={serial},server=on,wait=off"),
        "-serial".into(),
        "chardev:serial0".into(),
        "-drive".into(),
        format!("file={disk},if=none,id=disk0,format=qcow2"),
        "-device".into(),
        "virtio-blk-pci,drive=disk0,bootindex=1".into(),
        "-drive".into(),
        format!("file={seed},if=none,id=seed0,format=raw,readonly=on"),
        "-device".into(),
        "virtio-blk-pci,drive=seed0".into(),
        "-netdev".into(),
        format!("tap,id=net0,ifname={tap},script=no,downscript=no"),
        "-device".into(),
        format!("virtio-net-pci,netdev=net0,mac={}", cfg.mac),
        "-device".into(),
        "virtio-rng-pci".into(),
    ]
    .into();

    if let FirmwareCfg::Uefi { code, vars } = &cfg.firmware {
        a.extend([
            "-drive".into(),
            format!(
                "if=pflash,format=raw,unit=0,readonly=on,file={}",
                path("uefi_code", code)?
            ),
            "-drive".into(),
            format!(
                "if=pflash,format=raw,unit=1,file={}",
                path("uefi_vars", vars)?
            ),
        ]);
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(firmware: FirmwareCfg) -> QemuConfig {
        QemuConfig {
            name: "web-1".into(),
            vcpus: 2,
            memory_mb: 2048,
            firmware,
            disk: "/var/lib/nidal/instances/X/disk0.qcow2".into(),
            seed: "/var/lib/nidal/instances/X/seed.iso".into(),
            tap: "nv123456789abc".into(),
            mac: "52:54:00:12:34:56".into(),
            qmp_sock: "/run/nidal/X/qmp.sock".into(),
            serial_sock: "/run/nidal/X/serial.sock".into(),
        }
    }

    #[test]
    fn bios() {
        insta::assert_snapshot!(qemu_args(&cfg(FirmwareCfg::Bios)).unwrap().join("\n"));
    }

    #[test]
    fn uefi() {
        let fw = FirmwareCfg::Uefi {
            code: "/usr/share/OVMF/OVMF_CODE_4M.fd".into(),
            vars: "/var/lib/nidal/instances/X/OVMF_VARS.fd".into(),
        };
        insta::assert_snapshot!(qemu_args(&cfg(fw)).unwrap().join("\n"));
    }

    #[test]
    fn rejects_unsafe_values() {
        let mut c = cfg(FirmwareCfg::Bios);
        c.disk = "/tmp/a,b.qcow2".into();
        assert!(matches!(
            qemu_args(&c),
            Err(QemuError::InvalidValue { field: "disk", .. })
        ));

        let mut c = cfg(FirmwareCfg::Bios);
        c.seed = "relativa.iso".into();
        assert!(qemu_args(&c).is_err());

        let mut c = cfg(FirmwareCfg::Bios);
        c.name = "x,debug-threads=on".into();
        assert!(qemu_args(&c).is_err());

        let mut c = cfg(FirmwareCfg::Bios);
        c.mac = "52:54:00:12:34:5g".into();
        assert!(qemu_args(&c).is_err());

        let c = cfg(FirmwareCfg::Uefi {
            code: "/a,b".into(),
            vars: "/v".into(),
        });
        assert!(qemu_args(&c).is_err());
    }
}
