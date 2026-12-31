//! Alta disponibilidad (v0.9, `docs/fase9-plan.md`): latido a los nodos remotos.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use nidal_common::{DesiredState, NodeApi, WatchdogState};
use tokio::task::JoinHandle;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::api::ha_rules::{self, HaRuleKind};
use crate::api::instances::{boot, load_spec, to_db};
use crate::api::{history, notify, replicas};
use crate::auth::now;
use crate::error::ApiError;
use crate::{AppState, tasks};

/// Cada cuánto se llama a cada nodo remoto (D4). Muy por debajo del autocerco del agente (60 s).
const BEAT: Duration = Duration::from_secs(10);
/// Una llamada más lenta cuenta como fallo.
pub(crate) const BEAT_TIMEOUT: Duration = Duration::from_secs(5);
/// Silencio con el que se avisa de un nodo caído: el del autocerco. Reiniciar o actualizar su
/// agente tarda menos.
const ALERT_AFTER: i64 = 60;

/// Silencio a partir del cual el nodo pudo cercarse: 60 s desde el último contacto, y el latido tarda
/// hasta 15 en notar el corte.
const FENCED_AFTER: i64 = 45;
/// Plazo, desde que el nodo vuelve, para encenderle las VMs HA que apagó el autocerco.
const RESTART_WITHIN: i64 = 300;

/// Poco espacio libre: menos de la décima parte del disco o de la RAM, sin pasar de estos topes.
const LOW_DISK_MAX: u64 = 20 << 30;
const LOW_MEMORY_MAX: u64 = 1 << 30;

/// ¿Queda poco? Una vez avisado (`was`), hace falta la mitad más para darlo por resuelto.
fn is_low(total: u64, free: u64, max: u64, was: bool) -> bool {
    let limit = (total / 10).min(max);
    free < if was { limit + limit / 2 } else { limit }
}

