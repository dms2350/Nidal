//! Quién puede entrar en el propio equipo: la web, el SSH y las migraciones entre nodos (docs/fase64-plan.md, D10 a D13).
//!
//! Tabla `inet nidal_access`: solo mira esos puertos y acaba en `accept`, así que no abre nada que cierre otro
//! cortafuegos ni toca el tráfico de las VMs.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, bail};
use nidal_common::{HostFirewall, LogEntry, MIGRATION_PORTS, Trial, TrialKind, parse_net};
use serde::{Deserialize, Serialize};

use crate::guard::{self, FileChange};
use crate::net::nft_apply;
use crate::services::{parse_entry, run};
use crate::storage::ignore_missing;

const TABLE: &str = "nidal_access";
const LOG: &str = "nidal-acceso";
const MAX_LIST: usize = 100;

/// Donde escucha este Nidal; lo pone el servidor al arrancar.
pub static WEB_PORT: OnceLock<u16> = OnceLock::new();

/// Lo guardado: los puertos son los que había al guardarlo.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(flatten)]
    config: HostFirewall,
    web_port: u16,
    ssh_ports: Vec<u16>,
}

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("host-firewall.json")
}

async fn read_file(data_dir: &Path) -> anyhow::Result<Option<String>> {
    match tokio::fs::read_to_string(path(data_dir)).await {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        r => Ok(Some(r?)),
    }
}

fn script(s: &Saved) -> anyhow::Result<String> {
    let mut out = format!("table inet {TABLE} {{}}\ndelete table inet {TABLE}\n");
    if !s.config.enabled {
        return Ok(out);
    }
    let ssh: Vec<_> = s.ssh_ports.iter().map(u16::to_string).collect();
    let migration = format!("{}-{}", MIGRATION_PORTS.start(), MIGRATION_PORTS.end());
    let parts = [
        ("web", s.web_port.to_string(), &s.config.web),
        ("ssh", ssh.join(", "), &s.config.ssh),
        ("nodos", migration, &s.config.nodes),
    ];
    let (mut jumps, mut chains) = (String::new(), String::new());
    for (name, ports, list) in parts {
        if list.is_empty() || ports.is_empty() {
            continue;
        }
        let _ = writeln!(jumps, "    tcp dport {{ {ports} }} jump {name}");
        let _ = writeln!(chains, "  chain {name} {{");
        for net in list {
            // Lo que llega a nft sale de números, no del texto.
            let (ip, len) =
                parse_net(net).with_context(|| format!("{net} no es una dirección ni una red"))?;
            let family = if ip.is_ipv4() { "ip" } else { "ip6" };
            let _ = writeln!(chains, "    {family} saddr {ip}/{len} return");
        }
        if s.config.log {
            let _ = writeln!(
                chains,
                "    limit rate 20/minute log prefix \"{LOG} {name}: \""
            );
        }
        chains.push_str("    drop\n  }\n");
    }
    // Sin dejar pasar lo ya abierto: quien queda fuera lo nota al momento, y no confirma por una conexión vieja.
    let _ = write!(
        out,
        "table inet {TABLE} {{\n  chain input {{\n    type filter hook input priority filter - 5; policy accept;\n    iif lo accept\n{jumps}  }}\n{chains}}}\n"
    );
    Ok(out)
}

/// Pone lo guardado.
pub async fn load(data_dir: &Path) -> anyhow::Result<()> {
    let saved = match read_file(data_dir).await? {
        Some(json) => serde_json::from_str(&json)?,
        // Sin haberlo usado nunca, ni se llama a nft.
        None => return drop_table().await,
    };
    Ok(nft_apply(&script(&saved)?).await?)
}

async fn drop_table() -> anyhow::Result<()> {
    if run("nft", &["list", "table", "inet", TABLE]).await.is_ok() {
        run("nft", &["delete", "table", "inet", TABLE]).await?;
    }
    Ok(())
}

