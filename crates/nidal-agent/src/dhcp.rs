//! DHCP de las redes internas: un `dnsmasq` por red como servicio transitorio (`nidal-dhcp` la de
//! `default`, `nidal-dhcp-<bridge>` las demás), atado a su bridge. Comparten el fichero de reservas:
//! cada uno solo usa las IPs de su subred.
//!
//! Solo reparte las IPs que ya asignó la IPAM del control (una por MAC, modo `static`): así una
//! VM instalada desde ISO recibe por DHCP la misma IP que Nidal le reservó. Sin DNS (`--port=0`).

use std::net::Ipv4Addr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use nidal_common::{DhcpHost, NAT_BRIDGE_PREFIX, NetworkSpec};
use tokio::process::Command;

const UNIT: &str = "nidal-dhcp";
const DNSMASQ: &str = "/usr/sbin/dnsmasq";

fn unit(bridge: &str) -> String {
    if bridge.starts_with(NAT_BRIDGE_PREFIX) {
        format!("{UNIT}-{bridge}")
    } else {
        UNIT.to_owned()
    }
}

pub fn hosts_path(data_dir: &Path) -> PathBuf {
    data_dir.join("dhcp").join("hosts")
}

/// Máscara de un prefijo IPv4, p. ej. 24 → 255.255.255.0.
fn netmask(prefix: u8) -> Ipv4Addr {
    Ipv4Addr::from(u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0))
}

/// Argumentos de dnsmasq. `net` ya está validada por `net::ensure_bridge` (bridge y CIDR).
pub fn dnsmasq_args(net: &NetworkSpec, hosts: &Path) -> anyhow::Result<Vec<String>> {
    let (ip, prefix) = net
        .cidr
        .split_once('/')
        .and_then(|(ip, p)| Some((ip.parse::<Ipv4Addr>().ok()?, p.parse::<u8>().ok()?)))
        .filter(|(_, p)| *p <= 30)
        .with_context(|| format!("CIDR no válido: {}", net.cidr))?;
    let gateway = net.gateway_cidr.split('/').next().unwrap_or_default();
    gateway
        .parse::<Ipv4Addr>()
        .with_context(|| format!("gateway no válido: {gateway}"))?;
    let dns: Vec<&str> = net
        .dns
        .iter()
        .map(String::as_str)
        .filter(|d| d.parse::<Ipv4Addr>().is_ok())
        .collect();
    let hosts = hosts.to_str().context("ruta de hosts no UTF-8")?;
    let mut a = vec![
        "--keep-in-foreground".to_owned(),
        "--conf-file=/dev/null".into(),
        "--port=0".into(),
        "--bind-interfaces".into(),
        format!("--interface={}", net.bridge),
        "--except-interface=lo".into(),
        format!("--dhcp-range={ip},static,{},12h", netmask(prefix)),
        format!("--dhcp-hostsfile={hosts}"),
        format!("--dhcp-option=option:router,{gateway}"),
        "--dhcp-authoritative".into(),
        // Sin fichero de concesiones: las IPs las decide la IPAM, no dnsmasq.
        "--leasefile-ro".into(),
        "--user=nobody".into(),
        "--group=nogroup".into(),
        "--pid-file=".into(),
        "--log-facility=-".into(),
    ];
    if !dns.is_empty() {
        a.push(format!("--dhcp-option=option:dns-server,{}", dns.join(",")));
    }
    Ok(a)
}

