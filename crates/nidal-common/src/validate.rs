//! Validación de entradas de la API (frontera de confianza: el agente corre como root).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::Serialize;
use url::{Host, Url};
use utoipa::ToSchema;

use crate::{
    CloudInit, ContainerConfig, CreateContainerRequest, CreateInstanceRequest, DiskBus,
    DiskOptions, Firmware, FolderUse, HostDns, MAX_DATA_DISKS, MAX_EXTRA_NICS, S3Store,
    UpdateInstanceRequest,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FieldError {
    pub field: &'static str,
    pub message: String,
}

const KEY_PREFIXES: [&str; 4] = ["ssh-ed25519 ", "ssh-rsa ", "ecdsa-sha2-", "sk-"];
const MAX_KEY_LEN: usize = 8192;

/// `^[a-z]([a-z0-9-]{0,61}[a-z0-9])?$`
pub fn is_hostname(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && b[0].is_ascii_lowercase()
        && b[b.len() - 1] != b'-'
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Una dirección o una red, `10.0.0.5`, `10.0.0.0/8` o `fd00::/8`: dirección y prefijo.
pub fn parse_net(s: &str) -> Option<(std::net::IpAddr, u8)> {
    let (ip, len) = s.split_once('/').map_or((s, None), |(ip, l)| (ip, Some(l)));
    let ip: std::net::IpAddr = ip.parse().ok()?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    let len = match len {
        Some(l) => l.parse().ok().filter(|l| *l <= max)?,
        None => max,
    };
    Some((ip, len))
}

/// ¿Está `ip` en la red?
pub fn net_contains((net, len): (std::net::IpAddr, u8), ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr::{V4, V6};
    match (net, ip.to_canonical()) {
        (V4(a), V4(b)) => {
            (u32::from(a) ^ u32::from(b))
                .checked_shr(32 - u32::from(len))
                .unwrap_or(0)
                == 0
        }
        (V6(a), V6(b)) => {
            (u128::from(a) ^ u128::from(b))
                .checked_shr(128 - u32::from(len))
                .unwrap_or(0)
                == 0
        }
        _ => false,
    }
}

/// `aa:bb:cc:dd:ee:ff`.
pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let byte = |p: &str| {
        let hex = p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit());
        hex.then(|| u8::from_str_radix(p, 16).ok()).flatten()
    };
    let bytes: Option<Vec<u8>> = s.split(':').map(byte).collect();
    bytes?.try_into().ok()
}

/// Dominio en minúsculas, de una etiqueta (`lan`) o varias.
pub fn is_domain(s: &str) -> bool {
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    };
    s.len() <= 253 && s.split('.').all(label)
}

/// DNS de un equipo: hasta tres servidores, o ninguno para usar los que da la red.
pub fn validate_dns(dns: &HostDns) -> Result<(), FieldError> {
    let server = |s: &String| {
        s.parse::<IpAddr>()
            .is_ok_and(|ip| !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast())
    };
    let message = if dns.servers.len() > 3 {
        "como mucho tres servidores"
    } else if !dns.servers.iter().all(server) {
        "cada servidor es la dirección IP de otro equipo, como 192.168.1.1"
    } else if dns.search.is_some() && dns.servers.is_empty() {
        "el dominio de búsqueda necesita algún servidor"
    } else if !dns.search.as_deref().is_none_or(is_domain) {
        "el dominio de búsqueda no es válido (formato casa.lan, en minúsculas)"
    } else {
        return Ok(());
    };
    Err(FieldError {
        field: "dns",
        message: message.into(),
    })
}

/// Opciones del disco `slot` de una VM con el bus `bus`.
pub fn validate_disk_options(slot: u8, bus: DiskBus, o: &DiskOptions) -> Result<(), FieldError> {
    let within = |v: Option<u32>, max| v.is_none_or(|v| (1..=max).contains(&v));
    let message = if slot == 0 && !o.backup {
        "el disco del sistema entra siempre en las copias"
    } else if o.ssd && bus != DiskBus::Sata {
        "un disco virtio no puede presentarse como SSD: es solo para el bus SATA"
    } else if !within(o.read_mbps, 100_000) || !within(o.write_mbps, 100_000) {
        "los límites de MB/s van de 1 a 100000"
    } else if !within(o.read_iops, 1_000_000) || !within(o.write_iops, 1_000_000) {
        "los límites de operaciones por segundo van de 1 a 1000000"
    } else {
        return Ok(());
    };
    Err(FieldError {
        field: "options",
        message: message.into(),
    })
}

