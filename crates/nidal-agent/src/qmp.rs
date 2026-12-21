//! Cliente QMP mínimo: una conexión por operación, sin hilo de fondo.
//!
//! Protocolo: JSON por líneas; saludo `{"QMP": ...}`, `qmp_capabilities`, y respuestas en orden
//! (sin OOB) con eventos intercalados que se descartan.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::time::timeout;

const OP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum QmpError {
    #[error("E/S de QMP: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON de QMP no válido: {0}")]
    Json(#[from] serde_json::Error),
    #[error("QMP no respondió en {}s", OP_TIMEOUT.as_secs())]
    Timeout,
    #[error("conexión QMP cerrada")]
    Closed,
    #[error("protocolo QMP: {0}")]
    Protocol(String),
    #[error("QMP {class}: {desc}")]
    Command { class: String, desc: String },
}

pub struct Qmp<S> {
    stream: BufReader<S>,
}

impl Qmp<UnixStream> {
    pub async fn connect_unix(path: &Path) -> Result<Self, QmpError> {
        let stream = timeout(OP_TIMEOUT, UnixStream::connect(path))
            .await
            .map_err(|_| QmpError::Timeout)??;
        Self::handshake(stream).await
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Qmp<S> {
    /// Lee el saludo y negocia capacidades.
    pub async fn handshake(stream: S) -> Result<Self, QmpError> {
        let mut qmp = Qmp {
            stream: BufReader::new(stream),
        };
        let greeting = timeout(OP_TIMEOUT, qmp.read_message())
            .await
            .map_err(|_| QmpError::Timeout)??;
        if greeting.get("QMP").is_none() {
            return Err(QmpError::Protocol(format!("saludo inesperado: {greeting}")));
        }
        qmp.execute("qmp_capabilities", None).await?;
        Ok(qmp)
    }

    /// Ejecuta un comando y devuelve su `return`. Los errores de QEMU salen como `Err(Command)`.
    pub async fn execute(&mut self, cmd: &str, args: Option<Value>) -> Result<Value, QmpError> {
        timeout(OP_TIMEOUT, self.execute_inner(cmd, args))
            .await
            .map_err(|_| QmpError::Timeout)?
    }

    async fn execute_inner(&mut self, cmd: &str, args: Option<Value>) -> Result<Value, QmpError> {
        let mut req = json!({ "execute": cmd });
        if let Some(args) = args {
            req["arguments"] = args;
        }
        let mut line = serde_json::to_string(&req)?;
        line.push('\n');
        self.stream.write_all(line.as_bytes()).await?;
        self.stream.flush().await?;
        loop {
            let mut msg = self.read_message().await?;
            if msg.get("event").is_some() {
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
        let mut line = String::new();
        if self.stream.read_line(&mut line).await? == 0 {
            return Err(QmpError::Closed);
        }
        Ok(serde_json::from_str(&line)?)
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
