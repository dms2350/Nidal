//! Contadores acumulados de las VMs y del host. Las tasas las calcula el control.
//!
//! Fuentes: cgroup v2 de la unidad (CPU y RAM), QMP `query-blockstats` (disco), sysfs del tap
//! (red) y `/proc` + `df` (host). Los parsers son funciones puras.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, bail};
use nidal_common::{
    HostCounters, HostInfo, MAX_EXTRA_NICS, Pressure, VERSION, VmCounters, nic_tap_name, tap_name,
    unit_name,
};
use serde_json::Value;
use tokio::process::Command;
use uuid::Uuid;

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
/// QMP puede estar ocupado con una operación: la muestra se salta antes que esperar.
pub const QMP_TIMEOUT: Duration = Duration::from_secs(1);

/// `usage_usec` de `cpu.stat`.
pub fn parse_cpu_stat(s: &str) -> Option<u64> {
    s.lines()
        .find_map(|l| l.strip_prefix("usage_usec "))?
        .trim()
        .parse()
        .ok()
}

/// Primera línea de `/proc/stat`: `(ocupados, totales, iowait)` en ticks; `ocupados = total - idle - iowait`.
pub fn parse_proc_stat(s: &str) -> Option<(u64, u64, u64)> {
    let f: Vec<u64> = s
        .lines()
        .next()?
        .strip_prefix("cpu ")?
        .split_whitespace()
        .take(8) // user nice system idle iowait irq softirq steal (guest ya va dentro de user)
        .map(|v| v.parse().ok())
        .collect::<Option<_>>()?;
    if f.len() < 5 {
        return None;
    }
    let total: u64 = f.iter().sum();
    Some((total - f[3] - f[4], total, f[4]))
}

/// Caché de ficheros recuperable de `memory.stat`: `file - shmem` (shmem cuenta en `file` pero no
/// se puede soltar). `memory.current` la incluye: leer una ISO de varios GiB inflaría la RAM de la VM.
pub fn parse_memory_stat_cache(s: &str) -> Option<u64> {
    let key = |k: &str| -> Option<u64> {
        s.lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix(' '))?
            .trim()
            .parse()
            .ok()
    };
    Some(key("file")?.saturating_sub(key("shmem").unwrap_or(0)))
}

fn meminfo(s: &str, key: &str) -> Option<u64> {
    let v = s
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))?;
    Some(v.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
}

/// `(MemTotal, MemAvailable)` en bytes.
pub fn parse_meminfo(s: &str) -> Option<(u64, u64)> {
    Some((meminfo(s, "MemTotal")?, meminfo(s, "MemAvailable")?))
}

/// Modelo y zócalos de `/proc/cpuinfo`; una VM puede no decir ninguno.
pub fn parse_cpuinfo(s: &str) -> (String, u32) {
    let values = |key: &'static str| {
        s.lines().filter_map(move |l| {
            let (k, v) = l.split_once(':')?;
            (k.trim() == key).then(|| v.trim())
        })
    };
    let model = values("model name").next().unwrap_or_default().to_owned();
    let sockets: std::collections::HashSet<_> = values("physical id").collect();
    (model, sockets.len() as u32)
}

pub fn parse_loadavg(s: &str) -> Option<f64> {
    loads(s).next()
}

fn loads(s: &str) -> impl Iterator<Item = f64> {
    s.split_whitespace().map_while(|n| n.parse().ok())
}

/// Salida de `df -B1 --output=size,avail`: cabecera y una línea `<size> <avail>`.
pub fn parse_df(s: &str) -> Option<(u64, u64)> {
    let mut f = s.lines().nth(1)?.split_whitespace();
    Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?))
}

/// Suma `rd_bytes`/`wr_bytes` de los discos de la VM (`disk0`, `disk1`...) en `query-blockstats`.
pub fn parse_blockstats(v: &Value) -> Option<(u64, u64)> {
    v.as_array()?
        .iter()
        .filter(|d| {
            let device = d.get("device").and_then(Value::as_str);
            device.is_some_and(|n| n.starts_with("disk"))
        })
        .map(|d| {
            let stats = d.get("stats")?;
            Some((
                stats.get("rd_bytes")?.as_u64()?,
                stats.get("wr_bytes")?.as_u64()?,
            ))
        })
        .reduce(|a, b| Some((a?.0 + b?.0, a?.1 + b?.1)))?
}

