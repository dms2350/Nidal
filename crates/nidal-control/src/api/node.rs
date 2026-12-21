//! Datos de solo lectura del nodo, las redes y los volúmenes (dashboard y páginas de discos y redes).

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use nidal_common::{DEFAULT_PROJECT_ID, HostCounters, HostInfo};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::instances::parse_cidr;
use crate::AppState;
use crate::auth::{AuthUser, now, random_hex, sha256_hex};
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_node))
        .routes(routes!(list_nodes))
        .routes(routes!(get_node_by_id))
        .routes(routes!(create_join_token))
        .routes(routes!(join_node))
        .routes(routes!(list_networks))
        .routes(routes!(list_volumes))
}

#[derive(Serialize, ToSchema)]
pub struct NodeView {
    pub info: HostInfo,
    pub counters: HostCounters,
    /// Número de VMs por estado observado.
    pub instances: BTreeMap<String, i64>,
}

#[utoipa::path(get, path = "/api/node", responses(
    (status = 200, body = NodeView),
    (status = 401, description = "Sin credenciales"),
))]
async fn get_node(State(s): State<AppState>, u: AuthUser) -> Result<Json<NodeView>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows = sqlx::query!(
        r#"SELECT observed_state AS "state!", COUNT(*) AS "n!: i64" FROM instances WHERE project_id = ? GROUP BY observed_state"#,
        project
    )
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(NodeView {
        info: s.node.host_info().await?,
        counters: s.node.host_sample().await?,
        instances: rows.into_iter().map(|r| (r.state, r.n)).collect(),
    }))
}

#[utoipa::path(get, path = "/api/nodes/{id}", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = NodeView),
    (status = 404, description = "No existe el nodo"),
    (status = 500, description = "El nodo no responde"),
))]
async fn get_node_by_id(
    State(s): State<AppState>,
    u: AuthUser,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<NodeView>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let node = s.nodes.read().unwrap().get(&id).cloned();
    let node = node.ok_or_else(|| ApiError::NotFound(format!("no existe el nodo {id}")))?;
    // Igual que en /api/node pero solo con las VMs que viven en este nodo.
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT observed_state, COUNT(*) FROM instances WHERE COALESCE(node_id, 'local') = ? GROUP BY observed_state",
    )
    .bind(&id)
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(NodeView {
        info: node.host_info().await?,
        counters: node.host_sample().await?,
        instances: rows.into_iter().collect(),
    }))
}

#[derive(Serialize, ToSchema)]
pub struct NodeEntry {
    pub id: String,
    pub name: String,
    /// URL del agente remoto; `null` en el nodo local.
    pub url: Option<String>,
    /// Número de VMs que viven en el nodo.
    pub instances: i64,
    /// Responde al latido del control (el nodo local, siempre).
    pub online: bool,
    /// Desde cuándo no responde (segundos Unix); `null` si está en línea.
    pub down_since: Option<i64>,
}

struct NodeRow {
    id: String,
    name: String,
    url: Option<String>,
    instances: i64,
}

#[utoipa::path(get, path = "/api/nodes", responses(
    (status = 200, body = Vec<NodeEntry>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_nodes(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<NodeEntry>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let rows = sqlx::query_as!(
        NodeRow,
        r#"SELECT n.id AS "id!", n.name, n.url,
                  (SELECT COUNT(*) FROM instances i WHERE i.node_id = n.id) AS "instances!: i64"
           FROM nodes n ORDER BY n.id = 'local' DESC, n.name"#
    )
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| {
                let down_since = s.down.since(&r.id);
                NodeEntry {
                    online: down_since.is_none(),
                    down_since,
                    id: r.id,
                    name: r.name,
                    url: r.url,
                    instances: r.instances,
                }
            })
            .collect(),
    ))
}

/// Validez de un token para unir un nodo.
const JOIN_TOKEN_TTL_SECS: i64 = 3600;

#[derive(Serialize, ToSchema)]
pub struct JoinToken {
    /// Se muestra una sola vez; sirve para un único `nidal node join`.
    pub token: String,
    /// Segundos Unix.
    pub expires_at: i64,
}

