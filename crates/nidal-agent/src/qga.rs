//! Cliente mínimo del QEMU Guest Agent: las IPs que el invitado ve en sus interfaces y congelar
//! sus sistemas de ficheros mientras se fija el instante de una copia (docs/fase17-plan.md).
//!
//! Protocolo: JSON por líneas, sin saludo. `guest-sync` primero, para descartar respuestas viejas
//! que hayan quedado en el canal. Sin agente en el invitado el socket conecta pero nadie contesta:
//! por eso todo va con un plazo corto.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines, Take};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::task::JoinHandle;
use tokio::time::timeout;

const DEADLINE: Duration = Duration::from_secs(2);
/// Congelar espera a que el invitado vacíe a disco lo pendiente.
const FREEZE_DEADLINE: Duration = Duration::from_secs(30);
const THAW_DEADLINE: Duration = Duration::from_secs(10);
const THAW_ATTEMPTS: u32 = 60;
/// Lo máximo que se lee del invitado por conexión: si no, uno malicioso llenaría la memoria del host.
const MAX_BYTES: u64 = 1 << 20;
/// Fichero junto al socket mientras el invitado puede estar congelado.
const FROZEN_MARK: &str = "frozen";

/// IPs del invitado, o `None` si el agente no responde a tiempo.
pub async fn guest_ips(sock: &Path) -> Option<Vec<String>> {
    timeout(DEADLINE, query(sock)).await.ok().flatten()
}

async fn query(sock: &Path) -> Option<Vec<String>> {
    let mut ch = Channel::open(sock).await?;
    let v = ch.command("guest-network-get-interfaces").await?;
    Some(parse_interfaces(&v["return"]))
}

/// Conexión con el agente, ya sincronizada.
struct Channel {
    lines: Lines<BufReader<Take<OwnedReadHalf>>>,
    w: OwnedWriteHalf,
}

impl Channel {
    async fn open(sock: &Path) -> Option<Self> {
        let (r, mut w) = UnixStream::connect(sock).await.ok()?.into_split();
        let mut lines = BufReader::new(r.take(MAX_BYTES)).lines();
        // Distinto en cada consulta: una respuesta de una consulta anterior no puede confundirse.
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos());
        let sync = json!({ "execute": "guest-sync", "arguments": { "id": id } });
        w.write_all(format!("{sync}\n").as_bytes()).await.ok()?;
        loop {
            let v: Value =
                serde_json::from_str(&lines.next_line().await.ok()??).unwrap_or_default();
            if v["return"] == json!(id) {
                return Some(Channel { lines, w });
            }
        }
    }

    /// Respuesta completa (`return` o `error`), o `None` si se cortó la conexión.
    async fn command(&mut self, cmd: &str) -> Option<Value> {
        self.request(json!({ "execute": cmd })).await
    }

    async fn request(&mut self, req: Value) -> Option<Value> {
        let line = format!("{req}\n");
        self.w.write_all(line.as_bytes()).await.ok()?;
        serde_json::from_str(&self.lines.next_line().await.ok()??).ok()
    }
}

/// Pone el reloj del invitado en hora; sin agente no hace nada.
pub async fn set_time(sock: &Path) {
    let set = async {
        let mut ch = Channel::open(sock).await?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        let args = json!({ "time": now.as_nanos() as u64 });
        ch.request(json!({ "execute": "guest-set-time", "arguments": args }))
            .await
    };
    let _ = timeout(THAW_DEADLINE, set).await;
}

/// Ejecuta `op` con los sistemas de ficheros del invitado congelados y dice si lo estaban. Sin
/// agente, o si congelar falla, `op` se ejecuta igual. `op` debe ser breve: el invitado no puede
/// escribir mientras tanto.
pub async fn with_frozen_fs<T>(sock: &Path, op: impl Future<Output = T>) -> (T, bool) {
    let frozen = freeze(sock).await;
    let out = op.await;
    let was_frozen = frozen.is_some();
    if let Some(f) = frozen {
        f.thaw().await;
    }
    (out, was_frozen)
}

/// Invitado (quizá) congelado: al soltarlo se descongela, también si se cancela la operación.
struct Frozen(Option<PathBuf>);

impl Frozen {
    /// Descongela y espera a que el invitado lo confirme; si tarda, se sigue en segundo plano.
    async fn thaw(mut self) {
        if let Some(sock) = self.0.take() {
            let _ = timeout(FREEZE_DEADLINE, spawn_thaw(sock)).await;
        }
    }
}

impl Drop for Frozen {
    fn drop(&mut self) {
        // Sin runtime el proceso se está cerrando: lo hará `thaw_leftovers` al volver.
        if let (Some(sock), Ok(_)) = (self.0.take(), tokio::runtime::Handle::try_current()) {
            spawn_thaw(sock);
        }
    }
}

