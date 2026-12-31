//! Certificado propio de la web, además del que hace Nidal con su CA (docs/fase57-plan.md).
//!
//! El propio solo se enseña a quien entra por uno de sus nombres. Por la IP, o por otro nombre, sale el de Nidal: así la
//! CLI y los equipos que se unen, que se fían de esa CA, siguen funcionando.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use anyhow::Context;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use x509_parser::prelude::{FromDer, GeneralName, X509Certificate};

use super::acme;
use super::users::validation;
use crate::AppState;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(
        get_certificate,
        put_certificate,
        delete_certificate
    ))
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(super) struct CertificateInfo {
    /// Nombres y direcciones para los que vale.
    pub(super) names: Vec<String>,
    pub(super) issuer: String,
    /// Segundos Unix.
    pub(super) not_before: i64,
    pub(super) expires_at: i64,
}

#[derive(Debug)]
struct Cert {
    key: Arc<CertifiedKey>,
    info: CertificateInfo,
}

impl Cert {
    fn parse(cert: &[u8], key: &[u8]) -> anyhow::Result<Self> {
        let chain = CertificateDer::pem_slice_iter(cert)
            .collect::<Result<Vec<_>, _>>()
            .ok()
            .filter(|c| !c.is_empty())
            .context("no es un certificado en PEM")?;
        let info = info(&chain[0])?;
        let key = PrivateKeyDer::from_pem_slice(key)
            .ok()
            .context("no es una clave privada en PEM, sin contraseña")?;
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        let key = CertifiedKey::from_der(chain, key, &provider)
            .ok()
            .context("la clave no es la de ese certificado")?;
        Ok(Cert {
            key: Arc::new(key),
            info,
        })
    }

    /// Como `parse`, para uno que se va a poner.
    fn usable(cert: &str, key: &str) -> anyhow::Result<Self> {
        let c = Cert::parse(cert.as_bytes(), key.as_bytes())?;
        let is_name = |n: &String| n.parse::<std::net::IpAddr>().is_err();
        anyhow::ensure!(
            c.info.names.iter().any(is_name),
            "no lleva ningún nombre: Nidal lo usa al entrar por uno de sus nombres, no por la IP"
        );
        anyhow::ensure!(c.info.expires_at > now(), "ha caducado");
        Ok(c)
    }
}

fn info(der: &CertificateDer<'_>) -> anyhow::Result<CertificateInfo> {
    let (_, x) = X509Certificate::from_der(der)
        .ok()
        .context("no es un certificado válido")?;
    let mut names = vec![];
    if let Ok(Some(san)) = x.subject_alternative_name() {
        for n in &san.value.general_names {
            match n {
                GeneralName::DNSName(d) => names.push(d.to_ascii_lowercase()),
                GeneralName::IPAddress(b) => {
                    let ip = <[u8; 4]>::try_from(*b)
                        .map(std::net::IpAddr::from)
                        .or_else(|_| <[u8; 16]>::try_from(*b).map(std::net::IpAddr::from));
                    names.extend(ip.ok().map(|i| i.to_string()));
                }
                _ => {}
            }
        }
    }
    Ok(CertificateInfo {
        names,
        issuer: x.issuer().to_string(),
        not_before: x.validity().not_before.timestamp(),
        expires_at: x.validity().not_after.timestamp(),
    })
}

/// ¿Vale el certificado para `host`? Un comodín cubre un solo nivel.
fn covers(names: &[String], host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let parent = host.split_once('.').map(|(_, p)| p);
    names
        .iter()
        .any(|n| *n == host || n.strip_prefix("*.").is_some_and(|n| Some(n) == parent))
}

/// Elige el certificado de cada conexión. Cambiar el propio vale desde la siguiente, sin reiniciar.
#[derive(Debug)]
pub struct Certificates {
    dir: PathBuf,
    own: Cert,
    custom: RwLock<Option<Cert>>,
}

