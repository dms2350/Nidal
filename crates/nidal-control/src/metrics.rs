//! Colector de métricas: toma contadores del nodo cada 5 s y guarda 1 h de historial en memoria.
//!
//! Al reiniciar el servidor esa hora empieza de cero. El uso de cada VM y de cada nodo se resume además
//! cada 5 min en `vm_metrics` y `node_metrics`, hasta un año (docs/fase46-plan.md).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nidal_common::{DEFAULT_PROJECT_ID, HostCounters, VmCounters};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval, timeout};
use tracing::warn;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::AppState;
use crate::api::backup_stores::StoreKind;
use crate::error::ApiError;

/// 720 puntos cada 5 s = 1 h.
pub const HISTORY: usize = 720;
const PERIOD: Duration = Duration::from_secs(5);
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(2);

/// Tramo más fino que se guarda, en segundos.
const WINDOW: i64 = 300;
const DAY: i64 = 86_400;

/// Periodo de las gráficas de una VM o de un nodo.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    #[default]
    Hour,
    Day,
    Week,
    Month,
    Year,
}

impl Period {
    /// Los que salen de la base.
    const STORED: [Period; 4] = [Period::Day, Period::Week, Period::Month, Period::Year];

    /// Segundos que abarca y los de cada punto: unos 350 puntos como mucho.
    fn span_and_step(self) -> (i64, i64) {
        match self {
            Period::Hour => (3600, PERIOD.as_secs() as i64),
            Period::Day => (DAY, WINDOW),
            Period::Week => (7 * DAY, 1800),
            Period::Month => (31 * DAY, 7200),
            Period::Year => (366 * DAY, DAY),
        }
    }

    /// Segundos que se conservan sus puntos. Los del día, dos: de ellos sale el punto diario del año.
    fn keep(self) -> i64 {
        self.span_and_step().0 + DAY
    }
}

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

/// Uso de un nodo, para sus gráficas.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ToSchema)]
pub struct NodePoint {
    /// Milisegundos Unix.
    pub ts: i64,
    pub cpu_pct: f64,
    /// Tiempo de CPU parado esperando al disco (0 a 100).
    pub io_pct: f64,
    pub load1: f64,
    pub mem_bytes: u64,
    pub swap_bytes: u64,
    pub disk_bytes: u64,
    /// De sus tarjetas físicas.
    pub net_rx_bps: f64,
    pub net_tx_bps: f64,
}

