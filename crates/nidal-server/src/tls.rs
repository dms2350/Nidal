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

/// IPv4 globales del host (`ip -4 -o addr show scope global`); vacío si `ip` no está.
fn global_ipv4() -> Vec<String> {
    let Ok(out) = std::process::Command::new("ip")
        .args(["-4", "-o", "addr", "show", "scope", "global"])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            l.split_whitespace()
                .nth(3)?
                .split('/')
                .next()
                .map(str::to_owned)
        })
        .collect()
}

fn ca_params() -> anyhow::Result<CertificateParams> {
    let mut p = CertificateParams::new(Vec::<String>::new())?;
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    p.distinguished_name
        .push(DnType::CommonName, "Nidal local CA");
    Ok(p)
}

/// Emite la hoja con la CA dada. Los SAN son los básicos, los configurados y `auto`.
fn issue_leaf(
    dir: &Path,
    issuer: &Issuer<'_, KeyPair>,
    extra: &[String],
    auto: &[String],
) -> anyhow::Result<()> {
    let mut sans = vec!["localhost".to_owned(), "127.0.0.1".to_owned()];
    sans.extend(hostname());
    sans.extend(extra.iter().cloned());
    sans.extend(auto.iter().cloned());
    let mut seen = std::collections::HashSet::new();
    sans.retain(|s| seen.insert(s.clone()));

    let leaf_key = KeyPair::generate()?;
    let mut leaf_params = CertificateParams::new(sans).context("SAN no válido")?;
    leaf_params
        .distinguished_name
        .push(DnType::CommonName, "nidal-server");
    let leaf = leaf_params.signed_by(&leaf_key, issuer)?;
    for f in ["cert.pem", "key.pem"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    write_file(&dir.join("cert.pem"), 0o644, &leaf.pem())?;
    write_file(&dir.join("key.pem"), 0o600, &leaf_key.serialize_pem())?;
    let mut sorted = extra.to_vec();
    sorted.sort();
    std::fs::write(dir.join("sans"), sorted.join("\n"))?;
    Ok(())
}

fn generate_all(dir: &Path, extra: &[String]) -> anyhow::Result<()> {
    let ca_key = KeyPair::generate()?;
    let params = ca_params()?;
    let ca_cert = params.self_signed(&ca_key)?;
    for f in ["ca.pem", "ca-key.pem"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    write_file(&dir.join("ca.pem"), 0o644, &ca_cert.pem())?;
    write_file(&dir.join("ca-key.pem"), 0o600, &ca_key.serialize_pem())?;
    issue_leaf(dir, &Issuer::new(params, ca_key), extra, &global_ipv4())
}

/// Reutiliza `data_dir/tls/{cert,key}.pem`; si no existen, genera CA y hoja. Si los SAN
/// configurados no estaban en la hoja, la re-emite con la misma CA (o regenera todo si la
/// instalación es anterior a `ca-key.pem`). Las IPs del host solo se añaden al generar.
pub fn ensure_tls(data_dir: &Path, extra_sans: &[String]) -> anyhow::Result<TlsFiles> {
    let dir = data_dir.join("tls");
    let files = TlsFiles {
        cert: dir.join("cert.pem"),
        key: dir.join("key.pem"),
    };
    std::fs::create_dir_all(&dir)?;
    if !(files.cert.exists() && files.key.exists()) {
        generate_all(&dir, extra_sans)?;
        return Ok(files);
    }
    let known: Vec<String> = std::fs::read_to_string(dir.join("sans"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    if extra_sans.iter().all(|s| known.contains(s)) {
        return Ok(files);
    }
    match std::fs::read_to_string(dir.join("ca-key.pem")) {
        Ok(pem) => {
            let issuer = Issuer::new(ca_params()?, KeyPair::from_pem(&pem)?);
            // Se conservan los SAN anteriores: quitar uno de la configuración no rompe a nadie.
            let mut all = known;
            all.extend(extra_sans.iter().cloned());
            all.retain(|s| !s.is_empty());
            all.sort();
            all.dedup();
            issue_leaf(&dir, &issuer, &all, &global_ipv4())?;
            tracing::info!("certificado re-emitido con los SAN configurados");
        }
        Err(_) => {
            tracing::warn!(
                "NIDAL_TLS_SAN no estaba en el certificado y no hay tls/ca-key.pem: se regenera \
                 la CA; vuelve a ejecutar `nidal login --ca-cert` con el nuevo ca.pem"
            );
            generate_all(&dir, extra_sans)?;
        }
    }
    Ok(files)
}

/// Configuración TLS del servidor. El intercambio de claves híbrido poscuántico
/// (X25519 + ML-KEM-768) va primero y fijado aquí, no por los defaults de rustls,
/// contra "capturar ahora, descifrar después". Los clásicos quedan para clientes antiguos.
/// Con `client_ca` (modo `--agent-only`) exige un certificado de cliente firmado por esa CA.
/// `web` elige el certificado de cada conexión de la web; un nodo secundario tiene uno solo.
pub fn server_config(
    files: &TlsFiles,
    client_ca: Option<&Path>,
    web: Option<std::sync::Arc<nidal_control::api::certificate::Certificates>>,
) -> anyhow::Result<rustls::ServerConfig> {
    use rustls::crypto::aws_lc_rs::{default_provider, kx_group};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};

    let provider = rustls::crypto::CryptoProvider {
        kx_groups: vec![
            kx_group::X25519MLKEM768,
            kx_group::X25519,
            kx_group::SECP256R1,
        ],
        ..default_provider()
    };
    let certs = CertificateDer::pem_file_iter(&files.cert)?.collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(&files.key)?;
    let provider = std::sync::Arc::new(provider);
    let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?;
    let builder = match client_ca {
        None => builder.with_no_client_auth(),
        Some(ca) => {
            let mut roots = rustls::RootCertStore::empty();
            for c in CertificateDer::pem_file_iter(ca)
                .with_context(|| format!("no se pudo leer {}", ca.display()))?
            {
                roots.add(c?)?;
            }
            let verifier =
                rustls::server::WebPkiClientVerifier::builder_with_provider(roots.into(), provider)
                    .build()?;
            builder.with_client_cert_verifier(verifier)
        }
    };
    let mut cfg = match web {
        Some(web) => builder.with_cert_resolver(web),
        None => builder.with_single_cert(certs, key)?,
    };
    // Lo mismo que ponía `RustlsConfig::from_pem_file`; el agente (con mTLS) solo HTTP/1.1,
    // porque su consola usa `Upgrade` y HTTP/2 no lo admite.
    cfg.alpn_protocols = match client_ca {
        Some(_) => vec![b"http/1.1".to_vec()],
        None => vec![b"h2".to_vec(), b"http/1.1".to_vec()],
    };
    Ok(cfg)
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

    #[test]
    fn reissues_leaf_with_same_ca_for_new_sans() {
        let tmp = tempfile::tempdir().unwrap();
        ensure_tls(tmp.path(), &[]).unwrap();
        let tls = tmp.path().join("tls");
        let (ca, cert) = (
            std::fs::read(tls.join("ca.pem")).unwrap(),
            std::fs::read(tls.join("cert.pem")).unwrap(),
        );
        assert_eq!(
            std::fs::metadata(tls.join("ca-key.pem"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        ensure_tls(tmp.path(), &["nidal.example".into()]).unwrap();
        assert_ne!(std::fs::read(tls.join("cert.pem")).unwrap(), cert);
        assert_eq!(std::fs::read(tls.join("ca.pem")).unwrap(), ca);
        // Ya conocido: no se vuelve a emitir.
        let again = std::fs::read(tls.join("cert.pem")).unwrap();
        ensure_tls(tmp.path(), &["nidal.example".into()]).unwrap();
        assert_eq!(std::fs::read(tls.join("cert.pem")).unwrap(), again);
    }

    /// Handshake en memoria con un cliente que solo acepta ML-KEM híbrido.
    #[test]
    fn negotiates_post_quantum_hybrid() {
        use rustls::crypto::aws_lc_rs::{default_provider, kx_group};
        use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
        use std::sync::Arc;

        let tmp = tempfile::tempdir().unwrap();
        let files = ensure_tls(tmp.path(), &[]).unwrap();
        let server_cfg = server_config(&files, None, None).unwrap();
        assert_eq!(
            server_cfg.crypto_provider().kx_groups[0].name(),
            rustls::NamedGroup::X25519MLKEM768
        );

        let mut roots = rustls::RootCertStore::empty();
        for c in CertificateDer::pem_file_iter(tmp.path().join("tls/ca.pem")).unwrap() {
            roots.add(c.unwrap()).unwrap();
        }
        let only_pq = rustls::crypto::CryptoProvider {
            kx_groups: vec![kx_group::X25519MLKEM768],
            ..default_provider()
        };
        let client_cfg = rustls::ClientConfig::builder_with_provider(Arc::new(only_pq))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let mut client = rustls::ClientConnection::new(
            Arc::new(client_cfg),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        let mut server = rustls::ServerConnection::new(Arc::new(server_cfg)).unwrap();

        for _ in 0..10 {
            let mut buf = Vec::new();
            client.write_tls(&mut buf).unwrap();
            server.read_tls(&mut buf.as_slice()).unwrap();
            server.process_new_packets().unwrap();
            buf.clear();
            server.write_tls(&mut buf).unwrap();
            client.read_tls(&mut buf.as_slice()).unwrap();
            client.process_new_packets().unwrap();
            if !client.is_handshaking() && !server.is_handshaking() {
                break;
            }
        }
        assert!(!client.is_handshaking());
        assert_eq!(
            server.negotiated_key_exchange_group().unwrap().name(),
            rustls::NamedGroup::X25519MLKEM768
        );
    }

    #[test]
    fn legacy_install_without_ca_key_is_regenerated_only_for_new_sans() {
        let tmp = tempfile::tempdir().unwrap();
        ensure_tls(tmp.path(), &[]).unwrap();
        let tls = tmp.path().join("tls");
        std::fs::remove_file(tls.join("ca-key.pem")).unwrap();
        let ca = std::fs::read(tls.join("ca.pem")).unwrap();
        ensure_tls(tmp.path(), &[]).unwrap();
        assert_eq!(std::fs::read(tls.join("ca.pem")).unwrap(), ca);
        ensure_tls(tmp.path(), &["nidal.example".into()]).unwrap();
        assert_ne!(std::fs::read(tls.join("ca.pem")).unwrap(), ca);
        assert!(tls.join("ca-key.pem").exists());
    }
}