impl Certificates {
    /// Los de `<data_dir>/tls`; `cert` y `key` son los que hizo Nidal.
    pub fn load(data_dir: &Path, cert: &Path, key: &Path) -> anyhow::Result<Self> {
        let dir = data_dir.join("tls");
        let own = Cert::parse(&std::fs::read(cert)?, &std::fs::read(key)?)?;
        let custom = match std::fs::read(dir.join("custom.pem")) {
            // Certificado y clave van en el mismo fichero: así nunca queda uno sin el otro.
            Ok(pem) => Cert::parse(&pem, &pem)
                .inspect_err(|e| tracing::error!("el certificado propio no se puede usar: {e:#}"))
                .ok(),
            Err(_) => None,
        };
        Ok(Certificates {
            dir,
            own,
            custom: RwLock::new(custom),
        })
    }

    /// El propio, si vale para `host`.
    pub(super) fn current(&self, host: &str) -> Option<CertificateInfo> {
        let custom = self.custom.read().unwrap_or_else(|e| e.into_inner());
        let info = custom.as_ref().map(|c| &c.info);
        info.filter(|i| covers(&i.names, host)).cloned()
    }

    /// Pone el que ha dado una autoridad para `domain`, si vale.
    pub(super) fn install(
        &self,
        cert: &str,
        key: &str,
        domain: &str,
    ) -> anyhow::Result<CertificateInfo> {
        let new = Cert::usable(cert, key).context("el certificado recibido no vale")?;
        anyhow::ensure!(
            covers(&new.info.names, domain),
            "el certificado recibido no es para {domain}"
        );
        let info = new.info.clone();
        let set = self.set(Some((cert, key, new)));
        set.context("guardar el certificado")?;
        Ok(info)
    }

    fn set(&self, new: Option<(&str, &str, Cert)>) -> std::io::Result<()> {
        let path = self.dir.join("custom.pem");
        let mut custom = self.custom.write().unwrap_or_else(|e| e.into_inner());
        let Some((cert, key, parsed)) = new else {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            *custom = None;
            return Ok(());
        };
        let tmp = self.dir.join("custom.pem.tmp");
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        writeln!(f, "{}\n{}", cert.trim(), key.trim())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &path)?;
        *custom = Some(parsed);
        Ok(())
    }
}

impl ResolvesServerCert for Certificates {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let custom = self.custom.read().unwrap_or_else(|e| e.into_inner());
        let cert = custom
            .as_ref()
            .filter(|c| {
                hello
                    .server_name()
                    .is_some_and(|h| covers(&c.info.names, h))
            })
            .unwrap_or(&self.own);
        Some(cert.key.clone())
    }
}

#[derive(Serialize, ToSchema)]
struct CertificateView {
    /// El que hace Nidal.
    own: CertificateInfo,
    /// El que se ha puesto, si lo hay: sale al entrar por uno de sus nombres.
    custom: Option<CertificateInfo>,
}

#[derive(Deserialize, ToSchema)]
struct CertificateRequest {
    /// El certificado y los intermedios, en PEM, empezando por el del servidor.
    cert: String,
    /// Su clave privada, en PEM y sin contraseña. No vuelve a salir de Nidal.
    key: String,
}

pub(super) fn store(s: &AppState) -> Result<&Certificates, ApiError> {
    s.certificates
        .as_deref()
        .ok_or_else(|| ApiError::Conflict("este servidor no usa certificados".into()))
}

#[utoipa::path(get, path = "/api/certificate", responses(
    (status = 200, body = CertificateView),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn get_certificate(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<CertificateView>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let c = store(&s)?;
    let custom = c.custom.read().unwrap_or_else(|e| e.into_inner());
    Ok(Json(CertificateView {
        own: c.own.info.clone(),
        custom: custom.as_ref().map(|c| c.info.clone()),
    }))
}

