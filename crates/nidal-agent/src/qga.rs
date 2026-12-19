//! Cliente mínimo del QEMU Guest Agent: las IPs que el invitado ve en sus interfaces.
//!
//! Protocolo: JSON por líneas, sin saludo. `guest-sync` primero, para descartar respuestas viejas
//! que hayan quedado en el canal. Sin agente en el invitado el socket conecta pero nadie contesta:
//! por eso todo va con un plazo corto.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::time::timeout;

const DEADLINE: Duration = Duration::from_secs(2);

/// IPs del invitado, o `None` si el agente no responde a tiempo.
pub async fn guest_ips(sock: &Path) -> Option<Vec<String>> {
    timeout(DEADLINE, query(sock)).await.ok().flatten()
}

async fn query(sock: &Path) -> Option<Vec<String>> {
    let stream = UnixStream::connect(sock).await.ok()?;
    let (r, mut w) = stream.into_split();
    let mut lines = BufReader::new(r).lines();
    // Distinto en cada consulta: una respuesta de una consulta anterior no puede confundirse.
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.subsec_nanos());
    let sync = json!({ "execute": "guest-sync", "arguments": { "id": id } });
    w.write_all(format!("{sync}\n").as_bytes()).await.ok()?;
    loop {
        let v: Value = serde_json::from_str(&lines.next_line().await.ok()??).unwrap_or_default();
        if v["return"] == json!(id) {
            break;
        }
    }
    w.write_all(b"{\"execute\":\"guest-network-get-interfaces\"}\n")
        .await
        .ok()?;
    let v: Value = serde_json::from_str(&lines.next_line().await.ok()??).ok()?;
    Some(parse_interfaces(&v["return"]))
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
}
