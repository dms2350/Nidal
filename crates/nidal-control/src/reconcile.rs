//! Reconciliación: la DB refleja la realidad del host (al arrancar y cada 30 s).
//!
//! Vive en el control (escribe la DB) usando la observación del agente.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use nidal_common::{DEFAULT_PROJECT_ID, DesiredState, DhcpHost, ObservedState};
use sqlx::AssertSqlSafe;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::AppState;
use crate::api::history;
use crate::api::instances::{from_db, load_spec, lock_for_task, refresh, send_stop_plan, to_db};
use crate::auth::now;
use crate::db;
use crate::error::ApiError;

const PERIOD: Duration = Duration::from_secs(30);

/// Borra una VM a medio crear, como hace su tarea cuando falla: apagada en la lista parecería buena. Insiste
/// mientras su nodo no conteste o siga copiando.
async fn drop_unfinished(s: AppState, id: String) {
    let Ok(vm) = Uuid::parse_str(&id) else { return };
    loop {
        let _guard = s.locks.lock(vm).await;
        let gone = async {
            let node = s.node_of(vm).await.map_err(|e| anyhow::anyhow!("{e:?}"))?;
            node.delete_instance(vm).await?;
            sqlx::query("DELETE FROM instances WHERE id = ?")
                .bind(&id)
                .execute(&s.pool)
                .await?;
            anyhow::Ok(())
        };
        match gone.await {
            Ok(()) => return warn!("borrada la VM {id}: se cortó mientras se creaba"),
            Err(e) => warn!("la VM {id} se quedó a medio crear y aún no se puede borrar: {e:#}"),
        }
        drop(_guard);
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    }
}

