//! Historial de métricas y flujo SSE en vivo.

use std::convert::Infallible;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::Stream;
use tokio::sync::broadcast::error::RecvError;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::instances::resolve_as;
use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::metrics::{HostPoint, Point, Snapshot};
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(node_metrics))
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

#[utoipa::path(get, path = "/api/instances/{id}/metrics", params(("id" = String, Path, description = "UUID o nombre")), responses(
    (status = 200, body = Vec<Point>, description = "Hasta 1 h, un punto cada 5 s"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn instance_metrics(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<Vec<Point>>, ApiError> {
    let id = resolve_as(&s, &u, &key, Priv::VmAudit).await?;
    Ok(Json(s.metrics.vm_history(id)))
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
