//! Binario single-node: plano de control + agente (+ Web UI embebida en la Fase 2).

mod tls;
mod web;

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum_server::Handle;
use axum_server::tls_rustls::RustlsConfig;
use clap::Parser;
use nidal_agent::Agent;
use nidal_control::{AppState, Limits, auth, db, metrics, reconcile};
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(version, about = "Servidor Nidal (control + agente)")]
struct Config {
    /// Directorio de datos: base de datos, TLS, imágenes e instancias.
    #[arg(long, env = "NIDAL_DATA_DIR", default_value = "/var/lib/nidal")]
    data_dir: PathBuf,
    /// Directorio de ejecución: sockets QMP y serie. Debe estar en tmpfs o ext4.
    #[arg(long, env = "NIDAL_RUN_DIR", default_value = "/run/nidal")]
    run_dir: PathBuf,
    /// Dirección de escucha.
    #[arg(long, env = "NIDAL_LISTEN", default_value = "0.0.0.0:8443")]
    listen: SocketAddr,
    /// SAN adicional del certificado TLS (repetible).
    #[arg(long, env = "NIDAL_TLS_SAN", value_delimiter = ',')]
    tls_san: Vec<String>,
    /// Servidores DNS que reciben las VMs.
    #[arg(
        long,
        env = "NIDAL_VM_DNS",
        value_delimiter = ',',
        default_value = "1.1.1.1,9.9.9.9"
    )]
    vm_dns: Vec<IpAddr>,
    /// Tamaño máximo de una ISO subida o descargada, en GiB.
    #[arg(long, env = "NIDAL_MAX_ISO_GB", default_value_t = 16, value_parser = clap::value_parser!(u64).range(1..=1024))]
    max_iso_gb: u64,
    /// Permite descargar ISOs desde redes privadas (desactivado: protege de SSRF).
    #[arg(long, env = "NIDAL_ALLOW_PRIVATE_DOWNLOADS")]
    allow_private_downloads: bool,
    /// Imprime la especificación OpenAPI y sale (no toca la base de datos ni exige root).
    #[arg(long)]
    print_openapi: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::parse();
    if cfg.print_openapi {
        println!(
            "{}",
            serde_json::to_string_pretty(&nidal_control::openapi())?
        );
        return Ok(());
    }
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    std::fs::create_dir_all(&cfg.data_dir)
        .with_context(|| format!("no se pudo crear {}", cfg.data_dir.display()))?;
    info!(?cfg, "configuración efectiva");

    let pool = db::connect(&cfg.data_dir.join("nidal.db")).await?;
    auth::bootstrap_admin(&pool, std::env::var("NIDAL_ADMIN_PASSWORD").ok()).await?;

    std::fs::create_dir_all(&cfg.run_dir).with_context(|| {
        format!(
            "no se pudo crear {} (¿se ejecuta como root?)",
            cfg.run_dir.display()
        )
    })?;
    let node = Arc::new(Agent::new(cfg.data_dir.clone(), cfg.run_dir.clone()));
    // Un reinicio corta las subidas y descargas: se borran sus parciales antes de reconciliar.
    node.cleanup_partials().await?;
    let dns = cfg.vm_dns.iter().map(ToString::to_string).collect();
    let mut state = AppState::new(pool, node, dns);
    state.limits = Limits {
        max_iso_bytes: cfg.max_iso_gb << 30,
        allow_private_downloads: cfg.allow_private_downloads,
    };

    // Crea el bridge y el NAT, sincroniza imágenes y arranca las VMs que deben estar encendidas.
    reconcile::reconcile(&state, true).await.map_err(|e| {
        anyhow::anyhow!(
            "falló la preparación del nodo (¿se ejecuta como root, con KVM y systemd?): {e:?}"
        )
    })?;
    reconcile::spawn_periodic(state.clone());
    metrics::spawn_collector(state.clone());

    let files = tls::ensure_tls(&cfg.data_dir, &cfg.tls_san)?;
    let tls = RustlsConfig::from_config(std::sync::Arc::new(tls::server_config(&files)?));

    let handle = Handle::new();
    tokio::spawn({
        let handle = handle.clone();
        async move {
            shutdown_signal().await;
            handle.graceful_shutdown(Some(Duration::from_secs(10)));
        }
    });

    info!("nidal-server escuchando en https://{}", cfg.listen);
    axum_server::bind_rustls(cfg.listen, tls)
        .handle(handle)
        .serve(
            nidal_control::router(state)
                .fallback(web::serve)
                .into_make_service(),
        )
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut term) = signal(SignalKind::terminate()) else {
        let _ = tokio::signal::ctrl_c().await;
        return;
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let c = Config::try_parse_from(["nidal-server"]).unwrap();
        assert_eq!(c.listen.port(), 8443);
        assert_eq!(c.vm_dns.len(), 2);
        assert_eq!(c.max_iso_gb, 16);
        assert!(!c.allow_private_downloads && !c.print_openapi);
        let c = Config::try_parse_from([
            "nidal-server",
            "--tls-san",
            "a.example",
            "--tls-san",
            "b.example",
        ])
        .unwrap();
        assert_eq!(c.tls_san, ["a.example", "b.example"]);
        assert!(Config::try_parse_from(["nidal-server", "--vm-dns", "nope"]).is_err());
        assert!(Config::try_parse_from(["nidal-server", "--max-iso-gb", "0"]).is_err());
    }
}
