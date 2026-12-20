//! Consolas serie y VNC por WebSocket: el control hace de proxy hacia los sockets Unix del nodo.
//! Nada de esto escucha en la red; el navegador solo ve este endpoint autenticado.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use nidal_common::{ConsoleKind, ConsoleStream, ObservedState};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::instances::resolve_as;
use crate::AppState;
use crate::auth::{AuthUser, now, same_origin};
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(console))
}

/// Libera la consola serie al soltarse (al cerrar la conexión o si falla algo antes).
struct SerialGuard {
    set: Arc<Mutex<HashSet<Uuid>>>,
    id: Uuid,
}

impl SerialGuard {
    fn acquire(set: &Arc<Mutex<HashSet<Uuid>>>, id: Uuid) -> Option<Self> {
        let mut g = set.lock().unwrap_or_else(|e| e.into_inner());
        g.insert(id).then(|| SerialGuard {
            set: set.clone(),
            id,
        })
    }
}

impl Drop for SerialGuard {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

#[utoipa::path(get, path = "/api/instances/{id}/console/{kind}",
    params(("id" = String, Path, description = "UUID o nombre"), ("kind" = ConsoleKind, Path, description = "serial o vnc")),
    responses(
        (status = 101, description = "WebSocket binario (subprotocolo `binary`) hacia la consola"),
        (status = 401, description = "Sin credenciales"),
        (status = 403, description = "Origin distinto del servidor"),
        (status = 404, description = "No existe"),
        (status = 409, description = "La VM no está en ejecución o la consola serie ya está en uso"),
))]
// shortcut: solo GET (WebSocket sobre HTTP/1.1); sobre HTTP/2 haría falta CONNECT extendido, y los navegadores caen a HTTP/1.1 solos.
async fn console(
    State(s): State<AppState>,
    user: AuthUser,
    Path((key, kind)): Path<(String, ConsoleKind)>,
    uri: Uri,
    headers: HeaderMap,
    // El último: sin cabeceras de actualización responde 400, y sin credenciales debe ser 401.
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    // Un WebSocket no lleva CORS: sin esta comprobación, cualquier página podría abrir la consola.
    if !same_origin(&headers, &uri) {
        return Err(ApiError::Forbidden("origen no permitido".into()));
    }
    let id = resolve_as(&s, &user, &key, Priv::VmConsole).await?;
    if !matches!(
        s.node_of(id).await?.observe(id).await?,
        ObservedState::Running | ObservedState::Paused
    ) {
        return Err(ApiError::Conflict("la VM no está en ejecución".into()));
    }
    let guard = match kind {
        ConsoleKind::Serial => Some(
            SerialGuard::acquire(&s.serial_in_use, id)
                .ok_or_else(|| ApiError::Conflict("consola serie en uso".into()))?,
        ),
        ConsoleKind::Vnc => None,
    };
    // Antes de la actualización: los errores salen como códigos HTTP y no como un cierre mudo.
    let stream = s.node_of(id).await?.open_console(id, kind).await?;
    let deadline = user
        .expires_at
        .map(|t| Duration::from_secs(u64::try_from(t - now()).unwrap_or(0)));
    Ok(ws
        .protocols(["binary"])
        .max_message_size(1 << 20)
        .on_upgrade(move |socket| async move {
            let _guard = guard;
            match deadline {
                // La sesión por cookie caduca: la consola se corta con ella.
                Some(d) => {
                    let _ = timeout(d, pump(socket, stream)).await;
                }
                None => pump(socket, stream).await,
            }
        }))
}

