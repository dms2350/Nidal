//! Colector de métricas: toma contadores del nodo cada 5 s y guarda 1 h de historial en memoria.
//!
//! No hay base de series temporales: al reiniciar el servidor el historial empieza de cero.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nidal_common::{DEFAULT_PROJECT_ID, HostCounters, VmCounters};
use serde::Serialize;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval, timeout};
use tracing::warn;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::AppState;

/// 720 puntos cada 5 s = 1 h.
pub const HISTORY: usize = 720;
const PERIOD: Duration = Duration::from_secs(5);
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(2);

/// Tasas de una VM entre dos muestras.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ToSchema)]
pub struct Point {
    /// Milisegundos Unix.
    pub ts: i64,
    /// Uso de CPU normalizado a los vCPU asignados (0 a 100).
    pub cpu_pct: f64,
    pub mem_bytes: u64,
    pub disk_rd_bps: f64,
    pub disk_wr_bps: f64,
    pub net_rx_bps: f64,
    pub net_tx_bps: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, ToSchema)]
pub struct HostPoint {
    pub ts: i64,
    pub cpu_pct: f64,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub disk_used_bytes: u64,
    pub disk_total_bytes: u64,
    pub load1: f64,
}

/// Último uso medido de un nodo.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ToSchema)]
pub struct NodeUsage {
    #[serde(flatten)]
    pub point: HostPoint,
    /// 0 si el agente del nodo es anterior a la v0.44.
    pub cpus: u32,
    /// Segundos que lleva encendido el host; 0 si el agente del nodo es anterior a la v0.44.
    pub uptime_secs: u64,
}

/// Lo que recibe cada cliente SSE.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Snapshot {
    pub ts: i64,
    pub host: Option<HostPoint>,
    /// Por id de instancia.
    pub vms: HashMap<String, Point>,
}

/// Tasas de una VM; `None` si no hay intervalo o un contador bajó (la VM se reinició).
pub fn vm_point(
    prev: &VmCounters,
    cur: &VmCounters,
    dt_us: u64,
    vcpus: u32,
    ts: i64,
) -> Option<Point> {
    if dt_us == 0
        || vcpus == 0
        || cur.cpu_usec < prev.cpu_usec
        || cur.disk_rd_bytes < prev.disk_rd_bytes
        || cur.disk_wr_bytes < prev.disk_wr_bytes
        || cur.net_rx_bytes < prev.net_rx_bytes
        || cur.net_tx_bytes < prev.net_tx_bytes
    {
        return None;
    }
    let secs = dt_us as f64 / 1e6;
    let rate = |a: u64, b: u64| (b - a) as f64 / secs;
    Some(Point {
        ts,
        cpu_pct: ((cur.cpu_usec - prev.cpu_usec) as f64 / (dt_us as f64 * f64::from(vcpus))
            * 100.0)
            .min(100.0),
        mem_bytes: cur.mem_bytes,
        disk_rd_bps: rate(prev.disk_rd_bytes, cur.disk_rd_bytes),
        disk_wr_bps: rate(prev.disk_wr_bytes, cur.disk_wr_bytes),
        net_rx_bps: rate(prev.net_rx_bytes, cur.net_rx_bytes),
        net_tx_bps: rate(prev.net_tx_bytes, cur.net_tx_bytes),
    })
}

pub fn host_point(prev: &HostCounters, cur: &HostCounters, ts: i64) -> Option<HostPoint> {
    let total = cur.cpu_total_ticks.checked_sub(prev.cpu_total_ticks)?;
    let busy = cur.cpu_busy_ticks.checked_sub(prev.cpu_busy_ticks)?;
    if total == 0 {
        return None;
    }
    Some(HostPoint {
        ts,
        cpu_pct: (busy as f64 / total as f64 * 100.0).min(100.0),
        mem_used_bytes: cur.mem_total.saturating_sub(cur.mem_available),
        mem_total_bytes: cur.mem_total,
        disk_used_bytes: cur.disk_total.saturating_sub(cur.disk_available),
        disk_total_bytes: cur.disk_total,
        load1: cur.load1,
    })
}

fn push<T>(ring: &mut VecDeque<T>, v: T) {
    if ring.len() == HISTORY {
        ring.pop_front();
    }
    ring.push_back(v);
}

