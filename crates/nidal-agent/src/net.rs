//! Red del nodo: bridge, tap al bridge, `ip_forward` y NAT.
//!
//! El tap lo crea QEMU (el kernel no permite crear tun/tap por rtnetlink); aquí solo se engancha
//! al bridge y se levanta.

use std::net::{IpAddr, Ipv4Addr};
use std::process::Stdio;
use std::time::Duration;

use futures_util::TryStreamExt;
use nidal_common::NetworkSpec;
use rtnetlink::{Handle, LinkBridge, LinkUnspec, LinkVlan};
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
    #[error("no se pudo crear la VLAN {1} sobre {0}: ¿la usa ya otra interfaz del host?")]
    VlanBusy(String, u16),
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

/// Puente y etiqueta de una red VLAN, escrita `<puente>.<etiqueta>` (p. ej. `br0.100`).
fn parse_vlan(name: &str) -> Option<(&str, u16)> {
    let (parent, tag) = name.split_once('.')?;
    let tag = tag.parse().ok().filter(|t| (1..=4094).contains(t))?;
    valid_ifname(parent).then_some((parent, tag))
}

/// `true` si `name` es un bridge del host (lo crea el administrador o el instalador, no Nidal). El de
/// una VLAN lo crea `attach_tap`: basta con que exista el puente sobre el que va.
pub async fn bridge_exists(name: &str) -> bool {
    let name = parse_vlan(name).map_or(name, |(parent, _)| parent);
    valid_ifname(name)
        && tokio::fs::try_exists(format!("/sys/class/net/{name}/bridge"))
            .await
            .unwrap_or(false)
}

