//! Generador del plan de instalación: `Answers` + disco -> pasos tipados, sin shell.
//! Los secretos van en `stdin` o en el entorno de un paso y nunca se imprimen.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::answers::{Answers, Mode, Sensitive, short_hostname, validate_cidr};

pub const TARGET: &str = "/target";
/// Bridge del host (la IP del host va en él): coincide con el valor por defecto de `NIDAL_LAN_BRIDGE`.
const BRIDGE: &str = "br0";
const BIOS_BOOT: &str = "21686148-6449-6E6F-744E-656564454649";
const ESP: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
const LINUX_FS: &str = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";

#[derive(Debug, Clone, PartialEq)]
pub enum Stdin {
    Plain(String),
    Secret(Sensitive),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// Comando sin shell; con `chroot` se ejecuta con `chroot /target`.
    Run {
        argv: Vec<String>,
        env: Vec<(String, Sensitive)>,
        stdin: Option<Stdin>,
        chroot: bool,
    },
    /// Escribe (o añade a) un fichero dentro de `/target`; `path` es absoluto en el destino.
    Write {
        path: String,
        content: String,
        mode: u32,
        append: bool,
    },
    /// `fstab` con los UUID que `blkid` da en tiempo de ejecución.
    Fstab { root: String, esp: String },
    /// Copia los `.deb` de `dir` a `/target/tmp/nidal-debs`, los instala en el chroot y los borra.
    InstallDebs { dir: PathBuf },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub desc: String,
    pub kind: Kind,
}

/// Ruta de la partición `n` de un disco: añade `p` si el nombre acaba en dígito (nvme, mmcblk, loop).
pub fn part_path(disk: &Path, n: u8) -> String {
    let d = disk.to_string_lossy();
    let p = if d.ends_with(|c: char| c.is_ascii_digit()) {
        "p"
    } else {
        ""
    };
    format!("{d}{p}{n}")
}

fn run(desc: &str, argv: &[&str]) -> Step {
    Step {
        desc: desc.into(),
        kind: Kind::Run {
            argv: argv.iter().map(ToString::to_string).collect(),
            env: vec![],
            stdin: None,
            chroot: false,
        },
    }
}

fn chroot(desc: &str, argv: &[&str]) -> Step {
    let mut s = run(desc, argv);
    if let Kind::Run { chroot, .. } = &mut s.kind {
        *chroot = true;
    }
    s
}

fn write(desc: &str, path: &str, content: String, mode: u32) -> Step {
    Step {
        desc: desc.into(),
        kind: Kind::Write {
            path: path.into(),
            content,
            mode,
            append: false,
        },
    }
}

fn sfdisk_script() -> String {
    format!(
        "label: gpt\nsize=1MiB, type={BIOS_BOOT}, name=bios\nsize=512MiB, type={ESP}, name=esp\ntype={LINUX_FS}, name=nidal-root\n"
    )
}

