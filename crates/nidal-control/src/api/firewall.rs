//! Cortafuegos de entrada por VM: se guarda en la DB y el agente lo aplica en nft.

use axum::Json;
use axum::extract::{Path, State};
use nidal_common::{DEFAULT_PROJECT_ID, Firewall, VmFirewall, firewall_errors};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::api::history;
use crate::api::instances::resolve_as;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_firewall, put_firewall))
}

fn parse(raw: &str) -> Result<Firewall, ApiError> {
    serde_json::from_str(raw).map_err(|e| ApiError::Internal(format!("cortafuegos guardado: {e}")))
}

/// Aplica en el host el cortafuegos de todas las VMs que lo tienen activo.
pub async fn sync(s: &AppState) -> Result<(), ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows = sqlx::query!(
        r#"SELECT id AS "id!", firewall AS "firewall!" FROM instances WHERE project_id = ? ORDER BY created_at"#,
        project
    )
    .fetch_all(&s.pool)
    .await?;
    let mut vms = vec![];
    for r in rows {
        let fw = parse(&r.firewall)?;
        if fw.enabled {
            let id = Uuid::parse_str(&r.id).map_err(|e| ApiError::Internal(e.to_string()))?;
            vms.push(VmFirewall {
                id,
                rules: fw.rules,
            });
        }
    }
    s.node.apply_firewall(&vms).await?;
    Ok(())
}

#[utoipa::path(get, path = "/api/instances/{id}/firewall", params(("id" = String, Path, description = "UUID o nombre")), responses(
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
    for r in &mut fw.rules {
        r.port = r
            .port
            .take()
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty());
        r.source = r
            .source
            .take()
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty());
        r.comment = r.comment.trim().to_owned();
    }
    let errs = firewall_errors(&fw);
    if !errs.is_empty() {
        return Err(ApiError::Validation(errs));
    }
    let raw = serde_json::to_string(&fw).map_err(|e| ApiError::Internal(e.to_string()))?;
    let sid = id.to_string();
    sqlx::query!("UPDATE instances SET firewall = ? WHERE id = ?", raw, sid)
        .execute(&s.pool)
        .await?;
    let r = sync(&s).await;
    history::record(&s, id, Some(&u), "firewall", &r).await;
    r?;
    Ok(Json(fw))
}
