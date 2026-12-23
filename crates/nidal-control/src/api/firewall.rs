//! Cortafuegos por VM y del centro de datos: se guarda en la DB y el agente lo aplica
//! en nft. Las reglas del centro de datos van delante de las de cada VM con el cortafuegos activo.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use nidal_common::{DEFAULT_PROJECT_ID, Firewall, NodeApi, VmFirewall, firewall_errors};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::api::history;
use crate::api::instances::{node_id_of, resolve_as};
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_firewall, put_firewall))
        .routes(routes!(get_dc_firewall, put_dc_firewall))
}

fn parse(raw: &str) -> Result<Firewall, ApiError> {
    serde_json::from_str(raw).map_err(|e| ApiError::Internal(format!("cortafuegos guardado: {e}")))
}

/// Aplica en cada nodo el cortafuegos de sus VMs que lo tienen activo. Un nodo que falla no
/// impide aplicarlo en los demás; se devuelve el último error.
pub async fn sync(s: &AppState) -> Result<(), ApiError> {
    sync_nodes(s, s.all_nodes()).await
}

/// Como `sync`, solo en el nodo donde vive la VM `id`: antes de encenderla o reanudarla ahí, que la
/// vuelta periódica puede tardar 30 s.
pub async fn sync_node_of(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    let node = (node_id_of(s, id).await?, s.node_of(id).await?);
    sync_nodes(s, vec![node]).await
}

async fn sync_nodes(s: &AppState, nodes: Vec<(String, Arc<dyn NodeApi>)>) -> Result<(), ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let dc = dc_firewall(s).await?;
    let dc = if dc.enabled { dc.rules } else { vec![] };
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT node_id, id, firewall FROM instances WHERE project_id = ? ORDER BY created_at",
    )
    .bind(project)
    .fetch_all(&s.pool)
    .await?;
    let mut vms = vec![];
    for (node_id, id, raw) in rows {
        let fw = parse(&raw)?;
        if fw.enabled {
            let id = Uuid::parse_str(&id).map_err(|e| ApiError::Internal(e.to_string()))?;
            vms.push((
                node_id,
                VmFirewall {
                    id,
                    rules: dc.iter().cloned().chain(fw.rules).collect(),
                },
            ));
        }
    }
    let mut result = Ok(());
    for (node_id, node) in nodes {
        let mine: Vec<VmFirewall> = vms
            .iter()
            .filter(|(n, _)| *n == node_id)
            .map(|(_, v)| v.clone())
            .collect();
        if let Err(e) = node.apply_firewall(&mine).await {
            result = Err(ApiError::from(e));
        }
    }
    result
}

/// Recorta los campos de texto (vacío = sin valor) y valida.
fn clean(fw: &mut Firewall) -> Result<(), ApiError> {
    for r in &mut fw.rules {
        for field in [&mut r.port, &mut r.source, &mut r.dest] {
            *field = field
                .take()
                .map(|p| p.trim().to_owned())
                .filter(|p| !p.is_empty());
        }
        r.comment = r.comment.trim().to_owned();
    }
    let errs = firewall_errors(fw);
    if !errs.is_empty() {
        return Err(ApiError::Validation(errs));
    }
    Ok(())
}

async fn dc_firewall(s: &AppState) -> Result<Firewall, ApiError> {
    let raw: String = sqlx::query_scalar("SELECT firewall FROM projects WHERE id = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .fetch_one(&s.pool)
        .await?;
    parse(&raw)
}

#[utoipa::path(get, path = "/api/firewall", responses(
    (status = 200, body = Firewall),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn get_dc_firewall(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Firewall>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(dc_firewall(&s).await?))
}

#[utoipa::path(put, path = "/api/firewall", request_body = Firewall, responses(
    (status = 200, body = Firewall, description = "Guardado y aplicado en todos los nodos"),
    (status = 400, description = "Regla no válida"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
))]
async fn put_dc_firewall(
    State(s): State<AppState>,
    u: AuthUser,
    Json(mut fw): Json<Firewall>,
) -> Result<Json<Firewall>, ApiError> {
    u.require(Priv::SysModify, None)?;
    clean(&mut fw)?;
    let raw = serde_json::to_string(&fw).map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query("UPDATE projects SET firewall = ? WHERE id = ?")
        .bind(raw)
        .bind(DEFAULT_PROJECT_ID.to_string())
        .execute(&s.pool)
        .await?;
    sync(&s).await?;
    Ok(Json(fw))
}

#[utoipa::path(get, path = "/api/instances/{id}/firewall",params(("id" = String, Path, description = "UUID o nombre")), responses(
    (status = 200, body = Firewall),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn get_firewall(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<Firewall>, ApiError> {
    let sid = resolve_as(&s, &u, &key, Priv::VmAudit).await?.to_string();
    let raw = sqlx::query_scalar!(
        r#"SELECT firewall AS "f!" FROM instances WHERE id = ?"#,
        sid
    )
    .fetch_one(&s.pool)
    .await?;
    Ok(Json(parse(&raw)?))
}

#[utoipa::path(put, path = "/api/instances/{id}/firewall", params(("id" = String, Path, description = "UUID o nombre")),
    request_body = Firewall, responses(
    (status = 200, body = Firewall, description = "Guardado y aplicado"),
    (status = 400, description = "Regla no válida"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn put_firewall(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(mut fw): Json<Firewall>,
) -> Result<Json<Firewall>, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    clean(&mut fw)?;
    let raw = serde_json::to_string(&fw).map_err(|e| ApiError::Internal(e.to_string()))?;
    let sid = id.to_string();
    sqlx::query!("UPDATE instances SET firewall = ? WHERE id = ?", raw, sid)
        .execute(&s.pool)
        .await?;
    let r = sync_node_of(&s, id).await;
    history::record(&s, id, Some(&u), "firewall", &r).await;
    r?;
    Ok(Json(fw))
}