/// `iface` ya resuelta (no `auto`); `disk` canónico; `media` con `nidal/rootfs.squashfs` y `nidal/debs`.
pub fn plan(a: &Answers, disk: &Path, iface: &str, media: &Path) -> Vec<Step> {
    let d = disk.to_string_lossy().into_owned();
    let (p2, p3) = (part_path(disk, 2), part_path(disk, 3));
    let host = &a.hostname;
    let ip_for_hosts = match a.network.mode {
        Mode::Static => a
            .network
            .address
            .as_deref()
            .and_then(|s| validate_cidr(s).ok())
            .map_or_else(|| "127.0.1.1".to_string(), |(ip, _)| ip.to_string()),
        Mode::Dhcp => "127.0.1.1".into(),
    };
    let hosts = if short_hostname(host) == host {
        format!("127.0.0.1 localhost\n{ip_for_hosts} {host}\n")
    } else {
        format!(
            "127.0.0.1 localhost\n{ip_for_hosts} {host} {}\n",
            short_hostname(host)
        )
    };
    let network = match a.network.mode {
        Mode::Dhcp => format!("[Match]\nName={BRIDGE}\n\n[Network]\nDHCP=yes\n"),
        Mode::Static => {
            let mut s = format!("[Match]\nName={BRIDGE}\n\n[Network]\n");
            let _ = writeln!(
                s,
                "Address={}",
                a.network.address.as_deref().unwrap_or_default()
            );
            let _ = writeln!(
                s,
                "Gateway={}",
                a.network.gateway.as_deref().unwrap_or_default()
            );
            for dns in &a.network.dns {
                let _ = writeln!(s, "DNS={dns}");
            }
            s
        }
    };
    let pw = a.password.clone();
    let t = |p: &str| format!("{TARGET}{p}");

    let mut v = vec![
        run("Borrando firmas del disco", &["wipefs", "-a", &d]),
        Step {
            desc: "Creando la tabla de particiones".into(),
            kind: Kind::Run {
                // Sin borrar también las firmas de cada partición, los restos de ZFS del final del disco
                // sobreviven a mkfs en discos sin TRIM y blkid no da el UUID de la raíz.
                argv: [
                    "sfdisk",
                    "--wipe",
                    "always",
                    "--wipe-partitions",
                    "always",
                    &d,
                ]
                .map(String::from)
                .to_vec(),
                env: vec![],
                stdin: Some(Stdin::Plain(sfdisk_script())),
                chroot: false,
            },
        },
        run("Esperando a udev", &["udevadm", "settle"]),
        run(
            "Formateando la partición EFI",
            &["mkfs.vfat", "-F32", "-n", "EFI", &p2],
        ),
        run(
            "Formateando la raíz",
            &["mkfs.ext4", "-F", "-L", "nidal-root", &p3],
        ),
        run("Creando /target", &["mkdir", "-p", TARGET]),
        run("Montando la raíz", &["mount", &p3, TARGET]),
        run(
            "Copiando el sistema",
            &[
                "unsquashfs",
                "-f",
                "-no-progress",
                "-d",
                TARGET,
                &media.join("nidal/rootfs.squashfs").to_string_lossy(),
            ],
        ),
        run("Creando /boot/efi", &["mkdir", "-p", &t("/boot/efi")]),
        run(
            "Montando la partición EFI",
            &["mount", &p2, &t("/boot/efi")],
        ),
        Step {
            desc: "Escribiendo fstab".into(),
            kind: Kind::Fstab { root: p3, esp: p2 },
        },
        write(
            "Escribiendo el nombre del host",
            "/etc/hostname",
            format!("{host}\n"),
            0o644,
        ),
        write("Escribiendo /etc/hosts", "/etc/hosts", hosts, 0o644),
        // La IP del host va en el bridge br0 y la interfaz física queda dentro: así las VMs de la
        // red lan salen a la red física como un equipo más.
        write(
            "Creando el puente br0",
            "/etc/systemd/network/10-br0.netdev",
            // MACAddress=none: el bridge toma la MAC de la interfaz y el DHCP del router da la misma IP.
            format!("[NetDev]\nName={BRIDGE}\nKind=bridge\nMACAddress=none\n"),
            0o644,
        ),
        write(
            "Uniendo la interfaz al puente",
            "/etc/systemd/network/20-nidal-port.network",
            format!("[Match]\nName={iface}\n\n[Network]\nBridge={BRIDGE}\n"),
            0o644,
        ),
        write(
            "Configurando la red",
            "/etc/systemd/network/10-nidal.network",
            network,
            0o644,
        ),
        write(
            "Configurando el teclado",
            "/etc/default/keyboard",
            format!(
                "XKBMODEL=\"pc105\"\nXKBLAYOUT=\"{}\"\nXKBVARIANT=\"\"\nXKBOPTIONS=\"\"\nBACKSPACE=\"guess\"\n",
                a.keyboard
            ),
            0o644,
        ),
        // La imagen trae el mapa US precompilado y el arranque carga esa caché, no /etc/default/keyboard.
        chroot(
            "Generando el mapa de teclado de la consola",
            &["setupcon", "--force", "--save-only"],
        ),
        run(
            "Configurando la zona horaria",
            &[
                "ln",
                "-sf",
                &format!("/usr/share/zoneinfo/{}", a.timezone),
                &t("/etc/localtime"),
            ],
        ),
        write(
            "Escribiendo /etc/timezone",
            "/etc/timezone",
            format!("{}\n", a.timezone),
            0o644,
        ),
        write(
            "Configurando GRUB",
            "/etc/default/grub.d/50-nidal.cfg",
            "GRUB_CMDLINE_LINUX=\"console=ttyS0,115200 console=tty0\"\nGRUB_TIMEOUT=3\n".into(),
            0o644,
        ),
        write(
            "Escribiendo el aviso de acceso",
            "/etc/issue.d/nidal.issue",
            format!(
                "Nidal: https://\\4{{{BRIDGE}}}:8443/  (web: usuario admin)\nConsola: usuario root, con la misma contraseña que admin.\n"
            ),
            0o644,
        ),
        Step {
            desc: "Fijando el SAN del certificado".into(),
            kind: Kind::Write {
                path: "/etc/default/nidal".into(),
                content: format!("NIDAL_TLS_SAN={host}\n"),
                mode: 0o644,
                append: true,
            },
        },
    ];
    if !a.ssh_authorized_keys.is_empty() {
        v.push(run(
            "Creando /root/.ssh",
            &["install", "-d", "-m", "700", &t("/root/.ssh")],
        ));
        v.push(write(
            "Instalando las claves SSH",
            "/root/.ssh/authorized_keys",
            a.ssh_authorized_keys
                .iter()
                .map(|k| format!("{k}\n"))
                .collect(),
            0o600,
        ));
    }
    if a.ssh_password {
        v.push(write(
            "Permitiendo SSH con contraseña",
            "/etc/ssh/sshd_config.d/05-nidal-root.conf",
            include_str!("../../nidal-agent/src/ssh-password.conf").into(),
            0o644,
        ));
    }
    v.extend([
        run("Montando /dev", &["mount", "--rbind", "/dev", &t("/dev")]),
        run("Aislando /dev", &["mount", "--make-rslave", &t("/dev")]),
        run("Montando /sys", &["mount", "--rbind", "/sys", &t("/sys")]),
        run("Aislando /sys", &["mount", "--make-rslave", &t("/sys")]),
        run("Montando /proc", &["mount", "--bind", "/proc", &t("/proc")]),
        run("Montando /run", &["mount", "--bind", "/run", &t("/run")]),
        // Privado: si no, montajes nuevos del live (p. ej. /run/credentials de un getty) aparecen aquí y bloquean el umount.
        run("Aislando /run", &["mount", "--make-private", &t("/run")]),
        Step {
            desc: "Fijando la contraseña de root".into(),
            kind: Kind::Run {
                argv: vec!["chpasswd".into()],
                env: vec![],
                stdin: Some(Stdin::Secret(Sensitive::new(format!(
                    "root:{}\n",
                    pw.expose()
                )))),
                chroot: true,
            },
        },
        chroot("Generando las claves SSH del host", &["ssh-keygen", "-A"]),
        chroot(
            "Habilitando GRUB en la nube",
            &["touch", "/etc/grub.d/enable_cloud"],
        ),
        Step {
            desc: "Instalando GRUB (BIOS y UEFI)".into(),
            kind: Kind::InstallDebs {
                dir: media.join("nidal/debs"),
            },
        },
        chroot("Generando la configuración de GRUB", &["update-grub"]),
        Step {
            desc: "Creando la base de datos y el usuario admin".into(),
            kind: Kind::Run {
                argv: ["nidal-server", "--init-only"].map(String::from).to_vec(),
                env: vec![("NIDAL_ADMIN_PASSWORD".into(), pw)],
                stdin: None,
                chroot: true,
            },
        },
        run("Desmontando", &["umount", "-R", TARGET]),
        run("Sincronizando discos", &["sync"]),
    ]);
    v
}

