//! Cortafuegos por VM: tabla nft `bridge nidal_fw`, rehecha entera en cada cambio.
//!
//! La familia `bridge` ve las tramas que salen por el tap de la VM tanto si vienen de otro puerto
//! del bridge (`forward`) como del propio host, p. ej. el tráfico con NAT (`output`); así sirve
//! igual en la red NAT que en el puente a la LAN.
//!
//! Lo que la VM envía entra por su tap: hacia otro puerto del bridge (`forward`) o hacia el host,
//! también para salir a Internet con NAT (`input`).

use std::fmt::Write;

use nidal_common::{
    FirewallRule, FwAction, FwDirection, FwProto, VmFirewall, parse_cidr4, parse_ports, tap_name,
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
    // Las tarjetas extra se llaman como el tap principal más un dígito (`nic_tap_name`): de ahí el
    // comodín.
    let jumps = |side: &str, dir: FwDirection| -> String {
        vms.iter()
            .filter(|vm| dir == FwDirection::In || has_out(vm))
            .map(|vm| {
                format!(
                    "    {side} \"{}*\" jump {}\n",
                    tap_name(vm.id),
                    chain(vm, dir)
                )
            })
            .collect()
    };
    let to_vm = jumps("oifname", FwDirection::In);
    let from_vm = jumps("iifname", FwDirection::Out);
    // En `forward`, la salida de una VM va antes que la entrada de la otra.
    for (hook, jumps) in [
        ("forward", format!("{from_vm}{to_vm}")),
        ("output", to_vm),
        ("input", from_vm),
    ] {
        if jumps.is_empty() {
            continue;
        }
        let _ = write!(
            s,
            "  chain {hook} {{\n    type filter hook {hook} priority filter; policy accept;\n{jumps}  }}\n"
        );
    }
    for vm in vms {
        if has_out(vm) {
            // `return` y no `accept`: acabaría la cadena base sin mirar la entrada de la VM de
            // destino. Pasan siempre las respuestas, ARP, pedir DHCP y los vecinos IPv6.
            let _ = writeln!(s, "  chain {} {{", chain(vm, FwDirection::Out));
            s.push_str(
                "    ct state established,related return\n    ether type arp return\n    udp sport 68 udp dport 67 return\n    icmpv6 type { nd-router-solicit, nd-neighbor-solicit, nd-neighbor-advert, mld-listener-report, mld2-listener-report } return\n",
            );
            push_rules(&mut s, vm, FwDirection::Out);
            s.push_str("  }\n");
        }
        let _ = writeln!(s, "  chain {} {{", chain(vm, FwDirection::In));
        // Respuestas a lo que abrió la VM, ARP, DHCP y descubrimiento de vecinos IPv6.
        s.push_str(
            "    ct state established,related accept\n    ct state invalid drop\n    ether type != { ip, ip6 } accept\n    udp sport 67 udp dport 68 accept\n    icmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-advert } accept\n",
        );
        push_rules(&mut s, vm, FwDirection::In);
        s.push_str("    drop\n  }\n");
    }
    s.push_str("}\n");
    s
}

fn chain(vm: &VmFirewall, dir: FwDirection) -> String {
    let prefix = match dir {
        FwDirection::In => "vm",
        FwDirection::Out => "out",
    };
    format!("{prefix}_{}", vm.id.simple())
}

fn has_out(vm: &VmFirewall) -> bool {
    vm.rules.iter().any(|r| r.direction == FwDirection::Out)
}

fn push_rules(s: &mut String, vm: &VmFirewall, dir: FwDirection) {
    for line in vm
        .rules
        .iter()
        .filter(|r| r.direction == dir)
        .filter_map(rule)
    {
        let _ = writeln!(s, "    {line}");
    }
}

