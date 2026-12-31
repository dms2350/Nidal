//! Servicios de Nidal en el nodo (systemd) y el registro del equipo (journald).

use std::time::Duration;

use anyhow::{Context, bail};
use nidal_common::{ADMIN_PASSWORD_LOG, LogEntry, LogQuery, PowerAction, Service};
use serde_json::Value;
use tokio::process::Command;

use crate::updates;

const SERVER: &str = "nidal-server.service";
/// Las que instala el paquete.
const INSTALLED: [&str; 2] = [SERVER, "nidal-guests.service"];
/// Las que crea Nidal cuando hacen falta. Las de las VMs no salen: tienen su ficha.
const TRANSIENT: [&str; 4] = [
    "nidal-upgrade.service",
    "nidal-apt.service",
    "nidal-dhcp.service",
    "nidal-dhcp-*.service",
];
/// Los del sistema de los que depende Nidal: si se pueden reiniciar y si se pueden parar. Ni el SSH, ni la red, ni la
/// base de systemd: dejarían fuera al usuario. Los que no están en el equipo no salen.
const SYSTEM: [(&str, bool, bool); 13] = [
    ("ssh.service", false, false),
    ("networking.service", false, false),
    ("systemd-networkd.service", false, false),
    ("NetworkManager.service", false, false),
    ("systemd-resolved.service", true, false),
    ("systemd-timesyncd.service", true, true),
    ("chrony.service", true, true),
    ("cron.service", true, true),
    ("smartmontools.service", true, true),
    ("rpcbind.service", true, true),
    ("systemd-journald.service", false, false),
    ("systemd-udevd.service", false, false),
    ("dbus.service", false, false),
];
const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_LINES: &str = "500";
/// En caracteres: una línea enorme no puede llenar la respuesta.
const MAX_MESSAGE: usize = 4000;

pub(crate) async fn run(program: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(TIMEOUT, out)
        .await
        .with_context(|| format!("{program} no responde"))?
        .with_context(|| format!("no se pudo ejecutar {program}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("{program} falló: {}", stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Bloques `Clave=valor` separados por una línea en blanco, uno por unidad.
fn parse_show(out: &str) -> Vec<Service> {
    let unit = |block: &str| {
        let get = |key: &str| {
            let mut lines = block.lines().filter_map(|l| l.split_once('='));
            lines.find(|(k, _)| *k == key).map(|(_, v)| v.to_owned())
        };
        let name = get("Id")?;
        let state = get("ActiveState")?;
        let system = SYSTEM.iter().find(|s| s.0 == name);
        // Una red que no es la que usa el equipo solo haría dudar.
        let unused = state == "inactive" && system.is_some_and(|s| !s.1);
        (get("LoadState")? == "loaded" && !unused).then_some(Service {
            restartable: name == SERVER
                || name.starts_with("nidal-dhcp")
                || system.is_some_and(|s| s.1),
            stoppable: system.is_some_and(|s| s.2),
            system: system.is_some(),
            description: get("Description").unwrap_or_default(),
            state,
            since: get("StateChangeTimestamp").and_then(|t| t.strip_prefix('@')?.parse().ok()),
            name,
        })
    };
    out.split("\n\n").filter_map(unit).collect()
}

/// `UNIDAD CARGA ACTIVA ...` de `list-units`: nombre y estado de cada una.
fn parse_units(out: &str) -> Vec<(String, String)> {
    let unit = |line: &str| {
        let mut words = line.split_whitespace();
        Some((words.next()?.to_owned(), words.nth(1)?.to_owned()))
    };
    out.lines().filter_map(unit).collect()
}

/// Nombre y estado (`active`, `failed`...) de las unidades que existen ahora entre `names`, que admite comodines.
/// Preguntar con `show` por una transitoria que ya acabó hace que systemd busque su fichero, y si se recargó mientras
/// existía, cada vez apunta un error en el registro.
pub async fn loaded(names: &[&str]) -> anyhow::Result<Vec<(String, String)>> {
    let args = ["list-units", "--all", "--plain", "--no-legend", "--full"];
    Ok(parse_units(
        &run("systemctl", &[&args, names].concat()).await?,
    ))
}

/// Las que se pueden reiniciar lo hacen sin tocar ninguna VM.
pub async fn list() -> anyhow::Result<Vec<Service>> {
    let props = "Id,Description,LoadState,ActiveState,StateChangeTimestamp";
    let now = loaded(&TRANSIENT).await?;
    let mut args = vec!["show", "--timestamp=unix", "-p", props];
    args.extend(INSTALLED);
    args.extend(now.iter().map(|(name, _)| name.as_str()));
    args.extend(SYSTEM.map(|s| s.0));
    Ok(parse_show(&run("systemctl", &args).await?))
}

/// Reinicia uno de los de `list`; las VMs siguen encendidas.
pub async fn restart(name: &str) -> anyhow::Result<()> {
    if !list()
        .await?
        .iter()
        .any(|s| s.name == name && s.restartable)
    {
        bail!("{name} no es un servicio que se pueda reiniciar");
    }
    tracing::info!("reinicio de {name} pedido desde la API");
    if name != SERVER {
        run("systemctl", &["restart", name]).await?;
        return Ok(());
    }
    systemctl_later(vec!["restart", SERVER]);
    Ok(())
}

/// Enciende o para uno de los de `list` que se pueden parar.
pub async fn set(name: &str, on: bool) -> anyhow::Result<()> {
    let known = list().await?;
    if !known.iter().any(|s| s.name == name && s.stoppable) {
        bail!("{name} no es un servicio que se pueda parar");
    }
    let verb = if on { "start" } else { "stop" };
    tracing::info!("systemctl {verb} {name} pedido desde la API");
    run("systemctl", &[verb, name]).await?;
    Ok(())
}

/// Se niega con un apt a medias: cortarlo puede dejar el equipo sin arrancar.
pub async fn power(action: PowerAction) -> anyhow::Result<()> {
    if updates::busy().await? {
        bail!("se están instalando actualizaciones en este equipo: espera a que acaben");
    }
    let verb = match action {
        PowerAction::Reboot => "reboot",
        PowerAction::Shutdown => "poweroff",
    };
    tracing::warn!("{verb} del equipo pedido desde la API");
    systemctl_later(vec![verb]);
    Ok(())
}

/// Para órdenes que acaban con este mismo proceso: antes tiene que salir la respuesta.
fn systemctl_later(args: Vec<&'static str>) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let mut systemctl = Command::new("systemctl");
        // Sin código de salida lo cortó systemd al parar este servicio: es que ha funcionado.
        match systemctl.arg("--no-block").args(&args).status().await {
            Ok(s) if s.success() || s.code().is_none() => {}
            r => tracing::error!("systemctl {} falló: {r:?}", args.join(" ")),
        }
    });
}

/// Quita los colores de terminal (`ESC [ … m`) que Nidal dejaba en el registro hasta la v0.49.1.
fn plain(text: &str) -> String {
    let mut parts = text.split("\x1b[");
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |out, p| {
        out + p.split_once('m').map_or(p, |(_, rest)| rest)
    })
}