/// Nodos que no responden: id → desde cuándo (segundos Unix); sin entrada, en línea.
#[derive(Default)]
pub struct Down(
    Mutex<HashMap<String, i64>>,
    /// Último intento de recuperar cada VM (segundos Unix).
    Mutex<HashMap<Uuid, i64>>,
    /// Problemas de cada nodo, ya avisados: (nodo, `node_down`,
    /// `watchdog_failed`, `kvm_missing`, `disk_low`, `pool_low` o `memory_low`).
    Mutex<HashSet<(String, &'static str)>>,
    /// Nodos que volvieron tras un silencio en el que pudo saltar su autocerco: id → cuándo.
    Mutex<HashMap<String, i64>>,
    /// Turno para recuperar las VMs con reglas de ir juntas o separadas: cada una mira dónde quedaron las otras.
    tokio::sync::Mutex<()>,
);

impl Down {
    pub fn since(&self, node: &str) -> Option<i64> {
        self.0.lock().unwrap().get(node).copied()
    }

    /// ¿Pudo el autocerco del nodo apagar sus VMs HA hace poco?
    pub(crate) fn fenced(&self, node: &str) -> bool {
        let back = self.3.lock().unwrap().get(node).copied();
        back.is_some_and(|at| now() - at < RESTART_WITHIN)
    }

    #[cfg(test)]
    pub(crate) fn set_for_test(&self, node: &str, since: i64) {
        self.0.lock().unwrap().insert(node.to_owned(), since);
    }

    /// ¿Tiene el nodo el problema `problem`?
    pub fn has(&self, node: &str, problem: &'static str) -> bool {
        self.2.lock().unwrap().contains(&(node.to_owned(), problem))
    }
}

/// Una vuelta del latido, a todos los nodos a la vez: uno atascado no puede dejar a los demás sin
/// noticias del control, porque apagarían sus VMs HA.
pub async fn beat(s: &AppState) {
    let nodes = s.all_nodes().into_iter();
    let beats = nodes.map(|(id, node)| async move { beat_one(s, &id, node.as_ref()).await });
    futures_util::future::join_all(beats).await;
}

/// El nodo local es el propio control: nunca se da por caído.
async fn beat_one(s: &AppState, id: &str, node: &dyn NodeApi) {
    if id == "local" {
        return alert(s, id, node).await;
    }
    let ok = matches!(
        tokio::time::timeout(BEAT_TIMEOUT, node.list_live()).await,
        Ok(Ok(_))
    );
    {
        let mut down = s.down.0.lock().unwrap();
        match (ok, down.get(id).copied()) {
            (true, Some(since)) => {
                if now() - since >= FENCED_AFTER {
                    s.down.3.lock().unwrap().insert(id.to_owned(), now());
                }
                down.remove(id);
                info!(node = %id, "el nodo vuelve a responder");
            }
            (false, None) => {
                down.insert(id.to_owned(), now());
                warn!(node = %id, "el nodo no responde");
            }
            _ => {}
        }
    }
    alert(s, id, node).await;
    if ok {
        cleanup(s, id, node).await;
    }
}

/// Apunta los problemas del nodo (no responde, su watchdog no se puede usar, le queda poco disco o
/// poca memoria) y avisa una vez de cada uno, y otra al arreglarse.
async fn alert(s: &AppState, id: &str, node: &dyn NodeApi) {
    let gib = |n: u64| format!("{:.1} GB", n as f64 / (1u64 << 30) as f64);
    let mut problems = Vec::new();
    let (mut disk, mut memory, mut pool) = (0, 0, String::new());
    match s.down.since(id) {
        Some(since) if now() - since >= ALERT_AFTER => problems.push(("node_down", true)),
        Some(_) => {}
        None => {
            problems.push(("node_down", false));
            // Si no contesta, su watchdog se queda como estaba.
            if let Ok(Ok(info)) = tokio::time::timeout(BEAT_TIMEOUT, node.host_info()).await {
                let failed = info.watchdog == Some(WatchdogState::Failed);
                problems.push(("watchdog_failed", failed));
                // Un agente que no lo dice, sigue como estaba.
                problems.extend(info.kvm.map(|has| ("kvm_missing", !has)));
                let was = s.down.has(id, "pool_low");
                let mut pools = info.thin_pools.into_iter();
                let low = pools.find(|p| is_low(p.size, p.free, LOW_DISK_MAX, was));
                problems.push(("pool_low", low.is_some()));
                if let Some(p) = low {
                    pool = format!("{} libres en el pool {}", gib(p.free), p.name);
                }
            }
            if let Ok(Ok(h)) = tokio::time::timeout(BEAT_TIMEOUT, node.host_sample()).await {
                (disk, memory) = (h.disk_available, h.mem_available);
                let was = s.down.has(id, "disk_low");
                let low = is_low(h.disk_total, disk, LOW_DISK_MAX, was);
                problems.push(("disk_low", low));
                let was = s.down.has(id, "memory_low");
                let low = is_low(h.mem_total, memory, LOW_MEMORY_MAX, was);
                problems.push(("memory_low", low));
            }
        }
    }
    for (problem, on) in problems {
        let key = (id.to_owned(), problem);
        let changed = {
            let mut sent = s.down.2.lock().unwrap();
            if on {
                sent.insert(key)
            } else {
                sent.remove(&key)
            }
        };
        if !changed {
            continue;
        }
        let name: String = sqlx::query_scalar("SELECT name FROM nodes WHERE id = ?")
            .bind(id)
            .fetch_one(&s.pool)
            .await
            .unwrap_or_else(|_| id.to_owned());
        let (event, text) = match (problem, on) {
            ("node_down", true) => ("node_down", format!("el nodo {name} no responde")),
            ("node_down", false) => ("node_up", format!("el nodo {name} vuelve a responder")),
            ("disk_low", true) => (
                "disk_low",
                format!("al nodo {name} le quedan {} libres de disco", gib(disk)),
            ),
            ("disk_low", false) => (
                "disk_ok",
                format!("el nodo {name} vuelve a tener disco: {} libres", gib(disk)),
            ),
            ("pool_low", true) => ("pool_low", format!("al nodo {name} le quedan {pool}")),
            ("pool_low", false) => (
                "pool_ok",
                format!("los pools del nodo {name} vuelven a tener sitio"),
            ),
            ("memory_low", true) => (
                "memory_low",
                format!("al nodo {name} le quedan {} libres de memoria", gib(memory)),
            ),
            ("memory_low", false) => (
                "memory_ok",
                format!(
                    "el nodo {name} vuelve a tener memoria: {} libres",
                    gib(memory)
                ),
            ),
            ("kvm_missing", true) => (
                "kvm_missing",
                format!(
                    "el nodo {name} no puede encender VMs: falta /dev/kvm. Activa la virtualización en su BIOS o UEFI \
                     (SVM en AMD, VT-x en Intel)"
                ),
            ),
            ("kvm_missing", false) => ("kvm_ok", format!("el nodo {name} ya puede encender VMs")),
            (_, true) => (
                "watchdog_failed",
                format!("el watchdog del nodo {name} no se puede usar"),
            ),
            (_, false) => (
                "watchdog_ok",
                format!("el watchdog del nodo {name} vuelve a estar bien"),
            ),
        };
        let body = serde_json::json!({
            "event": event,
            "node_id": id,
            "node": name,
            "text": format!("Nidal: {text}"),
        });
        let webhook = s.notify_webhook.clone();
        tokio::spawn(notify::broadcast(s.pool.clone(), webhook, body));
    }
}

/// D6: el nodo que vuelve suelta las VMs que se encendieron en otro mientras no respondía (si
/// el autocerco no llegó a pararlas, `release_instance` las destruye). Si falla, en la siguiente
/// vuelta.
async fn cleanup(s: &AppState, node_id: &str, node: &dyn NodeApi) {
    // Solo si la VM no ha vuelto a este nodo desde entonces. Si se borró, también: aquí puede seguir en marcha.
    let ids: Vec<String> = match sqlx::query_scalar(
        "SELECT c.instance_id FROM ha_cleanup c LEFT JOIN instances i ON i.id = c.instance_id
         WHERE c.node_id = ? AND i.node_id IS NOT c.node_id",
    )
    .bind(node_id)
    .fetch_all(&s.pool)
    .await
    {
        Ok(ids) => ids,
        Err(e) => return error!(node = %node_id, "limpieza HA: {e}"),
    };
    for sid in ids {
        let Ok(id) = Uuid::parse_str(&sid) else {
            continue;
        };
        // Ocupada: puede estar volviendo a este nodo.
        let Some(_guard) = s.locks.try_lock(id) else {
            continue;
        };
        match lives_in(s, &sid, node_id).await {
            Ok(false) => {}
            Ok(true) => continue,
            Err(e) => return error!(node = %node_id, "limpieza HA: {e}"),
        }
        match tokio::time::timeout(BEAT_TIMEOUT, node.release_instance(id)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                warn!(%id, node = %node_id, "limpieza HA: {e:#}");
                continue;
            }
            // Lo que tarde de más retrasa el siguiente latido: se sigue en la próxima vuelta.
            Err(_) => return warn!(%id, node = %node_id, "limpieza HA: el nodo tarda en soltarla"),
        }
        info!(%id, node = %node_id, "limpieza HA: el nodo soltó la VM recuperada en otro");
        let r = sqlx::query("DELETE FROM ha_cleanup WHERE instance_id = ? AND node_id = ?")
            .bind(&sid)
            .bind(node_id)
            .execute(&s.pool)
            .await;
        if let Err(e) = r {
            error!(node = %node_id, "limpieza HA: {e}");
        }
    }
    // Las de VMs que volvieron a este nodo.
    let r = sqlx::query(
        "DELETE FROM ha_cleanup WHERE node_id = ?1 AND EXISTS (
             SELECT 1 FROM instances i WHERE i.id = instance_id AND i.node_id = ?1)",
    )
    .bind(node_id)
    .execute(&s.pool)
    .await;
    if let Err(e) = r {
        error!(node = %node_id, "limpieza HA: {e}");
    }
}

