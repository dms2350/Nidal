//! Servidores externos de métricas: cada 10 s se les manda el último uso de cada nodo y cada VM (docs/fase57-plan.md).
//!
//! Sin cola: lo que un servidor caído no recibe se pierde, y Nidal conserva su propio historial.

use std::fmt::Write;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::FieldError;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::time::{MissedTickBehavior, interval, timeout};
use tracing::{info, warn};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::users::unique_or;
use crate::AppState;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;

const PERIOD: Duration = Duration::from_secs(10);
const SEND_TIMEOUT: Duration = Duration::from_secs(8);
/// Un punto más viejo ya se mandó, o su nodo no responde.
const FRESH_MS: i64 = 11_000;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_servers, create_server))
        .routes(routes!(update_server, delete_server))
        .routes(routes!(test_server))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
enum MetricKind {
    /// InfluxDB 2 o 3, y lo que acepte su API de escritura v2.
    Influxdb,
    /// Graphite, en texto por TCP.
    Graphite,
}

#[derive(Clone, sqlx::FromRow)]
struct Server {
    id: String,
    name: String,
    kind: MetricKind,
    address: String,
    org: String,
    bucket: String,
    token: String,
    prefix: String,
    enabled: bool,
}

#[derive(Serialize, ToSchema)]
struct MetricServer {
    id: String,
    name: String,
    kind: MetricKind,
    /// InfluxDB: su URL. Graphite: `servidor:puerto`.
    address: String,
    org: String,
    bucket: String,
    /// Principio de cada ruta de Graphite.
    prefix: String,
    enabled: bool,
    /// Por qué falló el último envío; sin él, fue bien o aún no ha habido ninguno.
    error: Option<String>,
}