/// Carpeta de un contenedor donde se puede montar un disco o una carpeta: ni la raíz, ni las que pone el sistema.
pub fn is_mount_path(s: &str) -> bool {
    let parts: Vec<&str> = s.split('/').skip(1).collect();
    let clean = |p: &&str| {
        !p.is_empty()
            && *p != "."
            && *p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    let system = [
        "proc", "sys", "dev", "run", "etc", "bin", "sbin", "lib", "lib64", "usr", "boot",
    ];
    s.starts_with('/')
        && s.len() <= 200
        && parts.iter().all(clean)
        // De /usr, solo lo que es de quien usa el equipo.
        && (!system.contains(&parts[0]) || (parts[0] == "usr" && parts.get(1) == Some(&"local") && parts.len() > 2))
}

/// Las opciones de un disco de un contenedor: el del sistema no se monta aparte, y los demás dicen dónde.
pub fn validate_container_mount(slot: u8, o: &DiskOptions) -> Result<(), FieldError> {
    let limited = o
        .read_mbps
        .or(o.write_mbps)
        .or(o.read_iops)
        .or(o.write_iops);
    let message = match &o.mount {
        _ if limited.is_some() || o.ssd => "un contenedor todavía no admite esas opciones de disco",
        None if slot == 0 && !o.read_only && o.backup => return Ok(()),
        Some(m) if slot > 0 && is_mount_path(m) => return Ok(()),
        _ if slot == 0 => "el disco del sistema va siempre en la raíz y entra en las copias",
        _ => {
            "elige una carpeta para el disco, como /srv/datos: letras, números, . _ - y sin espacios; no valen /, /etc, /usr y demás carpetas del sistema"
        }
    };
    Err(FieldError {
        field: "mount",
        message: message.into(),
    })
}

/// Límite de CPU, en % de un núcleo; 0 lo quita.
pub fn validate_cpu_limit(percent: u32) -> Result<(), FieldError> {
    if percent == 0 || (10..=6400).contains(&percent) {
        return Ok(());
    }
    Err(FieldError {
        field: "cpu_limit",
        message: "el límite de CPU va de 10 a 6400 % de un núcleo (0, sin límite)".into(),
    })
}

const NAME_HELP: &str = "debe ser un hostname en minúsculas (a-z, 0-9, '-'), de 1 a 63 caracteres";

fn boot_error(order: &[String]) -> Option<FieldError> {
    let known = |d: &String| {
        [("disk", MAX_DATA_DISKS), ("cd", 1), ("net", MAX_EXTRA_NICS)]
            .iter()
            .any(|(kind, last)| (0..=*last).any(|n| *d == format!("{kind}{n}")))
    };
    let message = if let Some(d) = order.iter().find(|d| !known(d)) {
        format!("dispositivo de arranque no válido: {d:?}")
    } else if (1..order.len()).any(|i| order[..i].contains(&order[i])) {
        "un dispositivo de arranque está repetido".into()
    } else {
        return None;
    };
    Some(FieldError {
        field: "boot_order",
        message,
    })
}

pub const MAX_USB: usize = 3;

/// `fabricante:producto` (cuatro cifras hexadecimales cada uno) o `bus-puerto[.puerto…]`, como en sysfs.
/// Sin ceros: para QEMU, un cero es «cualquiera».
pub fn is_usb_ref(s: &str) -> bool {
    if let Some((vendor, product)) = s.split_once(':') {
        return [vendor, product].iter().all(|h| {
            h.len() == 4
                && *h != "0000"
                && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
    }
    let number = |n: &str| !n.starts_with(['0', '+']) && n.parse::<u8>().is_ok();
    s.split_once('-').is_some_and(|(bus, path)| {
        number(bus) && path.split('.').count() <= 6 && path.split('.').all(number)
    })
}

fn usb_error(usb: &[String]) -> Option<FieldError> {
    let bad = |message: String| {
        Some(FieldError {
            field: "usb",
            message,
        })
    };
    if let Some(d) = usb.iter().find(|d| !is_usb_ref(d)) {
        return bad(format!(
            "dispositivo USB no válido: {d:?} (fabricante:producto o bus-puerto, como 046d:c31c o 1-2)"
        ));
    }
    if usb.len() > MAX_USB {
        return bad(format!("como mucho {MAX_USB} dispositivos USB"));
    }
    if (1..usb.len()).any(|i| usb[..i].contains(&usb[i])) {
        return bad("un dispositivo USB está repetido".into());
    }
    None
}

pub const MAX_FOLDERS: usize = 4;

/// Nombre de una carpeta compartida, que es también su etiqueta de virtiofs (36 bytes como mucho).
pub fn is_folder_name(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

/// Ruta absoluta y sin rodeos, sin nada que systemd interprete.
pub fn is_folder_path(s: &str) -> bool {
    s.len() <= 1024
        && s.strip_prefix('/')
            .is_some_and(|rest| rest.split('/').all(|part| !matches!(part, "" | "." | "..")))
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\'' | '\\' | '$' | '%'))
}

fn folders_error(folders: &[FolderUse]) -> Option<FieldError> {
    let name = |i: usize| &folders[i].name;
    let message = if folders.len() > MAX_FOLDERS {
        format!("como mucho {MAX_FOLDERS} carpetas")
    } else if (1..folders.len()).any(|i| (0..i).any(|j| name(i) == name(j))) {
        "una carpeta está repetida".into()
    } else {
        return None;
    };
    Some(FieldError {
        field: "folders",
        message,
    })
}

/// Límite de velocidad de una tarjeta de red, en Mbit/s; 0 lo quita.
pub fn validate_rate(mbit: u32) -> Result<(), FieldError> {
    if mbit <= 100_000 {
        return Ok(());
    }
    Err(FieldError {
        field: "rate_mbit",
        message: "entre 1 y 100000 Mbit/s, o 0 para no limitar".into(),
    })
}

/// MAC de una tarjeta de red, en minúsculas. Una de multidifusión (primer octeto impar) no sirve.
pub fn normalize_mac(mac: &str) -> Result<String, FieldError> {
    let mac = mac.trim().to_ascii_lowercase();
    let octets: Vec<Option<u8>> = mac
        .split(':')
        .map(|x| {
            let hex = x.len() == 2 && x.bytes().all(|b| b.is_ascii_hexdigit());
            hex.then(|| u8::from_str_radix(x, 16).ok()).flatten()
        })
        .collect();
    let ok = octets.len() == 6
        && octets.iter().all(Option::is_some)
        && octets[0].is_some_and(|b| b & 1 == 0)
        && octets.iter().any(|b| *b != Some(0));
    if ok {
        return Ok(mac);
    }
    Err(FieldError {
        field: "mac",
        message: "MAC no válida: usa el formato 52:54:00:12:34:56, con el primer par de cifras par"
            .into(),
    })
}

/// `grupo/pool` de LVM. La barra lo distingue de `local` y del nombre de un almacén NFS.
pub fn is_thin_pool(s: &str) -> bool {
    let name = |n: &str| {
        !n.is_empty()
            && n.len() <= 100
            && !n.starts_with(['-', '.'])
            && n.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"+_.-".contains(&c))
    };
    s.split_once('/').is_some_and(|(g, p)| name(g) && name(p))
}

/// ¿Ven todos los nodos los discos guardados en `store`? Los de `local` y los de un pool, no.
pub fn is_shared_store(store: &str) -> bool {
    store != "local" && !store.contains('/')
}

/// `^[a-z_][a-z0-9_-]{0,31}$`
fn is_unix_user(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0] == b'_')
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

/// Nombre de imagen: acaba en `images/<nombre>.qcow2`, así que sin separadores ni puntos iniciales.
pub fn is_image_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// Nombre de una ISO: nombre de imagen que acaba en `.iso` (en minúsculas).
pub fn is_iso_name(s: &str) -> bool {
    is_image_name(s) && s.ends_with(".iso")
}

fn public_v4(v: Ipv4Addr) -> bool {
    let o = v.octets();
    !(o[0] == 0
        || o[0] == 10
        || (o[0] == 100 && o[1] & 0xc0 == 64)
        || o[0] == 127
        || (o[0] == 169 && o[1] == 254)
        || (o[0] == 172 && o[1] & 0xf0 == 16)
        || o[..3] == [192, 0, 0]
        || o[..3] == [192, 0, 2]
        || (o[0] == 192 && o[1] == 168)
        || (o[0] == 198 && o[1] & 0xfe == 18)
        || o[..3] == [198, 51, 100]
        || o[..3] == [203, 0, 113]
        || o[0] >= 224)
}

/// IPv4 embebida en `::/96`, `::ffff:0:0/96`, `64:ff9b::/96` o `2002::/16`.
fn embedded_v4(v: &Ipv6Addr) -> Option<Ipv4Addr> {
    let s = v.segments();
    let from = |a: u16, b: u16| Ipv4Addr::new((a >> 8) as u8, a as u8, (b >> 8) as u8, b as u8);
    if s[..6] == [0; 6] || s[..6] == [0, 0, 0, 0, 0, 0xffff] || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0]
    {
        Some(from(s[6], s[7]))
    } else if s[0] == 0x2002 {
        Some(from(s[1], s[2]))
    } else {
        None
    }
}

/// `true` si la dirección es de Internet público. La usan el control y el agente (anti-SSRF).
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => public_v4(v),
        IpAddr::V6(v) => match embedded_v4(&v) {
            Some(v4) => public_v4(v4),
            None => {
                let s = v.segments();
                !(s[0] & 0xfe00 == 0xfc00
                    || s[0] & 0xffc0 == 0xfe80
                    || s[0] & 0xff00 == 0xff00
                    || (s[0] == 0x2001 && s[1] == 0x0db8))
            }
        },
    }
}