/// Copia en ambos sentidos hasta que cualquiera de los dos lados cierra.
async fn pump(mut socket: WebSocket, stream: Box<dyn ConsoleStream>) {
    let (mut rd, mut wr) = tokio::io::split(stream);
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        tokio::select! {
            msg = socket.recv() => {
                let data = match msg {
                    Some(Ok(Message::Binary(b))) => b,
                    Some(Ok(Message::Text(t))) => t.into(),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => break,
                };
                if wr.write_all(&data).await.is_err() {
                    break;
                }
            }
            n = rd.read(&mut buf) => match n {
                Ok(n) if n > 0 => {
                    if socket.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() {
                        break;
                    }
                }
                _ => break,
            },
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::{Error, Message};

    use crate::testutil::{TEST_KEY, TEST_TOKEN, TestApp};

    async fn serve(app: &TestApp) -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let router = app.router.clone();
        tokio::spawn(async move { axum::serve(l, router).await });
        addr
    }

    async fn vm(app: &TestApp) {
        let body = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        app.call("POST", "/api/instances", Some(body)).await;
    }

    type Client = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    /// Conecta; devuelve el estado HTTP si el servidor rechaza la actualización.
    async fn connect(
        addr: SocketAddr,
        kind: &str,
        headers: &[(&'static str, String)],
    ) -> Result<Client, u16> {
        let mut req = format!("ws://{addr}/api/instances/web/console/{kind}")
            .into_client_request()
            .unwrap();
        for (k, v) in headers {
            req.headers_mut().insert(*k, v.parse().unwrap());
        }
        match tokio_tungstenite::connect_async(req).await {
            Ok((ws, _)) => Ok(ws),
            Err(Error::Http(res)) => Err(res.status().as_u16()),
            Err(e) => panic!("{e}"),
        }
    }

    fn bearer() -> Vec<(&'static str, String)> {
        vec![("authorization", format!("Bearer {TEST_TOKEN}"))]
    }

    #[tokio::test]
    async fn needs_credentials_and_a_matching_origin() {
        let app = TestApp::new().await;
        vm(&app).await;
        let addr = serve(&app).await;
        assert_eq!(connect(addr, "serial", &[]).await.err(), Some(401));

        let (_, h, _) = app
            .raw(
                "POST",
                "/api/auth/login",
                None,
                Some(json!({"username": "admin", "password": "secreto"})),
            )
            .await;
        let cookie = h["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let evil = vec![
            ("cookie", cookie.clone()),
            ("origin", "https://evil.example".into()),
        ];
        assert_eq!(connect(addr, "serial", &evil).await.err(), Some(403));
        // el Bearer tampoco salta la comprobación del Origin
        let mut evil_bearer = bearer();
        evil_bearer.push(("origin", "https://evil.example".into()));
        assert_eq!(connect(addr, "vnc", &evil_bearer).await.err(), Some(403));
        // la cookie con el origen propio entra
        let own = vec![
            ("cookie", cookie),
            ("origin", format!("https://{addr}")),
            ("host", addr.to_string()),
        ];
        assert!(connect(addr, "vnc", &own).await.is_ok());
    }

    #[tokio::test]
    async fn bytes_travel_both_ways() {
        let app = TestApp::new().await;
        vm(&app).await;
        let addr = serve(&app).await;
        let mut ws = connect(addr, "vnc", &bearer()).await.unwrap();
        ws.send(Message::Binary(vec![1, 2, 3, 0xff].into()))
            .await
            .unwrap();
        let echo = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("sin eco")
            .unwrap()
            .unwrap();
        assert_eq!(echo, Message::Binary(vec![1, 2, 3, 0xff].into()));
        assert!(app.node.calls().contains(&"open_console".to_owned()));
    }

    #[tokio::test]
    async fn only_one_serial_client_at_a_time() {
        let app = TestApp::new().await;
        vm(&app).await;
        let addr = serve(&app).await;
        let mut first = connect(addr, "serial", &bearer()).await.unwrap();
        assert_eq!(connect(addr, "serial", &bearer()).await.err(), Some(409));
        // VNC no tiene ese límite
        assert!(connect(addr, "vnc", &bearer()).await.is_ok());
        first.close(None).await.unwrap();
        drop(first);
        let mut second = Err(0);
        for _ in 0..50 {
            second = connect(addr, "serial", &bearer()).await;
            if second.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            second.is_ok(),
            "la consola serie no se liberó: {:?}",
            second.err()
        );
    }

    #[tokio::test]
    async fn a_stopped_vm_has_no_console() {
        let app = TestApp::new().await;
        vm(&app).await;
        app.call("POST", "/api/instances/web/stop", None).await;
        let addr = serve(&app).await;
        assert_eq!(connect(addr, "serial", &bearer()).await.err(), Some(409));
        assert!(app.node.calls().iter().all(|c| c != "open_console"));
    }
}
