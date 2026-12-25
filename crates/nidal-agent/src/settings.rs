//! Zona horaria (timedated) y DNS (systemd-resolved) del equipo. La red no se toca.

use std::path::Path;

use anyhow::{Context, bail};
use nidal_common::{HostDns, HostSettings, SetHostSettings};

use crate::services::run;

const LEGACY_ZONE: &str = "/etc/timezone";
/// Lo elegido en Nidal. Sin este fichero, el DNS es el de la red (DHCP o el del instalador).
const DNS_CONF: &str = "/etc/systemd/resolved.conf.d/nidal.conf";
const HEADER: &str = "# Lo escribe Nidal desde «Sistema»: no editarlo a mano.\n[Resolve]\n";

/// `~.` manda todas las consultas a estos servidores, y no a los que da la red.
fn dns_conf(dns: &HostDns) -> String {
    let search = dns.search.as_deref().unwrap_or_default();
    format!(
        "{HEADER}DNS={}\nDomains={}\n",
        dns.servers.join(" "),
        format!("{search} ~.").trim_start()
    )
}

fn parse_dns_conf(conf: &str) -> HostDns {
    let get = |key: &str| {
        let mut lines = conf.lines().filter_map(|l| l.split_once('='));
        let value = lines.find(|(k, _)| *k == key).map_or("", |(_, v)| v);
        value.split_whitespace().map(str::to_owned)
    };
    HostDns {
        servers: get("DNS").collect(),
        search: get("Domains").find(|d| d != "~."),
        ..Default::default()
    }
}

/// Los servidores de cada tarjeta en `resolvectl dns`: los que da la red.
fn parse_link_dns(out: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in out.lines().filter(|l| l.starts_with("Link ")) {
        let servers = line.split_once("): ").map_or("", |(_, s)| s);
        for s in servers.split_whitespace() {
            if !found.iter().any(|f| f == s) {
                found.push(s.to_owned());
            }
        }
    }
    found
}

/// `None` si el equipo no resuelve con systemd-resolved: su DNS se cambia a su manera.
async fn read_dns() -> anyhow::Result<Option<HostDns>> {
    let resolv = tokio::fs::canonicalize("/etc/resolv.conf").await;
    if !resolv.is_ok_and(|p| p.starts_with("/run/systemd/resolve")) {
        return Ok(None);
    }
    let conf = match tokio::fs::read_to_string(DNS_CONF).await {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        r => r.with_context(|| format!("no se pudo leer {DNS_CONF}"))?,
    };
    Ok(Some(HostDns {
        automatic: parse_link_dns(&run("resolvectl", &["dns"]).await?),
        ..parse_dns_conf(&conf)
    }))
}

pub async fn read() -> anyhow::Result<HostSettings> {
    let show = run(
        "timedatectl",
        &["show", "-p", "Timezone", "-p", "NTPSynchronized"],
    )
    .await?;
    let get = |key: &str| {
        let mut lines = show.lines().filter_map(|l| l.split_once('='));
        lines.find(|(k, _)| *k == key).map(|(_, v)| v.to_owned())
    };
    let zones = run("timedatectl", &["--no-pager", "list-timezones"]).await?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    Ok(HostSettings {
        timezone: get("Timezone").unwrap_or_default(),
        timezones: zones.lines().map(str::to_owned).collect(),
        now: now.as_secs() as i64,
        synced: get("NTPSynchronized").as_deref() == Some("yes"),
        dns: read_dns().await?,
    })
}

async fn write_dns(dns: &HostDns) -> anyhow::Result<()> {
    if read_dns().await?.is_none() {
        bail!("este equipo no usa systemd-resolved: su DNS no se puede cambiar desde Nidal");
    }
    if dns.servers.is_empty() {
        match tokio::fs::remove_file(DNS_CONF).await {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            r => r.with_context(|| format!("no se pudo borrar {DNS_CONF}"))?,
        }
    } else {
        let dir = Path::new(DNS_CONF).parent().context("sin carpeta")?;
        tokio::fs::create_dir_all(dir).await?;
        let tmp = format!("{DNS_CONF}.tmp");
        tokio::fs::write(&tmp, dns_conf(dns)).await?;
        tokio::fs::rename(&tmp, DNS_CONF).await?;
    }
    run("systemctl", &["restart", "systemd-resolved.service"]).await?;
    Ok(())
}

/// Cambia solo lo que venga. Los valores ya llegan comprobados.
pub async fn write(new: &SetHostSettings) -> anyhow::Result<()> {
    if let Some(zone) = &new.timezone {
        tracing::info!("zona horaria {zone} pedida desde la API");
        run("timedatectl", &["set-timezone", "--", zone]).await?;
        // El instalador lo escribe, y Debian 13 ya no lo cambia: se quedaría con la zona anterior.
        if tokio::fs::try_exists(LEGACY_ZONE).await? {
            tokio::fs::write(LEGACY_ZONE, format!("{zone}\n")).await?;
        }
    }
    if let Some(dns) = &new.dns {
        tracing::info!("DNS {:?} pedido desde la API", dns.servers);
        write_dns(dns).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dns_file_round_trips() {
        let mut dns = HostDns {
            servers: vec!["1.1.1.1".into(), "2606:4700:4700::1111".into()],
            search: Some("casa.lan".into()),
            automatic: vec![],
        };
        let conf = dns_conf(&dns);
        assert!(conf.ends_with("DNS=1.1.1.1 2606:4700:4700::1111\nDomains=casa.lan ~.\n"));
        assert_eq!(parse_dns_conf(&conf), dns);
        dns.search = None;
        assert_eq!(parse_dns_conf(&dns_conf(&dns)), dns);
        assert_eq!(parse_dns_conf(""), HostDns::default());
    }

    #[test]
    fn link_servers_without_the_global_ones() {
        let out = "Global: 9.9.9.9\nLink 2 (eth0):\nLink 3 (br0): 192.168.1.1 fe80::1%3\n\
                   Link 4 (br1): 192.168.1.1\n";
        assert_eq!(parse_link_dns(out), ["192.168.1.1", "fe80::1%3"]);
    }
}
