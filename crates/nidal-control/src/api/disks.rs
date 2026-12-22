//! Discos de datos (huecos 1 a 3): nacen vacíos y entran en instantáneas y copias, como el del
//! sistema.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{
    AddDiskRequest, DEFAULT_PROJECT_ID, DataDiskView, FieldError, GrowDiskRequest, MAX_DATA_DISKS,
    ObservedState,
};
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
    OpenApiRouter::new()
        .routes(routes!(add_disk))
        .routes(routes!(grow_disk, remove_disk))
}

/// Discos de datos de cada VM (o solo de `only`), por id de VM.
pub(crate) async fn data_disks(
    s: &AppState,
    only: Option<&str>,
) -> Result<HashMap<String, Vec<DataDiskView>>, ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows = sqlx::query!(
        r#"SELECT instance_id AS "instance_id!", slot AS "slot!: u8", size_bytes AS "size_bytes!: i64"
           FROM volumes WHERE project_id = ? AND slot > 0 AND (? IS NULL OR instance_id = ?)
           ORDER BY instance_id, slot"#,
        project,
        only,
        only
    )
    .fetch_all(&s.pool)
    .await?;
    let mut map: HashMap<String, Vec<DataDiskView>> = HashMap::new();
    for r in rows {
        map.entry(r.instance_id).or_default().push(DataDiskView {
            slot: r.slot,
            size_gb: u32::try_from(r.size_bytes >> 30).unwrap_or(u32::MAX),
        });
    }
    Ok(map)
}

fn check_size(size_gb: u32) -> Result<(), ApiError> {
    if (1..=2048).contains(&size_gb) {
        return Ok(());
    }
    Err(bad_size("debe estar entre 1 y 2048".into()))
}

fn bad_size(message: String) -> ApiError {
    ApiError::Validation(vec![FieldError {
        field: "size_gb",
        message,
    }])
}

async fn ensure_stopped(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    if s.node_of(id).await?.observe(id).await? != ObservedState::Stopped {
        return Err(ApiError::Conflict(
            "apaga la VM para cambiar sus discos".into(),
        ));
    }
    Ok(())
}

#[utoipa::path(post, path = "/api/instances/{id}/disks", params(("id" = String, Path, description = "UUID o nombre")),
    request_body = AddDiskRequest, responses(
    (status = 201, body = DataDiskView, description = "Creado vacío; la VM lo verá al encenderla"),
    (status = 400, description = "Tamaño fuera de rango"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la VM"),
    (status = 409, description = "VM encendida o sin hueco (máximo 3)"),
))]
async fn add_disk(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<AddDiskRequest>,
) -> Result<(StatusCode, Json<DataDiskView>), ApiError> {
    check_size(req.size_gb)?;
    let id = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    let _guard = s.locks.lock(id).await;
    ensure_stopped(&s, id).await?;
    let r = add(&s, id, req.size_gb).await;
    history::record(&s, id, Some(&u), "disk_add", &r).await;
    Ok((StatusCode::CREATED, Json(r?)))
}

async fn add(s: &AppState, id: Uuid, size_gb: u32) -> Result<DataDiskView, ApiError> {
    let (sid, project) = (id.to_string(), DEFAULT_PROJECT_ID.to_string());
    let used: Vec<u8> = sqlx::query_scalar!(
        r#"SELECT slot AS "slot!: u8" FROM volumes WHERE instance_id = ?"#,
        sid
    )
    .fetch_all(&s.pool)
    .await?;
    let slot = (1..=MAX_DATA_DISKS)
        .find(|n| !used.contains(n))
        .ok_or_else(|| {
            ApiError::Conflict(format!("como mucho {MAX_DATA_DISKS} discos de datos"))
        })?;
    super::quota::check(
        s,
        super::quota::Usage {
            disk_gb: size_gb.into(),
            ..Default::default()
        },
    )
    .await?;
    s.node_of(id)
        .await?
        .create_data_disk(id, slot, size_gb)
        .await?;
    let (vol_id, path, bytes) = (
        Uuid::new_v4().to_string(),
        format!("instances/{sid}/disk{slot}.qcow2"),
        i64::from(size_gb) << 30,
    );
    let saved = sqlx::query!(
        "INSERT INTO volumes (id, project_id, instance_id, path, size_bytes, slot) VALUES (?, ?, ?, ?, ?, ?)",
        vol_id, project, sid, path, bytes, slot
    )
    .execute(&s.pool)
    .await;
    if let Err(e) = saved {
        // Sin fila en la DB el fichero quedaría huérfano.
        let _ = s.node_of(id).await?.delete_data_disk(id, slot).await;
        return Err(e.into());
    }
    Ok(DataDiskView { slot, size_gb })
}