pub async fn turn_off(data_dir: &Path) -> anyhow::Result<()> {
    ignore_missing(tokio::fs::remove_file(path(data_dir)).await)?;
    drop_table().await
}

pub async fn read(data_dir: &Path) -> anyhow::Result<HostFirewall> {
    let json = read_file(data_dir).await?;
    let saved: Option<Saved> = json.as_deref().map(serde_json::from_str).transpose()?;
    Ok(saved.map(|s| s.config).unwrap_or_default())
}

/// Los puertos en los que escucha el servidor SSH; el 22 si no se sabe.
async fn ssh_ports() -> Vec<u16> {
    let out = run("sshd", &["-T"]).await.unwrap_or_default();
    let port = |l: &str| l.strip_prefix("port ")?.trim().parse().ok();
    let ports: Vec<u16> = out.lines().filter_map(port).collect();
    if ports.is_empty() { vec![22] } else { ports }
}

pub async fn apply(data_dir: &Path, new: &HostFirewall) -> anyhow::Result<Trial> {
    for list in [&new.web, &new.ssh, &new.nodes] {
        if list.len() > MAX_LIST {
            bail!("{MAX_LIST} direcciones como mucho en cada lista");
        }
    }
    let saved = Saved {
        config: new.clone(),
        web_port: *WEB_PORT.get().unwrap_or(&8443),
        ssh_ports: ssh_ports().await,
    };
    // Que nft lo entienda se sabe antes de tocar nada.
    let script = script(&saved)?;
    let check = nft_check(&script).await;
    check.context("nft no acepta estas reglas")?;
    let change = FileChange {
        path: path(data_dir),
        old: read_file(data_dir).await?,
        new: Some(serde_json::to_string(&saved)?),
    };
    guard::start(data_dir, TrialKind::Firewall, vec![change]).await
}

async fn nft_check(script: &str) -> anyhow::Result<()> {
    let file = crate::backup::Temp::new(&std::env::temp_dir(), "nft");
    tokio::fs::write(&file.0, script).await?;
    run("nft", &["-c", "-f", &file.0.to_string_lossy()]).await?;
    Ok(())
}

/// Las últimas conexiones rechazadas.
pub async fn log() -> anyhow::Result<Vec<LogEntry>> {
    let args = ["-k", "--no-pager", "-o", "json", "-n", "200", "-g", LOG];
    // Sin ninguna, journalctl acaba con error.
    let out = run("journalctl", &args).await.unwrap_or_default();
    Ok(out.lines().filter_map(parse_entry).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(enabled: bool, log: bool) -> Saved {
        Saved {
            config: HostFirewall {
                enabled,
                web: vec!["192.168.1.0/24".into(), "fd00::/8".into()],
                ssh: vec!["192.168.1.9".into()],
                nodes: vec![],
                log,
            },
            web_port: 8443,
            ssh_ports: vec![22, 2222],
        }
    }

    #[test]
    fn only_the_listed_ports_are_filtered() {
        let s = script(&saved(true, true)).unwrap();
        for line in [
            "tcp dport { 8443 } jump web",
            "tcp dport { 22, 2222 } jump ssh",
            "ip saddr 192.168.1.0/24 return",
            "ip6 saddr fd00::/8 return",
            "ip saddr 192.168.1.9/32 return",
            "policy accept;",
            "log prefix \"nidal-acceso web: \"",
        ] {
            assert!(s.contains(line), "{line}\n{s}");
        }
        // Una lista vacía es «cualquiera».
        assert!(!s.contains("nodos") && !s.contains("49152"), "{s}");
        assert!(!script(&saved(true, false)).unwrap().contains("log"));
        assert_eq!(
            script(&saved(false, true)).unwrap().lines().count(),
            2,
            "apagado, ninguna regla"
        );
        let mut bad = saved(true, false);
        bad.config.web = vec!["1.1.1.1; flush ruleset".into()];
        assert!(script(&bad).is_err());
    }
}