#[derive(Default)]
struct VmSeries {
    prev: Option<(Instant, VmCounters)>,
    points: VecDeque<Point>,
}

#[derive(Default)]
struct NodeSeries {
    prev: Option<HostCounters>,
    last: Option<NodeUsage>,
}

#[derive(Default)]
struct State {
    /// Por id de nodo; solo los que responden.
    nodes: HashMap<String, NodeSeries>,
    host: VecDeque<HostPoint>,
    vms: HashMap<Uuid, VmSeries>,
}

pub struct Metrics {
    state: Mutex<State>,
    tx: broadcast::Sender<Arc<Snapshot>>,
}

impl Default for Metrics {
    fn default() -> Self {
        Metrics {
            state: Mutex::default(),
            tx: broadcast::channel(16).0,
        }
    }
}

impl Metrics {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Snapshot>> {
        self.tx.subscribe()
    }

    pub fn host_history(&self) -> Vec<HostPoint> {
        self.state().host.iter().copied().collect()
    }

    /// `None` hasta la segunda muestra del nodo, o si no responde.
    pub fn node_usage(&self, id: &str) -> Option<NodeUsage> {
        self.state().nodes.get(id)?.last
    }

    pub fn vm_history(&self, id: Uuid) -> Vec<Point> {
        self.state()
            .vms
            .get(&id)
            .map(|s| s.points.iter().copied().collect())
            .unwrap_or_default()
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Una ronda: pide las muestras al nodo, calcula las tasas y emite el `Snapshot`.
/// No toma el candado de la instancia: no debe esperar detrás de un `stop`.
pub async fn collect_once(s: &AppState) {
    let m = &s.metrics;
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows: Vec<(String, u32, String)> = match sqlx::query_as(
        "SELECT id, vcpus, COALESCE(node_id, 'local') FROM instances WHERE project_id = ?",
    )
    .bind(project)
    .fetch_all(&s.pool)
    .await
    {
        Ok(r) => r,
        Err(e) => return warn!("métricas: {e}"),
    };
    let mut vcpus = HashMap::new();
    let mut by_node: HashMap<String, HashSet<Uuid>> = HashMap::new();
    for (id, cpus, node) in rows {
        let Ok(id) = Uuid::parse_str(&id) else {
            continue;
        };
        vcpus.insert(id, cpus);
        by_node.entry(node).or_default().insert(id);
    }
    let nodes: Vec<_> = s
        .nodes
        .read()
        .unwrap()
        .iter()
        .filter(|(id, _)| s.down.since(id).is_none())
        .map(|(id, n)| {
            (
                id.clone(),
                n.clone(),
                by_node.remove(id).unwrap_or_default(),
            )
        })
        .collect();
    // Cada VM se mide en su nodo. Un error o un timeout salta la muestra; las VMs paradas no
    // están en `list_live`.
    let samples = futures_util::future::join_all(nodes.iter().map(|(_, node, mine)| async move {
        if mine.is_empty() {
            return vec![];
        }
        let live = timeout(SAMPLE_TIMEOUT, node.list_live())
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        let live = live.into_iter().filter(|id| mine.contains(id));
        futures_util::future::join_all(live.map(|id| async move {
            let r = timeout(SAMPLE_TIMEOUT, node.sample(id)).await;
            (id, Instant::now(), r.ok().and_then(Result::ok))
        }))
        .await
    }));
    let hosts = futures_util::future::join_all(nodes.iter().map(|(_, node, _)| async move {
        let r = timeout(SAMPLE_TIMEOUT, node.host_sample()).await;
        r.ok().and_then(Result::ok)
    }));
    let (samples, hosts) = tokio::join!(samples, hosts);
    let samples: Vec<_> = samples.into_iter().flatten().collect();
    let live_set: HashSet<Uuid> = samples.iter().map(|(id, ..)| *id).collect();

    let ts = now_ms();
    let mut snap = Snapshot {
        ts,
        host: None,
        vms: HashMap::new(),
    };
    {
        let mut st = m.state();
        st.vms.retain(|id, _| vcpus.contains_key(id));
        // Una VM que no está viva pierde la muestra previa: al volver a arrancar no se compara.
        for (id, series) in st.vms.iter_mut() {
            if !live_set.contains(id) {
                series.prev = None;
            }
        }
        for (id, t, cur) in samples {
            let Some(cur) = cur else { continue };
            let series = st.vms.entry(id).or_default();
            let point = series.prev.and_then(|(t0, prev)| {
                let dt_us = t.saturating_duration_since(t0).as_micros() as u64;
                vm_point(&prev, &cur, dt_us, vcpus[&id], ts)
            });
            series.prev = Some((t, cur));
            if let Some(p) = point {
                push(&mut series.points, p);
                snap.vms.insert(id.to_string(), p);
            }
        }
        st.nodes.retain(|id, _| nodes.iter().any(|(n, ..)| n == id));
        for ((id, ..), cur) in nodes.iter().zip(hosts) {
            let Some(cur) = cur else { continue };
            let series = st.nodes.entry(id.clone()).or_default();
            let prev = series.prev.replace(cur);
            let Some(point) = prev.and_then(|prev| host_point(&prev, &cur, ts)) else {
                continue;
            };
            series.last = Some(NodeUsage {
                point,
                cpus: cur.cpus,
                uptime_secs: cur.uptime_secs,
            });
            if id == "local" {
                push(&mut st.host, point);
                snap.host = Some(point);
            }
        }
    }
    if snap.host.is_some() || !snap.vms.is_empty() {
        // Sin suscriptores `send` devuelve error: no importa.
        let _ = m.tx.send(Arc::new(snap));
    }
}

pub fn spawn_collector(s: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = interval(PERIOD);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            collect_once(&s).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use super::*;
    use crate::testutil::{TEST_KEY, TestApp};

    fn c(cpu: u64, rd: u64, rx: u64) -> VmCounters {
        VmCounters {
            cpu_usec: cpu,
            mem_bytes: 100,
            disk_rd_bytes: rd,
            disk_wr_bytes: 0,
            net_rx_bytes: rx,
            net_tx_bytes: 0,
        }
    }

    #[test]
    fn rates_are_normalised_to_vcpus() {
        // 1 s de intervalo, 1 s de CPU consumida con 2 vCPU: 50 %
        let p = vm_point(&c(0, 0, 0), &c(1_000_000, 4096, 1000), 1_000_000, 2, 7).unwrap();
        assert_eq!((p.ts, p.mem_bytes), (7, 100));
        assert!((p.cpu_pct - 50.0).abs() < 1e-9);
        assert!((p.disk_rd_bps - 4096.0).abs() < 1e-9);
        assert!((p.net_rx_bps - 1000.0).abs() < 1e-9);
        // el tope es el 100 %
        let p = vm_point(&c(0, 0, 0), &c(9_000_000, 0, 0), 1_000_000, 1, 0).unwrap();
        assert!((p.cpu_pct - 100.0).abs() < 1e-9);
    }

    #[test]
    fn counter_reset_and_zero_interval_give_no_point() {
        assert!(vm_point(&c(5, 0, 0), &c(1, 0, 0), 1_000_000, 1, 0).is_none());
        assert!(vm_point(&c(0, 9, 0), &c(1, 1, 0), 1_000_000, 1, 0).is_none());
        assert!(vm_point(&c(0, 0, 0), &c(1, 0, 0), 0, 1, 0).is_none());
        assert!(vm_point(&c(0, 0, 0), &c(1, 0, 0), 1, 0, 0).is_none());
        let h = |busy, total| HostCounters {
            cpu_busy_ticks: busy,
            cpu_total_ticks: total,
            mem_total: 100,
            mem_available: 40,
            disk_total: 10,
            disk_available: 4,
            load1: 1.0,
            ..Default::default()
        };
        assert!(host_point(&h(1, 10), &h(1, 10), 0).is_none());
        assert!(host_point(&h(5, 50), &h(1, 10), 0).is_none());
        let p = host_point(&h(10, 100), &h(60, 200), 0).unwrap();
        assert!((p.cpu_pct - 50.0).abs() < 1e-9);
        assert_eq!((p.mem_used_bytes, p.disk_used_bytes), (60, 6));
    }

    #[test]
    fn ring_never_exceeds_the_history() {
        let mut ring = VecDeque::new();
        for i in 0..HISTORY + 50 {
            push(&mut ring, i);
        }
        assert_eq!((ring.len(), ring[0]), (HISTORY, 50));
    }

    async fn running_vm(app: &TestApp) -> String {
        let body = json!({"name": "web", "image": "debian-13", "vcpus": 2, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        let (st, vm) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::CREATED);
        vm["id"].as_str().unwrap().to_owned()
    }

    #[tokio::test]
    async fn collecting_builds_history_and_drops_deleted_vms() {
        let app = TestApp::new().await;
        let id = running_vm(&app).await;
        collect_once(&app.state).await;
        // la primera ronda solo fija la muestra de partida
        assert!(app.state.metrics.host_history().is_empty());
        tokio::time::sleep(Duration::from_millis(5)).await;
        collect_once(&app.state).await;
        let uuid: Uuid = id.parse().unwrap();
        assert_eq!(app.state.metrics.vm_history(uuid).len(), 1);
        assert_eq!(app.state.metrics.host_history().len(), 1);

        let (st, v) = app
            .call("GET", &format!("/api/instances/{id}/metrics"), None)
            .await;
        assert_eq!((st, v.as_array().map(Vec::len)), (StatusCode::OK, Some(1)));
        let (st, v) = app.call("GET", "/api/node/metrics", None).await;
        assert_eq!((st, v.as_array().map(Vec::len)), (StatusCode::OK, Some(1)));
        let (st, _) = app.call("GET", "/api/instances/nope/metrics", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        app.call("DELETE", "/api/instances/web", None).await;
        collect_once(&app.state).await;
        assert!(app.state.metrics.vm_history(uuid).is_empty());
    }

    #[tokio::test]
    async fn a_vm_is_sampled_on_its_own_node() {
        use crate::testutil::FakeNode;
        use nidal_common::ObservedState;
        let app = TestApp::new().await;
        let id: Uuid = running_vm(&app).await.parse().unwrap();
        // Tras migrar a n2: el local sigue contándola viva, pero ya no es suya.
        sqlx::query("UPDATE instances SET node_id = 'n2'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        for _ in 0..2 {
            collect_once(&app.state).await;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(app.state.metrics.vm_history(id).is_empty());
        let n2 = Arc::new(FakeNode::default());
        n2.vms.lock().unwrap().insert(id, ObservedState::Running);
        app.state.nodes.write().unwrap().insert("n2".into(), n2);
        for _ in 0..2 {
            collect_once(&app.state).await;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(app.state.metrics.vm_history(id).len(), 1);
        let u = app.state.metrics.node_usage("n2").unwrap();
        assert_eq!((u.point.cpu_pct, u.cpus, u.uptime_secs), (50.0, 4, 3600));
        // La gráfica del centro de datos sigue siendo solo la del nodo local.
        assert_eq!(app.state.metrics.host_history().len(), 3);
        app.state.nodes.write().unwrap().remove("n2");
        collect_once(&app.state).await;
        assert!(app.state.metrics.node_usage("n2").is_none());
    }

    #[tokio::test]
    async fn sse_streams_the_snapshot() {
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;

        let app = TestApp::new().await;
        let id = running_vm(&app).await;
        collect_once(&app.state).await;
        let req = Request::builder()
            .uri("/api/metrics/stream")
            .header(
                "authorization",
                format!("Bearer {}", crate::testutil::TEST_TOKEN),
            )
            .body(Body::empty())
            .unwrap();
        let res = app.router.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()["content-type"], "text/event-stream");
        tokio::time::sleep(Duration::from_millis(5)).await;
        collect_once(&app.state).await;
        let mut body = res.into_body().into_data_stream();
        let frame = timeout(
            Duration::from_secs(2),
            futures_util::StreamExt::next(&mut body),
        )
        .await
        .expect("sin trama en 2 s")
        .unwrap()
        .unwrap();
        let text = String::from_utf8(frame.to_vec()).unwrap();
        assert!(text.contains("event: metrics"), "{text}");
        assert!(text.contains(&id), "{text}");

        // Con el token revocado el flujo se acaba.
        sqlx::query("UPDATE api_tokens SET revoked_at = 1")
            .execute(&app.pool)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        collect_once(&app.state).await;
        let next = futures_util::StreamExt::next(&mut body);
        let end = timeout(Duration::from_secs(2), next).await;
        assert!(end.expect("sigue abierto").is_none());
    }
}
