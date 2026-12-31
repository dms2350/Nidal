//! Discos de datos (huecos 1 a 3): nacen vacíos y entran en instantáneas y copias, como el del
//! sistema.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{
    AddDiskRequest, ChangeDiskRequest, DEFAULT_PROJECT_ID, DataDiskView, DiskBus, DiskOptions,
    FieldError, GiveDiskRequest, MAX_DATA_DISKS, ObservedState, validate_container_mount,
    validate_disk_options,
};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::api::history;
use crate::api::instances::{
    fetch_instance, from_db, is_container, load_spec, resolve_any, resolve_as,
};
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(add_disk))
        .routes(routes!(change_disk, remove_disk))
        .routes(routes!(give_disk))
}

/// Opciones de cada disco, por id de VM y hueco. Sin macro: la columna es posterior a la caché de
/// consultas (.sqlx).
pub(crate) async fn disk_options(
    s: &AppState,
    only: Option<&str>,
) -> Result<HashMap<(String, u8), DiskOptions>, ApiError> {
    let rows: Vec<(String, u8, String)> = sqlx::query_as(
        "SELECT instance_id, slot, options FROM volumes WHERE (? IS NULL OR instance_id = ?)",
    )
    .bind(only)
    .bind(only)
    .fetch_all(&s.pool)
    .await?;
    rows.into_iter()
        .map(|(id, slot, o)| Ok(((id, slot), parse_options(&o)?)))
        .collect()
}

