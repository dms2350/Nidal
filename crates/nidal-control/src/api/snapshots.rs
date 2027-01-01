//! Instantáneas de cada VM (todos sus discos, las variables UEFI y el TPM): crear y borrar con la
//! VM encendida o apagada; volver a una, solo apagada. Con la VM en marcha pueden llevar también su
//! memoria, y volver la deja hibernada (docs/fase48-plan.md, D17 a D20). Los datos los guarda el nodo; la base de
//! datos, lo que se lista.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use nidal_common::{
    CreateSnapshotRequest, DEFAULT_PROJECT_ID, FieldError, InstanceSnapshot, ObservedState,
    SnapshotOp, StaleRam, UpdateSnapshotRequest, is_snapshot_name,
};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::api::history;
use crate::api::instances::{
    ensure_free_of_node, ensure_running, load_spec, lock_for_task, refresh, resolve_any, resolve_as,
};
use crate::api::tasks::TaskRef;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;
use crate::tasks;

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

#[utoipa::path(get, path = "/api/instances/{id}/snapshots", params(("id" = String, Path, description = "UUID, número o nombre")), responses(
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
    let rows: Vec<(String, String, i64, bool, bool)> = sqlx::query_as(
        "SELECT name, description, created_at, vm_running, ram
         FROM instance_snapshots WHERE instance_id = ? ORDER BY created_at, id",
    )
    .bind(sid)
    .fetch_all(&s.pool)
    .await?;
    let view = |(name, description, created_at, vm_running, ram)| InstanceSnapshot {
        name,
        description,
        created_at,
        vm_running,
        ram,
    };
    Ok(Json(rows.into_iter().map(view).collect()))
}

async fn save(s: &AppState, id: Uuid, snap: &InstanceSnapshot) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO instance_snapshots (project_id, instance_id, name, description, created_at, vm_running, ram)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(id.to_string())
    .bind(&snap.name)
    .bind(&snap.description)
    .bind(snap.created_at)
    .bind(snap.vm_running)
    .bind(snap.ram)
    .execute(&s.pool)
    .await?;
    Ok(())
}

#[utoipa::path(post, path = "/api/instances/{id}/snapshots", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = CreateSnapshotRequest, responses(
    (status = 201, body = InstanceSnapshot),
    (status = 202, body = TaskRef, description = "Con `ram`: tarea `vm_snapshot` en curso. La VM se para mientras se guarda su memoria y después sigue, también si falla"),
    (status = 400, description = "Nombre o descripción no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Ya hay una instantánea con ese nombre; o, con `ram`, la VM no está en marcha, usa USB del nodo o tiene otra operación en curso"),
))]
async fn create_snapshot(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<CreateSnapshotRequest>,
) -> Result<Response, ApiError> {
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
    let id = resolve_any(&s, &u, &key, Priv::VmSnapshot).await?;
    if req.ram {
        super::instances::ensure_vm(&s, id).await?;
        let task = create_with_ram(&s, &u, id, req).await?;
        return Ok((StatusCode::ACCEPTED, Json(task)).into_response());
    }
    let _guard = s.locks.lock(id).await;
    super::instances::ensure_no_clones(&s, id).await?;
    let r = async {
        ensure_new(&s, id, &req.name).await?;
        let running = s.node_of(id).await?.observe(id).await? != ObservedState::Stopped;
        s.node_of(id)
            .await?
            .snapshot(id, SnapshotOp::Create, &req.name)
            .await?;
        let snap = InstanceSnapshot {
            name: req.name.clone(),
            description: req.description.clone(),
            created_at: now(),
            vm_running: running,
            ram: false,
        };
        save(&s, id, &snap).await?;
        Ok(snap)
    }
    .await;
    history::record(&s, id, Some(&u), "snapshot", &r).await;
    Ok((StatusCode::CREATED, Json(r?)).into_response())
}

async fn ensure_new(s: &AppState, id: Uuid, name: &str) -> Result<(), ApiError> {
    if exists(s, id, name).await? {
        return Err(ApiError::Conflict(format!(
            "ya hay una instantánea llamada {name}"
        )));
    }
    Ok(())
}

