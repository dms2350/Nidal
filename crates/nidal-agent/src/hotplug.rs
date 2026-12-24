//! Cambios de recursos con la VM en marcha, por QMP: vCPU (`device_add` de las CPUs que QEMU
//! ofrece hasta `maxcpus`), RAM (`pc-dimm` en las ranuras de `-m slots=`) y disco
//! (`block_resize`). Solo se aumenta: reducir exige apagar la VM. Los discos de datos virtio
//! y las tarjetas de red adicionales también se conectan y se quitan (`device_add` y `device_del` en
//! su puerto PCIe).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, bail};
use nidal_common::{DiskOptions, ExtraNic};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::qmp::Qmp;

/// Ranuras de RAM: cada ampliación en caliente ocupa una.
pub const MEM_SLOTS: u32 = 8;
pub use nidal_common::MEM_STEP_MB;
/// Sin remapeo de interrupciones, más de 255 vCPU no arrancan; 64 basta para un nodo pequeño.
const MAX_VCPUS: u32 = 64;

const LINK_DOWN: Duration = Duration::from_secs(2);

const RESTART_HINT: &str =
    "si la VM arrancó con una versión de Nidal anterior a la 0.2.5, apágala y enciéndela una vez";

/// `-smp N,maxcpus=M`: M son las CPUs del host (tope 64), nunca menos que N.
pub fn max_vcpus(vcpus: u32, host_cpus: u32) -> u32 {
    host_cpus.min(MAX_VCPUS).max(vcpus)
}

/// `-m N,maxmem=M`: M es la RAM del host, en múltiplos de 128 MiB, nunca menos que N.
pub fn max_memory_mb(memory_mb: u32, host_mb: u64) -> u32 {
    let host = u32::try_from(host_mb).unwrap_or(u32::MAX) / MEM_STEP_MB * MEM_STEP_MB;
    host.max(memory_mb)
}

/// Argumentos de `device_add` para las `n` primeras CPUs libres de `query-hotpluggable-cpus`.
pub fn cpus_to_plug(hotpluggable: &Value, n: usize) -> anyhow::Result<Vec<Value>> {
    let mut free: Vec<&Value> = hotpluggable
        .as_array()
        .context("query-hotpluggable-cpus no devolvió una lista")?
        .iter()
        .filter(|c| c.get("qom-path").is_none())
        .collect();
    if free.len() < n {
        bail!(
            "esta VM solo admite {} vCPU más en caliente; {RESTART_HINT}",
            free.len()
        );
    }
    // QEMU las lista de la última a la primera: se enchufan en orden.
    let key = |c: &Value| {
        ["socket-id", "die-id", "core-id", "thread-id"].map(|k| c["props"][k].as_u64().unwrap_or(0))
    };
    free.sort_by_key(|c| key(c));
    free.into_iter()
        .take(n)
        .map(|c| {
            let driver = c["type"].as_str().context("CPU sin tipo")?;
            let mut args: Map<String, Value> =
                c["props"].as_object().context("CPU sin props")?.clone();
            let [s, d, co, t] = key(c);
            args.insert("driver".into(), driver.into());
            args.insert("id".into(), format!("vcpu-s{s}-d{d}-c{co}-t{t}").into());
            Ok(Value::Object(args))
        })
        .collect()
}

/// Agranda el disco `disk<slot>`. `block_resize` también sabe reducir, y eso perdería datos.
pub async fn grow_disk<S: AsyncRead + AsyncWrite + Unpin>(
    qmp: &mut Qmp<S>,
    slot: u8,
    size_gb: u32,
) -> anyhow::Result<()> {
    let (device, size) = (format!("disk{slot}"), u64::from(size_gb) << 30);
    let blocks = qmp.execute("query-block", None).await?;
    let now = blocks
        .as_array()
        .and_then(|b| b.iter().find(|d| d["device"] == device.as_str()))
        .and_then(|d| d["inserted"]["image"]["virtual-size"].as_u64())
        .with_context(|| format!("la VM no tiene el disco {slot}"))?;
    if size < now {
        bail!("el disco {slot} solo puede crecer");
    }
    qmp.execute(
        "block_resize",
        Some(json!({ "device": device, "size": size })),
    )
    .await
    .context("no se pudo agrandar el disco en caliente")?;
    Ok(())
}