async fn freeze(sock: &Path) -> Option<Frozen> {
    let mut ch = timeout(DEADLINE, Channel::open(sock)).await.ok()??;
    // `create_new`: si otra operación aún está descongelando, esta no congela.
    std::fs::File::create_new(sock.with_file_name(FROZEN_MARK)).ok()?;
    let frozen = Frozen(Some(sock.to_owned()));
    let reply = timeout(FREEZE_DEADLINE, ch.command("guest-fsfreeze-freeze")).await;
    // El socket atiende a un cliente cada vez: se suelta para que entre quien descongela.
    drop(ch);
    if let Ok(Some(v)) = &reply
        && v["return"].as_u64().is_some_and(|n| n > 0)
    {
        return Some(frozen);
    }
    tracing::warn!("el invitado de {} no se congeló: {reply:?}", sock.display());
    // Puede haber quedado a medias, o congelarse más tarde si solo tardaba.
    frozen.thaw().await;
    None
}

fn spawn_thaw(sock: PathBuf) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mark = sock.with_file_name(FROZEN_MARK);
        for attempt in 0..THAW_ATTEMPTS {
            // Nadie escucha: la VM se apagó.
            let off = UnixStream::connect(&sock).await.is_err();
            if off || matches!(timeout(THAW_DEADLINE, try_thaw(&sock)).await, Ok(Some(()))) {
                let _ = tokio::fs::remove_file(&mark).await;
                return;
            }
            if attempt == 0 {
                tracing::warn!("el invitado de {} no se descongela", sock.display());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        tracing::error!(
            "el invitado de {} puede seguir congelado; reinicia la VM si no responde",
            sock.display()
        );
    })
}

async fn try_thaw(sock: &Path) -> Option<()> {
    let mut ch = Channel::open(sock).await?;
    ch.command("guest-fsfreeze-thaw").await?;
    let status = ch.command("guest-fsfreeze-status").await?;
    (status["return"] != "frozen").then_some(())
}

/// Descongela en segundo plano las VMs que un reinicio del agente dejó a medias.
pub fn thaw_leftovers(run_dir: &Path) {
    for vm in std::fs::read_dir(run_dir).into_iter().flatten().flatten() {
        if vm.path().join(FROZEN_MARK).exists() {
            spawn_thaw(vm.path().join("qga.sock"));
        }
    }
}

