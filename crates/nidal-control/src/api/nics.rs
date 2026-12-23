//! Tarjetas de red adicionales (slots 1 a 7). La principal (slot 0) se crea con la VM.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{
    AddNicRequest, ChangeNicRequest, DEFAULT_PROJECT_ID, ExtraNic, ExtraNicView, FieldError,
    ImageFormat, Instance, MAX_EXTRA_NICS, ObservedState, validate_static_ip,
};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::api::disks::node_error;
use crate::api::history;
use crate::api::instances::{
    fetch_instance, from_db, load_spec, pick_ip, random_mac, resolve_as, to_db,
};
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;
use crate::{db, reconcile};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(add_nic))
        .routes(routes!(remove_nic, change_nic))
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
    let fixed: Vec<u8> =
        sqlx::query_scalar("SELECT slot FROM nics WHERE instance_id = ? AND fixed_pci = 1")
            .bind(&sid)
            .fetch_all(&s.pool)
            .await?;
    Ok(extra_nics(s, Some(&sid))
        .await?
        .remove(&sid)
        .unwrap_or_default()
        .into_iter()
        .map(|(v, bridge)| ExtraNic {
            port: !fixed.contains(&v.slot),
            slot: v.slot,
            mac: v.mac,
            bridge,
            model: v.model,
        })
        .collect())
}

/// Las tarjetas cambian con la VM apagada o encendida. Devuelve si está encendida.
async fn ensure_changeable(s: &AppState, id: Uuid, slot: Option<u8>) -> Result<bool, ApiError> {
    match s.node_of(id).await?.observe(id).await? {
        ObservedState::Stopped => return Ok(false),
        ObservedState::Running => {}
        _ => {
            return Err(ApiError::Conflict(
                "la VM debe estar encendida o apagada para cambiar sus tarjetas de red".into(),
            ));
        }
    }
    let fixed: Option<bool> =
        sqlx::query_scalar("SELECT fixed_pci FROM nics WHERE instance_id = ? AND slot = ?")
            .bind(id.to_string())
            .bind(slot)
            .fetch_optional(&s.pool)
            .await?;
    if slot.is_some() && fixed.is_none() {
        return Err(ApiError::NotFound("la VM no tiene esa tarjeta".into()));
    }
    if fixed == Some(true) {
        return Err(ApiError::Conflict(
            "esta tarjeta se añadió con una versión anterior a la 0.21: apaga la VM para quitarla"
                .into(),
        ));
    }
    Ok(true)
}

async fn sync_dhcp(s: &AppState) {
    if let Err(e) = reconcile::sync_dhcp(s).await {
        tracing::error!("reservas de DHCP: {e:?}");
    }
}

#[utoipa::path(post, path = "/api/instances/{id}/nics", params(("id" = String, Path, description = "UUID o nombre")),
    request_body = AddNicRequest, responses(
    (status = 201, body = ExtraNicView, description = "Añadida; una VM encendida la ve enseguida"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la VM o la red"),
    (status = 409, description = "Sin hueco (máximo 7 extra), sin IPs libres en la red, VM en pausa o arrancada antes de la v0.21"),
))]
async fn add_nic(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(req): Json<AddNicRequest>,
) -> Result<(StatusCode, Json<ExtraNicView>), ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    let _guard = s.locks.lock(id).await;
    let live = ensure_changeable(&s, id, None).await?;
    let mut r = add(&s, id, &req).await;
    // La reserva de DHCP, antes de que el invitado vea la tarjeta y pida su IP.
    if matches!(&r, Ok(v) if v.ip.is_some()) {
        sync_dhcp(&s).await;
    }
    if live && let Ok(view) = &r {
        let slot = view.slot;
        if let Err(e) = plug(&s, id, slot).await {
            delete_row(&s, id, slot).await?;
            sync_dhcp(&s).await;
            r = Err(e);
        }
    }
    history::record(&s, id, Some(&u), "nic_add", &r).await;
    // El cortafuegos no cambia: su regla cubre todos los taps de la VM.
    Ok((StatusCode::CREATED, Json(r?)))
}

async fn plug(s: &AppState, id: Uuid, slot: u8) -> Result<(), ApiError> {
    let nic = extra_nic_specs(s, id)
        .await?
        .into_iter()
        .find(|n| n.slot == slot)
        .ok_or_else(|| ApiError::Internal(format!("falta la tarjeta {slot}")))?;
    let node = s.node_of(id).await?;
    node.plug_nic(id, &nic).await.map_err(node_error(true))
}

