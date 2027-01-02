//! Actualizaciones de Debian del equipo, con apt en su propia unidad: sobrevive a un reinicio de Nidal.

use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use anyhow::{Context, bail};
use nidal_common::{HostUpdates, PackageUpdate, Proxy, UpdateAction, UpdateState};
use tokio::io::AsyncWriteExt;

use crate::backup::Temp;
use crate::services::{loaded, run};
use crate::storage::ignore_missing;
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

/// Ajustes de apt con el proxy de Nidal. Los de `/etc/apt` mandan sobre ellos.
const APT_PROXY: &str = "apt-proxy.conf";

/// Deja el proxy donde lo leen los apt que lanza Nidal, solo para root: en su unidad lo vería cualquiera.
pub async fn set_proxy(data_dir: &Path, proxy: Option<&Proxy>) -> anyhow::Result<()> {
    let path = data_dir.join(APT_PROXY);
    let Some(proxy) = proxy else {
        return Ok(ignore_missing(tokio::fs::remove_file(&path).await)?);
    };
    let url = proxy.url()?;
    let conf = format!("Acquire::http::Proxy \"{url}\";\nAcquire::https::Proxy \"{url}\";\n");
    if tokio::fs::read_to_string(&path).await.ok().as_ref() == Some(&conf) {
        return Ok(());
    }
    let tmp = Temp::new(data_dir, APT_PROXY);
    let mut new = tokio::fs::OpenOptions::new();
    let mut f = new
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp.0)
        .await?;
    f.write_all(conf.as_bytes()).await?;
    f.sync_all().await?;
    Ok(tokio::fs::rename(&tmp.0, &path).await?)
}

/// Lo que hay que pasar a `systemd-run` para que apt use el proxy, si lo hay.
pub fn apt_env(data_dir: &Path) -> Option<String> {
    let path = data_dir.join(APT_PROXY);
    path.exists()
        .then(|| format!("--setenv=APT_CONFIG={}", path.display()))
}

/// ¿Hay un apt de Nidal en marcha, el de Debian o el del propio Nidal?
pub async fn busy() -> anyhow::Result<bool> {
    let units = loaded(&[SERVICE, upgrade::SERVICE]).await?;
    Ok(units.iter().any(|(_, state)| is_running(state)))
}

/// En caracteres: algunos traen la historia entera del paquete.
const MAX_CHANGELOG: usize = 100_000;

/// Lo que hay en un changelog de Debian por encima de la versión instalada. Las entradas empiezan por
/// `paquete (versión) …`; una recompilación (`+b1`) no tiene la suya.
fn news(text: &str, installed: Option<&str>) -> String {
    let installed = installed.map(|v| match v.rsplit_once("+b") {
        Some((v, n)) if n.bytes().all(|b| b.is_ascii_digit()) => v,
        _ => v,
    });
    let version = |line: &str| {
        let (_, rest) = line.split_once(" (").filter(|_| !line.starts_with(' '))?;
        Some(rest.split_once(')')?.0.to_owned())
    };
    // Delante, apt cuenta lo que descarga.
    let entries = text.lines().skip_while(|l| version(l).is_none());
    let old = |line: &&str| version(line).is_some_and(|v| Some(&*v) == installed);
    let new: Vec<&str> = entries.take_while(|l| !old(l)).collect();
    new.join("\n").trim().chars().take(MAX_CHANGELOG).collect()
}

/// ¿Dice apt que Debian no tiene esos cambios? Sin red también empieza por «Changelog unavailable»: entre
/// paréntesis va el motivo.
fn unpublished(stderr: &str) -> bool {
    let reason = stderr.split_once("Changelog unavailable for ");
    reason.is_some_and(|(_, r)| r.contains(" (404 "))
}

