//! QEMU como servicio transitorio de systemd: sobrevive a la caída del agente y vive en su cgroup.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, bail};
use nidal_common::unit_name;
use tokio::process::Command;
use uuid::Uuid;

pub const QEMU_BIN: &str = "/usr/bin/qemu-system-x86_64";
const SWTPM_BIN: &str = "/usr/bin/swtpm";
/// Socket de control de swtpm, en el directorio de ejecución de la VM.
pub const TPM_SOCK: &str = "tpm.sock";

async fn run(program: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .await
        .with_context(|| format!("no se pudo ejecutar {program}"))?;
    if !out.status.success() {
        bail!(
            "{program} falló ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Lanza `program args` como servicio transitorio `unit`, con esas propiedades de systemd.
async fn launch(
    unit: &str,
    description: &str,
    properties: &[String],
    program: &str,
    program_args: &[String],
) -> anyhow::Result<()> {
    let mut args = vec![
        format!("--unit={unit}"),
        "--collect".into(),
        "--quiet".into(),
        format!("--description={description}"),
    ];
    args.extend(properties.iter().map(|p| format!("--property={p}")));
    args.extend(["--".into(), program.into()]);
    args.extend(program_args.iter().cloned());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run("systemd-run", &args).await?;
    Ok(())
}

/// Lanza `qemu-system-x86_64 <args>` como `nidal-vm-<id>.service`.
pub async fn start_unit(
    id: Uuid,
    description: &str,
    cpu_limit: Option<u32>,
    qemu_args: &[String],
) -> anyhow::Result<()> {
    let limit: Vec<String> = cpu_limit.map(|p| cpu_quota(Some(p))).into_iter().collect();
    launch(&unit_name(id), description, &limit, QEMU_BIN, qemu_args).await
}

/// Vacía, sin límite.
fn cpu_quota(percent: Option<u32>) -> String {
    percent.map_or("CPUQuota=".into(), |p| format!("CPUQuota={p}%"))
}

/// Cambia el límite de CPU de una VM en marcha. Dura lo que su unidad.
pub async fn set_cpu_limit(id: Uuid, percent: Option<u32>) -> anyhow::Result<()> {
    let (svc, quota) = (format!("{}.service", unit_name(id)), cpu_quota(percent));
    run("systemctl", &["set-property", "--runtime", &svc, &quota]).await?;
    Ok(())
}

pub fn tpm_unit(id: Uuid) -> String {
    format!("nidal-tpm-{id}")
}

/// Lanza el TPM virtual de la VM, con su estado en `vm_dir/state` y su socket en `run_dir`. Termina solo
/// cuando QEMU se desconecta.
pub async fn start_tpm(id: Uuid, vm_dir: &Path, state: &str, run_dir: &Path) -> anyhow::Result<()> {
    // Sin enlaces: con discos compartidos, `vm_dir` apunta al almacén.
    let (vm_dir, run_dir) = (vm_dir.canonicalize()?, run_dir.canonicalize()?);
    let (vm_dir, run_dir) = (vm_dir.display(), run_dir.display());
    // El perfil AppArmor de swtpm en Ubuntu solo admite las rutas de libvirt; a cambio, systemd lo
    // deja sin privilegios, sin red y sin escribir fuera de su VM.
    let properties = [
        "AppArmorProfile=-unconfined".into(),
        "CapabilityBoundingSet=".into(),
        "NoNewPrivileges=yes".into(),
        "PrivateNetwork=yes".into(),
        "ProtectSystem=strict".into(),
        "ProtectHome=read-only".into(),
        format!("ReadWritePaths=\"{vm_dir}\" \"{run_dir}\""),
    ];
    let args = [
        "socket".into(),
        "--tpm2".into(),
        "--terminate".into(),
        "--tpmstate".into(),
        format!("backend-uri=file://{vm_dir}/{state},mode=0600"),
        "--ctrl".into(),
        format!("type=unixio,path={run_dir}/{TPM_SOCK},mode=0600"),
    ];
    let description = format!("Nidal TPM {id}");
    launch(&tpm_unit(id), &description, &properties, SWTPM_BIN, &args).await
}

fn alive(state: &str) -> bool {
    matches!(state, "active" | "deactivating")
}

/// Cuándo arrancó la unidad de la VM (segundos Unix); `None` si no está activa.
pub async fn started_at(id: Uuid) -> Option<i64> {
    let svc = format!("{}.service", unit_name(id));
    let out = run(
        "systemctl",
        &[
            "show",
            &svc,
            "-p",
            "ActiveEnterTimestamp",
            "--value",
            "--timestamp=unix",
        ],
    )
    .await
    .ok()?;
    parse_unix_timestamp(&out)
}

/// `@1734600000` (salida de `--timestamp=unix`); vacío o `n/a` si la unidad no está activa.
fn parse_unix_timestamp(s: &str) -> Option<i64> {
    s.trim().strip_prefix('@')?.parse().ok().filter(|t| *t > 0)
}

/// ¿Sigue viva la VM? Mientras systemd la está parando, sí: QEMU aún puede escribir en sus discos.
pub async fn is_active(id: Uuid) -> anyhow::Result<bool> {
    let svc = format!("{}.service", unit_name(id));
    let out = run("systemctl", &["show", &svc, "-p", "ActiveState", "--value"]).await?;
    Ok(alive(out.trim()))
}

/// Últimas líneas del journal de la unidad (p. ej. por qué QEMU terminó al arrancar).
pub async fn last_log(unit: &str) -> String {
    let svc = format!("{unit}.service");
    Command::new("journalctl")
        .args(["-u", &svc, "-n", "3", "-o", "cat", "--no-pager"])
        .output()
        .await
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .replace('\n', " / ")
        })
        .unwrap_or_default()
}

/// Para la VM y su TPM; si no existen (ya terminaron) no es un error.
pub async fn stop_unit(id: Uuid) -> anyhow::Result<()> {
    stop(&[unit_name(id), tpm_unit(id)]).await
}

/// Para el TPM que pudo quedar de un arranque anterior.
pub async fn stop_tpm(id: Uuid) -> anyhow::Result<()> {
    stop(&[tpm_unit(id)]).await
}

async fn stop(units: &[String]) -> anyhow::Result<()> {
    let units = units.iter().map(|u| format!("{u}.service"));
    let _ = Command::new("systemctl")
        .arg("stop")
        .args(units)
        .output()
        .await?;
    Ok(())
}

/// Mata QEMU sin esperar a nada, ni a otras unidades.
pub async fn kill(id: Uuid) {
    let svc = format!("{}.service", unit_name(id));
    if let Err(e) = run("systemctl", &["kill", "--signal=SIGKILL", &svc]).await {
        tracing::error!(%id, "{e:#}");
    }
}

/// Espera a que la unidad deje de estar activa; `false` si se agota el tiempo.
pub async fn wait_inactive(id: Uuid, timeout: Duration) -> anyhow::Result<bool> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if !is_active(id).await? {
            return Ok(true);
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// ¿Se está apagando el host? Ante la duda, no.
pub async fn host_stopping() -> bool {
    // Sale con error en todo lo que no sea «running»: solo importa el texto.
    let out = Command::new("systemctl").arg("is-system-running").output();
    matches!(out.await, Ok(o) if o.stdout.trim_ascii() == b"stopping")
}

pub async fn list_active() -> anyhow::Result<Vec<Uuid>> {
    let out = run(
        "systemctl",
        &[
            "list-units",
            "--type=service",
            "--all",
            "--plain",
            "--no-legend",
            "nidal-vm-*",
        ],
    )
    .await?;
    Ok(parse_live(&out))
}

/// Líneas `UNIT LOAD ACTIVE SUB DESCRIPTION`; se quedan las unidades vivas (`alive`) con UUID válido.
fn parse_live(out: &str) -> Vec<Uuid> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (unit, _load, active) = (f.next()?, f.next()?, f.next()?);
            let id = unit.strip_prefix("nidal-vm-")?.strip_suffix(".service")?;
            alive(active).then(|| Uuid::parse_str(id).ok()).flatten()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_list_units() {
        let out = "nidal-vm-11111111-2222-3333-4444-555555555555.service loaded active running Nidal VM a\n\
                   nidal-vm-66666666-2222-3333-4444-555555555555.service loaded failed failed Nidal VM b\n\
                   nidal-vm-77777777-2222-3333-4444-555555555555.service loaded deactivating stop-sigterm Nidal VM c\n\
                   nidal-vm-nope.service loaded active running x\n";
        let ids = parse_live(out);
        assert_eq!(
            ids,
            [
                Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap(),
                Uuid::parse_str("77777777-2222-3333-4444-555555555555").unwrap(),
            ]
        );
    }

    #[test]
    fn parses_unix_timestamps() {
        assert_eq!(parse_unix_timestamp("@1734600000\n"), Some(1_734_600_000));
        for s in ["", "n/a", "@0", "1734600000", "@x"] {
            assert_eq!(parse_unix_timestamp(s), None, "{s:?}");
        }
    }
}
