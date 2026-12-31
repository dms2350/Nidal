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
use nidal_control::api::join;
use nidal_control::{AppState, Limits, auth, db, metrics, reconcile};
use tracing::info;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::LookupSpan;

/// Líneas para journald: empiezan por `<N>`, su prioridad, para que `journalctl -p` las distinga.
struct Journal;

impl<S, N> FormatEvent<S, N> for Journal
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &tracing::Event<'_>,
    ) -> std::fmt::Result {
        let priority = match *event.metadata().level() {
            tracing::Level::ERROR => 3,
            tracing::Level::WARN => 4,
            tracing::Level::INFO => 6,
            _ => 7,
        };
        write!(writer, "<{priority}>")?;
        let plain = tracing_subscriber::fmt::format().without_time();
        plain.format_event(ctx, writer, event)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, clap::ValueEnum)]
enum Guard {
    /// Aplicar, esperar y deshacer.
    Run,
    /// Al arrancar el equipo.
    Boot,
}

#[derive(Debug, Clone, Copy, PartialEq, clap::ValueEnum)]
enum Recover {
    Undo,
    Dhcp,
}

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
    /// Bridge de la red física para la red `lan` (modo puente). Si no existe en el host, esa red
    /// no se ofrece. El instalador de la ISO crea `br0` sobre la interfaz elegida.
    #[arg(long, env = "NIDAL_LAN_BRIDGE", default_value = "br0")]
    lan_bridge: String,
    /// Consulta en GitHub si hay una versión nueva (página "Acerca de"); `false` no sale a Internet.
    #[arg(long, env = "NIDAL_UPDATE_CHECK", default_value_t = true, action = clap::ArgAction::Set)]
    update_check: bool,
    /// Tamaño máximo de una ISO subida o descargada, en GiB.
    #[arg(long, env = "NIDAL_MAX_ISO_GB", default_value_t = 16, value_parser = clap::value_parser!(u64).range(1..=1024))]
    max_iso_gb: u64,
    /// Tamaño máximo de un disco subido para importar (VMDK, OVA...), en GiB.
    #[arg(long, env = "NIDAL_MAX_IMPORT_GB", default_value_t = 256, value_parser = clap::value_parser!(u64).range(1..=16384))]
    max_import_gb: u64,
    /// Permite descargar ISOs desde redes privadas (desactivado: protege de SSRF).
    #[arg(long, env = "NIDAL_ALLOW_PRIVATE_DOWNLOADS")]
    allow_private_downloads: bool,
    /// URL que recibe un POST JSON cada vez que falla una tarea (descargas, copias...),
    /// un nodo secundario deja de responder o vuelve, o su watchdog no se puede usar.
    #[arg(long, env = "NIDAL_NOTIFY_WEBHOOK")]
    notify_webhook: Option<String>,
    /// Imprime la especificación OpenAPI y sale (no toca la base de datos ni exige root).
    #[arg(long)]
    print_openapi: bool,
    /// Crea la base de datos y el admin (con `NIDAL_ADMIN_PASSWORD`) y sale: sin red, sin TLS
    /// y sin tocar el directorio de ejecución. Lo usa el instalador de la ISO.
    #[arg(long)]
    init_only: bool,
    /// Quita el doble factor de un usuario y sale, para quien perdió el teléfono y las claves de recuperación.
    #[arg(long, value_name = "USUARIO")]
    remove_2fa: Option<String>,
    /// Apaga las VMs del nodo, si el host se está apagando, y sale. Lo usa nidal-guests.service.
    #[arg(long)]
    stop_guests: bool,
    /// Lo de los cambios de red y cortafuegos a prueba. Lo usan sus unidades de systemd.
    #[arg(long, value_enum, hide = true)]
    guard: Option<Guard>,
    /// Trabaja con el disco de un contenedor, dentro de su propia unidad. Lo usa el agente.
    #[arg(long, hide = true, value_name = "DISPOSITIVO")]
    container_setup: Option<PathBuf>,
    /// Recupera la red del equipo desde su pantalla y sale: vuelve a la de antes del último cambio hecho en la web o, con
    /// `dhcp`, deja br0 con la primera tarjeta con cable. Quita el cortafuegos del equipo.
    #[arg(long, value_enum, value_name = "CÓMO", num_args = 0..=1, default_missing_value = "undo")]
    recover_network: Option<Recover>,
    /// Nodo secundario: solo expone las llamadas del agente por mTLS, sin web ni base de datos.
    #[arg(long, env = "NIDAL_AGENT_ONLY", requires = "client_ca")]
    agent_only: bool,
    /// CA que firma los certificados de cliente aceptados en `--agent-only` (la del control).
    #[arg(long, env = "NIDAL_CLIENT_CA")]
    client_ca: Option<PathBuf>,
    /// Watchdog que reinicia este nodo secundario si no puede apagar a tiempo sus VMs HA
    /// (p. ej. `/dev/watchdog`).
    #[arg(long, env = "NIDAL_WATCHDOG")]
    watchdog: Option<PathBuf>,
}