/// Pone al disco `slot` los límites de `o`; los que no tenga, los quita.
pub async fn limit_disk<S: AsyncRead + AsyncWrite + Unpin>(
    qmp: &mut Qmp<S>,
    slot: u8,
    o: &DiskOptions,
) -> anyhow::Result<()> {
    let bytes = |mb: Option<u32>| u64::from(mb.unwrap_or(0)) * 1_000_000;
    let args = json!({
        "device": format!("disk{slot}"), "bps": 0, "iops": 0,
        "bps_rd": bytes(o.read_mbps), "bps_wr": bytes(o.write_mbps),
        "iops_rd": o.read_iops.unwrap_or(0), "iops_wr": o.write_iops.unwrap_or(0),
    });
    qmp.execute("block_set_io_throttle", Some(args)).await?;
    Ok(())
}

/// Conecta el disco de datos `slot`, ya creado, en su puerto PCIe. Si falla, QEMU suelta el fichero.
pub async fn plug_disk<S: AsyncRead + AsyncWrite + Unpin>(
    qmp: &mut Qmp<S>,
    slot: u8,
    path: &Path,
) -> anyhow::Result<()> {
    let (disk, io) = (format!("disk{slot}"), format!("io{slot}"));
    // El hilo de un disco quitado antes sigue ahí.
    let _ = qmp.execute("object-del", Some(json!({ "id": io }))).await;
    qmp.execute(
        "object-add",
        Some(json!({ "qom-type": "iothread", "id": io })),
    )
    .await?;
    // `drive_add` y no `blockdev-add`: la unidad se llama como las del arranque y QEMU la cierra al
    // quitar el disco. Solo existe en HMP, que entiende las comillas y escapes de JSON.
    let drive = Value::from(crate::qemu::data_drive(
        slot,
        path,
        &DiskOptions::default(),
    )?);
    let out = hmp(qmp, &format!("drive_add 0 {drive}")).await?;
    if out.trim() != "OK" {
        bail!("no se pudo abrir el disco nuevo: {}", out.trim());
    }
    let device = json!({
        "driver": "virtio-blk-pci", "id": format!("data{slot}"), "bus": format!("hp{slot}"),
        "drive": disk, "iothread": io,
    });
    if let Err(e) = qmp.execute("device_add", Some(device)).await {
        let _ = hmp(qmp, &format!("drive_del {disk}")).await;
        bail!(
            "no se pudo conectar el disco en caliente ({e}); si la VM arrancó con una versión de Nidal anterior a la 0.20, apágala y enciéndela una vez"
        );
    }
    Ok(())
}

pub async fn hmp<S: AsyncRead + AsyncWrite + Unpin>(
    qmp: &mut Qmp<S>,
    line: &str,
) -> anyhow::Result<String> {
    let args = json!({ "command-line": line });
    let out = qmp.execute("human-monitor-command", Some(args)).await?;
    Ok(out.as_str().unwrap_or_default().to_owned())
}

/// ¿Sigue QEMU con el disco de datos `slot`? Error si no está en un puerto que admita quitarlo.
pub fn disk_plugged(blocks: &Value, slot: u8) -> anyhow::Result<bool> {
    let device = format!("disk{slot}");
    let Some(disk) = blocks
        .as_array()
        .context("query-block no devolvió una lista")?
        .iter()
        .find(|d| d["device"] == device.as_str())
    else {
        return Ok(false);
    };
    // `qdev` es el `id` del dispositivo o, si no tiene, su ruta.
    if disk["qdev"]
        .as_str()
        .is_some_and(|q| !q.contains(&format!("data{slot}")))
    {
        bail!("el disco {slot} no se puede quitar en caliente: apaga la VM");
    }
    Ok(true)
}

/// Conecta una tarjeta de red adicional en su puerto PCIe, con su tap ya en el bridge. Si falla,
/// QEMU cierra el tap y este desaparece.
pub async fn plug_nic<S: AsyncRead + AsyncWrite + Unpin>(
    qmp: &mut Qmp<S>,
    nic: &ExtraNic,
    tap: &str,
) -> anyhow::Result<()> {
    let (slot, netdev) = (nic.slot, format!("net{}", nic.slot));
    let backend = json!({
        "type": "tap", "id": netdev, "ifname": tap, "script": "no", "downscript": "no",
    });
    qmp.execute("netdev_add", Some(backend)).await?;
    let device = json!({
        "driver": crate::qemu::nic_device(nic.model), "id": format!("nic{slot}"),
        "bus": format!("np{slot}"), "netdev": netdev, "mac": nic.mac,
    });
    let r = async {
        crate::net::attach_tap(tap, &nic.bridge).await?;
        qmp.execute("device_add", Some(device)).await.map_err(|e| {
            anyhow::anyhow!(
                "no se pudo conectar la tarjeta en caliente ({e}); si la VM arrancó con una versión de Nidal anterior a la 0.21, apágala y enciéndela una vez"
            )
        })?;
        anyhow::Ok(())
    }
    .await;
    if r.is_err() {
        drop_netdev(qmp, slot).await;
    }
    r
}

