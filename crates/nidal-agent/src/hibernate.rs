//! Hibernar: la RAM de la VM se guarda con sus discos y QEMU se apaga (docs/fase46-plan.md, D13 a D18).
//!
//! Es una migración a un fichero. `hibernate.json` se escribe lo último y se borra justo antes de que
//! la VM siga: mientras existe, los discos están como los dejó la RAM guardada. Reanudarla con unos
//! discos que han cambiado los corrompería.
//!
//! Una instantánea con RAM guarda los mismos dos ficheros en su carpeta, y volver a ella deja la VM
//! hibernada en aquel momento (docs/fase48-plan.md, D17 a D20). Sin el JSON, quedó a medias.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use nidal_common::{InstanceSpec, NodeApi, Progress, SnapshotOp, StaleRam, is_snapshot_name};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::qmp::QmpError;
use crate::{Agent, qga, storage, systemd};

pub(crate) const RAM: &str = "hibernate.ram";
const SAVED: &str = "hibernate.json";
/// En el directorio de ejecución: con qué arrancó QEMU.
const BOOTED: &str = "booted.json";
/// Lo que ocupa el estado de los dispositivos, además de la RAM.
const DEVICES_MB: u64 = 128;
const LIMIT: Duration = Duration::from_secs(3600);
/// El límite de QEMU por defecto (128 MiB/s) es para no llenar la red; aquí es un disco.
const FAST: u64 = 1 << 40;
pub(crate) const DEFAULT_BANDWIDTH: u64 = 128 << 20;

/// Lo que hace falta para arrancar un QEMU igual que el que guardó la RAM.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Booted {
    pub spec: InstanceSpec,
    pub max_vcpus: u32,
    pub max_memory_mb: u32,
}

impl Booted {
    /// Los CD, las redes, el límite de CPU, los USB y las opciones de las tarjetas y los discos sí cambian en marcha; lo demás de `now` puede estar pendiente de reiniciar.
    fn follow(&mut self, now: &InstanceSpec) {
        self.spec.cdroms = now.cdroms.clone();
        self.spec.cpu_limit = now.cpu_limit;
        self.spec.usb = now.usb.clone();
        self.spec.disk_options = now.disk_options.clone();
        self.spec.nic.bridge = now.nic.bridge.clone();
        self.spec.nic.options = now.nic.options;
        for nic in &mut self.spec.extra_nics {
            if let Some(n) = now.extra_nics.iter().find(|n| n.slot == nic.slot) {
                nic.bridge = n.bridge.clone();
                nic.options = n.options;
            }
        }
    }

    /// ¿Vale esta RAM para la VM como está ahora? Solo cuenta lo que ve el invitado.
    fn fits(mut self, now: &InstanceSpec) -> bool {
        // Los USB no se guardan con la RAM: si ahora tiene alguno, no vale.
        let usb = std::mem::take(&mut self.spec.usb);
        self.follow(now);
        let same = InstanceSpec {
            usb,
            name: now.name.clone(),
            user: now.user.clone(),
            ssh_keys: now.ssh_keys.clone(),
            guest_agent: now.guest_agent,
            image: now.image.clone(),
            store: now.store.clone(),
            ha: now.ha,
            ..self.spec
        };
        same == *now
    }
}

/// Lleva todo lo que la VM tenía en memoria, también contraseñas: solo para root.
pub(crate) async fn new_ram_file(path: &Path) -> std::io::Result<()> {
    let mut new = tokio::fs::OpenOptions::new();
    new.write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .await?;
    Ok(())
}

async fn write_synced(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    tokio::fs::write(&tmp, data).await?;
    storage::sync(&tmp).await?;
    tokio::fs::rename(&tmp, path).await?;
    if let Some(dir) = path.parent() {
        storage::sync(dir).await?;
    }
    Ok(())
}

impl Agent {
    fn vm_dir(&self, id: Uuid) -> PathBuf {
        storage::instance_dir(&self.data_dir, id)
    }

    fn saved_file(&self, id: Uuid, name: &str) -> PathBuf {
        self.vm_dir(id).join(name)
    }

