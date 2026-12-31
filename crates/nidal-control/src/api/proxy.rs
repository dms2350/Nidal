//! Proxy de salida a internet del centro de datos (docs/fase60-plan.md). La contraseña no vuelve a salir.

use axum::Json;
use axum::extract::State;
use nidal_common::{DEFAULT_PROJECT_ID, FieldError, Proxy};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_proxy, put_proxy))
}

#[derive(Serialize, ToSchema)]
struct ProxyView {
    /// `http://servidor:puerto`; vacía, sin proxy.
    address: String,
    username: String,
    has_password: bool,
}

#[derive(Deserialize, ToSchema)]
struct ProxyRequest {
    /// `http://servidor:puerto`; vacía, sin proxy.
    address: String,
    #[serde(default)]
    username: String,
    /// Sin ella sigue la que hay, si la dirección y el usuario son los mismos.
    #[serde(default)]
    password: Option<String>,
}

fn view(p: Option<Proxy>) -> ProxyView {
    ProxyView {
        has_password: p.as_ref().is_some_and(|p| !p.password.is_empty()),
        address: p.as_ref().map(|p| p.address.clone()).unwrap_or_default(),
        username: p.map(|p| p.username).unwrap_or_default(),
    }
}

async fn load(s: &AppState) -> Result<Option<Proxy>, ApiError> {
    let raw: Option<String> = sqlx::query_scalar("SELECT proxy FROM projects WHERE id = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .fetch_one(&s.pool)
        .await?;
    raw.map(|r| serde_json::from_str(&r))
        .transpose()
        .map_err(|e| ApiError::Internal(format!("proxy guardado: {e}")))
}

/// Pone el proxy guardado en este proceso y en cada nodo, que no lo conserva al reiniciarse.
pub async fn give(s: &AppState) -> Result<(), ApiError> {
    let proxy = load(s).await?;
    nidal_common::set_proxy(proxy.clone());
    for (id, node) in s.all_nodes() {
        // Un nodo anterior a la v0.60 rechaza la orden: sin proxy, da igual.
        if let Err(e) = node.set_proxy(proxy.as_ref()).await
            && proxy.is_some()
        {
            tracing::error!(node = %id, "darle el proxy: {e:#}");
        }
    }
    Ok(())
}

fn check(req: ProxyRequest, old: Option<Proxy>) -> Result<Option<Proxy>, ApiError> {
    let address = req.address.trim().trim_end_matches('/').to_owned();
    if address.is_empty() {
        return Ok(None);
    }
    let username = req.username.trim().to_owned();
    // La contraseña guardada no va a otro servidor.
    let kept = old.filter(|o| o.address == address && o.username == username);
    let password = req
        .password
        .filter(|p| !p.is_empty())
        .or(kept.map(|o| o.password))
        .filter(|_| !username.is_empty())
        .unwrap_or_default();
    let mut errs = vec![];
    let mut bad = |field, message: &str| {
        errs.push(FieldError {
            field,
            message: message.into(),
        })
    };
    let ok = address.len() <= 300
        && Url::parse(&address).is_ok_and(|u| {
            u.scheme() == "http"
                && u.host_str().is_some_and(|h| !h.is_empty())
                && u.port() != Some(0)
                && u.username().is_empty()
                && u.password().is_none()
                && u.path() == "/"
                && u.query().is_none()
                && u.fragment().is_none()
        });
    if !ok {
        bad(
            "address",
            "una dirección como http://proxy.lan:3128, sin usuario dentro",
        );
    }
    let text = |s: &str| s.len() <= 200 && !s.chars().any(char::is_control);
    // Los dos puntos separan el usuario de la contraseña.
    if !text(&username) || username.contains(':') {
        bad("username", "hasta 200 caracteres, sin dos puntos");
    }
    if !text(&password) {
        bad("password", "hasta 200 caracteres");
    }
    if !errs.is_empty() {
        return Err(ApiError::Validation(errs));
    }
    Ok(Some(Proxy {
        address,
        username,
        password,
    }))
}

#[utoipa::path(get, path = "/api/proxy", responses(
    (status = 200, body = ProxyView),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn get_proxy(State(s): State<AppState>, u: AuthUser) -> Result<Json<ProxyView>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(view(load(&s).await?)))
}

#[utoipa::path(put, path = "/api/proxy", request_body = ProxyRequest, responses(
    (status = 200, body = ProxyView),
    (status = 400, description = "Algún valor no es válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
))]
async fn put_proxy(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<ProxyRequest>,
) -> Result<Json<ProxyView>, ApiError> {
    u.require(Priv::SysModify, None)?;
    let proxy = check(req, load(&s).await?)?;
    let raw = proxy.as_ref().map(serde_json::to_string).transpose();
    let raw = raw.map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query("UPDATE projects SET proxy = ? WHERE id = ?")
        .bind(raw)
        .bind(DEFAULT_PROJECT_ID.to_string())
        .execute(&s.pool)
        .await?;
    give(&s).await?;
    // Lo que se supo de la última versión, o que no había internet, era por el otro camino.
    s.update_check.forget().await;
    Ok(Json(view(proxy)))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use crate::testutil::TestApp;

    #[tokio::test]
    async fn the_proxy_is_checked_given_to_the_nodes_and_keeps_its_password() {
        let app = TestApp::new().await;
        let (st, v) = app.call("GET", "/api/proxy", None).await;
        let none = json!({"address": "", "username": "", "has_password": false});
        assert_eq!((st, v), (StatusCode::OK, none.clone()));
        for bad in [
            json!({"address": "proxy.lan:3128"}),
            json!({"address": "https://proxy.lan"}),
            json!({"address": "socks5://proxy.lan"}),
            json!({"address": "http://ana:x@proxy.lan:3128"}),
            json!({"address": "http://proxy.lan/ruta"}),
            json!({"address": "http://proxy.lan", "username": "a:b"}),
            json!({"address": "http://proxy.lan", "username": "a", "password": "x\r\ny"}),
        ] {
            let (st, v) = app.call("PUT", "/api/proxy", Some(bad.clone())).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{bad} {v}");
        }
        let put = async |body| app.call("PUT", "/api/proxy", Some(body)).await;
        let full =
            json!({"address": "http://proxy.lan:3128/", "username": "ana", "password": "secreta"});
        let (st, v) = put(full).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert!(!v.to_string().contains("secreta"));
        assert_eq!(v["has_password"], true);
        let given = "set_proxy \"http://proxy.lan:3128\"";
        assert!(app.node.calls.lock().unwrap().iter().any(|c| c == given));
        let saved = async || -> String {
            let sql = "SELECT COALESCE(proxy, '') FROM projects";
            sqlx::query_scalar(sql).fetch_one(&app.pool).await.unwrap()
        };
        // Sin escribirla sigue la que hay; con otro servidor u otro usuario, no.
        let same = json!({"address": "http://proxy.lan:3128", "username": "ana"});
        assert_eq!(put(same.clone()).await.1["has_password"], true);
        assert!(saved().await.contains("secreta"));
        let other = json!({"address": "http://otro.lan:3128", "username": "ana"});
        assert_eq!(put(other).await.1["has_password"], false);
        assert!(!saved().await.contains("secreta"));

        let (_, t) = app.user_with_token("ana").await;
        let (st, _) = app.call_as(&t, "GET", "/api/proxy", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _) = app.call_as(&t, "PUT", "/api/proxy", Some(same)).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, v) = put(json!({"address": " "})).await;
        assert_eq!((st, v), (StatusCode::OK, none));
        assert_eq!(saved().await, "");
    }
}
