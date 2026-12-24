//! Cliente QMP mínimo: una conexión por operación, sin hilo de fondo.
//!
//! Protocolo: JSON por líneas; saludo `{"QMP": ...}`, `qmp_capabilities`, y respuestas en orden
//! (sin OOB) con eventos intercalados que se descartan. Cada orden lleva un `id`: la respuesta de una
//! que agotó su plazo llega después, y no puede pasar por la de la siguiente.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::time::timeout;

const OP_TIMEOUT: Duration = Duration::from_secs(5);
/// Para las órdenes que escriben en los discos antes de contestar.
const DISK_OP_TIMEOUT: Duration = Duration::from_secs(120);

fn time_limit(cmd: &str) -> Duration {
    match cmd {
        // `query-jobs`: con el disco saturado por la copia, QEMU tarda en contestar.
        "transaction" | "blockdev-snapshot-delete-internal-sync" | "query-jobs" => DISK_OP_TIMEOUT,
        _ => OP_TIMEOUT,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum QmpError {
    #[error("E/S de QMP: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON de QMP no válido: {0}")]
    Json(#[from] serde_json::Error),
    #[error("QMP no respondió en {}s", .0.as_secs())]
    Timeout(Duration),
    #[error("conexión QMP cerrada")]
    Closed,
    #[error("protocolo QMP: {0}")]
    Protocol(String),
    #[error("QMP {class}: {desc}")]
    Command { class: String, desc: String },
}

pub struct Qmp<S> {
    stream: BufReader<S>,
    /// Lo leído del mensaje en curso; si se agota el plazo a medias, la siguiente orden sigue aquí.
    line: Vec<u8>,
    last_id: u64,
}

impl Qmp<UnixStream> {
    pub async fn connect_unix(path: &Path) -> Result<Self, QmpError> {
        let stream = timeout(OP_TIMEOUT, UnixStream::connect(path))
            .await
            .map_err(|_| QmpError::Timeout(OP_TIMEOUT))??;
        Self::handshake(stream).await
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Qmp<S> {
    /// Lee el saludo y negocia capacidades.
    pub async fn handshake(stream: S) -> Result<Self, QmpError> {
        let mut qmp = Qmp {
            stream: BufReader::new(stream),
            line: vec![],
            last_id: 0,
        };
        let greeting = timeout(OP_TIMEOUT, qmp.read_message())
            .await
            .map_err(|_| QmpError::Timeout(OP_TIMEOUT))??;
        if greeting.get("QMP").is_none() {
            return Err(QmpError::Protocol(format!("saludo inesperado: {greeting}")));
        }
        qmp.execute("qmp_capabilities", None).await?;
        Ok(qmp)
    }

    /// Ejecuta un comando y devuelve su `return`. Los errores de QEMU salen como `Err(Command)`.
    pub async fn execute(&mut self, cmd: &str, args: Option<Value>) -> Result<Value, QmpError> {
        let limit = time_limit(cmd);
        timeout(limit, self.execute_inner(cmd, args))
            .await
            .map_err(|_| QmpError::Timeout(limit))?
    }

    async fn execute_inner(&mut self, cmd: &str, args: Option<Value>) -> Result<Value, QmpError> {
        self.last_id += 1;
        let mut req = json!({ "execute": cmd, "id": self.last_id });
        if let Some(args) = args {
            req["arguments"] = args;
        }
        let mut line = serde_json::to_string(&req)?;
        line.push('\n');
        self.stream.write_all(line.as_bytes()).await?;
        self.stream.flush().await?;
        loop {
            let mut msg = self.read_message().await?;
            let late = msg.get("id").is_some_and(|id| *id != self.last_id);
            if late || msg.get("event").is_some() {
                continue;
            }
            if let Some(ret) = msg.get_mut("return") {
                return Ok(ret.take());
            }
            if let Some(err) = msg.get("error") {
                let field = |k| {
                    err.get(k)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                return Err(QmpError::Command {
                    class: field("class"),
                    desc: field("desc"),
                });
            }
            return Err(QmpError::Protocol(format!("mensaje inesperado: {msg}")));
        }
    }

    async fn read_message(&mut self) -> Result<Value, QmpError> {
        if self.stream.read_until(b'\n', &mut self.line).await? == 0 {
            return Err(QmpError::Closed);
        }
        let msg = serde_json::from_slice(&self.line);
        self.line.clear();
        Ok(msg?)
    }
}

/// Traduce la respuesta de `query-migrate` (en el origen).
pub fn migration_status(v: &Value) -> nidal_common::MigrationStatus {
    let ram = |k: &str| v["ram"][k].as_u64().unwrap_or(0);
    nidal_common::MigrationStatus {
        // Sin migración en curso QEMU responde `{}`.
        status: v["status"].as_str().unwrap_or("none").to_owned(),
        transferred: ram("transferred"),
        total: ram("total"),
        error: v["error-desc"].as_str().map(str::to_owned),
    }
}

/// Puerto en el que escucha el destino tras `migrate-incoming` con puerto 0 (`query-migrate`).
pub fn incoming_port(v: &Value) -> Option<u16> {
    v["socket-address"]
        .as_array()?
        .iter()
        .find_map(|a| a["port"].as_str()?.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{DuplexStream, duplex};

    const GREETING: &str = r#"{"QMP":{"version":{"qemu":{"major":8}},"capabilities":["oob"]}}"#;

    /// Servidor falso: saluda, y por cada línea recibida envía las líneas de `script` en orden.
    fn fake_server(greeting: &'static str, replies: Vec<&'static str>) -> DuplexStream {
        let (client, server) = duplex(4096);
        tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let _ = server.write_all(format!("{greeting}\n").as_bytes()).await;
            for reply in replies {
                let mut req = String::new();
                if server.read_line(&mut req).await.unwrap_or(0) == 0 {
                    return;
                }
                let _ = server.write_all(format!("{reply}\n").as_bytes()).await;
            }
        });
        client
    }

    #[tokio::test]
    async fn handshake_and_query_status() {
        let s = fake_server(
            GREETING,
            vec![
                r#"{"return":{}}"#,
                r#"{"return":{"status":"running","running":true}}"#,
            ],
        );
        let mut q = Qmp::handshake(s).await.unwrap();
        let r = q.execute("query-status", None).await.unwrap();
        assert_eq!(r["status"], "running");
    }

    #[tokio::test]
    async fn skips_interleaved_events() {
        let s = fake_server(
            GREETING,
            vec![
                r#"{"return":{}}"#,
                "{\"event\":\"STOP\",\"data\":{},\"timestamp\":{\"seconds\":1,\"microseconds\":2}}\n{\"return\":{}}",
            ],
        );
        let mut q = Qmp::handshake(s).await.unwrap();
        assert_eq!(q.execute("stop", None).await.unwrap(), json!({}));
    }

    #[tokio::test]
    async fn error_response_carries_class() {
        let s = fake_server(
            GREETING,
            vec![
                r#"{"return":{}}"#,
                r#"{"error":{"class":"CommandNotFound","desc":"nope"}}"#,
            ],
        );
        let mut q = Qmp::handshake(s).await.unwrap();
        match q.execute("bogus", Some(json!({"a": 1}))).await {
            Err(QmpError::Command { class, desc }) => {
                assert_eq!((class.as_str(), desc.as_str()), ("CommandNotFound", "nope"))
            }
            other => panic!("se esperaba Command, llegó {other:?}"),
        }
    }

    /// Una orden agota su plazo con media respuesta leída; el resto llega después y no es la
    /// respuesta de la siguiente.
    #[tokio::test(start_paused = true)]
    async fn a_late_reply_is_not_taken_for_the_next_one() {
        let (client, server) = duplex(4096);
        tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let id = async |server: &mut BufReader<DuplexStream>| {
                let mut req = String::new();
                server.read_line(&mut req).await.unwrap();
                serde_json::from_str::<Value>(&req).unwrap()["id"].clone()
            };
            let hello = format!("{GREETING}\n");
            server.write_all(hello.as_bytes()).await.unwrap();
            let caps = json!({ "return": {}, "id": id(&mut server).await });
            server
                .write_all(format!("{caps}\n").as_bytes())
                .await
                .unwrap();
            let slow = json!({ "return": "tarde", "id": id(&mut server).await }).to_string();
            let (start, end) = slow.split_at(9);
            server.write_all(start.as_bytes()).await.unwrap();
            tokio::time::sleep(OP_TIMEOUT * 2).await;
            server
                .write_all(format!("{end}\n").as_bytes())
                .await
                .unwrap();
            let next = json!({ "return": "a tiempo", "id": id(&mut server).await });
            server
                .write_all(format!("{next}\n").as_bytes())
                .await
                .unwrap();
        });
        let mut q = Qmp::handshake(client).await.unwrap();
        let slow = q.execute("blockdev-del", None).await;
        assert!(matches!(slow, Err(QmpError::Timeout(_))), "{slow:?}");
        tokio::time::sleep(OP_TIMEOUT).await;
        assert_eq!(q.execute("query-block", None).await.unwrap(), "a tiempo");
    }

    #[test]
    fn parses_query_migrate() {
        let active = json!({"status": "active", "ram": {"transferred": 100, "remaining": 900, "total": 1000}});
        let s = migration_status(&active);
        assert_eq!(
            (s.status.as_str(), s.transferred, s.total, s.error),
            ("active", 100, 1000, None)
        );
        let failed = json!({"status": "failed", "error-desc": "Unable to write to socket"});
        assert_eq!(
            migration_status(&failed).error.as_deref(),
            Some("Unable to write to socket")
        );
        assert_eq!(migration_status(&json!({})).status, "none");
    }

    #[test]
    fn finds_the_incoming_port() {
        let v = json!({"status": "setup", "socket-address": [{"type": "inet", "host": "0.0.0.0", "port": "38535"}]});
        assert_eq!(incoming_port(&v), Some(38535));
        assert_eq!(incoming_port(&json!({"status": "setup"})), None);
    }

    #[tokio::test]
    async fn invalid_greeting_fails() {
        for bad in [r#"{"hola":1}"#, "no es json"] {
            let s = fake_server(bad, vec![]);
            assert!(Qmp::handshake(s).await.is_err(), "{bad}");
        }
    }
}
