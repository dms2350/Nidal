//! Hibernar: la RAM de la VM se guarda con sus discos y QEMU se apaga (docs/fase46-plan.md, D13 a D18).
//!
//! Es una migración a un fichero. `hibernate.json` se escribe lo último y se borra justo antes de que
//! la VM siga: mientras existe, los discos están como los dejó la RAM guardada. Reanudarla con unos
//! discos que han cambiado los corrompería.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use nidal_common::{InstanceSpec, NodeApi, Progress};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::qmp::QmpError;
use crate::{Agent, qga, storage, systemd};

const RAM: &str = "hibernate.ram";
const SAVED: &str = "hibernate.json";
/// En el directorio de ejecución: con qué arrancó QEMU.
const BOOTED: &str = "booted.json";
/// Lo que ocupa el estado de los dispositivos, además de la RAM.
const DEVICES_MB: u64 = 128;
const LIMIT: Duration = Duration::from_secs(3600);
/// El límite de QEMU por defecto (128 MiB/s) es para no llenar la red; aquí es un disco.
const FAST: u64 = 1 << 40;
const DEFAULT_BANDWIDTH: u64 = 128 << 20;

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
    fn saved_file(&self, id: Uuid, name: &str) -> PathBuf {
        storage::instance_dir(&self.data_dir, id).join(name)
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

    pub(crate) async fn save_ram(
        &self,
        now: &InstanceSpec,
        progress: mpsc::Sender<Progress>,
    ) -> anyhow::Result<()> {
        let id = now.id;
        if !systemd::is_active(id).await? {
            bail!("la VM no está en marcha");
        }
        let mut booted: Booted = match tokio::fs::read(self.vm_run_dir(id).join(BOOTED)).await {
            Ok(b) => serde_json::from_slice(&b)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
                "a la VM se le cambió el hardware en marcha, o arrancó con una versión anterior de Nidal: reiníciala para poder hibernarla"
            ),
            Err(e) => return Err(e.into()),
        };
        booted.follow(now);
        let dir = storage::instance_dir(&self.data_dir, id).canonicalize()?;
        let need = (u64::from(booted.spec.memory_mb) + DEVICES_MB) << 20;
        storage::ensure_space(&dir, need).await?;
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
        // Lleva todo lo que la VM tenía en memoria, también contraseñas: solo para root.
        tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&ram)
            .await?;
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
        storage::sync(&ram).await?;
        write_synced(&self.saved_file(id, SAVED), &serde_json::to_vec(booted)?).await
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
                } else if tokio::fs::try_exists(self.saved_file(id, RAM)).await? {
                    self.undo_save(id).await
                } else {
                    Ok(())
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
