//! Lo que se hace con el disco de un contenedor montado: extraer la plantilla y escribir su configuración.
//!
//! Lo ejecuta `nidal-server --container-setup <dispositivo>` en una unidad de systemd aparte, con su propio
//! espacio de montajes y casi sin privilegios. El contenido del disco no es de fiar: se encierra en él
//! (`chroot`) antes de abrir nada, así que un enlace puesto dentro no puede llevar a un fichero del equipo.

use std::ffi::CString;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

/// Con este fichero dentro, Nidal no toca la configuración del contenedor al encenderlo.
const MANUAL: &str = "/etc/nidal-manual";
const NETPLAN: &str = "/etc/netplan/10-lxc.yaml";
const NETWORKD: &str = "/etc/systemd/network/eth0.network";
const INTERFACES: &str = "/etc/network/interfaces";
const NOTE: &str =
    "# Lo escribe Nidal cada vez que se enciende. Para impedirlo: touch /etc/nidal-manual\n";

/// Llega por la entrada estándar: en los argumentos lo vería cualquiera.
#[derive(Serialize, Deserialize)]
pub enum Job {
    /// Extrae esta plantilla en el disco vacío.
    Extract(PathBuf),
    Configure(Settings),
}

#[derive(Serialize, Deserialize, Default)]
pub struct Settings {
    pub hostname: String,
    /// Con prefijo; `None`, por DHCP.
    pub ip4: Option<String>,
    pub gateway4: Option<String>,
    pub ip6: Ip6,
    pub gateway6: Option<String>,
    pub dns: Vec<String>,
    pub search: Option<String>,
    /// Es una copia de otro: que systemd le haga un identificador nuevo.
    #[serde(default)]
    pub new_identity: bool,
    pub first: Option<First>,
}

#[derive(Serialize, Deserialize, Default, PartialEq)]
pub enum Ip6 {
    None,
    #[default]
    Auto,
    Static(String),
}

/// Lo que solo se escribe al crear el contenedor.
#[derive(Serialize, Deserialize, Default)]
pub struct First {
    /// Resumen de la contraseña de root, como en `/etc/shadow`.
    pub password_hash: Option<String>,
    pub ssh_keys: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Found {
    /// Lo que arranca el contenedor es systemd.
    pub systemd: bool,
}

fn cvt(r: libc::c_int, what: &str) -> anyhow::Result<()> {
    if r != 0 {
        return Err(std::io::Error::last_os_error()).context(what.to_owned());
    }
    Ok(())
}

pub fn main(device: &Path) -> anyhow::Result<()> {
    let mut job = String::new();
    std::io::stdin().read_to_string(&mut job)?;
    let job: Job = serde_json::from_str(&job)?;
    // Vacío y de esta unidad: un `tmpfs` propio de su espacio de montajes.
    let root = Path::new("/tmp/raiz");
    fs::create_dir_all(root)?;
    let c = |s: &str| CString::new(s).unwrap();
    let (src, dst) = (c(&device.to_string_lossy()), c(&root.to_string_lossy()));
    let flags = libc::MS_NODEV | libc::MS_NOSUID | libc::MS_NOEXEC;
    // SAFETY: cadenas terminadas en cero que viven hasta el final de la función.
    cvt(
        unsafe {
            libc::mount(
                src.as_ptr(),
                dst.as_ptr(),
                c"ext4".as_ptr(),
                flags,
                std::ptr::null(),
            )
        },
        "no se pudo montar el disco del contenedor",
    )?;
    let done = match job {
        Job::Extract(tar) => extract(&tar, root).map(|()| Found { systemd: false }),
        Job::Configure(s) => {
            // SAFETY: igual; desde aquí todas las rutas son del contenedor.
            cvt(unsafe { libc::chroot(dst.as_ptr()) }, "chroot")?;
            std::env::set_current_dir("/")?;
            configure(Path::new("/"), &s)
        }
    }?;
    // El montaje se va con el espacio de esta unidad.
    // SAFETY: sin argumentos.
    unsafe { libc::sync() };
    println!("{}", serde_json::to_string(&done)?);
    Ok(())
}

/// GNU tar no sigue enlaces de la propia plantilla ni acepta «..», y la unidad no deja escribir fuera ni crear
/// dispositivos.
fn extract(tar: &Path, root: &Path) -> anyhow::Result<()> {
    let out = Command::new("tar")
        .args([
            "-x",
            "--numeric-owner",
            "-p",
            "--xattrs",
            "--xattrs-include=security.capability",
        ])
        .args(["--exclude=./dev/*", "--exclude=dev/*", "-C"])
        .arg(root)
        .arg("-f")
        .arg(tar)
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let lines: Vec<_> = err.lines().take(3).collect();
        bail!("{}", lines.join(" / "));
    }
    let init = [
        "sbin/init",
        "usr/sbin/init",
        "lib/systemd/systemd",
        "usr/lib/systemd/systemd",
    ];
    if !init.iter().any(|p| root.join(p).symlink_metadata().is_ok()) {
        bail!("no es la plantilla de un contenedor: no tiene /sbin/init");
    }
    Ok(())
}

