//! Red del nodo: bridge, tap al bridge, `ip_forward` y NAT.
//!
//! El tap lo crea QEMU (el kernel no permite crear tun/tap por rtnetlink); aquí solo se engancha
//! al bridge y se levanta.

use std::net::{IpAddr, Ipv4Addr};
use std::process::Stdio;
use std::time::Duration;

use futures_util::TryStreamExt;
use nidal_common::NetworkSpec;
use rtnetlink::{Handle, LinkBridge, LinkUnspec};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tracing::info;

const EEXIST: i32 = 17;
const ENODEV: i32 = 19;
const TAP_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("netlink: {0}")]
    Netlink(#[from] rtnetlink::Error),
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("red no válida: {0}")]
    Invalid(String),
    #[error("nft falló ({status}): {stderr}")]
    Nft {
        status: std::process::ExitStatus,
        stderr: String,
    },
    #[error("iptables falló ({status}): {stderr}")]
    Iptables {
        status: std::process::ExitStatus,
        stderr: String,
    },
    #[error("la interfaz {0} no apareció a tiempo")]
    LinkTimeout(String),
}

fn errno(e: &rtnetlink::Error) -> Option<i32> {
    match e {
        rtnetlink::Error::NetlinkError(m) => Some(m.raw_code().abs()),
        _ => None,
    }
}

fn parse_cidr(s: &str) -> Result<(Ipv4Addr, u8), NetError> {
    let bad = || NetError::Invalid(s.to_owned());
    let (ip, prefix) = s.split_once('/').ok_or_else(bad)?;
    let prefix: u8 = prefix.parse().map_err(|_| bad())?;
    if prefix > 32 {
        return Err(bad());
    }
    Ok((ip.parse().map_err(|_| bad())?, prefix))
}

fn valid_ifname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 15
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Script de nft: reemplaza de forma atómica e idempotente la tabla `ip nidal`.
fn nat_script(cidr: &str) -> String {
    format!(
        "table ip nidal {{}}\n\
         delete table ip nidal\n\
         table ip nidal {{\n  chain postrouting {{\n    type nat hook postrouting priority srcnat;\n    ip saddr {cidr} ip daddr != {cidr} masquerade\n  }}\n}}\n"
    )
}