fn parse_options(json: &str) -> Result<DiskOptions, ApiError> {
    serde_json::from_str(json).map_err(|e| ApiError::Internal(format!("opciones del disco: {e}")))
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
    let mut options = disk_options(s, only).await?;
    let mut map: HashMap<String, Vec<DataDiskView>> = HashMap::new();
    for r in rows {
        let key = (r.instance_id, r.slot);
        let options = options.remove(&key).unwrap_or_default();
        map.entry(key.0).or_default().push(DataDiskView {
            slot: r.slot,
            size_gb: u32::try_from(r.size_bytes >> 30).unwrap_or(u32::MAX),
            options,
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

/// Añadir o quitar un disco: con la VM apagada o, si sus discos son virtio, encendida. Devuelve si
/// está encendida.
async fn ensure_changeable(s: &AppState, id: Uuid, slot: Option<u8>) -> Result<bool, ApiError> {
    let observed = s.node_of(id).await?.observe(id).await?;
    if observed == ObservedState::Stopped {
        return Ok(false);
    }
    let conflict = |m: &str| Err(ApiError::Conflict(m.into()));
    if is_container(s, id).await? {
        return conflict("apaga el contenedor para añadirle o quitarle discos");
    }
    if observed != ObservedState::Running {
        return conflict("la VM debe estar encendida o apagada para cambiar sus discos");
    }
    let bus: String = sqlx::query_scalar("SELECT disk_bus FROM instances WHERE id = ?")
        .bind(id.to_string())
        .fetch_one(&s.pool)
        .await?;
    if bus != "virtio" {
        return conflict("con el bus SATA, apaga la VM para añadir o quitar discos");
    }
    let fixed: Option<bool> =
        sqlx::query_scalar("SELECT fixed_pci FROM volumes WHERE instance_id = ? AND slot = ?")
            .bind(id.to_string())
            .bind(slot)
            .fetch_optional(&s.pool)
            .await?;
    if fixed == Some(true) {
        return conflict(
            "este disco se añadió con una versión anterior a la 0.20: apaga la VM para quitarlo",
        );
    }
    Ok(true)
}

/// Con la VM encendida, el error del agente dice qué hacer: no es interno.
pub(crate) fn node_error(live: bool) -> impl Fn(anyhow::Error) -> ApiError {
    move |e| match live {
        true => ApiError::Conflict(format!("{e:#}")),
        false => e.into(),
    }
}

#[utoipa::path(post, path = "/api/instances/{id}/disks", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = AddDiskRequest, responses(
    (status = 201, body = DataDiskView, description = "Creado vacío; una VM encendida lo ve enseguida"),
    (status = 400, description = "Tamaño fuera de rango"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la VM"),
    (status = 409, description = "Sin hueco (máximo 3), o VM encendida que no admite discos en caliente (bus SATA, o arrancada antes de la v0.20)"),
))]
async fn add_disk(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<AddDiskRequest>,
) -> Result<(StatusCode, Json<DataDiskView>), ApiError> {
    check_size(req.size_gb)?;
    let id = resolve_any(&s, &u, &key, Priv::VmConfig).await?;
    let _guard = s.locks.lock(id).await;
    let live = ensure_changeable(&s, id, None).await?;
    let container = is_container(&s, id).await?;
    let options = DiskOptions {
        mount: req.mount,
        read_only: req.read_only,
        ..Default::default()
    };
    if container {
        check_mount(&s, id, None, &options).await?;
    } else if options != DiskOptions::default() {
        return Err(ApiError::Validation(vec![FieldError {
            field: "mount",
            message: "solo se elige la carpeta en un contenedor".into(),
        }]));
    }
    let mut r = add(&s, id, req.size_gb, live).await;
    if container && let Ok(disk) = &mut r {
        let ready = async {
            let node = s.node_of(id).await?;
            node.format_data_disk(id, disk.slot).await?;
            save_options(&s, id, disk.slot, &options).await
        };
        match ready.await {
            Ok(()) => disk.options = options,
            Err(e) => {
                // Sin formato no se podría montar, y el contenedor no encendería.
                let _ = remove(&s, id, disk.slot, false).await;
                r = Err(e);
            }
        }
    }
    history::record(&s, id, Some(&u), "disk_add", &r).await;
    Ok((StatusCode::CREATED, Json(r?)))
}

/// Dónde se monta un disco de un contenedor: una carpeta válida, y que no use otro.
async fn check_mount(
    s: &AppState,
    id: Uuid,
    slot: Option<u8>,
    o: &DiskOptions,
) -> Result<(), ApiError> {
    let bad = |e| ApiError::Validation(vec![e]);
    validate_container_mount(slot.unwrap_or(1), o).map_err(bad)?;
    let others = data_disks(s, Some(&id.to_string())).await?;
    let mut others = others.into_values().flatten();
    if o.mount.is_some() && others.any(|d| Some(d.slot) != slot && d.options.mount == o.mount) {
        return Err(bad(FieldError {
            field: "mount",
            message: "ya hay otro disco en esa carpeta".into(),
        }));
    }
    Ok(())
}

async fn free_slot(s: &AppState, id: Uuid) -> Result<u8, ApiError> {
    let sid = id.to_string();
    let used: Vec<u8> = sqlx::query_scalar!(
        r#"SELECT slot AS "slot!: u8" FROM volumes WHERE instance_id = ?"#,
        sid
    )
    .fetch_all(&s.pool)
    .await?;
    (1..=MAX_DATA_DISKS)
        .find(|n| !used.contains(n))
        .ok_or_else(|| ApiError::Conflict(format!("como mucho {MAX_DATA_DISKS} discos de datos")))
}

/// Crea el disco en el primer hueco libre. También la usa el alta de una VM.
pub(crate) async fn add(
    s: &AppState,
    id: Uuid,
    size_gb: u32,
    live: bool,
) -> Result<DataDiskView, ApiError> {
    let (sid, project) = (id.to_string(), DEFAULT_PROJECT_ID.to_string());
    let slot = free_slot(s, id).await?;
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
        .await
        .map_err(node_error(live))?;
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
    Ok(DataDiskView {
        slot,
        size_gb,
        options: DiskOptions::default(),
    })
}

#[utoipa::path(patch, path = "/api/instances/{id}/disks/{slot}", params(
    ("id" = String, Path, description = "UUID, número o nombre"),
    ("slot" = u8, Path, description = "0 a 3; el del sistema (0) se agranda con `disk_gb` de la VM"),
), request_body = ChangeDiskRequest, responses(
    (status = 200, body = DataDiskView, description = "Cambiado; el tamaño y los límites, con la VM encendida o apagada. La partición se amplía desde el invitado"),
    (status = 400, description = "Tamaño fuera de rango o menor que el actual, u opciones no válidas"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Al agrandar, VM con instantáneas o clones enlazados, o sin cuota; caché, espacio libre o SSD con la VM encendida, VM hibernada, o su nodo es de una versión anterior a la 0.47.2"),
))]
async fn change_disk(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, slot)): Path<(String, u8)>,
    Json(req): Json<ChangeDiskRequest>,
) -> Result<Json<DataDiskView>, ApiError> {
    if let Some(gb) = req.size_gb {
        check_size(gb)?;
    }
    let id = resolve_any(&s, &u, &key, Priv::VmConfig).await?;
    if slot == 0 && req.size_gb.is_some() {
        return Err(ApiError::Conflict(
            "el disco del sistema se agranda en los recursos de la VM".into(),
        ));
    }
    let _guard = s.locks.lock(id).await;
    if let Some(gb) = req.size_gb {
        let r = grow(&s, id, slot, gb).await;
        history::record(&s, id, Some(&u), "disk_resize", &r).await;
        r?;
    }
    if let Some(options) = &req.options {
        let r = set_options(&s, id, slot, options).await;
        history::record(&s, id, Some(&u), "disk_change", &r).await;
        r?;
    }
    Ok(Json(disk(&s, id, slot).await?))
}

