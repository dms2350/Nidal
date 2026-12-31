//! La red y el cortafuegos del propio equipo, y los cambios a prueba (docs/fase64-plan.md).

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use nidal_common::{
    HostFirewall, HostNetwork, LogEntry, NetIface, NetPreview, Trial, TrialOp, TrialStatus,
    net_contains, parse_net,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::instances::node_url_ip;
use super::node::find_node;
use super::users::validation;
use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_host_network, put_host_network))
        .routes(routes!(preview_host_network))
        .routes(routes!(get_host_firewall, put_host_firewall))
        .routes(routes!(get_access_log))
        .routes(routes!(get_trial))
        .routes(routes!(confirm_trial))
        .routes(routes!(undo_trial))
        .routes(routes!(confirm_with_token))
}

fn conflict(e: anyhow::Error) -> ApiError {
    ApiError::Conflict(format!("{e:#}"))
}

#[derive(Deserialize, ToSchema)]
struct SetHostNetwork {
    /// Todas las interfaces, como tienen que quedar.
    ifaces: Vec<NetIface>,
}

/// La red de un equipo: lo escrito y cómo está ahora.
#[utoipa::path(get, path = "/api/nodes/{id}/host-network", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = HostNetwork),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo, y el motivo"),
))]
async fn get_host_network(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<HostNetwork>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let net = find_node(&s, &id)?.host_network().await;
    net.map(Json).map_err(conflict)
}

/// Qué ficheros cambiarían, sin tocar nada.
#[utoipa::path(post, path = "/api/nodes/{id}/host-network/preview", params(("id" = String, Path, description = "Id del nodo")), request_body = SetHostNetwork, responses(
    (status = 200, body = NetPreview),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo, y el motivo"),
))]
async fn preview_host_network(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<SetHostNetwork>,
) -> Result<Json<NetPreview>, ApiError> {
    u.require(Priv::SysModify, None)?;
    let node = find_node(&s, &id)?;
    keeps_url(&s, &id, &req.ifaces).await?;
    node.preview_network(&req.ifaces)
        .await
        .map(Json)
        .map_err(conflict)
}

/// Cambia la red de un equipo, a prueba: si no se confirma en un minuto, vuelve sola a lo de antes.
#[utoipa::path(put, path = "/api/nodes/{id}/host-network", params(("id" = String, Path, description = "Id del nodo")), request_body = SetHostNetwork, responses(
    (status = 202, body = Trial, description = "Se aplica un segundo después de contestar"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo, y el motivo"),
))]
async fn put_host_network(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<SetHostNetwork>,
) -> Result<(StatusCode, Json<Trial>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let node = find_node(&s, &id)?;
    keeps_url(&s, &id, &req.ifaces).await?;
    let trial = node.apply_network(&req.ifaces).await.map_err(conflict)?;
    tracing::warn!(node = %id, "el usuario {} cambió la red del equipo; falta confirmarlo", u.user_id);
    Ok((StatusCode::ACCEPTED, Json(trial)))
}

/// 409 si un nodo unido por su IP dejaría de tenerla: el centro de datos no lo encontraría, ni para confirmar.
async fn keeps_url(s: &AppState, id: &str, new: &[NetIface]) -> Result<(), ApiError> {
    if id == "local" {
        return Ok(());
    }
    let Some(ip) = node_url_ip(s, id).await? else {
        return Ok(());
    };
    let now = find_node(s, id)?.host_network().await.map_err(conflict)?;
    if keeps(&now, new, ip) {
        return Ok(());
    }
    Err(ApiError::Conflict(format!(
        "el centro de datos llega a este nodo por {ip}: si la pierde, dejaría de encontrarlo"
    )))
}

fn keeps(now: &HostNetwork, new: &[NetIface], ip: IpAddr) -> bool {
    let has = |list: &[String]| {
        list.iter()
            .any(|a| parse_net(a).is_some_and(|(a, _)| a == ip))
    };
    let holder = now.live.iter().find(|l| has(&l.addresses));
    let dhcp = |all: &[NetIface], name: &str| all.iter().any(|i| i.name == name && i.dhcp);
    let same_lease = |name: &str| dhcp(&now.ifaces, name) && dhcp(new, name);
    new.iter().any(|i| has(&i.addresses)) || holder.is_some_and(|l| same_lease(&l.name))
}

#[derive(Serialize, ToSchema)]
struct HostFirewallView {
    #[serde(flatten)]
    config: HostFirewall,
    /// Desde dónde se está entrando ahora a la web; `null` si no se sabe.
    you: Option<String>,
}

/// Quién puede entrar en un equipo.
#[utoipa::path(get, path = "/api/nodes/{id}/host-firewall", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = HostFirewallView),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo, y el motivo"),
))]
async fn get_host_firewall(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    peer: Peer,
) -> Result<Json<HostFirewallView>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let config = find_node(&s, &id)?
        .host_firewall()
        .await
        .map_err(conflict)?;
    let you = peer.map(|p| p.0.0.ip().to_canonical().to_string());
    Ok(Json(HostFirewallView { config, you }))
}