#[derive(Deserialize, ToSchema)]
struct MetricServerRequest {
    name: String,
    kind: MetricKind,
    address: String,
    #[serde(default)]
    org: String,
    #[serde(default)]
    bucket: String,
    /// Obligatoria al crear uno de InfluxDB. Al cambiar, sin ella sigue la que hay, si la dirección es la misma.
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    prefix: String,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

/// Una medida: `kind` es `vm` o `node`.
struct Sample {
    kind: &'static str,
    tags: Vec<(&'static str, String)>,
    ts_ms: i64,
    values: Vec<(&'static str, f64)>,
}

/// Etiqueta del protocolo de líneas de InfluxDB.
fn escape(tag: &str) -> String {
    let mut out = String::with_capacity(tag.len());
    for c in tag.chars().filter(|c| !c.is_control()) {
        if matches!(c, ',' | '=' | ' ' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn influx_lines(samples: &[Sample]) -> String {
    let mut out = String::new();
    for s in samples {
        let _ = write!(out, "nidal_{}", s.kind);
        for (k, v) in s.tags.iter().filter(|(_, v)| !v.is_empty()) {
            let _ = write!(out, ",{k}={}", escape(v));
        }
        for (i, (k, v)) in s.values.iter().enumerate() {
            let _ = write!(out, "{}{k}={v}", if i == 0 { ' ' } else { ',' });
        }
        let _ = writeln!(out, " {}", s.ts_ms);
    }
    out
}

/// `prefijo.vm.web.cpu_pct 12.5 1700000000`. Un punto o un espacio en un nombre partiría la ruta.
fn graphite_lines(samples: &[Sample], prefix: &str) -> String {
    let mut out = String::new();
    for s in samples {
        let name: String = s.tags[0]
            .1
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        for (k, v) in &s.values {
            let _ = writeln!(out, "{prefix}.{}.{name}.{k} {v} {}", s.kind, s.ts_ms / 1000);
        }
    }
    out
}

/// Último uso de cada nodo y de cada VM en marcha, si es reciente.
async fn samples(s: &AppState) -> Result<Vec<Sample>, sqlx::Error> {
    let fresh = now() * 1000 - FRESH_MS;
    let nodes: Vec<(String, String)> = sqlx::query_as("SELECT id, name FROM nodes ORDER BY name")
        .fetch_all(&s.pool)
        .await?;
    let vms: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT i.id, i.name, n.name FROM instances i JOIN nodes n ON n.id = i.node_id ORDER BY i.name",
    )
    .fetch_all(&s.pool)
    .await?;
    let mut out = vec![];
    for (id, name) in nodes {
        let Some(p) = s.metrics.node_usage(&id).map(|u| u.point) else {
            continue;
        };
        out.push(Sample {
            kind: "node",
            tags: vec![("node", name)],
            ts_ms: p.ts,
            values: vec![
                ("cpu_pct", p.cpu_pct),
                ("load1", p.load1),
                ("mem_used_bytes", p.mem_used_bytes as f64),
                ("mem_total_bytes", p.mem_total_bytes as f64),
                ("disk_used_bytes", p.disk_used_bytes as f64),
                ("disk_total_bytes", p.disk_total_bytes as f64),
            ],
        });
    }
    for (id, name, node) in vms {
        let last = Uuid::parse_str(&id)
            .ok()
            .and_then(|id| s.metrics.last_vm_point(id));
        let Some(p) = last else { continue };
        out.push(Sample {
            kind: "vm",
            tags: vec![("vm", name), ("vm_id", id), ("node", node)],
            ts_ms: p.ts,
            values: vec![
                ("cpu_pct", p.cpu_pct),
                ("mem_bytes", p.mem_bytes as f64),
                ("disk_read_bps", p.disk_rd_bps),
                ("disk_write_bps", p.disk_wr_bps),
                ("net_in_bps", p.net_rx_bps),
                ("net_out_bps", p.net_tx_bps),
            ],
        });
    }
    out.retain(|x| x.ts_ms >= fresh);
    Ok(out)
}

async fn send(server: &Server, samples: &[Sample]) -> anyhow::Result<()> {
    match server.kind {
        MetricKind::Influxdb => {
            let mut url = Url::parse(&server.address)?;
            url.path_segments_mut()
                .map_err(|()| anyhow::anyhow!("dirección no válida"))?
                .pop_if_empty()
                .extend(["api", "v2", "write"]);
            let proxy = nidal_common::proxy_for(&server.address).await;
            // La clave no se va detrás de una redirección.
            let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
            let res = super::about::through(client, proxy)?
                .build()?
                .post(url)
                .query(&[
                    ("org", &*server.org),
                    ("bucket", &*server.bucket),
                    ("precision", "ms"),
                ])
                .header("Authorization", format!("Token {}", server.token))
                .body(influx_lines(samples))
                .send()
                .await
                .map_err(|e| anyhow::Error::from(e.without_url()))?;
            let status = res.status();
            if !status.is_success() {
                let body = res.text().await.unwrap_or_default();
                let body: String = body.chars().take(200).collect();
                anyhow::bail!("el servidor respondió {status}: {body}");
            }
        }
        MetricKind::Graphite => {
            let mut c = tokio::net::TcpStream::connect(&server.address).await?;
            c.write_all(graphite_lines(samples, &server.prefix).as_bytes())
                .await?;
            c.shutdown().await?;
        }
    }
    Ok(())
}

async fn send_in_time(server: &Server, samples: &[Sample]) -> Result<(), String> {
    match timeout(SEND_TIMEOUT, send(server, samples)).await {
        Ok(r) => r.map_err(|e| format!("{e:#}")),
        Err(_) => Err("no contesta a tiempo".into()),
    }
}

async fn servers(s: &AppState) -> Result<Vec<Server>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, kind, address, org, bucket, token, prefix, enabled FROM metric_servers ORDER BY name",
    )
    .fetch_all(&s.pool)
    .await
}

async fn send_all(s: &AppState) -> Result<(), sqlx::Error> {
    let on: Vec<Server> = servers(s)
        .await?
        .into_iter()
        .filter(|x| x.enabled)
        .collect();
    if on.is_empty() {
        return Ok(());
    }
    let data = samples(s).await?;
    if data.is_empty() {
        return Ok(());
    }
    let sent = on.iter().map(|x| async {
        let r = send_in_time(x, &data).await;
        note(s, x, r);
    });
    futures_util::future::join_all(sent).await;
    Ok(())
}

/// Guarda cómo fue el envío; al registro solo va cuando cambia, no cada 10 s.
fn note(s: &AppState, x: &Server, r: Result<(), String>) {
    let mut errors = s.metric_errors.lock().unwrap_or_else(|e| e.into_inner());
    match r {
        Ok(()) => {
            if errors.remove(&x.id).is_some() {
                info!("el servidor de métricas {} vuelve a funcionar", x.name);
            }
        }
        Err(e) => {
            if errors.get(&x.id) != Some(&e) {
                warn!("servidor de métricas {}: {e}", x.name);
            }
            errors.insert(x.id.clone(), e);
        }
    }
}

pub fn spawn_sender(s: AppState) {
    tokio::spawn(async move {
        let mut tick = interval(PERIOD);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if let Err(e) = send_all(&s).await {
                warn!("servidores de métricas: {e}");
            }
        }
    });
}

/// `servidor:puerto`, con un nombre o una IP.
fn is_host_port(s: &str) -> bool {
    Url::parse(&format!("tcp://{s}")).is_ok_and(|u| {
        u.host_str().is_some_and(|h| !h.is_empty())
            && u.port().is_some_and(|p| p > 0)
            && u.path().is_empty()
            && u.username().is_empty()
            && u.query().is_none()
            && u.fragment().is_none()
    })
}

/// Comprueba la petición y devuelve lo que se guarda; `old` es lo que había, si se está cambiando.
fn check(req: MetricServerRequest, id: String, old: Option<&Server>) -> Result<Server, ApiError> {
    let trim = |s: &str| s.trim().to_owned();
    let influx = req.kind == MetricKind::Influxdb;
    let address = trim(&req.address).trim_end_matches('/').to_owned();
    // La clave guardada no va a otro servidor.
    let kept = old.filter(|o| o.kind == req.kind && o.address == address);
    let token = req
        .token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .or(kept.map(|o| o.token.as_str()))
        .filter(|_| influx)
        .unwrap_or_default()
        .to_owned();
    let server = Server {
        id,
        name: trim(&req.name),
        kind: req.kind,
        org: if influx {
            trim(&req.org)
        } else {
            String::new()
        },
        bucket: if influx {
            trim(&req.bucket)
        } else {
            String::new()
        },
        prefix: match (influx, trim(&req.prefix)) {
            (true, _) => String::new(),
            (false, p) if p.is_empty() => "nidal".into(),
            (false, p) => p,
        },
        address,
        token,
        enabled: req.enabled,
    };
    let mut errs = vec![];
    let mut bad = |field, message: &str| {
        errs.push(FieldError {
            field,
            message: message.into(),
        })
    };
    if server.name.is_empty() || server.name.chars().count() > 64 {
        bad("name", "de 1 a 64 caracteres");
    }
    if influx {
        let ok = Url::parse(&server.address).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
        });
        if !ok {
            bad("address", "una dirección como https://influx.lan:8086");
        }
        if server.bucket.is_empty() {
            bad("bucket", "en qué bucket se guardan");
        }
        if server.token.is_empty() || !server.token.bytes().all(|b| b.is_ascii_graphic()) {
            bad(
                "token",
                "una clave con permiso para escribir en ese servidor",
            );
        }
    } else {
        if !is_host_port(&server.address) {
            bad("address", "servidor y puerto, como graphite.lan:2003");
        }
        let word = |p: &str| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        };
        if !server.prefix.split('.').all(word) {
            bad(
                "prefix",
                "letras, números, guiones y puntos, como casa.nidal",
            );
        }
    }
    if errs.is_empty() {
        Ok(server)
    } else {
        Err(ApiError::Validation(errs))
    }
}

