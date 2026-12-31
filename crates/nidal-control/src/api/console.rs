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
use tokio::time::{Instant, interval_at, timeout};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::instances::resolve_any;
use crate::AppState;
use crate::auth::{AuthUser, same_origin};
use crate::error::ApiError;
use crate::perm::Priv;

/// Cada cuánto se comprueba que el cliente sigue ahí y que aún puede usar la consola; también lo
/// que se espera a que un lado acepte datos.
const CHECK: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 20 });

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
    params(("id" = String, Path, description = "UUID, número o nombre"), ("kind" = ConsoleKind, Path, description = "serial o vnc")),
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
    let id = resolve_any(&s, &user, &key, Priv::VmConsole).await?;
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
    Ok(ws
        .protocols(["binary"])
        .max_message_size(1 << 20)
        .on_upgrade(move |socket| async move {
            let _guard = guard;
            pump(socket, stream, &s, &headers, id).await;
        }))
}

/// ¿Puede seguir con la consola abierta quien la abrió con estas credenciales?
async fn allowed(s: &AppState, headers: &HeaderMap, id: Uuid) -> bool {
    match AuthUser::from_headers(&s.pool, headers).await {
        Ok(u) => u.can(Priv::VmConsole, Some(&id.to_string())),
        // Un fallo de la base no es una sesión cerrada.
        Err(e) => !matches!(e, ApiError::Unauthorized),
    }
}

/// Copia en ambos sentidos hasta que cualquiera de los dos lados cierra o se atasca, el cliente
/// deja de responder (se quedó sin red) o pierde la sesión o el permiso.
async fn pump(
    mut socket: WebSocket,
    stream: Box<dyn ConsoleStream>,
    s: &AppState,
    headers: &HeaderMap,
    id: Uuid,
) {
    let (mut rd, mut wr) = tokio::io::split(stream);
    let mut buf = vec![0u8; 16 * 1024];
    let mut check = interval_at(Instant::now() + CHECK, CHECK);
    let mut alive = true;
    loop {
        tokio::select! {
            _ = check.tick() => {
                // El navegador responde solo a cada Ping.
                let ping = Message::Ping(Default::default());
                if !alive || !allowed(s, headers, id).await || !matches!(timeout(CHECK, socket.send(ping)).await, Ok(Ok(()))) {
                    break;
                }
                alive = false;
            }
            msg = socket.recv() => {
                alive = true;
                let data = match msg {
                    Some(Ok(Message::Binary(b))) => b,
                    Some(Ok(Message::Text(t))) => t.into(),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => break,
                };
                if !matches!(timeout(CHECK, wr.write_all(&data)).await, Ok(Ok(()))) {
                    break;
                }
            }
            n = rd.read(&mut buf) => match n {
                Ok(n) if n > 0 => {
                    let data = Message::Binary(buf[..n].to_vec().into());
                    if !matches!(timeout(CHECK, socket.send(data)).await, Ok(Ok(()))) {
                        break;
                    }
                }
                _ => break,
            },
        }
    }
    let _ = timeout(CHECK, socket.send(Message::Close(None))).await;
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
    async fn a_client_that_vanishes_frees_the_serial_console() {
        let app = TestApp::new().await;
        vm(&app).await;
        let addr = serve(&app).await;
        // Conectado pero sin leer: no responde a los Ping, como un portátil sin red.
        let _gone = connect(addr, "serial", &bearer()).await.unwrap();
        for _ in 0..100 {
            if connect(addr, "serial", &bearer()).await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("la consola serie sigue en uso");
    }

    #[tokio::test]
    async fn an_open_console_ends_with_the_permission() {
        let app = TestApp::new().await;
        vm(&app).await;
        let addr = serve(&app).await;
        let mut ws = connect(addr, "vnc", &bearer()).await.unwrap();
        // Con permiso y respondiendo a los Ping sigue abierta varias comprobaciones.
        let open = tokio::time::timeout(Duration::from_millis(3500), async {
            while let Some(Ok(m)) = ws.next().await {
                if m.is_close() {
                    break;
                }
            }
        });
        assert!(open.await.is_err(), "se cortó sin motivo");
        sqlx::query("UPDATE api_tokens SET revoked_at = 1")
            .execute(&app.pool)
            .await
            .unwrap();
        let end = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(Ok(m)) = ws.next().await {
                if m.is_close() {
                    break;
                }
            }
        });
        assert!(end.await.is_ok(), "sigue abierta con el token revocado");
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