#[utoipa::path(put, path = "/api/certificate", request_body = CertificateRequest, responses(
    (status = 204, description = "Puesto: vale desde la siguiente conexión"),
    (status = 400, description = "El certificado o la clave no valen, no van juntos, no lleva nombres o ha caducado"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
))]
async fn put_certificate(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CertificateRequest>,
) -> Result<StatusCode, ApiError> {
    // Con él se puede escuchar a quien entra: solo un administrador.
    u.require(Priv::UserModify, None)?;
    let store = store(&s)?;
    let cert = Cert::usable(&req.cert, &req.key).map_err(|e| validation("cert", &e.to_string()))?;
    let _turn = acme::turn(&s)?;
    store
        .set(Some((&req.cert, &req.key, cert)))
        .map_err(|e| ApiError::Internal(format!("guardar el certificado: {e}")))?;
    // Si no, la próxima renovación lo cambiaría.
    acme::stop(&s).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/certificate", responses(
    (status = 204, description = "Quitado, con su clave: vuelve a salir siempre el de Nidal"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
))]
async fn delete_certificate(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    let store = store(&s)?;
    let _turn = acme::turn(&s)?;
    store
        .set(None)
        .map_err(|e| ApiError::Internal(format!("quitar el certificado: {e}")))?;
    acme::stop(&s).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;

    use super::*;
    use crate::testutil::TestApp;

    fn make(names: &[&str], days: i64) -> (String, String) {
        let key = rcgen::KeyPair::generate().unwrap();
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let mut p = rcgen::CertificateParams::new(names).unwrap();
        // Quien hace el certificado a mano pone la fecha que quiere.
        let year = if days < 0 { 2020 } else { 2100 };
        p.not_before = rcgen::date_time_ymd(2019, 1, 1);
        p.not_after = rcgen::date_time_ymd(year, 1, 1);
        (p.self_signed(&key).unwrap().pem(), key.serialize_pem())
    }

    #[test]
    fn a_wildcard_covers_one_level() {
        let names = ["nidal.casa.es".to_owned(), "*.lab.es".to_owned()];
        for (host, ok) in [
            ("nidal.casa.es", true),
            ("NIDAL.casa.es.", true),
            ("a.lab.es", true),
            ("lab.es", false),
            ("a.b.lab.es", false),
            ("otro.casa.es", false),
        ] {
            assert_eq!(covers(&names, host), ok, "{host}");
        }
    }

    #[tokio::test]
    async fn a_custom_certificate_is_checked_kept_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let tls = dir.path().join("tls");
        std::fs::create_dir(&tls).unwrap();
        let (cert, key) = make(&["localhost"], 1);
        std::fs::write(tls.join("cert.pem"), cert).unwrap();
        std::fs::write(tls.join("key.pem"), key).unwrap();
        let load =
            || Certificates::load(dir.path(), &tls.join("cert.pem"), &tls.join("key.pem")).unwrap();
        let mut app = TestApp::new().await;
        app.state.certificates = Some(Arc::new(load()));
        app.router = crate::router(app.state.clone());
        let put = async |cert: &str, key: &str| {
            let body = json!({"cert": cert, "key": key});
            app.call("PUT", "/api/certificate", Some(body)).await
        };
        let (cert, key) = make(&["nidal.casa.es", "10.0.0.1"], 1);
        let (_, other) = make(&["x.es"], 1);
        let (old, old_key) = make(&["nidal.casa.es"], -1);
        let (ip, ip_key) = make(&["10.0.0.1"], 1);
        for (c, k, why) in [
            ("nada", &*key, "no es un certificado"),
            (&*cert, "nada", "no es una clave"),
            (&*cert, &*other, "no es la de ese"),
            (&*old, &*old_key, "caducado"),
            (&*ip, &*ip_key, "ningún nombre"),
        ] {
            let (st, v) = put(c, k).await;
            assert_eq!(st, StatusCode::BAD_REQUEST);
            assert!(v.to_string().contains(why), "{why}: {v}");
        }
        assert_eq!(put(&cert, &key).await.0, StatusCode::NO_CONTENT);
        let (_, v) = app.call("GET", "/api/certificate", None).await;
        assert_eq!(v["custom"]["names"], json!(["nidal.casa.es", "10.0.0.1"]));
        assert_eq!(v["own"]["names"], json!(["localhost"]));
        assert!(!v.to_string().contains("PRIVATE"));
        let file = tls.join("custom.pem");
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // Sigue tras reiniciar; estropeado, se entra con el de Nidal.
        assert!(load().custom.read().unwrap().is_some());
        std::fs::write(&file, "roto").unwrap();
        assert!(load().custom.read().unwrap().is_none());

        let (_, t) = app.user_with_token("ana").await;
        let (st, _) = app.call_as(&t, "DELETE", "/api/certificate", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _) = app.call("DELETE", "/api/certificate", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert!(!file.exists());
    }
}
