//! Versión instalada y, si hay, la última publicada en GitHub (para la página "Acerca de").

use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::auth::AuthUser;
use nidal_common::{Proxy, VERSION};

use crate::AppState;
use crate::error::ApiError;
use crate::perm::Priv;

const LATEST_URL: &str = "https://api.github.com/repos/dms2350/Nidal/releases/latest";
pub const RELEASES_URL: &str = "https://github.com/dms2350/Nidal/releases";
/// GitHub permite 60 consultas por hora sin token: una por hora sobra.
const TTL: Duration = Duration::from_secs(3600);
/// Sin Internet se reintenta antes, para no esconder una versión nueva durante una hora.
const TTL_FAILED: Duration = Duration::from_secs(30 * 60);

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_about))
        .routes(routes!(start_upgrade))
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Release {
    pub tag_name: String,
    pub html_url: String,
}

/// Consulta a GitHub con caché. `enabled = false` (`NIDAL_UPDATE_CHECK=false`) no sale a Internet.
#[derive(Default)]
pub struct UpdateCheck {
    pub enabled: bool,
    cache: Mutex<Option<(Instant, Option<Release>)>>,
}

impl UpdateCheck {
    pub fn new(enabled: bool) -> Self {
        UpdateCheck {
            enabled,
            cache: Mutex::default(),
        }
    }

    /// Para los tests: fija la última versión sin red.
    #[cfg(test)]
    pub async fn set_cached(&self, r: Option<Release>) {
        *self.cache.lock().await = Some((Instant::now(), r));
    }

    /// La próxima vez se vuelve a preguntar.
    pub async fn forget(&self) {
        *self.cache.lock().await = None;
    }

    async fn latest(&self) -> Option<Release> {
        // El cerrojo se mantiene durante la consulta: peticiones simultáneas no la repiten.
        let mut cache = self.cache.lock().await;
        if let Some((at, r)) = cache.as_ref() {
            let ttl = if r.is_some() { TTL } else { TTL_FAILED };
            if at.elapsed() < ttl {
                return r.clone();
            }
        }
        if !self.enabled {
            return None;
        }
        let r = match fetch().await {
            Ok(r) => Some(r),
            Err(e) => {
                tracing::info!("no se pudo consultar la última versión: {e:#}");
                None
            }
        };
        *cache = Some((Instant::now(), r.clone()));
        r
    }
}

/// `client`, con el proxy de salida si lo hay.
pub(crate) fn through(
    client: reqwest::ClientBuilder,
    proxy: Option<Proxy>,
) -> reqwest::Result<reqwest::ClientBuilder> {
    let Some(p) = proxy else { return Ok(client) };
    let mut out = reqwest::Proxy::all(&p.address)?;
    if !p.username.is_empty() {
        out = out.basic_auth(&p.username, &p.password);
    }
    Ok(client.proxy(out))
}

async fn fetch() -> anyhow::Result<Release> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent(format!("nidal/{VERSION}"));
    Ok(through(client, nidal_common::proxy())?
        .build()?
        .get(LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

/// `v0.2.10` → `(0, 2, 10)`; `None` si no es una versión `X.Y.Z`.
fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let mut it = s.trim().trim_start_matches('v').split('.');
    let mut n = || it.next()?.parse().ok();
    let v = (n()?, n()?, n()?);
    it.next().is_none().then_some(v)
}

#[derive(Serialize, ToSchema)]
pub struct AboutView {
    pub version: String,
    /// Última versión publicada; `null` sin Internet o con la consulta desactivada.
    pub latest: Option<String>,
    pub update_available: bool,
    /// Página de la última versión (o de todas, si no se pudo consultar).
    pub release_url: String,
}

#[utoipa::path(get, path = "/api/about", responses(
    (status = 200, body = AboutView),
    (status = 401, description = "Sin credenciales"),
))]
async fn get_about(State(s): State<AppState>, _u: AuthUser) -> Json<AboutView> {
    let latest = s.update_check.latest().await;
    let newer = latest.as_ref().is_some_and(|r| {
        matches!((parse_version(&r.tag_name), parse_version(VERSION)), (Some(l), Some(c)) if l > c)
    });
    Json(AboutView {
        version: VERSION.into(),
        latest: latest
            .as_ref()
            .map(|r| r.tag_name.trim_start_matches('v').to_owned()),
        update_available: newer,
        release_url: latest.map_or_else(|| RELEASES_URL.into(), |r| r.html_url),
    })
}

#[derive(Serialize, ToSchema)]
pub struct UpgradeStarted {
    /// Versión que se está instalando.
    pub version: String,
}

#[utoipa::path(post, path = "/api/about/upgrade", responses(
    (status = 202, body = UpgradeStarted, description = "Paquete descargado y comprobado; apt lo instala y reinicia el servidor"),
    (status = 401, description = "Sin credenciales"),
    (status = 409, description = "No hay versión nueva, o no se pudo descargar o lanzar la instalación"),
))]
async fn start_upgrade(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<(StatusCode, Json<UpgradeStarted>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let latest = s.update_check.latest().await.ok_or_else(|| {
        ApiError::Conflict("no se pudo consultar la última versión publicada".into())
    })?;
    let newer = matches!(
        (parse_version(&latest.tag_name), parse_version(VERSION)),
        (Some(l), Some(c)) if l > c
    );
    if !newer {
        return Err(ApiError::Conflict("ya tienes la última versión".into()));
    }
    let version = latest.tag_name.trim_start_matches('v').to_owned();
    s.node
        .start_upgrade(&version)
        .await
        .map_err(|e| ApiError::Conflict(format!("{e:#}")))?;
    Ok((StatusCode::ACCEPTED, Json(UpgradeStarted { version })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(parse_version("v0.2.10"), Some((0, 2, 10)));
        assert_eq!(parse_version("0.2.5"), Some((0, 2, 5)));
        assert!(parse_version("v0.2.10") > parse_version("v0.2.9"));
        assert_eq!(parse_version("v1.0"), None);
        assert_eq!(parse_version("v1.0.0-rc1"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
    }
}
