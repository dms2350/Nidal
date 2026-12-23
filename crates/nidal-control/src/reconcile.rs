//! Reconciliación: la DB refleja la realidad del host (al arrancar y cada 30 s).
//!
//! Vive en el control (escribe la DB) usando la observación del agente.

use std::collections::HashSet;
use std::time::Duration;

use nidal_common::{DEFAULT_PROJECT_ID, DesiredState, DhcpHost, ObservedState};
use tokio::task::JoinHandle;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::AppState;
use crate::api::history;
use crate::api::instances::{from_db, load_spec, refresh, to_db};
use crate::auth::now;
use crate::db;
use crate::error::ApiError;

const PERIOD: Duration = Duration::from_secs(30);

/// Un ciclo completo. Un fallo en una instancia o imagen no corta el ciclo; un fallo de red sí.
pub async fn reconcile(s: &AppState, boot: bool) -> Result<(), ApiError> {
    if boot {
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
    if !booted.is_empty()
        && let Err(e) = crate::api::backup_stores::mount_for_vms(s, &booted).await
    {
        error!("almacenes de las VMs: {e:?}");
    }
    // En orden de arranque: al arrancar el host las VMs se encienden una tras otra en este orden.
    let rows: Vec<(String, String, bool, String, bool)> = sqlx::query_as(
        "SELECT id, desired_state, autostart, node_id, ha FROM instances
         WHERE project_id = ? ORDER BY start_order, created_at",
    )
    .bind(DEFAULT_PROJECT_ID.to_string())
    .fetch_all(&s.pool)
    .await?;
    let mut known = HashSet::new();
    for (id, desired, autostart, node_id, ha) in rows {
        let Ok(id) = Uuid::parse_str(&id) else {
            continue;
        };
        known.insert(id);
        let result = match from_db::<DesiredState>(&desired) {
            Ok(desired) => {
                let autostart = booted.contains(&node_id).then_some(autostart);
                reconcile_one(s, id, desired, boot, autostart, ha.then_some(&node_id)).await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            error!(%id, "reconciliación de la instancia: {e:?}");
        }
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
        (_, ObservedState::Stopped, Some(true)) => {
            info!(%id, "inicio automático al arrancar el host");
            let r = start(s, id).await;
            history::record(s, id, None, "autostart", &r).await;
            r?;
            new_desired = Some(DesiredState::Running);
        }
        // Sin inicio automático se queda apagada aunque estuviera encendida antes del reinicio.
        (DesiredState::Running, ObservedState::Stopped, Some(false)) => {
            new_desired = Some(DesiredState::Stopped)
        }
        // Nidal se reinició y la VM cayó mientras: vuelve a como estaba.
        (DesiredState::Running, ObservedState::Stopped, None) if boot => {
            info!(%id, "autoarranque tras reiniciar Nidal");
            let r = start(s, id).await;
            history::record(s, id, None, "autostart", &r).await;
            r?;
        }
        // El invitado se apagó desde dentro (D5).
        (DesiredState::Running, ObservedState::Stopped, None) => {
            history::record(s, id, None, "guest_shutdown", &Ok::<(), ApiError>(())).await;
            new_desired = Some(DesiredState::Stopped)
        }
        (_, ObservedState::Error, _) => warn!(%id, "la instancia está en estado de error"),
        _ => {}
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
/// el arranque de Nidal ni el estado de las VMs.
pub fn spawn_stores(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            if let Err(e) = crate::api::backup_stores::mount_all(&state).await {
                error!("almacenes de copias: {e:?}");
            }
            tokio::time::sleep(PERIOD).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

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
