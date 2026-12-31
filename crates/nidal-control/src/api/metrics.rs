//! Historial de métricas y flujo SSE en vivo.

use std::convert::Infallible;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::Stream;
use serde::Deserialize;
use tokio::sync::broadcast::error::RecvError;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::instances::resolve_as;
use crate::AppState;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::metrics::{self, HostPoint, NodePoint, Period, Point, Snapshot, StorePoint};
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(node_metrics))
        .routes(routes!(metrics_of_node))
        .routes(routes!(metrics_of_store))
        .routes(routes!(instance_metrics))
        .routes(routes!(metrics_stream))
}

#[utoipa::path(get, path = "/api/node/metrics", responses(
    (status = 200, body = Vec<HostPoint>, description = "Hasta 1 h, un punto cada 5 s"),
    (status = 401, description = "Sin credenciales"),
))]
async fn node_metrics(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<HostPoint>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(s.metrics.host_history()))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct HistoryQuery {
    /// `hour` (por defecto), un punto cada 5 s; `day`, cada 5 min; `week`, cada 30 min; `month`, cada
    /// 2 h; `year`, uno al día.
    #[serde(default)]
    #[param(inline)]
    period: Period,
    /// El máximo de cada tramo en vez de la media. En la última hora no cambia nada.
    #[serde(default)]
    max: bool,
}

/// Uso de un nodo cualquiera, para sus gráficas.
#[utoipa::path(get, path = "/api/nodes/{id}/metrics",
    params(("id" = String, Path, description = "Id del nodo"), HistoryQuery), responses(
    (status = 200, body = Vec<NodePoint>, description = "Puntos del periodo, del más antiguo al más reciente"),
    (status = 400, description = "Periodo no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe"),
))]
async fn metrics_of_node(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<Vec<NodePoint>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    if !s.nodes.read().unwrap().contains_key(&id) {
        return Err(ApiError::NotFound(format!("no existe el nodo {id}")));
    }
    Ok(Json(match q.period {
        Period::Hour => s.metrics.node_history(&id),
        period => metrics::stored_node_history(&s, &id, period, q.max, now()).await?,
    }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct StoreOwner {
    /// Id del nodo, si el almacén es de uno solo: su carpeta `local` o un pool de LVM-thin.
    node: Option<String>,
}

/// Espacio usado de un almacén, para su gráfica: un punto cada 5 min como mucho.
#[utoipa::path(get, path = "/api/stores/{name}/metrics",
    params(("name" = String, Path, description = "Almacén, como en `GET /api/stores`"), StoreOwner, HistoryQuery), responses(
    (status = 200, body = Vec<StorePoint>, description = "Puntos del periodo, del más antiguo al más reciente; vacío si no hay ninguno de ese almacén"),
    (status = 400, description = "Periodo no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Audit"),
))]
async fn metrics_of_store(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
    Query(owner): Query<StoreOwner>,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<Vec<StorePoint>>, ApiError> {
    u.require(Priv::DatastoreAudit, None)?;
    let store = (owner.node.as_deref(), name.as_str());
    let points = metrics::stored_store_history(&s, store, q.period, q.max, now()).await?;
    Ok(Json(points))
}

#[utoipa::path(get, path = "/api/instances/{id}/metrics",
    params(("id" = String, Path, description = "UUID, número o nombre"), HistoryQuery), responses(
    (status = 200, body = Vec<Point>, description = "Puntos del periodo, del más antiguo al más reciente"),
    (status = 400, description = "Periodo no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn instance_metrics(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<Vec<Point>>, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmAudit).await?;
    Ok(Json(match q.period {
        Period::Hour => s.metrics.vm_history(id),
        period => metrics::stored_history(&s, id, period, q.max, now()).await?,
    }))
}

#[utoipa::path(get, path = "/api/metrics/stream", responses(
    (status = 200, content_type = "text/event-stream", body = Snapshot,
     description = "Eventos `metrics`, uno cada 5 s, con un `Snapshot` en JSON"),
    (status = 401, description = "Sin credenciales"),
))]
async fn metrics_stream(
    State(s): State<AppState>,
    _u: AuthUser,
    headers: HeaderMap,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    // Se suscribe antes de responder: no se pierde la primera ronda.
    let rx = s.metrics.subscribe();
    let stream = futures_util::stream::unfold((rx, headers), move |(mut rx, headers)| {
        let pool = s.pool.clone();
        async move {
            loop {
                match rx.recv().await {
                    Ok(snap) => {
                        // Los permisos de ahora, no los de cuando se abrió.
                        let u = match AuthUser::from_headers(&pool, &headers).await {
                            Ok(u) => u,
                            Err(ApiError::Unauthorized) => return None,
                            Err(_) => continue,
                        };
                        // Cada usuario ve el host solo con Sys.Audit, y solo las VMs que puede ver.
                        let full = u.can(Priv::SysAudit, None) && u.can(Priv::VmAudit, None);
                        let ev = Event::default().event("metrics");
                        let ev = if full {
                            ev.json_data(&*snap)
                        } else {
                            let mut mine = (*snap).clone();
                            if !u.can(Priv::SysAudit, None) {
                                mine.host = None;
                            }
                            mine.vms.retain(|id, _| u.can(Priv::VmAudit, Some(id)));
                            ev.json_data(&mine)
                        };
                        if let Ok(ev) = ev {
                            return Some((Ok(ev), (rx, headers)));
                        }
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return None,
                }
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}