    /// ¿Tiene la VM su RAM guardada? Con error si el almacén no contesta: suponer que no dejaría
    /// cambiar sus discos.
    pub(crate) async fn has_saved_ram(&self, id: Uuid) -> anyhow::Result<bool> {
        let saved = self.saved_file(id, SAVED);
        Ok(
            tokio::time::timeout(Duration::from_secs(5), tokio::fs::try_exists(saved))
                .await
                .context("el almacén de la VM no responde")??,
        )
    }

    /// Olvida la RAM guardada; si no la hay no es un error.
    pub(crate) async fn drop_saved_ram(&self, id: Uuid) -> anyhow::Result<()> {
        for name in [SAVED, RAM] {
            storage::ignore_missing(tokio::fs::remove_file(self.saved_file(id, name)).await)?;
        }
        Ok(())
    }

    pub(crate) async fn note_booted(&self, booted: &Booted) -> anyhow::Result<()> {
        let path = self.vm_run_dir(booted.spec.id).join(BOOTED);
        Ok(tokio::fs::write(path, serde_json::to_vec(booted)?).await?)
    }

    /// El hardware de la VM va a cambiar en marcha: un QEMU nuevo ya no saldría igual.
    pub(crate) async fn forget_booted(&self, id: Uuid) -> anyhow::Result<()> {
        let path = self.vm_run_dir(id).join(BOOTED);
        Ok(storage::ignore_missing(tokio::fs::remove_file(path).await)?)
    }

