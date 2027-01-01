//! Contenedores Linux con LXC, siempre sin privilegios (docs/fase65-plan.md).
//!
//! El disco es un qcow2 con ext4: `nidal-disk-<id>` lo sirve con `qemu-storage-daemon` y lo conecta a un
//! `/dev/nbdN`; `nidal-vm-<id>`, la misma unidad que la de una VM, lo monta en su propio espacio de montajes y
//! ejecuta `lxc-start`. Al acabar la segunda, no queda nada montado.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, bail};
use nidal_common::{
    ConsoleStream, ContainerConfig, ImageError, InstanceSpec, NicOptions, Progress, VmCounters,
    disk_options_at, is_mount_path, tap_name, unit_name,
};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::ct_setup::{First, Found, Ip6, Job, Settings};
use crate::storage::{self, StorageError};
use crate::{Agent, folders, import, lvm, metrics, net, systemd};

/// Usuarios de los contenedores: por encima de los que reparte systemd, y hasta 2^31.
const FIRST_UID: u32 = 1_879_048_192;
const UIDS: u32 = 65536;
const SLOTS: u32 = 4096;
/// Los `/dev/nbdN` que crea el módulo (packaging/deb/nidal-nbd.conf).
// shortcut: el tope de contenedores encendidos por equipo; subirlo con `nbds_max` si se queda corto.
const DEVICES: u32 = 128;
const CONF: &str = "lxc.conf";
/// Lo que hay que hacer con su tarjeta: LXC lo ejecuta en cada arranque, también si se reinicia desde dentro.
const NET_UP: &str = "net-up.sh";
/// Junto al disco, hasta que tiene su contraseña y sus claves. Si Nidal se corta ahí, no se podría entrar en él.
const UNFINISHED: &str = "sin-terminar";
/// Junto al disco hasta que se enciende por primera vez.
const COPIED: &str = "recien-copiado";
const DEVICE: &str = "nbd";
const SLOT: &str = "slot";
/// Una bomba de procesos se queda en el contenedor.
const MAX_TASKS: u32 = 8192;
const EXTRACT_TIMEOUT: Duration = Duration::from_secs(20 * 60);

fn disk_unit(id: Uuid) -> String {
    format!("nidal-disk-{id}")
}

async fn run(program: &str, args: &[&str]) -> anyhow::Result<String> {
    systemd::run(program, args).await
}

/// Lo que falta en el equipo para usar contenedores, dicho para quien lo tiene que arreglar.
fn check_host() -> anyhow::Result<()> {
    for (bin, package) in [
        ("/usr/bin/lxc-start", "lxc"),
        ("/usr/sbin/nbd-client", "nbd-client"),
        ("/usr/bin/qemu-storage-daemon", "qemu-utils"),
        ("/usr/bin/lxcfs", "lxcfs"),
        ("/usr/sbin/apparmor_parser", "apparmor"),
    ] {
        if !Path::new(bin).exists() {
            bail!("al nodo le falta el paquete {package}: instálalo con «apt install {package}»");
        }
    }
    let on = std::fs::read_to_string("/sys/module/apparmor/parameters/enabled");
    if !on.is_ok_and(|s| s.trim() == "Y") {
        bail!("AppArmor está apagado en este nodo: sin él no se encienden contenedores");
    }
    Ok(())
}

/// Root tiene que tener permiso para usar esos números.
fn with_range(file: &str) -> Option<String> {
    let line = format!("root:{FIRST_UID}:{}", UIDS * SLOTS);
    if file.lines().any(|l| l.trim() == line) {
        return None;
    }
    let sep = if file.is_empty() || file.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    Some(format!("{file}{sep}{line}\n"))
}

async fn prepare_host() -> anyhow::Result<()> {
    check_host()?;
    for path in ["/etc/subuid", "/etc/subgid"] {
        let old = match tokio::fs::read_to_string(path).await {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            r => r?,
        };
        if let Some(new) = with_range(&old) {
            let tmp = format!("{path}.nidal");
            tokio::fs::write(&tmp, new).await?;
            tokio::fs::rename(&tmp, path).await?;
        }
    }
    run("systemctl", &["start", "lxcfs.service"]).await?;
    ensure_nbd().await
}

async fn ensure_nbd() -> anyhow::Result<()> {
    if !Path::new("/sys/module/nbd").exists() {
        let max = format!("nbds_max={DEVICES}");
        run("modprobe", &["nbd", &max]).await?;
        let _ = run("udevadm", &["settle", "--timeout=10"]).await;
    }
    Ok(())
}

/// Los `want` primeros `/dev/nbdN` sin usar.
fn free_devices(sys: &Path, want: usize) -> Option<Vec<u32>> {
    let free = (0..DEVICES).filter(|n| {
        let dev = sys.join(format!("nbd{n}"));
        let size = std::fs::read_to_string(dev.join("size"));
        size.is_ok_and(|s| s.trim() == "0") && !dev.join("pid").exists()
    });
    let found: Vec<_> = free.take(want).collect();
    (found.len() == want).then_some(found)
}

/// CPUs del contenedor `slot`: tantas como pide, empezando cada uno por una distinta para repartirlos.
fn cpu_set(slot: u32, vcpus: u32, host: u32) -> String {
    let n = vcpus.min(host);
    let cpus: Vec<_> = (0..n)
        .map(|i| ((slot * n + i) % host).to_string())
        .collect();
    cpus.join(" ")
}

fn host_cpus() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as u32)
}