async fn read(path: &Path) -> anyhow::Result<String> {
    tokio::fs::read_to_string(path)
        .await
        .with_context(|| format!("no se pudo leer {}", path.display()))
}

async fn read_u64(path: &Path) -> anyhow::Result<u64> {
    read(path)
        .await?
        .trim()
        .parse()
        .with_context(|| format!("contador no válido en {}", path.display()))
}

/// Directorio del cgroup de la unidad: donde `systemd-run` la deja sin `--slice`, o el que diga
/// systemd.
async fn cgroup_dir(id: Uuid) -> anyhow::Result<PathBuf> {
    let svc = format!("{}.service", unit_name(id));
    let default = Path::new(CGROUP_ROOT).join("system.slice").join(&svc);
    if tokio::fs::try_exists(&default).await.unwrap_or(false) {
        return Ok(default);
    }
    let out = Command::new("systemctl")
        .args(["show", "-p", "ControlGroup", "--value", &svc])
        .output()
        .await?;
    let cg = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if cg.is_empty() {
        bail!("la unidad {svc} no tiene cgroup (¿está parada?)");
    }
    Ok(Path::new(CGROUP_ROOT).join(cg.trim_start_matches('/')))
}

/// Contadores de la VM; el disco llega ya leído por QMP (`blockstats`).
pub async fn vm_counters(id: Uuid, blockstats: &Value) -> anyhow::Result<VmCounters> {
    let disk = parse_blockstats(blockstats).context("query-blockstats sin discos")?;
    counters(id, disk).await
}

/// Los de su cgroup y sus tarjetas, con lo leído y escrito en sus discos.
pub(crate) async fn counters(
    id: Uuid,
    (disk_rd_bytes, disk_wr_bytes): (u64, u64),
) -> anyhow::Result<VmCounters> {
    let cg = cgroup_dir(id).await?;
    let cpu_usec = parse_cpu_stat(&read(&cg.join("cpu.stat")).await?).context("cpu.stat")?;
    let cache = parse_memory_stat_cache(&read(&cg.join("memory.stat")).await?).unwrap_or(0);
    let mem_bytes = read_u64(&cg.join("memory.current"))
        .await?
        .saturating_sub(cache);
    // Lo que el tap recibe es lo que la VM transmite, y al revés. Se suman todas sus tarjetas.
    let stats = Path::new("/sys/class/net")
        .join(tap_name(id))
        .join("statistics");
    let (mut net_rx_bytes, mut net_tx_bytes) = (
        read_u64(&stats.join("tx_bytes")).await?,
        read_u64(&stats.join("rx_bytes")).await?,
    );
    for slot in 1..=MAX_EXTRA_NICS {
        let extra = Path::new("/sys/class/net")
            .join(nic_tap_name(id, slot))
            .join("statistics");
        if let (Ok(tx), Ok(rx)) = (
            read_u64(&extra.join("tx_bytes")).await,
            read_u64(&extra.join("rx_bytes")).await,
        ) {
            (net_rx_bytes, net_tx_bytes) = (net_rx_bytes + tx, net_tx_bytes + rx);
        }
    }
    Ok(VmCounters {
        cpu_usec,
        mem_bytes,
        disk_rd_bytes,
        disk_wr_bytes,
        net_rx_bytes,
        net_tx_bytes,
    })
}

/// `(total, libre)` en bytes del sistema de ficheros de `dir`.
pub async fn disk_space(dir: &Path) -> anyhow::Result<(u64, u64)> {
    let out = Command::new("df")
        .args(["-B1", "--output=size,avail"])
        .arg(dir)
        .kill_on_drop(true)
        .output()
        .await
        .context("no se pudo ejecutar df")?;
    parse_df(&String::from_utf8_lossy(&out.stdout)).context("salida de df")
}

/// Bytes recibidos y enviados por las tarjetas físicas: los puentes y los taps los contarían otra vez.
async fn host_net() -> std::io::Result<(u64, u64)> {
    let (mut rx, mut tx) = (0, 0);
    let mut nics = tokio::fs::read_dir("/sys/class/net").await?;
    while let Some(nic) = nics.next_entry().await? {
        let dir = nic.path();
        if tokio::fs::try_exists(dir.join("device")).await? {
            let stats = dir.join("statistics");
            rx += read_u64(&stats.join("rx_bytes")).await.unwrap_or(0);
            tx += read_u64(&stats.join("tx_bytes")).await.unwrap_or(0);
        }
    }
    Ok((rx, tx))
}

