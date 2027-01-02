//! El instalador de Windows pide «Press any key to boot from CD or DVD» y caduca a los pocos segundos,
//! antes de que dé tiempo a abrir la consola. Nidal pulsa esa tecla, solo en el primer encendido de una
//! VM creada desde una ISO de Windows y con el disco vacío: más tarde volvería a empezar el instalador.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::qmp::{Qmp, QmpError};
use crate::storage;

/// En la carpeta de la VM, desde que se crea hasta que se enciende.
const MARK: &str = "first-boot";
/// Con TPM y Secure Boot, en un equipo lento, el firmware tarda en llegar al CD.
const MAX_WAIT: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_millis(500);
/// El firmware y el aviso leen unos pocos MB del CD; al pasar de aquí, el instalador ya se está cargando
/// y una tecla más podría llegarle a él.
const LOADING: u64 = 16 << 20;

/// Al crear una VM desde una ISO de Windows.
pub async fn mark(dir: &Path) -> std::io::Result<()> {
    tokio::fs::write(dir.join(MARK), b"").await
}

/// Con la VM recién encendida: pulsa la tecla en segundo plano, si le toca.
pub async fn after_start(id: Uuid, dir: &Path, qmp: PathBuf) -> anyhow::Result<()> {
    match tokio::fs::remove_file(dir.join(MARK)).await {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        r => r?,
    }
    // Antes de encenderla, pudo recibir un disco con datos.
    if !storage::is_blank(&dir.join("disk0.qcow2")).await? {
        return Ok(());
    }
    tokio::spawn(async move {
        match tokio::time::timeout(MAX_WAIT, press(&qmp)).await {
            Ok(Ok(())) => tracing::info!(%id, "el instalador de Windows arranca desde el CD"),
            Ok(Err(e)) => tracing::warn!(%id, "pulsar la tecla para arrancar desde el CD: {e}"),
            Err(_) => tracing::warn!(%id, "la VM no ha arrancado desde el CD"),
        }
    });
    Ok(())
}

/// Hasta que se carga lo que hay en el CD. Una conexión por vuelta: QEMU atiende a una sola a la vez.
async fn press(sock: &Path) -> Result<(), QmpError> {
    loop {
        let mut qmp = Qmp::connect_unix(sock).await?;
        if cd_read(&qmp.execute("query-blockstats", None).await?) > LOADING {
            return Ok(());
        }
        // Una letra: Escape e Intro hacen algo en el firmware, y el espacio, en el arranque de Windows.
        let key = json!({ "keys": [{ "type": "qcode", "data": "a" }] });
        qmp.execute("send-key", Some(key)).await?;
        drop(qmp);
        tokio::time::sleep(EVERY).await;
    }
}

fn cd_read(stats: &Value) -> u64 {
    let drives = stats.as_array().into_iter().flatten();
    let mut cd = drives.filter(|d| d["device"] == "cd0");
    cd.next()
        .and_then(|d| d["stats"]["rd_bytes"].as_u64())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// Un QEMU de mentira: el CD empieza a leerse de verdad a la tercera vuelta.
    #[tokio::test]
    async fn it_stops_when_the_installer_loads() {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("qmp.sock");
        let server = tokio::net::UnixListener::bind(&sock).unwrap();
        let qemu = tokio::spawn(async move {
            let mut keys = 0;
            for read in [0, 2 << 20, 400 << 20] {
                let (conn, _) = server.accept().await.unwrap();
                let mut conn = BufReader::new(conn);
                conn.write_all(b"{\"QMP\":{}}\n").await.unwrap();
                let mut line = String::new();
                while conn.read_line(&mut line).await.unwrap() > 0 {
                    let order: Value = serde_json::from_str(&line).unwrap();
                    line.clear();
                    keys += u32::from(order["execute"] == "send-key");
                    let stats = json!([{ "device": "disk0", "stats": { "rd_bytes": 1u64 << 40 } },
                        { "device": "cd0", "stats": { "rd_bytes": read } }]);
                    let reply = json!({ "return": stats, "id": order["id"] });
                    conn.write_all(format!("{reply}\n").as_bytes())
                        .await
                        .unwrap();
                }
            }
            keys
        });
        press(&sock).await.unwrap();
        assert_eq!(qemu.await.unwrap(), 2);
    }

    #[tokio::test]
    async fn only_the_first_start_with_an_empty_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, id) = (tmp.path(), Uuid::nil());
        let start = || after_start(id, dir, dir.join("no.sock"));
        // Sin marca no mira ni el disco, que aquí no existe.
        start().await.unwrap();
        mark(dir).await.unwrap();
        assert!(start().await.is_err());
        // La marca vale para un encendido, salga como salga.
        start().await.unwrap();
    }
}