fn limits(
    vcpus: Option<u32>,
    memory_mb: Option<u32>,
    swap_mb: Option<u32>,
    slot: u32,
) -> Vec<String> {
    let mut l = vec![];
    if let Some(n) = vcpus {
        l.push(format!("AllowedCPUs={}", cpu_set(slot, n, host_cpus())));
    }
    if let Some(mb) = memory_mb {
        l.push(format!("MemoryMax={mb}M"));
    }
    if let Some(mb) = swap_mb {
        l.push(format!("MemorySwapMax={mb}M"));
    }
    l
}

/// Monta `from` en la carpeta `to` del contenedor, con sus usuarios traducidos. LXC no sigue enlaces de dentro.
fn mount_entry(from: &str, to: &str, read_only: bool) -> anyhow::Result<String> {
    if !is_mount_path(to) || from.contains('\n') {
        bail!("no se puede montar nada en {to:?}");
    }
    let from = from.replace('\\', "\\134").replace(' ', "\\040");
    let ro = if read_only { ",ro" } else { "" };
    let to = to.trim_start_matches('/');
    Ok(format!(
        "lxc.mount.entry = {from} {to} none bind,create=dir,idmap=container,nodev,nosuid{ro} 0 0\n"
    ))
}

struct Conf<'a> {
    id: Uuid,
    name: &'a str,
    mac: &'a str,
    nesting: bool,
    systemd: bool,
    slot: u32,
    run_dir: &'a str,
}

/// Todo lo que llega aquí ya está comprobado: nombre, MAC y rutas propias, sin saltos de línea.
fn lxc_conf(c: &Conf) -> String {
    let (unit, base) = (unit_name(c.id), FIRST_UID + c.slot * UIDS);
    let (run, name, mac) = (c.run_dir, c.name, c.mac);
    // systemd y BusyBox no se apagan con la misma señal.
    let halt = if c.systemd { "SIGRTMIN+3" } else { "SIGUSR2" };
    let nesting = u8::from(c.nesting);
    format!(
        "lxc.include = /usr/share/lxc/config/common.conf
lxc.include = /usr/share/lxc/config/userns.conf
lxc.arch = x86_64
lxc.uts.name = {name}
lxc.rootfs.path = dir:{run}/rootfs
lxc.idmap = u 0 {base} {UIDS}
lxc.idmap = g 0 {base} {UIDS}
lxc.apparmor.profile = generated
lxc.apparmor.allow_nesting = {nesting}
lxc.apparmor.allow_incomplete = 0
lxc.signal.halt = {halt}
lxc.cgroup.dir.container = system.slice/{unit}.service/ct
lxc.cgroup.dir.monitor = system.slice/{unit}.service/mon
lxc.cgroup.dir.monitor.pivot = system.slice/{unit}.service/start
lxc.net.0.type = veth
lxc.net.0.veth.pair = {tap}
lxc.net.0.name = eth0
lxc.net.0.flags = up
lxc.net.0.hwaddr = {mac}
lxc.net.0.script.up = /bin/sh {run}/{NET_UP}
",
        tap = tap_name(c.id),
    )
}

/// Monta su raíz con los usuarios ya traducidos. No se le deja a LXC (`idmap=container`): al reiniciarse desde dentro la
/// vuelve a montar sin traducir, y su root deja de ser el dueño de sus ficheros.
fn mount_root(device: &str, run_dir: &str, slot: u32) -> String {
    let base = FIRST_UID + slot * UIDS;
    format!(
        "mount -t ext4 -o nodev,noatime,discard,X-mount.idmap=b:0:{base}:{UIDS} {device} {run_dir}/rootfs"
    )
}

fn net_script(tap: &str, bridge: &str, o: NicOptions) -> String {
    let state = if o.link_down { "down" } else { "up" };
    let mut s =
        format!("#!/bin/sh\nip link set {tap} master {bridge}\nip link set {tap} {state}\n");
    if o.rate_mbit.is_some() {
        s += &format!("ip link del {} 2>/dev/null\n", net::ifb_name(tap));
        for (cmd, args) in net::limit_steps(tap, o.rate_mbit) {
            s += &format!("{cmd} {args}\n");
        }
    }
    // Sin red es mejor que sin contenedor.
    s + "exit 0\n"
}

fn settings(spec: &InstanceSpec, ct: &ContainerConfig, first: bool) -> Settings {
    let dns = if !ct.dns.is_empty() || spec.nic.ip_cidr.is_none() {
        ct.dns.clone()
    } else {
        spec.nic.dns.clone()
    };
    Settings {
        hostname: spec.name.clone(),
        ip4: spec.nic.ip_cidr.clone(),
        gateway4: spec.nic.gateway.clone(),
        ip6: match ct.ip6.as_deref() {
            None => Ip6::Auto,
            Some("none") => Ip6::None,
            Some(ip) => Ip6::Static(ip.into()),
        },
        gateway6: ct.gateway6.clone(),
        dns,
        search: ct.search.clone(),
        new_identity: false,
        first: first.then(|| First {
            password_hash: spec.root_hash.clone(),
            ssh_keys: spec.ssh_keys.clone(),
        }),
    }
}

/// Bloques y tamaño de bloque en la salida de `dumpe2fs -h`.
fn fs_bytes(out: &str) -> Option<u64> {
    let field = |key: &str| {
        let l = out.lines().find_map(|l| l.strip_prefix(key))?;
        l.trim().parse::<u64>().ok()
    };
    Some(field("Block count:")? * field("Block size:")?)
}