pub async fn host_counters(data_dir: &Path) -> anyhow::Result<HostCounters> {
    let (busy, total, iowait_ticks) =
        parse_proc_stat(&read(Path::new("/proc/stat")).await?).context("/proc/stat")?;
    let mem = read(Path::new("/proc/meminfo")).await?;
    let (mem_total, mem_available) = parse_meminfo(&mem).context("/proc/meminfo")?;
    let load = read(Path::new("/proc/loadavg")).await?;
    let mut load = loads(&load);
    let load1 = load.next().context("/proc/loadavg")?;
    let (net_rx_bytes, net_tx_bytes) = host_net().await.unwrap_or_default();
    let (disk_total, disk_available) = disk_space(data_dir).await?;
    Ok(HostCounters {
        cpu_busy_ticks: busy,
        cpu_total_ticks: total,
        mem_total,
        mem_available,
        disk_total,
        disk_available,
        load1,
        cpus: host_cpus(),
        uptime_secs: parse_loadavg(&read(Path::new("/proc/uptime")).await?)
            .context("/proc/uptime")? as u64,
        iowait_ticks,
        load5: load.next().unwrap_or(0.0),
        load15: load.next().unwrap_or(0.0),
        swap_total: meminfo(&mem, "SwapTotal").unwrap_or(0),
        swap_free: meminfo(&mem, "SwapFree").unwrap_or(0),
        net_rx_bytes,
        net_tx_bytes,
        pressure: pressure().await,
    })
}

/// Los `avg10` de `some` y de `full` en un fichero de `/proc/pressure`.
fn parse_pressure(s: &str) -> Option<(f64, f64)> {
    let of = |kind: &str| {
        let line = s.lines().find_map(|l| l.strip_prefix(kind))?;
        let avg = line
            .split_whitespace()
            .find_map(|f| f.strip_prefix("avg10="))?;
        avg.parse().ok()
    };
    // El de la CPU no tenía `full` en kernels antiguos.
    Some((of("some ")?, of("full ").unwrap_or(0.0)))
}

/// `None` si el kernel no la mide.
async fn pressure() -> Option<Pressure> {
    let of = async |what: &str| {
        let text = tokio::fs::read_to_string(format!("/proc/pressure/{what}")).await;
        parse_pressure(&text.ok()?)
    };
    let (cpu, _) = of("cpu").await?;
    let ((io, io_full), (memory, memory_full)) = (of("io").await?, of("memory").await?);
    Some(Pressure {
        cpu,
        io,
        io_full,
        memory,
        memory_full,
    })
}

fn host_cpus() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as u32)
}

async fn qemu_version() -> String {
    static VERSION_LINE: OnceLock<String> = OnceLock::new();
    if let Some(v) = VERSION_LINE.get() {
        return v.clone();
    }
    let out = Command::new(crate::systemd::QEMU_BIN)
        .arg("--version")
        .output()
        .await
        .ok();
    let line = out
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.lines().next().map(str::to_owned))
        .unwrap_or_default();
    VERSION_LINE.get_or_init(|| line).clone()
}

/// Sin él QEMU no arranca: Nidal no emula la CPU.
pub const KVM: &str = "/dev/kvm";

/// ¿Está el dispositivo? Una carpeta o un fichero en su sitio no vale.
pub fn has_kvm(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::metadata(path).is_ok_and(|m| m.file_type().is_char_device())
}

