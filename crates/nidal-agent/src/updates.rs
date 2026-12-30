//! Actualizaciones de Debian del equipo, con apt en su propia unidad: sobrevive a un reinicio de Nidal.

use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use anyhow::bail;
use nidal_common::{HostUpdates, PackageUpdate, UpdateAction, UpdateState};

use crate::services::{loaded, run};
use crate::upgrade;

const UNIT: &str = "nidal-apt";
const SERVICE: &str = "nidal-apt.service";
/// Puede traer paquetes nuevos (cada kernel lo es), pero nunca quita ninguno.
const UPGRADE: [&str; 2] = ["upgrade", "--with-new-pkgs"];

/// `Inst nombre [actual] (nueva Origen:13/stable, Otro:13/stable [amd64]) [...]`
fn parse_inst(line: &str) -> Option<PackageUpdate> {
    let (head, tail) = line.strip_prefix("Inst ")?.split_once('(')?;
    let mut head = head.split_whitespace();
    let name = head.next()?.to_owned();
    let current = head.next().map(|v| v.trim_matches(['[', ']']).to_owned());
    let (new, origin) = tail.split_once(" [")?.0.split_once(' ')?;
    Some(PackageUpdate {
        security: origin.contains("ecurity"),
        summary: String::new(),
        name,
        current,
        new: new.to_owned(),
    })
}

/// Cuándo se miró por última vez: apt deja ahí lo que descarga.
fn checked_at() -> Option<i64> {
    let at = |p: &str| {
        let changed = std::fs::metadata(p).ok()?.modified().ok()?;
        Some(changed.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
    };
    at("/var/lib/apt/lists").max(at("/var/lib/apt/lists/partial"))
}

/// Ni parada ni fallida: también arrancando, parándose o recargando.
fn is_running(state: &str) -> bool {
    !matches!(state, "inactive" | "failed")
}

/// Una transitoria que acabó bien desaparece: sin unidad no hay nada en marcha.
fn state(units: &[(String, String)]) -> UpdateState {
    match units.first().map(|(_, state)| state.as_str()) {
        Some("failed") => UpdateState::Failed,
        Some(s) if is_running(s) => UpdateState::Running,
        _ => UpdateState::Idle,
    }
}

pub async fn list() -> anyhow::Result<HostUpdates> {
    let dry_run = ["-s", "-o", "Debug::NoLocking=true"];
    let out = run("apt-get", &[&dry_run[..], &UPGRADE].concat()).await?;
    let mut packages: Vec<_> = out.lines().filter_map(parse_inst).collect();
    let format = "${Package}\t${binary:Summary}\n";
    let known = run("dpkg-query", &["-W", "-f", format]).await?;
    let known: HashMap<_, _> = known.lines().filter_map(|l| l.split_once('\t')).collect();
    for p in &mut packages {
        p.summary = known.get(&*p.name).copied().unwrap_or_default().to_owned();
    }
    packages.sort_by(|a, b| (!a.security, &a.name).cmp(&(!b.security, &b.name)));
    let unit = loaded(&[SERVICE]).await?;
    Ok(HostUpdates {
        packages,
        checked_at: checked_at(),
        reboot_required: Path::new("/run/reboot-required").exists(),
        state: state(&unit),
    })
}

/// ¿Hay un apt de Nidal en marcha, el de Debian o el del propio Nidal?
pub async fn busy() -> anyhow::Result<bool> {
    let units = loaded(&[SERVICE, upgrade::SERVICE]).await?;
    Ok(units.iter().any(|(_, state)| is_running(state)))
}

/// Vuelve en cuanto apt arranca; cómo va, en `list` y en el registro.
pub async fn start(action: UpdateAction) -> anyhow::Result<()> {
    if busy().await? {
        bail!("ya hay una actualización en curso");
    }
    // Un fallo anterior dejaría ocupado el nombre de la unidad; sin él, esto falla y no importa.
    let _ = run("systemctl", &["reset-failed", UNIT]).await;
    let unit = format!("--unit={UNIT}");
    let mut args = vec![
        unit.as_str(),
        "--quiet",
        "--description=Actualizaciones de Debian",
        "--setenv=DEBIAN_FRONTEND=noninteractive",
        "--",
        "apt-get",
        "-y",
        "-q",
    ];
    args.extend(upgrade::APT_OPTIONS);
    match action {
        // Sin esto, un repositorio que no responde solo sería un aviso.
        UpdateAction::Refresh => args.extend(["-o", "APT::Update::Error-Mode=any", "update"]),
        UpdateAction::Install => args.extend(UPGRADE),
    }
    run("systemd-run", &args).await?;
    tracing::info!("actualizaciones de Debian ({action:?}) en la unidad {UNIT}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_that_is_gone_is_not_running() {
        let with = |s: &str| state(&[(SERVICE.to_owned(), s.to_owned())]);
        assert_eq!(state(&[]), UpdateState::Idle);
        assert_eq!(with("inactive"), UpdateState::Idle);
        assert_eq!(with("failed"), UpdateState::Failed);
        for s in ["active", "activating", "deactivating"] {
            assert_eq!(with(s), UpdateState::Running, "{s}");
        }
    }

    #[test]
    fn reads_what_apt_would_install() {
        let line = "Inst libssl3t64 [3.5.1-1] (3.5.1-1+deb13u1 Debian:13.2/stable, \
                    Debian-Security:13/stable-security [amd64]) [openssl:amd64 ]";
        let p = parse_inst(line).unwrap();
        assert_eq!(
            (p.name.as_str(), p.current.as_deref()),
            ("libssl3t64", Some("3.5.1-1"))
        );
        assert_eq!((p.new.as_str(), p.security), ("3.5.1-1+deb13u1", true));
        let p =
            parse_inst("Inst linux-image-6.12.60 (6.12.60-1 Debian:13.2/stable [amd64])").unwrap();
        assert_eq!((p.current, p.security), (None, false));
        assert!(parse_inst("Conf libudev1 (255.4 Ubuntu:24.04/noble [amd64])").is_none());
    }
}