/// Repara lo que dejara un corte de luz y hace crecer el sistema de ficheros si el disco ha crecido.
async fn check_fs(device: &str) -> anyhow::Result<()> {
    // 1: había algo y está arreglado.
    let fsck = async |flags: &str| -> anyhow::Result<()> {
        let out = Command::new("e2fsck")
            .args([flags, device])
            .output()
            .await?;
        if out.status.code().is_none_or(|c| c > 1) {
            let text = String::from_utf8_lossy(&out.stdout);
            bail!(
                "el disco del contenedor tiene errores que no se arreglan solos: {}",
                text.trim()
            );
        }
        Ok(())
    };
    fsck("-p").await?;
    let head = run("dumpe2fs", &["-h", device]).await?;
    let disk: u64 = run("blockdev", &["--getsize64", device])
        .await?
        .trim()
        .parse()?;
    // Lo que no llega a un bloque de 128 MiB no lo aprovecha.
    if fs_bytes(&head).context("dumpe2fs")? + (1 << 20) < disk {
        fsck("-fp").await?;
        run("resize2fs", &[device]).await?;
    }
    Ok(())
}

impl Agent {
    /// ¿Está encendido, y es un contenedor?
    pub(crate) fn is_container(&self, id: Uuid) -> bool {
        self.vm_run_dir(id).join(CONF).exists()
    }

    /// Sirve estos discos (hueco y fichero) y los conecta. La unidad suelta los dispositivos al parar, también si muere.
    async fn attach_disks(&self, id: Uuid, disks: &[(u8, PathBuf)]) -> anyhow::Result<Vec<String>> {
        ensure_nbd().await?;
        let run_dir = self.vm_run_dir(id);
        tokio::fs::create_dir_all(&run_dir).await?;
        let run_dir = tokio::fs::canonicalize(run_dir).await?;
        let dir = run_dir.display();
        // De uno en uno: dos no pueden elegir el mismo dispositivo.
        let _turn = self.devices.lock().await;
        self.detach_disk(id).await?;
        let free = free_devices(Path::new("/sys/block"), disks.len()).with_context(|| {
            format!(
                "no quedan discos de contenedor libres: como mucho {DEVICES} conectados por nodo"
            )
        })?;
        let mut connect = format!(
            "for i in $(seq 100); do [ -S {dir}/disk.sock ] && break; sleep 0.05; done; true"
        );
        let node = |v: serde_json::Value| ["--blockdev".to_owned(), v.to_string()];
        let mut args = vec![
            "--chardev".into(),
            format!("socket,id=qmp,path={dir}/disk-qmp.sock,server=on,wait=off"),
            "--monitor".into(),
            "chardev=qmp".into(),
            "--nbd-server".into(),
            format!("addr.type=unix,addr.path={dir}/disk.sock,max-connections=32"),
        ];
        for ((slot, disk), n) in disks.iter().zip(&free) {
            args.extend(node(
                serde_json::json!({ "driver": lvm::driver(disk), "node-name": format!("file{slot}"),
                "filename": disk, "aio": "io_uring", "discard": "unmap" }),
            ));
            args.extend(node(
                serde_json::json!({ "driver": "qcow2", "node-name": format!("disk{slot}"),
                "file": format!("file{slot}"), "discard": "unmap" }),
            ));
            args.extend([
                "--export".into(),
                format!("type=nbd,id=disk{slot},node-name=disk{slot},name=disk{slot},writable=on"),
            ]);
            connect += &format!(
                " && nbd-client -unix {dir}/disk.sock /dev/nbd{n} -N disk{slot} -C 4 >/dev/null && echo {n} >> {dir}/{DEVICE}"
            );
        }
        // Solo los que llegaron a conectarse: los demás podrían ser de otro.
        let release = format!(
            "-/bin/sh -c '[ ! -e {dir}/{DEVICE} ] || {{ for n in $(cat {dir}/{DEVICE}); do nbd-client -d /dev/nbd$n >/dev/null; done; rm -f {dir}/{DEVICE}; }}'"
        );
        let properties = [
            format!("ExecStartPost=/bin/sh -c '{connect}'"),
            format!("ExecStop={release}"),
            format!("ExecStopPost={release}"),
            "TimeoutStopSec=60".into(),
        ];
        let unit = disk_unit(id);
        let description = format!("Nidal disco {id}");
        let bin = "/usr/bin/qemu-storage-daemon";
        if let Err(e) = systemd::launch(&unit, &description, &properties, bin, &args).await {
            let log = systemd::last_log(&unit).await;
            let _ = self.detach_disk(id).await;
            bail!("no se pudo abrir el disco del contenedor: {e:#} {log}");
        }
        Ok(free.iter().map(|n| format!("/dev/nbd{n}")).collect())
    }

    async fn attach_disk(&self, id: Uuid, disk: &Path) -> anyhow::Result<String> {
        let mut devices = self.attach_disks(id, &[(0, disk.to_owned())]).await?;
        devices.pop().context("sin dispositivo")
    }

    /// Manda al disco lo que el contenedor tiene en memoria: lo que se copie después es de este momento.
    pub(crate) async fn settle(&self, id: Uuid) {
        if !self.is_container(id) {
            return;
        }
        let r = async {
            let main = systemd::main_pid(id).await?;
            let dir = self.vm_run_dir(id);
            for name in ["rootfs", "mp1", "mp2", "mp3"] {
                let path = dir.join(name);
                if path.exists() {
                    let path = path.to_string_lossy();
                    run("nsenter", &["-t", &main, "-m", "sync", "-f", &path]).await?;
                }
            }
            anyhow::Ok(())
        };
        let r = tokio::time::timeout(Duration::from_secs(30), r).await;
        if !matches!(r, Ok(Ok(()))) {
            tracing::warn!(%id, "no se vació la memoria del disco antes de copiarlo: {r:?}");
        }
    }