async fn disk(s: &AppState, id: Uuid, slot: u8) -> Result<DataDiskView, ApiError> {
    let row: Option<(i64, String)> = sqlx::query_as(
        "SELECT iif(slot = 0, (SELECT disk_gb FROM instances i WHERE i.id = instance_id), size_bytes >> 30), options
         FROM volumes WHERE instance_id = ? AND slot = ?",
    )
    .bind(id.to_string())
    .bind(slot)
    .fetch_optional(&s.pool)
    .await?;
    let (size_gb, options) =
        row.ok_or_else(|| ApiError::NotFound(format!("la VM no tiene el disco {slot}")))?;
    Ok(DataDiskView {
        slot,
        size_gb: u32::try_from(size_gb).unwrap_or(u32::MAX),
        options: parse_options(&options)?,
    })
}

async fn save_options(s: &AppState, id: Uuid, slot: u8, o: &DiskOptions) -> Result<(), ApiError> {
    let json = serde_json::to_string(o).map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query("UPDATE volumes SET options = ? WHERE instance_id = ? AND slot = ?")
        .bind(json)
        .bind(id.to_string())
        .bind(slot)
        .execute(&s.pool)
        .await?;
    Ok(())
}

async fn set_options(s: &AppState, id: Uuid, slot: u8, new: &DiskOptions) -> Result<(), ApiError> {
    let old = disk(s, id, slot).await?.options;
    let bus: String = sqlx::query_scalar("SELECT disk_bus FROM instances WHERE id = ?")
        .bind(id.to_string())
        .fetch_one(&s.pool)
        .await?;
    validate_disk_options(slot, from_db(&bus)?, new).map_err(|e| ApiError::Validation(vec![e]))?;
    if is_container(s, id).await? {
        check_mount(s, id, Some(slot), new).await?;
    } else if new.mount.is_some() || new.read_only {
        return Err(ApiError::Validation(vec![FieldError {
            field: "mount",
            message: "solo se elige la carpeta en un contenedor".into(),
        }]));
    }
    if *new == old {
        return Ok(());
    }
    let node = s.node_of(id).await?;
    match node.observe(id).await? {
        ObservedState::Stopped => {}
        ObservedState::Running if new.same_device(&old) => {}
        ObservedState::Running => {
            return Err(ApiError::Conflict(
                "apaga la VM para cambiar la caché, la devolución del espacio libre o el modo SSD de un disco".into(),
            ));
        }
        _ => {
            return Err(ApiError::Conflict(
                "la VM debe estar encendida o apagada para cambiar sus discos".into(),
            ));
        }
    }
    save_options(s, id, slot, new).await?;
    if let Err(e) = node.set_disk_options(&load_spec(s, id).await?, slot).await {
        save_options(s, id, slot, &old).await?;
        // El nodo pudo aplicarlo sin contestar a tiempo.
        if let Err(e) = node.set_disk_options(&load_spec(s, id).await?, slot).await {
            tracing::warn!(%id, slot, "el disco no volvió a como estaba: {e:#}");
        }
        return Err(node_error(true)(e));
    }
    Ok(())
}

