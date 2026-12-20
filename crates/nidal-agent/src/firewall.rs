//! Cortafuegos de entrada por VM: tabla nft `bridge nidal_fw`, rehecha entera en cada cambio.
//!
//! La familia `bridge` ve las tramas que salen por el tap de la VM tanto si vienen de otro puerto
//! del bridge (`forward`) como del propio host, p. ej. el tráfico con NAT (`output`); así sirve
//! igual en la red NAT que en el puente a la LAN.

use std::fmt::Write;

use nidal_common::{
    FirewallRule, FwAction, FwProto, VmFirewall, parse_cidr4, parse_ports, tap_name,
};

use crate::net::{NetError, nft_apply};

/// Guion nft completo. Todo sale de valores ya tipados o reanalizados aquí: ningún texto de la
/// API llega tal cual a nft (los comentarios no se copian).
pub fn script(vms: &[VmFirewall]) -> String {
    let mut s = String::from("table bridge nidal_fw {}\ndelete table bridge nidal_fw\n");
    if vms.is_empty() {
        return s;
    }
    s.push_str("table bridge nidal_fw {\n");
    let jumps: String = vms
        .iter()
        // El comodín cubre también las tarjetas extra (`nic_tap_name`: el tap principal + un dígito).
        .map(|vm| format!("    oifname \"{}*\" jump {}\n", tap_name(vm.id), chain(vm)))
        .collect();
    for hook in ["forward", "output"] {
        let _ = write!(
            s,
            "  chain {hook} {{\n    type filter hook {hook} priority filter; policy accept;\n{jumps}  }}\n"
        );
    }
    for vm in vms {
        let _ = writeln!(s, "  chain {} {{", chain(vm));
        // Respuestas a lo que abrió la VM, ARP, DHCP y descubrimiento de vecinos IPv6.
        s.push_str(
            "    ct state established,related accept\n    ct state invalid drop\n    ether type != { ip, ip6 } accept\n    udp sport 67 udp dport 68 accept\n    icmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-advert } accept\n",
        );
        for r in &vm.rules {
            if let Some(line) = rule(r) {
                let _ = writeln!(s, "    {line}");
            }
        }
        s.push_str("    drop\n  }\n");
    }
    s.push_str("}\n");
    s
}

fn chain(vm: &VmFirewall) -> String {
    format!("vm_{}", vm.id.simple())
}

/// Una regla en sintaxis nft; `None` si no es válida (la API ya las valida).
fn rule(r: &FirewallRule) -> Option<String> {
    let mut parts = vec![];
    if let Some(src) = r.source.as_deref().filter(|s| !s.is_empty()) {
        // shortcut: origen solo IPv4; añadir ip6 saddr si hace falta filtrar por redes IPv6.
        let (ip, len) = parse_cidr4(src)?;
        parts.push(format!("ip saddr {ip}/{len}"));
    }
    let ports = match r.port.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => Some(parse_ports(p)?),
        None => None,
    };
    match (r.proto, ports) {
        (FwProto::Tcp | FwProto::Udp, Some((a, b))) => {
            let proto = if r.proto == FwProto::Tcp {
                "tcp"
            } else {
                "udp"
            };
            parts.push(if a == b {
                format!("{proto} dport {a}")
            } else {
                format!("{proto} dport {a}-{b}")
            });
        }
        (_, Some(_)) => return None,
        (FwProto::Tcp, None) => parts.push("meta l4proto tcp".into()),
        (FwProto::Udp, None) => parts.push("meta l4proto udp".into()),
        (FwProto::Icmp, None) => parts.push("meta l4proto { icmp, ipv6-icmp }".into()),
        (FwProto::Any, None) => {}
    }
    parts.push(
        match r.action {
            FwAction::Accept => "accept",
            FwAction::Drop => "drop",
        }
        .into(),
    );
    Some(parts.join(" "))
}