/// Un ciclo completo. Un fallo en una instancia o imagen no corta el ciclo; un fallo de red sí.
pub async fn reconcile(s: &AppState, boot: bool) -> Result<(), ApiError> {
    if boot {
        for id in crate::tasks::unfinished_vms(&s.pool).await? {
            tokio::spawn(drop_unfinished(s.clone(), id));
        }
        let n = crate::tasks::fail_interrupted(&s.pool).await?;
        if n > 0 {
            warn!("{n} tareas interrumpidas por el reinicio");
        }
    }
    let mut net = db::default_network(&s.pool).await?;
    net.dns = s.vm_dns.clone();
    for (node_id, node) in s.all_nodes() {
        if let Err(e) = node.ensure_network(&net).await {
            // Sin la red del nodo local no se sigue; un nodo remoto caído no frena a los demás.
            if node_id == "local" {
                return Err(e.into());
            }
            error!(node = %node_id, "red por defecto: {e:#}");
        }
    }
    if let Err(e) = sync_networks(s).await {
        error!("redes internas: {e:#}");
    }
    if let Err(e) = sync_dhcp(s).await {
        error!("reservas de DHCP: {e:?}");
    }
    // Antes de encender VMs: que ninguna arranque sin su cortafuegos.
    if let Err(e) = crate::api::firewall::sync(s).await {
        error!("cortafuegos: {e:?}");
    }
    if let Err(e) = ensure_lan_network(s).await {
        error!("red lan: {e:?}");
    }

    if let Err(e) = sync_images(s).await {
        error!("reconciliación de imágenes: {e:?}");
    }

    // Solo al arrancar el host (no al reiniciar Nidal): enciende las VMs con inicio automático.
    // El host local solo arranca con el control (boot); uno remoto, en cualquier vuelta.
    let mut booted = HashSet::new();
    for (node_id, node) in s.all_nodes() {
        if node_id == "local" && !boot {
            continue;
        }
        match node.host_just_booted().await {
            Ok(true) => {
                booted.insert(node_id);
            }
            Ok(false) => {}
            Err(e) => error!(node = %node_id, "¿arrancó el host?: {e:#}"),
        }
    }
    // Un host recién arrancado no tiene montados los NFS donde están los discos de sus VMs.
    let mut unmounted = HashSet::new();
    if !booted.is_empty() {
        match crate::api::backup_stores::mount_for_vms(s, &booted).await {
            Ok(failed) => unmounted = failed,
            Err(e) => error!("almacenes de las VMs: {e:?}"),
        }
    }
    // En orden de arranque: al arrancar el host las VMs se encienden una tras otra en este orden.
    type Vm = (String, String, bool, String, bool, String, bool, u32);
    let rows: Vec<Vm> = sqlx::query_as(
        "SELECT id, desired_state, autostart, node_id, ha, store, waiting_store IS NOT NULL, start_delay FROM instances
         WHERE project_id = ? ORDER BY start_order, created_at",
    )
    .bind(DEFAULT_PROJECT_ID.to_string())
    .fetch_all(&s.pool)
    .await?;
    let mut known = HashSet::new();
    // Por nodo, su espera al arrancar más las de las VMs que van delante.
    let waits: Vec<(String, u32)> = sqlx::query_as("SELECT id, start_delay FROM nodes")
        .fetch_all(&s.pool)
        .await?;
    let mut waits: HashMap<String, u32> = waits.into_iter().collect();
    let mut queues: HashMap<String, Vec<(Uuid, u32)>> = HashMap::new();
    let booted_at = Instant::now();
    for (id, desired, autostart, node_id, ha, store, waiting, delay) in rows {
        let Ok(id) = Uuid::parse_str(&id) else {
            continue;
        };
        known.insert(id);
        let result = match from_db::<DesiredState>(&desired) {
            Ok(DesiredState::Running) if waiting && !booted.contains(&node_id) => {
                keep_waiting(s, id).await
            }
            Ok(desired)
                if (autostart || ha && desired == DesiredState::Running)
                    && unmounted.contains(&(node_id.clone(), store.clone())) =>
            {
                wait_for_store(s, id, &node_id, &store).await
            }
            Ok(_) if s.delayed.lock().unwrap().contains(&id) => keep_delayed(s, id).await,
            Ok(desired) => {
                let autostart = booted.contains(&node_id).then_some(autostart);
                if autostart == Some(true) {
                    let wait = waits.entry(node_id.clone()).or_default();
                    let mine = *wait;
                    *wait = mine.saturating_add(delay);
                    // La alta disponibilidad no espera a nadie.
                    if mine > 0 && !ha {
                        match delay_start(s, id).await {
                            Ok(true) => queues.entry(node_id).or_default().push((id, mine)),
                            Ok(false) => {}
                            Err(e) => error!(%id, "encendido con espera: {e:?}"),
                        }
                        continue;
                    }
                }
                reconcile_one(s, id, desired, boot, autostart, ha.then_some(&node_id)).await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            error!(%id, "reconciliación de la instancia: {e:?}");
        }
    }
    for queue in queues.into_values() {
        tokio::spawn(start_queue(s.clone(), booted_at, queue));
    }

    for (node_id, node) in s.all_nodes() {
        match node.list_live().await {
            Ok(live) => {
                for id in live.into_iter().filter(|id| !known.contains(id)) {
                    warn!(%id, node = %node_id, "unidad huérfana (no está en la base de datos); no se toca");
                }
            }
            Err(e) => error!(node = %node_id, "list_live: {e:#}"),
        }
    }
    Ok(())
}

async fn start(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    crate::api::instances::boot(s, &load_spec(s, id).await?).await
}

/// Apunta que la VM se encenderá cuando le toque; `false` si ya está en marcha. Si Nidal se reinicia
/// antes, la enciende al volver, como a cualquiera que deba estarlo.
async fn delay_start(s: &AppState, id: Uuid) -> Result<bool, ApiError> {
    let _guard = lock_for_task(s, id).await?;
    let off = s.node_of(id).await?.observe(id).await?.is_off();
    refresh(s, id, off.then_some(DesiredState::Running)).await?;
    if off {
        s.delayed.lock().unwrap().insert(id);
    }
    Ok(off)
}

/// Enciende una tras otra las VMs de un nodo, cada una a los segundos de `from` que le tocan.
async fn start_queue(s: AppState, from: Instant, queue: Vec<(Uuid, u32)>) {
    for (id, secs) in queue {
        tokio::time::sleep_until(from + Duration::from_secs(secs.into())).await;
        let _guard = s.locks.lock(id).await;
        info!(%id, "inicio automático tras {secs} s de espera");
        if let Err(e) = start_delayed(&s, id).await {
            error!(%id, "encendido tras la espera: {e:?}");
        }
        s.delayed.lock().unwrap().remove(&id);
    }
}

async fn start_delayed(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    // Durante la espera, el usuario pudo encenderla, apagarla, borrarla o quitarle el inicio automático.
    let valid: Option<bool> = sqlx::query_scalar(
        "SELECT autostart FROM instances WHERE id = ? AND desired_state = 'running'",
    )
    .bind(id.to_string())
    .fetch_optional(&s.pool)
    .await?;
    let Some(valid) = valid else {
        return Ok(());
    };
    if !s.node_of(id).await?.observe(id).await?.is_off() {
        return Ok(());
    }
    if !valid {
        return refresh(s, id, Some(DesiredState::Stopped)).await;
    }
    start_once(s, id).await
}

/// Está apagada porque espera su turno, no porque la apagara el invitado.
async fn keep_delayed(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    let Some(_guard) = s.locks.try_lock(id) else {
        return Ok(());
    };
    refresh(s, id, None).await
}

/// Un solo intento: si falla, consta como apagada.
async fn start_once(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    let r = start(s, id).await;
    history::record(s, id, None, "autostart", &r).await;
    let desired = if r.is_ok() {
        DesiredState::Running
    } else {
        DesiredState::Stopped
    };
    refresh(s, id, Some(desired)).await?;
    r
}

/// El host acaba de arrancar y el NFS con los discos de la VM no se pudo montar: la encenderá
/// `start_waiting` cuando se pueda (docs/fase43-plan.md).
async fn wait_for_store(
    s: &AppState,
    id: Uuid,
    node_id: &str,
    store: &str,
) -> Result<(), ApiError> {
    // Con límite: una tarea larga sobre la VM no puede parar la reconciliación de las demás.
    let _guard = lock_for_task(s, id).await?;
    if s.node_of(id).await?.observe(id).await?.is_off() {
        sqlx::query("UPDATE instances SET waiting_store = ?, desired_state = ? WHERE id = ?")
            .bind(format!("{node_id}/{store}"))
            .bind(to_db(&DesiredState::Running))
            .bind(id.to_string())
            .execute(&s.pool)
            .await?;
        let why =
            format!("el almacén {store} no está montado: la VM se encenderá sola cuando lo esté");
        warn!(%id, "{why}");
        history::record::<()>(s, id, None, "autostart", &Err(ApiError::Conflict(why))).await;
    }
    refresh(s, id, None).await
}

/// ¿Sigue valiendo la espera? No si la VM cambió de nodo o de almacén, o ya no se enciende sola.
/// Encenderla borra `waiting_store`; apagarla cambia el estado deseado.
const STILL_WAITING: &str = "waiting_store = node_id || '/' || store AND (autostart = 1 OR ha = 1)";

/// Una VM que espera a su almacén está apagada, pero no la apagó el invitado.
async fn keep_waiting(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    let Some(_guard) = s.locks.try_lock(id) else {
        return Ok(());
    };
    let valid: Option<bool> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT {STILL_WAITING} FROM instances
         WHERE id = ? AND waiting_store IS NOT NULL AND desired_state = 'running'"
    )))
    .bind(id.to_string())
    .fetch_optional(&s.pool)
    .await?;
    refresh(
        s,
        id,
        (valid == Some(false)).then_some(DesiredState::Stopped),
    )
    .await
}

