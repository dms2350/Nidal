//! Ejecutor del plan: lanza los pasos en orden, sin shell, y deja un registro con los secretos
//! enmascarados. Si un paso falla intenta desmontar `/target`.

use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use crate::plan::{Kind, Stdin, Step, TARGET};

pub const LOG_PATH: &str = "/tmp/nidal-installer.log";

#[derive(Debug, thiserror::Error)]
pub enum ExecError {
    #[error("paso {n}/{total} ({desc}): {msg}\n{tail}")]
    Step {
        n: usize,
        total: usize,
        desc: String,
        msg: String,
        tail: String,
    },
    #[error("no se pudo abrir el registro {0}: {1}")]
    Log(PathBuf, std::io::Error),
}

struct Ctx {
    log: File,
    secrets: Vec<String>,
    /// Últimas líneas de salida del paso en curso, ya enmascaradas.
    out: String,
}

impl Ctx {
    fn mask(&self, s: &str) -> String {
        self.secrets
            .iter()
            .fold(s.to_string(), |s, x| s.replace(x.as_str(), "***"))
    }
    fn note(&mut self, s: &str) {
        let m = self.mask(s);
        let _ = writeln!(self.log, "{m}");
        self.out.push_str(&m);
        self.out.push('\n');
    }
}

fn secrets_of(steps: &[Step]) -> Vec<String> {
    let mut v = vec![];
    for s in steps {
        if let Kind::Run { env, stdin, .. } = &s.kind {
            v.extend(env.iter().map(|(_, x)| x.expose().to_string()));
            if let Some(Stdin::Secret(x)) = stdin {
                v.push(x.expose().trim_end().to_string());
            }
        }
    }
    v.retain(|x| !x.is_empty());
    v
}

fn run_cmd(
    ctx: &mut Ctx,
    argv: &[String],
    env: &[(String, crate::answers::Sensitive)],
    stdin: Option<&str>,
    chroot: bool,
) -> Result<(), String> {
    let (prog, args): (&str, Vec<&str>) = if chroot {
        (
            "chroot",
            std::iter::once(TARGET)
                .chain(argv.iter().map(String::as_str))
                .collect(),
        )
    } else {
        (
            argv[0].as_str(),
            argv[1..].iter().map(String::as_str).collect(),
        )
    };
    ctx.note(&format!("$ {prog} {}", args.join(" ")));
    let mut cmd = Command::new(prog);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    for (k, v) in env {
        cmd.env(k, v.expose());
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar {prog}: {e}"))?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    let o = child.wait_with_output().map_err(|e| e.to_string())?;
    for stream in [&o.stdout, &o.stderr] {
        let t = String::from_utf8_lossy(stream);
        if !t.trim().is_empty() {
            ctx.note(t.trim_end());
        }
    }
    if o.status.success() {
        Ok(())
    } else {
        Err(format!("{prog} terminó con {}", o.status))
    }
}

fn target_path(p: &str) -> Result<PathBuf, String> {
    let p = Path::new(p);
    if !p.is_absolute() || p.components().any(|c| c == Component::ParentDir) {
        return Err(format!("ruta no válida: {}", p.display()));
    }
    Ok(Path::new(TARGET).join(p.strip_prefix("/").unwrap_or(p)))
}

fn write_file(path: &str, content: &str, mode: u32, append: bool) -> Result<(), String> {
    let p = target_path(path)?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let mut o = OpenOptions::new();
    o.create(true).mode(mode);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    let mut f = o.open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    f.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
    f.set_permissions(std::fs::Permissions::from_mode(mode))
        .map_err(|e| e.to_string())
}

fn uuid_of(ctx: &mut Ctx, dev: &str) -> Result<String, String> {
    let o = Command::new("blkid")
        .args(["-s", "UUID", "-o", "value", dev])
        .output()
        .map_err(|e| format!("blkid: {e}"))?;
    let u = String::from_utf8_lossy(&o.stdout).trim().to_string();
    ctx.note(&format!("$ blkid -s UUID -o value {dev} -> {u}"));
    if u.is_empty() {
        Err(format!("{dev} no tiene UUID"))
    } else {
        Ok(u)
    }
}

fn step(ctx: &mut Ctx, k: &Kind) -> Result<(), String> {
    match k {
        Kind::Run {
            argv,
            env,
            stdin,
            chroot,
        } => {
            let text = stdin.as_ref().map(|s| match s {
                Stdin::Plain(t) => t.as_str(),
                Stdin::Secret(x) => x.expose(),
            });
            run_cmd(ctx, argv, env, text, *chroot)
        }
        Kind::Write {
            path,
            content,
            mode,
            append,
        } => {
            ctx.note(&format!("> {path}"));
            write_file(path, content, *mode, *append)
        }
        Kind::Fstab { root, esp } => {
            let (r, e) = (uuid_of(ctx, root)?, uuid_of(ctx, esp)?);
            let fstab = format!(
                "UUID={r} / ext4 errors=remount-ro 0 1\nUUID={e} /boot/efi vfat umask=0077 0 2\n"
            );
            write_file("/etc/fstab", &fstab, 0o644, false)
        }
        Kind::InstallDebs { dir } => {
            let mut debs: Vec<_> = std::fs::read_dir(dir)
                .map_err(|e| format!("{}: {e}", dir.display()))?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "deb"))
                .collect();
            debs.sort();
            if debs.is_empty() {
                return Err(format!("no hay .deb en {}", dir.display()));
            }
            let tmp = Path::new(TARGET).join("tmp/nidal-debs");
            std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
            let mut args = vec!["dpkg".to_string(), "-i".into()];
            for d in &debs {
                let name = d.file_name().unwrap_or_default();
                std::fs::copy(d, tmp.join(name)).map_err(|e| format!("{}: {e}", d.display()))?;
                args.push(format!("/tmp/nidal-debs/{}", name.to_string_lossy()));
            }
            let r = run_cmd(ctx, &args, &[], None, true);
            let _ = std::fs::remove_dir_all(&tmp);
            r
        }
    }
}