pub(crate) fn parse_entry(line: &str) -> Option<LogEntry> {
    let v: Value = serde_json::from_str(line).ok()?;
    let text = |key: &str| v[key].as_str().map(str::to_owned);
    // Con bytes de control, journald da el mensaje como una lista de números.
    let message = match &v["MESSAGE"] {
        Value::Array(bytes) => {
            let bytes: Vec<u8> = bytes
                .iter()
                .filter_map(|b| b.as_u64()?.try_into().ok())
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        m => m.as_str()?.to_owned(),
    };
    let mut message: String = plain(&message).chars().take(MAX_MESSAGE).collect();
    if let Some(at) = message.find(ADMIN_PASSWORD_LOG) {
        message.truncate(at + ADMIN_PASSWORD_LOG.len());
    }
    let unit = text("_SYSTEMD_UNIT").filter(|u| u.starts_with("nidal-"));
    Some(LogEntry {
        at: text("__REALTIME_TIMESTAMP")?.parse::<i64>().ok()? / 1_000_000,
        priority: text("PRIORITY").and_then(|p| p.parse().ok()).unwrap_or(6),
        source: unit
            .map(|u| u.trim_end_matches(".service").to_owned())
            .or_else(|| text("SYSLOG_IDENTIFIER"))
            .unwrap_or_default(),
        message,
    })
}

fn log_args(q: &LogQuery) -> anyhow::Result<Vec<String>> {
    let mut args: Vec<String> = ["--no-pager", "--all", "-o", "json", "-n", MAX_LINES]
        .map(str::to_owned)
        .to_vec();
    if let Some(unit) = &q.unit {
        let ok = |b: u8| b.is_ascii_alphanumeric() || b"@._:-*".contains(&b);
        if unit.is_empty() || unit.len() > 128 || !unit.bytes().all(ok) {
            bail!("nombre de servicio no válido");
        }
        args.push(format!("--unit={unit}"));
    }
    if q.warnings {
        args.push("--priority=warning".into());
    }
    args.extend(q.since.map(|t| format!("--since=@{}", t.max(0))));
    args.extend(q.until.map(|t| format!("--until=@{}", t.max(0))));
    Ok(args)
}

/// Las últimas líneas que cumplen el filtro, de la más antigua a la más reciente.
pub async fn log(q: &LogQuery) -> anyhow::Result<Vec<LogEntry>> {
    let args = log_args(q)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run("journalctl", &args).await?;
    Ok(out.lines().filter_map(parse_entry).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_which_units_exist() {
        let out = "nidal-apt.service loaded failed failed Actualizaciones de Debian\n\
                   nidal-dhcp-nidalbr0.service loaded active running DHCP\n";
        let units = parse_units(out);
        assert_eq!(units[0], ("nidal-apt.service".into(), "failed".into()));
        assert_eq!(units[1].1, "active");
        assert!(parse_units("").is_empty());
    }

    #[test]
    fn reads_the_units_and_which_can_be_restarted() {
        let out = "Id=nidal-server.service\nDescription=Nidal = todo\nLoadState=loaded\n\
                   ActiveState=active\nStateChangeTimestamp=@1797922251\n\n\
                   Id=nidal-guests.service\nDescription=Apagado\nLoadState=loaded\n\
                   ActiveState=inactive\nStateChangeTimestamp=\n\n\
                   Id=nidal-upgrade.service\nLoadState=not-found\nActiveState=inactive\n";
        let units = parse_show(out);
        assert_eq!(units.len(), 2, "la que no existe no sale");
        assert_eq!(units[0].description, "Nidal = todo");
        assert_eq!(units[0].since, Some(1797922251));
        assert!(units[0].restartable && !units[1].restartable);
        assert_eq!(units[1].since, None);
    }

    #[test]
    fn system_services_that_keep_the_user_in_cannot_be_stopped() {
        let unit = |name: &str, state: &str| {
            format!(
                "Id={name}\nDescription=x\nLoadState=loaded\nActiveState={state}\nStateChangeTimestamp=\n"
            )
        };
        let out = [
            unit("ssh.service", "active"),
            unit("cron.service", "inactive"),
            unit("networking.service", "inactive"),
            unit("systemd-resolved.service", "active"),
        ]
        .join("\n");
        let got: Vec<_> = parse_show(&out)
            .into_iter()
            .map(|s| (s.name, s.restartable, s.stoppable, s.system))
            .collect();
        let is = |n: &str, r, s| (n.to_owned(), r, s, true);
        assert_eq!(
            got,
            [
                is("ssh.service", false, false),
                is("cron.service", true, true),
                is("systemd-resolved.service", true, false)
            ],
            "la red que no se usa no sale"
        );
        for (name, _, stop) in SYSTEM {
            let vital = ["ssh", "network", "Network", "dbus", "udev", "journal"];
            assert!(!(stop && vital.iter().any(|v| name.contains(v))), "{name}");
        }
    }

    #[test]
    fn reads_journal_lines_without_colours_or_the_admin_password() {
        let line = |message: Value, unit: &str| {
            json!({ "__REALTIME_TIMESTAMP": "1798149222704911", "PRIORITY": "4", "MESSAGE": message,
                "_SYSTEMD_UNIT": unit, "SYSLOG_IDENTIFIER": "programa" })
            .to_string()
        };
        let old = "\x1b[33m WARN\x1b[0m ñu".as_bytes();
        let e = parse_entry(&line(json!(old), "nidal-server.service")).unwrap();
        assert_eq!((e.at, e.priority), (1798149222, 4));
        assert_eq!(
            (e.source.as_str(), e.message.as_str()),
            ("nidal-server", " WARN ñu")
        );

        let secret = json!(format!(
            "{ADMIN_PASSWORD_LOG} (se muestra una sola vez): 0a1b2c"
        ));
        let e = parse_entry(&line(secret, "init.scope")).unwrap();
        assert_eq!(
            (e.source.as_str(), e.message.as_str()),
            ("programa", ADMIN_PASSWORD_LOG)
        );
        assert!(parse_entry("-- No entries --").is_none());
    }

    #[test]
    fn only_a_unit_name_reaches_journalctl() {
        let q = |unit: &str| LogQuery {
            unit: Some(unit.into()),
            since: Some(5),
            ..Default::default()
        };
        let args = log_args(&q("nidal-*")).unwrap();
        assert!(args.ends_with(&["--unit=nidal-*".into(), "--since=@5".into()]));
        for bad in ["", "a b", "a\n", "../x", &"a".repeat(129)] {
            assert!(log_args(&q(bad)).is_err(), "{bad:?}");
        }
    }
}