#[derive(Deserialize, ToSchema)]
struct SetHostFirewall {
    #[serde(flatten)]
    config: HostFirewall,
    /// Seguir aunque la dirección desde la que se pide se quede fuera de la web: no se podrá confirmar desde ella.
    #[serde(default)]
    lock_me_out: bool,
}

/// Cambia quién puede entrar en un equipo, a prueba: si no se confirma en un minuto, vuelve a lo de antes.
#[utoipa::path(put, path = "/api/nodes/{id}/host-firewall", params(("id" = String, Path, description = "Id del nodo")), request_body = SetHostFirewall, responses(
    (status = 202, body = Trial, description = "Se aplica un segundo después de contestar"),
    (status = 400, description = "Una dirección no vale"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo, y el motivo"),
))]
async fn put_host_firewall(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    peer: Peer,
    Json(req): Json<SetHostFirewall>,
) -> Result<(StatusCode, Json<Trial>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let node = find_node(&s, &id)?;
    let c = &req.config;
    for (field, list) in [("web", &c.web), ("ssh", &c.ssh), ("nodes", &c.nodes)] {
        if let Some(bad) = list.iter().find(|a| parse_net(a).is_none()) {
            return Err(validation(
                field,
                &format!("{bad} no es una dirección ni una red"),
            ));
        }
    }
    let nets = |list: &[String]| list.iter().filter_map(|a| parse_net(a)).collect::<Vec<_>>();
    if id == "local"
        && c.enabled
        && !c.web.is_empty()
        && !req.lock_me_out
        && let Some(Extension(ConnectInfo(peer))) = peer
        && !peer.ip().to_canonical().is_loopback()
        && !nets(&c.web).iter().any(|n| net_contains(*n, peer.ip()))
    {
        return Err(validation(
            "web",
            &format!(
                "estás entrando desde {}, que se quedaría fuera: añádela",
                peer.ip().to_canonical()
            ),
        ));
    }
    let trial = node.apply_host_firewall(c).await.map_err(conflict)?;
    tracing::warn!(node = %id, "el usuario {} cambió el cortafuegos del equipo; falta confirmarlo", u.user_id);
    Ok((StatusCode::ACCEPTED, Json(trial)))
}

/// Las últimas 200 conexiones que rechazó el cortafuegos del equipo.
#[utoipa::path(get, path = "/api/nodes/{id}/host-firewall/log", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = Vec<LogEntry>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo, y el motivo"),
))]
async fn get_access_log(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Vec<LogEntry>>, ApiError> {
    // Como el resto del registro.
    u.require(Priv::SysModify, None)?;
    find_node(&s, &id)?
        .access_log()
        .await
        .map(Json)
        .map_err(conflict)
}

/// El cambio a prueba de un equipo, o el último si se deshizo solo; `null`, ninguno.
#[utoipa::path(get, path = "/api/nodes/{id}/trial", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = Option<TrialStatus>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo, y el motivo"),
))]
async fn get_trial(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Option<TrialStatus>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    find_node(&s, &id)?
        .trial_status()
        .await
        .map(Json)
        .map_err(conflict)
}