/// Último uso medido de un nodo.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ToSchema)]
pub struct NodeUsage {
    #[serde(flatten)]
    pub point: HostPoint,
    /// Parte del tiempo de CPU que se fue en esperar al disco, en %; 0 si no se sabe.
    pub io_pct: f64,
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

/// `None` como `host_point`: sin intervalo, o si el host se reinició.
fn node_point(prev: (i64, &HostCounters), cur: &HostCounters, ts: i64) -> Option<NodePoint> {
    let (t0, prev) = prev;
    let host = host_point(prev, cur, ts)?;
    let ticks = (cur.cpu_total_ticks - prev.cpu_total_ticks) as f64;
    let io = cur.iowait_ticks.saturating_sub(prev.iowait_ticks) as f64;
    let secs = (ts - t0).max(1) as f64 / 1000.0;
    let rate = |a: u64, b: u64| b.saturating_sub(a) as f64 / secs;
    Some(NodePoint {
        ts,
        cpu_pct: host.cpu_pct,
        io_pct: (io / ticks * 100.0).min(100.0),
        load1: cur.load1,
        mem_bytes: host.mem_used_bytes,
        swap_bytes: cur.swap_total.saturating_sub(cur.swap_free),
        disk_bytes: host.disk_used_bytes,
        net_rx_bps: rate(prev.net_rx_bytes, cur.net_rx_bytes),
        net_tx_bps: rate(prev.net_tx_bytes, cur.net_tx_bytes),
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
    /// Con la hora de la muestra, en milisegundos Unix.
    prev: Option<(i64, HostCounters)>,
    last: Option<NodeUsage>,
    points: VecDeque<NodePoint>,
}

#[derive(Default)]
struct State {
    /// Por id de nodo. Uno que no responde conserva solo sus puntos.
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

    pub fn node_history(&self, id: &str) -> Vec<NodePoint> {
        self.state()
            .nodes
            .get(id)
            .map(|s| s.points.iter().copied().collect())
            .unwrap_or_default()
    }

    pub fn last_vm_point(&self, id: Uuid) -> Option<Point> {
        self.state().vms.get(&id)?.points.back().copied()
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
    let all = s.nodes.read().unwrap().clone();
    let nodes: Vec<_> = all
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
        st.nodes.retain(|id, _| all.contains_key(id));
        for (id, series) in st.nodes.iter_mut() {
            if !nodes.iter().any(|(n, ..)| n == id) {
                (series.prev, series.last) = (None, None);
            }
        }
        for ((id, ..), cur) in nodes.iter().zip(hosts) {
            let Some(cur) = cur else { continue };
            let series = st.nodes.entry(id.clone()).or_default();
            let prev = series.prev.replace((ts, cur));
            let Some((t0, prev)) = prev else { continue };
            let Some(point) = host_point(&prev, &cur, ts) else {
                continue;
            };
            let more = node_point((t0, &prev), &cur, ts);
            if let Some(p) = more {
                push(&mut series.points, p);
            }
            series.last = Some(NodeUsage {
                point,
                io_pct: more.map_or(0.0, |p| p.io_pct),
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

/// Tabla con el historial de las VMs o de los nodos: por cada columna, otra acabada en `_max`.
struct Table {
    name: &'static str,
    key: &'static str,
    /// Tabla de lo que se mide, si la hay.
    owner: Option<&'static str>,
    columns: &'static [&'static str],
}

const VMS: Table = Table {
    name: "vm_metrics",
    key: "instance_id",
    owner: Some("instances"),
    columns: &["cpu", "mem", "disk_rd", "disk_wr", "net_rx", "net_tx"],
};

const NODES: Table = Table {
    name: "node_metrics",
    key: "node_id",
    owner: Some("nodes"),
    columns: &[
        "cpu", "io", "load", "mem", "swap", "disk", "net_rx", "net_tx",
    ],
};

/// Los pools y la carpeta de cada nodo no están en ninguna tabla.
const STORES: Table = Table {
    name: "store_metrics",
    key: "store_id",
    owner: None,
    columns: &["used", "total"],
};

/// Punto de una gráfica con sus medidas en el orden de las columnas de su tabla.
trait Measured {
    fn ts(&self) -> i64;
    fn values(&self) -> Vec<f64>;
}

impl Measured for Point {
    fn ts(&self) -> i64 {
        self.ts
    }
    fn values(&self) -> Vec<f64> {
        vec![
            self.cpu_pct,
            self.mem_bytes as f64,
            self.disk_rd_bps,
            self.disk_wr_bps,
            self.net_rx_bps,
            self.net_tx_bps,
        ]
    }
}

impl Measured for NodePoint {
    fn ts(&self) -> i64 {
        self.ts
    }
    fn values(&self) -> Vec<f64> {
        vec![
            self.cpu_pct,
            self.io_pct,
            self.load1,
            self.mem_bytes as f64,
            self.swap_bytes as f64,
            self.disk_bytes as f64,
            self.net_rx_bps,
            self.net_tx_bps,
        ]
    }
}

/// Las medias de los puntos del tramo y, detrás, los máximos; `None` sin puntos.
fn summarize<P: Measured>(points: &VecDeque<P>, range: &std::ops::Range<i64>) -> Option<Vec<f64>> {
    let rows: Vec<_> = points
        .iter()
        .filter(|p| range.contains(&p.ts()))
        .map(P::values)
        .collect();
    let columns = 0..rows.first()?.len();
    let avg = |i: usize| rows.iter().map(|r| r[i]).sum::<f64>() / rows.len() as f64;
    let max = |i: usize| rows.iter().map(|r| r[i]).fold(0.0, f64::max);
    Some(columns.clone().map(avg).chain(columns.map(max)).collect())
}

/// Guarda el tramo que empieza en `window` (segundos Unix), rehace los tramos mayores que lo contienen
/// y borra lo que ya no enseña ninguna gráfica.
async fn store_window(s: &AppState, window: i64) -> Result<(), sqlx::Error> {
    let range = window * 1000..(window + WINDOW) * 1000;
    let (vms, nodes): (Vec<_>, Vec<_>) = {
        let st = s.metrics.state();
        let vms = st.vms.iter();
        let vms = vms.filter_map(|(id, v)| Some((id.to_string(), summarize(&v.points, &range)?)));
        let nodes = st.nodes.iter();
        let nodes = nodes.filter_map(|(id, n)| Some((id.clone(), summarize(&n.points, &range)?)));
        (vms.collect(), nodes.collect())
    };
    let mut tx = s.pool.begin().await?;
    store_rows(&mut tx, &VMS, window, vms).await?;
    store_rows(&mut tx, &NODES, window, nodes).await?;
    tx.commit().await
}

async fn store_rows(
    tx: &mut sqlx::SqliteConnection,
    table: &Table,
    window: i64,
    rows: Vec<(String, Vec<f64>)>,
) -> Result<(), sqlx::Error> {
    // Todo lo que entra en el SQL son las constantes de `Table`.
    let Table {
        name,
        key,
        owner,
        columns,
    } = table;
    for (id, values) in rows {
        // La VM o el nodo pueden haberse borrado desde la última ronda.
        let marks = "?, ".repeat(values.len() + 1);
        let from = match owner {
            Some(owner) => format!("{owner} WHERE id = ?"),
            None => "(SELECT ? AS id)".to_owned(),
        };
        let sql = format!("INSERT OR REPLACE INTO {name} SELECT id, {marks}? FROM {from}");
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(WINDOW)
            .bind(window);
        for v in values {
            q = q.bind(v);
        }
        q.bind(id).execute(&mut *tx).await?;
    }
    let avg = columns.iter().map(|c| format!("avg({c})"));
    let max = columns.iter().map(|c| format!("max({c}_max)"));
    let merged = avg.chain(max).collect::<Vec<_>>().join(", ");
    for period in Period::STORED {
        let (_, step) = period.span_and_step();
        if step > WINDOW {
            let bucket = window - window.rem_euclid(step);
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT OR REPLACE INTO {name} SELECT {key}, ?1, ?2, {merged}
                 FROM {name} WHERE step = ?3 AND ts >= ?2 AND ts < ?2 + ?1 GROUP BY {key}"
            )))
            .bind(step)
            .bind(bucket)
            .bind(WINDOW)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {name} WHERE step = ? AND ts < ?"
        )))
        .bind(step)
        .bind(window - period.keep())
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Los puntos guardados de `id` hasta `now` (segundos Unix), en milisegundos y con sus medidas: la
/// media de cada tramo o su máximo.
async fn stored(
    s: &AppState,
    table: &Table,
    id: &str,
    period: Period,
    max: bool,
    now: i64,
) -> Result<Vec<(i64, Vec<f64>)>, sqlx::Error> {
    let (span, step) = period.span_and_step();
    let suffix = if max { "_max" } else { "" };
    let columns: String = table
        .columns
        .iter()
        .map(|c| format!(", {c}{suffix}"))
        .collect();
    let sql = format!(
        "SELECT ts{columns} FROM {} WHERE {} = ? AND step = ? AND ts >= ? ORDER BY ts",
        table.name, table.key
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .bind(step)
        .bind(now - span)
        .fetch_all(&s.pool)
        .await?;
    rows.iter()
        .map(|r| {
            let values = (1..=table.columns.len()).map(|i| r.try_get(i));
            Ok((
                r.try_get::<i64, _>(0)? * 1000,
                values.collect::<Result<_, _>>()?,
            ))
        })
        .collect()
}

pub async fn stored_history(
    s: &AppState,
    id: Uuid,
    period: Period,
    max: bool,
    now: i64,
) -> Result<Vec<Point>, sqlx::Error> {
    let rows = stored(s, &VMS, &id.to_string(), period, max, now).await?;
    let point = |(ts, v): (i64, Vec<f64>)| Point {
        ts,
        cpu_pct: v[0],
        mem_bytes: v[1] as u64,
        disk_rd_bps: v[2],
        disk_wr_bps: v[3],
        net_rx_bps: v[4],
        net_tx_bps: v[5],
    };
    Ok(rows.into_iter().map(point).collect())
}

pub async fn stored_node_history(
    s: &AppState,
    id: &str,
    period: Period,
    max: bool,
    now: i64,
) -> Result<Vec<NodePoint>, sqlx::Error> {
    let rows = stored(s, &NODES, id, period, max, now).await?;
    let point = |(ts, v): (i64, Vec<f64>)| NodePoint {
        ts,
        cpu_pct: v[0],
        io_pct: v[1],
        load1: v[2],
        mem_bytes: v[3] as u64,
        swap_bytes: v[4] as u64,
        disk_bytes: v[5] as u64,
        net_rx_bps: v[6],
        net_tx_bps: v[7],
    };
    Ok(rows.into_iter().map(point).collect())
}

/// Uso de un almacén, para su gráfica.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ToSchema)]
pub struct StorePoint {
    /// Milisegundos Unix.
    pub ts: i64,
    pub used_bytes: u64,
    /// 0 si no se sabe: un S3 no lo dice.
    pub total_bytes: u64,
}

/// Clave de un almacén en `store_metrics`; `node`, si es de uno solo.
pub(crate) fn store_key(node: Option<&str>, name: &str) -> String {
    node.map_or(name.to_owned(), |n| format!("{n}/{name}"))
}

/// Guarda lo que ocupa ahora cada almacén como el tramo que empieza en `window`. El espacio cambia
/// despacio: basta una muestra por tramo. De un S3, lo que ocupan sus copias.
async fn store_spaces(s: &AppState, window: i64) -> Result<(), ApiError> {
    let all = crate::api::backup_stores::all_status(s).await?;
    let rows = all.iter().filter_map(|st| {
        let (used, total) = match (st.total, st.free) {
            (Some(total), Some(free)) => (total.saturating_sub(free) as f64, total as f64),
            _ if st.kind == StoreKind::S3 => (st.backup_bytes as f64, 0.0),
            _ => return None,
        };
        let key = store_key(st.node.as_deref(), &st.name);
        Some((key, vec![used, total, used, total]))
    });
    let mut tx = s.pool.begin().await?;
    store_rows(&mut tx, &STORES, window, rows.collect()).await?;
    Ok(tx.commit().await?)
}

/// El de la última hora sale también de la base: un punto cada 5 min.
pub async fn stored_store_history(
    s: &AppState,
    (node, name): (Option<&str>, &str),
    period: Period,
    max: bool,
    now: i64,
) -> Result<Vec<StorePoint>, sqlx::Error> {
    let stored_as = match period {
        Period::Hour => Period::Day,
        p => p,
    };
    let rows = stored(s, &STORES, &store_key(node, name), stored_as, max, now).await?;
    let from = (now - period.span_and_step().0) * 1000;
    let point = |(ts, v): (i64, Vec<f64>)| StorePoint {
        ts,
        used_bytes: v[0] as u64,
        total_bytes: v[1] as u64,
    };
    let rows = rows.into_iter().filter(|(ts, _)| *ts >= from);
    Ok(rows.map(point).collect())
}

pub fn spawn_collector(s: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = interval(PERIOD);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let window = || now_ms() / 1000 / WINDOW * WINDOW;
        let mut current = window();
        loop {
            tick.tick().await;
            collect_once(&s).await;
            if window() != current {
                if let Err(e) = store_window(&s, current).await {
                    warn!("historial de métricas: {e}");
                }
                // Aparte: un NFS que no contesta no debe retrasar las demás muestras.
                let s = s.clone();
                tokio::spawn(async move {
                    if let Err(e) = store_spaces(&s, current).await {
                        warn!("historial de los almacenes: {e:?}");
                    }
                });
                current = window();
            }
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

        // En 2 s, 100 ticks: 50 ocupados y 25 esperando al disco.
        let mut cur = h(60, 200);
        (cur.iowait_ticks, cur.net_rx_bytes) = (25, 4000);
        (cur.swap_total, cur.swap_free) = (8, 5);
        let p = node_point((1000, &h(10, 100)), &cur, 3000).unwrap();
        assert_eq!((p.cpu_pct, p.io_pct, p.net_rx_bps), (50.0, 25.0, 2000.0));
        assert_eq!((p.ts, p.mem_bytes, p.swap_bytes), (3000, 60, 3));
        assert!(node_point((0, &h(5, 50)), &h(1, 10), 5).is_none());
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
    async fn store_space_is_kept_per_store_and_node() {
        let app = TestApp::new().await;
        *app.node.thin_pools.lock().unwrap() = vec![nidal_common::ThinPool {
            name: "vg0/vms".into(),
            size: 100,
            free: 60,
            ..Default::default()
        }];
        let nas = json!({"name": "nas", "server": "nas.lan", "export": "/srv"});
        app.call("POST", "/api/backup-stores", Some(nas)).await;
        let window = now_ms() / 1000 / WINDOW * WINDOW;
        for (at, free) in [(window - 3 * WINDOW, 700), (window, 400)] {
            *app.node.mounted.lock().unwrap() = [("nas".into(), Some((1000, free)))].into();
            store_spaces(&app.state, at).await.unwrap();
        }
        // Sin contestar no hay punto: no es que esté vacío.
        app.node.mounted.lock().unwrap().insert("nas".into(), None);
        store_spaces(&app.state, window + WINDOW).await.unwrap();

        let get = async |url: &str| {
            let (st, v) = app.call("GET", url, None).await;
            assert_eq!(st, StatusCode::OK, "{v}");
            let used =
                |p: &serde_json::Value| (p["used_bytes"].as_u64(), p["total_bytes"].as_u64());
            v.as_array().unwrap().iter().map(used).collect::<Vec<_>>()
        };
        let nas = [(Some(300), Some(1000)), (Some(600), Some(1000))];
        assert_eq!(get("/api/stores/nas/metrics").await, nas);
        assert_eq!(get("/api/stores/nas/metrics?period=day").await, nas);
        let pool = "/api/stores/vg0%2Fvms/metrics?node=local&period=day";
        assert_eq!(get(pool).await, [(Some(40), Some(100)); 3]);
        assert!(get("/api/stores/vg0%2Fvms/metrics").await.is_empty());

        app.call("DELETE", "/api/backup-stores/nas", None).await;
        assert!(get("/api/stores/nas/metrics?period=year").await.is_empty());
    }

    #[tokio::test]
    async fn usage_is_stored_in_growing_steps_and_old_points_go_away() {
        let app = TestApp::new().await;
        let id = running_vm(&app).await;
        let uuid: Uuid = id.parse().unwrap();
        // Medianoche: el primer tramo de todos los periodos.
        let day0 = 20_000 * DAY;
        let fill = |window: i64, cpus: [f64; 2]| {
            let mut st = app.state.metrics.state();
            let points = &mut st.vms.entry(uuid).or_default().points;
            points.clear();
            for (i, cpu_pct) in cpus.into_iter().enumerate() {
                points.push_back(Point {
                    ts: (window + i as i64 * 5) * 1000,
                    cpu_pct,
                    mem_bytes: 100,
                    disk_rd_bps: 0.0,
                    disk_wr_bps: 0.0,
                    net_rx_bps: 0.0,
                    net_tx_bps: 0.0,
                });
            }
        };
        fill(day0, [10.0, 30.0]);
        store_window(&app.state, day0).await.unwrap();
        fill(day0 + WINDOW, [50.0, 70.0]);
        store_window(&app.state, day0 + WINDOW).await.unwrap();

        let now = day0 + 2 * WINDOW;
        let get = async |period, max| -> Vec<(i64, f64)> {
            let points = stored_history(&app.state, uuid, period, max, now).await;
            let short = |p: &Point| (p.ts / 1000 - day0, p.cpu_pct.round());
            points.unwrap().iter().map(short).collect()
        };
        assert_eq!(get(Period::Day, false).await, [(0, 20.0), (WINDOW, 60.0)]);
        assert_eq!(get(Period::Day, true).await, [(0, 30.0), (WINDOW, 70.0)]);
        for period in [Period::Week, Period::Month, Period::Year] {
            assert_eq!(get(period, false).await, [(0, 40.0)], "{period:?}");
            assert_eq!(get(period, true).await, [(0, 70.0)], "{period:?}");
        }

        // Apagada no deja puntos; tres días después solo quedan los tramos largos.
        app.state.metrics.state().vms.clear();
        store_window(&app.state, day0 + 3 * DAY).await.unwrap();
        assert!(get(Period::Day, false).await.is_empty());
        assert_eq!(get(Period::Year, true).await, [(0, 70.0)]);

        for (query, status) in [
            ("?period=year&max=true", StatusCode::OK),
            ("?period=siglo", StatusCode::BAD_REQUEST),
        ] {
            let path = format!("/api/instances/{id}/metrics{query}");
            assert_eq!(app.call("GET", &path, None).await.0, status, "{query}");
        }
        app.call("DELETE", "/api/instances/web", None).await;
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM vm_metrics")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(left, 0);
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
        // Sus gráficas, y lo que se guarda de ellas.
        let path = "/api/nodes/n2/metrics";
        let (st, v) = app.call("GET", path, None).await;
        assert_eq!((st, v.as_array().map(Vec::len)), (StatusCode::OK, Some(1)));
        assert_eq!(v[0]["cpu_pct"], 50.0);
        let window = v[0]["ts"].as_i64().unwrap() / 1000 / WINDOW * WINDOW;
        sqlx::query("INSERT INTO nodes (id, name, created_at) VALUES ('n2', 'dos', 0)")
            .execute(&app.pool)
            .await
            .unwrap();
        store_window(&app.state, window).await.unwrap();
        for query in ["?period=day", "?period=year&max=true"] {
            let (_, v) = app.call("GET", &format!("{path}{query}"), None).await;
            assert_eq!(v[0]["cpu_pct"], 50.0, "{query}: {v}");
            assert_eq!(v[0]["mem_bytes"].as_u64(), Some(u.point.mem_used_bytes));
        }
        let (st, _) = app.call("GET", "/api/nodes/n9/metrics", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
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