/// Enciende, en orden de arranque, las VMs que esperaban a un almacén que ya está montado.
/// `unmounted`: los que siguen sin estarlo, de `mount_all`.
async fn start_waiting(
    s: &AppState,
    unmounted: &HashSet<(String, String)>,
) -> Result<(), ApiError> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT id, node_id, store FROM instances
         WHERE project_id = ? AND desired_state = 'running' AND {STILL_WAITING}
         ORDER BY start_order, created_at"
    )))
    .bind(DEFAULT_PROJECT_ID.to_string())
    .fetch_all(&s.pool)
    .await?;
    for (sid, node_id, store) in rows {
        // De las VMs HA de un nodo que no responde se ocupa la recuperación.
        if s.down.since(&node_id).is_some() || unmounted.contains(&(node_id, store)) {
            continue;
        }
        let Ok(id) = Uuid::parse_str(&sid) else {
            continue;
        };
        if let Err(e) = start_one_waiting(s, id).await {
            error!(%id, "encendido tras esperar al almacén: {e:?}");
        }
    }
    Ok(())
}

async fn start_one_waiting(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    // Ocupada: en la siguiente vuelta.
    let Some(_guard) = s.locks.try_lock(id) else {
        return Ok(());
    };
    // Mientras se encendían las anteriores, el usuario pudo apagarla o moverla.
    let valid: bool = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT 1 FROM instances
         WHERE id = ? AND desired_state = 'running' AND {STILL_WAITING})"
    )))
    .bind(id.to_string())
    .fetch_one(&s.pool)
    .await?;
    if !valid || !s.node_of(id).await?.observe(id).await?.is_off() {
        return Ok(());
    }
    info!(%id, "el almacén de la VM ya responde: inicio automático");
    // Si falla ahora, no es por el almacén.
    start_once(s, id).await
}