/// El host no participa en la VLAN: sin IPv6, que se configuraría solo y abriría el panel desde ella.
async fn disable_ipv6(ifname: &str) -> Result<(), NetError> {
    let path = format!("/proc/sys/net/ipv6/conf/{ifname}/disable_ipv6");
    match tokio::fs::write(path, "1").await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Bridge `nidalv<tag>` con la VLAN `tag` de `parent` (interfaz `nidalt<tag>`). Idempotente; devuelve
/// el índice del bridge.
// shortcut: al borrar la red, las dos interfaces quedan en el nodo hasta que se reinicia; quitarlas
// si algún día se crean y borran VLANs a menudo.
async fn ensure_vlan_bridge(handle: &Handle, parent: &str, tag: u16) -> Result<u32, NetError> {
    let parent_idx = link_index(handle, parent)
        .await?
        .ok_or_else(|| NetError::LinkTimeout(parent.to_owned()))?;
    let (port, bridge) = (format!("nidalt{tag}"), format!("nidalv{tag}"));
    // Si cambió el puente de `lan`, la interfaz antigua lleva a otra red.
    if let Some(old) = link_index(handle, &port).await?
        && !tokio::fs::try_exists(format!("/sys/class/net/{port}/lower_{parent}")).await?
    {
        handle.link().del(old).execute().await?;
    }
    // Se crean apagadas, para quitarles IPv6 antes. EEXIST: ya estaban, o las crea a la vez otra VM.
    for msg in [
        LinkVlan::new(&port, parent_idx, tag).build(),
        LinkBridge::new(&bridge).build(),
    ] {
        match handle.link().add(msg).execute().await {
            Err(e) if errno(&e) != Some(EEXIST) => return Err(e.into()),
            _ => {}
        }
    }
    let port_idx = link_index(handle, &port)
        .await?
        .ok_or_else(|| NetError::VlanBusy(parent.to_owned(), tag))?;
    let br = link_index(handle, &bridge)
        .await?
        .ok_or_else(|| NetError::LinkTimeout(bridge.clone()))?;
    disable_ipv6(&port).await?;
    disable_ipv6(&bridge).await?;
    for msg in [
        LinkUnspec::new_with_index(port_idx)
            .controller(br)
            .up()
            .build(),
        LinkUnspec::new_with_index(br).up().build(),
    ] {
        handle.link().set(msg).execute().await?;
    }
    ensure_forward_accept(&bridge).await?;
    Ok(br)
}

/// Engancha el tap (creado por QEMU) al bridge, o al de una VLAN suya (`br0.100`), y lo levanta.
/// Espera hasta 2 s a que exista el tap.
pub async fn attach_tap(tap: &str, bridge: &str) -> Result<(), NetError> {
    let vlan = parse_vlan(bridge);
    if !valid_ifname(tap) || (vlan.is_none() && !valid_ifname(bridge)) {
        return Err(NetError::Invalid(format!("{tap}/{bridge}")));
    }
    let handle = connect()?;
    let br = match vlan {
        Some((parent, tag)) => ensure_vlan_bridge(&handle, parent, tag).await?,
        None => link_index(&handle, bridge)
            .await?
            .ok_or_else(|| NetError::LinkTimeout(bridge.to_owned()))?,
    };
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
    fn vlan_names() {
        assert_eq!(parse_vlan("br0.100"), Some(("br0", 100)));
        for bad in [
            "br0", "br0.0", "br0.4095", "br0.", ".5", "br0.1.2", "br 0.5", "br0.-1",
        ] {
            assert_eq!(parse_vlan(bad), None, "{bad}");
        }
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

    struct DelVlanTest;
    impl Drop for DelVlanTest {
        fn drop(&mut self) {
            for l in [
                "nidalvtbr",
                "nidalvtbr2",
                "nidalv77",
                "nidalv78",
                "nidalv79",
            ] {
                sh(&format!("ip link del {l}"));
            }
            sh("ip netns del nidalvta; ip netns del nidalvtb");
        }
    }

    /// Una "VM" de mentira en la VLAN 77 llega al equipo que está en ella al otro lado del cable, y
    /// en la 78 no.
    #[tokio::test]
    #[ignore = "requiere root"]
    async fn vlan_tags_the_traffic_of_the_vm() {
        drop(DelVlanTest);
        let _clean = DelVlanTest;
        sh(
            "set -e; ip link add nidalvtbr type bridge; ip link set nidalvtbr up; ip netns add nidalvta; ip netns add nidalvtb; \
             ip link add nvtcable type veth peer name eth0 netns nidalvta; ip link set nvtcable master nidalvtbr up; \
             ip -n nidalvta link set eth0 up; ip -n nidalvta link add link eth0 name v77 type vlan id 77; \
             ip -n nidalvta addr add 10.99.8.1/24 dev v77; ip -n nidalvta link set v77 up; \
             ip link add nvtvm type veth peer name eth0 netns nidalvtb; \
             ip -n nidalvtb addr add 10.99.8.2/24 dev eth0; ip -n nidalvtb link set eth0 up",
        );
        let ping = || {
            sh("ip netns exec nidalvtb ping -c3 -i0.3 -W1 10.99.8.1").contains(" 0% packet loss")
        };

        assert!(bridge_exists("nidalvtbr.77").await && !bridge_exists("noexiste0.77").await);
        for _ in 0..2 {
            attach_tap("nvtvm", "nidalvtbr.77").await.unwrap();
        }
        assert!(ping(), "{}", sh("ip -d link; bridge fdb"));
        for l in ["nidalt77", "nidalv77"] {
            assert_eq!(sh(&format!("ip addr show {l} | grep inet")), "");
        }

        attach_tap("nvtvm", "nidalvtbr.78").await.unwrap();
        assert!(!ping());

        // Otro puente para `lan`: la VLAN pasa a colgar de él.
        sh(
            "ip link add nidalvtbr2 type bridge; ip link set nidalvtbr2 up; ip link set nvtcable master nidalvtbr2",
        );
        attach_tap("nvtvm", "nidalvtbr2.77").await.unwrap();
        assert!(ping(), "{}", sh("ip -d link"));

        // La VLAN ya es de otra interfaz del host.
        sh("ip link add link nidalvtbr2 name nidalvtx type vlan id 79");
        assert!(matches!(
            attach_tap("nvtvm", "nidalvtbr2.79").await,
            Err(NetError::VlanBusy(_, 79))
        ));
    }
}