async fn find(s: &AppState, id: &str) -> Result<Server, ApiError> {
    let mut all = servers(s).await?.into_iter();
    all.find(|x| x.id == id)
        .ok_or_else(|| ApiError::NotFound("servidor de métricas no encontrado".into()))
}

fn taken(name: &str) -> String {
    format!("ya hay un servidor de métricas llamado {name}")
}

#[utoipa::path(get, path = "/api/metric-servers", responses(
    (status = 200, body = Vec<MetricServer>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn list_servers(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<MetricServer>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let all = servers(&s).await?;
    let errors = s.metric_errors.lock().unwrap_or_else(|e| e.into_inner());
    let view = |x: Server| MetricServer {
        error: errors.get(&x.id).filter(|_| x.enabled).cloned(),
        id: x.id,
        name: x.name,
        kind: x.kind,
        address: x.address,
        org: x.org,
        bucket: x.bucket,
        prefix: x.prefix,
        enabled: x.enabled,
    };
    Ok(Json(all.into_iter().map(view).collect()))
}

#[utoipa::path(post, path = "/api/metric-servers", request_body = MetricServerRequest, responses(
    (status = 201, description = "Creado"),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 409, description = "Ya hay uno con ese nombre"),
))]
async fn create_server(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<MetricServerRequest>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let x = check(req, Uuid::new_v4().to_string(), None)?;
    let r = sqlx::query(
        "INSERT INTO metric_servers (id, name, kind, address, org, bucket, token, prefix, enabled, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&x.id)
    .bind(&x.name)
    .bind(x.kind)
    .bind(&x.address)
    .bind(&x.org)
    .bind(&x.bucket)
    .bind(&x.token)
    .bind(&x.prefix)
    .bind(x.enabled)
    .bind(now())
    .execute(&s.pool)
    .await;
    unique_or(r, || taken(&x.name))?;
    Ok(StatusCode::CREATED)
}

#[utoipa::path(put, path = "/api/metric-servers/{id}", params(("id" = String, Path, description = "ID del servidor")),
    request_body = MetricServerRequest, responses(
    (status = 204, description = "Cambiado"),
    (status = 400, description = "Datos no válidos; al cambiar la dirección hay que volver a dar la clave"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Ya hay uno con ese nombre"),
))]
async fn update_server(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<MetricServerRequest>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let old = find(&s, &id).await?;
    let x = check(req, id, Some(&old))?;
    let r = sqlx::query(
        "UPDATE metric_servers SET name = ?, kind = ?, address = ?, org = ?, bucket = ?, token = ?, prefix = ?, enabled = ?
         WHERE id = ?",
    )
    .bind(&x.name)
    .bind(x.kind)
    .bind(&x.address)
    .bind(&x.org)
    .bind(&x.bucket)
    .bind(&x.token)
    .bind(&x.prefix)
    .bind(x.enabled)
    .bind(&x.id)
    .execute(&s.pool)
    .await;
    unique_or(r, || taken(&x.name))?;
    // El fallo era de la configuración anterior.
    s.metric_errors
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&x.id);
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/metric-servers/{id}", params(("id" = String, Path, description = "ID del servidor")), responses(
    (status = 204, description = "Quitado; lo que ya recibió sigue allí"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn delete_server(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    find(&s, &id).await?;
    sqlx::query("DELETE FROM metric_servers WHERE id = ?")
        .bind(&id)
        .execute(&s.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/metric-servers/{id}/test", params(("id" = String, Path, description = "ID del servidor")), responses(
    (status = 204, description = "Ha recibido las últimas medidas"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "No se le pudieron mandar"),
))]
async fn test_server(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let x = find(&s, &id).await?;
    let data = samples(&s).await?;
    if data.is_empty() {
        return Err(ApiError::Conflict(
            "todavía no hay medidas: prueba en unos segundos".into(),
        ));
    }
    let r = send_in_time(&x, &data).await;
    note(&s, &x, r.clone());
    r.map_err(|e| ApiError::Conflict(format!("no se pudo enviar a {}: {e}", x.name)))?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::AsyncReadExt;
    use tokio::sync::mpsc;

    use super::*;
    use crate::testutil::TestApp;

    fn sample() -> Sample {
        Sample {
            kind: "vm",
            tags: vec![("vm", "web 1,a=b".into()), ("node", String::new())],
            ts_ms: 1_700_000_000_500,
            values: vec![("cpu_pct", 12.5), ("mem_bytes", 1024.0)],
        }
    }

    #[test]
    fn names_cannot_break_the_formats() {
        assert_eq!(
            influx_lines(&[sample()]),
            "nidal_vm,vm=web\\ 1\\,a\\=b cpu_pct=12.5,mem_bytes=1024 1700000000500\n"
        );
        assert_eq!(
            graphite_lines(&[sample()], "casa.nidal"),
            "casa.nidal.vm.web_1_a_b.cpu_pct 12.5 1700000000\ncasa.nidal.vm.web_1_a_b.mem_bytes 1024 1700000000\n"
        );
    }

    #[tokio::test]
    async fn sends_to_both_kinds_and_reports_failures() {
        let app = TestApp::new().await;
        let (tx, mut rx) = mpsc::channel(4);
        let influx = axum::Router::new().route(
            "/base/api/v2/write",
            axum::routing::post(
                move |headers: axum::http::HeaderMap, uri: axum::http::Uri, body: String| async move {
                    let auth = headers["authorization"].to_str().unwrap().to_owned();
                    let ok = auth == "Token clave";
                    tx.send((uri.query().unwrap_or_default().to_owned(), body)).await.unwrap();
                    if ok { StatusCode::NO_CONTENT } else { StatusCode::UNAUTHORIZED }
                },
            ),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let influx_at = format!("http://{}/base/", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, influx).await });

        let create = async |body| app.call("POST", "/api/metric-servers", Some(body)).await;
        for bad in [
            json!({"name": "", "kind": "graphite", "address": "a:1"}),
            json!({"name": "g", "kind": "graphite", "address": "sin-puerto"}),
            json!({"name": "g", "kind": "graphite", "address": "a:1", "prefix": "a..b"}),
            json!({"name": "i", "kind": "influxdb", "address": "ftp://a", "bucket": "b", "token": "t"}),
            json!({"name": "i", "kind": "influxdb", "address": "http://a", "token": "t"}),
            json!({"name": "i", "kind": "influxdb", "address": "http://a", "bucket": "b"}),
        ] {
            assert_eq!(
                create(bad.clone()).await.0,
                StatusCode::BAD_REQUEST,
                "{bad}"
            );
        }
        let i = json!({"name": "influx", "kind": "influxdb", "address": influx_at, "org": "casa", "bucket": "nidal", "token": "clave"});
        assert_eq!(create(i.clone()).await.0, StatusCode::CREATED);
        assert_eq!(create(i).await.0, StatusCode::CONFLICT);

        let list = async || app.call("GET", "/api/metric-servers", None).await.1;
        let v = list().await;
        assert!(!v.to_string().contains("clave"), "{v}");
        let url = format!("/api/metric-servers/{}", v[0]["id"].as_str().unwrap());
        let test = format!("{url}/test");
        // Hacen falta dos muestras para tener un uso.
        crate::metrics::collect_once(&app.state).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        crate::metrics::collect_once(&app.state).await;
        let (st, v) = app.call("POST", &test, None).await;
        assert_eq!(st, StatusCode::NO_CONTENT, "{v}");
        let (query, body) = rx.recv().await.unwrap();
        assert_eq!(query, "org=casa&bucket=nidal&precision=ms");
        assert!(body.starts_with("nidal_node,node="), "{body}");

        // La clave se conserva con la misma dirección, y no se manda a otra.
        let change = |addr: &str, token: Option<&str>| json!({"name": "influx", "kind": "influxdb", "address": addr, "bucket": "nidal", "token": token});
        let put = async |body| app.call("PUT", &url, Some(body)).await.0;
        assert_eq!(
            put(change("http://otro", None)).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(put(change(&influx_at, None)).await, StatusCode::NO_CONTENT);
        assert_eq!(
            app.call("POST", &test, None).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            put(change(&influx_at, Some("mala"))).await,
            StatusCode::NO_CONTENT
        );
        send_all(&app.state).await.unwrap();
        let v = list().await;
        assert!(v[0]["error"].as_str().unwrap().contains("401"), "{v}");
        assert_eq!(
            app.call("DELETE", &url, None).await.0,
            StatusCode::NO_CONTENT
        );

        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let g = json!({"name": "graphite", "kind": "graphite", "address": l.local_addr().unwrap().to_string()});
        assert_eq!(create(g).await.0, StatusCode::CREATED);
        let read = tokio::spawn(async move {
            let mut text = String::new();
            l.accept()
                .await
                .unwrap()
                .0
                .read_to_string(&mut text)
                .await
                .unwrap();
            text
        });
        send_all(&app.state).await.unwrap();
        let text = read.await.unwrap();
        assert!(
            text.starts_with("nidal.node.") && text.contains(".cpu_pct "),
            "{text}"
        );
        assert_eq!(list().await[0]["error"], json!(null));
    }
}