pub async fn host_info() -> anyhow::Result<HostInfo> {
    let trimmed =
        |p: &'static str| async move { read(Path::new(p)).await.map(|s| s.trim().to_owned()) };
    let (cpu_model, sockets) = parse_cpuinfo(&read(Path::new("/proc/cpuinfo")).await?);
    Ok(HostInfo {
        hostname: trimmed("/proc/sys/kernel/hostname").await?,
        cpus: host_cpus(),
        kernel: trimmed("/proc/sys/kernel/osrelease").await?,
        qemu_version: qemu_version().await,
        agent_version: VERSION.to_owned(),
        watchdog: None,
        thin_pools: crate::lvm::pools().await,
        cpu_model,
        sockets,
        uefi: Some(Path::new("/sys/firmware/efi").exists()),
        kvm: Some(has_kvm(Path::new(KVM))),
        nics: crate::hosts::nics().await,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn kvm_is_a_device() {
        assert!(has_kvm(Path::new("/dev/null")));
        assert!(!has_kvm(Path::new("/dev/no-existe")));
        assert!(!has_kvm(Path::new("/etc/hostname")));
    }

    #[test]
    fn cpu_stat_and_loadavg() {
        let s = "usage_usec 123456\nuser_usec 100000\nsystem_usec 23456\nnr_periods 0\n";
        assert_eq!(parse_cpu_stat(s), Some(123_456));
        assert_eq!(parse_cpu_stat("user_usec 1\n"), None);
        assert_eq!(parse_loadavg("0.52 0.40 0.31 1/234 5678\n"), Some(0.52));
        assert_eq!(parse_loadavg(""), None);
        assert_eq!(
            loads("0.52 0.40 0.31 1/234 5678\n").collect::<Vec<_>>(),
            [0.52, 0.40, 0.31]
        );
    }

    #[test]
    fn pressure_is_the_average_of_ten_seconds() {
        let s = "some avg10=3.25 avg60=1.00 avg300=0.10 total=9\nfull avg10=1.50 avg60=0.00 avg300=0.00 total=1\n";
        assert_eq!(parse_pressure(s), Some((3.25, 1.5)));
        assert_eq!(
            parse_pressure(&s[..s.find("full").unwrap()]),
            Some((3.25, 0.0))
        );
        assert_eq!(parse_pressure(""), None);
    }

    #[test]
    fn cpuinfo_counts_sockets_not_cores() {
        let core = |socket| {
            format!("processor\t: 0\nmodel name\t: AMD EPYC 7302P\nphysical id\t: {socket}\n\n")
        };
        let two = [core(0), core(0), core(1)].concat();
        assert_eq!(parse_cpuinfo(&two), ("AMD EPYC 7302P".into(), 2));
        assert_eq!(parse_cpuinfo("processor : 0\n"), (String::new(), 0));
    }

    #[test]
    fn proc_stat_busy_is_total_minus_idle_and_iowait() {
        let s = "cpu  100 10 50 800 20 5 5 10 0 0\ncpu0 50 5 25 400 10 2 2 5 0 0\nintr 1\n";
        // total = 100+10+50+800+20+5+5+10 = 1000; busy = 1000 - 800 - 20
        assert_eq!(parse_proc_stat(s), Some((180, 1000, 20)));
        assert_eq!(parse_proc_stat("cpu0 1 2 3 4 5\n"), None);
        assert_eq!(parse_proc_stat("cpu  1 2 x\n"), None);
    }

    #[test]
    fn memory_stat_cache_is_file_minus_shmem() {
        let s = "anon 1073741824\nfile 3221225472\nkernel 1000\nshmem 4096\nfile_mapped 0\n";
        assert_eq!(parse_memory_stat_cache(s), Some(3_221_225_472 - 4096));
        assert_eq!(parse_memory_stat_cache("anon 1\nfile 10\n"), Some(10));
        assert_eq!(parse_memory_stat_cache("anon 1\n"), None);
    }

    #[test]
    fn meminfo_is_in_bytes() {
        let s =
            "MemTotal:       16318464 kB\nMemFree:         1000 kB\nMemAvailable:   12000000 kB\n";
        assert_eq!(
            parse_meminfo(s),
            Some((16_318_464 * 1024, 12_000_000 * 1024))
        );
        assert_eq!(parse_meminfo("MemTotal: 1 kB\n"), None);
    }

    #[test]
    fn df_skips_the_header() {
        let s = "     1B-blocks          Avail\n1081101176832 1013100773376\n";
        assert_eq!(parse_df(s), Some((1_081_101_176_832, 1_013_100_773_376)));
        assert_eq!(parse_df("solo cabecera\n"), None);
    }

    #[test]
    fn blockstats_adds_up_the_disks() {
        let v = json!([
            {"device": "seed0", "stats": {"rd_bytes": 1, "wr_bytes": 2}},
            {"device": "disk0", "node-name": "#block123",
             "stats": {"rd_bytes": 4096, "wr_bytes": 8192, "rd_operations": 3}},
            {"device": "cd0", "stats": {"rd_bytes": 9, "wr_bytes": 9}},
            {"device": "disk1", "stats": {"rd_bytes": 4, "wr_bytes": 8}},
        ]);
        assert_eq!(parse_blockstats(&v), Some((4100, 8200)));
        assert_eq!(parse_blockstats(&json!([])), None);
        assert_eq!(parse_blockstats(&json!({"x": 1})), None);
    }
}