/// Valida la URL de una descarga: http(s), con host, sin credenciales y, si el host es una IP
/// literal, pública. Los nombres de host los comprueba el resolver del agente.
pub fn validate_download_url(s: &str) -> Result<Url, FieldError> {
    download_url(s, false)
}

/// Como [`validate_download_url`]; con `allow_private` admite IPs literales no públicas
/// (`--allow-private-downloads`). Esquema, host y credenciales se exigen siempre.
pub fn download_url(s: &str, allow_private: bool) -> Result<Url, FieldError> {
    let bad = |m: &str| FieldError {
        field: "url",
        message: m.into(),
    };
    if s.len() > 2048 {
        return Err(bad("URL demasiado larga"));
    }
    let url = Url::parse(s).map_err(|_| bad("URL no válida"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(bad("solo se admiten URLs http o https"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad("la URL no puede llevar usuario ni contraseña"));
    }
    let public = match url.host() {
        None => return Err(bad("la URL no tiene host")),
        Some(Host::Ipv4(ip)) => is_public_ip(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => is_public_ip(IpAddr::V6(ip)),
        Some(Host::Domain(_)) => true,
    };
    if !public && !allow_private {
        return Err(bad("la URL apunta a una dirección no pública"));
    }
    Ok(url)
}

pub fn is_ssh_key(s: &str) -> bool {
    s.len() <= MAX_KEY_LEN
        && !s.chars().any(char::is_control)
        && KEY_PREFIXES.iter().any(|p| s.starts_with(p))
}

fn cloud_errors(user: Option<&str>, ssh_keys: &[String]) -> Vec<FieldError> {
    let mut errs = vec![];
    if user.is_some_and(|u| u == "root" || !is_unix_user(u)) {
        errs.push(FieldError {
            field: "user",
            message: "usuario de Unix no válido (y distinto de root)".into(),
        });
    }
    if !ssh_keys.iter().all(|k| is_ssh_key(k)) {
        errs.push(FieldError {
            field: "ssh_keys",
            message: "clave SSH no válida: una sola línea que empiece por ssh-ed25519, ssh-rsa, ecdsa-sha2- o sk-".into(),
        });
    }
    errs
}

pub fn validate_cloud_init(c: &CloudInit) -> Result<(), Vec<FieldError>> {
    let mut errs = cloud_errors(Some(&c.user), &c.ssh_keys);
    if c.ssh_keys.is_empty() {
        errs.push(FieldError {
            field: "ssh_keys",
            message: "hace falta al menos una clave SSH: es la forma de entrar en la VM".into(),
        });
    }
    if errs.is_empty() { Ok(()) } else { Err(errs) }
}

pub fn validate(req: &CreateInstanceRequest) -> Result<(), Vec<FieldError>> {
    let mut errs = Vec::new();
    let mut err = |field, message: &str| {
        errs.push(FieldError {
            field,
            message: message.into(),
        })
    };

    if req.name.as_deref().is_some_and(|n| !is_hostname(n)) {
        err("name", NAME_HELP);
    }
    if req.number.is_some_and(|n| !crate::VM_NUMBERS.contains(&n)) {
        err("number", "de 100 a 999999999");
    }
    if !is_image_name(&req.image) {
        err("image", "nombre de imagen no válido");
    }
    if req.secure_boot && req.firmware != Some(Firmware::Uefi) {
        err("secure_boot", "Secure Boot exige firmware UEFI");
    }
    // Con imagen cloud hacen falta claves; lo decide el control, que conoce el formato.
    if req.extra_iso.as_deref().is_some_and(|n| !is_iso_name(n)) {
        err("extra_iso", "nombre de ISO no válido");
    }
    if req.network.as_deref().is_some_and(|n| !is_hostname(n)) {
        err("network", "nombre de red no válido");
    }
    if let Err(e) = validate_static_ip(req.ip.as_deref(), req.gateway.as_deref()) {
        err(e.field, &e.message);
    }
    errs.extend(cloud_errors(req.user.as_deref(), &req.ssh_keys));
    errs.extend(resource_errors(
        VM_MIN_MB,
        Some(req.vcpus),
        Some(req.memory_mb),
        req.disk_gb,
    ));
    errs.extend(cpu_error(req.cpu.as_deref()));
    errs.extend(settings_errors(Some(&req.tags), req.start_order));
    errs.extend(stop_error(req.shutdown_timeout));
    if req.data_disks.len() > MAX_DATA_DISKS.into()
        || !req
            .data_disks
            .iter()
            .all(|d| (1..=2048).contains(&d.size_gb))
    {
        errs.push(FieldError {
            field: "data_disks",
            message: format!("como mucho {MAX_DATA_DISKS} discos de datos, de 1 a 2048 GB"),
        });
    }
    if req.extra_nics.len() > MAX_EXTRA_NICS.into() {
        errs.push(FieldError {
            field: "extra_nics",
            message: format!("como mucho {MAX_EXTRA_NICS} tarjetas además de la principal"),
        });
    }
    // Un pool LVM-thin o el disco local los ve un solo nodo.
    if req.ha && !req.store.as_deref().is_some_and(is_shared_store) {
        errs.push(FieldError {
            field: "ha",
            message: "la alta disponibilidad necesita los discos en un almacén compartido".into(),
        });
    }

    if errs.is_empty() { Ok(()) } else { Err(errs) }
}

/// IP fija y puerta de enlace: las dos o ninguna.
pub fn validate_static_ip(ip: Option<&str>, gateway: Option<&str>) -> Result<(), FieldError> {
    let (field, message) = match (ip, gateway) {
        (None, None) => return Ok(()),
        (Some(ip), Some(gw)) => match static_ip_error(ip, gw) {
            Ok(()) => return Ok(()),
            Err(e) => e,
        },
        (Some(_), None) => (
            "gateway",
            "con una IP fija hace falta la puerta de enlace".into(),
        ),
        (None, Some(_)) => (
            "ip",
            "la puerta de enlace solo se indica con una IP fija".into(),
        ),
    };
    Err(FieldError { field, message })
}

/// IP fija `a.b.c.d/prefijo` (8 a 30) que no sea la de red ni la de broadcast, y una puerta de
/// enlace distinta dentro de la misma subred.
fn static_ip_error(ip: &str, gateway: &str) -> Result<(), (&'static str, String)> {
    let bad_ip = || {
        (
            "ip",
            "IP no válida: usa el formato 192.168.1.50/24".to_string(),
        )
    };
    let (addr, prefix) = ip.split_once('/').ok_or_else(bad_ip)?;
    let addr: Ipv4Addr = addr.parse().map_err(|_| bad_ip())?;
    let prefix: u32 = prefix
        .parse()
        .ok()
        .filter(|p| (8..=30).contains(p))
        .ok_or_else(bad_ip)?;
    let mask = u32::MAX << (32 - prefix);
    let a = u32::from(addr);
    if a & !mask == 0 || a & !mask == !mask {
        return Err(("ip", "es la dirección de red o la de broadcast".into()));
    }
    let gw: Ipv4Addr = gateway.parse().map_err(|_| {
        (
            "gateway",
            "puerta de enlace no válida (p. ej. 192.168.1.1)".to_string(),
        )
    })?;
    let g = u32::from(gw);
    if g & mask != a & mask || g == a || g & !mask == !mask {
        return Err((
            "gateway",
            "la puerta de enlace debe estar en la misma subred y ser distinta de la IP".into(),
        ));
    }
    Ok(())
}

/// RAM mínima de una VM y de un contenedor.
pub const VM_MIN_MB: u32 = 256;
pub const CONTAINER_MIN_MB: u32 = 64;

/// Nombre de una plantilla de contenedor.
pub fn is_container_image(name: &str) -> bool {
    is_image_name(name) && name.ends_with(crate::CONTAINER_SUFFIX)
}

fn container_config_error(c: &ContainerConfig) -> Option<FieldError> {
    let bad = |field, message: &str| {
        Some(FieldError {
            field,
            message: message.into(),
        })
    };
    if c.swap_mb > 262_144 {
        return bad("swap_mb", "debe estar entre 0 y 262144");
    }
    let v6 = |ip: &str| ip.parse::<Ipv6Addr>().ok();
    let usable = |ip: Ipv6Addr| !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast();
    match (c.ip6.as_deref(), c.gateway6.as_deref()) {
        (None | Some("none"), None) => {}
        (None | Some("none"), Some(_)) => {
            return bad(
                "gateway6",
                "la puerta de enlace solo se indica con una IPv6 fija",
            );
        }
        (Some(ip), gw) => {
            let ok = ip.split_once('/').is_some_and(|(ip, len)| {
                v6(ip).is_some_and(usable) && len.parse().is_ok_and(|l: u8| (1..=128).contains(&l))
            });
            if !ok {
                return bad("ip6", "IPv6 no válida: usa el formato fd00::10/64");
            }
            if gw.is_some_and(|gw| !v6(gw).is_some_and(usable)) {
                return bad("gateway6", "puerta de enlace no válida (p. ej. fd00::1)");
            }
        }
    }
    let dns = HostDns {
        servers: c.dns.clone(),
        search: c.search.clone(),
        automatic: vec![],
    };
    validate_dns(&dns).err()
}

pub fn validate_container(req: &CreateContainerRequest) -> Result<(), Vec<FieldError>> {
    let mut errs = Vec::new();
    let mut err = |field, message: &str| {
        errs.push(FieldError {
            field,
            message: message.into(),
        })
    };
    if req.name.as_deref().is_some_and(|n| !is_hostname(n)) {
        err("name", NAME_HELP);
    }
    if req.number.is_some_and(|n| !crate::VM_NUMBERS.contains(&n)) {
        err("number", "de 100 a 999999999");
    }
    if !is_container_image(&req.template) {
        err("template", "no es una plantilla de contenedor");
    }
    if req.network.as_deref().is_some_and(|n| !is_hostname(n)) {
        err("network", "nombre de red no válido");
    }
    if let Err(e) = validate_static_ip(req.ip.as_deref(), req.gateway.as_deref()) {
        err(e.field, &e.message);
    }
    match &req.password {
        Some(p) if !(5..=128).contains(&p.chars().count()) || p.chars().any(char::is_control) => {
            err("password", "de 5 a 128 caracteres, sin saltos de línea");
        }
        None if req.ssh_keys.is_empty() => {
            err(
                "password",
                "hace falta una contraseña o una clave SSH para poder entrar",
            );
        }
        _ => {}
    }
    errs.extend(cloud_errors(None, &req.ssh_keys));
    errs.extend(resource_errors(
        CONTAINER_MIN_MB,
        Some(req.vcpus),
        Some(req.memory_mb),
        req.disk_gb,
    ));
    errs.extend(container_config_error(&req.config));
    errs.extend(settings_errors(Some(&req.tags), req.start_order));
    if errs.is_empty() { Ok(()) } else { Err(errs) }
}

/// Rangos de CPU, RAM y disco, comunes al alta y a la edición.
fn resource_errors(
    min_mb: u32,
    vcpus: Option<u32>,
    memory_mb: Option<u32>,
    disk_gb: Option<u32>,
) -> Vec<FieldError> {
    let checks = [
        ("vcpus", vcpus, 1..=64, "debe estar entre 1 y 64"),
        (
            "memory_mb",
            memory_mb,
            min_mb..=262_144,
            if min_mb == VM_MIN_MB {
                "debe estar entre 256 y 262144"
            } else {
                "debe estar entre 64 y 262144"
            },
        ),
        ("disk_gb", disk_gb, 1..=2048, "debe estar entre 1 y 2048"),
    ];
    checks
        .into_iter()
        .filter(|(_, v, range, _)| v.is_some_and(|v| !range.contains(&v)))
        .map(|(field, _, _, message)| FieldError {
            field,
            message: message.into(),
        })
        .collect()
}

pub const MAX_NOTES_CHARS: usize = 4000;
pub const MAX_TAGS: usize = 10;
pub const MAX_START_ORDER: u32 = 9999;

/// Modelos de CPU que se pueden elegir: `host` (la del nodo, por defecto) o uno genérico que permite
/// migrar en vivo entre nodos con CPUs distintas (`qemu64` vale en cualquiera; `Nehalem`,
/// `Haswell-noTSX` y `EPYC` exigen al menos esa generación).
pub const CPU_MODELS: [&str; 5] = ["host", "qemu64", "Nehalem", "Haswell-noTSX", "EPYC"];

fn cpu_error(cpu: Option<&str>) -> Option<FieldError> {
    cpu.is_some_and(|c| !CPU_MODELS.contains(&c))
        .then(|| FieldError {
            field: "cpu",
            message: format!("modelo de CPU no válido; uno de: {}", CPU_MODELS.join(", ")),
        })
}

/// Etiqueta: minúsculas, dígitos y guiones, 1-32 caracteres, sin guion al principio.
pub fn is_tag(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Nombre de instantánea: 1-40 caracteres (letras, dígitos, `_`, `.`, `-`) y sin empezar por `-` o `.`
/// (se pasa como argumento a `qemu-img`).
pub fn is_snapshot_name(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn settings_errors(tags: Option<&Vec<String>>, start_order: Option<u32>) -> Vec<FieldError> {
    let mut errs = Vec::new();
    if tags.is_some_and(|tags| tags.len() > MAX_TAGS || !tags.iter().all(|t| is_tag(t))) {
        errs.push(FieldError {
            field: "tags",
            message: format!(
                "hasta {MAX_TAGS} etiquetas de minúsculas, dígitos y guiones (1-32 caracteres)"
            ),
        });
    }
    if start_order.is_some_and(|o| o > MAX_START_ORDER) {
        errs.push(FieldError {
            field: "start_order",
            message: format!("entre 0 y {MAX_START_ORDER}"),
        });
    }
    errs
}

fn seconds_error(
    field: &'static str,
    value: Option<u32>,
    range: std::ops::RangeInclusive<u32>,
) -> Option<FieldError> {
    value.filter(|v| !range.contains(v)).map(|_| FieldError {
        field,
        message: format!("entre {} y {} segundos", range.start(), range.end()),
    })
}

fn stop_error(secs: Option<u32>) -> Option<FieldError> {
    seconds_error("shutdown_timeout", secs, 10..=300)
}

pub fn validate_update(req: &UpdateInstanceRequest) -> Result<(), Vec<FieldError>> {
    // El mínimo de una VM lo mira el control, que sabe si lo es.
    let mut errs = resource_errors(CONTAINER_MIN_MB, req.vcpus, req.memory_mb, req.disk_gb);
    errs.extend(req.container.as_ref().and_then(container_config_error));
    errs.extend(cpu_error(req.cpu.as_deref()));
    errs.extend(req.cpu_limit.and_then(|p| validate_cpu_limit(p).err()));
    errs.extend(req.usb.as_deref().and_then(usb_error));
    errs.extend(req.folders.as_deref().and_then(folders_error));
    errs.extend(req.boot_order.as_deref().and_then(boot_error));
    if req.name.as_deref().is_some_and(|n| !is_hostname(n)) {
        errs.push(FieldError {
            field: "name",
            message: NAME_HELP.into(),
        });
    }
    if req
        .notes
        .as_ref()
        .is_some_and(|n| n.chars().count() > MAX_NOTES_CHARS)
    {
        errs.push(FieldError {
            field: "notes",
            message: format!("como mucho {MAX_NOTES_CHARS} caracteres"),
        });
    }
    errs.extend(settings_errors(req.tags.as_ref(), req.start_order));
    errs.extend(seconds_error("start_delay", req.start_delay, 0..=3600));
    errs.extend(stop_error(req.shutdown_timeout));
    if errs.is_empty() { Ok(()) } else { Err(errs) }
}

/// `22` o `8000-8100` → (desde, hasta), con 1 ≤ desde ≤ hasta.
pub fn parse_ports(s: &str) -> Option<(u16, u16)> {
    let (a, b) = s.split_once('-').unwrap_or((s, s));
    let (a, b): (u16, u16) = (a.parse().ok()?, b.parse().ok()?);
    (a >= 1 && a <= b).then_some((a, b))
}

/// `192.168.1.0/24` o una IP sola (`/32`) → (dirección, prefijo).
pub fn parse_cidr4(s: &str) -> Option<(Ipv4Addr, u8)> {
    let (ip, len) = s.split_once('/').unwrap_or((s, "32"));
    let len: u8 = len.parse().ok()?;
    (len <= 32).then_some((ip.parse().ok()?, len))
}

/// ¿Comparten alguna dirección estas dos subredes?
pub fn cidrs_overlap((a, a_len): (Ipv4Addr, u8), (b, b_len): (Ipv4Addr, u8)) -> bool {
    let mask = u32::MAX
        .checked_shl(32 - u32::from(a_len.min(b_len)))
        .unwrap_or(0);
    u32::from(a) & mask == u32::from(b) & mask
}

pub const MAX_FW_RULES: usize = 100;

/// Direcciones de una lista del cortafuegos: cada regla que la usa se despliega en una por dirección.
pub const MAX_FW_ADDRESSES: usize = 100;

/// Lista a la que apunta una dirección de una regla (`@oficina`).
pub fn list_name(addr: &str) -> Option<&str> {
    addr.strip_prefix('@')
}

/// Errores de un cortafuegos (campo `rules`, con el número de regla en el mensaje).
pub fn firewall_errors(fw: &crate::Firewall) -> Vec<FieldError> {
    let mut errs = vec![];
    let mut bad = |message: String| {
        errs.push(FieldError {
            field: "rules",
            message,
        })
    };
    if fw.rules.len() > MAX_FW_RULES {
        bad(format!("como mucho {MAX_FW_RULES} reglas"));
    }
    for (i, r) in fw.rules.iter().enumerate() {
        let n = i + 1;
        if let Some(p) = r.port.as_deref().filter(|p| !p.is_empty()) {
            if !matches!(r.proto, crate::FwProto::Tcp | crate::FwProto::Udp) {
                bad(format!("regla {n}: el puerto solo vale con tcp o udp"));
            } else if parse_ports(p).is_none() {
                bad(format!("regla {n}: puerto 1-65535 o rango como 8000-8100"));
            }
        }
        // Una dirección en el campo del otro sentido se leería al revés: mejor rechazarla.
        let (name, addr, other, hint) = match r.direction {
            crate::FwDirection::In => (
                "una dirección de origen",
                &r.source,
                &r.dest,
                "de entrada no lleva destino",
            ),
            crate::FwDirection::Out => (
                "una dirección de destino",
                &r.dest,
                &r.source,
                "de salida no lleva origen",
            ),
        };
        if let Some(a) = addr.as_deref().filter(|a| !a.is_empty())
            && parse_cidr4(a).is_none()
            && list_name(a).is_none_or(str::is_empty)
        {
            bad(format!(
                "regla {n}: {name} como 192.168.1.0/24, o una lista como @oficina"
            ));
        }
        if other.as_deref().is_some_and(|a| !a.is_empty()) {
            bad(format!("regla {n}: una regla {hint}"));
        }
        if r.comment.chars().count() > 100 {
            bad(format!("regla {n}: comentario de hasta 100 caracteres"));
        }
    }
    errs
}

/// Nombre DNS (con puntos) o dirección IP.
pub fn is_server(s: &str) -> bool {
    s.parse::<IpAddr>().is_ok()
        || (s.len() <= 253
            && s.split('.').all(|l| {
                // Las etiquetas pueden empezar por cifra (p. ej. `1nas`).
                is_hostname(&format!("a{l}")) && !l.is_empty() && !l.starts_with('-')
            }))
}

/// Ruta absoluta sin `..`, espacios, comas ni dos puntos (van en `servidor:export` de mount).
pub fn is_export(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 255
        && !s.split('/').any(|c| c == "..")
        && s.chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, ',' | ':' | '\\'))
}

/// Errores de un almacén S3. Bucket y carpeta acaban en una ruta de `rclone`; lo demás, en su entorno.
pub fn validate_s3(s3: &S3Store) -> Vec<FieldError> {
    let t = &s3.target;
    let word = |s: &str, extra: &[u8]| {
        !s.is_empty()
            && s.len() <= 200
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
    };
    let key = |s: &str| !s.is_empty() && s.len() <= 500 && s.bytes().all(|c| c.is_ascii_graphic());
    let endpoint = download_url(&t.endpoint, true)
        .is_ok_and(|u| u.path() == "/" && u.query().is_none() && u.fragment().is_none());
    let bucket = word(&t.bucket, b".-_") && !t.bucket.starts_with(['.', '-']);
    let prefix = t.prefix.is_empty()
        || t.prefix
            .split('/')
            .all(|p| word(p, b".-_") && !p.starts_with('.'));
    [
        (
            endpoint,
            "endpoint",
            "URL http o https, sin ruta: el bucket va aparte",
        ),
        (
            word(&t.region, b"-_"),
            "region",
            "letras, cifras y guiones; si el proveedor no usa regiones, `us-east-1`",
        ),
        (bucket, "bucket", "nombre de bucket no válido"),
        (
            prefix,
            "prefix",
            "carpetas de letras, cifras, puntos y guiones, sin barra al principio ni al final",
        ),
        (key(&t.access_key), "access_key", "falta o no es válida"),
        (key(&s3.secret_key), "secret_key", "falta o no es válida"),
    ]
    .into_iter()
    .filter(|(ok, ..)| !ok)
    .map(|(_, field, message)| FieldError {
        field,
        message: message.into(),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_net_contains_its_addresses() {
        let has = |net: &str, ip: &str| {
            super::net_contains(super::parse_net(net).unwrap(), ip.parse().unwrap())
        };
        assert!(has("192.168.1.0/24", "192.168.1.200") && !has("192.168.1.0/24", "192.168.2.1"));
        assert!(
            has("0.0.0.0/0", "8.8.8.8")
                && has("10.0.0.5", "10.0.0.5")
                && !has("10.0.0.5", "10.0.0.6")
        );
        assert!(
            has("fd00::/8", "fd12::1") && !has("fd00::/8", "fe80::1") && !has("0.0.0.0/0", "::1")
        );
        assert!(
            has("10.0.0.0/8", "::ffff:10.1.2.3"),
            "una IPv4 dentro de IPv6"
        );
        for bad in [
            "",
            "10.0.0.0/33",
            "fd00::/129",
            "a",
            "10.0.0.1/",
            "10.0.0.1/-1",
        ] {
            assert!(super::parse_net(bad).is_none(), "{bad}");
        }
    }

    use super::*;
    use crate::{AddDiskRequest, AddNicRequest};

    #[test]
    fn disk_options_are_checked() {
        let ok = |slot, bus, json: &str| {
            let o: DiskOptions = serde_json::from_str(json).unwrap();
            validate_disk_options(slot, bus, &o).is_ok()
        };
        let (virtio, sata) = (DiskBus::Virtio, DiskBus::Sata);
        assert_eq!(
            serde_json::from_str::<DiskOptions>("{}").unwrap(),
            DiskOptions::default()
        );
        assert!(ok(0, virtio, "{}") && ok(1, virtio, r#"{"backup": false, "cache": "none"}"#));
        assert!(!ok(0, virtio, r#"{"backup": false}"#));
        assert!(ok(0, sata, r#"{"ssd": true}"#) && !ok(0, virtio, r#"{"ssd": true}"#));
        assert!(ok(0, virtio, r#"{"read_mbps": 1, "write_iops": 1000000}"#));
        assert!(
            !ok(0, virtio, r#"{"read_mbps": 0}"#) && !ok(0, virtio, r#"{"write_iops": 1000001}"#)
        );
    }

    #[test]
    fn nic_options_are_checked() {
        assert_eq!(
            normalize_mac(" 52:54:00:AA:bb:0C ").unwrap(),
            "52:54:00:aa:bb:0c"
        );
        for bad in [
            "",
            "52:54:00:aa:bb",
            "52:54:00:aa:bb:cc:dd",
            "52-54-00-aa-bb-cc",
            "53:54:00:aa:bb:cc",
            "00:00:00:00:00:00",
            "52:54:00:aa:bb:+1",
            "52:54:00:aa:bb:cc,bus=x",
        ] {
            assert!(normalize_mac(bad).is_err(), "{bad}");
        }
        assert!(validate_rate(0).is_ok() && validate_rate(100_000).is_ok());
        assert!(validate_rate(100_001).is_err());
    }

    #[test]
    fn validates_s3_stores() {
        let s3 = |endpoint: &str, bucket: &str, prefix: &str| S3Store {
            target: crate::S3Target {
                endpoint: endpoint.into(),
                region: "eu-west-1".into(),
                bucket: bucket.into(),
                prefix: prefix.into(),
                access_key: "AKIA".into(),
            },
            secret_key: "se/cre+to=".into(),
        };
        let fields = |s: S3Store| {
            let errs = validate_s3(&s).into_iter().map(|e| e.field);
            errs.collect::<Vec<_>>()
        };
        let aws = "https://s3.eu-west-1.amazonaws.com";
        for ok in [
            s3(aws, "mis-copias", ""),
            s3("http://192.168.1.5:9000/", "copias", "casa/nidal"),
        ] {
            assert!(!format!("{ok:?}").contains("se/cre"));
            assert!(fields(ok).is_empty());
        }
        for bad in [
            "",
            "s3.example.com",
            "https://x.com/b",
            "https://u:p@x.com",
            "https://x.com?a",
        ] {
            assert_eq!(fields(s3(bad, "b", "")), ["endpoint"], "{bad}");
        }
        for bad in ["", "a/b", "a:b", "../b", "a b"] {
            assert_eq!(fields(s3(aws, bad, "")), ["bucket"], "{bad}");
        }
        for bad in ["/a", "a/", "a//b", "../a", "a/../b", "a b"] {
            assert_eq!(fields(s3(aws, "b", bad)), ["prefix"], "{bad}");
        }
    }

    #[test]
    fn validates_servers_and_exports() {
        for ok in [
            "nas",
            "nas.lan",
            "1nas.example.com",
            "192.168.1.5",
            "fd00::5",
        ] {
            assert!(is_server(ok), "{ok}");
        }
        for bad in ["", "NAS", "nas..lan", "-nas", "nas lan", "nas:/x"] {
            assert!(!is_server(bad), "{bad}");
        }
        assert!(is_export("/srv/nidal-copias"));
        for bad in ["srv", "/srv/../etc", "/srv/a b", "/srv,ro", "/a:b"] {
            assert!(!is_export(bad), "{bad}");
        }
    }

    fn ok_req() -> CreateInstanceRequest {
        CreateInstanceRequest {
            name: Some("web-1".into()),
            image: "debian-13".into(),
            vcpus: 2,
            memory_mb: 2048,
            disk_gb: Some(10),
            firmware: None,
            user: Some("nidal".into()),
            ssh_keys: vec!["ssh-ed25519 AAAAC3 test@host".into()],
            extra_iso: None,
            network: None,
            ip: None,
            gateway: None,
            autostart: None,
            disk_bus: None,
            nic_model: None,
            node: None,
            store: None,
            cpu: None,
            tpm: false,
            rtc_local: false,
            shutdown_timeout: None,
            secure_boot: false,
            guest_agent: None,
            number: None,
            start: None,
            start_order: None,
            tags: vec![],
            ha: false,
            data_disks: vec![],
            extra_nics: vec![],
        }
    }

    #[test]
    fn create_checks_disks_nics_tags_and_ha() {
        let mut r = ok_req();
        r.data_disks = vec![
            AddDiskRequest {
                size_gb: 5,
                mount: None,
                read_only: false
            };
            3
        ];
        r.tags = vec!["web".into()];
        (r.store, r.ha) = (Some("nas".into()), true);
        assert!(validate(&r).is_ok());
        r.data_disks.push(AddDiskRequest {
            size_gb: 5,
            mount: None,
            read_only: false,
        });
        r.tags = vec!["Web".into()];
        r.store = Some("vg/pool".into());
        let nic = AddNicRequest {
            network: "lan".into(),
            model: Default::default(),
        };
        r.extra_nics = vec![nic; 8];
        assert_eq!(fields(&r), ["tags", "data_disks", "extra_nics", "ha"]);
        let mut r = ok_req();
        r.data_disks = vec![AddDiskRequest {
            size_gb: 0,
            mount: None,
            read_only: false,
        }];
        assert_eq!(fields(&r), ["data_disks"]);
    }

    fn fields(r: &CreateInstanceRequest) -> Vec<&'static str> {
        validate(r)
            .err()
            .unwrap_or_default()
            .iter()
            .map(|e| e.field)
            .collect()
    }

    #[test]
    fn valid_request_passes() {
        assert!(validate(&ok_req()).is_ok());
        let mut r = ok_req();
        (r.name, r.disk_gb, r.user) = (None, None, None);
        assert!(validate(&r).is_ok());
    }

    #[test]
    fn invalid_cases() {
        type Mutate = fn(&mut CreateInstanceRequest);
        let cases: [(&str, Mutate); 17] = [
            ("name", |r| r.name = Some("-abc".into())),
            ("name", |r| r.name = Some("abc-".into())),
            ("name", |r| r.name = Some("Abc".into())),
            ("name", |r| r.name = Some("a".repeat(64))),
            ("name", |r| r.name = Some(String::new())),
            ("image", |r| r.image = "../etc/passwd".into()),
            ("image", |r| r.image = String::new()),
            ("vcpus", |r| r.vcpus = 0),
            ("vcpus", |r| r.vcpus = 65),
            ("memory_mb", |r| r.memory_mb = 255),
            ("disk_gb", |r| r.disk_gb = Some(0)),
            ("disk_gb", |r| r.disk_gb = Some(2049)),
            ("user", |r| r.user = Some("root".into())),
            ("user", |r| r.user = Some("1abc".into())),
            ("extra_iso", |r| r.extra_iso = Some("virtio.qcow2".into())),
            ("ssh_keys", |r| {
                r.ssh_keys = vec!["ssh-ed25519 AAAA\nssh-rsa BBBB".into()]
            }),
            ("ssh_keys", |r| r.ssh_keys = vec!["rm -rf /".into()]),
        ];
        for (field, mutate) in cases {
            let mut r = ok_req();
            mutate(&mut r);
            assert_eq!(fields(&r), vec![field], "caso de {field}");
        }
    }

    #[test]
    fn static_ip() {
        let with = |ip: Option<&str>, gw: Option<&str>| {
            let mut r = ok_req();
            (r.ip, r.gateway) = (ip.map(Into::into), gw.map(Into::into));
            fields(&r)
        };
        assert!(with(Some("192.168.1.50/24"), Some("192.168.1.1")).is_empty());
        assert!(with(Some("10.0.5.9/16"), Some("10.0.0.1")).is_empty());
        for (ip, gw, field) in [
            (Some("192.168.1.50"), Some("192.168.1.1"), "ip"),
            (Some("192.168.1.50/31"), Some("192.168.1.51"), "ip"),
            (Some("192.168.1.0/24"), Some("192.168.1.1"), "ip"),
            (Some("192.168.1.255/24"), Some("192.168.1.1"), "ip"),
            (Some("300.1.1.1/24"), Some("192.168.1.1"), "ip"),
            (Some("192.168.1.50/24"), Some("192.168.2.1"), "gateway"),
            (Some("192.168.1.50/24"), Some("192.168.1.50"), "gateway"),
            (Some("192.168.1.50/24"), Some("router"), "gateway"),
            (Some("192.168.1.50/24"), None, "gateway"),
            (None, Some("192.168.1.1"), "ip"),
        ] {
            assert_eq!(with(ip, gw), vec![field], "{ip:?} {gw:?}");
        }
    }

    #[test]
    fn iso_names() {
        for ok in ["alpine-virt-3.25.1-x86_64.iso", "a.iso", "virtio-win.iso"] {
            assert!(is_iso_name(ok), "{ok}");
        }
        let too_long = format!("{}.iso", "a".repeat(61));
        for bad in [
            "x.qcow2", ".x.iso", "../x.iso", "a/b.iso", "x.ISO", "iso", &too_long,
        ] {
            assert!(!is_iso_name(bad), "{bad}");
        }
    }

    #[test]
    fn public_ip_table() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        for private in [
            "0.1.2.3",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:10.0.0.1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "2002:7f00:1::1",
            "2002:c0a8:101::1",
        ] {
            assert!(!is_public_ip(ip(private)), "{private}");
        }
        for public in [
            "1.1.1.1",
            "8.8.8.8",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.0.1",
            "172.32.0.1",
            "198.17.0.1",
            "198.20.0.1",
            "223.255.255.255",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
            "2002:0101:0101::1",
        ] {
            assert!(is_public_ip(ip(public)), "{public}");
        }
    }

    #[test]
    fn download_urls() {
        for bad in [
            "file:///etc/passwd",
            "ftp://x/a.iso",
            "http://u:p@h/x.iso",
            "http://127.0.0.1/",
            "http://[::1]/",
            "http://169.254.169.254/",
            "http://[::ffff:10.0.0.1]/",
            "http://2130706433/",
            "no es una url",
        ] {
            assert!(validate_download_url(bad).is_err(), "{bad}");
        }
        for ok in [
            "https://dl-cdn.alpinelinux.org/alpine/latest-stable/releases/x86_64/alpine-virt-3.25.1-x86_64.iso",
            "http://1.1.1.1/",
            "http://localhost:1/x.iso",
        ] {
            assert!(validate_download_url(ok).is_ok(), "{ok}");
        }
        // con permiso, las IPs privadas pasan; el esquema y las credenciales no
        assert!(download_url("http://10.0.0.1/x.iso", true).is_ok());
        assert!(download_url("ftp://10.0.0.1/x.iso", true).is_err());
        assert!(download_url("http://u:p@10.0.0.1/x.iso", true).is_err());
    }

    #[test]
    fn boundaries_accepted() {
        let mut r = ok_req();
        (r.vcpus, r.memory_mb, r.disk_gb) = (64, 262_144, Some(2048));
        r.name = Some("a".repeat(63));
        r.user = Some("_a".into());
        r.ssh_keys = vec![
            "sk-ssh-ed25519@openssh.com AAAA".into(),
            "ecdsa-sha2-nistp256 AAAA".into(),
        ];
        assert!(validate(&r).is_ok());
    }

    #[test]
    fn update_checks_notes_tags_and_order() {
        let bad = |r: UpdateInstanceRequest| -> Vec<&'static str> {
            validate_update(&r)
                .err()
                .unwrap_or_default()
                .iter()
                .map(|e| e.field)
                .collect()
        };
        let ok = UpdateInstanceRequest {
            notes: Some("ñ".repeat(MAX_NOTES_CHARS)),
            tags: Some(vec!["web".into(), "prod-2".into()]),
            start_order: Some(MAX_START_ORDER),
            cpu: Some("EPYC".into()),
            cpu_limit: Some(6400),
            usb: Some(vec!["046d:c31c".into(), "1-2.3".into(), "255-1".into()]),
            ..Default::default()
        };
        assert!(bad(ok).is_empty());
        let r = UpdateInstanceRequest {
            notes: Some("x".repeat(MAX_NOTES_CHARS + 1)),
            tags: Some(vec!["Web".into()]),
            start_order: Some(MAX_START_ORDER + 1),
            cpu: Some("pentium".into()),
            cpu_limit: Some(9),
            start_delay: Some(3601),
            shutdown_timeout: Some(9),
            ..Default::default()
        };
        assert_eq!(
            bad(r),
            [
                "cpu",
                "cpu_limit",
                "notes",
                "tags",
                "start_order",
                "start_delay",
                "shutdown_timeout"
            ]
        );
        for (field, r) in [
            (
                "name",
                UpdateInstanceRequest {
                    name: Some("Mal".into()),
                    ..Default::default()
                },
            ),
            (
                "boot_order",
                UpdateInstanceRequest {
                    boot_order: Some(vec!["disk4".into()]),
                    ..Default::default()
                },
            ),
            (
                "boot_order",
                UpdateInstanceRequest {
                    boot_order: Some(vec!["cd0".into(), "cd0".into()]),
                    ..Default::default()
                },
            ),
        ] {
            assert_eq!(bad(r), [field]);
        }
        for usb in [
            &["046d:c31c", "046d:c31c"][..],
            &["1-1", "1-2", "1-3", "1-4"],
            &["046D:c31c"],
            &["0000:c31c"],
            &["46d:c31c"],
            &["0-1"],
            &["1-0"],
            &["1-2."],
            &["1-+2"],
            &["1-256"],
            &["1-2,x=1"],
            &["1-1.1.1.1.1.1.1"],
            &["usb1"],
            &[""],
        ] {
            let r = UpdateInstanceRequest {
                usb: Some(usb.iter().map(|&u| u.into()).collect()),
                ..Default::default()
            };
            assert_eq!(bad(r), ["usb"], "{usb:?}");
        }
        for t in ["", "-x", "a b", "a_b", &"a".repeat(33)] {
            assert!(!is_tag(t), "{t:?}");
        }
    }

    #[test]
    fn firewall_rules() {
        use crate::{Firewall, FirewallRule, FwAction, FwDirection, FwProto};
        assert_eq!(parse_ports("22"), Some((22, 22)));
        assert_eq!(parse_ports("8000-8100"), Some((8000, 8100)));
        for bad in ["0", "9-8", "65536", "a", "1-", "-1", "1-2-3"] {
            assert_eq!(parse_ports(bad), None, "{bad}");
        }
        assert_eq!(
            parse_cidr4("10.0.0.0/8"),
            Some((Ipv4Addr::new(10, 0, 0, 0), 8))
        );
        assert_eq!(
            parse_cidr4("1.2.3.4"),
            Some((Ipv4Addr::new(1, 2, 3, 4), 32))
        );
        for bad in ["10.0.0.0/33", "::1", "x", "1.2.3.4/"] {
            assert_eq!(parse_cidr4(bad), None, "{bad}");
        }
        let rule = |proto, port: &str, source: &str| FirewallRule {
            enabled: true,
            direction: FwDirection::In,
            action: FwAction::Accept,
            proto,
            port: Some(port.into()),
            source: Some(source.into()),
            dest: None,
            comment: String::new(),
        };
        let ok = Firewall {
            enabled: true,
            rules: vec![
                rule(FwProto::Tcp, "22", "192.168.1.0/24"),
                rule(FwProto::Icmp, "", ""),
                rule(FwProto::Tcp, "22", "@oficina"),
            ],
            groups: vec![],
        };
        assert!(firewall_errors(&ok).is_empty());
        let bad = Firewall {
            enabled: true,
            rules: vec![rule(FwProto::Icmp, "22", ""), rule(FwProto::Udp, "0", "@")],
            groups: vec![],
        };
        let errs = firewall_errors(&bad);
        assert_eq!(errs.len(), 3, "{errs:?}");
        assert!(errs[0].message.starts_with("regla 1"));
        // La dirección va en el campo de su sentido.
        let out = |source: Option<&str>, dest: Option<&str>| Firewall {
            enabled: true,
            rules: vec![FirewallRule {
                direction: FwDirection::Out,
                source: source.map(Into::into),
                dest: dest.map(Into::into),
                ..rule(FwProto::Tcp, "25", "")
            }],
            groups: vec![],
        };
        assert!(firewall_errors(&out(None, Some("10.0.0.0/8"))).is_empty());
        assert_eq!(firewall_errors(&out(None, Some("x"))).len(), 1);
        assert_eq!(firewall_errors(&out(Some("10.0.0.0/8"), None)).len(), 1);
        let mut inbound = out(None, Some("10.0.0.0/8"));
        inbound.rules[0].direction = FwDirection::In;
        assert_eq!(firewall_errors(&inbound).len(), 1);
    }

    #[test]
    fn host_dns() {
        let check = |servers: &[&str], search: Option<&str>| {
            validate_dns(&HostDns {
                servers: servers.iter().map(|s| s.to_string()).collect(),
                search: search.map(Into::into),
                ..Default::default()
            })
            .is_ok()
        };
        assert!(check(&[], None));
        assert!(check(
            &["1.1.1.1", "2606:4700:4700::1111"],
            Some("casa.lan")
        ));
        assert!(check(&["1.1.1.1"], Some("lan")));
        for bad in [
            "127.0.0.53",
            "::1",
            "0.0.0.0",
            "dns.lan",
            "",
            "1.1.1.1\nDNS=2.2.2.2",
        ] {
            assert!(!check(&[bad], None), "{bad:?}");
        }
        assert!(!check(&["1.1.1.1"; 4], None));
        assert!(!check(&[], Some("lan")));
        for bad in ["", "~.", "a b", "a..b", "-a", "Casa", "lan\nDNS=1.1.1.1"] {
            assert!(!check(&["1.1.1.1"], Some(bad)), "{bad:?}");
        }
    }

    #[test]
    fn snapshot_names() {
        for ok in ["antes-de-actualizar", "v1.2", "a", "Snap_2"] {
            assert!(is_snapshot_name(ok), "{ok}");
        }
        for bad in ["", "-a", ".a", "con espacio", "a/b", &"x".repeat(41)] {
            assert!(!is_snapshot_name(bad), "{bad}");
        }
    }
}