/// ¿Vive la VM en ese nodo?
async fn lives_in(s: &AppState, id: &str, node: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM instances WHERE id = ? AND node_id = ?)")
        .bind(id)
        .bind(node)
        .fetch_one(&s.pool)
        .await
}

/// Sin respuesta durante este tiempo se recuperan sus VMs HA (D5): el doble del autocerco.
const RECOVER_AFTER: i64 = 120;
/// Tras un intento fallido, no se reintenta con la misma VM hasta pasado esto.
const RETRY_AFTER: i64 = 300;
/// Lo que espera una VM su turno: un nodo atascado con otra no puede dejarla sin recuperar.
const TURN: Duration = Duration::from_secs(300);

/// Enciende en otro nodo las VMs HA (deseadas encendidas) de los nodos caídos hace más de
/// `RECOVER_AFTER`. Cada VM, en una tarea `vm_ha_recover`.
pub async fn recover(s: &AppState) {
    let t = now();
    let dead: Vec<String> = {
        let down = s.down.0.lock().unwrap();
        down.iter()
            .filter(|&(_, &since)| t - since >= RECOVER_AFTER)
            .map(|(id, _)| id.clone())
            .collect()
    };
    for node in dead {
        let ids: Vec<String> = match sqlx::query_scalar(
            "SELECT id FROM instances WHERE node_id = ? AND ha = 1 AND desired_state = ?",
        )
        .bind(&node)
        .bind(to_db(&DesiredState::Running))
        .fetch_all(&s.pool)
        .await
        {
            Ok(ids) => ids,
            Err(e) => {
                error!(node = %node, "VMs HA del nodo caído: {e}");
                continue;
            }
        };
        for sid in ids {
            let Ok(id) = Uuid::parse_str(&sid) else {
                continue;
            };
            let tried = s.down.1.lock().unwrap().get(&id).copied();
            if tried.is_some_and(|at| t - at < RETRY_AFTER) {
                continue;
            }
            // Ocupada (otra recuperación, la reconciliación...): en la siguiente vuelta.
            let Some(guard) = s.locks.try_lock(id) else {
                continue;
            };
            // Otra recuperación pudo acabar desde la consulta: encenderla otra vez la duplicaría.
            match lives_in(s, &sid, &node).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    error!(%id, "VM HA del nodo caído: {e}");
                    continue;
                }
            }
            s.down.1.lock().unwrap().insert(id, t);
            let (state, from) = (s.clone(), node.clone());
            let r = tasks::spawn(s, None, "vm_ha_recover", Some(&sid), move |progress| {
                Box::pin(async move {
                    let _guard = guard;
                    let r = if replicas::covers(&state, &id.to_string()).await? {
                        replicas::recover(&state, id, &from, &progress).await
                    } else {
                        recover_one(&state, id, &from).await.map(drop)
                    };
                    let api = r
                        .as_ref()
                        .map(drop)
                        .map_err(|e| ApiError::Internal(format!("{e:#}")));
                    history::record(&state, id, None, "ha_recover", &api).await;
                    if r.is_ok() {
                        state.down.1.lock().unwrap().remove(&id);
                    }
                    r
                })
            })
            .await;
            if let Err(e) = r {
                error!(%id, "no se pudo crear la tarea de recuperación: {e:?}");
            }
        }
    }
}