/// Crea `data_dir` y la base de datos, y el admin si no hay usuarios.
async fn init_data(
    data_dir: &std::path::Path,
    password: Option<String>,
) -> anyhow::Result<sqlx::SqlitePool> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("no se pudo crear {}", data_dir.display()))?;
    let pool = db::connect(&data_dir.join("nidal.db")).await?;
    auth::bootstrap_admin(&pool, password).await?;
    Ok(pool)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut cfg = Config::parse();
    if cfg.print_openapi {
        println!(
            "{}",
            serde_json::to_string_pretty(&nidal_control::openapi())?
        );
        return Ok(());
    }
    if let Some(device) = &cfg.container_setup {
        return nidal_agent::ct_setup::main(device);
    }
    let log = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()));
    // journald ya pone la hora; los colores le hacen guardar cada línea como binario.
    if std::env::var_os("JOURNAL_STREAM").is_some() {
        log.with_ansi(false).event_format(Journal).init();
    } else {
        log.init();
    }
    if cfg.stop_guests {
        return Agent::new(cfg.data_dir, cfg.run_dir).stop_guests().await;
    }
    match cfg.guard {
        Some(Guard::Run) => return nidal_agent::guard::guard(&cfg.data_dir).await,
        Some(Guard::Boot) => return nidal_agent::guard::boot(&cfg.data_dir).await,
        None => {}
    }
    if let Some(how) = cfg.recover_network {
        let done = nidal_agent::guard::recover(&cfg.data_dir, how == Recover::Dhcp).await?;
        println!("{done}");
        return Ok(());
    }
    let _ = nidal_agent::hostfw::WEB_PORT.set(cfg.listen.port());
    if let Some(user) = &cfg.remove_2fa {
        let db_path = cfg.data_dir.join("nidal.db");
        anyhow::ensure!(db_path.exists(), "no existe {}", db_path.display());
        nidal_control::api::totp::remove_by_name(&db::connect(&db_path).await?, user).await?;
        println!("{user} vuelve a entrar solo con su contraseña");
        return Ok(());
    }
    // La URL del webhook suele llevar su clave dentro.
    let webhook = cfg.notify_webhook.take();
    info!(?cfg, webhook = webhook.is_some(), "configuración efectiva");
    cfg.notify_webhook = webhook;
    if cfg.agent_only {
        let files = tls::ensure_tls(&cfg.data_dir, &cfg.tls_san)?;
        return run_agent_only(&cfg, &files, cfg.client_ca.as_deref()).await;
    }
    if let Some(n) = join::joined(&cfg.data_dir) {
        info!("nodo de otro Nidal: sin web ni base de datos propias");
        let files = tls::TlsFiles {
            cert: n.cert,
            key: n.key,
        };
        return run_agent_only(&cfg, &files, Some(&n.control_ca)).await;
    }

    let pool = init_data(&cfg.data_dir, std::env::var("NIDAL_ADMIN_PASSWORD").ok()).await?;
    if cfg.init_only {
        // Igual que StateDirectoryMode de la unidad systemd.
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cfg.data_dir, std::fs::Permissions::from_mode(0o711))?;
        pool.close().await;
        return Ok(());
    }

    std::fs::create_dir_all(&cfg.run_dir).with_context(|| {
        format!(
            "no se pudo crear {} (¿se ejecuta como root?)",
            cfg.run_dir.display()
        )
    })?;
    let node = Arc::new(Agent::new(cfg.data_dir.clone(), cfg.run_dir.clone()));
    node.watch_arp();
    // Un reinicio corta las subidas y descargas: se borran sus parciales antes de reconciliar.
    node.cleanup_partials().await?;
    let dns = cfg.vm_dns.iter().map(ToString::to_string).collect();
    let mut state = AppState::new(pool, node, dns);
    state.lan_bridge = cfg.lan_bridge.clone();
    state.data_dir = Some(cfg.data_dir.clone());
    let restart = state.restart.clone();
    state.notify_webhook = cfg.notify_webhook.clone();
    state.update_check = Arc::new(nidal_control::api::about::UpdateCheck::new(
        cfg.update_check,
    ));
    state.limits = Limits {
        max_iso_bytes: cfg.max_iso_gb << 30,
        max_import_bytes: cfg.max_import_gb << 30,
        allow_private_downloads: cfg.allow_private_downloads,
    };
    let files = tls::ensure_tls(&cfg.data_dir, &cfg.tls_san)?;
    state.certificates = Some(Arc::new(
        nidal_control::api::certificate::Certificates::load(
            &cfg.data_dir,
            &files.cert,
            &files.key,
        )?,
    ));
    // Una instalación sin `tls/ca-key.pem` sigue funcionando, solo que sin unir nodos.
    state.ca = match nidal_control::ca::ControlCa::load(&cfg.data_dir) {
        Ok(ca) => Some(Arc::new(ca)),
        Err(e) => {
            tracing::warn!("sin CA del control, no se podrán unir nodos: {e:#}");
            None
        }
    };
    state.load_remote_nodes().await?;

    // Antes de reconciliar, que puede tardar: sin contacto, los otros nodos apagan sus VMs HA.
    nidal_control::ha::spawn_heartbeat(state.clone());
    // Crea el bridge y el NAT, sincroniza imágenes y arranca las VMs que deben estar encendidas.
    reconcile::reconcile(&state, true).await.map_err(|e| {
        anyhow::anyhow!(
            "falló la preparación del nodo (¿se ejecuta como root, con KVM y systemd?): {e:?}"
        )
    })?;
    reconcile::spawn_periodic(state.clone());
    reconcile::spawn_stores(state.clone());
    nidal_control::api::backups::spawn_scheduler(state.clone());
    nidal_control::api::replicas::spawn_scheduler(state.clone());
    metrics::spawn_collector(state.clone());
    nidal_control::api::metric_servers::spawn_sender(state.clone());
    nidal_control::api::acme::spawn_renewer(state.clone());

    let tls = RustlsConfig::from_config(Arc::new(tls::server_config(
        &files,
        None,
        state.certificates.clone(),
    )?));
    let app = nidal_control::router(state).fallback(web::serve);
    tokio::select! {
        done = serve(cfg.listen, tls, app) => done,
        () = restart.notified() => {
            // Que salga antes la respuesta a quien lo pidió.
            tokio::time::sleep(Duration::from_secs(1)).await;
            // El mismo proceso desde cero: así no queda ninguna tarea del plano de control.
            use std::os::unix::process::CommandExt;
            let me = std::env::current_exe()?;
            Err(std::process::Command::new(me).args(std::env::args_os().skip(1)).exec().into())
        }
    }
}

