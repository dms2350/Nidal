//! Actualización de Nidal desde el panel: descarga el `.deb` de la release de GitHub, lo comprueba
//! contra su `SHA256SUMS` y lo instala con apt en una unidad transitoria aparte.
//!
//! apt reinicia `nidal-server` al instalar el paquete: si apt corriera dentro del servicio, el
//! reinicio lo mataría a medias. En su propia unidad (`nidal-upgrade`) sobrevive al reinicio.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const DOWNLOAD_BASE: &str = "https://github.com/dms2350/Nidal/releases/download";
pub const UNIT: &str = "nidal-upgrade";
pub const SERVICE: &str = "nidal-upgrade.service";
/// Conserva los ficheros de configuración cambiados y espera a otro apt (el diario de Debian) en vez de fallar.
pub const APT_OPTIONS: [&str; 6] = [
    "-o",
    "Dpkg::Options::=--force-confdef",
    "-o",
    "Dpkg::Options::=--force-confold",
    "-o",
    "DPkg::Lock::Timeout=300",
];
/// El paquete pesa unos 8 MiB; el tope solo evita llenar el disco con una respuesta rara.
const MAX_DEB_BYTES: u64 = 256 << 20;
const MAX_SUMS_BYTES: usize = 64 << 10;

/// `0.2.7` si `v` es una versión `X.Y.Z` (solo dígitos): va en una URL y en un nombre de archivo.
fn checked_version(v: &str) -> Option<String> {
    let parts: Vec<&str> = v.split('.').collect();
    let ok = parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()));
    ok.then(|| v.to_owned())
}

pub fn deb_name(version: &str) -> String {
    format!("nidal_{version}-1_amd64.deb")
}

/// SHA-256 de `file` en un `SHA256SUMS` (formato de `sha256sum`).
fn expected_sha(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, name) = l.split_once(char::is_whitespace)?;
        let name = name.trim_start().trim_start_matches('*');
        (name == file && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

async fn installed_from_deb() -> bool {
    Command::new("dpkg-query")
        .args(["-W", "-f=${Status}", "nidal"])
        .output()
        .await
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("install ok installed"))
}

async fn unit_active() -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", &format!("{UNIT}.service")])
        .status()
        .await
        .is_ok_and(|s| s.success())
}

/// Descarga a `dest` comprobando tamaño y SHA-256.
async fn download_deb(
    client: &reqwest::Client,
    url: &str,
    sha: &str,
    dest: &Path,
) -> anyhow::Result<()> {
    let mut resp = client.get(url).send().await?.error_for_status()?;
    if resp.content_length().is_some_and(|n| n > MAX_DEB_BYTES) {
        bail!("el paquete es demasiado grande");
    }
    let partial = dest.with_extension("part");
    let mut file = tokio::fs::File::create(&partial).await?;
    let (mut hasher, mut total) = (Sha256::new(), 0u64);
    while let Some(chunk) = resp.chunk().await? {
        total += chunk.len() as u64;
        if total > MAX_DEB_BYTES {
            bail!("el paquete es demasiado grande");
        }
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.sync_all().await?;
    let got = crate::download::hex(&hasher.finalize());
    if got != sha {
        let _ = tokio::fs::remove_file(&partial).await;
        bail!("el paquete descargado no coincide con SHA256SUMS (esperado {sha}, obtenido {got})");
    }
    tokio::fs::rename(&partial, dest).await?;
    Ok(())
}

/// Una actualización a la vez: la segunda borraría el paquete que descarga la primera.
static STARTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Descarga y comprueba el paquete de `version`, y lanza su instalación en segundo plano.
/// Vuelve en cuanto apt arranca: el servicio se reiniciará solo con la versión nueva.
pub async fn start(data_dir: &Path, version: &str) -> anyhow::Result<()> {
    let version =
        checked_version(version).with_context(|| format!("versión no válida: {version}"))?;
    if std::env::consts::ARCH != "x86_64" {
        bail!("solo se publican paquetes para amd64");
    }
    if !installed_from_deb().await {
        bail!("Nidal no está instalado con el paquete .deb: actualízalo como lo instalaste");
    }
    let starting = STARTING.try_lock();
    if starting.is_err() || unit_active().await {
        bail!("ya hay una actualización en curso");
    }

    let mut client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .user_agent(format!("nidal/{}", nidal_common::VERSION));
    if let Some(p) = nidal_common::proxy() {
        let mut out = reqwest::Proxy::all(&p.address)?;
        if !p.username.is_empty() {
            out = out.basic_auth(&p.username, &p.password);
        }
        client = client.proxy(out);
    }
    let client = client.build()?;
    let base = format!("{DOWNLOAD_BASE}/v{version}");
    let sums = client
        .get(format!("{base}/SHA256SUMS"))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    if sums.len() > MAX_SUMS_BYTES {
        bail!("SHA256SUMS demasiado grande");
    }
    let deb = deb_name(&version);
    let sha = expected_sha(&String::from_utf8_lossy(&sums), &deb)
        .with_context(|| format!("{deb} no aparece en SHA256SUMS de la v{version}"))?;

    let dir: PathBuf = data_dir.join("updates");
    // Solo se guarda el último paquete descargado.
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::create_dir_all(&dir).await?;
    let path = dir.join(&deb);
    download_deb(&client, &format!("{base}/{deb}"), &sha, &path)
        .await
        .with_context(|| format!("no se pudo descargar {deb}"))?;

    // El camino y las opciones van como argumentos, nunca dentro del script: sin problemas de comillas.
    // apt-get update primero: una dependencia nueva del paquete puede no estar en las listas.
    let script = "apt-get update -q || true; exec apt-get install -y -q \"$@\"";
    let path_arg = path.to_str().context("ruta de datos no UTF-8")?;
    let out = Command::new("systemd-run")
        .args([
            &format!("--unit={UNIT}"),
            "--collect",
            "--quiet",
            "--description=Actualización de Nidal",
            "--setenv=DEBIAN_FRONTEND=noninteractive",
        ])
        .args(crate::updates::apt_env(data_dir))
        .args(["--", "/bin/sh", "-c", script, "sh", path_arg])
        .args(APT_OPTIONS)
        .output()
        .await
        .context("no se pudo ejecutar systemd-run")?;
    if !out.status.success() {
        bail!(
            "no se pudo lanzar la instalación: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    tracing::info!(version, "actualización lanzada en la unidad {UNIT}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_versions_are_accepted() {
        assert_eq!(checked_version("0.2.7").as_deref(), Some("0.2.7"));
        for bad in [
            "0.2",
            "0.2.7.1",
            "0.2.x",
            "../0.2.7",
            "0.2.7 ",
            "",
            "0..7",
            "1.2.3-rc1",
        ] {
            assert_eq!(checked_version(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn finds_the_deb_hash_in_sha256sums() {
        let h = "4d0852a58fb79dfdfcd14b3cebc2f681083b0070668db68ef2a7152e2379cf73";
        let d = "a".repeat(64);
        let sums =
            format!("{h}  nidal-0.2.6-amd64.iso\n{d}  nidal_0.2.6-1_amd64.deb\n{h} *other.deb\n");
        assert_eq!(expected_sha(&sums, "nidal_0.2.6-1_amd64.deb"), Some(d));
        assert_eq!(expected_sha(&sums, "other.deb"), Some(h.into()));
        assert_eq!(expected_sha(&sums, "nidal_0.2.7-1_amd64.deb"), None);
        assert_eq!(
            expected_sha("zz  nidal_0.2.6-1_amd64.deb", "nidal_0.2.6-1_amd64.deb"),
            None
        );
    }
}