/// `root` es `/` tras el `chroot`; en las pruebas, una carpeta.
fn configure(root: &Path, s: &Settings) -> anyhow::Result<Found> {
    let at = |p: &str| root.join(p.trim_start_matches('/'));
    let found = Found {
        systemd: fs::read_link(at("/sbin/init"))
            .is_ok_and(|l| l.to_string_lossy().contains("systemd")),
    };
    if let Some(first) = &s.first {
        write_first(&at, first, found.systemd)?;
    }
    if s.new_identity && at("/etc/machine-id").exists() {
        fs::write(at("/etc/machine-id"), "")?;
    }
    if at(MANUAL).symlink_metadata().is_ok() {
        return Ok(found);
    }
    write(&at("/etc/hostname"), &format!("{}\n", s.hostname), 0o644)?;
    let hosts = read(&at("/etc/hosts"))?;
    write(&at("/etc/hosts"), &with_host(&hosts, &s.hostname), 0o644)?;
    if at("/etc/netplan").is_dir() {
        write(&at(NETPLAN), &netplan(s), 0o600)?;
    } else if at("/etc/systemd/network").is_dir() && !at(INTERFACES).is_file() {
        write(&at(NETWORKD), &networkd(s), 0o644)?;
    } else {
        write(&at(INTERFACES), &interfaces(s), 0o644)?;
        if !s.dns.is_empty() {
            write(&at("/etc/resolv.conf"), &resolv(s), 0o644)?;
            if at("/etc/udhcpc").is_dir() || at("/etc/alpine-release").exists() {
                write(&at("/etc/udhcpc/udhcpc.conf"), "RESOLV_CONF=no\n", 0o644)?;
            }
        }
    }
    Ok(found)
}

fn read(path: &Path) -> anyhow::Result<String> {
    match fs::read(path) {
        Ok(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| path.display().to_string()),
    }
}

/// Fichero nuevo y cambio de nombre: un corte no deja uno a medias. Si ya dice eso, no lo toca.
fn write(path: &Path, text: &str, mode: u32) -> anyhow::Result<()> {
    if path.is_file() && read(path)? == text {
        return Ok(());
    }
    let dir = path.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(dir)?;
    let tmp = dir.join(".nidal-nuevo");
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)
        .with_context(|| path.display().to_string())?;
    f.set_permissions(fs::Permissions::from_mode(mode))?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    Ok(fs::rename(&tmp, path)?)
}

/// Las líneas de `hosts` sin la que puso Nidal, y con la del nombre de ahora.
fn with_host(hosts: &str, name: &str) -> String {
    let mut lines: Vec<&str> = hosts
        .lines()
        .filter(|l| {
            !l.split_whitespace()
                .next()
                .is_some_and(|ip| ip == "127.0.1.1")
        })
        .collect();
    if !lines.iter().any(|l| l.starts_with("127.0.0.1")) {
        lines.insert(0, "127.0.0.1\tlocalhost");
    }
    format!("{}\n127.0.1.1\t{name}\n", lines.join("\n"))
}

