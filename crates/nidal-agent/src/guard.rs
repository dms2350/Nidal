//! Cambios de red y de cortafuegos a prueba (docs/fase64-plan.md): se aplican, y si nadie los confirma a tiempo se
//! deshacen solos, aunque Nidal se caiga o el equipo se reinicie.
//!
//! Todo está en `<datos>/guard/`. `pending.json` es un cambio a prueba. Confirmarlo es llamarlo `last.json`; deshacerlo
//! empieza por llamarlo `undoing.json`: solo una de las dos puede ganar.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use nidal_common::{Trial, TrialKind, TrialStatus};
use serde::{Deserialize, Serialize};

use crate::services::{loaded, run};
use crate::{hostfw, hostnet};

const UNIT: &str = "nidal-guard";
/// Segundos para confirmar.
pub const SECONDS: u64 = 60;
const PENDING: &str = "pending.json";
/// Está cuando el cambio ya se ha puesto: antes no se puede confirmar.
const APPLIED: &str = "applied";
const UNDOING: &str = "undoing.json";
const LAST: &str = "last.json";
/// El último que se deshizo solo, para decirlo en la web.
const UNDONE: &str = "undone.json";

/// Un fichero antes y después; `None`, no existe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: PathBuf,
    pub old: Option<String>,
    pub new: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Change {
    kind: TrialKind,
    files: Vec<FileChange>,
    /// La da quien confirma sin sesión.
    token: String,
    boot: String,
    /// Segundos desde el arranque a los que se deshace: la hora del equipo puede cambiar mientras tanto.
    until: u64,
    /// Por qué se deshizo.
    #[serde(default)]
    why: Option<String>,
}

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("guard")
}

fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default()
}

fn uptime() -> anyhow::Result<u64> {
    let text = std::fs::read_to_string("/proc/uptime")?;
    let secs = text.split('.').next().and_then(|s| s.parse().ok());
    secs.context("/proc/uptime")
}