/// Texto legible del plan (`--dry-run` y snapshots). Los secretos salen como `***`.
pub fn render(steps: &[Step]) -> String {
    let mut s = String::new();
    for (i, st) in steps.iter().enumerate() {
        let _ = writeln!(s, "[{}/{}] {}", i + 1, steps.len(), st.desc);
        match &st.kind {
            Kind::Run {
                argv,
                env,
                stdin,
                chroot,
            } => {
                let _ = writeln!(
                    s,
                    "  $ {}{}",
                    if *chroot { "chroot /target " } else { "" },
                    argv.join(" ")
                );
                for (k, val) in env {
                    let _ = writeln!(s, "  env {k}={val}");
                }
                match stdin {
                    Some(Stdin::Plain(t)) => {
                        let _ = writeln!(s, "  stdin:");
                        for l in t.lines() {
                            let _ = writeln!(s, "    {l}");
                        }
                    }
                    Some(Stdin::Secret(x)) => {
                        let _ = writeln!(s, "  stdin: {x}");
                    }
                    None => {}
                }
            }
            Kind::Write {
                path,
                content,
                mode,
                append,
            } => {
                let _ = writeln!(
                    s,
                    "  {} {path} ({mode:04o})",
                    if *append { ">>" } else { ">" }
                );
                for l in content.lines() {
                    let _ = writeln!(s, "    {l}");
                }
            }
            Kind::Fstab { root, esp } => {
                let _ = writeln!(
                    s,
                    "  > /etc/fstab: UUID de {root} en / y de {esp} en /boot/efi"
                );
            }
            Kind::InstallDebs { dir } => {
                let _ = writeln!(s, "  dpkg -i {}/*.deb (en el chroot)", dir.display());
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answers(fixture: &str, keys: &[&str]) -> Answers {
        let mut a = Answers::from_toml(fixture).unwrap();
        a.ssh_authorized_keys = keys.iter().map(ToString::to_string).collect();
        a
    }
    const DHCP: &str = include_str!("../../../tests/fixtures/answers-dhcp.toml");
    const STATIC: &str = include_str!("../../../tests/fixtures/answers-static.toml");

    #[test]
    fn part_paths() {
        assert_eq!(part_path(Path::new("/dev/vda"), 2), "/dev/vda2");
        assert_eq!(part_path(Path::new("/dev/nvme0n1"), 3), "/dev/nvme0n1p3");
        assert_eq!(part_path(Path::new("/dev/mmcblk0"), 2), "/dev/mmcblk0p2");
        assert_eq!(part_path(Path::new("/dev/loop7"), 3), "/dev/loop7p3");
    }

    #[test]
    fn dhcp_vda() {
        let p = plan(
            &answers(DHCP, &["ssh-ed25519 AAAAC3 ci"]),
            Path::new("/dev/vda"),
            "enp1s0",
            Path::new("/run/live/medium"),
        );
        insta::assert_snapshot!(render(&p));
    }

    #[test]
    fn static_nvme() {
        let p = plan(
            &answers(STATIC, &[]),
            Path::new("/dev/nvme0n1"),
            "eth0",
            Path::new("/run/live/medium"),
        );
        insta::assert_snapshot!(render(&p));
    }

    #[test]
    fn no_ssh_keys_no_authorized_keys() {
        let p = plan(
            &answers(DHCP, &[]),
            Path::new("/dev/vda"),
            "enp1s0",
            Path::new("/m"),
        );
        assert!(!render(&p).contains("authorized_keys"));
    }

    #[test]
    fn ssh_password_only_when_asked() {
        let conf = "/etc/ssh/sshd_config.d/05-nidal-root.conf";
        let mut a = answers(DHCP, &[]);
        let render = |a: &Answers| {
            let p = plan(a, Path::new("/dev/vda"), "enp1s0", Path::new("/m"));
            render(&p)
        };
        assert!(!render(&a).contains(conf));
        a.ssh_password = true;
        assert!(render(&a).contains(conf));
    }

    #[test]
    fn password_is_never_in_argv_files_or_any_representation() {
        let a = answers(STATIC, &["ssh-ed25519 AAAAC3 ci"]);
        let pw = a.password.expose().to_string();
        let p = plan(&a, Path::new("/dev/vda"), "enp1s0", Path::new("/m"));
        for text in [render(&p), format!("{p:?}"), format!("{p:#?}")] {
            assert!(!text.contains(&pw));
        }
        // Y solo aparece en stdin de chpasswd y en el entorno de --init-only.
        for s in &p {
            match &s.kind {
                Kind::Run {
                    argv, env, stdin, ..
                } => {
                    assert!(argv.iter().all(|x| !x.contains(&pw)));
                    let carries = env.iter().any(|(_, v)| v.expose() == pw)
                        || matches!(stdin, Some(Stdin::Secret(x)) if x.expose().contains(&pw));
                    assert_eq!(
                        carries,
                        s.desc.contains("contraseña de root") || s.desc.contains("usuario admin")
                    );
                }
                Kind::Write { content, .. } => assert!(!content.contains(&pw)),
                _ => {}
            }
        }
    }
}