fn networkd(s: &Settings) -> String {
    let dhcp = match (&s.ip4, &s.ip6) {
        (None, Ip6::Auto) => "yes",
        (None, _) => "ipv4",
        (Some(_), Ip6::Auto) => "ipv6",
        _ => "no",
    };
    let mut t = format!("{NOTE}[Match]\nName=eth0\n\n[Network]\nDHCP={dhcp}\n");
    t += &format!("IPv6AcceptRA={}\n", s.ip6 == Ip6::Auto);
    if s.ip6 == Ip6::None {
        t += "LinkLocalAddressing=no\n";
    }
    let mut line = |key: &str, v: &str| t += &format!("{key}={v}\n");
    if let Some(ip) = &s.ip4 {
        line("Address", ip);
    }
    if let Ip6::Static(ip) = &s.ip6 {
        line("Address", ip);
    }
    for gw in [&s.gateway4, &s.gateway6].into_iter().flatten() {
        line("Gateway", gw);
    }
    for dns in &s.dns {
        line("DNS", dns);
    }
    if let Some(d) = &s.search {
        line("Domains", d);
    }
    // El servidor de DHCP reconoce al equipo por su MAC.
    t += "\n[DHCPv4]\nClientIdentifier=mac\n";
    if !s.dns.is_empty() {
        t += "UseDNS=false\n\n[DHCPv6]\nUseDNS=false\n\n[IPv6AcceptRA]\nUseDNS=false\n";
    }
    t
}

fn netplan(s: &Settings) -> String {
    let auto6 = s.ip6 == Ip6::Auto;
    let mut t = format!(
        "{NOTE}network:\n  version: 2\n  ethernets:\n    eth0:\n      dhcp4: {}\n      dhcp6: {auto6}\n      accept-ra: {auto6}\n      dhcp-identifier: mac\n",
        s.ip4.is_none()
    );
    if s.ip6 == Ip6::None {
        t += "      link-local: []\n";
    }
    let ip6 = match &s.ip6 {
        Ip6::Static(ip) => Some(ip),
        _ => None,
    };
    let list = |items: &[&String]| {
        let all: Vec<_> = items.iter().map(|i| format!("\"{i}\"")).collect();
        format!("[{}]", all.join(", "))
    };
    let ips: Vec<_> = [s.ip4.as_ref(), ip6].into_iter().flatten().collect();
    if !ips.is_empty() {
        t += &format!("      addresses: {}\n", list(&ips));
    }
    let routes = [("0.0.0.0/0", &s.gateway4), ("::/0", &s.gateway6)];
    if routes.iter().any(|(_, gw)| gw.is_some()) {
        t += "      routes:\n";
        for (to, gw) in routes {
            if let Some(gw) = gw {
                t += &format!("        - to: \"{to}\"\n          via: \"{gw}\"\n");
            }
        }
    }
    if !s.dns.is_empty() {
        let dns: Vec<_> = s.dns.iter().collect();
        t += "      dhcp4-overrides: {use-dns: false}\n      dhcp6-overrides: {use-dns: false}\n";
        t += &format!("      nameservers:\n        addresses: {}\n", list(&dns));
        if let Some(d) = &s.search {
            t += &format!("        search: [\"{d}\"]\n");
        }
    }
    t
}

fn interfaces(s: &Settings) -> String {
    let mut t = format!("{NOTE}auto lo\niface lo inet loopback\n\nauto eth0\n");
    let mut stanza = |family: &str, ip: Option<&String>, gw: &Option<String>, auto: &str| {
        let Some(ip) = ip else {
            t += &format!("iface eth0 {family} {auto}\n");
            return;
        };
        t += &format!("iface eth0 {family} static\n\taddress {ip}\n");
        if let Some(gw) = gw {
            t += &format!("\tgateway {gw}\n");
        }
    };
    stanza("inet", s.ip4.as_ref(), &s.gateway4, "dhcp");
    match &s.ip6 {
        Ip6::None => {}
        Ip6::Auto => stanza("inet6", None, &None, "auto"),
        Ip6::Static(ip) => stanza("inet6", Some(ip), &s.gateway6, "auto"),
    }
    t
}

fn resolv(s: &Settings) -> String {
    let mut t = NOTE.to_owned();
    if let Some(d) = &s.search {
        t += &format!("search {d}\n");
    }
    for dns in &s.dns {
        t += &format!("nameserver {dns}\n");
    }
    t
}