async fn link_index(handle: &Handle, name: &str) -> Result<Option<u32>, NetError> {
    match handle
        .link()
        .get()
        .match_name(name.to_owned())
        .execute()
        .try_next()
        .await
    {
        Ok(msg) => Ok(msg.map(|m| m.header.index)),
        Err(e) if errno(&e) == Some(ENODEV) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn connect() -> Result<Handle, NetError> {
    let (conn, handle, _) = rtnetlink::new_connection()?;
    tokio::spawn(conn);
    Ok(handle)
}

/// Crea el bridge con la IP del gateway, activa `ip_forward` y aplica el NAT. Idempotente.
pub async fn ensure_bridge(net: &NetworkSpec) -> Result<(), NetError> {
    if !valid_ifname(&net.bridge) {
        return Err(NetError::Invalid(net.bridge.clone()));
    }
    let (gw, gw_prefix) = parse_cidr(&net.gateway_cidr)?;
    let (net_ip, net_prefix) = parse_cidr(&net.cidr)?;
    let cidr = format!("{net_ip}/{net_prefix}");

    let handle = connect()?;
    let idx = match link_index(&handle, &net.bridge).await? {
        Some(i) => i,
        None => {
            handle
                .link()
                .add(LinkBridge::new(&net.bridge).up().build())
                .execute()
                .await?;
            link_index(&handle, &net.bridge)
                .await?
                .ok_or_else(|| NetError::LinkTimeout(net.bridge.clone()))?
        }
    };
    match handle
        .address()
        .add(idx, IpAddr::V4(gw), gw_prefix)
        .execute()
        .await
    {
        Err(e) if errno(&e) != Some(EEXIST) => return Err(e.into()),
        _ => {}
    }
    handle
        .link()
        .set(LinkUnspec::new_with_index(idx).up().build())
        .execute()
        .await?;

    tokio::fs::write("/proc/sys/net/ipv4/ip_forward", "1").await?;
    apply_nat(&cidr).await?;
    ensure_host_dhcp_accept(&net.bridge).await?;
    ensure_forward_accept(&net.bridge).await
}

/// Reglas de `FORWARD` que dejan pasar el tráfico del bridge (argumentos separados, sin shell).
fn forward_rules(bridge: &str) -> [Vec<String>; 2] {
    let v = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect();
    [
        v(&["-i", bridge, "-j", "ACCEPT"]),
        v(&[
            "-o",
            bridge,
            "-m",
            "conntrack",
            "--ctstate",
            "RELATED,ESTABLISHED",
            "-j",
            "ACCEPT",
        ]),
    ]
}

async fn iptables(args: &[String]) -> Result<std::process::Output, std::io::Error> {
    Command::new("iptables").args(args).output().await
}

/// Docker (o ufw) deja la política de `FORWARD` en DROP y las VMs se quedan sin Internet. Si
/// `iptables` existe y la política es DROP, inserta de forma idempotente las reglas del bridge.
/// Corre en cada reconciliación, así que se reponen si Docker las quita.
pub async fn ensure_forward_accept(bridge: &str) -> Result<(), NetError> {
    if !valid_ifname(bridge) {
        return Err(NetError::Invalid(bridge.to_owned()));
    }
    let list = match iptables(&["-S".into(), "FORWARD".into()]).await {
        Ok(o) if o.status.success() => o,
        Ok(_) => return Ok(()), // sin permiso o sin tabla filter: no se puede saber
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if !String::from_utf8_lossy(&list.stdout)
        .lines()
        .any(|l| l.trim() == "-P FORWARD DROP")
    {
        return Ok(());
    }
    for rule in forward_rules(bridge) {
        let with = |op: &str| {
            let mut a = vec![op.to_owned(), "FORWARD".to_owned()];
            a.extend(rule.iter().cloned());
            a
        };
        if iptables(&with("-C")).await?.status.success() {
            continue;
        }
        let out = iptables(&with("-I")).await?;
        if !out.status.success() {
            return Err(NetError::Iptables {
                status: out.status,
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            });
        }
        info!(
            bridge,
            "FORWARD está en DROP: regla de iptables añadida para el bridge"
        );
    }
    Ok(())
}

/// El cortafuegos de la ISO (`inet nidal_host`, política DROP) de versiones anteriores a la 0.2.5
/// no deja pasar el DHCP del bridge. Si esa tabla existe y le falta la regla, se inserta; se
/// repone sola en cada reconciliación si `systemctl reload nftables` la quita.
pub async fn ensure_host_dhcp_accept(bridge: &str) -> Result<(), NetError> {
    if !valid_ifname(bridge) {
        return Err(NetError::Invalid(bridge.to_owned()));
    }
    let Ok(list) = Command::new("nft")
        .args(["list", "chain", "inet", "nidal_host", "input"])
        .output()
        .await
    else {
        return Ok(());
    };
    // Sin la tabla (instalación desde .deb con otro cortafuegos): nada que hacer.
    if !list.status.success() {
        return Ok(());
    }
    let rule = format!("iifname \"{bridge}\" udp dport 67 accept");
    if String::from_utf8_lossy(&list.stdout).contains(&rule) {
        return Ok(());
    }
    let out = Command::new("nft")
        .args(["insert", "rule", "inet", "nidal_host", "input"])
        .args(["iifname", bridge, "udp", "dport", "67", "accept"])
        .output()
        .await?;
    if !out.status.success() {
        return Err(NetError::Nft {
            status: out.status,
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        });
    }
    info!(bridge, "regla de DHCP añadida al cortafuegos del host");
    Ok(())
}

async fn apply_nat(cidr: &str) -> Result<(), NetError> {
    nft_apply(&nat_script(cidr)).await
}

/// Aplica un guion de nft en una sola transacción.
pub(crate) async fn nft_apply(script: &str) -> Result<(), NetError> {
    let mut child = Command::new("nft")
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(script.as_bytes()).await?;
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(NetError::Nft {
            status: out.status,
            stderr,
        });
    }
    Ok(())
}

/// `true` si `name` es un bridge del host (lo crea el administrador o el instalador, no Nidal).
pub async fn bridge_exists(name: &str) -> bool {
    valid_ifname(name)
        && tokio::fs::try_exists(format!("/sys/class/net/{name}/bridge"))
            .await
            .unwrap_or(false)
}

/// Engancha el tap (creado por QEMU) al bridge y lo levanta. Espera hasta 2 s a que exista.
pub async fn attach_tap(tap: &str, bridge: &str) -> Result<(), NetError> {
    if !valid_ifname(tap) || !valid_ifname(bridge) {
        return Err(NetError::Invalid(format!("{tap}/{bridge}")));
    }
    let handle = connect()?;
    let br = link_index(&handle, bridge)
        .await?
        .ok_or_else(|| NetError::LinkTimeout(bridge.to_owned()))?;
    let deadline = tokio::time::Instant::now() + TAP_WAIT;
    let idx = loop {
        if let Some(i) = link_index(&handle, tap).await? {
            break i;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(NetError::LinkTimeout(tap.to_owned()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    handle
        .link()
        .set(LinkUnspec::new_with_index(idx).controller(br).up().build())
        .execute()
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_hostile_networks() {
        assert!(parse_cidr("10.77.0.0/24").is_ok());
        for bad in [
            "10.77.0.0",
            "10.77.0.0/33",
            "x/24",
            "10.0.0.0/8; flush ruleset",
        ] {
            assert!(parse_cidr(bad).is_err(), "{bad}");
        }
        assert!(!valid_ifname("br0; ls") && !valid_ifname("") && !valid_ifname(&"a".repeat(16)));
        assert!(
            nat_script("10.77.0.0/24")
                .contains("ip saddr 10.77.0.0/24 ip daddr != 10.77.0.0/24 masquerade")
        );
    }

    #[test]
    fn forward_rules_are_argument_lists() {
        let [a, b] = forward_rules("nidalbr0");
        assert_eq!(a, ["-i", "nidalbr0", "-j", "ACCEPT"]);
        assert_eq!(
            b,
            [
                "-o",
                "nidalbr0",
                "-m",
                "conntrack",
                "--ctstate",
                "RELATED,ESTABLISHED",
                "-j",
                "ACCEPT"
            ]
        );
    }

    // Los siguientes necesitan root: se ejecutan con `--ignored` como root.
    fn sh(cmd: &str) -> String {
        let o = std::process::Command::new("sh")
            .args(["-c", cmd])
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn default_net() -> NetworkSpec {
        NetworkSpec {
            bridge: "nidalbr0".into(),
            gateway_cidr: "10.77.0.1/24".into(),
            cidr: "10.77.0.0/24".into(),
            dns: vec![],
        }
    }

    /// Restaura la política de FORWARD y borra las reglas del bridge de prueba.
    struct RestoreForward(String);
    impl Drop for RestoreForward {
        fn drop(&mut self) {
            sh("iptables -D FORWARD -i nidalbr0 -j ACCEPT");
            sh(
                "iptables -D FORWARD -o nidalbr0 -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT",
            );
            sh(&format!("iptables -P FORWARD {}", self.0));
        }
    }

    struct DelTap(&'static str);
    impl Drop for DelTap {
        fn drop(&mut self) {
            sh(&format!("ip link del {}", self.0));
        }
    }

    #[tokio::test]
    #[ignore = "requiere root e iptables"]
    async fn forward_drop_gets_each_rule_once() {
        let policy = if sh("iptables -S FORWARD").contains("-P FORWARD DROP") {
            "DROP"
        } else {
            "ACCEPT"
        };
        let _restore = RestoreForward(policy.into());
        sh("iptables -P FORWARD DROP");
        ensure_bridge(&default_net()).await.unwrap();
        ensure_bridge(&default_net()).await.unwrap();
        let rules = sh("iptables -S FORWARD");
        let count = |needle: &str| rules.lines().filter(|l| l.contains(needle)).count();
        assert_eq!(count("-A FORWARD -i nidalbr0 -j ACCEPT"), 1, "{rules}");
        assert_eq!(count("-A FORWARD -o nidalbr0 -m conntrack"), 1, "{rules}");

        // Con la política en ACCEPT no se toca nada.
        sh("iptables -D FORWARD -i nidalbr0 -j ACCEPT");
        sh("iptables -D FORWARD -o nidalbr0 -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT");
        sh("iptables -P FORWARD ACCEPT");
        ensure_forward_accept("nidalbr0").await.unwrap();
        assert!(!sh("iptables -S FORWARD").contains("nidalbr0"));
    }

    #[tokio::test]
    #[ignore = "requiere root"]
    async fn bridge_nat_and_tap() {
        ensure_bridge(&default_net()).await.unwrap();
        ensure_bridge(&default_net()).await.unwrap();

        let addr = sh("ip -j addr show nidalbr0");
        assert!(
            addr.contains("\"local\":\"10.77.0.1\"") && addr.contains("\"prefixlen\":24"),
            "{addr}"
        );
        assert!(sh("nft -j list table ip nidal").contains("masquerade"));

        sh("ip tuntap add mode tap ntest0");
        let _guard = DelTap("ntest0");
        attach_tap("ntest0", "nidalbr0").await.unwrap();
        let link = sh("ip -j link show ntest0");
        assert!(
            link.contains("\"master\":\"nidalbr0\"") && link.contains("\"UP\""),
            "{link}"
        );

        assert!(matches!(
            attach_tap("noexiste0", "nidalbr0").await,
            Err(NetError::LinkTimeout(_))
        ));
    }
}