/// Direcciones de `guest-network-get-interfaces`, sin loopback.
fn parse_interfaces(ifaces: &Value) -> Vec<String> {
    let Some(ifaces) = ifaces.as_array() else {
        return Vec::new();
    };
    ifaces
        .iter()
        .filter(|i| i["name"] != "lo")
        .flat_map(|i| i["ip-addresses"].as_array().cloned().unwrap_or_default())
        .filter_map(|a| a["ip-address"].as_str().map(str::to_owned))
        .filter(|ip| {
            ip.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| !ip.is_loopback())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn keeps_guest_addresses_without_loopback() {
        let v = json!([
            {"name": "lo", "ip-addresses": [{"ip-address": "127.0.0.1"}, {"ip-address": "::1"}]},
            {"name": "eth0", "hardware-address": "52:54:00:aa:bb:cc", "ip-addresses": [
                {"ip-address-type": "ipv4", "ip-address": "192.168.10.159", "prefix": 24},
                {"ip-address-type": "ipv6", "ip-address": "fe80::be24:11ff:fefb:175", "prefix": 64}
            ]},
            {"name": "docker0"},
            {"name": "weird", "ip-addresses": [{"ip-address": "no-es-ip"}, {"ip-address": "127.0.0.53"}]}
        ]);
        assert_eq!(
            parse_interfaces(&v),
            ["192.168.10.159", "fe80::be24:11ff:fefb:175"]
        );
        assert!(parse_interfaces(&json!(null)).is_empty());
    }

    /// Agente simulado: deja antes una respuesta vieja en el canal, como pasa tras un timeout.
    #[tokio::test]
    async fn talks_to_an_agent_and_times_out_without_one() {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("qga.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            let (r, mut w) = s.into_split();
            let mut lines = BufReader::new(r).lines();
            let sync: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            let id = &sync["arguments"]["id"];
            w.write_all(format!("{{\"return\": 7}}\n{{\"return\": {id}}}\n").as_bytes())
                .await
                .unwrap();
            let q: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(q["execute"], "guest-network-get-interfaces");
            let ifs = json!({"return": [{"name": "eth0", "ip-addresses": [{"ip-address": "10.77.0.9"}]}]});
            w.write_all(format!("{ifs}\n").as_bytes()).await.unwrap();
            // Segunda conexión: un canal sin agente, que nunca contesta.
            let (_s, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(10)).await;
        });
        assert_eq!(guest_ips(&sock).await, Some(vec!["10.77.0.9".to_owned()]));
        let t0 = std::time::Instant::now();
        assert_eq!(guest_ips(&sock).await, None);
        assert!(t0.elapsed() < Duration::from_secs(3));
        assert_eq!(guest_ips(&tmp.path().join("no-existe")).await, None);
    }

    /// Un invitado que no para de enviar no puede llenar la memoria del host.
    #[tokio::test]
    async fn stops_reading_a_guest_that_floods_the_channel() {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("qga.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let guest = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut sent = 0;
            while s.write_all(&[b'x'; 4096]).await.is_ok() {
                sent += 4096;
            }
            sent
        });
        assert_eq!(guest_ips(&sock).await, None);
        // Con lo que quepa en el búfer del socket.
        assert!(guest.await.unwrap() < 4 * MAX_BYTES);
    }

    /// Agente simulado que solo entiende de congelar. Apunta en `log` lo que le piden; con
    /// `refuse`, congelar da error.
    fn freezing_agent(sock: &Path, refuse: bool) -> Arc<Mutex<Vec<String>>> {
        let listener = tokio::net::UnixListener::bind(sock).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        tokio::spawn(async move {
            let mut frozen = false;
            loop {
                let (s, _) = listener.accept().await.unwrap();
                let (r, mut w) = s.into_split();
                let mut lines = BufReader::new(r).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let q: Value = serde_json::from_str(&line).unwrap();
                    let cmd = q["execute"].as_str().unwrap();
                    let reply = match cmd {
                        "guest-sync" => json!({ "return": q["arguments"]["id"] }),
                        "guest-fsfreeze-freeze" if refuse => json!({ "error": {"desc": "no"} }),
                        "guest-fsfreeze-freeze" => {
                            frozen = true;
                            json!({ "return": 2 })
                        }
                        "guest-fsfreeze-thaw" => {
                            frozen = false;
                            json!({ "return": 2 })
                        }
                        _ => json!({ "return": if frozen { "frozen" } else { "thawed" } }),
                    };
                    if let Some(c) = cmd.strip_prefix("guest-fsfreeze-") {
                        seen.lock().unwrap().push(c.to_owned());
                    }
                    let _ = w.write_all(format!("{reply}\n").as_bytes()).await;
                }
            }
        });
        log
    }

    #[tokio::test]
    async fn freezes_only_while_the_operation_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("qga.sock");
        let mark = tmp.path().join(FROZEN_MARK);
        let log = freezing_agent(&sock, false);
        let op = async {
            assert!(mark.exists());
            log.lock().unwrap().push("op".into());
            7
        };
        assert_eq!(with_frozen_fs(&sock, op).await, (7, true));
        assert_eq!(*log.lock().unwrap(), ["freeze", "op", "thaw", "status"]);
        assert!(!mark.exists());
    }

    #[tokio::test]
    async fn runs_unfrozen_without_agent_or_if_it_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("qga.sock");
        assert_eq!(with_frozen_fs(&sock, async { 7 }).await, (7, false));
        let log = freezing_agent(&sock, true);
        assert_eq!(with_frozen_fs(&sock, async { 7 }).await, (7, false));
        assert_eq!(*log.lock().unwrap(), ["freeze", "thaw", "status"]);
        assert!(!tmp.path().join(FROZEN_MARK).exists());
    }

    /// Cancelar la petición a medias, o reiniciar el agente, no deja el invitado congelado.
    #[tokio::test]
    async fn thaws_after_a_cancellation_or_a_restart() {
        let run = tempfile::tempdir().unwrap();
        let vm = run.path().join("vm");
        std::fs::create_dir(&vm).unwrap();
        let (sock, mark) = (vm.join("qga.sock"), vm.join(FROZEN_MARK));
        let log = freezing_agent(&sock, false);
        let thawed = async || {
            for _ in 0..100 {
                if !mark.exists() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("sigue congelado: {:?}", log.lock().unwrap());
        };
        let forever = with_frozen_fs(&sock, std::future::pending::<()>());
        assert!(timeout(Duration::from_millis(500), forever).await.is_err());
        thawed().await;
        assert_eq!(*log.lock().unwrap(), ["freeze", "thaw", "status"]);

        std::fs::write(&mark, "").unwrap();
        thaw_leftovers(run.path());
        thawed().await;
        assert_eq!(log.lock().unwrap().len(), 5);
    }
}