/// Adopta y arranca la VM en el nodo en línea que mejor cumpla sus reglas de afinidad y, a igualdad, con menos
/// VMs, que tenga sus imágenes; si falla, en el siguiente. Devuelve el nodo donde quedó.
async fn recover_one(s: &AppState, id: Uuid, from: &str) -> anyhow::Result<String> {
    let spec = load_spec(s, id)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let sid = id.to_string();
    // shortcut: no mira las reglas de nodos de las VMs que van con ella; hará falta si no basta con ponerlas en la misma.
    let rules = ha_rules::of_vm(s, &sid).await?;
    let _turn = if rules.iter().any(|r| r.kind != HaRuleKind::Nodes) {
        tokio::time::timeout(TURN, s.down.4.lock()).await.ok()
    } else {
        None
    };
    // Con la espera pudo volver, y con la VM en marcha: encenderla en otro la duplicaría.
    anyhow::ensure!(
        s.down.since(from).is_some(),
        "su nodo ha vuelto a responder: no hace falta recuperarla"
    );
    let at = ha_rules::placement(s).await?;
    let counts: HashMap<String, i64> =
        sqlx::query_as("SELECT node_id, COUNT(*) FROM instances GROUP BY node_id")
            .fetch_all(&s.pool)
            .await?
            .into_iter()
            .collect();
    let mut nodes: Vec<_> = s
        .all_nodes()
        .into_iter()
        .filter(|(n, _)| n != from && s.down.since(n).is_none())
        .collect();
    let broken = |n: &str, strict| {
        let of = rules.iter().filter(move |r| r.strict == strict);
        of.filter(|r| !r.holds(&sid, n, &at)).collect::<Vec<_>>()
    };
    let mut barred = std::collections::BTreeSet::new();
    nodes.retain(|(n, _)| {
        let broken = broken(n, true);
        barred.extend(broken.iter().map(|r| format!("«{}»", r.name)));
        broken.is_empty()
    });
    nodes.sort_by_key(|(n, _)| (broken(n, false).len(), counts.get(n).copied().unwrap_or(0)));
    let wanted: Vec<&String> = std::iter::once(&spec.image)
        .chain(spec.cdroms.iter().flatten())
        .collect();
    for (to, node) in nodes {
        let has_images = node
            .list_images()
            .await
            .is_ok_and(|imgs| wanted.iter().all(|w| imgs.iter().any(|i| &i.name == *w)));
        if !has_images {
            continue;
        }
        if let Err(e) = node.adopt_instance(&spec).await {
            warn!(%id, node = %to, "recuperación HA: adoptar: {e:#}");
            continue;
        }
        // `boot` arranca en el nodo de la DB: se cambia antes y se deshace si falla.
        let set_node = |n: String| {
            sqlx::query("UPDATE instances SET node_id = ? WHERE id = ?")
                .bind(n)
                .bind(&sid)
                .execute(&s.pool)
        };
        set_node(to.clone()).await?;
        let booted = boot(s, &spec).await;
        if let Err(e) = &booted {
            warn!(%id, node = %to, "recuperación HA: arrancar: {e:?}");
            if node.release_instance(id).await.is_ok() {
                set_node(from.to_owned()).await?;
                continue;
            }
        }
        // Encendida, o puede que sí: ese nodo no confirma que la haya soltado. Se queda en él, que
        // encenderla en otro la duplicaría.
        sqlx::query("INSERT OR IGNORE INTO ha_cleanup (instance_id, node_id) VALUES (?, ?)")
            .bind(&sid)
            .bind(from)
            .execute(&s.pool)
            .await?;
        if booted.is_err() {
            anyhow::bail!(
                "la VM no arrancó en el nodo {to}, que tampoco confirma que la haya soltado"
            );
        }
        info!(%id, from = %from, to = %to, "VM HA recuperada");
        return Ok(to);
    }
    if !barred.is_empty() {
        let names = Vec::from_iter(barred).join(", ");
        anyhow::bail!(
            "ningún nodo de los que cumplen las reglas de afinidad pudo encender la VM (obligatorias: {names})"
        );
    }
    anyhow::bail!("ningún nodo en línea pudo encender la VM")
}

