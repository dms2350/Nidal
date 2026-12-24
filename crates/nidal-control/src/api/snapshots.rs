//! Instantáneas de cada VM (todos sus discos, las variables UEFI y el TPM): crear y borrar con la
//! VM encendida o apagada; volver a una, solo apagada. Los datos los guarda el nodo; la base de
//! datos, lo que se lista.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{
    CreateSnapshotRequest, DEFAULT_PROJECT_ID, FieldError, InstanceSnapshot, ObservedState,
    SnapshotOp, UpdateSnapshotRequest, is_snapshot_name,
};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::api::history;
use crate::api::instances::resolve_as;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;

const MAX_DESCRIPTION_CHARS: usize = 500;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_snapshots, create_snapshot))
        .routes(routes!(update_snapshot, delete_snapshot))
        .routes(routes!(revert_snapshot))
}

fn description_error(text: &str) -> Option<FieldError> {
    (text.chars().count() > MAX_DESCRIPTION_CHARS).then(|| FieldError {
        field: "description",
        message: format!("como mucho {MAX_DESCRIPTION_CHARS} caracteres"),
    })
}

pub async fn count(s: &AppState, id: Uuid) -> Result<i64, ApiError> {
    let sid = id.to_string();
    Ok(sqlx::query_scalar!(
        "SELECT count(*) FROM instance_snapshots WHERE instance_id = ?",
        sid
    )
    .fetch_one(&s.pool)
    .await?)
}

async fn exists(s: &AppState, id: Uuid, name: &str) -> Result<bool, ApiError> {
    let sid = id.to_string();
    Ok(sqlx::query_scalar!(
        "SELECT count(*) FROM instance_snapshots WHERE instance_id = ? AND name = ?",
        sid,
        name
    )
    .fetch_one(&s.pool)
    .await?
        > 0)
}

async fn not_found(s: &AppState, id: Uuid, name: &str) -> Result<(), ApiError> {
    if exists(s, id, name).await? {
        Ok(())
    } else {
        Err(ApiError::NotFound(format!(
            "no existe la instantánea {name}"
        )))
    }
}

#[utoipa::path(get, path = "/api/instances/{id}/snapshots", params(("id" = String, Path, description = "UUID o nombre")), responses(
    (status = 200, body = Vec<InstanceSnapshot>, description = "De la más antigua a la más reciente"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn list_snapshots(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<Vec<InstanceSnapshot>>, ApiError> {
    let sid = resolve_as(&s, &u, &key, Priv::VmAudit).await?.to_string();
    let rows = sqlx::query_as!(
        InstanceSnapshot,
        r#"SELECT name AS "name!", description AS "description!", created_at AS "created_at!",
                  vm_running AS "vm_running!: bool"
           FROM instance_snapshots WHERE instance_id = ? ORDER BY created_at, id"#,
        sid
    )
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(rows))
}

#[utoipa::path(post, path = "/api/instances/{id}/snapshots", params(("id" = String, Path, description = "UUID o nombre")),
    request_body = CreateSnapshotRequest, responses(
    (status = 201, body = InstanceSnapshot),
    (status = 400, description = "Nombre o descripción no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Ya hay una instantánea con ese nombre"),
))]
async fn create_snapshot(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<CreateSnapshotRequest>,
) -> Result<(StatusCode, Json<InstanceSnapshot>), ApiError> {
    let mut errs = vec![];
    if !is_snapshot_name(&req.name) {
        errs.push(FieldError {
            field: "name",
            message: "de 1 a 40 letras, números, _ . - (empezando por letra o número)".into(),
        });
    }
    errs.extend(description_error(&req.description));
    if !errs.is_empty() {
        return Err(ApiError::Validation(errs));
    }
    let id = resolve_as(&s, &u, &key, Priv::VmSnapshot).await?;
    let _guard = s.locks.lock(id).await;
    super::instances::ensure_no_clones(&s, id).await?;
    let r = async {
        if exists(&s, id, &req.name).await? {
            return Err(ApiError::Conflict(format!(
                "ya hay una instantánea llamada {}",
                req.name
            )));
        }
        let running = s.node_of(id).await?.observe(id).await? != ObservedState::Stopped;
        s.node_of(id).await?.snapshot(id, SnapshotOp::Create, &req.name).await?;
        let snap = InstanceSnapshot {
            name: req.name.clone(),
            description: req.description.clone(),
            created_at: now(),
            vm_running: running,
        };
        let (project, sid) = (DEFAULT_PROJECT_ID.to_string(), id.to_string());
        sqlx::query!(
            "INSERT INTO instance_snapshots (project_id, instance_id, name, description, created_at, vm_running)
             VALUES (?, ?, ?, ?, ?, ?)",
            project,
            sid,
            snap.name,
            snap.description,
            snap.created_at,
            snap.vm_running
        )
        .execute(&s.pool)
        .await?;
        Ok(snap)
    }
    .await;
    history::record(&s, id, Some(&u), "snapshot", &r).await;
    Ok((StatusCode::CREATED, Json(r?)))
}

