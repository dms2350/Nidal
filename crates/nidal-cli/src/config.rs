//! Configuración local de la CLI: `~/.config/nidal/config.json` (0600).

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub server: String,
    pub ca_cert: PathBuf,
    pub token: String,
}

/// `NIDAL_CONFIG`, o `$XDG_CONFIG_HOME/nidal/config.json`, o `~/.config/nidal/config.json`.
pub fn default_path() -> anyhow::Result<PathBuf> {
    if let Some(p) = std::env::var_os("NIDAL_CONFIG") {
        return Ok(p.into());
    }
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME no está definido")?)
            .join(".config"),
    };
    Ok(base.join("nidal/config.json"))
}

pub fn load(path: &Path) -> anyhow::Result<Config> {
    let raw = std::fs::read_to_string(path).with_context(|| {
        format!(
            "no se pudo leer {} (¿has ejecutado `nidal login`?)",
            path.display()
        )
    })?;
    serde_json::from_str(&raw).with_context(|| format!("{} no es válido", path.display()))
}

pub fn save(path: &Path, cfg: &Config) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    // Si el archivo ya existía con otros permisos, `mode` no los cambia.
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(serde_json::to_string_pretty(cfg)?.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_private_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/config.json");
        let cfg = Config {
            server: "https://h:8443".into(),
            ca_cert: "/x/ca.pem".into(),
            token: "nidal_abc".into(),
        };
        save(&path, &cfg).unwrap();
        assert_eq!(load(&path).unwrap(), cfg);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Un archivo previo con permisos abiertos queda en 0600.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        save(&path, &cfg).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn missing_config_explains_login() {
        let err = load(Path::new("/no/existe.json")).unwrap_err();
        assert!(format!("{err:#}").contains("nidal login"));
    }
}