async fn grow(s: &AppState, id: Uuid, slot: u8, size_gb: u32) -> Result<(), ApiError> {
    let sid = id.to_string();
    let now = disk(s, id, slot).await?;
    if size_gb < now.size_gb {
        return Err(bad_size(format!(
            "el disco solo puede crecer (ahora tiene {} GB)",
            now.size_gb
        )));
    }
    if size_gb == now.size_gb {
        return Ok(());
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
    if observed != ObservedState::Stopped && is_container(s, id).await? {
        return Err(ApiError::Conflict(
            "apaga el contenedor para ampliar un disco".into(),
        ));
    }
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
    Ok(())
}

#[utoipa::path(post, path = "/api/instances/{id}/disks/{slot}/give", params(
    ("id" = String, Path, description = "UUID, número o nombre"),
    ("slot" = u8, Path, description = "1 a 3; el disco del sistema (0) no se puede pasar"),
), request_body = GiveDiskRequest, responses(
    (status = 200, body = DataDiskView, description = "El disco, con sus datos, en el primer hueco libre de la otra VM"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta VM.Config en alguna de las dos"),
    (status = 404, description = "No existe la VM o el disco"),
    (status = 409, description = "Alguna no está apagada, están en otro nodo o almacén, la que lo da tiene instantáneas, protección o discos enlazados a una plantilla, la otra no tiene hueco, o su nodo es de una versión anterior a la 0.47.4"),
))]
async fn give_disk(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, slot)): Path<(String, u8)>,
    Json(req): Json<GiveDiskRequest>,
) -> Result<Json<DataDiskView>, ApiError> {
    let from = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    let to = resolve_as(&s, &u, &req.to, Priv::VmConfig).await?;
    if from == to {
        return Err(ApiError::Conflict("el disco ya es de esa VM".into()));
    }
    // Siempre en el mismo orden: dos cambios cruzados no se esperan el uno al otro.
    let _first = s.locks.lock(from.min(to)).await;
    let _second = s.locks.lock(from.max(to)).await;
    let r = give(&s, from, slot, to).await;
    for id in [from, to] {
        history::record(&s, id, Some(&u), "disk_give", &r).await;
    }
    Ok(Json(r?))
}