/// Nodo secundario: el agente detrás de mTLS. La red y las VMs las ordena el control.
async fn run_agent_only(
    cfg: &Config,
    files: &tls::TlsFiles,
    client_ca: Option<&std::path::Path>,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(&cfg.data_dir)?;
    std::fs::create_dir_all(&cfg.run_dir).with_context(|| {
        format!(
            "no se pudo crear {} (¿se ejecuta como root?)",
            cfg.run_dir.display()
        )
    })?;
    let node = Arc::new(Agent::new(cfg.data_dir.clone(), cfg.run_dir.clone()));
    node.watch_arp();
    node.cleanup_partials().await?;
    let tls = RustlsConfig::from_config(Arc::new(tls::server_config(files, client_ca, None)?));
    serve(
        cfg.listen,
        tls,
        nidal_agent::remote::router_with_fence(node, cfg.watchdog.clone()),
    )
    .await
}

async fn serve(listen: SocketAddr, tls: RustlsConfig, app: axum::Router) -> anyhow::Result<()> {
    let handle = Handle::new();
    tokio::spawn({
        let handle = handle.clone();
        async move {
            shutdown_signal().await;
            handle.graceful_shutdown(Some(Duration::from_secs(10)));
        }
    });

    info!("nidal-server escuchando en https://{listen}");
    axum_server::bind_rustls(listen, tls)
        .handle(handle)
        .serve(app.into_make_service_with_connect_info::<SocketAddr>())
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
        let how = |args: &[&str]| {
            Config::try_parse_from([&["nidal-server"], args].concat()).map(|c| c.recover_network)
        };
        assert_eq!(how(&[]).unwrap(), None);
        assert_eq!(how(&["--recover-network"]).unwrap(), Some(Recover::Undo));
        assert_eq!(
            how(&["--recover-network", "dhcp"]).unwrap(),
            Some(Recover::Dhcp)
        );
        assert!(how(&["--recover-network", "x"]).is_err());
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

    #[test]
    fn agent_only_needs_client_ca() {
        assert!(Config::try_parse_from(["nidal-server", "--agent-only"]).is_err());
        let c = Config::try_parse_from(["nidal-server", "--agent-only", "--client-ca", "/x.pem"])
            .unwrap();
        assert!(c.agent_only);
    }

    /// El agente responde por HTTPS solo a quien presenta un certificado de la CA del control.
    #[tokio::test]
    async fn agent_only_round_trip_requires_client_cert() {
        let dir = tempfile::tempdir().unwrap();
        // CA del control; el agente sirve con el certificado que firma al unirse (M5).
        let ca = nidal_control::ca::ControlCa::generate().unwrap();
        let client_ca = dir.path().join("control-ca.pem");
        std::fs::write(&client_ca, &ca.pem).unwrap();
        let node_key = rcgen::KeyPair::generate().unwrap();
        let csr = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .serialize_request(&node_key)
            .unwrap()
            .pem()
            .unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(data.join("tls")).unwrap();
        std::fs::write(
            data.join("tls/cert.pem"),
            ca.sign_node("n2", &csr).unwrap().pem,
        )
        .unwrap();
        std::fs::write(data.join("tls/key.pem"), node_key.serialize_pem()).unwrap();
        let files = tls::ensure_tls(&data, &[]).unwrap();
        let tls = RustlsConfig::from_config(Arc::new(
            tls::server_config(&files, Some(&client_ca), None).unwrap(),
        ));
        let node = Arc::new(Agent::new(data.clone(), dir.path().join("run")));
        let handle = Handle::<SocketAddr>::new();
        tokio::spawn(
            axum_server::bind_rustls("127.0.0.1:0".parse().unwrap(), tls)
                .handle(handle.clone())
                .serve(nidal_agent::remote::router(node).into_make_service()),
        );
        let port = handle.listening().await.unwrap().port();
        let url = format!("https://localhost:{port}{}", nidal_common::CALL_PATH);

        let root = reqwest::Certificate::from_pem(ca.pem.as_bytes()).unwrap();
        let with_cert = ca.client.clone();
        let images: Vec<nidal_common::ImageInfo> = with_cert
            .post(&url)
            .json(&nidal_common::Call::ListImages)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(images.is_empty());

        // RemoteNode (M4): el mismo NodeApi del control, ahora contra el nodo por HTTPS.
        use nidal_common::NodeApi;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let remote = nidal_control::remote::RemoteNode::new(
            with_cert.clone(),
            format!("https://localhost:{port}/"),
        );
        assert!(remote.list_images().await.unwrap().is_empty());
        assert!(remote.delete_image("../x").await.is_err());
        let token = remote
            .stage_import(Box::new(&b"disco"[..]), 1 << 20)
            .await
            .unwrap();
        assert!(!token.is_nil());
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let e = remote
            .backup_to_image("local", "no-existe.qcow2", "x.qcow2", None, tx)
            .await
            .unwrap_err();
        assert!(!e.to_string().contains("cortó"), "{e:#}");
        // Consola: eco en el socket serie de una VM falsa.
        let id = uuid::Uuid::new_v4();
        let vm = dir.path().join("run").join(id.to_string());
        std::fs::create_dir_all(&vm).unwrap();
        let serial = tokio::net::UnixListener::bind(vm.join("serial.sock")).unwrap();
        tokio::spawn(async move {
            let (mut s, _) = serial.accept().await.unwrap();
            let (mut r, mut w) = s.split();
            tokio::io::copy(&mut r, &mut w).await.unwrap();
        });
        let mut console = remote
            .open_console(id, nidal_common::ConsoleKind::Serial)
            .await
            .unwrap();
        console.write_all(b"hola").await.unwrap();
        let mut buf = [0u8; 4];
        console.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"hola");
        let other = remote
            .open_console(uuid::Uuid::new_v4(), nidal_common::ConsoleKind::Serial)
            .await;
        assert!(other.is_err());
        // Ficheros de VM (M8): se escriben en el nodo y se leen de vuelta.
        std::fs::create_dir_all(data.join("instances").join(id.to_string())).unwrap();
        let vars = Box::new(&b"vars"[..]);
        let n = remote
            .write_vm_file(id, "OVMF_VARS.fd", vars, 10)
            .await
            .unwrap();
        assert_eq!(n, 4);
        let (size, mut r) = remote.read_vm_file(id, "OVMF_VARS.fd").await.unwrap();
        let mut back = vec![];
        r.read_to_end(&mut back).await.unwrap();
        assert_eq!((size, back.as_slice()), (4, &b"vars"[..]));
        assert!(remote.read_vm_file(id, "seed.iso").await.is_err());
        // Imágenes: se leen para copiarlas a otro nodo.
        std::fs::create_dir_all(data.join("images")).unwrap();
        std::fs::write(data.join("images").join("base.qcow2"), b"qcow").unwrap();
        let (size, mut r) = remote.read_image("base").await.unwrap();
        let mut back = vec![];
        r.read_to_end(&mut back).await.unwrap();
        assert_eq!((size, back.as_slice()), (4, &b"qcow"[..]));
        assert!(remote.read_image("../x").await.is_err());

        let without = reqwest::Client::builder()
            .tls_certs_only([root])
            .build()
            .unwrap();
        let res = without
            .post(&url)
            .json(&nidal_common::Call::ListImages)
            .send()
            .await;
        assert!(res.is_err(), "sin certificado de cliente no debe responder");
        // El certificado de un nodo (solo ServerAuth) no vale como cliente de otro agente.
        let node_pem = std::fs::read_to_string(data.join("tls/cert.pem")).unwrap();
        let as_node = reqwest::Client::builder()
            .tls_certs_only([reqwest::Certificate::from_pem(ca.pem.as_bytes()).unwrap()])
            .identity(
                reqwest::Identity::from_pem(
                    format!("{node_pem}{}", node_key.serialize_pem()).as_bytes(),
                )
                .unwrap(),
            )
            .build()
            .unwrap();
        let res = as_node
            .post(&url)
            .json(&nidal_common::Call::ListImages)
            .send()
            .await;
        assert!(res.is_err(), "un nodo no debe poder llamar a otro");
    }

    #[tokio::test]
    async fn init_only_creates_db_and_keeps_password() {
        use std::os::unix::fs::PermissionsExt;
        assert!(
            Config::try_parse_from(["nidal-server", "--init-only"])
                .unwrap()
                .init_only
        );
        async fn hash(pool: &sqlx::SqlitePool) -> String {
            sqlx::query_scalar::<_, String>("SELECT password_hash FROM users")
                .fetch_one(pool)
                .await
                .unwrap()
        }
        let dir = tempfile::tempdir().unwrap();
        let pool = init_data(dir.path(), Some("una-clave-larga-1".into()))
            .await
            .unwrap();
        let first = hash(&pool).await;
        pool.close().await;
        let mode = std::fs::metadata(dir.path().join("nidal.db"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!dir.path().join("tls").exists());
        // Segunda ejecución: ya hay usuarios, la contraseña no cambia.
        let pool = init_data(dir.path(), Some("otra-clave-larga-2".into()))
            .await
            .unwrap();
        assert_eq!(hash(&pool).await, first);
    }
}