/// Los cambios de un paquete desde la versión instalada, de la web de Debian. `ChangesUnpublished` si aún
/// no están en ella.
pub async fn changelog(data_dir: &Path, package: &str) -> anyhow::Result<String> {
    let ok = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+.-:".contains(&b);
    let start = package.bytes().next();
    if !start.is_some_and(|b| b.is_ascii_alphanumeric())
        || package.len() > 128
        || !package.bytes().all(ok)
    {
        bail!("nombre de paquete no válido");
    }
    let mut apt = tokio::process::Command::new("apt-get");
    apt.args(["-q", "changelog", package]);
    if let Some(conf) = Some(data_dir.join(APT_PROXY)).filter(|p| p.exists()) {
        apt.env("APT_CONFIG", conf);
    }
    apt.env("LC_ALL", "C").kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(45), apt.output())
        .await
        .context("el servidor de Debian tarda demasiado")??;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if unpublished(&stderr) {
            return Err(nidal_common::ChangesUnpublished.into());
        }
        bail!("no se pudieron descargar los cambios: {}", stderr.trim());
    }
    // Sin instalar, todos son nuevos.
    let installed = run("dpkg-query", &["-W", "-f", "${Version}", package])
        .await
        .ok();
    Ok(news(
        &String::from_utf8_lossy(&out.stdout),
        installed.as_deref(),
    ))
}

/// Vuelve en cuanto apt arranca; cómo va, en `list` y en el registro.
pub async fn start(data_dir: &Path, action: UpdateAction) -> anyhow::Result<()> {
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
    ];
    let proxy = apt_env(data_dir);
    args.extend(proxy.as_deref());
    args.extend(["--", "apt-get", "-y", "-q"]);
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
    fn the_changelog_stops_at_the_installed_version() {
        let text = "Get:1 https://x.org x 3-1 Changelog [2 kB]\nx (3-1) trixie; urgency=low\n\n  * Nuevo (2-1)\n\n -- Ana\n\nx (2-1) trixie; urgency=low\n\n  * Viejo\n";
        assert!(news(text, Some("2-1+b1")).starts_with("x (3-1)"));
        assert!(news(text, Some("2-1+b1")).ends_with("* Nuevo (2-1)\n\n -- Ana"));
        assert!(news(text, None).contains("Viejo"));
        assert_eq!(news(text, Some("3-1")), "");
    }

    /// Salidas reales de apt 3.0.4, en Debian 13.
    #[test]
    fn changes_not_published_yet_are_not_a_failure() {
        assert!(unpublished(
            "E: Failed to fetch https://metadata.ftp-master.debian.org/changelogs/main/l/linux-signed-amd64/linux-signed-amd64_6.12.124%2b1_changelog  Changelog unavailable for linux-signed-amd64=6.12.124+1 (404  Not Found [IP: 151.101.2.132 443])"
        ));
        for reason in [
            "Temporary failure resolving 'metadata.ftp-master.debian.org'",
            "Unable to connect to 127.0.0.1:9:",
        ] {
            assert!(!unpublished(&format!(
                "E: Failed to fetch https://metadata.ftp-master.debian.org/changelogs/main/b/bash/bash_5.2.37-2_changelog  Changelog unavailable for bash=5.2.37-2 ({reason})"
            )));
        }
    }

    #[tokio::test]
    async fn only_a_package_name_reaches_apt() {
        for bad in ["", "-oX=1", "a b", "../x", "Mal"] {
            let e = changelog(Path::new("/"), bad).await.unwrap_err();
            assert!(e.to_string().contains("no válido"), "{bad:?}");
        }
    }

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

    #[tokio::test]
    async fn only_root_reads_the_proxy_of_apt() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(apt_env(tmp.path()), None);
        let proxy = Proxy {
            address: "http://proxy.lan:3128".into(),
            username: "ana".into(),
            password: "a\"b;@ñ".into(),
        };
        set_proxy(tmp.path(), Some(&proxy)).await.unwrap();
        let path = tmp.path().join(APT_PROXY);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let conf = std::fs::read_to_string(&path).unwrap();
        let url = "http://ana:a%22b%3B%40%C3%B1@proxy.lan:3128/";
        assert!(conf.contains(&format!("https::Proxy \"{url}\";")), "{conf}");
        let env = apt_env(tmp.path()).unwrap();
        assert!(env.ends_with(APT_PROXY) && !env.contains("ana"), "{env}");
        set_proxy(tmp.path(), None).await.unwrap();
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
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