/// `autostart`: `Some` solo si el host acaba de arrancar (si la VM tiene inicio automático).
/// `ha_node`: el nodo de la VM, si tiene alta disponibilidad.
async fn reconcile_one(
    s: &AppState,
    id: Uuid,
    desired: DesiredState,
    boot: bool,
    autostart: Option<bool>,
    ha_node: Option<&String>,
) -> Result<(), ApiError> {
    // Una VM ocupada (copia en caliente, instantánea...) tiene el QMP en uso y se vería en error:
    // se mira en la siguiente vuelta.
    let Some(_guard) = s.locks.try_lock(id) else {
        return Ok(());
    };
    let observed = s.node_of(id).await?.observe(id).await?;
    let mut new_desired = None;
    match (desired, observed, autostart) {
        // El nodo contesta pero el latido aún no lo sabe: no está claro quién la apagó.
        (DesiredState::Running, ObservedState::Stopped, _)
            if ha_node.is_some_and(|n| s.down.since(n).is_some()) =>
        {
            return Ok(());
        }
        // La apagó el autocerco (o cayó con su nodo) y nadie la encendió en otro.
        (DesiredState::Running, ObservedState::Stopped, _)
            if ha_node.is_some_and(|n| s.down.fenced(n)) =>
        {
            info!(%id, "el nodo de la VM HA ha vuelto: se enciende otra vez");
            let r = start(s, id).await;
            history::record(s, id, None, "ha_recover", &r).await;
            r?;
        }
        // Una hibernada sigue donde estaba.
        (_, ObservedState::Stopped | ObservedState::Hibernated, Some(true)) => {
            info!(%id, "inicio automático al arrancar el host");
            return start_once(s, id).await;
        }
        // Sin inicio automático se queda apagada aunque estuviera encendida antes del reinicio.
        (DesiredState::Running, ObservedState::Stopped, Some(false)) => {
            new_desired = Some(DesiredState::Stopped)
        }
        // Nidal se reinició y la VM cayó mientras: vuelve a como estaba.
        (DesiredState::Running, ObservedState::Stopped, None) if boot => {
            info!(%id, "autoarranque tras reiniciar Nidal");
            return start_once(s, id).await;
        }
        // El invitado se apagó desde dentro (D5).
        (DesiredState::Running, ObservedState::Stopped, None) => {
            history::record(s, id, None, "guest_shutdown", &Ok::<(), ApiError>(())).await;
            new_desired = Some(DesiredState::Stopped)
        }
        // Nidal se reinició mientras hibernaba.
        (DesiredState::Running, ObservedState::Hibernated, _) => {
            new_desired = Some(DesiredState::Stopped)
        }
        (_, ObservedState::Error, _) => warn!(%id, "la instancia está en estado de error"),
        _ => {}
    }
    if boot && !observed.is_off() {
        send_stop_plan(s, id).await;
    }
    refresh(s, id, new_desired).await
}

/// Mismo UUID siempre: la red `lan` se crea sola en cuanto el host tiene el bridge.
const LAN_NETWORK_ID: &str = "00000000-0000-0000-0000-000000000003";

/// Registra la red `lan` (modo puente) si el bridge de la red física existe. No la borra si
/// desaparece: puede haber VMs que la usan; la lista de redes la marca como no disponible.
async fn ensure_lan_network(s: &AppState) -> Result<(), ApiError> {
    if !s.node.bridge_exists(&s.lan_bridge).await? {
        return Ok(());
    }
    let project = DEFAULT_PROJECT_ID.to_string();
    sqlx::query!(
        "INSERT INTO networks (id, project_id, name, bridge, cidr, gateway, kind)
         VALUES (?, ?, 'lan', ?, '', '', 'bridge')
         ON CONFLICT (project_id, name) DO UPDATE SET bridge = excluded.bridge",
        LAN_NETWORK_ID,
        project,
        s.lan_bridge
    )
    .execute(&s.pool)
    .await?;
    // Las VLANs van sobre el mismo puente.
    sqlx::query("UPDATE networks SET bridge = ? || '.' || vlan WHERE vlan IS NOT NULL")
        .bind(&s.lan_bridge)
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// Deja en cada nodo las redes internas creadas además de `default`. Solo se devuelve el error del nodo
/// local; los demás nodos lo reintentan en la siguiente vuelta.
pub(crate) async fn sync_networks(s: &AppState) -> anyhow::Result<()> {
    // Una lista leída antes de crear una red la quitaría de los nodos si llegara después.
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = LOCK.lock().await;
    let mut nets = db::extra_nat_networks(&s.pool).await?;
    for n in &mut nets {
        n.dns = s.vm_dns.clone();
    }
    let mut result = Ok(());
    for (node_id, node) in s.all_nodes() {
        match node.sync_networks(&nets).await {
            Err(e) if node_id == "local" => result = Err(e),
            // Un nodo anterior a la v0.30 rechaza la orden: sin redes que crear, da igual.
            Err(e) if nets.is_empty() => tracing::debug!(node = %node_id, "redes internas: {e:#}"),
            Err(e) => error!(node = %node_id, "redes internas: {e:#}"),
            Ok(()) => {}
        }
    }
    result
}

/// Envía a cada nodo las reservas de DHCP de la red interna de sus VMs: una por NIC con IP.
/// Un nodo que falla no impide enviar a los demás; se devuelve el último error.
pub(crate) async fn sync_dhcp(s: &AppState) -> Result<(), ApiError> {
    // Como en `sync_networks`: una lista leída antes de crear una VM le quitaría la reserva.
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = LOCK.lock().await;
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT i.node_id, n.mac, n.ip, i.name
           FROM nics n JOIN instances i ON i.id = n.instance_id JOIN networks net ON net.id = n.network_id
           WHERE net.project_id = ? AND net.kind = 'nat' AND n.ip IS NOT NULL ORDER BY n.ip",
    )
    .bind(project)
    .fetch_all(&s.pool)
    .await?;
    let mut result = Ok(());
    for (node_id, node) in s.all_nodes() {
        let hosts: Vec<DhcpHost> = rows
            .iter()
            .filter(|r| r.0 == node_id)
            .map(|(_, mac, ip, name)| DhcpHost {
                mac: mac.clone(),
                ip: ip.clone(),
                name: name.clone(),
            })
            .collect();
        if let Err(e) = node.set_dhcp_hosts(&hosts).await {
            result = Err(ApiError::from(e));
        }
    }
    result
}

