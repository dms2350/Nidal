//! Pasar este equipo a otro Nidal, desde su propia web: deja de tener plano de control y queda como un nodo más.
//!
//! Lo que recibe del otro va en `<datos>/node`, aparte de sus propios certificados: quitando esa carpeta y reiniciando
//! el servicio, el equipo vuelve a ser independiente, con sus usuarios y su configuración de antes.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use data_encoding::BASE64;
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::node::{JoinRequest, JoinResponse};
use super::users::validation;
use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(join_other))
}

/// Ficheros de un equipo unido desde la web: certificado, clave y CA del control.
pub struct NodeFiles {
    pub cert: PathBuf,
    pub key: PathBuf,
    pub control_ca: PathBuf,
}

/// Los de `<data_dir>/node`, si este equipo se unió a otro.
pub fn joined(data_dir: &Path) -> Option<NodeFiles> {
    let dir = data_dir.join("node");
    dir.is_dir().then(|| NodeFiles {
        cert: dir.join("cert.pem"),
        key: dir.join("key.pem"),
        control_ca: dir.join("control-ca.pem"),
    })
}

/// Lo que se copia del otro Nidal, en JSON y base64.
#[derive(Deserialize)]
struct JoinInfo {
    /// Dirección del otro Nidal.
    url: String,
    token: String,
    /// Su CA, en PEM: así no hay que fiarse de quien conteste.
    ca: String,
}

#[derive(Deserialize, ToSchema)]
struct JoinOther {
    /// Lo que da «Unir un nodo» en el otro Nidal.
    info: String,
    /// Nombre que tendrá allí este equipo.
    name: String,
    /// Dirección de este equipo para el otro: `https://IP:8443`.
    url: String,
}