/// Pone el resumen de la contraseña de root. Sin él, la cuenta queda bloqueada: solo se entra con llave.
fn shadow(old: &str, hash: Option<&str>) -> String {
    let line = format!("root:{}:19000:0:99999:7:::", hash.unwrap_or("*"));
    let rest = old.lines().filter(|l| !l.starts_with("root:"));
    let all: Vec<_> = std::iter::once(line.as_str()).chain(rest).collect();
    all.join("\n") + "\n"
}

/// Instala el servidor SSH, que las plantillas no traen. Se quita solo cuando lo consigue; si no hay internet, lo vuelve a
/// intentar al encender.
const SSH_INSTALL: &str = r#"#!/bin/sh
# Lo puso Nidal al crear el contenedor con claves SSH.
for i in 1 2 3 4 5 6; do
    if command -v apk >/dev/null; then
        apk add --no-cache openssh && rc-update add sshd default && rc-service sshd start && ok=1
    else
        export DEBIAN_FRONTEND=noninteractive
        apt-get update && apt-get install -y --no-install-recommends openssh-server && ok=1
    fi
    [ -z "$ok" ] || break
    sleep 10
done
[ -n "$ok" ] || exit 1
rm -f /etc/local.d/nidal-ssh.start /etc/systemd/system/multi-user.target.wants/nidal-ssh.service \
    /etc/systemd/system/nidal-ssh.service /usr/local/sbin/nidal-ssh
"#;
const SSH_UNIT: &str = "[Unit]\nDescription=Instalar el servidor SSH (Nidal)\nWants=network-online.target\nAfter=network-online.target\n\n[Service]\nType=oneshot\nExecStart=/usr/local/sbin/nidal-ssh\n\n[Install]\nWantedBy=multi-user.target\n";