/// Una regla en sintaxis nft; `None` si no es válida (la API ya las valida).
fn rule(r: &FirewallRule) -> Option<String> {
    let mut parts = vec![];
    let (field, addr) = match r.direction {
        FwDirection::In => ("saddr", &r.source),
        FwDirection::Out => ("daddr", &r.dest),
    };
    if let Some(addr) = addr.as_deref().filter(|a| !a.is_empty()) {
        // shortcut: dirección solo IPv4; añadir ip6 si hace falta filtrar por redes IPv6.
        let (ip, len) = parse_cidr4(addr)?;
        parts.push(format!("ip {field} {ip}/{len}"));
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
        match (r.action, r.direction) {
            (FwAction::Accept, FwDirection::In) => "accept",
            (FwAction::Accept, FwDirection::Out) => "return",
            (FwAction::Drop, _) => "drop",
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
            enabled: true,
            direction: FwDirection::In,
            action,
            proto,
            port: Some(port.into()),
            source: Some(source.into()),
            dest: None,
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

    fn out(action: FwAction, proto: FwProto, port: &str, dest: &str) -> FirewallRule {
        FirewallRule {
            direction: FwDirection::Out,
            source: None,
            dest: Some(dest.into()),
            ..r(action, proto, port, "")
        }
    }

    /// La salida va en su propia cadena, antes que la entrada, y permitir no acaba la revisión.
    #[test]
    fn outbound_rules_return_before_the_inbound_check() {
        let (a, b) = (Uuid::from_u128(0xa), Uuid::from_u128(0xb));
        let s = script(&[
            VmFirewall {
                id: a,
                rules: vec![
                    r(FwAction::Accept, FwProto::Tcp, "22", ""),
                    out(FwAction::Accept, FwProto::Tcp, "443", "10.0.0.0/8"),
                    out(FwAction::Drop, FwProto::Any, "", ""),
                ],
            },
            VmFirewall {
                id: b,
                rules: vec![],
            },
        ]);
        let block = |name: &str| {
            let start = s.find(&format!("  chain {name} {{\n")).unwrap();
            &s[start..start + s[start..].find("  }\n").unwrap()]
        };
        let (out_a, in_b) = (
            format!("jump out_{}", a.simple()),
            format!("jump vm_{}", b.simple()),
        );
        let fwd = block("forward");
        assert!(fwd.find(&out_a).unwrap() < fwd.find(&in_b).unwrap(), "{s}");
        assert!(block("input").contains(&format!("iifname \"{}*\" {out_a}", tap_name(a))));
        assert!(!block("input").contains("oifname") && !block("output").contains("iifname"));
        let chain = block(&format!("out_{}", a.simple()));
        assert!(
            chain.ends_with("    ip daddr 10.0.0.0/8 tcp dport 443 return\n    drop\n"),
            "{chain}"
        );
        assert!(
            !chain.contains("accept") && !chain.contains("dport 22"),
            "{chain}"
        );
        assert!(!block(&format!("vm_{}", a.simple())).contains("443"));
        assert!(!s.contains(&format!("out_{}", b.simple())), "{s}");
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

    /// Con root: dos "VMs" de mentira en un bridge. La salida se filtra hacia el host (`input`) y
    /// hacia la otra VM (`forward`), y permitirla no salta la entrada de la otra.
    #[tokio::test]
    #[ignore = "requiere root, nft y ip netns"]
    async fn filters_outbound_traffic_from_the_tap() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        struct Cleanup;
        impl Drop for Cleanup {
            fn drop(&mut self) {
                sh(
                    "ip netns del nidalfwa; ip netns del nidalfwb; ip link del nidalfwbr; nft delete table bridge nidal_fw; \
                     iptables -D FORWARD -i nidalfwbr -j ACCEPT; \
                     iptables -D FORWARD -o nidalfwbr -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT",
                );
            }
        }
        let _c = Cleanup;
        let mut setup = String::from(
            "set -e; ip link add nidalfwbr type bridge; ip addr add 10.99.0.1/24 dev nidalfwbr; ip link set nidalfwbr up",
        );
        for (ns, id, ip) in [("nidalfwa", a, "10.99.0.2"), ("nidalfwb", b, "10.99.0.3")] {
            let tap = tap_name(id);
            let _ = write!(
                setup,
                "; ip netns add {ns}; ip link add {tap} type veth peer name eth0 netns {ns}; ip link set {tap} master nidalfwbr up; \
                 ip -n {ns} addr add {ip}/24 dev eth0; ip -n {ns} link set eth0 up"
            );
        }
        let made = sh(&setup);
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        // Con Docker, FORWARD en DROP también corta el tráfico dentro del bridge.
        crate::net::ensure_forward_accept("nidalfwbr")
            .await
            .unwrap();
        // Un servidor en cada extremo: el host, la VM que sale y la otra.
        let mut servers: Vec<_> = ["", "ip netns exec nidalfwa ", "ip netns exec nidalfwb "]
            .iter()
            .map(|p| {
                std::process::Command::new("sh")
                    .args(["-c", &format!("exec {p}python3 -m http.server 18080")])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_secs(1));
        let curl = |from: &str, ip: &str| {
            sh(&format!(
                "{from}curl -s -m 2 -o /dev/null http://{ip}:18080/"
            ))
            .status
            .success()
        };
        // (la VM sale al host, la VM sale a la otra, el host entra en la VM)
        let state = || {
            let vm = "ip netns exec nidalfwa ";
            (
                curl(vm, "10.99.0.1"),
                curl(vm, "10.99.0.3"),
                curl("", "10.99.0.2"),
            )
        };
        let fw = |id, rules| VmFirewall { id, rules };
        let web = || r(FwAction::Accept, FwProto::Tcp, "18080", "");
        let mut seen = vec![state()];
        for vms in [
            // Lista cerrada: solo el host.
            vec![fw(
                a,
                vec![
                    web(),
                    out(FwAction::Accept, FwProto::Tcp, "18080", "10.99.0.1"),
                    out(FwAction::Drop, FwProto::Any, "", ""),
                ],
            )],
            // Un solo destino bloqueado.
            vec![fw(
                a,
                vec![
                    web(),
                    out(FwAction::Drop, FwProto::Tcp, "18080", "10.99.0.1"),
                ],
            )],
            // Todo permitido en la salida, pero la otra VM no acepta nada.
            vec![
                fw(a, vec![web(), out(FwAction::Accept, FwProto::Any, "", "")]),
                fw(b, vec![]),
            ],
        ] {
            apply(&vms).await.unwrap();
            seen.push(state());
        }
        apply(&[]).await.unwrap();
        for s in &mut servers {
            let _ = s.kill();
        }
        assert_eq!(
            seen,
            [
                (true, true, true),
                (true, false, true),
                (false, true, true),
                (true, false, true),
            ]
        );
    }
}