/// Pasa la tarjeta `slot` a otro bridge, con el cable desconectado un momento para que el invitado
/// vuelva a pedir su IP; al acabar, el cable queda como diga `up`. Si falla, sigue en el bridge de antes.
pub async fn move_nic<S: AsyncRead + AsyncWrite + Unpin>(
    qmp: &mut Qmp<S>,
    slot: u8,
    tap: &str,
    bridge: &str,
    up: bool,
) -> anyhow::Result<()> {
    set_link(qmp, slot, false).await?;
    let moved = crate::net::attach_tap(tap, bridge).await;
    if up {
        // Si el cable vuelve antes de que el invitado mire, no nota el cambio.
        tokio::time::sleep(LINK_DOWN).await;
        set_link(qmp, slot, true).await?;
    }
    Ok(moved?)
}

/// Conecta o desconecta el cable de la tarjeta `slot`.
pub async fn set_link<S: AsyncRead + AsyncWrite + Unpin>(
    qmp: &mut Qmp<S>,
    slot: u8,
    up: bool,
) -> anyhow::Result<()> {
    let args = json!({ "name": format!("net{slot}"), "up": up });
    qmp.execute("set_link", Some(args)).await?;
    Ok(())
}

/// Cierra el tap de una tarjeta que ya no está; si no existe, nada que hacer.
pub async fn drop_netdev<S: AsyncRead + AsyncWrite + Unpin>(qmp: &mut Qmp<S>, slot: u8) {
    let args = json!({ "id": format!("net{slot}") });
    let _ = qmp.execute("netdev_del", Some(args)).await;
}

/// ¿Sigue el invitado con la tarjeta `slot`? `info` es la respuesta de `info network`: cada tarjeta
/// en una línea y, debajo, ` \ netN: …`. Error si no está en un puerto que admita quitarla.
pub fn nic_plugged(info: &str, slot: u8) -> anyhow::Result<bool> {
    let backend = format!("\\ net{slot}:");
    let mut nic = "";
    for line in info.lines() {
        if line.trim_start().starts_with(&backend) {
            if !nic.starts_with(&format!("nic{slot}:")) {
                bail!("la tarjeta {slot} no se puede quitar en caliente: apaga la VM");
            }
            return Ok(true);
        }
        nic = line;
    }
    Ok(false)
}