pub async fn apply(vms: &[VmFirewall]) -> Result<(), NetError> {
    if vms.is_empty() {
        // Sin cortafuegos no se exige soporte de la familia bridge (p. ej. un kernel mínimo):
        // basta con que la tabla no exista.
        let _ = tokio::process::Command::new("nft")
            .args(["delete", "table", "bridge", "nidal_fw"])
            .stderr(std::process::Stdio::null())
            .status()
            .await;
        return Ok(());
    }
    nft_apply(&script(vms)).await
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    fn r(action: FwAction, proto: FwProto, port: &str, source: &str) -> FirewallRule {
        FirewallRule {
            action,
            proto,
            port: Some(port.into()),
            source: Some(source.into()),
            comment: "\"; flush ruleset".into(),
        }
    }

    #[test]
    fn renders_rules_in_order() {
        let id = Uuid::from_u128(0xab);
        let s = script(&[VmFirewall {
            id,
            rules: vec![
                r(FwAction::Drop, FwProto::Tcp, "22", "10.0.0.9"),
                r(FwAction::Accept, FwProto::Tcp, "22", "10.0.0.0/8"),
                r(FwAction::Accept, FwProto::Udp, "8000-8100", ""),
                r(FwAction::Accept, FwProto::Icmp, "", ""),
                r(FwAction::Accept, FwProto::Icmp, "22", ""),
                r(FwAction::Accept, FwProto::Any, "", "x; flush"),
            ],
        }]);
        let tap = tap_name(id);
        assert!(s.contains(&format!("oifname \"{tap}*\" jump vm_{}", id.simple())));
        let body: Vec<&str> = s.lines().map(str::trim).collect();
        let at = |l: &str| {
            body.iter()
                .position(|b| *b == l)
                .unwrap_or_else(|| panic!("{l}\n{s}"))
        };
        assert!(
            at("ip saddr 10.0.0.9/32 tcp dport 22 drop")
                < at("ip saddr 10.0.0.0/8 tcp dport 22 accept")
        );
        at("udp dport 8000-8100 accept");
        at("meta l4proto { icmp, ipv6-icmp } accept");
        // Las no válidas se saltan; el comentario no llega a nft.
        assert!(!s.contains("flush"), "{s}");
        assert_eq!(body.iter().filter(|l| **l == "drop").count(), 1);
    }

    #[test]
    fn no_firewalls_removes_the_table() {
        assert_eq!(
            script(&[]),
            "table bridge nidal_fw {}\ndelete table bridge nidal_fw\n"
        );
    }

    fn sh(cmd: &str) -> std::process::Output {
        std::process::Command::new("sh")
            .args(["-c", cmd])
            .output()
            .unwrap()
    }

    /// Con root: una "VM" de mentira (veth en un netns, conectada a un bridge) con un servidor
    /// en 8080 y 9090; el cortafuegos deja pasar solo el 8080.
    #[tokio::test]
    #[ignore = "requiere root, nft y ip netns"]
    async fn filters_inbound_traffic_to_the_tap() {
        let id = Uuid::new_v4();
        let tap = tap_name(id);
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                sh(&format!(
                    "ip netns del nidalfw; ip link del {}; ip link del nidalfwbr; nft delete table bridge nidal_fw",
                    self.0
                ));
            }
        }
        let _c = Cleanup(tap.clone());
        let setup = format!(
            "set -e; ip netns add nidalfw; ip link add nidalfwbr type bridge; ip addr add 10.99.0.1/24 dev nidalfwbr; ip link set nidalfwbr up; \
             ip link add {tap} type veth peer name eth0 netns nidalfw; ip link set {tap} master nidalfwbr up; \
             ip -n nidalfw addr add 10.99.0.2/24 dev eth0; ip -n nidalfw link set eth0 up; ip -n nidalfw link set lo up"
        );
        let out = sh(&setup);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut servers: Vec<_> = [8080, 9090]
            .iter()
            .map(|p| {
                std::process::Command::new("ip")
                    .args([
                        "netns",
                        "exec",
                        "nidalfw",
                        "python3",
                        "-m",
                        "http.server",
                        &p.to_string(),
                        "--bind",
                        "10.99.0.2",
                    ])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_secs(1));
        let open = |p: u16| {
            sh(&format!("curl -s -m 2 -o /dev/null http://10.99.0.2:{p}/"))
                .status
                .success()
        };
        assert!(open(8080) && open(9090), "sin cortafuegos todo abierto");
        let fw = VmFirewall {
            id,
            rules: vec![r(FwAction::Accept, FwProto::Tcp, "8080", "10.99.0.0/24")],
        };
        apply(&[fw]).await.unwrap();
        let ok8080 = open(8080);
        let ok9090 = open(9090);
        // La VM sigue pudiendo salir: las respuestas pasan por ct established.
        let out_ok = sh("ip netns exec nidalfw ping -c1 -W2 10.99.0.1")
            .status
            .success();
        apply(&[]).await.unwrap();
        let reopened = open(9090);
        for s in &mut servers {
            let _ = s.kill();
        }
        assert!(ok8080, "8080 permitido");
        assert!(!ok9090, "9090 bloqueado");
        assert!(out_ok, "la VM sale");
        assert!(reopened, "sin reglas se abre");
    }
}
