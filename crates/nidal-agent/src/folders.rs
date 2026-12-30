//! Carpetas del nodo dentro de una VM (virtiofs): un `virtiofsd` por carpeta (docs/fase59-plan.md).

use std::path::Path;

use anyhow::{Context, bail};
use nidal_common::is_folder_path;

/// Lo del sistema: quien manda dentro de la VM escribe en la carpeta como root.
const FORBIDDEN: [&str; 9] = [
    "/etc", "/boot", "/root", "/proc", "/sys", "/dev", "/run", "/usr", "/var",
];

/// ¿Se puede compartir? Tiene que existir y no llevar a otro sitio ni al sistema del nodo.
pub fn check(path: &str, data_dir: &Path) -> anyhow::Result<()> {
    if !is_folder_path(path) {
        bail!("ruta no válida: {path:?}");
    }
    let real = std::fs::canonicalize(path).with_context(|| format!("no se puede abrir {path}"))?;
    if real != Path::new(path) {
        bail!("{path} es un enlace a {0}: usa {0}", real.display());
    }
    if !real.is_dir() {
        bail!("{path} no es una carpeta");
    }
    let data_dir = data_dir.canonicalize()?;
    if FORBIDDEN.iter().any(|f| real.starts_with(f))
        || real.starts_with(&data_dir)
        || data_dir.starts_with(&real)
        || real.parent().is_none()
    {
        bail!("{path} es del sistema del nodo o de Nidal: no se puede compartir");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_folders_outside_the_system_are_shared() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let data = root.join("nidal/datos");
        std::fs::create_dir_all(data.join("images")).unwrap();
        std::fs::create_dir(root.join("fotos")).unwrap();
        std::fs::write(root.join("fichero"), "").unwrap();
        std::os::unix::fs::symlink("/etc", root.join("enlace")).unwrap();
        let check = |p: &str| check(p, &data);
        let own = |p: &str| check(root.join(p).to_str().unwrap());
        own("fotos").unwrap();
        for bad in [
            "fichero",
            "enlace",
            "nada",
            "nidal",
            "nidal/datos",
            "nidal/datos/images",
        ] {
            assert!(own(bad).is_err(), "{bad}");
        }
        for bad in [
            "/",
            "/etc",
            "/etc/ssh",
            "/usr/share",
            "/var/lib",
            "/proc",
            "srv",
            "/srv/../etc",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }
}