pub async fn apply<S: AsyncRead + AsyncWrite + Unpin>(
    qmp: &mut Qmp<S>,
    vcpus: Option<u32>,
    memory_mb: Option<u32>,
    disk_gb: Option<u32>,
) -> anyhow::Result<()> {
    if let Some(gb) = disk_gb {
        grow_disk(qmp, 0, gb).await?;
    }
    if let Some(want) = vcpus {
        let now = qmp.execute("query-cpus-fast", None).await?;
        let now = now.as_array().map_or(0, Vec::len);
        let want = want as usize;
        if want > now {
            let free = qmp.execute("query-hotpluggable-cpus", None).await?;
            for args in cpus_to_plug(&free, want - now)? {
                qmp.execute("device_add", Some(args))
                    .await
                    .context("no se pudo añadir la vCPU")?;
            }
        }
    }
    if let Some(want) = memory_mb {
        let sum = qmp.execute("query-memory-size-summary", None).await?;
        let now =
            sum["base-memory"].as_u64().unwrap_or(0) + sum["plugged-memory"].as_u64().unwrap_or(0);
        let want = u64::from(want) << 20;
        if want > now {
            let delta = want - now;
            if delta % (u64::from(MEM_STEP_MB) << 20) != 0 {
                bail!("con la VM encendida la RAM crece en múltiplos de {MEM_STEP_MB} MiB");
            }
            let used = qmp.execute("query-memory-devices", None).await?;
            let k = used.as_array().map_or(0, Vec::len);
            if k >= MEM_SLOTS as usize {
                bail!(
                    "la VM ya usó sus {MEM_SLOTS} ampliaciones de RAM en caliente; apágala y enciéndela para asignar más"
                );
            }
            qmp.execute(
                "object-add",
                Some(json!({ "qom-type": "memory-backend-ram", "id": format!("mem{k}"), "size": delta })),
            )
            .await
            .context("no se pudo reservar la RAM nueva")?;
            if let Err(e) = qmp
                .execute(
                    "device_add",
                    Some(json!({ "driver": "pc-dimm", "id": format!("dimm{k}"), "memdev": format!("mem{k}") })),
                )
                .await
            {
                // Sin el módulo enchufado, la reserva sobra.
                let _ = qmp
                    .execute("object-del", Some(json!({ "id": format!("mem{k}") })))
                    .await;
                bail!("no se pudo añadir la RAM en caliente ({e}); supera el máximo con que arrancó la VM (la RAM del host) o {RESTART_HINT}");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maxima_never_below_current() {
        assert_eq!(max_vcpus(2, 8), 8);
        assert_eq!(max_vcpus(2, 256), 64);
        assert_eq!(max_vcpus(16, 8), 16);
        assert_eq!(max_memory_mb(1024, 7_950), 7_936);
        assert_eq!(max_memory_mb(16_384, 7_950), 16_384);
    }

    #[test]
    fn only_disks_on_their_own_port_can_be_unplugged() {
        let blocks = json!([
            { "device": "disk0", "qdev": "/machine/peripheral-anon/device[4]/virtio-backend" },
            { "device": "disk1", "qdev": "/machine/peripheral-anon/device[7]/virtio-backend" },
            { "device": "disk2", "qdev": "/machine/peripheral/data2/virtio-backend" }
        ]);
        assert!(disk_plugged(&blocks, 1).is_err());
        assert!(disk_plugged(&blocks, 2).unwrap());
        assert!(!disk_plugged(&blocks, 3).unwrap());
    }

    #[test]
    fn only_nics_on_their_own_port_can_be_unplugged() {
        let info = "virtio-net-pci.0: index=0,type=nic,model=virtio-net-pci,macaddr=52:54:00:00:00:01\r\n \\ net0: index=0,type=tap,ifname=nvx\r\n\
            vmxnet3.0: index=0,type=nic,model=vmxnet3,macaddr=52:54:00:00:01:01\r\n \\ net1: index=0,type=tap,ifname=nvx1\r\n\
            nic2: index=0,type=nic,model=e1000,macaddr=52:54:00:00:01:02\r\n \\ net2: index=0,type=tap,ifname=nvx2\r\n\
            net3: index=0,type=tap,ifname=nvx3\r\n";
        assert!(nic_plugged(info, 1).is_err());
        assert!(nic_plugged(info, 2).unwrap());
        assert!(!nic_plugged(info, 3).unwrap(), "solo queda su tap");
        assert!(!nic_plugged(info, 4).unwrap());
    }

    #[test]
    fn plugs_the_lowest_free_cpus() {
        let list = json!([
            { "type": "host-x86_64-cpu", "vcpus-count": 1, "props": { "socket-id": 0, "core-id": 3, "thread-id": 0 } },
            { "type": "host-x86_64-cpu", "vcpus-count": 1, "props": { "socket-id": 0, "core-id": 2, "thread-id": 0 } },
            { "type": "host-x86_64-cpu", "vcpus-count": 1, "props": { "socket-id": 0, "core-id": 1, "thread-id": 0 }, "qom-path": "/machine/unattached/device[1]" },
            { "type": "host-x86_64-cpu", "vcpus-count": 1, "props": { "socket-id": 0, "core-id": 0, "thread-id": 0 }, "qom-path": "/machine/unattached/device[0]" }
        ]);
        let args = cpus_to_plug(&list, 1).unwrap();
        assert_eq!(args.len(), 1);
        assert_eq!(args[0]["core-id"], 2);
        assert_eq!(args[0]["driver"], "host-x86_64-cpu");
        assert_eq!(args[0]["id"], "vcpu-s0-d0-c2-t0");
        let err = cpus_to_plug(&list, 3).unwrap_err().to_string();
        assert!(err.contains("solo admite 2"), "{err}");
    }
}