/// Da por bueno el cambio a prueba.
#[utoipa::path(post, path = "/api/nodes/{id}/trial/confirm", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 204, description = "Confirmado"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo, y el motivo"),
))]
async fn confirm_trial(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    find_node(&s, &id)?
        .trial(&TrialOp::Confirm(None))
        .await
        .map_err(conflict)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deshace el cambio a prueba sin esperar.
#[utoipa::path(post, path = "/api/nodes/{id}/trial/undo", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 204, description = "Se está deshaciendo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo, y el motivo"),
))]
async fn undo_trial(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    find_node(&s, &id)?
        .trial(&TrialOp::Undo)
        .await
        .map_err(conflict)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
struct TrialToken {
    token: String,
}

/// Confirma el cambio a prueba de este equipo con su clave, sin sesión: en la dirección nueva no la hay. La clave es de
/// un solo uso y no sirve para nada más.
#[utoipa::path(post, path = "/api/trial/confirm", request_body = TrialToken, responses(
    (status = 204, description = "Confirmado"),
    (status = 409, description = "No es la clave, o el cambio ya se deshizo"),
))]
async fn confirm_with_token(
    State(s): State<AppState>,
    Json(req): Json<TrialToken>,
) -> Result<StatusCode, ApiError> {
    let op = TrialOp::Confirm(Some(req.token));
    find_node(&s, "local")?.trial(&op).await.map_err(conflict)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use nidal_common::NodeApi;
    use serde_json::json;

    use super::*;
    use crate::testutil::{FakeNode, TestApp};

    #[tokio::test]
    async fn a_change_is_confirmed_with_its_key_and_only_admins_make_one() {
        let app = TestApp::new().await;
        let br0 = json!({"name": "br0", "kind": "bridge", "addresses": ["192.168.1.20/24"]});
        let body = json!({"ifaces": [br0]});
        let (st, v) = app
            .call("PUT", "/api/nodes/local/host-network", Some(body.clone()))
            .await;
        assert_eq!(
            (st, &v["seconds"]),
            (StatusCode::ACCEPTED, &json!(60)),
            "{v}"
        );
        let none = json!({"ifaces": []});
        let (st, v) = app
            .call("POST", "/api/nodes/local/host-network/preview", Some(none))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v.to_string().contains("sin ninguna dirección"));

        // Sin sesión, solo con la clave.
        let confirm = async |token: &str| {
            let body = Some(json!({"token": token}));
            app.raw("POST", "/api/trial/confirm", None, body).await.0
        };
        assert_eq!(confirm("otra").await, StatusCode::CONFLICT);
        assert_eq!(confirm("clave").await, StatusCode::NO_CONTENT);
        let (_, other) = app.user_with_token("ana").await;
        for (m, path) in [
            ("GET", "host-network"),
            ("PUT", "host-network"),
            ("POST", "host-network/preview"),
            ("GET", "host-firewall"),
            ("PUT", "host-firewall"),
            ("GET", "host-firewall/log"),
            ("GET", "trial"),
            ("POST", "trial/confirm"),
            ("POST", "trial/undo"),
        ] {
            let uri = format!("/api/nodes/local/{path}");
            let body = match (m, path) {
                (_, "host-firewall") if m == "PUT" => Some(json!({"enabled": false})),
                (_, p) if m != "GET" && p.starts_with("host-network") => Some(body.clone()),
                _ => None,
            };
            let (st, _, _) = app.raw(m, &uri, None, body.clone()).await;
            assert_eq!(st, StatusCode::UNAUTHORIZED, "{m} {path}");
            let (st, _) = app.call_as(&other, m, &uri, body).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{m} {path}");
        }
    }

    #[tokio::test]
    async fn a_node_keeps_the_address_it_is_reached_by() {
        let app = TestApp::new().await;
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), Arc::new(FakeNode::default()));
        sqlx::query("INSERT INTO nodes (id, name, url, created_at) VALUES ('n2', 'n2', 'https://192.168.1.10:8443', 0)")
            .execute(&app.pool)
            .await
            .unwrap();
        let put = async |ip: &str| {
            let body = json!({"ifaces": [{"name": "br0", "kind": "bridge", "addresses": [ip]}]});
            app.call("PUT", "/api/nodes/n2/host-network", Some(body))
                .await
                .0
        };
        assert_eq!(put("192.168.1.20/24").await, StatusCode::CONFLICT);
        assert_eq!(put("192.168.1.10/23").await, StatusCode::ACCEPTED);

        // Por DHCP vale si lo sigue pidiendo la misma interfaz.
        let mut now = app.node.host_network().await.unwrap();
        now.ifaces[0].dhcp = true;
        let ip = "192.168.1.10".parse().unwrap();
        let on = |name: &str| {
            [NetIface {
                name: name.into(),
                dhcp: true,
                ..Default::default()
            }]
        };
        assert!(keeps(&now, &on("br0"), ip) && !keeps(&now, &on("br1"), ip));
    }

    #[tokio::test]
    async fn nobody_closes_the_door_on_themselves_by_mistake() {
        use axum::http::Request;
        use tower::ServiceExt;
        let app = TestApp::new().await;
        let put = async |body: serde_json::Value| {
            let req = Request::builder()
                .method("PUT")
                .uri("/api/nodes/local/host-firewall")
                .header(
                    "authorization",
                    format!("Bearer {}", crate::testutil::TEST_TOKEN),
                )
                .header("content-type", "application/json")
                .extension(ConnectInfo(SocketAddr::from(([192, 168, 1, 7], 5000))))
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            app.router.clone().oneshot(req).await.unwrap().status()
        };
        let web = |list: &[&str]| json!({"enabled": true, "web": list, "ssh": ["10.0.0.0/8"]});
        assert_eq!(put(web(&["10.0.0.0/8"])).await, StatusCode::BAD_REQUEST);
        assert_eq!(put(web(&["nada"])).await, StatusCode::BAD_REQUEST);
        assert_eq!(put(web(&["192.168.1.0/24"])).await, StatusCode::ACCEPTED);
        assert_eq!(
            put(web(&[])).await,
            StatusCode::ACCEPTED,
            "vacía, cualquiera"
        );
        let mut sure = web(&["10.0.0.0/8"]);
        sure["lock_me_out"] = json!(true);
        assert_eq!(put(sure).await, StatusCode::ACCEPTED);
    }
}
