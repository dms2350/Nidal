//! Certificados del servidor: una CA local y un certificado hoja firmado por ella.
//!
//! La CLI confía en `ca.pem`: rustls no acepta una hoja autofirmada como ancla de confianza.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::Context;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};

pub struct TlsFiles {
    pub cert: PathBuf,
    pub key: PathBuf,
}

fn write_file(path: &Path, mode: u32, contents: &str) -> anyhow::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .with_context(|| format!("no se pudo crear {}", path.display()))?;
    f.write_all(contents.as_bytes())?;
    Ok(())
}

fn hostname() -> Option<String> {
    let h = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
    Some(h.trim().to_owned()).filter(|h| !h.is_empty())
}

/// Reutiliza `data_dir/tls/{cert,key}.pem` si existen; si no, genera CA y hoja.
pub fn ensure_tls(data_dir: &Path, extra_sans: &[String]) -> anyhow::Result<TlsFiles> {
    let dir = data_dir.join("tls");
    let files = TlsFiles {
        cert: dir.join("cert.pem"),
        key: dir.join("key.pem"),
    };
    if files.cert.exists() && files.key.exists() {
        return Ok(files);
    }
    std::fs::create_dir_all(&dir)?;

    let mut sans = vec!["localhost".to_owned(), "127.0.0.1".to_owned()];
    sans.extend(hostname());
    sans.extend(extra_sans.iter().cloned());
    sans.dedup();

    let ca_key = KeyPair::generate()?;
    let mut ca_params = CertificateParams::new(Vec::<String>::new())?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "Nidal local CA");
    let ca_cert = ca_params.self_signed(&ca_key)?;
    let issuer = Issuer::new(ca_params, ca_key);

    let leaf_key = KeyPair::generate()?;
    let mut leaf_params = CertificateParams::new(sans).context("SAN no válido")?;
    leaf_params
        .distinguished_name
        .push(DnType::CommonName, "nidal-server");
    let leaf = leaf_params.signed_by(&leaf_key, &issuer)?;

    write_file(&dir.join("ca.pem"), 0o644, &ca_cert.pem())?;
    write_file(&files.cert, 0o644, &leaf.pem())?;
    write_file(&files.key, 0o600, &leaf_key.serialize_pem())?;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn generates_once_with_private_key() {
        let tmp = tempfile::tempdir().unwrap();
        let f = ensure_tls(tmp.path(), &["nidal.example".into()]).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&f.key), 0o600);
        assert_eq!(mode(&f.cert), 0o644);
        assert!(tmp.path().join("tls/ca.pem").exists());

        let before = std::fs::read(&f.cert).unwrap();
        let again = ensure_tls(tmp.path(), &[]).unwrap();
        assert_eq!(std::fs::read(&again.cert).unwrap(), before);
    }
}
