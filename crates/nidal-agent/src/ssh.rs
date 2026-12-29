//! Acceso SSH de root al equipo: con contraseña o sin ella, y qué llaves entran (docs/fase52-plan.md).

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use nidal_common::{HostSsh, NIDAL_SSH_KEY, SshChange, SshKey, is_ssh_key};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::services::run;

/// Con la ruta entera: sshd no arranca sin ella.
const SSHD: &str = "/usr/sbin/sshd";
/// Va delante de `10-nidal.conf`, que trae la ISO, y solo afecta a root.
const CONF: &str = "/etc/ssh/sshd_config.d/05-nidal-root.conf";
/// El instalador escribe lo mismo.
const PASSWORD_ON: &str = include_str!("ssh-password.conf");
/// Sin `PermitRootLogin`: si el equipo no deja entrar a root ni con llave, sigue así.
const PASSWORD_OFF: &str = "# Lo escribe Nidal (acceso SSH del nodo): no editarlo a mano.\n\
    Match User root\n    PasswordAuthentication no\n    KbdInteractiveAuthentication no\n";
const KEYS: &str = "/root/.ssh/authorized_keys";

static CHANGING: Mutex<()> = Mutex::const_new(());

/// Llave de una línea de `authorized_keys`, que puede llevar opciones delante.
fn parse_line(line: &str) -> Option<SshKey> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    let (at, blob) = words.windows(2).enumerate().find_map(|(i, w)| {
        let blob = STANDARD.decode(w[1]).ok()?;
        // La llave empieza por su tipo, con su longitud en cuatro bytes.
        let (len, rest) = blob.split_first_chunk::<4>()?;
        let kind = rest.get(..u32::from_be_bytes(*len) as usize)?;
        (kind == w[0].as_bytes() && rest.len() > kind.len()).then_some((i, blob))
    })?;
    let hash = Sha256::digest(&blob);
    let comment = words[at + 2..].join(" ");
    Some(SshKey {
        id: hash.iter().map(|b| format!("{b:02x}")).collect(),
        kind: words[at].to_owned(),
        fingerprint: format!("SHA256:{}", STANDARD_NO_PAD.encode(hash)),
        nidal: comment == NIDAL_SSH_KEY,
        comment,
    })
}

/// Quita las líneas de las llaves que cumplen `gone`; lo demás queda tal cual.
fn without(text: &str, gone: impl Fn(&SshKey) -> bool) -> String {
    let keep = |l: &&str| !parse_line(l).is_some_and(|k| gone(&k));
    text.split_inclusive('\n').filter(keep).collect()
}

fn with(mut text: String, key: &str) -> anyhow::Result<String> {
    let new = parse_line(key).filter(|_| is_ssh_key(key));
    let new = new.context("esa llave pública no se puede leer: ¿está entera?")?;
    if text.lines().filter_map(parse_line).any(|k| k.id == new.id) {
        bail!("esa llave ya está");
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text + key.trim() + "\n")
}

/// Fichero nuevo con esos permisos, y después el cambio de nombre: nunca queda a medias.
fn replace(path: &Path, text: &str, mode: u32) -> anyhow::Result<()> {
    // Si es un enlace, se cambia el fichero al que apunta.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mut tmp = path.clone().into_os_string();
    tmp.push(".nidal-tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::remove_file(&tmp).ok();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)
        .with_context(|| format!("no se pudo crear {}", tmp.display()))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&tmp, &path).with_context(|| format!("no se pudo cambiar {}", path.display()))
}

fn read_or_empty(path: &str) -> anyhow::Result<String> {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        r => r.with_context(|| format!("no se pudo leer {path}")),
    }
}

/// Lo que dice `sshd -T` para root: si le vale una contraseña.
fn password_allowed(effective: &str) -> bool {
    let is = |line: &str| effective.lines().any(|l| l == line);
    is("permitrootlogin yes")
        && (is("passwordauthentication yes") || is("kbdinteractiveauthentication yes"))
}

async fn password() -> anyhow::Result<bool> {
    let args = ["-T", "-C", "user=root,host=localhost,addr=127.0.0.1"];
    Ok(password_allowed(&run(SSHD, &args).await?))
}

async fn set_password(on: bool) -> anyhow::Result<()> {
    let old = match std::fs::read_to_string(CONF) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        r => Some(r.with_context(|| format!("no se pudo leer {CONF}"))?),
    };
    let text = if on { PASSWORD_ON } else { PASSWORD_OFF };
    let change = async {
        replace(Path::new(CONF), text, 0o644)?;
        // Comprueba la configuración entera, y además que esto manda sobre lo que haya en el equipo.
        if password().await? != on {
            bail!("otra configuración de /etc/ssh manda sobre la de Nidal");
        }
        run("systemctl", &["try-reload-or-restart", "ssh.service"]).await
    };
    let Err(e) = change.await else {
        return Ok(());
    };
    match old {
        Some(old) => replace(Path::new(CONF), &old, 0o644)?,
        None => std::fs::remove_file(CONF)?,
    }
    // Por si llegó a cargar la nueva.
    run("systemctl", &["try-reload-or-restart", "ssh.service"])
        .await
        .ok();
    Err(e.context("no se cambió el acceso SSH"))
}

