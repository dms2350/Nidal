//! Rutas HTTP del `NodeApi` para `nidal-server --agent-only` (el mTLS lo pone el servidor).

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::post};
use nidal_common::{CALL_PATH, Call, NodeApi, Progress, RemoteError, TASK_PATH, Task, TaskLine};
use serde_json::{Value, to_value as v};
use tokio::sync::mpsc;

pub fn router(node: Arc<dyn NodeApi>) -> Router {
    Router::new()
        .route(CALL_PATH, post(call))
        .route(TASK_PATH, post(task))
        .with_state(node)
}

/// Responde NDJSON: una `TaskLine` por línea, la última `Done` o `Error`.
/// shortcut: si el control corta la conexión la tarea sigue hasta el final; cancelar llegará con M4.
async fn task(State(node): State<Arc<dyn NodeApi>>, Json(t): Json<Task>) -> Response {
    let (out, lines) = mpsc::channel::<TaskLine>(16);
    tokio::spawn(async move {
        let (ptx, mut prx) = mpsc::channel(16);
        let run = run_task(node.as_ref(), t, ptx);
        tokio::pin!(run);
        let result = loop {
            tokio::select! {
                Some(p) = prx.recv() => { let _ = out.send(TaskLine::Progress(p)).await; }
                r = &mut run => break r,
            }
        };
        while let Ok(p) = prx.try_recv() {
            let _ = out.send(TaskLine::Progress(p)).await;
        }
        let last = match result {
            Ok(bytes) => TaskLine::Done { bytes },
            Err(e) => {
                tracing::warn!("tarea remota fallida: {e:#}");
                TaskLine::Error(RemoteError::from(&e))
            }
        };
        let _ = out.send(last).await;
    });
    let body = futures_util::stream::unfold(lines, |mut rx| async move {
        let mut buf = serde_json::to_vec(&rx.recv().await?).ok()?;
        buf.push(b'\n');
        Some((Ok::<_, std::convert::Infallible>(buf), rx))
    });
    (
        [("content-type", "application/x-ndjson")],
        Body::from_stream(body),
    )
        .into_response()
}

async fn run_task(
    node: &dyn NodeApi,
    t: Task,
    p: mpsc::Sender<Progress>,
) -> anyhow::Result<Option<u64>> {
    match t {
        Task::DownloadIso(spec) => return Ok(Some(node.download_iso(&spec, p).await?)),
        Task::Backup { id, file } => return Ok(Some(node.backup(id, &file, p).await?)),
        Task::ImportDisk { token, name } => node.import_disk(token, &name, p).await?,
        Task::RestoreBackup { id, file } => node.restore_backup(id, &file, p).await?,
        Task::BackupToImage { file, name } => node.backup_to_image(&file, &name, p).await?,
        Task::CloneDisk { id, image } => node.clone_disk(id, &image, p).await?,
    }
    Ok(None)
}

async fn call(State(node): State<Arc<dyn NodeApi>>, Json(c): Json<Call>) -> Response {
    match dispatch(node.as_ref(), c).await {
        Ok(value) => Json(value).into_response(),
        Err(e) => {
            tracing::warn!("llamada remota fallida: {e:#}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(RemoteError::from(&e)),
            )
                .into_response()
        }
    }
}

async fn dispatch(node: &dyn NodeApi, c: Call) -> anyhow::Result<Value> {
    Ok(match c {
        Call::EnsureNetwork(n) => v(node.ensure_network(&n).await?)?,
        Call::SetDhcpHosts(h) => v(node.set_dhcp_hosts(&h).await?)?,
        Call::ApplyFirewall(f) => v(node.apply_firewall(&f).await?)?,
        Call::BridgeExists(name) => v(node.bridge_exists(&name).await?)?,
        Call::ObservedIps => v(node.observed_ips().await?)?,
        Call::RuntimeInfo(id) => v(node.runtime_info(id).await?)?,
        Call::HostJustBooted => v(node.host_just_booted().await?)?,
        Call::StartUpgrade(ver) => v(node.start_upgrade(&ver).await?)?,
        Call::ListImages => v(node.list_images().await?)?,
        Call::CreateInstance(s) => v(node.create_instance(&s).await?)?,
        Call::Start(s) => v(node.start(&s).await?)?,
        Call::Shutdown { id, timeout_ms } => {
            v(node.shutdown(id, Duration::from_millis(timeout_ms)).await?)?
        }
        Call::Destroy(id) => v(node.destroy(id).await?)?,
        Call::Pause(id) => v(node.pause(id).await?)?,
        Call::Resume(id) => v(node.resume(id).await?)?,
        Call::DeleteInstance(id) => v(node.delete_instance(id).await?)?,
        Call::Observe(id) => v(node.observe(id).await?)?,
        Call::ListLive => v(node.list_live().await?)?,
        Call::HostInfo => v(node.host_info().await?)?,
        Call::HostSample => v(node.host_sample().await?)?,
        Call::Sample(id) => v(node.sample(id).await?)?,
        Call::ChangeCdrom { id, slot, iso } => {
            v(node.change_cdrom(id, slot, iso.as_deref()).await?)?
        }
        Call::DeleteImage(name) => v(node.delete_image(&name).await?)?,
        Call::ResizeDisk { id, size_gb } => v(node.resize_disk(id, size_gb).await?)?,
        Call::CreateDataDisk { id, slot, size_gb } => {
            v(node.create_data_disk(id, slot, size_gb).await?)?
        }
        Call::DeleteDataDisk { id, slot } => v(node.delete_data_disk(id, slot).await?)?,
        Call::ResizeLive { id, change } => v(node.resize_live(id, &change).await?)?,
        Call::Snapshot { id, op, name } => v(node.snapshot(id, op, &name).await?)?,
        Call::DeleteBackup(file) => v(node.delete_backup(&file).await?)?,
    })
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    use super::*;
    use crate::Agent;

    async fn post_call(app: Router, call: &Call) -> (StatusCode, Value) {
        let req = Request::post(CALL_PATH)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(call).unwrap()))
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        let status = res.status();
        let body = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn answers_results_and_typed_errors() {
        let dir = tempfile::tempdir().unwrap();
        let node = Arc::new(Agent::new(dir.path().join("data"), dir.path().join("run")));
        let (status, body) = post_call(router(node.clone()), &Call::ListImages).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, serde_json::json!([]));

        let (status, body) = post_call(router(node), &Call::DeleteImage("../x".into())).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let err: RemoteError = serde_json::from_value(body).unwrap();
        assert!(matches!(
            err,
            RemoteError::Image { .. } | RemoteError::Other { .. }
        ));
    }

    #[tokio::test]
    async fn tasks_stream_ndjson_ending_in_error() {
        let dir = tempfile::tempdir().unwrap();
        let node = Arc::new(Agent::new(dir.path().join("data"), dir.path().join("run")));
        let task = Task::BackupToImage {
            file: "no-existe.qcow2".into(),
            name: "x.qcow2".into(),
        };
        let req = Request::post(TASK_PATH)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&task).unwrap()))
            .unwrap();
        let res = router(node).oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()["content-type"], "application/x-ndjson");
        let body = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let lines: Vec<TaskLine> = body
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_slice(l).unwrap())
            .collect();
        assert!(
            matches!(lines.last(), Some(TaskLine::Error(_))),
            "{lines:?}"
        );
    }
}