async fn give(s: &AppState, from: Uuid, slot: u8, to: Uuid) -> Result<DataDiskView, ApiError> {
    let conflict = |m: &str| Err(ApiError::Conflict(m.into()));
    if slot == 0 {
        return conflict("el disco del sistema no se puede pasar a otra VM");
    }
    let mut disk = disk(s, from, slot).await?;
    crate::api::instances::ensure_unprotected(s, from).await?;
    crate::api::instances::ensure_no_clones(s, from).await?;
    let (old, new) = (fetch_instance(s, from).await?, fetch_instance(s, to).await?);
    // Sus discos pueden apoyarse en los de la plantilla, que solo se protege por este enlace.
    if old.linked_to.is_some() {
        return conflict(
            "la VM es un clon enlazado: mueve antes sus discos a otro almacén, o clónala entera",
        );
    }
    if (&old.node, &old.store) != (&new.node, &new.store) {
        return conflict("las dos VMs tienen que estar en el mismo nodo y en el mismo almacén");
    }
    if super::snapshots::count(s, from).await? > 0 {
        return conflict(
            "borra las instantáneas de la VM antes de quitarle un disco: quedarían sin él",
        );
    }
    let node = s.node_of(from).await?;
    for id in [from, to] {
        if node.observe(id).await? != ObservedState::Stopped {
            return conflict("apaga las dos VMs para pasar un disco de una a otra");
        }
    }
    let free = free_slot(s, to).await?;
    // El modo SSD es solo de SATA.
    disk.options.ssd &= new.disk_bus == DiskBus::Sata;
    let options =
        serde_json::to_string(&disk.options).map_err(|e| ApiError::Internal(e.to_string()))?;
    node.give_data_disk((from, slot), (to, free))
        .await
        .map_err(node_error(true))?;
    let saved = sqlx::query(
        "UPDATE volumes SET instance_id = ?, slot = ?, path = ?, options = ?, fixed_pci = 0
         WHERE instance_id = ? AND slot = ?",
    )
    .bind(to.to_string())
    .bind(free)
    .bind(format!("instances/{to}/disk{free}.qcow2"))
    .bind(options)
    .bind(from.to_string())
    .bind(slot)
    .execute(&s.pool)
    .await;
    if let Err(e) = saved {
        node.give_data_disk((to, free), (from, slot)).await?;
        return Err(e.into());
    }
    disk.slot = free;
    Ok(disk)
}

#[utoipa::path(delete, path = "/api/instances/{id}/disks/{slot}", params(
    ("id" = String, Path, description = "UUID, número o nombre"),
    ("slot" = u8, Path, description = "1 a 3; el disco del sistema (0) no se quita"),
), responses(
    (status = 204, description = "Borrado con sus datos; con la VM encendida, cuando el invitado lo suelta"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "VM con instantáneas, o encendida y el disco no se puede quitar en caliente o el invitado no lo suelta"),
))]
async fn remove_disk(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, slot)): Path<(String, u8)>,
) -> Result<StatusCode, ApiError> {
    let id = resolve_any(&s, &u, &key, Priv::VmConfig).await?;
    if slot == 0 {
        return Err(ApiError::Conflict(
            "el disco del sistema no se puede quitar".into(),
        ));
    }
    let _guard = s.locks.lock(id).await;
    crate::api::instances::ensure_unprotected(&s, id).await?;
    crate::api::instances::ensure_no_clones(&s, id).await?;
    let live = ensure_changeable(&s, id, Some(slot)).await?;
    if super::snapshots::count(&s, id).await? > 0 {
        return Err(ApiError::Conflict(
            "borra las instantáneas de la VM antes de quitarle un disco: quedarían sin él".into(),
        ));
    }
    let r = remove(&s, id, slot, live).await;
    history::record(&s, id, Some(&u), "disk_remove", &r).await;
    r?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(s: &AppState, id: Uuid, slot: u8, live: bool) -> Result<(), ApiError> {
    let sid = id.to_string();
    let found = sqlx::query_scalar!(
        r#"SELECT id AS "id!" FROM volumes WHERE instance_id = ? AND slot = ?"#,
        sid,
        slot
    )
    .fetch_optional(&s.pool)
    .await?
    .ok_or_else(|| ApiError::NotFound(format!("la VM no tiene el disco {slot}")))?;
    s.node_of(id)
        .await?
        .delete_data_disk(id, slot)
        .await
        .map_err(node_error(live))?;
    sqlx::query!("DELETE FROM volumes WHERE id = ?", found)
        .execute(&s.pool)
        .await?;
    Ok(())
}
