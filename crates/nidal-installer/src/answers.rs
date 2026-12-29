//! Respuestas del instalador (TUI y modo desatendido) y su validación con funciones puras.

use std::fmt;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const KEYBOARDS: [&str; 9] = ["us", "es", "latam", "gb", "de", "fr", "it", "pt", "br"];
const ZONES: &str = include_str!("zones.txt");

/// Texto que nunca se imprime: `Debug` y `Display` lo enmascaran.
#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct Sensitive(String);

impl Sensitive {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for Sensitive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}
impl fmt::Display for Sensitive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum After {
    #[default]
    Poweroff,
    Reboot,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Dhcp,
    Static,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkAnswers {
    /// `auto` o el nombre de una interfaz.
    #[serde(default = "auto")]
    pub interface: String,
    #[serde(default)]
    pub mode: Mode,
    pub address: Option<String>,
    pub gateway: Option<String>,
    #[serde(default)]
    pub dns: Vec<String>,
}

fn auto() -> String {
    "auto".into()
}

impl Default for NetworkAnswers {
    fn default() -> Self {
        Self {
            interface: auto(),
            mode: Mode::Dhcp,
            address: None,
            gateway: None,
            dns: vec![],
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answers {
    /// Disco completo. En el instalador se canonicaliza antes de usarlo.
    pub disk: PathBuf,
    /// Obligatorio en desatendido.
    #[serde(default)]
    pub wipe: bool,
    pub hostname: String,
    pub timezone: String,
    pub keyboard: String,
    pub password: Sensitive,
    #[serde(default)]
    pub ssh_authorized_keys: Vec<String>,
    /// Que root entre por SSH con su contraseña, además de con las claves.
    #[serde(default)]
    pub ssh_password: bool,
    #[serde(default)]
    pub after: After,
    #[serde(default)]
    pub network: NetworkAnswers,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AnswersError {
    #[error("{field}: {msg}")]
    Invalid { field: &'static str, msg: String },
    #[error("respuestas ilegibles: {0}")]
    Parse(String),
}

fn bad(field: &'static str, msg: impl Into<String>) -> AnswersError {
    AnswersError::Invalid {
        field,
        msg: msg.into(),
    }
}

impl Answers {
    pub fn from_toml(s: &str) -> Result<Self, AnswersError> {
        let a: Self =
            toml::from_str(s).map_err(|e| AnswersError::Parse(e.message().to_string()))?;
        a.validate()?;
        Ok(a)
    }

    pub fn from_file(p: &Path) -> Result<Self, AnswersError> {
        let s = std::fs::read_to_string(p)
            .map_err(|e| AnswersError::Parse(format!("{}: {e}", p.display())))?;
        Self::from_toml(&s)
    }

    pub fn validate(&self) -> Result<(), AnswersError> {
        if !self.disk.is_absolute() {
            return Err(bad("disk", "debe ser una ruta absoluta de /dev"));
        }
        validate_hostname(&self.hostname).map_err(|m| bad("hostname", m))?;
        validate_timezone(&self.timezone).map_err(|m| bad("timezone", m))?;
        validate_keyboard(&self.keyboard).map_err(|m| bad("keyboard", m))?;
        validate_password(self.password.expose()).map_err(|m| bad("password", m))?;
        for k in &self.ssh_authorized_keys {
            validate_ssh_key(k).map_err(|m| bad("ssh_authorized_keys", m))?;
        }
        validate_network(&self.network)
    }
}

pub fn validate_network(n: &NetworkAnswers) -> Result<(), AnswersError> {
    validate_iface(&n.interface).map_err(|m| bad("network.interface", m))?;
    if n.mode == Mode::Static {
        let addr = n
            .address
            .as_deref()
            .ok_or_else(|| bad("network.address", "obligatoria con mode = \"static\""))?;
        let (ip, prefix) = validate_cidr(addr).map_err(|m| bad("network.address", m))?;
        let gw = n
            .gateway
            .as_deref()
            .ok_or_else(|| bad("network.gateway", "obligatoria con mode = \"static\""))?;
        validate_gateway(gw, ip, prefix).map_err(|m| bad("network.gateway", m))?;
        validate_dns(&n.dns).map_err(|m| bad("network.dns", m))?;
    }
    Ok(())
}

pub fn validate_iface(s: &str) -> Result<(), String> {
    let ok = !s.is_empty()
        && s.len() <= 15
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b':'));
    if ok {
        Ok(())
    } else {
        Err("nombre de interfaz no válido (1 a 15 caracteres alfanuméricos, _ . - :)".into())
    }
}

/// RFC 1123: etiquetas de 1 a 63 caracteres `[a-z0-9-]` sin guion al inicio ni al final; total <= 64
/// (el máximo de Linux para el nombre del equipo).
pub fn validate_hostname(s: &str) -> Result<(), String> {
    if s.is_empty() || s.len() > 64 {
        return Err("de 1 a 64 caracteres".into());
    }
    for l in s.split('.') {
        let b = l.as_bytes();
        let ok = (1..=63).contains(&b.len())
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
            && b[0] != b'-'
            && b[b.len() - 1] != b'-';
        if !ok {
            return Err(format!(
                "etiqueta '{l}' no válida: 1 a 63 caracteres a-z, 0-9 y -, sin guion al inicio ni al final"
            ));
        }
    }
    Ok(())
}

/// Nombre corto del host: la primera etiqueta.
pub fn short_hostname(s: &str) -> &str {
    s.split('.').next().unwrap_or(s)
}

fn is_global_unicast(ip: Ipv4Addr) -> bool {
    !(ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() || ip.is_broadcast())
}

fn mask(prefix: u8) -> u32 {
    u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0)
}

/// `a.b.c.d/p` con p en 1..=32, sin dirección de red ni de broadcast (en /31 y /32 no aplica).
pub fn validate_cidr(s: &str) -> Result<(Ipv4Addr, u8), String> {
    let (ip, p) = s.split_once('/').ok_or("formato a.b.c.d/prefijo")?;
    let ip: Ipv4Addr = ip.parse().map_err(|_| "IPv4 no válida")?;
    let prefix: u8 = p.parse().map_err(|_| "prefijo no válido")?;
    if !(1..=32).contains(&prefix) {
        return Err("el prefijo debe estar entre 1 y 32".into());
    }
    if !is_global_unicast(ip) {
        return Err("dirección no utilizable".into());
    }
    let (n, m) = (u32::from(ip), mask(prefix));
    if prefix <= 30 && (n & !m == 0 || n & !m == !m) {
        return Err("es la dirección de red o de broadcast".into());
    }
    Ok((ip, prefix))
}

pub fn validate_gateway(s: &str, ip: Ipv4Addr, prefix: u8) -> Result<(), String> {
    let gw: Ipv4Addr = s.parse().map_err(|_| "IPv4 no válida")?;
    let m = mask(prefix);
    if u32::from(gw) & m != u32::from(ip) & m {
        return Err("fuera de la subred".into());
    }
    if gw == ip || !is_global_unicast(gw) {
        return Err("dirección no utilizable".into());
    }
    Ok(())
}

pub fn validate_dns(v: &[String]) -> Result<(), String> {
    if !(1..=3).contains(&v.len()) {
        return Err("de 1 a 3 servidores".into());
    }
    for s in v {
        s.parse::<std::net::IpAddr>()
            .map_err(|_| format!("'{s}' no es una IP"))?;
    }
    Ok(())
}

pub fn zones() -> impl Iterator<Item = &'static str> {
    ZONES.lines()
}

pub fn validate_timezone(s: &str) -> Result<(), String> {
    if zones().any(|z| z == s) {
        Ok(())
    } else {
        Err("zona no reconocida (formato Europe/Madrid)".into())
    }
}

pub fn validate_keyboard(s: &str) -> Result<(), String> {
    if KEYBOARDS.contains(&s) {
        Ok(())
    } else {
        Err(format!("una de: {}", KEYBOARDS.join(" ")))
    }
}

/// 12 a 128 caracteres, sin saltos de línea ni `:` (va a `chpasswd`).
pub fn validate_password(s: &str) -> Result<(), String> {
    let n = s.chars().count();
    if !(12..=128).contains(&n) {
        return Err("de 12 a 128 caracteres".into());
    }
    if s.contains(['\n', '\r', ':', '\0']) {
        return Err("no puede contener ':' ni saltos de línea".into());
    }
    Ok(())
}

pub fn validate_ssh_key(s: &str) -> Result<(), String> {
    let kind = s.split_whitespace().next().unwrap_or("");
    let known = matches!(kind, "ssh-ed25519" | "ssh-rsa")
        || kind.starts_with("ecdsa-sha2-nistp")
        || kind.starts_with("sk-");
    if !known {
        return Err("tipo de clave no admitido".into());
    }
    if s.contains(['\n', '\r', '\0']) || s.split_whitespace().count() < 2 {
        return Err("debe ser una sola línea 'tipo clave [comentario]'".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DHCP: &str = include_str!("../../../tests/fixtures/answers-dhcp.toml");
    const STATIC: &str = include_str!("../../../tests/fixtures/answers-static.toml");

    #[test]
    fn fixtures_are_valid() {
        let a = Answers::from_toml(DHCP).unwrap();
        assert!(a.wipe && a.network.mode == Mode::Dhcp);
        let a = Answers::from_toml(STATIC).unwrap();
        assert_eq!(a.network.mode, Mode::Static);
        assert_eq!(a.network.dns, ["10.0.2.3"]);
    }

    #[test]
    fn rejects_unknown_fields_and_bad_values() {
        let with = |k: &str, v: &str| {
            let rest = DHCP
                .lines()
                .filter(|l| !l.starts_with(k))
                .collect::<Vec<_>>()
                .join("\n");
            format!("{k} = {v}\n{rest}")
        };
        assert!(Answers::from_toml(&with("hostname", "\"ok\"")).is_ok());
        assert!(Answers::from_toml(&format!("extra = 1\n{DHCP}")).is_err());
        assert!(Answers::from_toml(&with("hostname", "\"-malo\"")).is_err());
        assert!(Answers::from_toml(&with("timezone", "\"Mars/Base\"")).is_err());
        assert!(Answers::from_toml(&with("keyboard", "\"dvorak\"")).is_err());
        assert!(Answers::from_toml(&with("password", "\"corta\"")).is_err());
        assert!(Answers::from_toml(&with("ssh_authorized_keys", "[\"ssh-dss AAAA x\"]")).is_err());
        assert!(Answers::from_toml(&with("disk", "\"sda\"")).is_err());
    }

    #[test]
    fn hostnames() {
        for ok in [
            "nidal",
            "nidal-1.lan",
            "a.b.c",
            &"a".repeat(63),
            &format!("{}.b", "a".repeat(62)),
        ] {
            assert!(validate_hostname(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "-a",
            "a-",
            "a..b",
            "a.",
            "A",
            "a_b",
            &"a".repeat(64),
            &format!("{}.{}", "a".repeat(32), "b".repeat(32)),
        ] {
            assert!(validate_hostname(bad).is_err(), "{bad}");
        }
        assert_eq!(short_hostname("nidal-ci.lan"), "nidal-ci");
    }

    #[test]
    fn cidr_and_gateway() {
        assert_eq!(validate_cidr("10.0.2.15/24").unwrap().1, 24);
        for bad in [
            "10.0.2.15",
            "10.0.2.15/0",
            "10.0.2.15/33",
            "10.0.2.0/24",
            "10.0.2.255/24",
            "127.0.0.1/8",
            "0.0.0.0/8",
            "10.0.2.x/24",
            "224.0.0.1/24",
        ] {
            assert!(validate_cidr(bad).is_err(), "{bad}");
        }
        assert!(validate_cidr("10.0.2.0/31").is_ok());
        let ip: Ipv4Addr = "10.0.2.15".parse().unwrap();
        assert!(validate_gateway("10.0.2.2", ip, 24).is_ok());
        assert!(validate_gateway("10.0.3.2", ip, 24).is_err());
        assert!(validate_gateway("10.0.2.15", ip, 24).is_err());
    }

    #[test]
    fn static_needs_everything() {
        let mut n = NetworkAnswers {
            mode: Mode::Static,
            ..Default::default()
        };
        assert!(validate_network(&n).is_err());
        n.address = Some("10.0.2.15/24".into());
        n.gateway = Some("10.0.2.2".into());
        assert!(validate_network(&n).is_err()); // sin DNS
        n.dns = vec!["10.0.2.3".into(); 4];
        assert!(validate_network(&n).is_err());
        n.dns = vec!["10.0.2.3".into(), "2606:4700:4700::1111".into()];
        assert!(validate_network(&n).is_ok());
        n.interface = "../x".into();
        assert!(validate_network(&n).is_err());
    }

    #[test]
    fn passwords_and_keys() {
        assert!(validate_password("doce-caracteres").is_ok());
        assert!(validate_password("onceonceonc").is_err());
        assert!(validate_password("con:dospuntos-ok").is_err());
        assert!(validate_password("con\nsalto-de-linea").is_err());
        assert!(validate_password(&"a".repeat(129)).is_err());
        assert!(validate_ssh_key("ssh-ed25519 AAAA ci").is_ok());
        assert!(validate_ssh_key("sk-ssh-ed25519@openssh.com AAAA").is_ok());
        assert!(validate_ssh_key("ecdsa-sha2-nistp256 AAAA").is_ok());
        assert!(validate_ssh_key("ssh-ed25519").is_err());
        assert!(validate_ssh_key("ssh-ed25519 AAAA\nssh-rsa BBBB").is_err());
        assert!(validate_ssh_key("command=\"x\" ssh-ed25519 AAAA").is_err());
    }

    #[test]
    fn zones_and_keyboards() {
        assert!(validate_timezone("Europe/Madrid").is_ok());
        assert!(validate_timezone("UTC").is_ok());
        assert!(validate_timezone("../etc/passwd").is_err());
        assert!(validate_keyboard("es").is_ok() && validate_keyboard("xx").is_err());
    }

    #[test]
    fn password_never_printed() {
        let a = Answers::from_toml(DHCP).unwrap();
        let pw = a.password.expose().to_string();
        assert!(!format!("{a:?}").contains(&pw) && !format!("{a:#?}").contains(&pw));
    }
}