/// `None` si el equipo no tiene servidor SSH.
pub async fn read() -> anyhow::Result<Option<HostSsh>> {
    if !Path::new(SSHD).exists() {
        return Ok(None);
    }
    let keys = read_or_empty(KEYS)?;
    Ok(Some(HostSsh {
        password: password().await?,
        keys: keys.lines().filter_map(parse_line).collect(),
    }))
}

pub async fn change(change: &SshChange) -> anyhow::Result<()> {
    let _one = CHANGING.lock().await;
    if !Path::new(SSHD).exists() {
        bail!("este equipo no tiene servidor SSH");
    }
    if let SshChange::Password(on) = change {
        tracing::info!("acceso SSH con contraseña: {on}, pedido desde la API");
        return set_password(*on).await;
    }
    let old = read_or_empty(KEYS)?;
    let new = match change {
        SshChange::AddKey(key) => with(old, key)?,
        SshChange::NidalKey(key) => with(without(&old, |k| k.nidal), key)?,
        SshChange::RemoveKey(id) => {
            let new = without(&old, |k| k.id == *id);
            if new == old {
                bail!("esa llave ya no está");
            }
            new
        }
        SshChange::Password(_) => unreachable!("ya tratado"),
    };
    if let Some(dir) = Path::new(KEYS).parent().filter(|d| !d.exists()) {
        std::fs::DirBuilder::new().mode(0o700).create(dir)?;
    }
    replace(Path::new(KEYS), &new, 0o600)?;
    tracing::info!("llaves SSH de root cambiadas desde la API");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const ANA: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ ana@casa";
    const LUIS: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIIHOpHuQOANfUkA0KbGEWwNUBbUuPoGwXhFkMsyHwVZm";

    #[test]
    fn only_the_asked_key_changes() {
        // Con opciones, comentarios y sin salto final: lo ajeno no se toca.
        let old = format!("# mías\n\nfrom=\"10.0.0.0/8\",no-pty {ANA}\nroto AAAA\n{LUIS}");
        let keys: Vec<_> = old.lines().filter_map(parse_line).collect();
        assert_eq!(keys.len(), 2);
        assert_eq!(
            (&*keys[0].kind, &*keys[0].comment),
            ("ssh-ed25519", "ana@casa")
        );
        assert!(!keys[0].nidal);

        assert!(with(old.clone(), ANA).is_err(), "repetida");
        for bad in [
            "",
            "ssh-ed25519 AAAA",
            "ssh-rsa AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ",
            &format!("{ANA}\n{LUIS}"),
        ] {
            assert!(with(String::new(), bad).is_err(), "{bad}");
        }

        let mine = |b: &str| format!("ssh-ed25519 {b} {NIDAL_SSH_KEY}");
        let first = mine("AAAAC3NzaC1lZDI1NTE5AAAAIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
        let second = mine("AAAAC3NzaC1lZDI1NTE5AAAAIBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB");
        let one = with(old.clone(), &first).unwrap();
        assert_eq!(one, format!("{old}\n{first}\n"));
        let two = with(without(&one, |k| k.nidal), &second).unwrap();
        assert_eq!(two, format!("{old}\n{second}\n"));
        assert_eq!(
            without(&two, |k| k.id == keys[0].id),
            format!("# mías\n\nroto AAAA\n{LUIS}\n{second}\n")
        );
    }

    #[test]
    fn replaced_with_its_mode_and_through_links() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real"), dir.path().join("link"));
        std::fs::write(&real, "viejo").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        replace(&link, "nuevo", 0o600).unwrap();
        assert!(link.is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "nuevo");
        let mode = std::fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_password_needs_root_login_and_a_way_to_type_it() {
        let conf = |root, pass, kbd| {
            format!(
                "port 22\npermitrootlogin {root}\npasswordauthentication {pass}\nkbdinteractiveauthentication {kbd}\n"
            )
        };
        assert!(password_allowed(&conf("yes", "yes", "no")));
        assert!(password_allowed(&conf("yes", "no", "yes")));
        assert!(!password_allowed(&conf("yes", "no", "no")));
        assert!(!password_allowed(&conf("without-password", "yes", "yes")));
        assert!(!password_allowed(""));
    }
}