fn read(data_dir: &Path, name: &str) -> anyhow::Result<Option<Change>> {
    match std::fs::read(dir(data_dir).join(name)) {
        Ok(json) => Ok(Some(serde_json::from_slice(&json)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Entero o nada, y en el disco: un corte de luz no puede dejarlo a medias.
fn put(path: &Path, text: &str, mode: u32) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let parent = path.parent().context("sin carpeta")?;
    std::fs::create_dir_all(parent)?;
    let name = path.file_name().context("sin nombre")?.to_string_lossy();
    // Con un punto delante y sin extensión conocida, systemd-networkd no lo lee.
    let tmp = parent.join(format!(".{name}.nidal-tmp"));
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    let mut f = options.write(true).create_new(true).mode(mode).open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)?;
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

fn save(data_dir: &Path, name: &str, c: &Change) -> anyhow::Result<()> {
    put(&dir(data_dir).join(name), &serde_json::to_string(c)?, 0o600)
}

/// `false` si `from` ya no está: otro se adelantó.
fn rename(data_dir: &Path, from: &str, to: &str) -> anyhow::Result<bool> {
    let d = dir(data_dir);
    match std::fs::rename(d.join(from), d.join(to)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        r => {
            r?;
            std::fs::File::open(&d)?.sync_all()?;
            Ok(true)
        }
    }
}

/// Deja los ficheros como eran (`back`) o como se pide.
fn write_files(c: &Change, back: bool) -> anyhow::Result<()> {
    for f in &c.files {
        let text = if back { &f.old } else { &f.new };
        match text {
            Some(text) => put(
                &f.path,
                text,
                if f.path.starts_with("/etc") {
                    0o644
                } else {
                    0o600
                },
            )?,
            None => match std::fs::remove_file(&f.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
        }
    }
    Ok(())
}

/// Hace que el equipo use lo que dicen los ficheros.
async fn load(data_dir: &Path, c: &Change, back: bool) -> anyhow::Result<()> {
    match c.kind {
        TrialKind::Network => {
            let side = |f: &FileChange| {
                if back {
                    (f.new.clone(), f.old.clone())
                } else {
                    (f.old.clone(), f.new.clone())
                }
            };
            let sides: Vec<_> = c.files.iter().map(side).collect();
            hostnet::reload(&sides).await
        }
        TrialKind::Firewall => hostfw::load(data_dir).await,
    }
}

/// En las compilaciones de desarrollo se puede acortar, para probarlo.
fn seconds() -> u64 {
    let short = std::env::var("NIDAL_TRIAL_SECONDS").ok();
    let short = short.filter(|_| cfg!(debug_assertions));
    short.and_then(|s| s.parse().ok()).unwrap_or(SECONDS)
}

/// Pone el cambio a prueba. Vuelve antes de que se aplique: la respuesta tiene que salir por la red de antes.
pub async fn start(
    data_dir: &Path,
    kind: TrialKind,
    files: Vec<FileChange>,
) -> anyhow::Result<Trial> {
    if files.iter().all(|f| f.old == f.new) {
        bail!("no hay ningún cambio que aplicar");
    }
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    if read(data_dir, PENDING)?.is_some() || read(data_dir, UNDOING)?.is_some() {
        bail!("ya hay un cambio a prueba en este equipo: confírmalo o deshazlo antes");
    }
    let mut random = [0u8; 32];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut random)?;
    let token = crate::download::hex(&random);
    let change = Change {
        kind,
        files,
        token: token.clone(),
        boot: boot_id(),
        // Con lo que tarda en ponerse.
        until: uptime()? + seconds() + 3,
        why: None,
    };
    for old in [UNDONE, APPLIED] {
        let _ = std::fs::remove_file(dir(data_dir).join(old));
    }
    save(data_dir, PENDING, &change)?;
    let _ = run("systemctl", &["reset-failed", UNIT]).await;
    let me = std::env::current_exe()?;
    let (me, data) = (me.to_string_lossy(), data_dir.to_string_lossy());
    let unit = format!("--unit={UNIT}");
    let args = [
        unit.as_str(),
        "--quiet",
        "--collect",
        "--description=Nidal (cambio a prueba)",
        "--property=Restart=on-failure",
        "--property=RestartSec=2",
        "--property=StartLimitIntervalSec=0",
        "--",
        // Si se acaba de actualizar Nidal, el fichero abierto ya no tiene nombre.
        me.trim_end_matches(" (deleted)"),
        "--data-dir",
        &data,
        "--guard",
        "run",
    ];
    if let Err(e) = run("systemd-run", &args).await {
        // Sin quien lo deshaga, no se aplica.
        std::fs::remove_file(dir(data_dir).join(PENDING))?;
        return Err(e);
    }
    Ok(Trial {
        token,
        seconds: seconds(),
    })
}

/// La unidad `nidal-guard`: aplica, espera y, si nadie confirma, deshace.
pub async fn guard(data_dir: &Path) -> anyhow::Result<()> {
    if read(data_dir, UNDOING)?.is_some() {
        return undo(data_dir).await;
    }
    let Some(mut c) = read(data_dir, PENDING)? else {
        return Ok(());
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    let applied = async {
        write_files(&c, false)?;
        load(data_dir, &c, false).await?;
        put(&dir(data_dir).join(APPLIED), "", 0o600)
    };
    // Reiniciada a mitad, se vuelve a poner: es lo mismo. Pasado el plazo, no.
    if uptime()? < c.until
        && let Err(e) = applied.await
    {
        tracing::error!("el cambio a prueba no se pudo aplicar: {e:#}");
        c.why = Some(format!("{e:#}"));
        save(data_dir, PENDING, &c)?;
        c.until = 0;
    }
    while uptime()? < c.until {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if !dir(data_dir).join(PENDING).exists() {
            // Confirmado, o deshecho a mano: eso también lo hace esta unidad.
            break;
        }
    }
    if rename(data_dir, PENDING, UNDOING)? {
        tracing::warn!("nadie confirmó el cambio: se vuelve a lo de antes");
    }
    undo(data_dir).await
}

/// Acaba de deshacer lo que diga `undoing.json`, si lo hay.
async fn undo(data_dir: &Path) -> anyhow::Result<()> {
    let Some(c) = read(data_dir, UNDOING)? else {
        return Ok(());
    };
    write_files(&c, true)?;
    load(data_dir, &c, true).await?;
    rename(data_dir, UNDOING, UNDONE)?;
    Ok(())
}

/// Al arrancar el equipo, antes que la red: deshace lo que quedó sin confirmar y pone el cortafuegos.
pub async fn boot(data_dir: &Path) -> anyhow::Result<()> {
    if let Some(c) = read(data_dir, PENDING)?.filter(|c| c.boot != boot_id()) {
        let why = "el equipo se reinició antes de confirmarlo";
        save(
            data_dir,
            PENDING,
            &Change {
                why: Some(why.into()),
                ..c
            },
        )?;
        rename(data_dir, PENDING, UNDOING)?;
    }
    if let Some(c) = read(data_dir, UNDOING)?.filter(|c| c.boot != boot_id()) {
        // La red aún no está: bastan los ficheros.
        write_files(&c, true)?;
        rename(data_dir, UNDOING, UNDONE)?;
        tracing::warn!("se ha deshecho un cambio de red o de cortafuegos que nadie confirmó");
    }
    hostfw::load(data_dir).await
}

pub fn status(data_dir: &Path) -> anyhow::Result<Option<TrialStatus>> {
    for (name, undone) in [(PENDING, false), (UNDOING, false), (UNDONE, true)] {
        if let Some(c) = read(data_dir, name)? {
            return Ok(Some(TrialStatus {
                kind: c.kind,
                left: if name == PENDING {
                    c.until.saturating_sub(uptime()?)
                } else {
                    0
                },
                undone,
                why: c.why,
            }));
        }
    }
    Ok(None)
}

/// Da por bueno el cambio. Con `token`, solo si es el suyo.
pub fn confirm(data_dir: &Path, token: Option<&str>) -> anyhow::Result<()> {
    let gone = "ya no hay ningún cambio que confirmar: se deshizo";
    let c = read(data_dir, PENDING)?.context(gone)?;
    if token.is_some_and(|t| t != c.token) {
        bail!("esa clave no es la de este cambio");
    }
    if !dir(data_dir).join(APPLIED).exists() {
        bail!("el cambio aún se está aplicando: espera unos segundos");
    }
    if !rename(data_dir, PENDING, LAST)? {
        bail!(gone);
    }
    tracing::info!("cambio de {:?} confirmado", c.kind);
    Ok(())
}

/// Lo deshace sin esperar. Lo hace la unidad; si no está, aquí.
pub async fn cancel(data_dir: &Path) -> anyhow::Result<()> {
    let gone = "ya no hay ningún cambio a prueba";
    let c = read(data_dir, PENDING)?.context(gone)?;
    let why = Some("lo deshizo alguien antes de tiempo".into());
    save(data_dir, PENDING, &Change { why, ..c })?;
    if !rename(data_dir, PENDING, UNDOING)? {
        bail!(gone);
    }
    if loaded(&[&format!("{UNIT}.service")]).await?.is_empty() {
        undo(data_dir).await?;
    }
    Ok(())
}

/// Para la pantalla del equipo: vuelve a lo de antes del último cambio, confirmado o no, o a una red sencilla por DHCP. Quita
/// el cortafuegos en los dos casos.
pub async fn recover(data_dir: &Path, dhcp: bool) -> anyhow::Result<String> {
    // Si no hay ninguno a prueba, no está.
    let _ = run("systemctl", &["stop", UNIT]).await;
    std::fs::create_dir_all(dir(data_dir))?;
    hostfw::turn_off(data_dir).await?;
    let mut last = None;
    for name in [PENDING, UNDOING, LAST] {
        last = last.or(read(data_dir, name)?.filter(|c| c.kind == TrialKind::Network));
        let _ = std::fs::remove_file(dir(data_dir).join(name));
    }
    if dhcp {
        let (files, nic) = hostnet::simple()?;
        let sides: Vec<_> = files
            .iter()
            .map(|f| (f.old.clone(), f.new.clone()))
            .collect();
        for f in &files {
            match &f.new {
                Some(text) => put(&f.path, text, 0o644)?,
                None => std::fs::remove_file(&f.path)?,
            }
        }
        hostnet::reload(&sides).await?;
        return Ok(format!(
            "Red por DHCP en br0, con la tarjeta {nic}. Cortafuegos del equipo apagado."
        ));
    }
    let Some(c) = last else {
        return Ok("No hay ningún cambio de red hecho desde Nidal. Cortafuegos del equipo apagado.\nPara poner la red por DHCP: nidal-server --recover-network dhcp".into());
    };
    write_files(&c, true)?;
    load(data_dir, &c, true).await?;
    Ok(
        "La red vuelve a estar como antes del último cambio. Cortafuegos del equipo apagado."
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(data: &Path, boot: &str, until: u64) -> PathBuf {
        let path = data.join("x.conf");
        std::fs::write(&path, "nuevo").unwrap();
        let files = vec![
            FileChange {
                path: path.clone(),
                old: Some("viejo".into()),
                new: Some("nuevo".into()),
            },
            FileChange {
                path: data.join("creado"),
                old: None,
                new: Some("x".into()),
            },
        ];
        std::fs::write(data.join("creado"), "x").unwrap();
        let c = Change {
            kind: TrialKind::Network,
            files,
            token: "t".into(),
            boot: boot.into(),
            until,
            why: None,
        };
        save(data, PENDING, &c).unwrap();
        path
    }

    #[tokio::test]
    async fn a_reboot_undoes_what_nobody_confirmed() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        // Nidal se reinicia, pero no el equipo: el cambio sigue a prueba.
        let path = change(data, &boot_id(), uptime().unwrap() + 50);
        boot(data).await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "nuevo");
        assert!(
            status(data)
                .unwrap()
                .is_some_and(|s| s.left > 40 && !s.undone)
        );

        let path = change(data, "otro arranque", u64::MAX);
        boot(data).await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "viejo");
        assert!(!data.join("creado").exists());
        let s = status(data).unwrap().unwrap();
        assert!(s.undone && s.why.unwrap().contains("reinició"));
        assert!(confirm(data, None).is_err(), "ya no se puede confirmar");
    }

    #[tokio::test]
    async fn a_confirmed_change_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let path = change(data, "otro arranque", 0);
        assert!(confirm(data, Some("t")).is_err(), "aún no se ha puesto");
        put(&dir(data).join(APPLIED), "", 0o600).unwrap();
        assert!(confirm(data, Some("mala")).is_err());
        confirm(data, Some("t")).unwrap();
        assert!(confirm(data, Some("t")).is_err(), "una sola vez");
        assert!(cancel(data).await.is_err());
        boot(data).await.unwrap();
        // Aunque el plazo haya pasado, la unidad no toca lo confirmado.
        guard(data).await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "nuevo");
        assert_eq!(status(data).unwrap(), None);
    }
}