#[utoipa::path(patch, path = "/api/instances/{id}/disks/{slot}", params(
    ("id" = String, Path, description = "UUID o nombre"),
    ("slot" = u8, Path, description = "1 a 3; el del sistema (0) se agranda con `disk_gb` de la VM"),
), request_body = GrowDiskRequest, responses(
    (status = 200, body = DataDiskView, description = "Agrandado, con la VM encendida o apagada; la partición se amplía desde el invitado"),
    (status = 400, description = "Tamaño fuera de rango o menor que el actual"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "VM con instantáneas o clones enlazados, o sin cuota"),
))]
async fn grow_disk(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, slot)): Path<(String, u8)>,
    Json(req): Json<GrowDiskRequest>,
) -> Result<Json<DataDiskView>, ApiError> {
    check_size(req.size_gb)?;
    let id = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    if slot == 0 {
        return Err(ApiError::Conflict(
            "el disco del sistema se agranda en los recursos de la VM".into(),
        ));
    }
    let _guard = s.locks.lock(id).await;
    let r = grow(&s, id, slot, req.size_gb).await;
    history::record(&s, id, Some(&u), "disk_resize", &r).await;
    Ok(Json(r?))
}

async fn grow(s: &AppState, id: Uuid, slot: u8, size_gb: u32) -> Result<DataDiskView, ApiError> {
    let sid = id.to_string();
    let now = data_disks(s, Some(&sid))
        .await?
        .remove(&sid)
        .and_then(|disks| disks.into_iter().find(|d| d.slot == slot))
        .ok_or_else(|| ApiError::NotFound(format!("la VM no tiene el disco {slot}")))?;
    if size_gb < now.size_gb {
        return Err(bad_size(format!(
            "el disco solo puede crecer (ahora tiene {} GiB)",
            now.size_gb
        )));
    }
    if size_gb == now.size_gb {
        return Ok(now);
    }
    crate::api::instances::ensure_no_clones(s, id).await?;
    // qemu-img no agranda un qcow2 con instantáneas internas.
    if super::snapshots::count(s, id).await? > 0 {
        return Err(ApiError::Conflict(
            "borra las instantáneas de la VM antes de agrandar su disco".into(),
        ));
    }
    super::quota::check(
        s,
        super::quota::Usage {
            disk_gb: (size_gb - now.size_gb).into(),
            ..Default::default()
        },
    )
    .await?;
    let node = s.node_of(id).await?;
    let observed = node.observe(id).await?;
    if !matches!(observed, ObservedState::Stopped | ObservedState::Running) {
        return Err(ApiError::Conflict(format!(
            "la VM debe estar encendida o apagada para agrandar un disco (ahora: {observed:?})"
        )));
    }
    node.resize_data_disk(id, slot, size_gb).await?;
    sqlx::query("UPDATE volumes SET size_bytes = ? WHERE instance_id = ? AND slot = ?")
        .bind(i64::from(size_gb) << 30)
        .bind(&sid)
        .bind(slot)
        .execute(&s.pool)
        .await?;
    Ok(DataDiskView { slot, size_gb })
}

#[utoipa::path(delete, path = "/api/instances/{id}/disks/{slot}", params(
    ("id" = String, Path, description = "UUID o nombre"),
    ("slot" = u8, Path, description = "1 a 3; el disco del sistema (0) no se quita"),
), responses(
    (status = 204, description = "Borrado con sus datos"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "VM encendida o con instantáneas"),
))]
async fn remove_disk(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, slot)): Path<(String, u8)>,
) -> Result<StatusCode, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    if slot == 0 {
        return Err(ApiError::Conflict(
            "el disco del sistema no se puede quitar".into(),
        ));
    }
    let _guard = s.locks.lock(id).await;
    crate::api::instances::ensure_unprotected(&s, id).await?;
    crate::api::instances::ensure_no_clones(&s, id).await?;
    ensure_stopped(&s, id).await?;
    if super::snapshots::count(&s, id).await? > 0 {
        return Err(ApiError::Conflict(
            "borra las instantáneas de la VM antes de quitarle un disco: quedarían sin él".into(),
        ));
    }
    let r = remove(&s, id, slot).await;
    history::record(&s, id, Some(&u), "disk_remove", &r).await;
    r?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(s: &AppState, id: Uuid, slot: u8) -> Result<(), ApiError> {
    let sid = id.to_string();
    let found = sqlx::query_scalar!(
        r#"SELECT id AS "id!" FROM volumes WHERE instance_id = ? AND slot = ?"#,
        sid,
        slot
    )
    .fetch_optional(&s.pool)
    .await?
    .ok_or_else(|| ApiError::NotFound(format!("la VM no tiene el disco {slot}")))?;
    s.node_of(id).await?.delete_data_disk(id, slot).await?;
    sqlx::query!("DELETE FROM volumes WHERE id = ?", found)
        .execute(&s.pool)
        .await?;
    Ok(())
}