    /// Con qué arrancó la VM, si su RAM se puede guardar y cabe.
    async fn ready_to_save(&self, now: &InstanceSpec) -> anyhow::Result<Booted> {
        let id = now.id;
        if !systemd::is_active(id).await? {
            bail!("la VM no está en marcha");
        }
        let mut booted: Booted = match tokio::fs::read(self.vm_run_dir(id).join(BOOTED)).await {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
                "a la VM se le cambió el hardware en marcha, o arrancó con una versión anterior de Nidal: reiníciala para poder guardar su memoria"
            ),
            Err(e) => return Err(e.into()),
        };
        booted.follow(now);
        let dir = storage::instance_dir(&self.data_dir, id).canonicalize()?;
        let need = (u64::from(booted.spec.memory_mb) + DEVICES_MB) << 20;
        storage::ensure_space(&dir, need).await?;
        Ok(booted)
    }

    pub(crate) async fn save_ram(
        &self,
        now: &InstanceSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let id = now.id;
        let booted = self.ready_to_save(now).await?;
        if let Err(e) = self.write_ram(&booted, &progress).await {
            return Err(match self.undo_save(id).await {
                Ok(()) => e.context("no se pudo hibernar; la VM sigue en marcha"),
                Err(undo) => e.context(format!("no se pudo hibernar, ni reanudar la VM: {undo:#}")),
            });
        }
        self.destroy(id).await
    }

    async fn write_ram(
        &self,
        booted: &Booted,
        progress: &mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let id = booted.spec.id;
        self.drop_saved_ram(id).await?;
        let ram = self.saved_file(id, RAM);
        new_ram_file(&ram).await?;
        self.dump_ram(id, &ram, progress).await?;
        write_synced(&self.saved_file(id, SAVED), &serde_json::to_vec(booted)?).await
    }

    /// Para la VM y escribe su RAM en `ram`, que ya existe.
    async fn dump_ram(
        &self,
        id: Uuid,
        ram: &Path,
        progress: &mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        {
            let mut q = self.qmp(id).await?;
            q.execute(
                "migrate-set-parameters",
                Some(json!({ "max-bandwidth": FAST })),
            )
            .await?;
            // Parada, la RAM no cambia mientras se guarda y se escribe una sola vez.
            q.execute("stop", None).await?;
            let uri = format!("file:{}", ram.display());
            started(q.execute("migrate", Some(json!({ "uri": uri }))).await)?;
        }
        self.follow_ram(id, Some(progress)).await?;
        Ok(storage::sync(ram).await?)
    }

    /// Instantánea con la RAM. La VM se para mientras se escribe, y al final sigue en marcha.
    pub(crate) async fn take_ram_snapshot(
        &self,
        now: &InstanceSpec,
        name: &str,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        if !is_snapshot_name(name) {
            bail!("nombre de instantánea no válido");
        }
        let id = now.id;
        let booted = self.ready_to_save(now).await?;
        let taken = async {
            // Primero los discos: al acabar de migrar, QEMU ya no deja tocarlos.
            self.qmp_cmd(id, "stop").await?;
            self.snapshot_live(id, name, true).await?;
            let dir = storage::snapshot_state_dir(&self.vm_dir(id), name);
            self.dump_ram(id, &dir.join(RAM), &progress).await?;
            write_synced(&dir.join(SAVED), &serde_json::to_vec(&booted)?).await
        }
        .await;
        let back = self.undo_save(id).await;
        let sock = self.qga_sock(id);
        tokio::spawn(async move { qga::set_time(&sock).await });
        let r = match (taken, back) {
            (r, Ok(())) => r.context("la VM sigue en marcha, sin instantánea"),
            (Ok(()), Err(e)) => Err(e.context("no se pudo reanudar la VM")),
            (Err(e), Err(undo)) => Err(e.context(format!("no se pudo reanudar la VM: {undo:#}"))),
        };
        if r.is_err()
            && let Err(e) = self.snapshot(id, SnapshotOp::Delete, name).await
        {
            tracing::error!(%id, "restos de la instantánea {name}: {e:#}");
        }
        r
    }

    /// Discos y RAM de la instantánea: la VM, apagada, queda hibernada en aquel momento.
    pub(crate) async fn revert_ram_snapshot(
        &self,
        now: &InstanceSpec,
        name: &str,
    ) -> anyhow::Result<()> {
        if !is_snapshot_name(name) {
            bail!("nombre de instantánea no válido");
        }
        let id = now.id;
        if systemd::is_active(id).await? || self.has_saved_ram(id).await? {
            bail!("apaga la VM antes de volver a una instantánea");
        }
        let from = storage::snapshot_state_dir(&self.vm_dir(id), name);
        let saved = tokio::fs::read(from.join(SAVED))
            .await
            .context("la instantánea no tiene la memoria de la VM")?;
        let saved: Booted = serde_json::from_slice(&saved)?;
        let (max_vcpus, max_memory_mb) = (saved.max_vcpus, saved.max_memory_mb);
        if !saved.fits(now) {
            return Err(StaleRam.into());
        }
        storage::snapshot(&self.data_dir, id, SnapshotOp::Revert, name).await?;
        self.drop_saved_ram(id).await?;
        // Nadie reescribe el fichero: al reanudar la VM solo se borra este nombre.
        tokio::fs::hard_link(from.join(RAM), self.saved_file(id, RAM)).await?;
        let booted = Booted {
            spec: now.clone(),
            max_vcpus,
            max_memory_mb,
        };
        write_synced(&self.saved_file(id, SAVED), &serde_json::to_vec(&booted)?).await
    }

    /// Instantáneas con RAM que cortó un reinicio o un apagón.
    async fn partial_snapshots(&self, id: Uuid) -> anyhow::Result<Vec<String>> {
        let mut dir = match tokio::fs::read_dir(self.vm_dir(id).join(storage::SNAPSHOTS_DIR)).await
        {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            dir => dir?,
        };
        let mut names = vec![];
        while let Some(entry) = dir.next_entry().await? {
            let path = entry.path();
            if tokio::fs::try_exists(path.join(RAM)).await?
                && !tokio::fs::try_exists(path.join(SAVED)).await?
            {
                names.extend(entry.file_name().into_string());
            }
        }
        Ok(names)
    }

    pub(crate) async fn drop_partial_snapshots(&self, id: Uuid) -> anyhow::Result<()> {
        for name in self.partial_snapshots(id).await? {
            tracing::warn!(%id, "se borra la instantánea {name}, que quedó a medias");
            self.snapshot(id, SnapshotOp::Delete, &name).await?;
        }
        Ok(())
    }

    /// La VM sigue donde estaba, sin RAM guardada.
    async fn undo_save(&self, id: Uuid) -> anyhow::Result<()> {
        let _ = self.qmp_cmd(id, "migrate_cancel").await;
        for _ in 0..50 {
            let st = self.migration_status(id).await?;
            if matches!(
                st.status.as_str(),
                "none" | "completed" | "failed" | "cancelled"
            ) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let args = json!({ "max-bandwidth": DEFAULT_BANDWIDTH });
        let mut q = self.qmp(id).await?;
        let _ = q.execute("migrate-set-parameters", Some(args)).await;
        drop(q);
        self.resume(id).await
    }

    /// Espera a que QEMU acabe de escribir o de leer la RAM.
    async fn follow_ram(
        &self,
        id: Uuid,
        progress: Option<&mpsc::Sender<Progress>>,
    ) -> anyhow::Result<()> {
        let follow = async {
            let mut last = None;
            loop {
                match self.migration_status(id).await {
                    Ok(st) => match st.status.as_str() {
                        "completed" => return Ok(()),
                        "failed" | "cancelled" => {
                            bail!("QEMU: {}", st.error.unwrap_or(st.status))
                        }
                        _ => {
                            let pct = st.transferred.saturating_mul(100).checked_div(st.total);
                            let pct = pct.map(|p| p.min(99) as u8);
                            if let (Some(tx), Some(p)) = (progress, pct)
                                && last != pct
                            {
                                let _ = tx.send(Progress::Percent(p)).await;
                                last = pct;
                            }
                        }
                    },
                    // Con la RAM a medias QEMU puede tardar en contestar; si ha terminado, no.
                    Err(e) => {
                        if !systemd::is_active(id).await? {
                            let log = systemd::last_log(&nidal_common::unit_name(id)).await;
                            bail!("QEMU terminó: {log}");
                        }
                        tracing::debug!(%id, "QEMU no contesta: {e:#}");
                    }
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        };
        tokio::time::timeout(LIMIT, follow)
            .await
            .context("QEMU no acabó en una hora")?
    }

    pub(crate) async fn load_ram(&self, id: Uuid) -> anyhow::Result<()> {
        if systemd::is_active(id).await? {
            bail!("la instancia {id} ya está en ejecución");
        }
        if !self.has_saved_ram(id).await? {
            bail!("la VM no está hibernada");
        }
        let saved = tokio::fs::read(self.saved_file(id, SAVED)).await?;
        let booted: Booted = serde_json::from_slice(&saved)?;
        let r = async {
            let limits = Some((booted.max_vcpus, booted.max_memory_mb));
            self.do_start(&booted.spec, true, limits).await?;
            let uri = format!("file:{}", self.saved_file(id, RAM).display());
            let args = json!({ "uri": uri });
            let mut q = self.qmp(id).await?;
            started(q.execute("migrate-incoming", Some(args)).await)?;
            drop(q);
            self.follow_ram(id, None).await?;
            self.resume(id).await
        }
        .await;
        if let Err(e) = r {
            let _ = self.destroy(id).await;
            return Err(e.context("no se pudo recuperar la memoria guardada de la VM"));
        }
        // El reloj del invitado se quedó en la hora a la que hibernó.
        let sock = self.qga_sock(id);
        tokio::spawn(async move { qga::set_time(&sock).await });
        Ok(())
    }

    /// Lo que un reinicio del agente dejó a medias: con la RAM entera, la VM queda hibernada; si no,
    /// sigue en marcha.
    pub(crate) async fn settle_hibernations(&self) -> anyhow::Result<()> {
        for id in systemd::list_active().await? {
            let r = async {
                if self.has_saved_ram(id).await? {
                    self.destroy(id).await
                } else {
                    if tokio::fs::try_exists(self.saved_file(id, RAM)).await?
                        || !self.partial_snapshots(id).await?.is_empty()
                    {
                        self.undo_save(id).await?;
                    }
                    self.drop_partial_snapshots(id).await
                }
            };
            if let Err(e) = r.await {
                tracing::error!(%id, "hibernación a medias: {e:#}");
            }
        }
        Ok(())
    }
}

/// QEMU puede empezar antes de contestar y no hacerlo a tiempo: ya se verá si acaba.
fn started(r: Result<serde_json::Value, QmpError>) -> Result<(), QmpError> {
    match r {
        Ok(_) | Err(QmpError::Timeout(_)) => Ok(()),
        Err(e) => Err(e),
    }
}
