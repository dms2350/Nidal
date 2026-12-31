//! Apagado de las VMs con el host (docs/fase48-plan.md, D12 a D16).
//!
//! Lo lanza `nidal-guests.service` al parar, con `nidal-server` ya parado y antes de que systemd corte
//! los QEMU.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use anyhow::bail;
use futures_util::future::join_all;
use nidal_common::{NodeApi, ObservedState, StopPlan};
use uuid::Uuid;

use crate::{Agent, qga, remote, storage, systemd};

/// En el directorio de ejecución de la VM.
const PLAN: &str = "stop.json";
/// Lo que se da a QEMU para cerrar los discos cuando se corta la VM.
const QUIT_WAIT: Duration = Duration::from_secs(5);

impl Agent {
    pub(crate) async fn write_stop_plan(&self, id: Uuid, plan: StopPlan) -> anyhow::Result<()> {
        let path = self.vm_run_dir(id).join(PLAN);
        let r = tokio::fs::write(path, serde_json::to_vec(&plan)?).await;
        Ok(storage::ignore_missing(r)?)
    }

    /// Sin fichero (la encendió una versión anterior), el de una VM nueva.
    async fn stop_plan(&self, id: Uuid) -> StopPlan {
        tokio::fs::read(self.vm_run_dir(id).join(PLAN))
            .await
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Apaga las VMs del nodo si el host se está apagando. Si no (al actualizar Nidal, o si alguien
    /// para la unidad a mano), no toca nada.
    pub async fn stop_guests(&self) -> anyhow::Result<()> {
        if !systemd::host_stopping().await {
            return Ok(());
        }
        qga::thaw_leftovers(&self.run_dir);
        self.stop_in_order(remote::fence_deadline(&self.run_dir))
            .await
    }

    /// Al revés que al arrancar: primero las de número mayor; las del mismo, a la vez. `fence`: cuándo
    /// tienen que estar muertas las de alta disponibilidad, porque otro nodo las encenderá; esas no
    /// esperan a nadie.
    async fn stop_in_order(&self, fence: Option<Instant>) -> anyhow::Result<()> {
        let mut live = systemd::list_active().await?;
        let mut ha = Vec::new();
        if fence.is_some() {
            ha = self.ha_marked(live.clone());
            live.retain(|id| !ha.contains(id));
        }
        let mut groups = BTreeMap::<u32, Vec<Uuid>>::new();
        for id in live {
            let order = self.stop_plan(id).await.order;
            groups.entry(order).or_default().push(id);
        }
        let in_order = async {
            for ids in groups.into_values().rev() {
                join_all(ids.into_iter().map(|id| self.stop_guest(id, None))).await;
            }
        };
        let fenced = join_all(ha.into_iter().map(|id| self.stop_guest(id, fence)));
        tokio::join!(in_order, fenced);
        Ok(())
    }

    async fn stop_guest(&self, id: Uuid, fence: Option<Instant>) {
        let mut limit = Duration::from_secs(self.stop_plan(id).await.secs.into());
        if let Some(at) = fence {
            limit = limit.min(at.saturating_duration_since(Instant::now() + QUIT_WAIT));
        }
        tracing::info!(%id, "apagando la VM con el host: {} s de plazo", limit.as_secs());
        let asked = async {
            // Una en pausa no atiende, y no se reanuda: si es el destino de una migración, dos QEMU
            // escribirían en los mismos discos.
            let state = self.observe(id).await?;
            if state != ObservedState::Running {
                bail!("está en {state:?}");
            }
            self.shutdown(id, limit).await
        };
        let Err(e) = asked.await else {
            return tracing::info!(%id, "VM apagada");
        };
        tracing::warn!(%id, "se corta la VM: {e:#}");
        if self.is_container(id) {
            // Aquí no se puede esperar a que systemd pare unidades: lo hace él justo después.
            systemd::kill(id).await;
        }
        let _ = self.qmp_cmd(id, "quit").await;
        // Nada de `systemctl stop`: esperaría a que acabe la unidad que ejecuta esto. Lo que siga vivo
        // lo para systemd justo después, salvo lo que otro nodo está a punto de encender.
        let off = systemd::wait_inactive(id, QUIT_WAIT).await.unwrap_or(false);
        if !off && fence.is_some() {
            systemd::kill(id).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_stop_plan_lives_with_the_running_vm() {
        let dir = tempfile::tempdir().unwrap();
        let agent = Agent::new(dir.path().join("data"), dir.path().join("run"));
        let id = Uuid::new_v4();
        let plan = StopPlan {
            order: 3,
            secs: 120,
        };
        agent.write_stop_plan(id, plan).await.unwrap();
        assert_eq!(agent.stop_plan(id).await, StopPlan::default(), "apagada");
        std::fs::create_dir_all(agent.vm_run_dir(id)).unwrap();
        agent.write_stop_plan(id, plan).await.unwrap();
        assert_eq!(agent.stop_plan(id).await, plan);
        std::fs::write(agent.vm_run_dir(id).join(PLAN), b"{").unwrap();
        assert_eq!(agent.stop_plan(id).await, StopPlan::default(), "a medias");
    }
}