/// Upsert de las imágenes del disco; borra las que ya no existen y ninguna instancia usa.
pub(crate) async fn sync_images(s: &AppState) -> Result<(), ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let on_disk = s.node.list_images().await?;
    let t = now();
    for img in &on_disk {
        let (id, path, size) = (
            Uuid::new_v4().to_string(),
            img.path.to_string_lossy().into_owned(),
            img.size_bytes as i64,
        );
        let format = to_db(&img.format);
        sqlx::query!(
            "INSERT INTO images (id, project_id, name, format, path, size_bytes, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (project_id, name) DO UPDATE SET path = excluded.path, size_bytes = excluded.size_bytes",
            id, project, img.name, format, path, size, t
        )
        .execute(&s.pool)
        .await?;
    }
    let names: HashSet<&str> = on_disk.iter().map(|i| i.name.as_str()).collect();
    let registered = sqlx::query!(
        r#"SELECT id AS "id!", name AS "name!" FROM images WHERE project_id = ?"#,
        project
    )
    .fetch_all(&s.pool)
    .await?;
    for r in registered
        .into_iter()
        .filter(|r| !names.contains(r.name.as_str()))
    {
        sqlx::query!(
            "DELETE FROM images WHERE id = ? AND id NOT IN (SELECT image_id FROM instances)
               AND id NOT IN (SELECT cdrom0_image_id FROM instances WHERE cdrom0_image_id IS NOT NULL)
               AND id NOT IN (SELECT cdrom1_image_id FROM instances WHERE cdrom1_image_id IS NOT NULL)",
            r.id
        )
        .execute(&s.pool)
        .await?;
    }
    Ok(())
}

pub fn spawn_periodic(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + PERIOD, PERIOD);
        loop {
            tick.tick().await;
            if let Err(e) = reconcile(&state, false).await {
                error!("reconciliación periódica: {e:?}");
            }
        }
    })
}