/// Se escribe en una carpeta provisional y se renombra: a medias, el equipo arrancaría sin poder contestar a nadie.
fn write_files(data_dir: &Path, key: &str, res: &JoinResponse) -> std::io::Result<()> {
    let tmp = data_dir.join("node.tmp");
    match std::fs::remove_dir_all(&tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::DirBuilder::new().mode(0o700).create(&tmp)?;
    for (name, text) in [
        ("cert.pem", res.cert.as_str()),
        ("key.pem", key),
        ("control-ca.pem", res.ca.as_str()),
    ] {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(tmp.join(name))?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, data_dir.join("node"))
}

#[utoipa::path(post, path = "/api/join", request_body = JoinOther, responses(
    (status = 204, description = "Unido: en un momento este equipo se reinicia como nodo del otro y esta API deja de responder"),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify, o con un token que caduca"),
    (status = 409, description = "Este equipo tiene VMs o nodos, o el otro Nidal no lo admite o no responde"),
))]
async fn join_other(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<JoinOther>,
) -> Result<StatusCode, ApiError> {
    // Entrega el equipo entero a otro: solo un administrador.
    u.require(Priv::UserModify, None)?;
    u.require_lasting()?;
    let bad_info = || validation("info", "no es lo que da «Unir un nodo» en el otro Nidal");
    let text: String = req.info.split_whitespace().collect();
    let raw = BASE64.decode(text.as_bytes()).map_err(|_| bad_info())?;
    let info: JoinInfo = serde_json::from_slice(&raw).map_err(|_| bad_info())?;
    let ca = reqwest::Certificate::from_pem(info.ca.as_bytes()).map_err(|_| bad_info())?;
    let control = reqwest::Url::parse(&info.url)
        .ok()
        .filter(|u| u.scheme() == "https" && u.host().is_some())
        .ok_or_else(bad_info)?;
    let bad_url = || validation("url", "debe ser como https://192.168.1.20:8443");
    let mine = reqwest::Url::parse(req.url.trim())
        .ok()
        .filter(|u| u.scheme() == "https")
        .ok_or_else(bad_url)?;
    let host = mine
        .host_str()
        .ok_or_else(bad_url)?
        .trim_matches(['[', ']'])
        .to_owned();
    if host == "localhost" || host.starts_with("127.") {
        return Err(validation(
            "url",
            "el otro Nidal no llegaría a esa dirección: pon la IP de este equipo en la red",
        ));
    }
    let data_dir = s
        .data_dir
        .as_deref()
        .ok_or_else(|| ApiError::Conflict("este servidor no se puede unir a otro".into()))?;
    // Sin altas a la vez: una VM creada ahora se quedaría sin nadie que la gestione.
    let _creating = s.locks.lock(uuid::Uuid::nil()).await;
    let busy: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM instances) OR EXISTS (SELECT 1 FROM nodes WHERE url IS NOT NULL)",
    )
    .fetch_one(&s.pool)
    .await?;
    if busy {
        return Err(ApiError::Conflict(
            "este Nidal tiene VMs o nodos: solo se puede unir a otro uno vacío".into(),
        ));
    }

    let internal = |e: String| ApiError::Internal(format!("unirse a otro Nidal: {e}"));
    let key = rcgen::KeyPair::generate().map_err(|e| internal(e.to_string()))?;
    let csr = rcgen::CertificateParams::new(vec![host])
        .map_err(|_| bad_url())?
        .serialize_request(&key)
        .and_then(|c| c.pem())
        .map_err(|e| internal(e.to_string()))?;
    let client = reqwest::Client::builder()
        // Si allí hay un certificado propio y se llega por su nombre, lo avala una autoridad pública y no su CA.
        .tls_certs_merge([ca])
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| internal(e.to_string()))?;
    let url = control
        .join("/api/nodes/join")
        .map_err(|e| internal(e.to_string()))?;
    let res = client
        .post(url)
        .json(&JoinRequest {
            token: info.token,
            name: req.name.trim().to_owned(),
            url: mine.to_string(),
            csr,
        })
        .send()
        .await
        .map_err(|e| {
            tracing::warn!("unirse a otro Nidal: {e:?}");
            ApiError::Conflict(format!(
                "no se pudo hablar con {}: comprueba que este equipo llega a esa dirección y que es la que sale en su certificado",
                info.url
            ))
        })?;
    if res.status() == StatusCode::UNAUTHORIZED {
        return Err(validation(
            "info",
            "el token ya se usó o ha caducado: crea otro en el otro Nidal",
        ));
    }
    if !res.status().is_success() {
        let v: serde_json::Value = res.json().await.unwrap_or_default();
        let why = v["fields"][0]["message"]
            .as_str()
            .or(v["error"].as_str())
            .unwrap_or("sin decir por qué");
        return Err(ApiError::Conflict(format!(
            "el otro Nidal no lo admite: {why}"
        )));
    }
    let res: JoinResponse = res.json().await.map_err(|e| internal(e.to_string()))?;
    write_files(data_dir, &key.serialize_pem(), &res).map_err(|e| internal(e.to_string()))?;
    tracing::warn!("este equipo pasa a ser un nodo de {}", info.url);
    s.restart.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testutil::{TEST_KEY, TestApp};

    #[tokio::test]
    async fn only_an_empty_nidal_with_valid_info_can_join() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = TestApp::new().await;
        app.state.data_dir = Some(dir.path().to_owned());
        app.router = crate::router(app.state.clone());
        let ca = crate::ca::ControlCa::generate().unwrap().pem;
        // Un puerto sin nadie detrás.
        let info = |v: serde_json::Value| BASE64.encode(v.to_string().as_bytes());
        let good = info(json!({"url": "https://127.0.0.1:1", "token": "t", "ca": ca}));
        let join = async |info: &str, url: &str| {
            let body = json!({"info": info, "name": "nodo2", "url": url});
            app.call("POST", "/api/join", Some(body)).await
        };
        let mine = "https://192.168.1.20:8443";
        let http = info(json!({"url": "http://a", "token": "t", "ca": ca}));
        let no_ca = info(json!({"url": "https://a", "token": "t"}));
        for (i, u) in [
            ("no es base64", mine),
            (&*http, mine),
            (&*no_ca, mine),
            (&*good, "http://192.168.1.20"),
            (&*good, "https://localhost:8443"),
        ] {
            let (st, v) = join(i, u).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{i} {u} {v}");
        }
        // Copiado con saltos de línea también vale; aquí no contesta nadie.
        let (st, v) = join(&format!(" {}\n{} ", &good[..20], &good[20..]), mine).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        assert!(
            v["error"].as_str().unwrap().contains("no se pudo hablar"),
            "{v}"
        );
        assert!(joined(dir.path()).is_none());

        let (_, t) = app.user_with_token("ana").await;
        let (st, _) = app
            .call_as(
                &t,
                "POST",
                "/api/join",
                Some(json!({"info": good, "name": "x", "url": mine})),
            )
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let vm = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        app.call("POST", "/api/instances", Some(vm)).await;
        let (_, v) = join(&good, mine).await;
        assert!(v["error"].as_str().unwrap().contains("tiene VMs"), "{v}");
    }
}