fn write_first(at: &dyn Fn(&str) -> PathBuf, first: &First, systemd: bool) -> anyhow::Result<()> {
    let path = at("/etc/shadow");
    // El dueño y los permisos son los de la plantilla (grupo `shadow`): se escribe en su sitio.
    let text = shadow(&read(&path)?, first.password_hash.as_deref());
    fs::write(&path, text).context("/etc/shadow")?;
    // Que cada contenedor genere la suya.
    if at("/etc/machine-id").exists() {
        fs::write(at("/etc/machine-id"), "")?;
    }
    let link = |to: &str, path: &str| -> anyhow::Result<()> {
        let path = at(path);
        fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
        match std::os::unix::fs::symlink(to, path) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(e.into()),
            _ => Ok(()),
        }
    };
    if systemd {
        // Son del núcleo, que es el del equipo: fallan siempre y systemd se da por estropeado.
        for mount in ["sys-kernel-config", "sys-kernel-debug"] {
            link("/dev/null", &format!("/etc/systemd/system/{mount}.mount"))?;
        }
    }
    if first.ssh_keys.is_empty() {
        return Ok(());
    }
    let ssh = at("/root/.ssh");
    fs::create_dir_all(&ssh)?;
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700))?;
    let keys = first.ssh_keys.join("\n") + "\n";
    write(&ssh.join("authorized_keys"), &keys, 0o600)?;
    write(&at("/usr/local/sbin/nidal-ssh"), SSH_INSTALL, 0o755)?;
    if systemd {
        let unit = "/etc/systemd/system/nidal-ssh.service";
        write(&at(unit), SSH_UNIT, 0o644)?;
        link(
            unit,
            "/etc/systemd/system/multi-user.target.wants/nidal-ssh.service",
        )
    } else {
        write(
            &at("/etc/local.d/nidal-ssh.start"),
            "#!/bin/sh\n/usr/local/sbin/nidal-ssh >/var/log/nidal-ssh.log 2>&1 &\n",
            0o755,
        )?;
        link("/etc/init.d/local", "/etc/runlevels/default/local")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed() -> Settings {
        Settings {
            hostname: "web".into(),
            ip4: Some("192.168.1.50/24".into()),
            gateway4: Some("192.168.1.1".into()),
            ip6: Ip6::Static("fd00::5/64".into()),
            gateway6: Some("fd00::1".into()),
            dns: vec!["1.1.1.1".into()],
            search: Some("casa.lan".into()),
            new_identity: false,
            first: None,
        }
    }

    #[test]
    fn writes_the_network_of_each_system() {
        let s = fixed();
        let t = networkd(&s);
        for l in [
            "DHCP=no",
            "Address=192.168.1.50/24",
            "Address=fd00::5/64",
            "Gateway=fd00::1",
            "DNS=1.1.1.1",
            "Domains=casa.lan",
            "IPv6AcceptRA=false",
        ] {
            assert!(t.contains(l), "{l}\n{t}");
        }
        let t = netplan(&s);
        assert!(
            t.contains("addresses: [\"192.168.1.50/24\", \"fd00::5/64\"]"),
            "{t}"
        );
        assert!(
            t.contains("- to: \"::/0\"\n          via: \"fd00::1\""),
            "{t}"
        );
        let t = interfaces(&s);
        assert!(
            t.contains("inet static\n\taddress 192.168.1.50/24\n\tgateway 192.168.1.1\n"),
            "{t}"
        );
        assert!(t.contains("inet6 static\n\taddress fd00::5/64"), "{t}");

        let auto = Settings {
            hostname: "web".into(),
            ..Default::default()
        };
        assert!(networkd(&auto).contains("DHCP=yes"));
        assert!(!networkd(&auto).contains("UseDNS"));
        assert!(netplan(&auto).contains("dhcp4: true\n      dhcp6: true"));
        assert!(interfaces(&auto).ends_with("iface eth0 inet dhcp\niface eth0 inet6 auto\n"));
        let no6 = Settings {
            ip6: Ip6::None,
            ..auto
        };
        assert!(networkd(&no6).contains("DHCP=ipv4\nIPv6AcceptRA=false\nLinkLocalAddressing=no"));
        assert!(!interfaces(&no6).contains("inet6"));
    }

    #[test]
    fn replaces_only_its_own_lines() {
        let hosts = with_host(
            "127.0.0.1 localhost\n127.0.1.1 viejo\n10.0.0.2 nas\n",
            "web",
        );
        assert_eq!(hosts, "127.0.0.1 localhost\n10.0.0.2 nas\n127.0.1.1\tweb\n");
        assert_eq!(with_host(&hosts, "web"), hosts);
        assert_eq!(
            with_host("", "web"),
            "127.0.0.1\tlocalhost\n127.0.1.1\tweb\n"
        );
        let s = shadow("root:*:1:0:9:7:::\ndaemon:*:1::::::\n", Some("$6$a$b"));
        assert_eq!(s, "root:$6$a$b:19000:0:99999:7:::\ndaemon:*:1::::::\n");
        assert!(
            shadow("root::1:0:9:7:::\n", None).starts_with("root:*:"),
            "nunca sin contraseña"
        );
    }

    #[test]
    fn configures_a_system_once_and_respects_the_manual_mark() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for d in ["etc/systemd/network", "sbin", "root"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        std::os::unix::fs::symlink("../lib/systemd/systemd", root.join("sbin/init")).unwrap();
        fs::write(root.join("etc/shadow"), "root:*:1::::::\n").unwrap();
        let mut s = fixed();
        s.first = Some(First {
            password_hash: Some("$6$x".into()),
            ssh_keys: vec!["ssh-ed25519 AAAA a".into()],
        });
        assert_eq!(configure(root, &s).unwrap(), Found { systemd: true });
        let text = |p: &str| fs::read_to_string(root.join(p)).unwrap();
        assert_eq!(text("etc/hostname"), "web\n");
        assert!(text("etc/shadow").starts_with("root:$6$x:"));
        assert_eq!(text("root/.ssh/authorized_keys"), "ssh-ed25519 AAAA a\n");
        assert!(
            root.join("etc/systemd/system/multi-user.target.wants/nidal-ssh.service")
                .is_symlink()
        );

        fs::write(root.join("etc/nidal-manual"), "").unwrap();
        s.first = None;
        s.hostname = "otro".into();
        configure(root, &s).unwrap();
        assert_eq!(text("etc/hostname"), "web\n");
    }
}