/// Los almacenes van aparte: uno que no responde tarda hasta un minuto por nodo, y no debe retrasar
/// el arranque de Nidal ni el estado de las VMs. Al montarse uno, se encienden las VMs que lo esperaban.
pub fn spawn_stores(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let r = match crate::api::backup_stores::mount_all(&state).await {
                Ok(unmounted) => start_waiting(&state, &unmounted).await,
                Err(e) => Err(e),
            };
            if let Err(e) = r {
                error!("almacenes: {e:?}");
            }
            let _ = tokio::time::timeout(PERIOD, state.stores_changed.notified()).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::Ordering::SeqCst;

    use nidal_common::ImageInfo;
    use serde_json::{Value, json};

    use super::*;
    use crate::testutil::{TEST_KEY, TestApp};

    async fn create(app: &TestApp, name: &str) -> Uuid {
        let body = json!({"name": name, "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        let (_, v) = app.call("POST", "/api/instances", Some(body)).await;
        v["id"].as_str().unwrap().parse().unwrap()
    }

    async fn states(app: &TestApp, id: Uuid) -> (String, String) {
        let (_, v) = app.call("GET", &format!("/api/instances/{id}"), None).await;
        (
            v["desired_state"].as_str().unwrap().into(),
            v["observed_state"].as_str().unwrap().into(),
        )
    }

    #[tokio::test]
    async fn boot_restarts_vms_that_should_run() {
        let app = TestApp::new().await;
        let id = create(&app, "web").await;
        app.node.set_state(id, ObservedState::Stopped); // el host se reinició
        reconcile(&app.state, true).await.unwrap();
        assert_eq!(states(&app, id).await, ("running".into(), "running".into()));
    }

    #[tokio::test]
    async fn periodic_treats_guest_shutdown_as_desired_stopped() {
        let app = TestApp::new().await;
        let id = create(&app, "web").await;
        app.node.set_state(id, ObservedState::Stopped);
        reconcile(&app.state, false).await.unwrap();
        assert_eq!(states(&app, id).await, ("stopped".into(), "stopped".into()));
        assert!(
            app.node.calls().iter().filter(|c| *c == "start").count() == 1,
            "solo el arranque del alta: la reconciliación no debe arrancar"
        );
    }

    /// Un inicio automático que falla deja la VM apagada, con su motivo; no la apagó el invitado.
    #[tokio::test]
    async fn a_failed_autostart_is_not_a_guest_shutdown() {
        for host_booted in [true, false] {
            let app = TestApp::new().await;
            let id = create(&app, "web").await;
            let url = format!("/api/instances/{id}");
            app.call("PATCH", &url, Some(json!({"autostart": true})))
                .await;
            app.node.set_state(id, ObservedState::Stopped);
            app.node.no_kvm.store(true, SeqCst);
            app.node.host_booted.store(host_booted, SeqCst);
            // Al arrancar el host, y al reiniciarse solo Nidal.
            reconcile(&app.state, true).await.unwrap();
            assert_eq!(states(&app, id).await, ("stopped".into(), "stopped".into()));
            reconcile(&app.state, false).await.unwrap();
            let (_, ev) = app.call("GET", &format!("{url}/events"), None).await;
            assert!(!ev.to_string().contains("guest_shutdown"), "{ev}");
            let failed = ev
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["action"] == "autostart");
            assert!(failed.unwrap().to_string().contains("SVM"), "{ev}");
            // Y a mano dice lo mismo, no «error interno».
            let (st, v) = app.call("POST", &format!("{url}/start"), None).await;
            assert_eq!(st, axum::http::StatusCode::CONFLICT);
            assert!(v["error"].as_str().unwrap().contains("VT-x"), "{v}");
        }
    }

    #[tokio::test]
    async fn observed_state_follows_the_node() {
        let app = TestApp::new().await;
        let id = create(&app, "web").await;
        app.node.set_state(id, ObservedState::Paused);
        reconcile(&app.state, false).await.unwrap();
        assert_eq!(states(&app, id).await, ("running".into(), "paused".into()));
        app.node.set_state(id, ObservedState::Error);
        reconcile(&app.state, false).await.unwrap();
        assert_eq!(states(&app, id).await, ("running".into(), "error".into()));
    }

    /// Con la VM ocupada (una copia en caliente usa el QMP) no se mira: se vería en error.
    #[tokio::test]
    async fn a_busy_vm_is_left_for_the_next_round() {
        let app = TestApp::new().await;
        let id = create(&app, "web").await;
        let guard = app.state.locks.lock(id).await;
        app.node.set_state(id, ObservedState::Error);
        reconcile(&app.state, false).await.unwrap();
        assert_eq!(states(&app, id).await, ("running".into(), "running".into()));
        drop(guard);
        reconcile(&app.state, false).await.unwrap();
        assert_eq!(states(&app, id).await, ("running".into(), "error".into()));
    }

    #[tokio::test]
    async fn orphans_are_not_killed_and_failures_do_not_stop_the_cycle() {
        let app = TestApp::new().await;
        let (a, b) = (create(&app, "a").await, create(&app, "b").await);
        let orphan = Uuid::new_v4();
        app.node.set_state(orphan, ObservedState::Running);
        app.node.set_state(a, ObservedState::Stopped);
        app.node.set_state(b, ObservedState::Stopped);
        app.node
            .fail_start
            .store(true, std::sync::atomic::Ordering::SeqCst);
        reconcile(&app.state, true).await.unwrap(); // `start` falla en ambas, el ciclo termina
        assert_eq!(app.node.observe_state(orphan), ObservedState::Running);
        assert!(!app.node.calls().contains(&"destroy".to_owned()));
    }

    #[tokio::test]
    async fn new_and_removed_images_are_synced() {
        let app = TestApp::new().await;
        // debian-13 desaparece del disco
        app.node.images.lock().unwrap().clear();
        app.node.images.lock().unwrap().push(ImageInfo {
            name: "ubuntu-24".into(),
            path: PathBuf::from("/x/ubuntu-24.qcow2"),
            size_bytes: 5,
            format: nidal_common::ImageFormat::Qcow2,
        });
        reconcile(&app.state, true).await.unwrap();
        let (_, v) = app.call("GET", "/api/images", None).await;
        let names: Vec<&str> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["name"].as_str().unwrap())
            .collect();
        // debian-13 (sembrada en la DB) ya no está en disco y nadie la usa: se borra.
        assert_eq!(names, vec!["ubuntu-24"]);
    }

    /// Nidal se reinició mientras hibernaba: consta como apagada. Al arrancar el host, el inicio
    /// automático la deja donde estaba.
    #[tokio::test]
    async fn a_hibernated_vm_is_off_until_the_host_boots() {
        let app = TestApp::new().await;
        let id = create(&app, "web").await;
        app.node.set_state(id, ObservedState::Hibernated);
        reconcile(&app.state, true).await.unwrap();
        let off = ("stopped".to_owned(), "hibernated".to_owned());
        assert_eq!(states(&app, id).await, off);
        reconcile(&app.state, true).await.unwrap();
        assert_eq!(states(&app, id).await, off);

        app.node.host_booted.store(true, SeqCst);
        reconcile(&app.state, true).await.unwrap();
        assert_eq!(states(&app, id).await, ("running".into(), "running".into()));
        assert!(app.node.calls().contains(&"wake".to_owned()));
    }

    #[tokio::test]
    async fn images_in_use_are_kept() {
        let app = TestApp::new().await;
        create(&app, "web").await;
        reconcile(&app.state, true).await.unwrap();
        let (_, v) = app.call("GET", "/api/images", None).await;
        assert_eq!(v[0]["name"], "debian-13");
    }

    /// Al arrancar el host sus NFS no están montados: antes de encender una VM hace falta el suyo.
    /// Los demás almacenes no se tocan, que uno que no responda no retrase el arranque de Nidal.
    #[tokio::test]
    async fn host_boot_mounts_the_store_of_a_vm_before_starting_it() {
        let app = TestApp::new().await;
        for name in ["nas", "copias"] {
            let store = json!({"name": name, "server": "nas.lan", "export": "/srv"});
            app.call("POST", "/api/backup-stores", Some(store)).await;
        }
        let id = create(&app, "web").await;
        sqlx::query("UPDATE instances SET store = 'nas'")
            .execute(&app.pool)
            .await
            .unwrap();
        app.node.set_state(id, ObservedState::Stopped);
        app.node
            .host_booted
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let before = app.node.calls().len();
        reconcile(&app.state, true).await.unwrap();
        let calls = app.node.calls().split_off(before);
        let at = |what: &str| calls.iter().position(|c| c.starts_with(what));
        let (mount, start) = (at("mount_backup_store nas"), at("start"));
        assert!(mount.is_some() && mount < start, "{calls:?}");
        assert_eq!(at("mount_backup_store copias"), None, "{calls:?}");
    }

    /// VMs con los discos en `nas`, en un host que acaba de arrancar antes que el NAS.
    async fn booted_before_the_nas(names: &[&str]) -> (TestApp, Vec<Uuid>) {
        let app = TestApp::new().await;
        let store = json!({"name": "nas", "server": "nas.lan", "export": "/srv"});
        app.call("POST", "/api/backup-stores", Some(store)).await;
        let mut ids = vec![];
        for name in names {
            let id = create(&app, name).await;
            app.node.set_state(id, ObservedState::Stopped);
            ids.push(id);
        }
        sqlx::query("UPDATE instances SET store = 'nas'")
            .execute(&app.pool)
            .await
            .unwrap();
        app.node.started.lock().unwrap().clear();
        app.node.host_booted.store(true, SeqCst);
        app.node.fail_mount.store(true, SeqCst);
        (app, ids)
    }

    /// Una vuelta del bucle de los almacenes.
    async fn stores_round(app: &TestApp) {
        let unmounted = crate::api::backup_stores::mount_all(&app.state)
            .await
            .unwrap();
        start_waiting(&app.state, &unmounted).await.unwrap();
    }

    fn started(app: &TestApp) -> Vec<String> {
        app.node.started.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn vms_wait_for_a_nas_that_boots_after_the_host() {
        let (app, ids) = booted_before_the_nas(&["a", "b", "off"]).await;
        for (name, body) in [
            ("a", json!({"start_order": 2})),
            ("b", json!({"start_order": 1})),
            ("off", json!({"autostart": false})),
        ] {
            app.call("PATCH", &format!("/api/instances/{name}"), Some(body))
                .await;
        }
        reconcile(&app.state, true).await.unwrap();
        // Varias vueltas, y un reinicio de Nidal entre medias: siguen esperando.
        for boot in [false, true, false] {
            stores_round(&app).await;
            reconcile(&app.state, boot).await.unwrap();
        }
        assert!(started(&app).is_empty());
        assert_eq!(
            states(&app, ids[0]).await,
            ("running".into(), "stopped".into())
        );
        assert_eq!(
            states(&app, ids[2]).await,
            ("stopped".into(), "stopped".into())
        );
        app.node.fail_mount.store(false, SeqCst);
        stores_round(&app).await;
        stores_round(&app).await;
        assert_eq!(started(&app), ["b", "a"]);
        let (_, ev) = app.call("GET", "/api/instances/a/events", None).await;
        let errors: Vec<_> = ev
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["action"] == "autostart")
            .map(|e| e["error"].is_string())
            .collect();
        assert_eq!(
            errors,
            [false, true],
            "una entrada al esperar y otra al encender: {ev}"
        );
        // Ya no espera: un apagado desde dentro se respeta.
        app.node.set_state(ids[0], ObservedState::Stopped);
        reconcile(&app.state, false).await.unwrap();
        stores_round(&app).await;
        assert_eq!(
            states(&app, ids[0]).await,
            ("stopped".into(), "stopped".into())
        );
        assert_eq!(started(&app).len(), 2);
    }

    #[tokio::test]
    async fn a_waiting_vm_is_not_started_if_the_user_changed_it() {
        let (app, ids) = booted_before_the_nas(&["stopped", "manual", "moved", "failed"]).await;
        reconcile(&app.state, true).await.unwrap();
        app.call("POST", "/api/instances/stopped/stop", None).await;
        app.call(
            "PATCH",
            "/api/instances/manual",
            Some(json!({"autostart": false})),
        )
        .await;
        sqlx::query("UPDATE instances SET store = 'local' WHERE name = 'moved'")
            .execute(&app.pool)
            .await
            .unwrap();
        app.node.fail_mount.store(false, SeqCst);
        // La que sí se intenta falla por otra causa: no se repite.
        app.node.fail_start.store(true, SeqCst);
        stores_round(&app).await;
        app.node.fail_start.store(false, SeqCst);
        reconcile(&app.state, false).await.unwrap();
        stores_round(&app).await;
        assert!(started(&app).is_empty(), "{:?}", started(&app));
        for id in ids {
            assert_eq!(states(&app, id).await, ("stopped".into(), "stopped".into()));
        }
        let (_, ev) = app.call("GET", "/api/instances/moved/events", None).await;
        assert!(!ev.to_string().contains("guest_shutdown"), "{ev}");
    }

    /// `a` pide esperar 1 s tras ella: `b` y `c` se encienden después, sin que una vuelta de la
    /// reconciliación las dé por apagadas; `off`, que se apagó durante la espera, no.
    #[tokio::test]
    async fn vms_wait_their_turn_after_a_host_boot() {
        let app = TestApp::new().await;
        for (i, name) in ["a", "b", "c", "off", "manual"].into_iter().enumerate() {
            let id = create(&app, name).await;
            app.node.set_state(id, ObservedState::Stopped);
            let body = json!({"start_order": i, "start_delay": u8::from(name == "a")});
            app.call("PATCH", &format!("/api/instances/{name}"), Some(body))
                .await;
        }
        app.node.started.lock().unwrap().clear();
        app.node.host_booted.store(true, SeqCst);
        reconcile(&app.state, true).await.unwrap();
        assert_eq!(started(&app), ["a"]);
        reconcile(&app.state, false).await.unwrap();
        let (_, b) = app.call("GET", "/api/instances/b", None).await;
        assert_eq!(
            (&b["desired_state"], &b["observed_state"]),
            (&json!("running"), &json!("stopped"))
        );
        app.call("POST", "/api/instances/off/stop", None).await;
        let off = json!({"autostart": false});
        app.call("PATCH", "/api/instances/manual", Some(off)).await;
        for _ in 0..100 {
            if app.state.delayed.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(started(&app), ["a", "b", "c"]);
        reconcile(&app.state, false).await.unwrap();
        for (name, state) in [("b", "running"), ("off", "stopped"), ("manual", "stopped")] {
            let (_, v) = app
                .call("GET", &format!("/api/instances/{name}"), None)
                .await;
            assert_eq!(
                (&v["desired_state"], &v["observed_state"]),
                (&json!(state), &json!(state)),
                "{name}"
            );
        }
        let (_, ev) = app.call("GET", "/api/instances/manual/events", None).await;
        assert!(!ev.to_string().contains("guest_shutdown"), "{ev}");
    }

    #[tokio::test]
    async fn a_node_waits_before_its_first_vm() {
        let app = TestApp::new().await;
        let id = create(&app, "a").await;
        app.node.set_state(id, ObservedState::Stopped);
        let options = json!({"start_delay": 1, "wol_mac": ""});
        app.call("PUT", "/api/nodes/local/options", Some(options))
            .await;
        app.node.started.lock().unwrap().clear();
        app.node.host_booted.store(true, SeqCst);
        reconcile(&app.state, true).await.unwrap();
        assert!(started(&app).is_empty(), "aún no le toca");
        for _ in 0..100 {
            if app.state.delayed.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(started(&app), ["a"]);
    }

    #[tokio::test]
    async fn host_boot_starts_autostart_vms_in_order_and_leaves_the_rest_off() {
        let app = TestApp::new().await;
        let (a, b, c) = (
            create(&app, "a").await,
            create(&app, "b").await,
            create(&app, "c").await,
        );
        // b antes que a; c sin inicio automático aunque estaba encendida.
        app.call("PATCH", "/api/instances/b", Some(json!({"start_order": 1})))
            .await;
        app.call("PATCH", "/api/instances/a", Some(json!({"start_order": 2})))
            .await;
        app.call(
            "PATCH",
            "/api/instances/c",
            Some(json!({"autostart": false})),
        )
        .await;
        for id in [a, b, c] {
            app.node.set_state(id, ObservedState::Stopped); // el host se reinició
        }
        app.node.started.lock().unwrap().clear();
        app.node
            .host_booted
            .store(true, std::sync::atomic::Ordering::SeqCst);
        reconcile(&app.state, true).await.unwrap();
        assert_eq!(*app.node.started.lock().unwrap(), ["b", "a"]);
        assert_eq!(states(&app, c).await, ("stopped".into(), "stopped".into()));
        let (_, ev) = app.call("GET", "/api/instances/a/events", None).await;
        assert_eq!(ev[0]["action"], "autostart");
        assert_eq!(ev[0]["user"], Value::Null);
    }
}