    /// Prepara un disco de datos recién creado, con el contenedor apagado.
    pub(crate) async fn format_disk_of(&self, id: Uuid, disk: &Path) -> anyhow::Result<()> {
        let _working = self.work_on(id)?;
        prepare_host().await?;
        let r = async {
            let dev = self.attach_disk(id, disk).await?;
            run("mkfs.ext4", &["-q", "-F", "-m", "1", &dev]).await
        }
        .await;
        let off = self.detach_disk(id).await;
        self.remove_run_dir(id).await;
        r?;
        off
    }

    pub(crate) async fn detach_disk(&self, id: Uuid) -> anyhow::Result<()> {
        systemd::stop(&[disk_unit(id)]).await
    }

    /// Los discos conectados para algo que cortó un reinicio de Nidal.
    pub(crate) async fn detach_leftovers(&self) -> anyhow::Result<()> {
        let live = systemd::list_active().await?;
        for id in systemd::list_active_of("nidal-disk-").await? {
            if !live.contains(&id) {
                self.detach_disk(id).await?;
                let _ = tokio::fs::remove_dir_all(self.vm_run_dir(id)).await;
            }
        }
        Ok(())
    }

    /// Trabaja con el disco montado en una unidad aparte (`ct_setup`).
    async fn setup(&self, id: Uuid, device: &str, job: &Job) -> anyhow::Result<Found> {
        let me = std::env::current_exe()?;
        let me = me.to_string_lossy();
        let mut child = Command::new("systemd-run")
            .args(["--wait", "--pipe", "--collect", "--quiet"])
            .arg(format!("--unit=nidal-setup-{id}"))
            .args(
                [
                    "PrivateMounts=yes",
                    "PrivateTmp=yes",
                    "PrivateNetwork=yes",
                    "ProtectSystem=strict",
                    "ProtectHome=yes",
                    "ProtectKernelTunables=yes",
                    "NoNewPrivileges=yes",
                    "DevicePolicy=closed",
                    &format!("DeviceAllow={device} rw"),
                    // Montar, encerrarse y poner dueños; no crear dispositivos.
                    "CapabilityBoundingSet=CAP_SYS_ADMIN CAP_SYS_CHROOT CAP_CHOWN CAP_DAC_OVERRIDE CAP_FOWNER CAP_FSETID CAP_SETFCAP",
                    &format!("RuntimeMaxSec={}", EXTRACT_TIMEOUT.as_secs()),
                ]
                .map(|p| format!("--property={p}")),
            )
            .args(["--", me.trim_end_matches(" (deleted)"), "--container-setup", device])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdin = child.stdin.take().context("stdin")?;
        stdin.write_all(&serde_json::to_vec(job)?).await?;
        drop(stdin);
        let out = child.wait_with_output().await?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            bail!("{}", err.trim().trim_start_matches("Error: "));
        }
        serde_json::from_slice(&out.stdout).context("respuesta de --container-setup")
    }

    /// Convierte la plantilla `tar`, un fichero de fuera, en la imagen `name`.
    pub(crate) async fn build_template(
        &self,
        token: Uuid,
        name: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        prepare_host().await?;
        let upload = storage::Partial(import::staged(&self.data_dir, token));
        let images = self.data_dir.join("images");
        let _ = progress
            .send(Progress::Log("extrayendo la plantilla".into()))
            .await;
        // Lo justo para la plantilla: es el disco más pequeño que podrá tener un contenedor.
        for gb in [1, 4, 16] {
            storage::ensure_space(&images, 1 << 30)
                .await
                .map_err(crate::image_err)?;
            let part = storage::Partial::new(&self.data_dir, &format!("{name}.qcow2"));
            storage::create_blank_disk(&part.0, gb).await?;
            let work = async {
                let dev = self.attach_disk(token, &part.0).await?;
                run("mkfs.ext4", &["-q", "-F", "-m", "1", "-L", "raiz", &dev]).await?;
                self.setup(token, &dev, &Job::Extract(upload.0.clone()))
                    .await
            };
            let watch = async {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if let Err(e) = storage::ensure_space(&images, 0).await {
                        return e;
                    }
                }
            };
            let done = tokio::select! {
                r = work => r,
                e = watch => Err(e.into()),
            };
            let _ = systemd::stop(&[format!("nidal-setup-{token}")]).await;
            self.detach_disk(token).await?;
            let _ = tokio::fs::remove_dir_all(self.vm_run_dir(token)).await;
            match done {
                Ok(_) => {
                    let to = images.join(format!("{name}.qcow2"));
                    return match tokio::fs::hard_link(&part.0, to).await {
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                            Err(ImageError::AlreadyExists.into())
                        }
                        r => Ok(r?),
                    };
                }
                Err(e) if gb < 16 && format!("{e:#}").contains("No space left") => continue,
                Err(e) if e.is::<StorageError>() => return Err(e),
                Err(e) => return Err(ImageError::BadDisk(format!("{e:#}")).into()),
            }
        }
        unreachable!("la última vuelta siempre termina")
    }

    /// Lo que se escribe dentro una sola vez, con el disco recién creado.
    pub(crate) async fn first_setup(
        &self,
        spec: &InstanceSpec,
        ct: &ContainerConfig,
    ) -> anyhow::Result<()> {
        let idir = storage::instance_dir(&self.data_dir, spec.id);
        tokio::fs::write(idir.join(UNFINISHED), b"").await?;
        tokio::fs::write(idir.join(storage::IS_CONTAINER), b"").await?;
        // Su disco puede acabar siendo el de otro (un clon, una copia): que estrene identificador al encenderse.
        tokio::fs::write(idir.join(COPIED), b"").await?;
        prepare_host().await?;
        let r = async {
            let disk = idir.join("disk0.qcow2");
            let dev = self.attach_disk(spec.id, &disk).await?;
            check_fs(&dev).await?;
            let job = Job::Configure(settings(spec, ct, true));
            self.setup(spec.id, &dev, &job).await
        }
        .await;
        let off = self.detach_disk(spec.id).await;
        self.remove_run_dir(spec.id).await;
        r?;
        off?;
        Ok(tokio::fs::remove_file(idir.join(UNFINISHED)).await?)
    }

    /// Un rango de usuarios que no use otro contenedor encendido.
    async fn take_slot(&self, id: Uuid) -> anyhow::Result<u32> {
        let _turn = self.devices.lock().await;
        let mut used = vec![];
        let mut dirs = tokio::fs::read_dir(&self.run_dir).await?;
        while let Some(d) = dirs.next_entry().await? {
            if let Ok(s) = tokio::fs::read_to_string(d.path().join(SLOT)).await {
                used.push(s.trim().parse::<u32>()?);
            }
        }
        let slot = (0..SLOTS)
            .find(|s| !used.contains(s))
            .context("sin rangos de usuarios libres")?;
        tokio::fs::write(self.vm_run_dir(id).join(SLOT), slot.to_string()).await?;
        Ok(slot)
    }

    pub(crate) async fn start_container(
        &self,
        spec: &InstanceSpec,
        ct: &ContainerConfig,
    ) -> anyhow::Result<()> {
        let id = spec.id;
        let _working = self.work_on(id)?;
        if storage::instance_dir(&self.data_dir, id)
            .join(UNFINISHED)
            .exists()
        {
            bail!("su creación se cortó a medias: bórralo y vuelve a crearlo");
        }
        prepare_host().await?;
        self.detach_disk(id).await?;
        self.remove_run_dir(id).await;
        if spec.ha {
            // Local, y solo mientras está encendido: sin contacto con el control, el nodo lo apaga.
            tokio::fs::create_dir_all(self.vm_run_dir(id)).await?;
            tokio::fs::write(self.vm_run_dir(id).join(crate::HA_MARK), b"").await?;
        }
        let r = self.launch_container(spec, ct).await;
        if r.is_err() {
            let _ = systemd::stop_unit(id).await;
            let _ = self.detach_disk(id).await;
            self.remove_run_dir(id).await;
        }
        r
    }

    async fn launch_container(
        &self,
        spec: &InstanceSpec,
        ct: &ContainerConfig,
    ) -> anyhow::Result<()> {
        let id = spec.id;
        let idir = storage::instance_dir(&self.data_dir, id);
        lvm::activate(&idir).await?;
        tokio::fs::write(idir.join(storage::IS_CONTAINER), b"").await?;
        let slots = std::iter::once(0).chain(spec.data_disks.iter().copied());
        let files: Vec<_> = slots
            .map(|slot| (slot, idir.join(format!("disk{slot}.qcow2"))))
            .collect();
        let devices = self.attach_disks(id, &files).await?;
        let dev = devices.first().context("sin disco")?.clone();
        let run_dir = tokio::fs::canonicalize(self.vm_run_dir(id)).await?;
        let run_dir = run_dir.to_str().context("ruta de ejecución")?;
        for dev in &devices {
            check_fs(dev).await?;
        }
        let mut mounts = vec![];
        let slot = self.take_slot(id).await?;
        let mut mount = mount_root(&dev, run_dir, slot);
        for ((slot, _), dev) in files.iter().zip(&devices).skip(1) {
            let o = disk_options_at(&spec.disk_options, *slot);
            let to = o
                .mount
                .with_context(|| format!("el disco {slot} no dice dónde se monta"))?;
            let from = format!("{run_dir}/mp{slot}");
            tokio::fs::create_dir_all(&from).await?;
            mount += &format!(" && mount -t ext4 -o nodev,nosuid,noatime,discard {dev} {from}");
            mounts.push(mount_entry(&from, &to, o.read_only)?);
        }
        for f in &spec.folders {
            // Otra vez: pudo cambiar desde que se añadió.
            folders::check(&f.path, &self.data_dir)?;
            mounts.push(mount_entry(
                &f.path,
                &format!("/mnt/{}", f.name),
                f.read_only,
            )?);
        }
        let mut inside = settings(spec, ct, false);
        let copied = idir.join(COPIED);
        inside.new_identity = copied.exists();
        let found = self.setup(id, &dev, &Job::Configure(inside)).await?;
        storage::ignore_missing(tokio::fs::remove_file(copied).await)?;
        self.write_net(spec).await?;
        for d in ["rootfs", "lxc"] {
            tokio::fs::create_dir_all(format!("{run_dir}/{d}")).await?;
        }
        let conf = lxc_conf(&Conf {
            id,
            name: &spec.name,
            mac: &spec.nic.mac,
            nesting: ct.nesting,
            systemd: found.systemd,
            slot,
            run_dir,
        });
        let conf = conf + &mounts.concat();
        tokio::fs::write(format!("{run_dir}/{CONF}"), conf).await?;
        let disk = disk_unit(id);
        let mut properties = vec![
            "PrivateMounts=yes".into(),
            "Delegate=yes".into(),
            "DelegateSubgroup=start".into(),
            "KillMode=mixed".into(),
            "TimeoutStopSec=15".into(),
            format!("TasksMax={MAX_TASKS}"),
            // Si se cae lo que sirve el disco, el contenedor también; y al parar, el disco va después.
            format!("BindsTo={disk}.service"),
            // Y lxcfs, que da su /proc, después del contenedor al apagar el equipo.
            format!("After={disk}.service lxcfs.service"),
            format!("ExecStopPost=-/usr/bin/systemctl stop --no-block {disk}.service"),
        ];
        properties.extend(limits(
            Some(spec.vcpus),
            Some(spec.memory_mb),
            Some(ct.swap_mb),
            slot,
        ));
        properties.extend(spec.cpu_limit.map(|p| systemd::cpu_quota(Some(p))));
        let name = id.to_string();
        let script =
            format!("{mount} && exec lxc-start -F -P {run_dir}/lxc -n {name} -f {run_dir}/{CONF}");
        let args = ["-c".into(), script];
        let description = format!("Nidal contenedor {}", spec.name);
        systemd::launch(&unit_name(id), &description, &properties, "/bin/sh", &args).await?;
        // En marcha cuando LXC lo dice; si algo falla, la unidad ya no está.
        for _ in 0..150 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if !systemd::is_active(id).await? {
                let log = systemd::process_log(&unit_name(id)).await;
                bail!("el contenedor terminó al arrancar: {}", reason(&log));
            }
            if self
                .lxc(id, "lxc-info", &["-s", "-H"])
                .await
                .is_ok_and(|s| s.trim() == "RUNNING")
            {
                return Ok(());
            }
        }
        bail!(
            "LXC no arrancó el contenedor en 15 s: {}",
            reason(&systemd::process_log(&unit_name(id)).await)
        )
    }

    async fn lxc(&self, id: Uuid, tool: &str, args: &[&str]) -> anyhow::Result<String> {
        let path = self.vm_run_dir(id).join("lxc");
        let (path, id) = (path.to_string_lossy(), id.to_string());
        let mut all = vec!["-P", &*path, "-n", &*id];
        all.extend(args);
        let call = tokio::time::timeout(Duration::from_secs(10), run(tool, &all));
        call.await.context("LXC no respondió en 10 s")?
    }

    async fn write_net(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let bridge = net::ensure_link(&spec.nic.bridge).await?;
        let text = net_script(&tap_name(spec.id), &bridge, spec.nic.options);
        let path = self.vm_run_dir(spec.id).join(NET_UP);
        tokio::fs::write(&path, text).await?;
        Ok(tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).await?)
    }

    /// Cambia la red o las opciones de su tarjeta en marcha.
    pub(crate) async fn container_nic(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        self.write_net(spec).await?;
        let tap = tap_name(spec.id);
        net::limit_tap(&tap, spec.nic.options.rate_mbit).await?;
        net::attach_tap(&tap, &spec.nic.bridge).await?;
        if spec.nic.options.link_down {
            run("ip", &["link", "set", &tap, "down"]).await?;
        }
        Ok(())
    }

    /// Lo mismo, si está encendido; apagado, lo leerá al arrancar.
    pub(crate) async fn live_container_nic(&self, spec: &InstanceSpec) -> anyhow::Result<()> {
        if !systemd::is_active(spec.id).await? {
            return Ok(());
        }
        self.container_nic(spec).await
    }

    /// Pide a su sistema que se apague y lo espera; `false` si se agota el plazo. Recién encendido todavía no atiende a
    /// la señal, y se pierde: por eso se repite.
    pub(crate) async fn halt_and_wait(&self, id: Uuid, timeout: Duration) -> anyhow::Result<bool> {
        let end = tokio::time::Instant::now() + timeout;
        loop {
            let asked = self.lxc(id, "lxc-stop", &["--nokill", "--nowait"]).await;
            let left = end.saturating_duration_since(tokio::time::Instant::now());
            if systemd::wait_inactive(id, left.min(Duration::from_secs(3))).await? {
                return Ok(true);
            }
            // Mientras se apaga, LXC puede no contestar: solo importa si sigue en marcha.
            asked?;
            if left.is_zero() {
                return Ok(false);
            }
        }
    }

    pub(crate) async fn kill_container(&self, id: Uuid) -> anyhow::Result<()> {
        if systemd::is_active(id).await? {
            let _ = self.lxc(id, "lxc-stop", &["--kill"]).await;
            if !systemd::wait_inactive(id, Duration::from_secs(5)).await? {
                systemd::stop_unit(id).await?;
            }
        }
        self.detach_disk(id).await
    }

    pub(crate) async fn resize_container(
        &self,
        id: Uuid,
        vcpus: Option<u32>,
        memory_mb: Option<u32>,
        swap_mb: Option<u32>,
    ) -> anyhow::Result<()> {
        let slot = tokio::fs::read_to_string(self.vm_run_dir(id).join(SLOT)).await?;
        let new = limits(vcpus, memory_mb, swap_mb, slot.trim().parse()?);
        systemd::set_properties(id, &new).await
    }

    pub(crate) async fn container_ips(&self, id: Uuid) -> Vec<String> {
        let out = self
            .lxc(id, "lxc-info", &["-i", "-H"])
            .await
            .unwrap_or_default();
        out.lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect()
    }

    pub(crate) async fn container_counters(&self, id: Uuid) -> anyhow::Result<VmCounters> {
        let devices = tokio::fs::read_to_string(self.vm_run_dir(id).join(DEVICE)).await?;
        let (mut rd, mut wr) = (0, 0);
        for n in devices.split_whitespace() {
            let stat = tokio::fs::read_to_string(format!("/sys/block/nbd{n}/stat")).await?;
            let (r, w) = disk_bytes(&stat).context("contadores del disco")?;
            (rd, wr) = (rd + r, wr + w);
        }
        metrics::counters(id, (rd, wr)).await
    }

    /// Una sesión en `/dev/console` (`-t 0`); al cerrarla, el contenedor no se entera. Con systemd es la única que pide
    /// usuario: en `tty1` no hay nadie, porque un contenedor no tiene `/dev/tty0`.
    pub(crate) fn container_console(&self, id: Uuid) -> anyhow::Result<Box<dyn ConsoleStream>> {
        let path = self.vm_run_dir(id).join("lxc");
        // `script` le da un terminal. Ctrl+] en vez de Ctrl+A, que se usa dentro, para no perder teclas.
        let cmd = format!(
            "stty rows 24 cols 80; exec lxc-console -P {} -n {id} -t 0 -e ^]",
            path.display()
        );
        let mut child = Command::new("script")
            .args(["-q", "-e", "-c", &cmd, "/dev/null"])
            .env("TERM", "xterm-256color")
            .env("SHELL", "/bin/sh")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let (Some(stdin), Some(stdout)) = (stdin, stdout) else {
            bail!("consola sin entrada o salida");
        };
        Ok(Box::new(Console {
            _child: child,
            stdin,
            stdout,
        }))
    }
}

