//! Cuota del centro de datos: tope de vCPU, RAM y disco asignados entre todas las VMs. Solo se
//! frena lo que crece; bajar recursos o borrar siempre se puede.

use axum::Json;
use axum::extract::State;
use nidal_common::{DEFAULT_PROJECT_ID, FieldError};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_quota, put_quota))
}

/// Límites del centro de datos. Sin valor = sin límite.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Quota {
    #[serde(default)]
    pub vcpus: Option<u64>,
    #[serde(default)]
    pub memory_mb: Option<u64>,
    #[serde(default)]
    pub disk_gb: Option<u64>,
}

/// Recursos asignados: suma de todas las VMs, encendidas o no, y de todos sus discos.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Usage {
    pub vcpus: u64,
    pub memory_mb: u64,
    pub disk_gb: u64,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct QuotaView {
    pub quota: Quota,
    pub used: Usage,
}

async fn quota(s: &AppState) -> Result<Quota, ApiError> {
    let raw: String = sqlx::query_scalar("SELECT quota FROM projects WHERE id = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .fetch_one(&s.pool)
        .await?;
    serde_json::from_str(&raw).map_err(|e| ApiError::Internal(format!("cuota guardada: {e}")))
}

async fn usage(s: &AppState) -> Result<Usage, ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let (vcpus, memory_mb): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(vcpus), 0), COALESCE(SUM(memory_mb), 0) FROM instances WHERE project_id = ?",
    )
    .bind(&project)
    .fetch_one(&s.pool)
    .await?;
    let bytes: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(size_bytes), 0) FROM volumes WHERE project_id = ? AND instance_id IS NOT NULL",
    )
    .bind(&project)
    .fetch_one(&s.pool)
    .await?;
    let n = |v: i64| u64::try_from(v).unwrap_or(0);
    Ok(Usage {
        vcpus: n(vcpus),
        memory_mb: n(memory_mb),
        disk_gb: n(bytes) >> 30,
    })
}

/// Qué recurso pasaría la cuota si se añade `add` a lo usado; solo cuenta lo que crece.
fn exceeded(q: Quota, used: Usage, add: Usage) -> Option<String> {
    let plain: fn(u64) -> String = |n| n.to_string();
    let disk: fn(u64) -> String = |n| format!("{n} GB");
    [
        ("vCPU", q.vcpus, used.vcpus, add.vcpus, plain),
        (
            "RAM",
            q.memory_mb,
            used.memory_mb,
            add.memory_mb,
            nidal_common::gb,
        ),
        (
            "espacio en disco",
            q.disk_gb,
            used.disk_gb,
            add.disk_gb,
            disk,
        ),
    ]
    .into_iter()
    .find_map(
        |(what, max, used, add, show): (_, _, _, _, fn(u64) -> String)| {
            let max = max?;
            (add > 0 && used + add > max).then(|| {
            format!(
                "se pasaría la cuota de {what} del centro de datos: en uso {} de {}, pides {} más",
                show(used),
                show(max),
                show(add)
            )
        })
        },
    )
}

/// 409 si sumar `add` a lo asignado pasa la cuota.
// shortcut: dos altas a la vez pueden pasar las dos la comprobación; si molesta, un candado
// global alrededor de comprobar y guardar.
pub async fn check(s: &AppState, add: Usage) -> Result<(), ApiError> {
    if add == Usage::default() {
        return Ok(());
    }
    match exceeded(quota(s).await?, usage(s).await?, add) {
        Some(msg) => Err(ApiError::Conflict(msg)),
        None => Ok(()),
    }
}

#[utoipa::path(get, path = "/api/quota", responses(
    (status = 200, body = QuotaView),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn get_quota(State(s): State<AppState>, u: AuthUser) -> Result<Json<QuotaView>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(QuotaView {
        quota: quota(&s).await?,
        used: usage(&s).await?,
    }))
}

#[utoipa::path(put, path = "/api/quota", request_body = Quota, responses(
    (status = 200, body = QuotaView, description = "Guardada; vale para lo que se pida desde ahora"),
    (status = 400, description = "Un límite es 0"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
))]
async fn put_quota(
    State(s): State<AppState>,
    u: AuthUser,
    Json(q): Json<Quota>,
) -> Result<Json<QuotaView>, ApiError> {
    u.require(Priv::SysModify, None)?;
    let errs: Vec<FieldError> = [
        ("vcpus", q.vcpus),
        ("memory_mb", q.memory_mb),
        ("disk_gb", q.disk_gb),
    ]
    .into_iter()
    .filter(|(_, v)| *v == Some(0))
    .map(|(field, _)| FieldError {
        field,
        message: "debe ser al menos 1 (vacío = sin límite)".into(),
    })
    .collect();
    if !errs.is_empty() {
        return Err(ApiError::Validation(errs));
    }
    let raw = serde_json::to_string(&q).map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query("UPDATE projects SET quota = ? WHERE id = ?")
        .bind(raw)
        .bind(DEFAULT_PROJECT_ID.to_string())
        .execute(&s.pool)
        .await?;
    Ok(Json(QuotaView {
        quota: q,
        used: usage(&s).await?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_grows_past_the_limit_is_refused() {
        let q = Quota {
            vcpus: Some(8),
            memory_mb: None,
            disk_gb: Some(100),
        };
        let used = Usage {
            vcpus: 6,
            memory_mb: 99_999,
            disk_gb: 120,
        };
        let add = |vcpus, memory_mb, disk_gb| Usage {
            vcpus,
            memory_mb,
            disk_gb,
        };
        assert_eq!(exceeded(q, used, add(2, 1 << 20, 0)), None);
        assert!(exceeded(q, used, add(3, 0, 0)).unwrap().contains("vCPU"));
        // Ya por encima del disco: no crecer vale, crecer no.
        assert_eq!(exceeded(q, used, add(0, 0, 0)), None);
        assert!(
            exceeded(q, used, add(0, 0, 1))
                .unwrap()
                .contains("120 GB de 100 GB")
        );
    }
}