#[utoipa::path(post, path = "/api/instances/{id}/snapshots/{name}/revert",
    params(("id" = String, Path, description = "UUID o nombre"), ("name" = String, Path, description = "Instantánea")),
    responses(
    (status = 204, description = "Los discos, las variables UEFI y el TPM vuelven al estado de la instantánea; lo posterior se pierde. Lo que no lleve (las anteriores a la v0.32, solo los discos) no cambia. Uno de datos que no la tenga (se añadió después, o es anterior a la v0.18) no cambia"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la VM o la instantánea"),
    (status = 409, description = "La VM no está apagada"),
))]
async fn revert_snapshot(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmSnapshot).await?;
    let _guard = s.locks.lock(id).await;
    super::instances::ensure_no_clones(&s, id).await?;
    let r = async {
        not_found(&s, id, &name).await?;
        if s.node_of(id).await?.observe(id).await? != ObservedState::Stopped {
            return Err(ApiError::Conflict(
                "apaga la VM antes de volver a una instantánea".into(),
            ));
        }
        s.node_of(id)
            .await?
            .snapshot(id, SnapshotOp::Revert, &name)
            .await?;
        Ok(())
    }
    .await;
    history::record(&s, id, Some(&u), "snapshot_revert", &r).await;
    r?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(patch, path = "/api/instances/{id}/snapshots/{name}",
    params(("id" = String, Path, description = "UUID o nombre"), ("name" = String, Path, description = "Instantánea")),
    request_body = UpdateSnapshotRequest, responses(
    (status = 204, description = "Descripción cambiada"),
    (status = 400, description = "Descripción demasiado larga"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la VM o la instantánea"),
))]
async fn update_snapshot(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, name)): Path<(String, String)>,
    Json(req): Json<UpdateSnapshotRequest>,
) -> Result<StatusCode, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmSnapshot).await?;
    if let Some(e) = description_error(&req.description) {
        return Err(ApiError::Validation(vec![e]));
    }
    not_found(&s, id, &name).await?;
    sqlx::query("UPDATE instance_snapshots SET description = ? WHERE instance_id = ? AND name = ?")
        .bind(&req.description)
        .bind(id.to_string())
        .bind(&name)
        .execute(&s.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/instances/{id}/snapshots/{name}",
    params(("id" = String, Path, description = "UUID o nombre"), ("name" = String, Path, description = "Instantánea")),
    responses(
    (status = 204, description = "Borrada (el estado actual de los discos no cambia)"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la VM o la instantánea"),
))]
async fn delete_snapshot(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmSnapshot).await?;
    let _guard = s.locks.lock(id).await;
    super::instances::ensure_no_clones(&s, id).await?;
    let r = async {
        not_found(&s, id, &name).await?;
        s.node_of(id)
            .await?
            .snapshot(id, SnapshotOp::Delete, &name)
            .await?;
        let sid = id.to_string();
        sqlx::query!(
            "DELETE FROM instance_snapshots WHERE instance_id = ? AND name = ?",
            sid,
            name
        )
        .execute(&s.pool)
        .await?;
        Ok(())
    }
    .await;
    history::record(&s, id, Some(&u), "snapshot_delete", &r).await;
    r?;
    Ok(StatusCode::NO_CONTENT)
}