/// Lo primero que dijo LXC, que es la causa, sin su nombre ni el fichero de su código. Los errores que se repiten detrás sobran.
fn reason(log: &str) -> String {
    let clean = |l: &str| match l.split_once(".c: ").and_then(|(_, r)| r.split_once(": ")) {
        Some((_, rest)) => rest
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim()
            .to_owned(),
        None => l.trim().to_owned(),
    };
    let lines: Vec<_> = log
        .lines()
        .map(clean)
        .filter(|l| !l.is_empty())
        .take(2)
        .collect();
    let text = lines.join("; ");
    if text.contains("symbolic link") || text.contains("target mountpoint") {
        return format!(
            "no se pudo montar un disco o una carpeta: puede que dentro del contenedor su sitio sea un enlace o un fichero; elige otra carpeta para el disco ({text})"
        );
    }
    text
}

/// Leídos y escritos, de `/sys/block/<disco>/stat`, que cuenta sectores de 512 bytes.
fn disk_bytes(stat: &str) -> Option<(u64, u64)> {
    let f: Vec<u64> = stat
        .split_whitespace()
        .map_while(|n| n.parse().ok())
        .collect();
    Some((f.get(2)? * 512, f.get(6)? * 512))
}

struct Console {
    /// Se mata al soltarla.
    _child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    stdout: tokio::process::ChildStdout,
}