/// Devuelve si existía.
async fn delete_row(s: &AppState, id: Uuid, slot: u8) -> Result<bool, ApiError> {
    let sid = id.to_string();
    let done = sqlx::query!(
        "DELETE FROM nics WHERE instance_id = ? AND slot = ?",
        sid,
        slot
    )
    .execute(&s.pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Id de la red y, si es NAT, una IP libre suya.
async fn net_and_ip(
    tx: &mut sqlx::SqliteConnection,
    name: &str,
) -> Result<(String, Option<String>), ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let net = sqlx::query!(
        r#"SELECT id AS "id!", cidr AS "cidr!", gateway AS "gateway!", kind AS "kind!" FROM networks WHERE project_id = ? AND name = ?"#,
        project,
        name
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::NotFound(format!("la red {name} no existe")))?;
    if net.kind != "nat" {
        return Ok((net.id, None));
    }
    let taken: Vec<String> =
        sqlx::query_scalar!("SELECT ip FROM nics WHERE network_id = ?", net.id)
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .flatten()
            .collect();
    let ip = pick_ip(&net.cidr, &net.gateway, &taken)
        .ok_or_else(|| ApiError::Conflict(format!("no quedan IPs libres en la red {name}")))?;
    Ok((net.id, Some(ip.to_string())))
}

fn ip_error(message: impl Into<String>) -> ApiError {
    ApiError::Validation(vec![FieldError {
        field: "ip",
        message: message.into(),
    }])
}

pub(crate) fn nat_ip_error(network: &str) -> ApiError {
    ip_error(format!(
        "en la red {network} la IP la asigna Nidal; la IP fija es para la red lan"
    ))
}

/// Dirección y prefijo de una IP fija ya validada, si ninguna otra tarjeta de la red `(id, nombre)` la
/// usa. La tarjeta que la recibe es la principal de `instance`.
pub(crate) async fn fixed_ip(
    tx: &mut sqlx::SqliteConnection,
    (net_id, network): (&str, &str),
    cidr: &str,
    instance: &str,
) -> Result<(String, Option<i64>), ApiError> {
    let (addr, prefix) = cidr.split_once('/').unwrap_or((cidr, "24"));
    let taken: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM nics WHERE network_id = ? AND ip = ? AND NOT (instance_id = ? AND slot = 0)",
    )
    .bind(net_id)
    .bind(addr)
    .bind(instance)
    .fetch_optional(&mut *tx)
    .await?;
    if taken.is_some() {
        return Err(ApiError::Conflict(format!(
            "la IP {addr} ya la usa otra VM de la red {network}"
        )));
    }
    Ok((addr.to_string(), prefix.parse().ok()))
}

/// Da de alta en la VM `vm` una tarjeta de la red `network`, con MAC nueva y, en la red interna, IP
/// nueva; en la puente, por DHCP. La usan el clonado y restaurar una copia como VM nueva.
pub(crate) async fn insert_nic(
    tx: &mut sqlx::SqliteConnection,
    vm: &str,
    network: &str,
    slot: i64,
    model: &str,
    fixed_pci: bool,
) -> Result<(), ApiError> {
    let (net_id, ip) = net_and_ip(tx, network).await?;
    let mut mac = random_mac()?;
    while sqlx::query_scalar::<_, i64>("SELECT 1 FROM nics WHERE mac = ?")
        .bind(&mac)
        .fetch_optional(&mut *tx)
        .await?
        .is_some()
    {
        mac = random_mac()?;
    }
    sqlx::query("INSERT INTO nics (id, project_id, instance_id, network_id, mac, ip, slot, model, fixed_pci) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(Uuid::new_v4().to_string())
        .bind(DEFAULT_PROJECT_ID.to_string())
        .bind(vm)
        .bind(net_id)
        .bind(mac)
        .bind(ip)
        .bind(slot)
        .bind(model)
        .bind(fixed_pci)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

async fn add(s: &AppState, id: Uuid, req: &AddNicRequest) -> Result<ExtraNicView, ApiError> {
    let (sid, project) = (id.to_string(), DEFAULT_PROJECT_ID.to_string());
    let mut tx = db::begin_write(&s.pool).await?;
    let (net_id, ip) = net_and_ip(&mut tx, &req.network).await?;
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
        nic_id, project, sid, net_id, mac, ip, slot, model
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

#[utoipa::path(patch, path = "/api/instances/{id}/nics/{slot}", params(
    ("id" = String, Path, description = "UUID o nombre"),
    ("slot" = u8, Path, description = "0 a 7 (la 0 es la principal)"),
), request_body = ChangeNicRequest, responses(
    (status = 200, body = Instance, description = "En la red y con la IP pedidas y la misma MAC; una VM encendida puede notar el cable desconectado un momento"),
    (status = 400, description = "IP fija no válida, en la red NAT, en una tarjeta adicional o sin cloud-init que la aplique"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe la VM, la tarjeta o la red"),
    (status = 409, description = "Sin IPs libres en la red, IP fija ya usada, VM en pausa o el nodo no tiene esa red"),
))]
async fn change_nic(
    State(s): State<AppState>,
    u: AuthUser,
    Path((key, slot)): Path<(String, u8)>,
    Json(req): Json<ChangeNicRequest>,
) -> Result<Json<Instance>, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmConfig).await?;
    validate_static_ip(req.ip.as_deref(), req.gateway.as_deref())
        .map_err(|e| ApiError::Validation(vec![e]))?;
    if req.ip.is_some() && slot != 0 {
        return Err(ip_error(
            "la IP fija es solo para la tarjeta principal; en las demás, ponla dentro de la VM",
        ));
    }
    let _guard = s.locks.lock(id).await;
    ensure_changeable(&s, id, None).await?;
    let r = change(&s, id, slot, &req).await;
    history::record(&s, id, Some(&u), "nic_change", &r).await;
    r?;
    Ok(Json(fetch_instance(&s, id).await?))
}

