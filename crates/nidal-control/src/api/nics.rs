//! Tarjetas de red adicionales (slots 1 a 7). La principal (slot 0) se crea con la VM.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{
    AddNicRequest, DEFAULT_PROJECT_ID, ExtraNic, ExtraNicView, MAX_EXTRA_NICS, ObservedState,
};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::api::history;
use crate::api::instances::{from_db, pick_ip, random_mac, resolve_as, to_db};
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;
use crate::reconcile;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(add_nic))
        .routes(routes!(remove_nic))
}

/// Tarjetas extra de cada VM (o solo de `only`), con el bridge de su red, por id de VM.
pub(crate) async fn extra_nics(
    s: &AppState,
    only: Option<&str>,
) -> Result<HashMap<String, Vec<(ExtraNicView, String)>>, ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows = sqlx::query!(
        r#"SELECT n.instance_id AS "instance_id!", n.slot AS "slot!: u8", n.mac AS "mac!", n.ip AS "ip?",
                  n.model AS "model!", net.name AS "network!", net.bridge AS "bridge!"
           FROM nics n JOIN networks net ON net.id = n.network_id
           WHERE n.project_id = ? AND n.slot > 0 AND (? IS NULL OR n.instance_id = ?)
           ORDER BY n.instance_id, n.slot"#,
        project,
        only,
        only
    )
    .fetch_all(&s.pool)
    .await?;
    let mut map: HashMap<String, Vec<(ExtraNicView, String)>> = HashMap::new();
    for r in rows {
        let view = ExtraNicView {
            slot: r.slot,
            network: r.network,
            mac: r.mac,
            ip: r.ip,
            model: from_db(&r.model)?,
        };
        map.entry(r.instance_id).or_default().push((view, r.bridge));
    }
    Ok(map)
}

/// Lo que necesita el agente para arrancar la VM.
pub(crate) async fn extra_nic_specs(s: &AppState, id: Uuid) -> Result<Vec<ExtraNic>, ApiError> {
    let sid = id.to_string();
    Ok(extra_nics(s, Some(&sid))
        .await?
        .remove(&sid)
        .unwrap_or_default()
        .into_iter()
        .map(|(v, bridge)| ExtraNic {
            slot: v.slot,
            mac: v.mac,
            bridge,
            model: v.model,
        })
        .collect())
}

/// Los cambios de tarjetas solo con la VM apagada.
// shortcut: sin conexión en caliente (device_add de QMP); añadirla si hace falta sin parar la VM.
async fn ensure_stopped(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    if s.node_of(id).await?.observe(id).await? != ObservedState::Stopped {
        return Err(ApiError::Conflict(
            "apaga la VM para cambiar sus tarjetas de red".into(),
        ));
    }
    Ok(())
}

#[utoipa::path(post, path = "/api/instances/{id}/nics", params(("id" = String, Path, description = "UUID o nombre")),
    request_body = AddNicRequest, responses(
    (status = 201, body = ExtraNicView, description = "Añadida; la VM la verá al encenderla"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la VM o la red"),
    (status = 409, description = "VM encendida, sin hueco (máximo 7 extra) o sin IPs libres en la red"),
))]
async fn add_nic(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<AddNicRequest>,
) -> Result<(StatusCode, Json<ExtraNicView>), ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    let _guard = s.locks.lock(id).await;
    ensure_stopped(&s, id).await?;
    let r = add(&s, id, &req).await;
    history::record(&s, id, Some(&u), "nic_add", &r).await;
    let view = r?;
    // El cortafuegos no cambia: su regla cubre todos los taps de la VM.
    if view.ip.is_some()
        && let Err(e) = reconcile::sync_dhcp(&s).await
    {
        tracing::error!("reservas de DHCP: {e:?}");
    }
    Ok((StatusCode::CREATED, Json(view)))
}

async fn add(s: &AppState, id: Uuid, req: &AddNicRequest) -> Result<ExtraNicView, ApiError> {
    let (sid, project) = (id.to_string(), DEFAULT_PROJECT_ID.to_string());
    let mut tx = s.pool.begin().await?;
    let net = sqlx::query!(
        r#"SELECT id AS "id!", cidr AS "cidr!", gateway AS "gateway!", kind AS "kind!" FROM networks WHERE project_id = ? AND name = ?"#,
        project,
        req.network
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::NotFound(format!("la red {} no existe", req.network)))?;
    let used: Vec<u8> = sqlx::query_scalar!(
        r#"SELECT slot AS "slot!: u8" FROM nics WHERE instance_id = ?"#,
        sid
    )
    .fetch_all(&mut *tx)
    .await?;
    let slot = (1..=MAX_EXTRA_NICS)
        .find(|n| !used.contains(n))
        .ok_or_else(|| {
            ApiError::Conflict(format!(
                "como mucho {MAX_EXTRA_NICS} tarjetas además de la principal"
            ))
        })?;
    let ip = if net.kind == "nat" {
        let taken: Vec<String> =
            sqlx::query_scalar!("SELECT ip FROM nics WHERE network_id = ?", net.id)
                .fetch_all(&mut *tx)
                .await?
                .into_iter()
                .flatten()
                .collect();
        let ip = pick_ip(&net.cidr, &net.gateway, &taken).ok_or_else(|| {
            ApiError::Conflict(format!("no quedan IPs libres en la red {}", req.network))
        })?;
        Some(ip.to_string())
    } else {
        None
    };
    let mut mac = random_mac()?;
    while sqlx::query_scalar!("SELECT 1 AS \"x!: i64\" FROM nics WHERE mac = ?", mac)
        .fetch_optional(&mut *tx)
        .await?
        .is_some()
    {
        mac = random_mac()?;
    }
    let (nic_id, model) = (Uuid::new_v4().to_string(), to_db(&req.model));
    sqlx::query!(
        "INSERT INTO nics (id, project_id, instance_id, network_id, mac, ip, slot, model) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        nic_id, project, sid, net.id, mac, ip, slot, model
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ExtraNicView {
        slot,
        network: req.network.clone(),
        mac,
        ip,
        model: req.model,
    })
}

#[utoipa::path(delete, path = "/api/instances/{id}/nics/{slot}", params(
    ("id" = String, Path, description = "UUID o nombre"),
    ("slot" = u8, Path, description = "1 a 7; la principal (0) no se quita"),
), responses(
    (status = 204, description = "Quitada"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "VM encendida"),
))]
async fn remove_nic(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, slot)): Path<(String, u8)>,
) -> Result<StatusCode, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    if slot == 0 {
        return Err(ApiError::Conflict(
            "la tarjeta principal no se puede quitar".into(),
        ));
    }
    let _guard = s.locks.lock(id).await;
    ensure_stopped(&s, id).await?;
    let sid = id.to_string();
    let r = sqlx::query!(
        "DELETE FROM nics WHERE instance_id = ? AND slot = ?",
        sid,
        slot
    )
    .execute(&s.pool)
    .await
    .map_err(ApiError::from)
    .and_then(|done| {
        if done.rows_affected() == 0 {
            Err(ApiError::NotFound(format!(
                "la VM no tiene la tarjeta {slot}"
            )))
        } else {
            Ok(())
        }
    });
    history::record(&s, id, Some(&u), "nic_remove", &r).await;
    r?;
    if let Err(e) = reconcile::sync_dhcp(&s).await {
        tracing::error!("reservas de DHCP: {e:?}");
    }
    Ok(StatusCode::NO_CONTENT)
}