impl tokio::io::AsyncRead for Console {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for Console {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.stdin).poll_write(cx, buf)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stdin).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stdin).poll_shutdown(cx)
    }
}

/// La última construcción de `lxc:<sistema>:<versión>` en el índice: su ruta y su SHA-256. La versión `*` es la más alta.
pub(crate) fn find_template(index: &serde_json::Value, want: &str) -> Option<(String, String)> {
    let (os, release) = want.split_once(':')?;
    let products = index["products"].as_object()?;
    let number = |r: &str| {
        r.split('.')
            .map(|p| p.parse().ok())
            .collect::<Option<Vec<u32>>>()
    };
    let release = match release {
        "*" => products
            .keys()
            .filter_map(|k| {
                k.strip_prefix(&format!("{os}:"))?
                    .strip_suffix(":amd64:default")
            })
            .filter(|r| number(r).is_some())
            .max_by_key(|r| number(r))?,
        r => r,
    };
    let product = products.get(&format!("{os}:{release}:amd64:default"))?;
    // Llevan la fecha delante: la mayor es la última.
    let builds = product["versions"].as_object()?;
    let mut names: Vec<_> = builds.keys().collect();
    names.sort();
    names.into_iter().rev().find_map(|b| {
        let item = &builds[b]["items"]["root.tar.xz"];
        let (path, sum) = (item["path"].as_str()?, item["sha256"].as_str()?);
        let clean = path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/._:-".contains(&c));
        (clean && !path.contains("..")).then(|| (path.to_owned(), sum.to_owned()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_container_gets_its_own_users_and_no_privileges() {
        let c = |slot| {
            lxc_conf(&Conf {
                id: Uuid::nil(),
                name: "web",
                mac: "52:54:00:aa:bb:cc",
                nesting: true,
                systemd: true,
                slot,
                run_dir: "/run/nidal/x",
            })
        };
        assert!(
            c(0).contains("lxc.idmap = u 0 1879048192 65536\nlxc.idmap = g 0 1879048192 65536\n")
        );
        assert!(c(1).contains("lxc.idmap = u 0 1879113728 65536\n"));
        assert!(c(SLOTS - 1).contains("lxc.idmap = u 0 2147418112 65536\n"));
        assert!(c(0).contains("lxc.apparmor.profile = generated\n"));
        assert!(!c(0).contains("unconfined"));
        // La raíz, con los mismos usuarios y sin depender de LXC, que los olvida al reiniciarse desde dentro.
        assert!(!c(0).contains("lxc.rootfs.options"));
        let m = mount_root("/dev/nbd3", "/run/nidal/x", 1);
        assert!(
            m.contains(",X-mount.idmap=b:0:1879113728:65536 /dev/nbd3 /run/nidal/x/rootfs"),
            "{m}"
        );
    }

    #[test]
    fn root_is_allowed_to_use_the_range_once() {
        let new = with_range("ana:100000:65536").unwrap();
        assert_eq!(new, "ana:100000:65536\nroot:1879048192:268435456\n");
        assert_eq!(with_range(&new), None);
    }

    #[test]
    fn spreads_the_cpus() {
        assert_eq!(cpu_set(0, 2, 4), "0 1");
        assert_eq!(cpu_set(1, 2, 4), "2 3");
        assert_eq!(cpu_set(1, 3, 4), "3 0 1");
        assert_eq!(cpu_set(5, 8, 4), "0 1 2 3");
    }

    #[test]
    fn picks_a_free_device() {
        let dir = tempfile::tempdir().unwrap();
        for (n, size) in [(0, "2048\n"), (1, "0\n"), (2, "0\n")] {
            let d = dir.path().join(format!("nbd{n}"));
            std::fs::create_dir(&d).unwrap();
            std::fs::write(d.join("size"), size).unwrap();
        }
        assert_eq!(free_devices(dir.path(), 2), Some(vec![1, 2]));
        assert_eq!(free_devices(dir.path(), 3), None);
        std::fs::write(dir.path().join("nbd1/pid"), "7").unwrap();
        assert_eq!(free_devices(dir.path(), 1), Some(vec![2]));
    }

    #[test]
    fn reads_sizes() {
        let out = "Filesystem volume name:   raiz\nBlock count:              262144\nBlock size:               4096\n";
        assert_eq!(fs_bytes(out), Some(1 << 30));
        assert_eq!(fs_bytes("Block count: x"), None);
        assert_eq!(disk_bytes(" 1 0 8 0 2 0 16 0 0 0 0"), Some((4096, 8192)));
    }

    #[test]
    fn the_network_survives_a_reboot_from_inside() {
        let s = net_script(
            "nvabc",
            "br0.30",
            NicOptions {
                link_down: false,
                rate_mbit: Some(10),
            },
        );
        assert!(
            s.contains("ip link set nvabc master br0.30\nip link set nvabc up\n"),
            "{s}"
        );
        assert!(
            s.contains("tc qdisc add dev nvabc root tbf rate 10mbit"),
            "{s}"
        );
        let s = net_script(
            "nvabc",
            "br0",
            NicOptions {
                link_down: true,
                rate_mbit: None,
            },
        );
        assert!(s.contains("nvabc down") && !s.contains("tc "), "{s}");
    }

    #[test]
    fn says_the_cause_first() {
        let log = "lxc-start: 4a50: ../src/lxc/utils.c: safe_mount: 1163 Numerical result - Failed to mount \"x\"\nlxc-start: 4a50: ../src/lxc/conf.c: mount_entry: 2200 Otra\nlxc-start: 4a50: ../src/lxc/start.c: do: 1 Sobra";
        assert_eq!(
            reason(log),
            "Numerical result - Failed to mount \"x\"; Otra"
        );
        assert_eq!(reason("mount: /x: mal"), "mount: /x: mal");
    }

    #[test]
    fn mounts_only_in_its_own_folders() {
        let l = mount_entry("/srv/mis fotos", "/mnt/fotos", true).unwrap();
        assert_eq!(
            l,
            "lxc.mount.entry = /srv/mis\\040fotos mnt/fotos none bind,create=dir,idmap=container,nodev,nosuid,ro 0 0\n"
        );
        for bad in [
            "/",
            "datos",
            "/proc/x",
            "/a/../b",
            "/a b",
            "/a\nlxc.idmap = u 0 0 1",
        ] {
            assert!(mount_entry("/srv/x", bad, false).is_err(), "{bad}");
        }
        assert!(mount_entry("/srv/x\nlxc.idmap = u 0 0 1", "/mnt/x", false).is_err());
    }

    #[test]
    fn finds_the_last_build_of_a_template() {
        let build = |p: &str| serde_json::json!({ "items": { "root.tar.xz": { "path": p, "sha256": "ab" } } });
        let index = serde_json::json!({ "products": {
            "debian:trixie:amd64:default": { "versions": {
                "20261229_05:24": build("images/a/rootfs.tar.xz"), "20261231_05:24": build("images/b/rootfs.tar.xz"),
                "20270101_05:24": { "items": {} } } },
            "alpine:3.9:amd64:default": { "versions": { "1": build("images/39") } },
            "alpine:3.25:amd64:default": { "versions": { "1": build("images/325") } },
            "alpine:edge:amd64:default": { "versions": { "1": build("images/edge") } },
            "malo:1:amd64:default": { "versions": { "1": build("../../x") } },
        } });
        let path = |w: &str| find_template(&index, w).map(|(p, _)| p);
        assert_eq!(
            path("debian:trixie").as_deref(),
            Some("images/b/rootfs.tar.xz")
        );
        assert_eq!(path("alpine:*").as_deref(), Some("images/325"));
        assert_eq!(path("malo:1"), None);
        assert_eq!(path("nada:1"), None);
    }
}
