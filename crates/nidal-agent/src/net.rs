//! Red del nodo: bridge, tap al bridge, `ip_forward` y NAT.
//!
//! El tap lo crea QEMU (el kernel no permite crear tun/tap por rtnetlink); aquí solo se engancha
//! al bridge y se levanta.

use std::net::{IpAddr, Ipv4Addr};
use std::process::Stdio;
use std::time::Duration;

use futures_util::TryStreamExt;
use nidal_common::{NAT_BRIDGE_PREFIX, NetworkSpec, cidrs_overlap};
use rtnetlink::packet_route::address::AddressAttribute;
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
    #[error("no se pudo limitar la velocidad de la tarjeta: {0}")]
    Limit(String),
    #[error("no se pudo crear la VLAN {1} sobre {0}: ¿la usa ya otra interfaz del host?")]
    VlanBusy(String, u16),
    #[error("la subred {0} se cruza con {1}, que ya usa el host")]
    Overlap(String, String),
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

/// ¿Es el bridge de una red interna creada aparte de `default` (`nidal_common::nat_bridge`)?
fn is_nat_bridge(name: &str) -> bool {
    name.strip_prefix(NAT_BRIDGE_PREFIX)
        .is_some_and(|h| h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Tabla `ip` de nft de la red de ese bridge.
fn nat_table(bridge: &str) -> String {
    if is_nat_bridge(bridge) {
        format!("nidal_{bridge}")
    } else {
        "nidal".to_owned()
    }
}

/// Script de nft: reemplaza de forma atómica e idempotente la tabla de la red. Las redes creadas
/// aparte de `default` quedan aisladas de las demás del host; basta con que lo haga una de las dos.
fn nat_script(bridge: &str, cidr: &str) -> String {
    let table = nat_table(bridge);
    let isolate = if is_nat_bridge(bridge) {
        format!(
            "  chain forward {{\n    type filter hook forward priority filter;\n    \
             iifname \"{bridge}\" oifname != \"{bridge}\" oifname \"nidal*\" drop\n    \
             oifname \"{bridge}\" iifname != \"{bridge}\" iifname \"nidal*\" drop\n  }}\n"
        )
    } else {
        String::new()
    };
    format!(
        "table ip {table} {{}}\n\
         delete table ip {table}\n\
         table ip {table} {{\n  chain postrouting {{\n    type nat hook postrouting priority srcnat;\n    ip saddr {cidr} ip daddr != {cidr} masquerade\n  }}\n{isolate}}}\n"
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
    nft_apply(&nat_script(&net.bridge, &cidr)).await?;
    ensure_host_dhcp_accept(&net.bridge).await?;
    ensure_forward_accept(&net.bridge).await
}

/// `ensure_bridge` de una red interna creada aparte de `default`. Al crear el bridge comprueba que su
/// subred no sea ya de otra interfaz: el host perdería su propia red.
// shortcut: solo mira las direcciones del host, no sus rutas a otras redes; mirar la tabla de rutas
// si alguien tapa así una red a la que llega por un router.
pub async fn ensure_nat_bridge(net: &NetworkSpec) -> Result<(), NetError> {
    if !is_nat_bridge(&net.bridge) {
        return Err(NetError::Invalid(net.bridge.clone()));
    }
    let subnet = parse_cidr(&net.cidr)?;
    let handle = connect()?;
    if link_index(&handle, &net.bridge).await?.is_none() {
        let mut addrs = handle.address().get().execute();
        while let Some(m) = addrs.try_next().await? {
            for a in &m.attributes {
                if let AddressAttribute::Address(IpAddr::V4(ip)) = a
                    && cidrs_overlap(subnet, (*ip, m.header.prefix_len))
                {
                    let used = format!("{ip}/{}", m.header.prefix_len);
                    return Err(NetError::Overlap(net.cidr.clone(), used));
                }
            }
        }
    }
    ensure_bridge(net).await
}

/// Bridges de redes internas que ya no están en `nets` y no tienen ninguna VM enganchada.
pub async fn unused_nat_bridges(nets: &[NetworkSpec]) -> Result<Vec<String>, NetError> {
    let mut out = vec![];
    let mut dir = tokio::fs::read_dir("/sys/class/net").await?;
    while let Some(e) = dir.next_entry().await? {
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        if !is_nat_bridge(&name) || nets.iter().any(|n| n.bridge == name) {
            continue;
        }
        let mut ports = tokio::fs::read_dir(e.path().join("brif")).await?;
        if ports.next_entry().await?.is_none() {
            out.push(name);
        }
    }
    Ok(out)
}

/// Quita el bridge de una red interna borrada y su tabla de nft.
// shortcut: sus reglas en el cortafuegos del host (DHCP y FORWARD) quedan hasta que se reinicia; no
// casan con nada, porque el nombre del bridge no se reutiliza.
pub async fn remove_nat_bridge(bridge: &str) -> Result<(), NetError> {
    let table = nat_table(bridge);
    let handle = connect()?;
    if let Some(idx) = link_index(&handle, bridge).await? {
        handle.link().del(idx).execute().await?;
    }
    nft_apply(&format!("table ip {table} {{}}\ndelete table ip {table}\n")).await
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
    let rule = format!("iifname \"{bridge}\" udp dport 67 accept");
    ensure_host_accept(&rule).await
}

/// Lo mismo para las migraciones en vivo que llegan de otro nodo: sin ella no pasan entre dos equipos instalados con la
/// ISO. Quién puede usarla se elige en el cortafuegos del equipo.
pub async fn ensure_host_migration_accept() -> Result<(), NetError> {
    let (from, to) = (
        nidal_common::MIGRATION_PORTS.start(),
        nidal_common::MIGRATION_PORTS.end(),
    );
    ensure_host_accept(&format!("tcp dport {from}-{to} accept")).await
}

/// `rule`, ya comprobada y escrita como la enseña nft, en el cortafuegos de la ISO.
async fn ensure_host_accept(rule: &str) -> Result<(), NetError> {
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
    if String::from_utf8_lossy(&list.stdout).contains(rule) {
        return Ok(());
    }
    let out = Command::new("nft")
        .args(["insert", "rule", "inet", "nidal_host", "input"])
        .arg(rule)
        .output()
        .await?;
    if !out.status.success() {
        return Err(NetError::Nft {
            status: out.status,
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        });
    }
    info!("regla añadida al cortafuegos del host: {rule}");
    Ok(())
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

/// El bridge `bridge`, o el de una VLAN suya (`br0.100`), que crea si falta. Devuelve su nombre de interfaz.
pub(crate) async fn ensure_link(bridge: &str) -> Result<String, NetError> {
    let handle = connect()?;
    let index = match parse_vlan(bridge) {
        Some((parent, tag)) => ensure_vlan_bridge(&handle, parent, tag).await?,
        None if valid_ifname(bridge) => link_index(&handle, bridge)
            .await?
            .ok_or_else(|| NetError::LinkTimeout(bridge.to_owned()))?,
        None => return Err(NetError::Invalid(bridge.to_owned())),
    };
    let mut name = [0; libc::IF_NAMESIZE];
    // SAFETY: el búfer mide lo que pide la función, que lo termina en cero.
    let ok = unsafe { !libc::if_indextoname(index, name.as_mut_ptr()).is_null() };
    if !ok {
        return Err(NetError::LinkTimeout(bridge.to_owned()));
    }
    // SAFETY: lo acaba de escribir `if_indextoname`.
    let name = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
    Ok(name.to_string_lossy().into_owned())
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

/// Ejecuta `tc` o `ip`, los dos de iproute2.
async fn iproute(cmd: &str, args: &str) -> Result<(), NetError> {
    let out = Command::new(cmd)
        .args(args.split_whitespace())
        .output()
        .await
        .map_err(|e| NetError::Limit(format!("{cmd}: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(NetError::Limit(format!("{cmd}: {stderr}")));
    }
    Ok(())
}

/// La interfaz `ifb` por la que pasa lo que sale de la VM por ese tap: `nv…` → `ni…`.
pub(crate) fn ifb_name(tap: &str) -> String {
    tap.replacen("nv", "ni", 1)
}

/// Borra la interfaz del límite, que no se va con el tap. Si no la hay no es un error.
// shortcut: si la VM se apaga desde dentro, queda sin uso hasta que se enciende o se borra; quitarla\n// también al ver que se apagó, si molesta.
pub async fn drop_limit(tap: &str) -> Result<(), NetError> {
    let ifb = ifb_name(tap);
    if ifb == tap || !tokio::fs::try_exists(format!("/sys/class/net/{ifb}")).await? {
        return Ok(());
    }
    iproute("ip", &format!("link del {ifb}")).await
}

/// Limita el tap a `mbit` Mbit/s en cada sentido, o le quita el límite. A la entrada de una interfaz no
/// hay cola, y descartar lo que se pasa hunde el TCP (de 40 Mbit/s quedan 7): lo que sale de la VM da
/// un rodeo por una `ifb`, que sí la tiene.
pub async fn limit_tap(tap: &str, mbit: Option<u32>) -> Result<(), NetError> {
    let ifb = ifb_name(tap);
    if !valid_ifname(tap) || ifb == tap {
        return Err(NetError::Invalid(tap.to_owned()));
    }
    // Fallan si no había límite.
    let _ = iproute("tc", &format!("qdisc del dev {tap} root")).await;
    let _ = iproute("tc", &format!("qdisc del dev {tap} ingress")).await;
    drop_limit(tap).await?;
    for (cmd, args) in limit_steps(tap, mbit) {
        iproute(cmd, &args).await?;
        if args.starts_with("link add") {
            disable_ipv6(&ifb).await?;
        }
    }
    Ok(())
}

/// Las órdenes que ponen el límite en un tap que no lo tiene.
pub(crate) fn limit_steps(tap: &str, mbit: Option<u32>) -> Vec<(&'static str, String)> {
    let ifb = ifb_name(tap);
    let Some(mbit) = mbit else { return vec![] };
    // 10 ms de tráfico, y nunca menos de 128 KiB: un paquete sin trocear llega a 64 KiB y pico.
    let burst = (u64::from(mbit) * 1250).max(128 << 10);
    let queue = format!("root tbf rate {mbit}mbit burst {burst} latency 50ms");
    vec![
        ("tc", format!("qdisc add dev {tap} {queue}")),
        ("ip", format!("link add {ifb} type ifb")),
        ("tc", format!("qdisc add dev {ifb} {queue}")),
        ("ip", format!("link set {ifb} up")),
        ("tc", format!("qdisc add dev {tap} handle ffff: ingress")),
        (
            "tc",
            format!(
                "filter add dev {tap} parent ffff: protocol all prio 1 matchall action mirred egress redirect dev {ifb}"
            ),
        ),
    ]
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
            nat_script("nidalbr0", "10.77.0.0/24")
                .contains("ip saddr 10.77.0.0/24 ip daddr != 10.77.0.0/24 masquerade")
        );
    }

    #[test]
    fn extra_nat_networks_are_isolated_in_their_own_table() {
        let bridge = nidal_common::nat_bridge(uuid::Uuid::from_u128(0xabc << 96));
        assert_eq!(bridge, "nidaln00000abc");
        assert!(is_nat_bridge(&bridge) && valid_ifname(&bridge));
        assert!(!is_nat_bridge("nidalbr0") && !is_nat_bridge("nidaln00000abz"));
        let s = nat_script(&bridge, "10.78.0.0/24");
        assert!(s.contains("delete table ip nidal_nidaln00000abc\n"), "{s}");
        assert!(
            s.contains("oifname != \"nidaln00000abc\" oifname \"nidal*\" drop"),
            "{s}"
        );
        assert!(!nat_script("nidalbr0", "10.77.0.0/24").contains("forward"));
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

    struct DelNatTest;
    impl Drop for DelNatTest {
        fn drop(&mut self) {
            sh("ip netns del nidalna; ip netns del nidalnb");
            for b in ["nidaln0000000a", "nidaln0000000b"] {
                sh(&format!(
                    "systemctl stop nidal-dhcp-{b}; ip link del {b}; nft delete table ip nidal_{b}"
                ));
            }
        }
    }

    /// Dos redes internas con una "VM" cada una: cada una llega a su puerta de enlace y no a la otra
    /// VM. Con VMs no se quitan aunque sobren; sin ellas, sí, con su DHCP y su tabla.
    #[tokio::test]
    #[ignore = "requiere root"]
    async fn extra_nat_networks_are_isolated_and_removed() {
        use nidal_common::NodeApi;
        drop(DelNatTest);
        let _clean = DelNatTest;
        let dir = tempfile::tempdir().unwrap();
        let agent = crate::Agent::new(dir.path().to_owned(), dir.path().join("run"));
        let net = |x: &str, n: u8| NetworkSpec {
            bridge: format!("nidaln0000000{x}"),
            gateway_cidr: format!("10.99.{n}.1/24"),
            cidr: format!("10.99.{n}.0/24"),
            dns: vec![],
        };
        let nets = [net("a", 20), net("b", 21)];
        for _ in 0..2 {
            agent.sync_networks(&nets).await.unwrap();
        }
        for (x, n) in [("a", 20), ("b", 21)] {
            sh(&format!(
                "ip netns add nidaln{x}; ip link add nvnat{x} type veth peer name eth0 netns nidaln{x}; \
                 ip -n nidaln{x} addr add 10.99.{n}.2/24 dev eth0; ip -n nidaln{x} link set eth0 up; \
                 ip -n nidaln{x} route add default via 10.99.{n}.1"
            ));
            attach_tap(&format!("nvnat{x}"), &format!("nidaln0000000{x}"))
                .await
                .unwrap();
        }
        let ping = |x: &str, ip: &str| {
            sh(&format!("ip netns exec nidaln{x} ping -c3 -i0.3 -W1 {ip}"))
                .contains(" 0% packet loss")
        };
        assert!(ping("a", "10.99.20.1") && ping("b", "10.99.21.1"));
        assert!(!ping("a", "10.99.21.2") && !ping("b", "10.99.20.2"));
        // Lo que las separa es la cadena `forward`: sin ella el host encamina de una a otra.
        sh(
            "nft flush chain ip nidal_nidaln0000000a forward; nft flush chain ip nidal_nidaln0000000b forward",
        );
        assert!(ping("a", "10.99.21.2"), "{}", sh("nft list ruleset"));

        let mut other = net("c", 20);
        other.cidr = "10.99.20.128/25".into();
        let e = agent
            .sync_networks(&[nets[0].clone(), nets[1].clone(), other])
            .await;
        assert!(format!("{:#}", e.unwrap_err()).contains("se cruza"));

        agent.sync_networks(&[]).await.unwrap();
        assert!(ping("a", "10.99.20.1"), "con VMs no se quita");
        sh("ip link del nvnata; ip link del nvnatb");
        agent.sync_networks(&[]).await.unwrap();
        assert_eq!(sh("ls /sys/class/net | grep nidaln0000000"), "");
        assert_eq!(sh("nft list tables | grep nidaln0000000"), "");
        assert_eq!(
            sh("systemctl is-active nidal-dhcp-nidaln0000000a").trim(),
            "inactive"
        );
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
