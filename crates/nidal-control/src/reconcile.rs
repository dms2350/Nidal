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
    s.node.ensure_network(&net).await?;
    if let Err(e) = sync_dhcp(s).await {
        error!("reservas de DHCP: {e:?}");
    }
    if let Err(e) = ensure_lan_network(s).await {
        error!("red lan: {e:?}");
    }

    if let Err(e) = sync_images(s).await {
        error!("reconciliación de imágenes: {e:?}");
    }

    let project = DEFAULT_PROJECT_ID.to_string();
    let rows = sqlx::query!(
        r#"SELECT id AS "id!", desired_state AS "desired!" FROM instances WHERE project_id = ?"#,
        project
    )
    .fetch_all(&s.pool)
    .await?;
    let mut known = HashSet::new();
    for r in rows {
        let Ok(id) = Uuid::parse_str(&r.id) else {
            continue;
        };
        known.insert(id);
        let result = match from_db::<DesiredState>(&r.desired) {
            Ok(desired) => reconcile_one(s, id, desired, boot).await,
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            error!(%id, "reconciliación de la instancia: {e:?}");
        }
    }

    match s.node.list_live().await {
        Ok(live) => {
            for id in live.into_iter().filter(|id| !known.contains(id)) {
                warn!(%id, "unidad huérfana (no está en la base de datos); no se toca");
            }
        }
        Err(e) => error!("list_live: {e:#}"),
    }
    Ok(())
}

async fn reconcile_one(
    s: &AppState,
    id: Uuid,
    desired: DesiredState,
    boot: bool,
) -> Result<(), ApiError> {
    let _guard = s.locks.lock(id).await;
    let observed = s.node.observe(id).await?;
    let mut new_desired = None;
    match (desired, observed) {
        (DesiredState::Running, ObservedState::Stopped) if boot => {
            info!(%id, "autoarranque tras reiniciar");
            s.node.start(&load_spec(s, id).await?).await?;
        }
        // El invitado se apagó desde dentro (D5).
        (DesiredState::Running, ObservedState::Stopped) => {
            new_desired = Some(DesiredState::Stopped)
        }
        (_, ObservedState::Error) => warn!(%id, "la instancia está en estado de error"),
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
    Ok(())
}

/// Envía al nodo las reservas de DHCP de la red interna: una por NIC con IP asignada.
pub(crate) async fn sync_dhcp(s: &AppState) -> Result<(), ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows = sqlx::query!(
        r#"SELECT n.mac AS "mac!", n.ip AS "ip!", i.name AS "name!"
           FROM nics n JOIN instances i ON i.id = n.instance_id JOIN networks net ON net.id = n.network_id
           WHERE net.project_id = ? AND net.kind = 'nat' AND n.ip IS NOT NULL ORDER BY n.ip"#,
        project
    )
    .fetch_all(&s.pool)
    .await?;
    let hosts: Vec<DhcpHost> = rows
        .into_iter()
        .map(|r| DhcpHost {
            mac: r.mac,
            ip: r.ip,
            name: r.name,
        })
        .collect();
    s.node.set_dhcp_hosts(&hosts).await?;
    Ok(())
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use nidal_common::ImageInfo;
    use serde_json::json;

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
}