async fn create_with_ram(
    s: &AppState,
    u: &AuthUser,
    id: Uuid,
    req: CreateSnapshotRequest,
) -> Result<TaskRef, ApiError> {
    let guard = lock_for_task(s, id).await?;
    super::instances::ensure_no_clones(s, id).await?;
    ensure_running(s, id).await?;
    ensure_free_of_node(s, id, "guardar su memoria").await?;
    ensure_new(s, id, &req.name).await?;
    let (state, user, node) = (s.clone(), u.user_id.clone(), s.node_of(id).await?);
    let spec = load_spec(s, id).await?;
    let task = tasks::spawn(
        s,
        Some(&u.user_id),
        "vm_snapshot",
        Some(&id.to_string()),
        move |progress| {
            Box::pin(async move {
                let _guard = guard;
                let snap = InstanceSnapshot {
                    name: req.name,
                    description: req.description,
                    created_at: now(),
                    vm_running: true,
                    ram: true,
                };
                let r = async {
                    node.snapshot_ram(&spec, &snap.name, progress).await?;
                    anyhow::Ok(save(&state, id, &snap).await?)
                }
                .await;
                if let Err(e) = refresh(&state, id, None).await {
                    tracing::error!(%id, "estado tras la instantánea: {e:?}");
                }
                let err = r.as_ref().err().map(|e| format!("{e:#}"));
                history::record_as(&state, id, Some(&user), "snapshot", err).await;
                r
            })
        },
    )
    .await?;
    Ok(TaskRef {
        task_id: task.to_string(),
    })
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct RevertQuery {
    /// Con `false`, de una instantánea con memoria solo vuelven los discos: la VM queda apagada, como
    /// tras un corte de luz.
    ram: Option<bool>,
}

#[utoipa::path(post, path = "/api/instances/{id}/snapshots/{name}/revert",
    params(("id" = String, Path, description = "UUID, número o nombre"), ("name" = String, Path, description = "Instantánea"), RevertQuery),
    responses(
    (status = 204, description = "Los discos, las variables UEFI y el TPM vuelven al estado de la instantánea (si lleva la memoria, la VM queda hibernada: al encenderla sigue donde estaba); lo posterior se pierde. Lo que no lleve (las anteriores a la v0.32, solo los discos) no cambia. Uno de datos que no la tenga (se añadió después, o es anterior a la v0.18) no cambia"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la VM o la instantánea"),
    (status = 409, description = "La VM no está apagada, o su hardware ya no es el de la memoria guardada"),
))]
async fn revert_snapshot(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, name)): Path<(String, String)>,
    Query(q): Query<RevertQuery>,
) -> Result<StatusCode, ApiError> {
    let id = resolve_any(&s, &u, &key, Priv::VmSnapshot).await?;
    let _guard = s.locks.lock(id).await;
    super::instances::ensure_no_clones(&s, id).await?;
    let r = async {
        not_found(&s, id, &name).await?;
        if s.node_of(id).await?.observe(id).await? != ObservedState::Stopped {
            let what = "antes de volver a una instantánea";
            return Err(super::instances::turn_off_first(&s, id, what).await);
        }
        let node = s.node_of(id).await?;
        let ram: bool = sqlx::query_scalar(
            "SELECT ram FROM instance_snapshots WHERE instance_id = ? AND name = ?",
        )
        .bind(id.to_string())
        .bind(&name)
        .fetch_one(&s.pool)
        .await?;
        if !ram || q.ram == Some(false) {
            node.snapshot(id, SnapshotOp::Revert, &name).await?;
            return Ok(());
        }
        if let Err(e) = node.revert_ram(&load_spec(&s, id).await?, &name).await {
            return Err(match e.downcast_ref::<StaleRam>() {
                Some(e) => ApiError::Conflict(e.to_string()),
                None => e.into(),
            });
        }
        refresh(&s, id, None).await
    }
    .await;
    history::record(&s, id, Some(&u), "snapshot_revert", &r).await;
    r?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(patch, path = "/api/instances/{id}/snapshots/{name}",
    params(("id" = String, Path, description = "UUID, número o nombre"), ("name" = String, Path, description = "Instantánea")),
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
    let id = resolve_any(&s, &u, &key, Priv::VmSnapshot).await?;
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
    params(("id" = String, Path, description = "UUID, número o nombre"), ("name" = String, Path, description = "Instantánea")),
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
    let id = resolve_any(&s, &u, &key, Priv::VmSnapshot).await?;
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