/// Una línea `mac,ip,nombre` por VM. Lo que no valide se descarta (el fichero lo lee dnsmasq).
pub fn hosts_file(hosts: &[DhcpHost]) -> String {
    let mac_ok = |m: &str| {
        let p: Vec<&str> = m.split(':').collect();
        p.len() == 6
            && p.iter()
                .all(|x| x.len() == 2 && x.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let name_ok = |n: &str| {
        !n.is_empty() && n.len() <= 63 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    hosts
        .iter()
        .filter(|h| mac_ok(&h.mac) && h.ip.parse::<Ipv4Addr>().is_ok())
        .map(|h| {
            if name_ok(&h.name) {
                format!("{},{},{}\n", h.mac, h.ip, h.name)
            } else {
                format!("{},{}\n", h.mac, h.ip)
            }
        })
        .collect()
}

async fn is_active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", &format!("{unit}.service")])
        .status()
        .await
        .is_ok_and(|s| s.success())
}

/// Arranca dnsmasq si no está corriendo. Si `dnsmasq` no está instalado, avisa y no hace nada:
/// las VMs con cloud-init no lo necesitan.
// shortcut: si cambian el CIDR o los DNS con dnsmasq ya en marcha no se reinicia; basta con que el CIDR de una red sea fijo, reiniciar la unidad si se vuelven editables.
pub async fn ensure(data_dir: &Path, net: &NetworkSpec) -> anyhow::Result<()> {
    if !Path::new(DNSMASQ).exists() {
        tracing::warn!("dnsmasq no está instalado: sin DHCP en la red interna");
        return Ok(());
    }
    let hosts = hosts_path(data_dir);
    if let Some(dir) = hosts.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    if !tokio::fs::try_exists(&hosts).await.unwrap_or(false) {
        tokio::fs::write(&hosts, "").await?;
    }
    let unit = unit(&net.bridge);
    if is_active(&unit).await {
        return Ok(());
    }
    let mut args = vec![
        format!("--unit={unit}"),
        "--collect".into(),
        "--quiet".into(),
        "--description=Nidal DHCP (red interna)".into(),
        "--".into(),
        DNSMASQ.into(),
    ];
    args.extend(dnsmasq_args(net, &hosts)?);
    let out = Command::new("systemd-run").args(&args).output().await?;
    if !out.status.success() {
        bail!(
            "no se pudo arrancar dnsmasq: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Para el DHCP de una red interna que se borró.
pub async fn stop(bridge: &str) -> anyhow::Result<()> {
    let unit = unit(bridge);
    if !is_active(&unit).await {
        return Ok(());
    }
    let out = Command::new("systemctl")
        .args(["stop", &format!("{unit}.service")])
        .output()
        .await?;
    if !out.status.success() {
        bail!(
            "no se pudo parar {unit}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// ¿Falta en `new` alguna pareja de MAC e IP de `old`? (Son las dos primeras partes de cada línea.)
fn drops_a_host(old: &str, new: &str) -> bool {
    let pairs = |s: &str| -> std::collections::HashSet<String> {
        let pair = |l: &str| l.split(',').take(2).collect::<Vec<_>>().join(",");
        s.lines().map(pair).collect()
    };
    !pairs(old).is_subset(&pairs(new))
}

/// Reescribe el fichero de hosts (atómicamente) y pide a dnsmasq que lo relea (SIGHUP). Si una IP deja
/// de ser de una MAC, lo reinicia: solo así olvida la concesión, y hasta 12 h después no se la daría a
/// otra. No guarda nada más, así que reiniciarlo no quita la IP a nadie.
pub async fn set_hosts(data_dir: &Path, hosts: &[DhcpHost]) -> anyhow::Result<()> {
    let path = hosts_path(data_dir);
    let body = hosts_file(hosts);
    let old = tokio::fs::read_to_string(&path).await.unwrap_or_default();
    if old == body && path.exists() {
        return Ok(());
    }
    let action: &[&str] = if drops_a_host(&old, &body) {
        &["restart"]
    } else {
        &["kill", "-s", "HUP"]
    };
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
        tokio::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).await?;
    }
    let tmp = path.with_extension("tmp");
    tokio::fs::write(&tmp, &body).await?;
    // dnsmasq relee el fichero tras el SIGHUP ya como `nobody`: tiene que poder leerlo.
    tokio::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).await?;
    tokio::fs::rename(&tmp, &path).await?;
    // Por separado: si una no está en marcha, su error no impide avisar a las demás.
    for unit in [format!("{UNIT}.service"), format!("{UNIT}-*.service")] {
        let _ = Command::new("systemctl")
            .args(action)
            .arg(&unit)
            .stderr(std::process::Stdio::null())
            .status()
            .await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net() -> NetworkSpec {
        NetworkSpec {
            bridge: "nidalbr0".into(),
            gateway_cidr: "10.77.0.1/24".into(),
            cidr: "10.77.0.0/24".into(),
            dns: vec!["1.1.1.1".into(), "9.9.9.9".into(), "x; rm".into()],
        }
    }

    #[test]
    fn dnsmasq_serves_only_static_leases_on_the_bridge() {
        let a = dnsmasq_args(&net(), Path::new("/var/lib/nidal/dhcp/hosts")).unwrap();
        for want in [
            "--port=0",
            "--interface=nidalbr0",
            "--dhcp-range=10.77.0.0,static,255.255.255.0,12h",
            "--dhcp-hostsfile=/var/lib/nidal/dhcp/hosts",
            "--dhcp-option=option:router,10.77.0.1",
            "--dhcp-option=option:dns-server,1.1.1.1,9.9.9.9",
        ] {
            assert!(a.iter().any(|x| x == want), "falta {want}: {a:?}");
        }
        let mut bad = net();
        bad.cidr = "10.77.0.0".into();
        assert!(dnsmasq_args(&bad, Path::new("/h")).is_err());
    }

    #[test]
    fn only_a_lost_pair_restarts_dnsmasq() {
        let old = "52:54:00:aa:bb:cc,10.77.0.2,web\n";
        let more = format!("{old}52:54:00:aa:bb:cd,10.77.0.3\n");
        assert!(!drops_a_host("", old) && !drops_a_host(old, &more));
        assert!(!drops_a_host(old, "52:54:00:aa:bb:cc,10.77.0.2,otro\n"));
        assert!(drops_a_host(&more, old));
        assert!(drops_a_host(old, "52:54:00:aa:bb:cd,10.77.0.2,web\n"));
    }

    #[test]
    fn hosts_file_drops_invalid_entries() {
        let h = |mac: &str, ip: &str, name: &str| DhcpHost {
            mac: mac.into(),
            ip: ip.into(),
            name: name.into(),
        };
        let s = hosts_file(&[
            h("52:54:00:aa:bb:cc", "10.77.0.2", "web"),
            h("52:54:00:aa:bb:cd", "10.77.0.3", "nombre raro,x"),
            h("zz:54:00:aa:bb:cc", "10.77.0.4", "a"),
            h("52:54:00:aa:bb:ce", "10.77.0", "b"),
        ]);
        assert_eq!(
            s,
            "52:54:00:aa:bb:cc,10.77.0.2,web\n52:54:00:aa:bb:cd,10.77.0.3\n"
        );
    }
}