async fn change(s: &AppState, id: Uuid, slot: u8, req: &ChangeNicRequest) -> Result<(), ApiError> {
    type Row = (String, Option<String>, Option<i64>, Option<String>);
    let sid = id.to_string();
    let spec = load_spec(s, id).await?;
    // Como al crear la VM: un disco importado sin claves no tiene quien aplique la IP.
    if req.ip.is_some() && spec.image_format != ImageFormat::Iso && !spec.uses_cloud_init() {
        return Err(ip_error(
            "esta VM no tiene cloud-init que aplique la IP fija: configúrala dentro de la VM",
        ));
    }
    let mut tx = db::begin_write(&s.pool).await?;
    let old: Row = sqlx::query_as(
        "SELECT network_id, ip, prefix, gateway FROM nics WHERE instance_id = ? AND slot = ?",
    )
    .bind(&sid)
    .bind(slot)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::NotFound(format!("la VM no tiene la tarjeta {slot}")))?;
    let (net_id, nat_ip) = net_and_ip(&mut tx, &req.network).await?;
    let same_net = net_id == old.0;
    let new: Row = match &req.ip {
        Some(_) if nat_ip.is_some() => return Err(nat_ip_error(&req.network)),
        Some(cidr) => {
            let (ip, prefix) = fixed_ip(&mut tx, (&net_id, &req.network), cidr, &sid).await?;
            (net_id, Some(ip), prefix, req.gateway.clone())
        }
        // En la misma red NAT conserva su IP.
        None if same_net && nat_ip.is_some() => return Ok(()),
        None => (net_id, nat_ip, None, None),
    };
    if new == old {
        return Ok(());
    }
    let set = "UPDATE nics SET network_id = ?, ip = ?, prefix = ?, gateway = ? WHERE instance_id = ? AND slot = ?";
    sqlx::query(set)
        .bind(new.0)
        .bind(new.1)
        .bind(new.2)
        .bind(new.3)
        .bind(&sid)
        .bind(slot)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    // Sin cambio de red ni cloud-init, la IP solo se apunta: el nodo no tiene nada que hacer.
    if same_net && !spec.uses_cloud_init() {
        return Ok(());
    }
    // La reserva de DHCP, antes de que el invitado pida su IP.
    sync_dhcp(s).await;
    let node = s.node_of(id).await?;
    let r = node.move_nic(&load_spec(s, id).await?, slot).await;
    if let Err(e) = r {
        sqlx::query(set)
            .bind(old.0)
            .bind(old.1)
            .bind(old.2)
            .bind(old.3)
            .bind(&sid)
            .bind(slot)
            .execute(&s.pool)
            .await?;
        sync_dhcp(s).await;
        // Pudo quedar a medias (disco cloud-init nuevo, o el nodo no contestó a tiempo).
        if let Err(e) = node.move_nic(&load_spec(s, id).await?, slot).await {
            tracing::warn!(%id, slot, "la tarjeta no volvió a su red: {e:#}");
        }
        return Err(node_error(true)(e));
    }
    Ok(())
}

#[utoipa::path(delete, path = "/api/instances/{id}/nics/{slot}", params(
    ("id" = String, Path, description = "UUID o nombre"),
    ("slot" = u8, Path, description = "1 a 7; la principal (0) no se quita"),
), responses(
    (status = 204, description = "Quitada; con la VM encendida, cuando el invitado la suelta"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "VM en pausa, o encendida y la tarjeta no se puede quitar en caliente o el invitado no la suelta"),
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
    let live = ensure_changeable(&s, id, Some(slot)).await?;
    let r = remove(&s, id, slot, live).await;
    history::record(&s, id, Some(&u), "nic_remove", &r).await;
    r?;
    sync_dhcp(&s).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(s: &AppState, id: Uuid, slot: u8, live: bool) -> Result<(), ApiError> {
    if live {
        let node = s.node_of(id).await?;
        node.unplug_nic(id, slot).await.map_err(node_error(true))?;
    }
    if !delete_row(s, id, slot).await? {
        return Err(ApiError::NotFound(format!(
            "la VM no tiene la tarjeta {slot}"
        )));
    }
    Ok(())
}
