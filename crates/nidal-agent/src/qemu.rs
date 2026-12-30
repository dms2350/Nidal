//! Generador tipado de la línea de comandos de QEMU.
//!
//! Conjunto cerrado de dispositivos; ningún campo de texto libre llega a la línea de comandos
//! sin validar (el agente corre como root).

use std::path::{Path, PathBuf};

use nidal_common::{
    DiskBus, DiskCache, DiskOptions, Display, ExtraNic, MAX_DATA_DISKS, MAX_EXTRA_NICS, NicModel,
    disk_options_at,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirmwareCfg {
    Bios,
    Uefi {
        code: PathBuf,
        vars: PathBuf,
        /// Secure Boot: solo el firmware, en modo SMM, puede escribir las variables.
        secure: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QemuConfig {
    pub name: String,
    /// Modelo de CPU de QEMU (`host` o uno genérico ya validado por el control).
    pub cpu: String,
    pub vcpus: u32,
    pub memory_mb: u32,
    /// Tope para añadir vCPU y RAM en caliente (`maxcpus` y `maxmem`).
    pub max_vcpus: u32,
    pub max_memory_mb: u32,
    pub firmware: FirmwareCfg,
    pub disk: PathBuf,
    /// Disco `cidata` de cloud-init; solo con imágenes cloud.
    pub seed: Option<PathBuf>,
    /// ISO de cada unidad de CD (`None` = vacía).
    pub cdroms: [Option<PathBuf>; 2],
    pub tap: String,
    pub mac: String,
    pub disk_bus: DiskBus,
    pub nic_model: NicModel,
    pub display: Display,
    /// Devolver al nodo la RAM libre del invitado.
    pub balloon: bool,
    /// El reloj, en la hora local del host y no en UTC.
    pub rtc_local: bool,
    /// `InstanceSpec::boot_order`.
    pub boot_order: Vec<String>,
    /// Discos de datos: (hueco 1 a 3, ruta, en su puerto PCIe), en el mismo bus que el del sistema.
    pub data_disks: Vec<(u8, PathBuf, bool)>,
    /// Las de los discos que no las llevan por defecto (`InstanceSpec::disk_options`).
    pub disk_options: Vec<(u8, DiskOptions)>,
    /// Tarjetas adicionales, con su tap.
    pub extra_nics: Vec<(String, ExtraNic)>,
    pub qmp_sock: PathBuf,
    pub serial_sock: PathBuf,
    /// Canal del QEMU Guest Agent (si el invitado lo tiene instalado).
    pub qga_sock: PathBuf,
    /// VNC sin contraseña, solo por socket Unix: la autenticación la hace el proxy del control.
    pub vnc_sock: PathBuf,
    /// Socket de control de `swtpm`, si la VM lleva TPM.
    pub tpm_sock: Option<PathBuf>,
    /// Carpetas del nodo: etiqueta y socket de su `virtiofsd`.
    pub folders: Vec<(String, PathBuf)>,
    /// Destino de una migración en vivo: QEMU espera el estado (`-incoming defer`) hasta `migrate-incoming`.
    pub incoming: bool,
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

/// TRIM: lo que el invitado libera (fstrim, o discard en el montaje) se devuelve al qcow2, y los
/// bloques escritos a cero se liberan igual.
const DISCARD: &str = "discard=unmap,detect-zeroes=unmap";

/// `-drive` del disco `slot`; el de uno de datos en caliente se da igual, por `drive_add`.
pub fn data_drive(slot: u8, p: &Path, o: &DiskOptions) -> Result<String, QemuError> {
    let p = path(if slot == 0 { "disk" } else { "data_disk" }, p)?;
    let discard = if o.discard {
        DISCARD
    } else {
        "discard=ignore,detect-zeroes=off"
    };
    let mut drive = format!("file={p},if=none,id=disk{slot},format=qcow2,{discard}");
    drive += match o.cache {
        DiskCache::Writeback => "", // El de QEMU por defecto.
        DiskCache::None => ",cache=none",
        DiskCache::Writethrough => ",cache=writethrough",
        DiskCache::Directsync => ",cache=directsync",
    };
    for (name, value, unit) in [
        ("bps-read", o.read_mbps, 1_000_000),
        ("bps-write", o.write_mbps, 1_000_000),
        ("iops-read", o.read_iops, 1),
        ("iops-write", o.write_iops, 1),
    ] {
        if let Some(v) = value {
            drive += &format!(",throttling.{name}={}", u64::from(v) * unit);
        }
    }
    Ok(drive)
}

/// Los discos SATA dicen sus vueltas por minuto; con 1, el invitado los trata como SSD.
fn sata_ssd(o: &DiskOptions) -> &'static str {
    if o.ssd { ",rotation_rate=1" } else { "" }
}

pub fn nic_device(m: NicModel) -> &'static str {
    match m {
        NicModel::Virtio => "virtio-net-pci",
        NicModel::E1000 => "e1000",
        NicModel::E1000e => "e1000e",
        NicModel::Vmxnet3 => "vmxnet3",
    }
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
    let boot = |device: String| {
        let order = cfg.boot_order.iter().map(String::as_str);
        let place = match cfg.boot_order.is_empty() {
            true => ["disk0", "cd0"].into_iter().position(|d| d == device),
            false => order.into_iter().position(|d| d == device),
        };
        place.map_or(String::new(), |n| format!(",bootindex={}", n + 1))
    };
    let system = disk_options_at(&cfg.disk_options, 0);
    let seed = cfg.seed.as_deref().map(|p| path("seed", p)).transpose()?;
    let cdroms = [
        cfg.cdroms[0]
            .as_deref()
            .map(|p| path("cdrom0", p))
            .transpose()?,
        cfg.cdroms[1]
            .as_deref()
            .map(|p| path("cdrom1", p))
            .transpose()?,
    ];
    let (qmp, serial, qga, vnc) = (
        path("qmp_sock", &cfg.qmp_sock)?,
        path("serial_sock", &cfg.serial_sock)?,
        path("qga_sock", &cfg.qga_sock)?,
        path("vnc_sock", &cfg.vnc_sock)?,
    );

    let shared = !cfg.folders.is_empty();
    let secure = matches!(cfg.firmware, FirmwareCfg::Uefi { secure: true, .. });
    let mut a: Vec<String> = [
        "-name".into(),
        format!("guest={name}"),
        "-no-user-config".into(),
        "-nodefaults".into(),
        "-machine".into(),
        // SMM solo con Secure Boot, que lo exige: con él, el arranque BIOS de Debian 13 se reinicia
        // en bucle bajo KVM anidado (WSL2).
        format!(
            "q35,accel=kvm,smm={}{}",
            if secure { "on" } else { "off" },
            if shared { ",memory-backend=ram0" } else { "" }
        ),
        "-cpu".into(),
        cfg.cpu.clone(),
        "-smp".into(),
        format!("{},maxcpus={}", cfg.vcpus, cfg.max_vcpus.max(cfg.vcpus)),
        "-m".into(),
        match shared {
            // shortcut: la RAM no crece en caliente, porque los módulos añadidos no se comparten con
            // virtiofsd; si hace falta, añadirlos también como `memory-backend-memfd`.
            true => format!("{}M", cfg.memory_mb),
            false => format!(
                "{}M,slots={},maxmem={}M",
                cfg.memory_mb,
                crate::hotplug::MEM_SLOTS,
                cfg.max_memory_mb.max(cfg.memory_mb)
            ),
        },
        "-display".into(),
        "none".into(),
        "-S".into(),
        "-vnc".into(),
        format!("unix:{vnc}"),
        // Con -nodefaults no hay tarjeta gráfica; el puntero absoluto es para noVNC.
        "-device".into(),
        match cfg.display {
            Display::Std => "VGA".into(),
            Display::Virtio => "virtio-vga".into(),
            // Un puerto vacío en su sitio: sin él, las tarjetas de red cambiarían de dirección y, en
            // el invitado, de nombre.
            Display::None => format!(
                "pcie-root-port,id=nogpu,bus=pcie.0,chassis={}",
                MAX_DATA_DISKS + MAX_EXTRA_NICS + 1
            ),
        },
        "-device".into(),
        "qemu-xhci".into(),
        "-device".into(),
        "usb-tablet".into(),
        "-qmp".into(),
        format!("unix:{qmp},server=on,wait=off"),
        "-chardev".into(),
        format!("socket,id=serial0,path={serial},server=on,wait=off"),
        "-serial".into(),
        "chardev:serial0".into(),
        "-chardev".into(),
        format!("socket,id=qga0,path={qga},server=on,wait=off"),
        "-device".into(),
        "virtio-serial".into(),
        "-device".into(),
        "virtserialport,chardev=qga0,name=org.qemu.guest_agent.0".into(),
        "-drive".into(),
        data_drive(0, &cfg.disk, &system)?,
        "-device".into(),
        // SATA: el AHCI integrado de q35; los puertos 0 y 1 son de los CD.
        match cfg.disk_bus {
            DiskBus::Virtio => format!(
                "virtio-blk-pci,drive=disk0,iothread=io0{}",
                boot("disk0".into())
            ),
            DiskBus::Sata => format!(
                "ide-hd,drive=disk0,bus=ide.2{}{}",
                boot("disk0".into()),
                sata_ssd(&system)
            ),
        },
        "-netdev".into(),
        format!("tap,id=net0,ifname={tap},script=no,downscript=no"),
        "-device".into(),
        format!(
            "{},netdev=net0,mac={}{}",
            nic_device(cfg.nic_model),
            cfg.mac,
            boot("net0".into())
        ),
        "-device".into(),
        "virtio-rng-pci".into(),
    ]
    .into();
    // Un hilo de E/S por disco virtio: su E/S no compite con la CPU virtual ni con los otros discos.
    if cfg.disk_bus == DiskBus::Virtio {
        a.extend(["-object".into(), "iothread,id=io0".into()]);
    }
    if cfg.incoming {
        a.extend(["-incoming".into(), "defer".into()]);
    }

    // Un puerto PCIe por hueco: el bus raíz de q35 no admite conectar discos en caliente. Con
    // dirección fija, para no mover las tarjetas de red, que toman la primera libre.
    if cfg.disk_bus == DiskBus::Virtio {
        for slot in 1..=MAX_DATA_DISKS {
            a.extend([
                "-device".into(),
                format!(
                    "pcie-root-port,id=hp{slot},bus=pcie.0,chassis={slot},addr=0x{:x}",
                    0x10 + slot
                ),
            ]);
        }
    }

    for (slot, p, port) in &cfg.data_disks {
        // ide.3 a ide.5: los puertos AHCI que quedan tras los CD (0, 1) y el sistema (2).
        if !(1..=MAX_DATA_DISKS).contains(slot) {
            return Err(QemuError::InvalidValue {
                field: "data_disks",
                value: slot.to_string(),
            });
        }
        let o = disk_options_at(&cfg.disk_options, *slot);
        let first = boot(format!("disk{slot}"));
        a.extend([
            "-drive".into(),
            data_drive(*slot, p, &o)?,
            "-device".into(),
            match cfg.disk_bus {
                DiskBus::Virtio if *port => {
                    format!("virtio-blk-pci,id=data{slot},bus=hp{slot},drive=disk{slot},iothread=io{slot}{first}")
                }
                DiskBus::Virtio => format!("virtio-blk-pci,drive=disk{slot},iothread=io{slot}{first}"),
                DiskBus::Sata => format!("ide-hd,drive=disk{slot},bus=ide.{}{first}{}", slot + 2, sata_ssd(&o)),
            },
        ]);
        if cfg.disk_bus == DiskBus::Virtio {
            a.extend(["-object".into(), format!("iothread,id=io{slot}")]);
        }
    }

    // Otro por tarjeta extra, sea cual sea el bus de los discos. En las funciones de una sola
    // dirección, al final del bus, para no mover nada de lo que ya hay en él.
    for slot in 1..=MAX_EXTRA_NICS {
        let multi = if slot == 1 { ",multifunction=on" } else { "" };
        a.extend([
            "-device".into(),
            format!(
                "pcie-root-port,id=np{slot},bus=pcie.0,chassis={},slot={slot},addr=0x1e.{}{multi}",
                MAX_DATA_DISKS + slot,
                slot - 1
            ),
        ]);
    }
    for (tap, nic) in &cfg.extra_nics {
        let (tap, slot, mac) = (text("tap", tap)?, nic.slot, &nic.mac);
        if !is_mac(mac) {
            return Err(QemuError::InvalidValue {
                field: "mac",
                value: mac.clone(),
            });
        }
        if !(1..=MAX_EXTRA_NICS).contains(&slot) {
            return Err(QemuError::InvalidValue {
                field: "extra_nics",
                value: slot.to_string(),
            });
        }
        let port = match nic.port {
            true => format!(",id=nic{slot},bus=np{slot}"),
            false => String::new(),
        };
        a.extend([
            "-netdev".into(),
            format!("tap,id=net{slot},ifname={tap},script=no,downscript=no"),
            "-device".into(),
            format!(
                "{}{port},netdev=net{slot},mac={mac}{}",
                nic_device(nic.model),
                boot(format!("net{slot}"))
            ),
        ]);
    }

    if let Some(seed) = seed {
        a.extend([
            "-drive".into(),
            format!("file={seed},if=none,id=seed0,format=raw,readonly=on"),
            "-device".into(),
            "virtio-blk-pci,drive=seed0".into(),
        ]);
    }
    // Dos unidades de CD, vacías o con medio. `format=raw` explícito: QEMU no debe adivinar el
    // formato de un fichero subido por un usuario.
    for (n, iso) in cdroms.iter().enumerate() {
        let media = iso.map_or(String::new(), |p| format!(",file={p},format=raw"));
        let boot = boot(format!("cd{n}"));
        a.extend([
            "-drive".into(),
            format!("if=none,id=cd{n},media=cdrom,readonly=on{media}"),
            "-device".into(),
            format!("ide-cd,drive=cd{n},id=cdrom{n},bus=ide.{n}{boot}"),
        ]);
    }

    if let FirmwareCfg::Uefi { code, vars, .. } = &cfg.firmware {
        if secure {
            a.extend([
                "-global".into(),
                "driver=cfi.pflash01,property=secure,value=on".into(),
            ]);
        }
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
    if let Some(sock) = &cfg.tpm_sock {
        a.extend([
            "-chardev".into(),
            format!("socket,id=tpm0,path={}", path("tpm_sock", sock)?),
            "-tpmdev".into(),
            "emulator,id=tpm0,chardev=tpm0".into(),
            "-device".into(),
            "tpm-crb,tpmdev=tpm0".into(),
        ]);
    }
    if cfg.rtc_local {
        a.extend(["-rtc".into(), "base=localtime".into()]);
    }
    // El último, para no mover a los demás en el bus.
    if cfg.balloon {
        a.extend([
            "-device".into(),
            "virtio-balloon-pci,id=balloon0,free-page-reporting=on".into(),
        ]);
    }
    if shared {
        a.extend([
            "-object".into(),
            format!(
                "memory-backend-memfd,id=ram0,size={}M,share=on",
                cfg.memory_mb
            ),
        ]);
    }
    for (n, (tag, sock)) in cfg.folders.iter().enumerate() {
        let (tag, sock) = (text("folders", tag)?, path("folders", sock)?);
        a.extend([
            "-chardev".into(),
            format!("socket,id=fs{n},path={sock}"),
            "-device".into(),
            format!("vhost-user-fs-pci,chardev=fs{n},tag={tag},queue-size=1024"),
        ]);
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(firmware: FirmwareCfg) -> QemuConfig {
        QemuConfig {
            cpu: "host".into(),
            name: "web-1".into(),
            vcpus: 2,
            memory_mb: 2048,
            max_vcpus: 8,
            max_memory_mb: 7936,
            firmware,
            disk: "/var/lib/nidal/instances/X/disk0.qcow2".into(),
            seed: Some("/var/lib/nidal/instances/X/seed.iso".into()),
            cdroms: [None, None],
            tap: "nv123456789abc".into(),
            mac: "52:54:00:12:34:56".into(),
            disk_bus: DiskBus::Virtio,
            nic_model: NicModel::Virtio,
            display: Display::Std,
            balloon: false,
            rtc_local: false,
            boot_order: vec![],
            data_disks: vec![],
            disk_options: vec![],
            extra_nics: vec![],
            qmp_sock: "/run/nidal/X/qmp.sock".into(),
            serial_sock: "/run/nidal/X/serial.sock".into(),
            qga_sock: "/run/nidal/X/qga.sock".into(),
            vnc_sock: "/run/nidal/X/vnc.sock".into(),
            tpm_sock: None,
            folders: vec![],
            incoming: false,
        }
    }

    #[test]
    fn iso() {
        let mut c = cfg(FirmwareCfg::Bios);
        c.seed = None;
        c.cdroms[0] = Some("/var/lib/nidal/images/alpine-virt.iso".into());
        insta::assert_snapshot!(qemu_args(&c).unwrap().join("\n"));
    }

    #[test]
    fn folders_go_last_with_shared_memory() {
        let mut c = cfg(FirmwareCfg::Bios);
        let plain = qemu_args(&c).unwrap();
        c.folders = vec![("fotos".into(), "/run/nidal/X/fs0.sock".into())];
        let args = qemu_args(&c).unwrap();
        assert!(args.contains(&"q35,accel=kvm,smm=off,memory-backend=ram0".to_owned()));
        assert!(args.contains(&"2048M".to_owned()));
        // Detrás de todo lo demás, que así no cambia de sitio en el bus.
        assert_eq!(
            args[plain.len()..],
            [
                "-object",
                "memory-backend-memfd,id=ram0,size=2048M,share=on",
                "-chardev",
                "socket,id=fs0,path=/run/nidal/X/fs0.sock",
                "-device",
                "vhost-user-fs-pci,chardev=fs0,tag=fotos,queue-size=1024",
            ]
        );
        c.folders[0].0 = "a,b".into();
        assert!(qemu_args(&c).is_err());
    }

    #[test]
    fn data_disks_follow_the_system_disk_bus() {
        let mut c = cfg(FirmwareCfg::Bios);
        c.data_disks = vec![(1, "/var/lib/nidal/instances/X/disk1.qcow2".into(), false)];
        let args = qemu_args(&c).unwrap();
        assert!(args.contains(
            &"file=/var/lib/nidal/instances/X/disk1.qcow2,if=none,id=disk1,format=qcow2,discard=unmap,detect-zeroes=unmap"
                .to_owned()
        ));
        assert!(args.contains(&"virtio-blk-pci,drive=disk1,iothread=io1".to_owned()));
        assert!(args.contains(&"iothread,id=io1".to_owned()));
        // Con puerto propio (v0.20) lleva el `id` con el que se quita en caliente.
        c.data_disks[0].2 = true;
        assert!(
            qemu_args(&c)
                .unwrap()
                .contains(&"virtio-blk-pci,id=data1,bus=hp1,drive=disk1,iothread=io1".to_owned())
        );
        c.disk_bus = DiskBus::Sata;
        assert!(
            qemu_args(&c)
                .unwrap()
                .contains(&"ide-hd,drive=disk1,bus=ide.3".to_owned())
        );
        c.data_disks[0].0 = 4;
        assert!(qemu_args(&c).is_err());
    }

    #[test]
    fn disk_options_reach_the_command_line() {
        let mut c = cfg(FirmwareCfg::Bios);
        c.disk_bus = DiskBus::Sata;
        let o = DiskOptions {
            cache: DiskCache::None,
            discard: false,
            ssd: true,
            read_mbps: Some(50),
            write_iops: Some(300),
            ..Default::default()
        };
        c.disk_options = vec![(0, o)];
        let args = qemu_args(&c).unwrap();
        assert!(args.iter().any(|a| a.ends_with(
            "id=disk0,format=qcow2,discard=ignore,detect-zeroes=off,cache=none,throttling.bps-read=50000000,throttling.iops-write=300"
        )));
        assert!(
            args.contains(&"ide-hd,drive=disk0,bus=ide.2,bootindex=1,rotation_rate=1".to_owned())
        );
    }

    #[test]
    fn extra_nics_get_their_own_tap_and_model() {
        let mut c = cfg(FirmwareCfg::Bios);
        c.extra_nics = vec![(
            "nv123456789abc1".into(),
            ExtraNic {
                slot: 1,
                mac: "52:54:00:aa:bb:cc".into(),
                bridge: "nidalbr0".into(),
                model: NicModel::Vmxnet3,
                port: false,
                options: Default::default(),
            },
        )];
        let args = qemu_args(&c).unwrap();
        assert!(
            args.contains(&"tap,id=net1,ifname=nv123456789abc1,script=no,downscript=no".to_owned())
        );
        assert!(args.contains(&"vmxnet3,netdev=net1,mac=52:54:00:aa:bb:cc".to_owned()));
        // Con puerto propio (v0.21) lleva el `id` con el que se quita en caliente.
        c.extra_nics[0].1.port = true;
        assert!(
            qemu_args(&c)
                .unwrap()
                .contains(&"vmxnet3,id=nic1,bus=np1,netdev=net1,mac=52:54:00:aa:bb:cc".to_owned())
        );
        c.extra_nics[0].1.slot = 8;
        assert!(qemu_args(&c).is_err());
        c.extra_nics[0].1.slot = 1;
        c.extra_nics[0].1.mac = "52:54:00:aa:bb".into();
        assert!(qemu_args(&c).is_err());
    }

    #[test]
    fn sata_disk_and_e1000_nic_for_imported_guests() {
        let mut c = cfg(FirmwareCfg::Bios);
        (c.disk_bus, c.nic_model) = (DiskBus::Sata, NicModel::E1000);
        let args = qemu_args(&c).unwrap();
        assert!(args.contains(&"ide-hd,drive=disk0,bus=ide.2,bootindex=1".to_owned()));
        assert!(args.contains(&"e1000,netdev=net0,mac=52:54:00:12:34:56".to_owned()));
        assert!(
            !args
                .iter()
                .any(|a| a.starts_with("virtio-blk-pci,drive=disk0"))
        );
        // El AHCI no admite iothread.
        assert!(!args.iter().any(|a| a.starts_with("iothread")));
        // Ni sus discos necesitan puerto; las tarjetas de red, sí.
        assert!(!args.iter().any(|a| a.starts_with("pcie-root-port,id=hp")));
        assert!(args.iter().any(|a| a.starts_with("pcie-root-port,id=np7")));
    }

    #[test]
    fn vnc_is_only_a_unix_socket() {
        let args = qemu_args(&cfg(FirmwareCfg::Bios)).unwrap();
        let i = args.iter().position(|a| a == "-vnc").unwrap();
        assert_eq!(args[i + 1], "unix:/run/nidal/X/vnc.sock");
        assert_eq!(args.iter().filter(|a| *a == "-vnc").count(), 1);
    }

    #[test]
    fn boot_order_and_local_time() {
        let mut c = cfg(FirmwareCfg::Bios);
        c.data_disks = vec![(2, "/v/disk2.qcow2".into(), true)];
        let index = |c: &QemuConfig| -> Vec<String> {
            let args = qemu_args(c).unwrap();
            let mut out: Vec<String> = args
                .iter()
                .filter_map(|a| {
                    let (device, n) = a.split_once(",bootindex=")?;
                    let id = device
                        .split([','])
                        .find_map(|p| p.strip_prefix("drive=").or(p.strip_prefix("netdev=")))?;
                    Some(format!("{} {id}", n.split(',').next()?))
                })
                .collect();
            out.sort();
            out
        };
        assert_eq!(index(&c), ["1 disk0", "2 cd0"]);
        // El disco 3 ya no está: los demás siguen en su orden.
        c.boot_order = ["net0", "disk3", "disk2", "cd1"].map(Into::into).into();
        assert_eq!(index(&c), ["1 net0", "3 disk2", "4 cd1"]);
        c.disk_bus = DiskBus::Sata;
        assert_eq!(index(&c), ["1 net0", "3 disk2", "4 cd1"]);
        let has_rtc = |c: &QemuConfig| qemu_args(c).unwrap().contains(&"base=localtime".into());
        assert!(!has_rtc(&c));
        c.rtc_local = true;
        assert!(has_rtc(&c));
    }

    #[test]
    fn display_and_balloon_do_not_move_other_devices() {
        let mut c = cfg(FirmwareCfg::Bios);
        let std = qemu_args(&c).unwrap();
        let gpu = std.iter().position(|a| a == "VGA").unwrap();
        c.balloon = true;
        for (display, device) in [
            (Display::Virtio, "virtio-vga"),
            (Display::None, "pcie-root-port,id=nogpu,"),
        ] {
            c.display = display;
            let args = qemu_args(&c).unwrap();
            assert!(args[gpu].starts_with(device), "{}", args[gpu]);
            assert_eq!(args[..gpu], std[..gpu]);
            assert_eq!(args[gpu + 1..std.len()], std[gpu + 1..]);
            assert!(args.last().unwrap().starts_with("virtio-balloon-pci,"));
        }
    }

    #[test]
    fn incoming_waits_for_migrate_incoming() {
        let mut c = cfg(FirmwareCfg::Bios);
        assert!(!qemu_args(&c).unwrap().contains(&"-incoming".to_owned()));
        c.incoming = true;
        let args = qemu_args(&c).unwrap();
        let i = args.iter().position(|a| a == "-incoming").unwrap();
        assert_eq!(args[i + 1], "defer");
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
            secure: false,
        };
        insta::assert_snapshot!(qemu_args(&cfg(fw)).unwrap().join("\n"));
    }

    #[test]
    fn smm_and_protected_vars_only_with_secure_boot() {
        for secure in [false, true] {
            let args = qemu_args(&cfg(FirmwareCfg::Uefi {
                code: "/c.fd".into(),
                vars: "/v.fd".into(),
                secure,
            }))
            .unwrap()
            .join(" ");
            assert_eq!(args.contains("smm=on"), secure);
            assert_eq!(args.contains("property=secure,value=on"), secure);
        }
    }

    #[test]
    fn tpm_only_if_asked() {
        let mut c = cfg(FirmwareCfg::Bios);
        let has = |c: &QemuConfig| qemu_args(c).unwrap().join(" ").contains("tpm");
        assert!(!has(&c));
        c.tpm_sock = Some("/run/nidal/X/tpm.sock".into());
        assert!(has(&c));
        c.tpm_sock = Some("/run/a,b.sock".into());
        assert!(qemu_args(&c).is_err());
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
        c.seed = Some("relativa.iso".into());
        assert!(qemu_args(&c).is_err());

        let mut c = cfg(FirmwareCfg::Bios);
        c.cdroms[1] = Some("/images/a,b.iso".into());
        assert!(matches!(
            qemu_args(&c),
            Err(QemuError::InvalidValue {
                field: "cdrom1",
                ..
            })
        ));

        let mut c = cfg(FirmwareCfg::Bios);
        c.vnc_sock = "vnc.sock".into();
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
            secure: false,
        });
        assert!(qemu_args(&c).is_err());
    }
}