#[utoipa::path(post, path = "/api/nodes/tokens", responses(
    (status = 201, body = JoinToken),
    (status = 403, description = "Falta Sys.Modify"),
))]
async fn create_join_token(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<(axum::http::StatusCode, Json<JoinToken>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let token = format!("nidaljoin_{}", random_hex(32)?);
    let expires_at = now() + JOIN_TOKEN_TTL_SECS;
    sqlx::query("DELETE FROM node_tokens WHERE expires_at <= ?")
        .bind(now())
        .execute(&s.pool)
        .await?;
    sqlx::query("INSERT INTO node_tokens (token_hash, expires_at) VALUES (?, ?)")
        .bind(sha256_hex(&token))
        .bind(expires_at)
        .execute(&s.pool)
        .await?;
    Ok((
        axum::http::StatusCode::CREATED,
        Json(JoinToken { token, expires_at }),
    ))
}

#[derive(Deserialize, ToSchema)]
pub struct JoinRequest {
    pub token: String,
    /// Nombre del nodo (como un hostname).
    pub name: String,
    /// URL HTTPS de su agente (`nidal-server --agent-only`).
    pub url: String,
    /// CSR PEM con la clave del agente y sus SAN.
    pub csr: String,
}

#[derive(Serialize, ToSchema)]
pub struct JoinResponse {
    pub id: String,
    /// Certificado del agente firmado por la CA del control.
    pub cert: String,
    /// CA del control: `--client-ca` del agente.
    pub ca: String,
}

/// Une un nodo. Sin sesión: lo autoriza el token, que se consume aunque luego falle algo
/// del nodo (nombre repetido), para que no se pueda probar con él una y otra vez.
#[utoipa::path(post, path = "/api/nodes/join", request_body = JoinRequest, responses(
    (status = 201, body = JoinResponse),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Token no válido, caducado o ya usado"),
    (status = 409, description = "Ya hay un nodo con ese nombre o el control no tiene CA"),
))]
async fn join_node(
    State(s): State<AppState>,
    Json(req): Json<JoinRequest>,
) -> Result<(axum::http::StatusCode, Json<JoinResponse>), ApiError> {
    let used = sqlx::query("DELETE FROM node_tokens WHERE token_hash = ? AND expires_at > ?")
        .bind(sha256_hex(&req.token))
        .bind(now())
        .execute(&s.pool)
        .await?
        .rows_affected();
    if used != 1 {
        return Err(ApiError::Unauthorized);
    }
    let mut errors = vec![];
    if !nidal_common::is_hostname(&req.name) {
        errors.push(nidal_common::FieldError {
            field: "name",
            message: "debe ser un hostname: minúsculas, dígitos y guiones".into(),
        });
    }
    let url_ok = reqwest::Url::parse(&req.url)
        .is_ok_and(|u| u.scheme() == "https" && u.host().is_some() && u.path() == "/");
    if !url_ok {
        errors.push(nidal_common::FieldError {
            field: "url",
            message: "debe ser https://host:puerto".into(),
        });
    }
    if !errors.is_empty() {
        return Err(ApiError::Validation(errors));
    }
    let ca = s.ca.as_ref().ok_or_else(|| {
        ApiError::Conflict("el control no tiene CA (falta tls/ca-key.pem)".into())
    })?;
    let cert = ca.sign_node(&req.name, &req.csr).map_err(|e| {
        ApiError::Validation(vec![nidal_common::FieldError {
            field: "csr",
            message: format!("{e:#}"),
        }])
    })?;
    let id = uuid::Uuid::new_v4().to_string();
    let inserted = sqlx::query(
        "INSERT INTO nodes (id, name, url, cert_fingerprint, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&req.name)
    .bind(req.url.trim_end_matches('/'))
    .bind(&cert.fingerprint)
    .bind(now())
    .execute(&s.pool)
    .await;
    match inserted {
        Err(e)
            if e.as_database_error()
                .is_some_and(|d| d.is_unique_violation()) =>
        {
            return Err(ApiError::Conflict(format!("ya hay un nodo {}", req.name)));
        }
        r => r?,
    };
    s.load_remote_nodes().await?;
    Ok((
        axum::http::StatusCode::CREATED,
        Json(JoinResponse {
            id,
            cert: cert.pem,
            ca: ca.pem.clone(),
        }),
    ))
}

#[derive(Serialize, ToSchema)]
pub struct Lease {
    /// `null` en una red puente: la IP la da el DHCP de la red física.
    ip: Option<String>,
    instance: String,
}

#[derive(Serialize, ToSchema)]
pub struct NetworkView {
    name: String,
    bridge: String,
    /// `nat` (interna, con IPAM, NAT y DHCP de Nidal) o `bridge` (puente a la red física).
    kind: String,
    /// En una red puente: si el bridge existe ahora en el host.
    available: bool,
    cidr: String,
    gateway: String,
    /// DNS que reciben las VMs.
    dns: Vec<String>,
    used: u32,
    /// IPs asignables que quedan (sin el gateway ni el broadcast).
    free: u32,
    leases: Vec<Lease>,
}

#[utoipa::path(get, path = "/api/networks", responses(
    (status = 200, body = Vec<NetworkView>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_networks(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<NetworkView>>, ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let nets = sqlx::query!(
        r#"SELECT id AS "id!", name AS "name!", bridge AS "bridge!", cidr AS "cidr!", gateway AS "gateway!", kind AS "kind!"
           FROM networks WHERE project_id = ? ORDER BY name"#,
        project
    )
    .fetch_all(&s.pool)
    .await?;
    let mut out = vec![];
    for n in nets {
        let leases = sqlx::query!(
            r#"SELECT nics.ip AS "ip?", i.name AS "instance!", i.id AS "vm!" FROM nics JOIN instances i ON i.id = nics.instance_id
               WHERE nics.network_id = ? ORDER BY nics.ip, i.name"#,
            n.id
        )
        .fetch_all(&s.pool)
        .await?;
        let hosts = parse_cidr(&n.cidr).map_or(0, |(_, p)| (1u32 << (32 - u32::from(p))) - 2);
        let used = leases.len() as u32;
        let available = n.kind == "nat" || s.node.bridge_exists(&n.bridge).await.unwrap_or(false);
        out.push(NetworkView {
            name: n.name,
            bridge: n.bridge,
            kind: n.kind,
            available,
            cidr: n.cidr,
            gateway: n.gateway,
            dns: s.vm_dns.clone(),
            used,
            // el gateway ocupa una de las IPs de host
            free: hosts.saturating_sub(1).saturating_sub(used),
            // Sin Sys.Audit, solo las IPs de las VMs que puede ver (los contadores son de toda la red).
            leases: leases
                .into_iter()
                .filter(|l| u.can(Priv::SysAudit, None) || u.can(Priv::VmAudit, Some(&l.vm)))
                .map(|l| Lease {
                    ip: l.ip,
                    instance: l.instance,
                })
                .collect(),
        });
    }
    Ok(Json(out))
}

#[derive(Serialize, ToSchema)]
pub struct VolumeView {
    id: String,
    instance: Option<String>,
    /// Relativa al directorio de datos.
    path: String,
    size_bytes: i64,
    base_image: Option<String>,
}

#[utoipa::path(get, path = "/api/volumes", responses(
    (status = 200, body = Vec<VolumeView>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_volumes(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<VolumeView>>, ApiError> {
    u.require(Priv::DatastoreAudit, None)?;
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows = sqlx::query_as!(
        VolumeView,
        r#"SELECT v.id AS "id!", i.name AS "instance?", v.path AS "path!", v.size_bytes AS "size_bytes!",
                  img.name AS "base_image?"
           FROM volumes v
           LEFT JOIN instances i ON i.id = v.instance_id
           LEFT JOIN images img ON img.id = v.backing_image_id
           WHERE v.project_id = ? ORDER BY i.name, v.path"#,
        project
    )
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(rows))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use crate::testutil::{TEST_KEY, TestApp};

    #[tokio::test]
    async fn join_token_works_once_and_expires() {
        let mut app = TestApp::new().await;
        app.state.ca = Some(std::sync::Arc::new(
            crate::ca::ControlCa::generate().unwrap(),
        ));
        app.router = crate::router(app.state.clone());
        let key = rcgen::KeyPair::generate().unwrap();
        let csr = rcgen::CertificateParams::new(vec!["nodo2.lan".to_owned()])
            .unwrap()
            .serialize_request(&key)
            .unwrap()
            .pem()
            .unwrap();
        let join = |token: &str, name: &str| json!({"token": token, "name": name, "url": "https://nodo2.lan:8007", "csr": csr});

        let (st, v) = app.call("POST", "/api/nodes/tokens", None).await;
        assert_eq!(st, StatusCode::CREATED);
        let token = v["token"].as_str().unwrap().to_owned();

        let (st, _, v) = app
            .raw("POST", "/api/nodes/join", None, Some(join(&token, "nodo2")))
            .await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        assert!(v["cert"].as_str().unwrap().contains("BEGIN CERTIFICATE"));
        assert_eq!(v["ca"], app.state.ca.as_ref().unwrap().pem.as_str());
        let (_, nodes) = app.call("GET", "/api/nodes", None).await;
        assert_eq!(nodes[1]["url"], "https://nodo2.lan:8007");
        let id = v["id"].as_str().unwrap();
        assert!(app.state.nodes.read().unwrap().contains_key(id));

        // Repetido.
        let (st, _, _) = app
            .raw("POST", "/api/nodes/join", None, Some(join(&token, "nodo3")))
            .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        // Caducado.
        let (_, v) = app.call("POST", "/api/nodes/tokens", None).await;
        let old = v["token"].as_str().unwrap().to_owned();
        sqlx::query("UPDATE node_tokens SET expires_at = 0")
            .execute(&app.pool)
            .await
            .unwrap();
        let (st, _, _) = app
            .raw("POST", "/api/nodes/join", None, Some(join(&old, "nodo3")))
            .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        // Nombre repetido con un token bueno: 409.
        let (_, v) = app.call("POST", "/api/nodes/tokens", None).await;
        let t = v["token"].as_str().unwrap().to_owned();
        let (st, _, _) = app
            .raw("POST", "/api/nodes/join", None, Some(join(&t, "nodo2")))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Sin Sys.Modify no se crean tokens.
        let (_, other) = app.user_with_token("ana").await;
        let (st, _) = app.call_as(&other, "POST", "/api/nodes/tokens", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
    #[tokio::test]
    async fn node_networks_and_volumes_report_db_and_node_data() {
        let app = TestApp::new().await;
        let body = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        app.call("POST", "/api/instances", Some(body)).await;

        let (st, v) = app.call("GET", "/api/node", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["info"]["hostname"], "fake");
        assert_eq!(v["counters"]["mem_total"], 8u64 << 30);
        assert_eq!(v["instances"]["running"], 1);

        let (st, v) = app.call("GET", "/api/nodes", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            v,
            json!([{"id": "local", "name": "local", "url": null, "instances": 1, "online": true, "down_since": null}])
        );

        let (st, v) = app.call("GET", "/api/nodes/local", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["info"]["hostname"], "fake");
        assert_eq!(v["instances"], json!({"running": 1}));
        let (st, _) = app.call("GET", "/api/nodes/otro", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        let (st, v) = app.call("GET", "/api/networks", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v[0]["name"], "default");
        assert_eq!(
            (v[0]["used"].as_u64(), v[0]["free"].as_u64()),
            (Some(1), Some(252))
        );
        assert_eq!(v[0]["dns"], json!(["1.1.1.1"]));
        assert_eq!(v[0]["leases"][0]["ip"], "10.77.0.2");
        assert_eq!(v[0]["leases"][0]["instance"], "web");

        let (st, v) = app.call("GET", "/api/volumes", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v[0]["instance"], "web");
        assert_eq!(v[0]["base_image"], "debian-13");
        assert!(v[0]["path"].as_str().unwrap().ends_with("/disk0.qcow2"));
        assert_eq!(v[0]["size_bytes"], 10i64 << 30);
    }
}
