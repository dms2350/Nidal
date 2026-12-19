use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;

use anyhow::{Context, bail};
use nidal_installer::answers::{After, Answers};
use nidal_installer::auto;
use nidal_installer::exec::{LOG_PATH, execute};
use nidal_installer::plan::{Step, plan, render};
use nidal_installer::sysinfo::{auto_iface, list_disks, list_ifaces, live_dns, live_gateway};
use nidal_installer::tui::{App, Hints, Msg, Outcome, run};

const USAGE: &str = "nidal-installer [--dry-run] [--media <dir>] [--answers <fichero.toml> [--disk <ruta>]]

  sin opciones      TUI interactiva
  --dry-run         imprime el plan y no ejecuta nada (con la TUI completa si no hay --answers)
  --answers <f>     instalación sin preguntas con ese fichero de respuestas (exige wipe = true)
  --disk <ruta>     con --answers, sustituye el disco (pruebas con un disco loop)
  --media <dir>     directorio con nidal/rootfs.squashfs y nidal/debs (por defecto /run/live/medium)";

struct Args {
    dry_run: bool,
    media: PathBuf,
    answers: Option<PathBuf>,
    disk: Option<PathBuf>,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut a = Args {
        dry_run: false,
        media: "/run/live/medium".into(),
        answers: None,
        disk: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = |n: &str| it.next().with_context(|| format!("{n} necesita un valor"));
        match arg.as_str() {
            "--dry-run" => a.dry_run = true,
            "--media" => a.media = val("--media")?.into(),
            "--answers" => a.answers = Some(val("--answers")?.into()),
            "--disk" => a.disk = Some(val("--disk")?.into()),
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            o => bail!("opción desconocida: {o}\n{USAGE}"),
        }
    }
    Ok(a)
}

/// Plan completo: canonicaliza el disco y resuelve la interfaz `auto`.
fn build_plan(a: &Answers, media: &Path) -> anyhow::Result<Vec<Step>> {
    let disk = std::fs::canonicalize(&a.disk)
        .with_context(|| format!("el disco {} no existe", a.disk.display()))?;
    if !std::fs::metadata(&disk)?.file_type().is_block_device() {
        bail!("{} no es un dispositivo de bloques", disk.display());
    }
    let iface = if a.network.interface == "auto" {
        let ifaces = list_ifaces();
        auto_iface(&ifaces)
            .or(ifaces.first())
            .map(|i| i.name.clone())
            .context("no hay interfaces de red")?
    } else {
        a.network.interface.clone()
    };
    Ok(plan(a, &disk, &iface, media))
}

fn install(steps: &[Step], mut progress: impl FnMut(usize, usize, &str)) -> Result<(), String> {
    execute(steps, Path::new(LOG_PATH), &mut progress).map_err(|e| e.to_string())
}

/// Instala sin preguntas y deja las marcas `NIDAL-INSTALL-OK|FAIL` (también en la serie).
fn unattended(a: &Answers, media: &Path, dry: bool) -> anyhow::Result<ExitCode> {
    let steps = build_plan(a, media)?;
    if dry {
        print!("{}", render(&steps));
        return Ok(ExitCode::SUCCESS);
    }
    let r = install(&steps, |n, t, d| auto::say(&format!("[{n}/{t}] {d}")));
    let ok = r.is_ok();
    match r {
        Ok(()) => auto::say("NIDAL-INSTALL-OK"),
        Err(e) => {
            auto::say(&format!(
                "NIDAL-INSTALL-FAIL: {}",
                e.lines().next().unwrap_or("")
            ));
            eprintln!("{e}");
        }
    }
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

// sysrq y no systemctl: si ya se retiró el medio live, ejecutar systemctl (o el apagado
// ordenado del live) se cuelga leyendo del squashfs. El disco ya está desmontado y sincronizado.
fn power(after: After) {
    let _ = std::fs::write(
        "/proc/sysrq-trigger",
        if after == After::Reboot { "b" } else { "o" },
    );
}

fn main_inner() -> anyhow::Result<ExitCode> {
    let args = parse_args()?;
    if let Some(f) = &args.answers {
        let mut a = Answers::from_file(f)?;
        if let Some(d) = &args.disk {
            a.disk.clone_from(d);
            a.validate()?;
        }
        if !a.wipe {
            bail!("el modo desatendido exige wipe = true");
        }
        return unattended(&a, &args.media, args.dry_run);
    }

    let disks = list_disks()?;
    let mut notice = None;
    if !args.dry_run {
        match auto::find_and_load(&disks) {
            Some(Ok((a, d))) => {
                if auto::countdown(&d) {
                    let code = unattended(&a, &args.media, false)?;
                    // También tras un fallo: el CI no debe esperar al tiempo máximo.
                    power(a.after);
                    return Ok(code);
                }
            }
            Some(Err(e)) => {
                auto::say(&format!("NIDAL-AUTO no válido: {e}"));
                notice = Some(e);
            }
            None => {}
        }
    }
    let gateway = live_gateway();
    let mut dns = live_dns();
    if dns.is_empty() {
        // Si el DHCP no dio DNS, la puerta de enlace suele servirlo (router doméstico, Hyper-V).
        dns.extend(gateway.clone());
    }
    let hints = Hints { gateway, dns };
    let mut app = App::new(disks, list_ifaces(), hints);
    if let Some(n) = notice {
        app = app.with_notice(n);
    }
    let (media, dry) = (args.media, args.dry_run);
    let outcome = run(app, dry, &mut |a: &Answers, tx: mpsc::Sender<Msg>| {
        a.validate().map_err(|e| e.to_string())?;
        let steps = build_plan(a, &media).map_err(|e| format!("{e:#}"))?;
        if dry {
            return Ok(Some(render(&steps)));
        }
        std::thread::spawn(move || {
            let r = install(&steps, |n, t, d| {
                let _ = tx.send(Msg::Progress(n, t, d.to_string()));
            });
            let _ = tx.send(Msg::Done(r));
        });
        Ok(None)
    })?;
    Ok(match outcome {
        Outcome::DryRun(p) => {
            print!("{p}");
            ExitCode::SUCCESS
        }
        Outcome::Reboot => {
            power(After::Reboot);
            ExitCode::SUCCESS
        }
        Outcome::Failed => ExitCode::FAILURE,
    })
}

fn main() -> ExitCode {
    main_inner().unwrap_or_else(|e| {
        eprintln!("nidal-installer: {e:#}");
        ExitCode::FAILURE
    })
}
