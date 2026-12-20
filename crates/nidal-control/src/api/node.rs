//! Datos de solo lectura del nodo, las redes y los volúmenes (dashboard y páginas de discos y redes).

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use nidal_common::{DEFAULT_PROJECT_ID, HostCounters, HostInfo};
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::instances::parse_cidr;
use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_node))
        .routes(routes!(list_nodes))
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

#[derive(Serialize, ToSchema)]
pub struct NodeEntry {
    pub id: String,
    pub name: String,
    /// URL del agente remoto; `null` en el nodo local.
    pub url: Option<String>,
    /// Número de VMs que viven en el nodo.
    pub instances: i64,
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
        NodeEntry,
        r#"SELECT n.id AS "id!", n.name, n.url,
                  (SELECT COUNT(*) FROM instances i WHERE i.node_id = n.id) AS "instances!: i64"
           FROM nodes n ORDER BY n.id = 'local' DESC, n.name"#
    )
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(rows))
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
            json!([{"id": "local", "name": "local", "url": null, "instances": 1}])
        );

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