/// Ejecuta el plan. `progress(n, total, descripción)` se llama antes de cada paso.
pub fn execute(
    steps: &[Step],
    log_path: &Path,
    progress: &mut dyn FnMut(usize, usize, &str),
) -> Result<(), ExecError> {
    let log = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(log_path)
        .map_err(|e| ExecError::Log(log_path.into(), e))?;
    let mut ctx = Ctx {
        log,
        secrets: secrets_of(steps),
        out: String::new(),
    };
    let total = steps.len();
    for (i, s) in steps.iter().enumerate() {
        progress(i + 1, total, &s.desc);
        ctx.out.clear();
        ctx.note(&format!("==> [{}/{total}] {}", i + 1, s.desc));
        if let Err(msg) = step(&mut ctx, &s.kind) {
            ctx.note(&format!("ERROR: {msg}"));
            let tail: Vec<&str> = ctx.out.lines().collect();
            let tail = tail[tail.len().saturating_sub(20)..].join("\n");
            let _ = Command::new("umount").args(["-R", TARGET]).output();
            return Err(ExecError::Step {
                n: i + 1,
                total,
                desc: s.desc.clone(),
                msg,
                tail,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::answers::Sensitive;

    fn sh(desc: &str, script: &str, secret: Option<&str>) -> Step {
        Step {
            desc: desc.into(),
            kind: Kind::Run {
                argv: ["sh", "-c", script].map(String::from).to_vec(),
                env: secret
                    .map(|s| vec![("S".to_string(), Sensitive::new(s))])
                    .unwrap_or_default(),
                stdin: None,
                chroot: false,
            },
        }
    }

    #[test]
    fn runs_in_order_reports_progress_and_masks_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let steps = [
            sh("uno", "echo hola", None),
            sh("dos", "echo \"clave=$S\"", Some("supersecreto")),
        ];
        let mut seen = vec![];
        execute(&steps, &log, &mut |n, t, d| {
            seen.push((n, t, d.to_string()))
        })
        .unwrap();
        assert_eq!(seen, [(1, 2, "uno".into()), (2, 2, "dos".into())]);
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(
            text.contains("hola") && text.contains("clave=***") && !text.contains("supersecreto")
        );
        assert_eq!(
            std::fs::metadata(&log).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn failure_stops_and_returns_tail() {
        let dir = tempfile::tempdir().unwrap();
        let steps = [
            sh("falla", "echo uno; echo dos >&2; exit 3", None),
            sh("nunca", "touch /nonexistent/x", None),
        ];
        let e = execute(&steps, &dir.path().join("log"), &mut |_, _, _| {})
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("paso 1/2") && e.contains("uno") && e.contains("dos"),
            "{e}"
        );
    }

    #[test]
    fn target_paths_cannot_escape() {
        assert!(target_path("/etc/hostname").is_ok());
        assert!(target_path("/etc/../../x").is_err());
        assert!(target_path("etc/x").is_err());
    }
}