pub fn spawn_heartbeat(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(BEAT);
        loop {
            tick.tick().await;
            beat(&state).await;
            recover(&state).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use axum::http::StatusCode;
    use nidal_common::ObservedState;

    use super::*;
    use crate::testutil::{FakeNode, TestApp};

    /// Un nodo que no responde sale caído en `GET /api/nodes` y vuelve en cuanto responde.
    #[tokio::test]
    async fn heartbeat_marks_nodes_down_and_back() {
        let app = TestApp::new().await;
        let n2 = Arc::new(FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), n2.clone());
        sqlx::query(
            "INSERT INTO nodes (id, name, url, created_at) VALUES ('n2', 'n2', 'https://n2', 0)",
        )
        .execute(&app.state.pool)
        .await
        .unwrap();
        let online = |v: &serde_json::Value| {
            v.as_array()
                .unwrap()
                .iter()
                .map(|n| (n["id"].as_str().unwrap().to_owned(), n["online"] == true))
                .collect::<Vec<_>>()
        };
        n2.down.store(true, Ordering::SeqCst);
        beat(&app.state).await;
        let first = app.state.down.since("n2").unwrap();
        beat(&app.state).await;
        assert_eq!(app.state.down.since("n2"), Some(first), "no se reinicia");
        let (st, v) = app.call("GET", "/api/nodes", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(online(&v), [("local".into(), true), ("n2".into(), false)]);
        n2.down.store(false, Ordering::SeqCst);
        beat(&app.state).await;
        let (_, v) = app.call("GET", "/api/nodes", None).await;
        assert_eq!(online(&v), [("local".into(), true), ("n2".into(), true)]);
    }

    /// El autocerco apagó una VM HA y el nodo volvió: se enciende otra vez en él. Un apagado desde
    /// dentro, sin corte, se respeta.
    #[tokio::test]
    async fn ha_vms_fenced_by_a_short_cut_start_again() {
        let app = TestApp::new().await;
        let id = ha_vm(&app, "n2").await;
        let n2 = Arc::new(FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), n2.clone());
        let round = async || {
            crate::reconcile::reconcile(&app.state, false)
                .await
                .unwrap();
            let desired: String = sqlx::query_scalar("SELECT desired_state FROM instances")
                .fetch_one(&app.state.pool)
                .await
                .unwrap();
            (n2.observe_state(id), desired)
        };
        n2.down.store(true, Ordering::SeqCst);
        beat(&app.state).await;
        let since = now() - FENCED_AFTER;
        app.state.down.0.lock().unwrap().insert("n2".into(), since);
        n2.down.store(false, Ordering::SeqCst);
        // Contesta, pero el latido aún no lo sabe: no se da por apagada.
        assert_eq!(round().await, (ObservedState::Stopped, "running".into()));
        beat(&app.state).await;
        assert_eq!(round().await, (ObservedState::Running, "running".into()));
        app.state.down.3.lock().unwrap().clear();
        n2.set_state(id, ObservedState::Stopped);
        assert_eq!(round().await, (ObservedState::Stopped, "stopped".into()));
    }

    /// Si un nodo no arranca la VM ni confirma que la soltó, no se prueba en otro: podría estar
    /// encendida.
    #[tokio::test]
    async fn recovery_stops_at_a_node_that_does_not_release() {
        let app = TestApp::new().await;
        let id = ha_vm(&app, "n2").await;
        let (n2, n3) = (Arc::new(FakeNode::default()), Arc::new(FakeNode::default()));
        for n in [&n2, &n3] {
            n.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
        }
        n3.fail_start.store(true, Ordering::SeqCst);
        n3.fail_release.store(true, Ordering::SeqCst);
        {
            let mut nodes = app.state.nodes.write().unwrap();
            nodes.clear();
            nodes.insert("n2".into(), n2.clone());
            nodes.insert("n3".into(), n3.clone());
        }
        app.state.down.0.lock().unwrap().insert("n2".into(), 0);
        let node = async || -> String {
            sqlx::query_scalar("SELECT node_id FROM instances")
                .fetch_one(&app.state.pool)
                .await
                .unwrap()
        };
        assert!(recover_one(&app.state, id, "n2").await.is_err());
        assert_eq!(node().await, "n3");
        // Soltada, sí se devuelve al nodo de origen y se sigue probando.
        n3.fail_release.store(false, Ordering::SeqCst);
        sqlx::query("UPDATE instances SET node_id = 'n2'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        assert!(recover_one(&app.state, id, "n2").await.is_err());
        assert_eq!(node().await, "n2");
    }

    /// VM HA encendida en el nodo `node`, con sus discos en un NFS.
    async fn ha_vm(app: &TestApp, node: &str) -> Uuid {
        let store = serde_json::json!({"name": "nas", "server": "nas.lan", "export": "/srv"});
        app.call("POST", "/api/backup-stores", Some(store)).await;
        let body = serde_json::json!({"name": "web", "image": "debian-13", "vcpus": 1,
            "memory_mb": 512, "ssh_keys": [crate::testutil::TEST_KEY], "store": "nas"});
        let (_, v) = app.call("POST", "/api/instances", Some(body)).await;
        sqlx::query("UPDATE instances SET node_id = ?, ha = 1, desired_state = 'running'")
            .bind(node)
            .execute(&app.state.pool)
            .await
            .unwrap();
        v["id"].as_str().unwrap().parse().unwrap()
    }

    /// Las reglas eligen el nodo: juntas, separadas aunque se recuperen a la vez, y una
    /// obligatoria que nadie cumple deja la VM sin recuperar.
    #[tokio::test]
    async fn recovery_follows_the_affinity_rules() {
        let app = TestApp::new().await;
        let a = ha_vm(&app, "n2").await;
        let mut ids = vec![a];
        for name in ["b", "c"] {
            let body = serde_json::json!({"name": name, "image": "debian-13", "vcpus": 1,
                "memory_mb": 512, "ssh_keys": [crate::testutil::TEST_KEY], "store": "nas"});
            let (_, v) = app.call("POST", "/api/instances", Some(body)).await;
            ids.push(v["id"].as_str().unwrap().parse().unwrap());
        }
        {
            let mut nodes = app.state.nodes.write().unwrap();
            nodes.clear();
            for n in ["n2", "n3", "n4"] {
                let node = Arc::new(FakeNode::default());
                node.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
                nodes.insert(n.into(), node);
            }
        }
        for n in ["n3", "n4"] {
            sqlx::query("INSERT INTO nodes (id, name, url, created_at) VALUES (?1, ?1, 'https://' || ?1, 0)")
                .bind(n)
                .execute(&app.state.pool)
                .await
                .unwrap();
        }
        app.state.down.0.lock().unwrap().insert("n2".into(), 0);
        // a y b estaban en n2; c, en marcha en n3 o n4.
        let place = async |c: &str| {
            sqlx::query("UPDATE instances SET node_id = iif(name = 'c', ?, 'n2'), ha = 1, desired_state = 'running'")
                .bind(c)
                .execute(&app.state.pool)
                .await
                .unwrap();
        };
        let rule = async |body: serde_json::Value| {
            sqlx::query("DELETE FROM ha_rules")
                .execute(&app.state.pool)
                .await
                .unwrap();
            let (st, v) = app.call("POST", "/api/ha-rules", Some(body)).await;
            assert_eq!(st, StatusCode::CREATED, "{v}");
        };
        let (a, b, c) = (ids[0], ids[1], ids[2]);
        for (with, apart) in [("n3", "n4"), ("n4", "n3")] {
            place(with).await;
            rule(serde_json::json!({"name": "r", "kind": "separate", "vms": [a, c]})).await;
            assert_eq!(recover_one(&app.state, a, "n2").await.unwrap(), apart);
            place(with).await;
            rule(serde_json::json!({"name": "r", "kind": "together", "vms": [a, c]})).await;
            assert_eq!(recover_one(&app.state, a, "n2").await.unwrap(), with);
            place(with).await;
            rule(serde_json::json!({"name": "r", "kind": "nodes", "vms": [a], "nodes": [with]}))
                .await;
            assert_eq!(recover_one(&app.state, a, "n2").await.unwrap(), with);
            // Las dos a la vez: sin turno, las dos irían al nodo más vacío.
            place(with).await;
            rule(
                serde_json::json!({"name": "r", "kind": "separate", "vms": [a, b], "strict": true}),
            )
            .await;
            let (x, y) = tokio::join!(
                recover_one(&app.state, a, "n2"),
                recover_one(&app.state, b, "n2")
            );
            assert_ne!(x.unwrap(), y.unwrap());
        }
        // El nodo pedido no está: preferente, va a otro; obligatoria, se queda.
        let mut only =
            serde_json::json!({"name": "sala", "kind": "nodes", "vms": [a], "nodes": ["local"]});
        place("n3").await;
        rule(only.clone()).await;
        assert_eq!(recover_one(&app.state, a, "n2").await.unwrap(), "n4");
        only["strict"] = true.into();
        place("n3").await;
        rule(only).await;
        let e = recover_one(&app.state, a, "n2").await.unwrap_err();
        assert!(e.to_string().contains("«sala»"), "{e}");
        // Volvió mientras esperaba su turno: no se enciende en otro.
        app.state.down.0.lock().unwrap().clear();
        rule(serde_json::json!({"name": "r", "kind": "together", "vms": [a, b]})).await;
        assert!(recover_one(&app.state, a, "n2").await.is_err());
    }

    /// Cada problema de un nodo se avisa una vez, y otra al arreglarse; un corte corto, nunca.
    #[tokio::test]
    async fn node_problems_post_to_the_webhook_once() {
        let mut app = TestApp::new().await;
        let (url, mut rx) = crate::testutil::webhook().await;
        app.state.notify_webhook = Some(url);
        let n2 = Arc::new(FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), n2.clone());
        sqlx::query(
            "INSERT INTO nodes (id, name, url, created_at) VALUES ('n2', 'sala', 'https://n2', 0)",
        )
        .execute(&app.state.pool)
        .await
        .unwrap();
        let mut next = async || {
            let v = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(v["text"].as_str().unwrap().contains("sala"));
            assert_eq!(v["node_id"], "n2");
            v["event"].as_str().unwrap().to_owned()
        };
        // Un corte corto no avisa: el primer aviso que llega es el del watchdog.
        n2.down.store(true, Ordering::SeqCst);
        beat(&app.state).await;
        n2.down.store(false, Ordering::SeqCst);
        beat(&app.state).await;
        n2.no_kvm.store(true, Ordering::SeqCst);
        beat(&app.state).await;
        beat(&app.state).await;
        assert_eq!(next().await, "kvm_missing");
        let (_, v) = app.call("GET", "/api/nodes", None).await;
        assert_eq!(
            (&v[0]["no_kvm"], &v[1]["no_kvm"]),
            (&false.into(), &true.into())
        );
        n2.no_kvm.store(false, Ordering::SeqCst);
        beat(&app.state).await;
        assert_eq!(next().await, "kvm_ok");
        *n2.watchdog.lock().unwrap() = Some(WatchdogState::Failed);
        beat(&app.state).await;
        beat(&app.state).await;
        assert_eq!(next().await, "watchdog_failed");
        n2.down.store(true, Ordering::SeqCst);
        beat(&app.state).await;
        app.state
            .down
            .0
            .lock()
            .unwrap()
            .insert("n2".into(), now() - ALERT_AFTER);
        beat(&app.state).await;
        beat(&app.state).await;
        assert_eq!(next().await, "node_down");
        n2.down.store(false, Ordering::SeqCst);
        beat(&app.state).await;
        assert_eq!(next().await, "node_up");
        *n2.watchdog.lock().unwrap() = Some(WatchdogState::Armed);
        beat(&app.state).await;
        assert_eq!(next().await, "watchdog_ok");
        let pool = |free| nidal_common::ThinPool {
            name: "vg0/vms".into(),
            size: 100 << 30,
            free,
            ..Default::default()
        };
        *n2.thin_pools.lock().unwrap() = vec![pool(50 << 30)];
        beat(&app.state).await;
        *n2.thin_pools.lock().unwrap() = vec![pool(5 << 30)];
        beat(&app.state).await;
        beat(&app.state).await;
        assert_eq!(next().await, "pool_low");
        assert!(app.state.down.has("n2", "pool_low"));
        *n2.thin_pools.lock().unwrap() = vec![pool(50 << 30)];
        beat(&app.state).await;
        assert_eq!(next().await, "pool_ok");
        // Poco disco y poca memoria: un aviso de cada, y se ve en la lista de nodos.
        n2.full.store(true, Ordering::SeqCst);
        beat(&app.state).await;
        beat(&app.state).await;
        let mut got = [next().await, next().await];
        got.sort();
        assert_eq!(got, ["disk_low", "memory_low"]);
        let (_, v) = app.call("GET", "/api/nodes", None).await;
        for (n, low) in [(0, false), (1, true)] {
            assert_eq!(v[n]["low_disk"], low);
            assert_eq!(v[n]["low_memory"], low);
        }
        n2.full.store(false, Ordering::SeqCst);
        beat(&app.state).await;
        let mut got = [next().await, next().await];
        got.sort();
        assert_eq!(got, ["disk_ok", "memory_ok"]);
    }

    #[test]
    fn low_space_has_a_cap_and_does_not_flap() {
        let g = 1 << 30;
        // Disco pequeño: la décima parte. Grande: el tope.
        assert!(is_low(40 * g, 3 * g, LOW_DISK_MAX, false));
        assert!(!is_low(40 * g, 5 * g, LOW_DISK_MAX, false));
        assert!(!is_low(4000 * g, 21 * g, LOW_DISK_MAX, false));
        assert!(is_low(4000 * g, 19 * g, LOW_DISK_MAX, false));
        // Ya avisado, no se da por resuelto hasta tener 30 GiB.
        assert!(is_low(4000 * g, 29 * g, LOW_DISK_MAX, true));
        assert!(!is_low(4000 * g, 30 * g, LOW_DISK_MAX, true));
    }

    /// Una VM HA de un nodo caído hace más de 120 s se enciende en el nodo en línea con menos
    /// VMs; una sin HA se queda donde está.
    #[tokio::test]
    async fn ha_vms_of_a_dead_node_start_elsewhere() {
        let app = TestApp::new().await;
        let store = serde_json::json!({"name": "nas", "server": "nas.lan", "export": "/srv"});
        app.call("POST", "/api/backup-stores", Some(store)).await;
        for name in ["web", "plain", "busy"] {
            let body = serde_json::json!({"name": name, "image": "debian-13", "vcpus": 1,
                "memory_mb": 512, "ssh_keys": [crate::testutil::TEST_KEY], "store": "nas"});
            let (st, _) = app.call("POST", "/api/instances", Some(body)).await;
            assert_eq!(st, StatusCode::CREATED);
        }
        // web (HA) y plain viven en n2, que cae; busy se queda en el local, que así tiene más VMs que n3.
        sqlx::query(
            "UPDATE instances SET node_id = 'n2', ha = (name = 'web') WHERE name != 'busy'",
        )
        .execute(&app.state.pool)
        .await
        .unwrap();
        let (n2, n3) = (Arc::new(FakeNode::default()), Arc::new(FakeNode::default()));
        n2.down.store(true, Ordering::SeqCst);
        n3.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
        {
            let mut nodes = app.state.nodes.write().unwrap();
            nodes.insert("n2".into(), n2.clone());
            nodes.insert("n3".into(), n3.clone());
        }
        beat(&app.state).await;
        recover(&app.state).await;
        assert!(n3.calls().is_empty(), "aún no han pasado 120 s");
        app.state
            .down
            .0
            .lock()
            .unwrap()
            .insert("n2".into(), now() - RECOVER_AFTER);
        recover(&app.state).await;
        let node = |name: &'static str| {
            let app = &app;
            async move {
                let (_, v) = app
                    .call("GET", &format!("/api/instances/{name}"), None)
                    .await;
                v["node"].as_str().unwrap().to_owned()
            }
        };
        for _ in 0..100 {
            if n3.calls().len() == 4 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(node("web").await, "n3");
        assert_eq!(
            n3.calls(),
            [
                "adopt_instance",
                "apply_firewall",
                "start",
                "set_stop_plan 0 30"
            ]
        );
        assert_eq!(node("plain").await, "n2");
        assert_eq!(node("busy").await, "local");
        // n2 vuelve: suelta web (y solo web), una sola vez.
        n2.down.store(false, Ordering::SeqCst);
        beat(&app.state).await;
        beat(&app.state).await;
        let released = n2
            .calls()
            .iter()
            .filter(|c| *c == "release_instance")
            .count();
        assert_eq!(released, 1);
    }
}
