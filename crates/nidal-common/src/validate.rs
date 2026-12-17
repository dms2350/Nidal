//! Validación de entradas de la API (frontera de confianza: el agente corre como root).

use serde::Serialize;
use utoipa::ToSchema;

use crate::CreateInstanceRequest;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FieldError {
    pub field: &'static str,
    pub message: String,
}

const KEY_PREFIXES: [&str; 4] = ["ssh-ed25519 ", "ssh-rsa ", "ecdsa-sha2-", "sk-"];
const MAX_KEY_LEN: usize = 8192;

/// `^[a-z]([a-z0-9-]{0,61}[a-z0-9])?$`
fn is_hostname(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && b[0].is_ascii_lowercase()
        && b[b.len() - 1] != b'-'
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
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
fn is_image_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

fn is_ssh_key(s: &str) -> bool {
    s.len() <= MAX_KEY_LEN
        && !s.chars().any(char::is_control)
        && KEY_PREFIXES.iter().any(|p| s.starts_with(p))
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
        err(
            "name",
            "debe ser un hostname en minúsculas (a-z, 0-9, '-'), de 1 a 63 caracteres",
        );
    }
    if !is_image_name(&req.image) {
        err("image", "nombre de imagen no válido");
    }
    if !(1..=64).contains(&req.vcpus) {
        err("vcpus", "debe estar entre 1 y 64");
    }
    if !(256..=262_144).contains(&req.memory_mb) {
        err("memory_mb", "debe estar entre 256 y 262144");
    }
    if req.disk_gb.is_some_and(|d| !(1..=2048).contains(&d)) {
        err("disk_gb", "debe estar entre 1 y 2048");
    }
    if req
        .user
        .as_deref()
        .is_some_and(|u| u == "root" || !is_unix_user(u))
    {
        err("user", "usuario de Unix no válido (y distinto de root)");
    }
    if req.ssh_keys.is_empty() {
        err("ssh_keys", "se necesita al menos una clave SSH");
    } else if !req.ssh_keys.iter().all(|k| is_ssh_key(k)) {
        err(
            "ssh_keys",
            "clave SSH no válida: una sola línea que empiece por ssh-ed25519, ssh-rsa, ecdsa-sha2- o sk-",
        );
    }

    if errs.is_empty() { Ok(()) } else { Err(errs) }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        }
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
            ("ssh_keys", |r| r.ssh_keys.clear()),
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
}
