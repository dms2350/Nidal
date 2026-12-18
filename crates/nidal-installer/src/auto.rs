//! Modo desatendido: un volumen con etiqueta `NIDAL-AUTO` y un `nidal-answers.toml` válido.
//! Exige `wipe = true` y un disco que sea candidato (no el medio live ni uno montado).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use ratatui::crossterm::event::{self, Event, KeyCode};
use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};

use crate::answers::Answers;
use crate::sysinfo::Disk;

pub const LABEL: &str = "NIDAL-AUTO";
pub const ANSWERS_FILE: &str = "nidal-answers.toml";
const MOUNT: &str = "/run/nidal-auto";

/// Primer dispositivo de la salida de `blkid -t LABEL=… -o device`.
pub fn parse_blkid(out: &str) -> Option<String> {
    out.lines()
        .map(str::trim)
        .find(|l| l.starts_with('/'))
        .map(String::from)
}

/// Valida el fichero de respuestas del volumen. `canon` resuelve rutas (p. ej. `by-id`).
pub fn check<'a>(
    text: &str,
    disks: &'a [Disk],
    canon: &dyn Fn(&Path) -> std::io::Result<PathBuf>,
) -> Result<(Answers, &'a Disk), String> {
    let a = Answers::from_toml(text).map_err(|e| e.to_string())?;
    if !a.wipe {
        return Err("el modo desatendido exige wipe = true".into());
    }
    let p = canon(&a.disk).map_err(|_| format!("el disco {} no existe", a.disk.display()))?;
    let d = disks
        .iter()
        .find(|d| Path::new(&d.path) == p)
        .ok_or_else(|| {
            format!(
                "{} no es un disco candidato (¿es el medio live o está montado?)",
                p.display()
            )
        })?;
    Ok((a, d))
}

fn run(prog: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(prog).args(args).output().ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Busca el volumen y lee sus respuestas. `None` si no hay volumen `NIDAL-AUTO`.
pub fn find_and_load(disks: &[Disk]) -> Option<Result<(Answers, Disk), String>> {
    let _ = Command::new("udevadm").arg("settle").status();
    let dev = parse_blkid(&run(
        "blkid",
        &["-t", &format!("LABEL={LABEL}"), "-o", "device"],
    )?)?;
    let _ = std::fs::create_dir_all(MOUNT);
    let r = (|| {
        if !Command::new("mount")
            .args(["-o", "ro", &dev, MOUNT])
            .status()
            .is_ok_and(|s| s.success())
        {
            return Err(format!("no se pudo montar {dev}"));
        }
        let text = std::fs::read_to_string(Path::new(MOUNT).join(ANSWERS_FILE))
            .map_err(|e| format!("{ANSWERS_FILE}: {e}"));
        let _ = Command::new("umount").arg(MOUNT).status();
        check(&text?, disks, &|p| std::fs::canonicalize(p)).map(|(a, d)| (a, d.clone()))
    })();
    Some(r)
}

/// Escribe en la consola serie si existe (el CI lee ahí las marcas).
pub fn serial(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open("/dev/ttyS0") {
        let _ = writeln!(f, "{msg}");
    }
}

pub fn say(msg: &str) {
    println!("{msg}");
    serial(msg);
}

/// Cuenta atrás de 10 s en tty1 y en la serie. `false` si se pulsa Esc.
pub fn countdown(disk: &Disk) -> bool {
    let raw = enable_raw_mode().is_ok();
    let mut go = true;
    for left in (1..=10).rev() {
        say(&format!(
            "\rInstalación desatendida en {} ({}) en {left} s; pulsa Esc para cancelar\r",
            disk.path,
            disk.size_gb()
        ));
        if !raw {
            std::thread::sleep(Duration::from_secs(1));
        } else if event::poll(Duration::from_secs(1)).unwrap_or(false)
            && let Ok(Event::Key(k)) = event::read()
            && k.code == KeyCode::Esc
        {
            go = false;
            break;
        }
    }
    if raw {
        let _ = disable_raw_mode();
    }
    go
}

#[cfg(test)]
mod tests {
    use super::*;

    const DHCP: &str = include_str!("../../../tests/fixtures/answers-dhcp.toml");

    fn disk(path: &str) -> Disk {
        Disk {
            name: path.rsplit('/').next().unwrap().into(),
            path: path.into(),
            size: 20 << 30,
            model: String::new(),
            serial: "nidaltest".into(),
            transport: String::new(),
            partitions: vec![],
        }
    }
    fn to_vda(_: &Path) -> std::io::Result<PathBuf> {
        Ok("/dev/vda".into())
    }

    #[test]
    fn blkid_output() {
        assert_eq!(
            parse_blkid("\n/dev/sr1\n/dev/sr2\n").as_deref(),
            Some("/dev/sr1")
        );
        assert_eq!(parse_blkid(""), None);
    }

    #[test]
    fn accepts_valid_file_for_a_candidate() {
        let disks = [disk("/dev/vda")];
        let (a, d) = check(DHCP, &disks, &to_vda).unwrap();
        assert!(a.wipe);
        assert_eq!(d.path, "/dev/vda");
    }

    #[test]
    fn rejects_without_wipe_missing_or_non_candidate_disk() {
        let disks = [disk("/dev/vda")];
        let no_wipe = DHCP.replace("wipe = true", "wipe = false");
        assert!(
            check(&no_wipe, &disks, &to_vda)
                .unwrap_err()
                .contains("wipe")
        );
        let gone = |_: &Path| Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert!(
            check(DHCP, &disks, &gone)
                .unwrap_err()
                .contains("no existe")
        );
        let other = |_: &Path| Ok(PathBuf::from("/dev/sdb"));
        assert!(
            check(DHCP, &disks, &other)
                .unwrap_err()
                .contains("candidato")
        );
        assert!(check("basura", &disks, &to_vda).is_err());
    }
}
