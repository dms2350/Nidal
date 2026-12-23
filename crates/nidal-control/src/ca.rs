//! CA del plano de control: firma los certificados de los nodos que se unen (v0.4).
//!
//! Es la misma CA local que firma el certificado HTTPS del servidor (`<data-dir>/tls`).

use std::path::Path;

use rcgen::{
    CertificateParams, CertificateSigningRequestParams, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose,
};
use sha2::{Digest, Sha256};

pub struct ControlCa {
    issuer: Issuer<'static, KeyPair>,
    /// `ca.pem`: el nodo lo usa como `--client-ca` y para verificar al control.
    pub pem: String,
    /// Cliente HTTPS hacia los agentes: se identifica con un certificado de cliente de esta CA
    /// (emitido al arrancar, la clave no sale de memoria) y solo confía en esta CA.
    pub client: reqwest::Client,
}

/// Certificado firmado para un nodo.
pub struct NodeCert {
    pub pem: String,
    /// SHA-256 del DER en hexadecimal.
    pub fingerprint: String,
}

impl ControlCa {
    pub fn from_pem(ca_pem: &str, key_pem: &str) -> anyhow::Result<Self> {
        let issuer = Issuer::from_ca_cert_pem(ca_pem, KeyPair::from_pem(key_pem)?)?;
        let key = KeyPair::generate()?;
        let mut p = CertificateParams::new(Vec::<String>::new())?;
        p.distinguished_name
            .push(DnType::CommonName, "nidal-control");
        p.is_ca = IsCa::ExplicitNoCa;
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let cert = p.signed_by(&key, &issuer)?;
        let client = reqwest::Client::builder()
            .tls_certs_only([reqwest::Certificate::from_pem(ca_pem.as_bytes())?])
            .identity(reqwest::Identity::from_pem(
                format!("{}{}", cert.pem(), key.serialize_pem()).as_bytes(),
            )?)
            // Un nodo sin corriente no contesta: que no retenga el candado de sus VMs.
            .connect_timeout(std::time::Duration::from_secs(5))
            .build()?;
        Ok(ControlCa {
            issuer,
            pem: ca_pem.to_owned(),
            client,
        })
    }

    /// Lee `tls/ca.pem` y `tls/ca-key.pem` de `data_dir`.
    pub fn load(data_dir: &Path) -> anyhow::Result<Self> {
        let dir = data_dir.join("tls");
        Self::from_pem(
            &std::fs::read_to_string(dir.join("ca.pem"))?,
            &std::fs::read_to_string(dir.join("ca-key.pem"))?,
        )
    }

    /// CA nueva en memoria (pruebas).
    pub fn generate() -> anyhow::Result<Self> {
        let key = KeyPair::generate()?;
        let mut p = CertificateParams::new(Vec::<String>::new())?;
        p.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        p.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        p.distinguished_name
            .push(DnType::CommonName, "Nidal test CA");
        let cert = p.self_signed(&key)?;
        Self::from_pem(&cert.pem(), &key.serialize_pem())
    }

    /// Firma la CSR de un nodo. De la CSR solo se toman la clave pública y los SAN: el
    /// certificado nunca es de CA y solo sirve de servidor, así que un nodo no puede usarlo
    /// como cliente contra el agente de otro nodo.
    pub fn sign_node(&self, node_name: &str, csr_pem: &str) -> anyhow::Result<NodeCert> {
        let req = CertificateSigningRequestParams::from_pem(csr_pem)?;
        let mut p = CertificateParams::new(Vec::<String>::new())?;
        p.subject_alt_names = req.params.subject_alt_names;
        anyhow::ensure!(!p.subject_alt_names.is_empty(), "la CSR no trae ningún SAN");
        p.distinguished_name.push(DnType::CommonName, node_name);
        p.is_ca = IsCa::ExplicitNoCa;
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let cert = CertificateSigningRequestParams {
            params: p,
            public_key: req.public_key,
        }
        .signed_by(&self.issuer)?;
        Ok(NodeCert {
            pem: cert.pem(),
            fingerprint: Sha256::digest(cert.der())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_server_only_cert_from_csr() {
        let ca = ControlCa::generate().unwrap();
        let key = KeyPair::generate().unwrap();
        let mut p = CertificateParams::new(vec!["nodo2.lan".to_owned()]).unwrap();
        // Lo que pida la CSR más allá de los SAN se ignora.
        p.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let csr = p.serialize_request(&key).unwrap().pem().unwrap();
        let c = ca.sign_node("nodo2", &csr).unwrap();
        assert_eq!(c.fingerprint.len(), 64);

        let (_, pem) = x509_parser::pem::parse_x509_pem(c.pem.as_bytes()).unwrap();
        let x = pem.parse_x509().unwrap();
        assert!(!x.is_ca());
        let eku = x.extended_key_usage().unwrap().unwrap().value;
        assert!(eku.server_auth && !eku.client_auth);
        assert_eq!(x.subject().to_string(), "CN=nodo2");

        let no_san = CertificateParams::new(Vec::<String>::new())
            .unwrap()
            .serialize_request(&key)
            .unwrap()
            .pem()
            .unwrap();
        assert!(ca.sign_node("nodo2", &no_san).is_err());
        assert!(ca.sign_node("nodo2", "basura").is_err());
    }
}
