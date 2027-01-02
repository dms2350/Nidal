//! CLI `nidal`.

mod config;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, bail};
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use config::Config;
use nidal_common::{CreateInstanceRequest, Firmware, ImageFormat, Instance, english};
use reqwest::{Client, Method, RequestBuilder, Response};
use serde_json::{Value, json};

#[derive(Debug, Parser)]
#[command(name = "nidal", version, about = "Cliente de Nidal")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Inicia sesión y guarda un token de API. La contraseña se lee de NIDAL_PASSWORD o se pide sin eco.
    Login {
        #[arg(long)]
        server: String,
        /// CA de Nidal (`<data-dir>/tls/ca.pem`).
        #[arg(long)]
        ca_cert: PathBuf,
        #[arg(long, default_value = "admin")]
        user: String,
    },
    /// Gestión de máquinas virtuales. Salvo `create` y `hibernate`, vale también para los contenedores.
    #[command(subcommand)]
    Vm(VmCmd),
    /// Contenedores Linux (en pruebas): crearlos y sus plantillas. Lo demás, con `nidal vm`.
    #[command(subcommand)]
    Ct(CtCmd),
    /// Nodos de un plano de control.
    #[command(subcommand)]
    Node(NodeCmd),
}

#[derive(Debug, Subcommand)]
enum NodeCmd {
    /// Une este host a un control. Luego: `nidal-server --agent-only --client-ca
    /// <data-dir>/tls/control-ca.pem`.
    Join {
        /// URL del control (p. ej. https://control:8443).
        control: String,
        /// Token de un solo uso creado en el control.
        token: String,
        /// Nombre del nodo (como un hostname).
        #[arg(long)]
        name: String,
        /// URL HTTPS con la que el control llegará a este agente (https://host:puerto).
        #[arg(long)]
        url: String,
        /// CA del control (`<data-dir>/tls/ca.pem` del control).
        #[arg(long)]
        ca_cert: PathBuf,
        #[arg(long, default_value = "/var/lib/nidal")]
        data_dir: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum CtCmd {
    Create(Box<CtCreateArgs>),
    /// Plantillas oficiales, y si ya están descargadas.
    Templates,
    /// Descargar una plantilla oficial (p. ej. debian-13.ct).
    Download {
        template: String,
    },
}

/// La contraseña de root se lee de NIDAL_CT_PASSWORD; sin ella ni claves SSH, se pide sin eco.
#[derive(Debug, Args)]
struct CtCreateArgs {
    #[arg(long)]
    template: String,
    #[arg(long = "cpu", default_value_t = 1)]
    vcpus: u32,
    /// Memoria en MiB.
    #[arg(long = "ram", default_value_t = 512)]
    memory_mb: u32,
    /// Intercambio en MiB.
    #[arg(long = "swap", default_value_t = 512)]
    swap_mb: u32,
    /// Disco en GiB; por defecto, 8.
    #[arg(long = "disk")]
    disk_gb: Option<u32>,
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    number: Option<u32>,
    /// Clave pública SSH de root (repetible). Con alguna se instala el servidor SSH en el primer arranque.
    #[arg(long = "ssh-key")]
    ssh_keys: Vec<PathBuf>,
    /// Red: default (interna, con NAT) o lan (puente a la red física).
    #[arg(long)]
    network: Option<String>,
    /// IP fija en la red lan, con prefijo; exige --gateway.
    #[arg(long, requires = "gateway")]
    ip: Option<String>,
    #[arg(long, requires = "ip")]
    gateway: Option<String>,
    /// IPv6 fija con prefijo, o none.
    #[arg(long)]
    ip6: Option<String>,
    #[arg(long, requires = "ip6")]
    gateway6: Option<String>,
    /// Servidor DNS (repetible, hasta tres).
    #[arg(long)]
    dns: Vec<String>,
    #[arg(long)]
    node: Option<String>,
    #[arg(long)]
    store: Option<String>,
    /// Sin contenedores dentro (Docker incluido).
    #[arg(long)]
    no_nesting: bool,
}

#[derive(Debug, Subcommand)]
enum VmCmd {
    Create(Box<CreateArgs>),
    List,
    Start {
        vm: String,
    },
    Stop {
        vm: String,
        /// Apagado inmediato en vez de ACPI.
        #[arg(long)]
        force: bool,
    },
    /// Apagar y volver a encender: aplica los cambios pendientes.
    Reboot {
        vm: String,
        /// Cortar la corriente en vez de apagado ACPI.
        #[arg(long)]
        force: bool,
    },
    /// Guardar la memoria en el disco y apagar; `start` la deja donde estaba.
    Hibernate {
        vm: String,
    },
    /// Migración a otro nodo: en frío, con la VM parada, o en vivo.
    Migrate {
        vm: String,
        /// Nodo de destino (su id, como en la página de nodos).
        #[arg(long)]
        node: String,
        /// Encendida: una VM con discos compartidos no se para; un contenedor se apaga, se mueve y se enciende.
        #[arg(long)]
        online: bool,
    },
    /// Instantánea de los discos.
    Snapshot {
        vm: String,
        name: String,
    },
    /// Copia de seguridad ahora.
    Backup {
        vm: String,
        /// Almacén; por defecto, el local del nodo.
        #[arg(long)]
        store: Option<String>,
    },
    /// Clon con todos sus discos.
    Clone {
        vm: String,
        name: String,
    },
    Delete {
        vm: String,
    },
}

#[derive(Debug, Args, PartialEq, Eq)]
struct CreateArgs {
    #[arg(long)]
    image: String,
    #[arg(long = "cpu")]
    vcpus: u32,
    /// Memoria en MiB.
    #[arg(long = "ram")]
    memory_mb: u32,
    #[arg(long)]
    name: Option<String>,
    /// Número de la VM, uno libre desde 100; por defecto, el siguiente.
    #[arg(long)]
    number: Option<u32>,
    /// Disco en GiB.
    #[arg(long = "disk")]
    disk_gb: Option<u32>,
    #[arg(long, value_parser = parse_firmware)]
    firmware: Option<Firmware>,
    #[arg(long)]
    user: Option<String>,
    /// Clave pública SSH (repetible). Por defecto ~/.ssh/id_ed25519.pub o id_rsa.pub.
    #[arg(long = "ssh-key")]
    ssh_keys: Vec<PathBuf>,
    /// ISO para la segunda unidad de CD (p. ej. virtio-win.iso).
    #[arg(long)]
    extra_iso: Option<String>,
    /// Red: default (interna, con NAT) o lan (puente a la red física).
    #[arg(long)]
    network: Option<String>,
    /// IP fija en la red lan, con prefijo (p. ej. 192.168.1.50/24); exige --gateway.
    #[arg(long, requires = "gateway")]
    ip: Option<String>,
    /// Puerta de enlace de la IP fija (p. ej. 192.168.1.1).
    #[arg(long, requires = "ip")]
    gateway: Option<String>,
    /// Nodo donde crearla; por defecto, el de más memoria libre con la imagen.
    #[arg(long)]
    node: Option<String>,
    /// No instalar qemu-guest-agent en el primer arranque de una imagen cloud.
    #[arg(long)]
    no_guest_agent: bool,
}

fn parse_firmware(s: &str) -> Result<Firmware, String> {
    match s {
        "bios" => Ok(Firmware::Bios),
        "uefi" => Ok(Firmware::Uefi),
        _ => Err(tr("debe ser bios o uefi")),
    }
}

/// El idioma del terminal: con `LANG=en_US.UTF-8`, inglés; si no, español.
static ENGLISH: LazyLock<bool> = LazyLock::new(|| {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .is_some_and(|v| v.starts_with("en"))
});

fn tr(s: &str) -> String {
    if *ENGLISH { english(s) } else { s.to_owned() }
}

/// Como `println!`, en el idioma del terminal.
macro_rules! say {
    ($($arg:tt)*) => { println!("{}", tr(&format!($($arg)*))) };
}

/// La ayuda de las órdenes, español → inglés.
static HELP: LazyLock<HashMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(include_str!("help-en.json")).expect("help-en.json"));

fn in_my_language(cmd: clap::Command) -> clap::Command {
    if *ENGLISH { help_in_english(cmd) } else { cmd }
}

fn help_in_english(mut cmd: clap::Command) -> clap::Command {
    let en = |s: &clap::builder::StyledStr| HELP.get(&s.to_string()).cloned();
    if let Some(about) = cmd.get_about().and_then(en) {
        cmd = cmd.about(about);
    }
    cmd = cmd.mut_args(|a| match a.get_help().and_then(en) {
        Some(help) => a.help(help),
        None => a,
    });
    cmd.mut_subcommands(help_in_english)
}

#[tokio::main]
async fn main() {
    let cli = Cli::from_arg_matches(&in_my_language(Cli::command()).get_matches());
    if let Err(e) = run(cli.unwrap_or_else(|e| e.exit())).await {
        eprintln!("error: {}", tr(&format!("{e:#}")));
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        Cmd::Login {
            server,
            ca_cert,
            user,
        } => login(server, ca_cert, user).await,
        Cmd::Vm(cmd) => vm(cmd).await,
        Cmd::Ct(cmd) => ct(cmd).await,
        Cmd::Node(NodeCmd::Join {
            control,
            token,
            name,
            url,
            ca_cert,
            data_dir,
        }) => node_join(control, token, name, url, ca_cert, data_dir).await,
    }
}

/// Clave del agente y su CSR, con el host de `url` como único SAN.
struct NodeKey {
    host: String,
    csr: String,
    key: String,
}

fn node_key(url: &str) -> anyhow::Result<NodeKey> {
    let host = reqwest::Url::parse(url)
        .context("URL del agente no válida")?
        .host_str()
        .context("la URL del agente no tiene host")?
        .trim_matches(['[', ']'])
        .to_owned();
    let key = rcgen::KeyPair::generate()?;
    let csr = rcgen::CertificateParams::new(vec![host.clone()])
        .context("host no válido para un certificado")?
        .serialize_request(&key)?
        .pem()?;
    Ok(NodeKey {
        host,
        csr,
        key: key.serialize_pem(),
    })
}

/// Escribe el certificado firmado, la clave (0600) y la CA del control en `<data_dir>/tls`.
/// También `tls/sans` con el host: si `NIDAL_TLS_SAN` lo trae, el servidor no re-emite el
/// certificado con una CA local.
fn write_node_tls(data_dir: &Path, k: &NodeKey, cert: &str, ca: &str) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = data_dir.join("tls");
    std::fs::create_dir_all(&dir).with_context(|| dir.display().to_string())?;
    let key_path = dir.join("key.pem");
    // Se borra antes: `mode` no cambia los permisos de un fichero que ya existe.
    let _ = std::fs::remove_file(&key_path);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&key_path)?
        .write_all(k.key.as_bytes())?;
    std::fs::write(dir.join("cert.pem"), cert)?;
    std::fs::write(dir.join("control-ca.pem"), ca)?;
    std::fs::write(dir.join("sans"), &k.host)?;
    Ok(())
}

async fn node_join(
    control: String,
    token: String,
    name: String,
    url: String,
    ca_cert: PathBuf,
    data_dir: PathBuf,
) -> anyhow::Result<()> {
    let k = node_key(&url)?;
    let res = check(
        client(&ca_cert)?
            .post(format!("{}/api/nodes/join", control.trim_end_matches('/')))
            .json(&json!({"token": token, "name": name, "url": url, "csr": k.csr}))
            .send()
            .await
            .context("no se pudo conectar con el control")?,
    )
    .await?;
    let body: Value = res.json().await?;
    let (Some(cert), Some(ca)) = (body["cert"].as_str(), body["ca"].as_str()) else {
        bail!("respuesta del control sin cert o ca");
    };
    write_node_tls(&data_dir, &k, cert, ca)?;
    say!(
        "Nodo {name} unido. Arranca el agente:\n  nidal-server --agent-only --client-ca {}",
        data_dir.join("tls/control-ca.pem").display()
    );
    Ok(())
}

fn client(ca: &Path) -> anyhow::Result<Client> {
    let pem =
        std::fs::read(ca).with_context(|| format!("no se pudo leer la CA {}", ca.display()))?;
    Ok(Client::builder()
        .add_root_certificate(reqwest::Certificate::from_pem(&pem)?)
        .build()?)
}

/// Convierte una respuesta no exitosa en un error con el mensaje de la API.
async fn check(res: Response) -> anyhow::Result<Response> {
    if res.status().is_success() {
        return Ok(res);
    }
    let status = res.status();
    let body: Value = res.json().await.unwrap_or(Value::Null);
    let mut msg = tr(body["error"].as_str().unwrap_or("error desconocido"));
    for f in body["fields"].as_array().into_iter().flatten() {
        msg += &format!(
            "\n  {}: {}",
            f["field"].as_str().unwrap_or("?"),
            tr(f["message"].as_str().unwrap_or(""))
        );
    }
    bail!("{status}: {msg}")
}

fn read_password() -> anyhow::Result<String> {
    match std::env::var("NIDAL_PASSWORD") {
        Ok(p) if !p.is_empty() => Ok(p),
        _ => Ok(rpassword::prompt_password(tr("Contraseña: "))?),
    }
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map_or_else(|_| "host".into(), |h| h.trim().to_owned())
}

async fn login(server: String, ca_cert: PathBuf, user: String) -> anyhow::Result<()> {
    let server = server.trim_end_matches('/').to_owned();
    let http = client(&ca_cert)?;
    let mut body = json!({"username": user, "password": read_password()?});
    let send = async |body: &Value| {
        http.post(format!("{server}/api/auth/login"))
            .json(body)
            .send()
            .await
            .context("no se pudo conectar con el servidor")
    };
    let mut res = send(&body).await?;
    // La contraseña vale y falta el segundo factor.
    if res.status() == reqwest::StatusCode::BAD_REQUEST {
        body["code"] =
            rpassword::prompt_password(tr("Código de la aplicación o clave de recuperación: "))?
                .into();
        res = send(&body).await?;
    }
    let res = check(res).await?;
    let cookie = res
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .context("el servidor no devolvió cookie de sesión")?
        .to_owned();
    let res = check(
        http.post(format!("{server}/api/tokens"))
            .header(reqwest::header::COOKIE, cookie)
            .json(&json!({"name": format!("cli@{}", hostname())}))
            .send()
            .await?,
    )
    .await?;
    let token = res.json::<Value>().await?["token"]
        .as_str()
        .context("respuesta sin token")?
        .to_owned();
    // La ruta absoluta de la CA: la CLI puede ejecutarse luego desde otro directorio.
    let ca_cert = std::fs::canonicalize(&ca_cert)?;
    config::save(
        &config::default_path()?,
        &Config {
            server,
            ca_cert,
            token,
        },
    )?;
    say!("Sesión guardada en {}", config::default_path()?.display());
    Ok(())
}

struct Api {
    http: Client,
    cfg: Config,
}

impl Api {
    fn load() -> anyhow::Result<Self> {
        let cfg = config::load(&config::default_path()?)?;
        Ok(Api {
            http: client(&cfg.ca_cert)?,
            cfg,
        })
    }

    fn req(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.cfg.server))
            .bearer_auth(&self.cfg.token)
    }
}

/// Nombre, número o UUID: se interpola en la URL, así que solo caracteres seguros.
fn vm_path(vm: &str) -> anyhow::Result<String> {
    if vm.is_empty() || !vm.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        bail!("nombre de VM no válido: {vm:?}");
    }
    Ok(format!("/api/instances/{vm}"))
}

/// Sin clave por defecto no es un error: una VM desde ISO no la necesita, y con una imagen cloud
/// el servidor responde 400 con un mensaje claro.
fn default_ssh_keys(home: &Path) -> Vec<PathBuf> {
    ["id_ed25519.pub", "id_rsa.pub"]
        .iter()
        .map(|f| home.join(".ssh").join(f))
        .find(|p| p.exists())
        .into_iter()
        .collect()
}

fn read_keys(paths: &[PathBuf]) -> anyhow::Result<Vec<String>> {
    let read = |p: &PathBuf| {
        let key = std::fs::read_to_string(p).with_context(|| p.display().to_string())?;
        Ok(key.trim().to_owned())
    };
    paths.iter().map(read).collect()
}

fn ct_request(a: CtCreateArgs, password: Option<String>) -> anyhow::Result<Value> {
    Ok(json!({
        "template": a.template,
        "vcpus": a.vcpus,
        "memory_mb": a.memory_mb,
        "disk_gb": a.disk_gb,
        "name": a.name,
        "number": a.number,
        "password": password,
        "ssh_keys": read_keys(&a.ssh_keys)?,
        "network": a.network,
        "ip": a.ip,
        "gateway": a.gateway,
        "node": a.node,
        "store": a.store,
        "config": {
            "nesting": !a.no_nesting,
            "swap_mb": a.swap_mb,
            "ip6": a.ip6,
            "gateway6": a.gateway6,
            "dns": a.dns,
        },
    }))
}

async fn ct(cmd: CtCmd) -> anyhow::Result<()> {
    let api = Api::load()?;
    match cmd {
        CtCmd::Create(args) => {
            let password = match std::env::var("NIDAL_CT_PASSWORD") {
                Ok(p) if !p.is_empty() => Some(p),
                _ if !args.ssh_keys.is_empty() => None,
                _ => Some(rpassword::prompt_password(tr(
                    "Contraseña de root del contenedor: ",
                ))?),
            };
            let body = ct_request(*args, password)?;
            let req = api.req(Method::POST, "/api/containers").json(&body);
            let ct: Instance = check(req.send().await?).await?.json().await?;
            let ip = ct.ip.as_deref().unwrap_or("dhcp");
            println!(
                "{} ({}) {:?} ip={ip}",
                ct.number, ct.name, ct.observed_state
            );
        }
        CtCmd::Templates => {
            let req = api.req(Method::GET, "/api/container-templates");
            let all: Vec<Value> = check(req.send().await?).await?.json().await?;
            for t in all {
                let have = if t["present"] == true {
                    tr("descargada")
                } else {
                    "-".into()
                };
                let text = |k: &str| t[k].as_str().unwrap_or("?").to_owned();
                println!("{:<18} {:<20} {have}", text("name"), text("title"));
            }
        }
        CtCmd::Download { template } => {
            if !nidal_common::is_container_image(&template) {
                bail!("plantilla no válida: {template:?}");
            }
            let path = format!("/api/container-templates/{template}");
            let task: Value = check(api.req(Method::POST, &path).send().await?)
                .await?
                .json()
                .await?;
            say!(
                "{template}: descargando (tarea {})",
                task["task_id"].as_str().unwrap_or("?")
            );
        }
    }
    Ok(())
}

fn create_request(args: CreateArgs, home: &Path) -> anyhow::Result<CreateInstanceRequest> {
    let paths = if args.ssh_keys.is_empty() {
        default_ssh_keys(home)
    } else {
        args.ssh_keys
    };
    let ssh_keys = read_keys(&paths)?;
    Ok(CreateInstanceRequest {
        name: args.name,
        image: args.image,
        vcpus: args.vcpus,
        memory_mb: args.memory_mb,
        disk_gb: args.disk_gb,
        firmware: args.firmware,
        user: args.user,
        ssh_keys,
        extra_iso: args.extra_iso,
        network: args.network,
        ip: args.ip,
        gateway: args.gateway,
        autostart: None,
        disk_bus: None,
        nic_model: None,
        node: args.node,
        store: None,
        cpu: None,
        tpm: false,
        secure_boot: false,
        guest_agent: Some(!args.no_guest_agent),
        number: args.number,
        rtc_local: false,
        shutdown_timeout: None,
        start: None,
        start_order: None,
        tags: vec![],
        ha: false,
        data_disks: vec![],
        extra_nics: vec![],
    })
}

async fn vm(cmd: VmCmd) -> anyhow::Result<()> {
    let api = Api::load()?;
    match cmd {
        VmCmd::Create(args) => {
            let home = PathBuf::from(std::env::var_os("HOME").context("HOME no está definido")?);
            let req = create_request(*args, &home)?;
            let user = req.user.clone().unwrap_or_else(|| "nidal".into());
            let vm: Instance = check(
                api.req(Method::POST, "/api/instances")
                    .json(&req)
                    .send()
                    .await?,
            )
            .await?
            .json()
            .await?;
            let ip = vm.ip.as_deref().unwrap_or("dhcp");
            print!(
                "{} ({}) {:?} ip={ip}",
                vm.number, vm.name, vm.observed_state
            );
            // Una VM desde ISO no tiene usuario ni claves: se entra por la consola. Y sin IP todavía
            // (red puente) no hay adónde conectarse.
            if vm.image_format == ImageFormat::Qcow2 && vm.ip.is_some() {
                print!("\nssh {user}@{ip}");
            }
            println!();
        }
        VmCmd::List => {
            let vms: Vec<Instance> = check(api.req(Method::GET, "/api/instances").send().await?)
                .await?
                .json()
                .await?;
            println!(
                "{:<9} {:<20} {:<12} {:>4} {:>7}  {:<15} {:<11} TYPE",
                "ID", "NAME", "IMAGE", "CPU", "RAM", "IP", "STATE"
            );
            for v in vms {
                let state = serde_json::to_value(v.observed_state)?;
                println!(
                    "{:<9} {:<20} {:<12} {:>4} {:>7}  {:<15} {:<11} {}",
                    v.number,
                    v.name,
                    v.image,
                    v.vcpus,
                    v.memory_mb,
                    v.ip.as_deref().unwrap_or("dhcp"),
                    state.as_str().unwrap_or("?"),
                    if v.container.is_some() { "ct" } else { "vm" }
                );
            }
        }
        VmCmd::Start { vm } => {
            check(
                api.req(Method::POST, &format!("{}/start", vm_path(&vm)?))
                    .send()
                    .await?,
            )
            .await?;
            say!("{vm}: iniciada");
        }
        VmCmd::Stop { vm, force } => {
            let req = api
                .req(Method::POST, &format!("{}/stop", vm_path(&vm)?))
                .json(&json!({"force": force}));
            check(req.send().await?).await?;
            say!("{vm}: detenida");
        }
        VmCmd::Reboot { vm, force } => {
            let req = api
                .req(Method::POST, &format!("{}/reboot", vm_path(&vm)?))
                .json(&json!({"force": force}));
            check(req.send().await?).await?;
            say!("{vm}: reiniciada");
        }
        VmCmd::Hibernate { vm } => {
            let req = api.req(Method::POST, &format!("{}/hibernate", vm_path(&vm)?));
            let task: Value = check(req.send().await?).await?.json().await?;
            say!(
                "{vm}: hibernando (tarea {})",
                task["task_id"].as_str().unwrap_or("?")
            );
        }
        VmCmd::Snapshot { vm, name } => {
            let req = api
                .req(Method::POST, &format!("{}/snapshots", vm_path(&vm)?))
                .json(&json!({"name": name}));
            check(req.send().await?).await?;
            say!("{vm}: instantánea {name} hecha");
        }
        VmCmd::Backup { vm, store } => {
            let req = api
                .req(Method::POST, &format!("{}/backup", vm_path(&vm)?))
                .json(&json!({"store": store}));
            let task: Value = check(req.send().await?).await?.json().await?;
            say!(
                "{vm}: copiando (tarea {})",
                task["task_id"].as_str().unwrap_or("?")
            );
        }
        VmCmd::Clone { vm, name } => {
            let req = api
                .req(Method::POST, &format!("{}/clone", vm_path(&vm)?))
                .json(&json!({"name": name}));
            let task: Value = check(req.send().await?).await?.json().await?;
            say!(
                "{vm}: clonando en {name} (tarea {})",
                task["task_id"].as_str().unwrap_or("?")
            );
        }
        VmCmd::Migrate { vm, node, online } => {
            let req = api
                .req(Method::POST, &format!("{}/migrate", vm_path(&vm)?))
                .json(&json!({"node": node, "online": online}));
            let task: Value = check(req.send().await?).await?.json().await?;
            say!(
                "{vm}: migrando a {node} (tarea {})",
                task["task_id"].as_str().unwrap_or("?")
            );
        }
        VmCmd::Delete { vm } => {
            check(api.req(Method::DELETE, &vm_path(&vm)?).send().await?).await?;
            say!("{vm}: borrada");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Toda la ayuda de `nidal --help` tiene su inglés, y no sobra ninguna.
    #[test]
    fn the_help_is_in_english_too() {
        fn texts(cmd: &clap::Command, out: &mut Vec<String>) {
            out.extend(cmd.get_about().map(ToString::to_string));
            out.extend(
                cmd.get_arguments()
                    .filter_map(|a| Some(a.get_help()?.to_string())),
            );
            cmd.get_subcommands().for_each(|c| texts(c, out));
        }
        let mut all = vec![];
        texts(&Cli::command(), &mut all);
        let missing: Vec<_> = all.iter().filter(|t| !HELP.contains_key(*t)).collect();
        assert!(missing.is_empty(), "{missing:#?}");
        assert!(HELP.keys().all(|k| all.contains(k)));
        let mut en = vec![];
        texts(&help_in_english(Cli::command()), &mut en);
        assert!(en.iter().zip(&all).all(|(en, es)| *en == HELP[es]));
    }

    #[test]
    fn parses_the_deliverable_command() {
        let cli = Cli::try_parse_from([
            "nidal",
            "vm",
            "create",
            "--image",
            "debian-13",
            "--cpu",
            "2",
            "--ram",
            "2048",
        ])
        .unwrap();
        let Cmd::Vm(VmCmd::Create(args)) = cli.command else {
            panic!("no es vm create")
        };
        assert_eq!(
            *args,
            CreateArgs {
                image: "debian-13".into(),
                vcpus: 2,
                memory_mb: 2048,
                name: None,
                disk_gb: None,
                firmware: None,
                user: None,
                ssh_keys: vec![],
                extra_iso: None,
                network: None,
                ip: None,
                gateway: None,
                node: None,
                no_guest_agent: false,
                number: None,
            }
        );
        assert!(
            Cli::try_parse_from([
                "nidal",
                "vm",
                "create",
                "--image",
                "x",
                "--cpu",
                "2",
                "--ram",
                "9",
                "--firmware",
                "xen"
            ])
            .is_err()
        );
        assert!(matches!(
            Cli::try_parse_from(["nidal", "vm", "stop", "web", "--force"])
                .unwrap()
                .command,
            Cmd::Vm(VmCmd::Stop { force: true, .. })
        ));
    }

    #[test]
    fn builds_a_container() {
        let cli =
            "nidal ct create --template alpine.ct --name web --swap 0 --dns 1.1.1.1 --no-nesting";
        let cli = Cli::try_parse_from(cli.split(' ')).unwrap();
        let Cmd::Ct(CtCmd::Create(args)) = cli.command else {
            panic!("no es ct create")
        };
        let r = ct_request(*args, Some("secreta".into())).unwrap();
        assert_eq!(
            (&r["memory_mb"], &r["password"]),
            (&json!(512), &json!("secreta"))
        );
        assert_eq!(r["config"]["dns"], json!(["1.1.1.1"]));
        let r: nidal_common::CreateContainerRequest = serde_json::from_value(r).unwrap();
        assert!(nidal_common::validate_container(&r).is_ok());
        assert_eq!((r.config.nesting, r.config.swap_mb), (false, 0));
    }

    #[test]
    fn create_request_reads_keys_with_fallback() {
        let home = tempfile::tempdir().unwrap();
        let args = |keys| CreateArgs {
            image: "i".into(),
            vcpus: 1,
            memory_mb: 512,
            name: None,
            disk_gb: None,
            firmware: None,
            user: None,
            ssh_keys: keys,
            extra_iso: None,
            network: None,
            ip: None,
            gateway: None,
            node: None,
            no_guest_agent: false,
            number: None,
        };
        // sin clave por defecto no falla: lo decide el servidor según la imagen
        assert!(
            create_request(args(vec![]), home.path())
                .unwrap()
                .ssh_keys
                .is_empty()
        );
        assert!(create_request(args(vec!["/no/existe".into()]), home.path()).is_err());
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        std::fs::write(home.path().join(".ssh/id_rsa.pub"), "ssh-rsa AAAA a@b\n").unwrap();
        assert_eq!(
            create_request(args(vec![]), home.path()).unwrap().ssh_keys,
            vec!["ssh-rsa AAAA a@b"]
        );
    }

    #[test]
    fn node_join_writes_key_csr_and_tls_files() {
        use std::os::unix::fs::PermissionsExt;
        let cli = Cli::try_parse_from([
            "nidal",
            "node",
            "join",
            "https://control:8443",
            "nidaljoin_x",
            "--name",
            "n2",
            "--url",
            "https://10.0.0.2:8443",
            "--ca-cert",
            "/ca.pem",
        ])
        .unwrap();
        let Cmd::Node(NodeCmd::Join { data_dir, .. }) = cli.command else {
            panic!("no es node join")
        };
        assert_eq!(data_dir, PathBuf::from("/var/lib/nidal"));

        let k = node_key("https://[::1]:8443").unwrap();
        assert_eq!(k.host, "::1");
        let k = node_key("https://nodo2.lan:8443").unwrap();
        assert_eq!(k.host, "nodo2.lan");
        let csr = rcgen::CertificateSigningRequestParams::from_pem(&k.csr).unwrap();
        assert!(matches!(
            &csr.params.subject_alt_names[..],
            [rcgen::SanType::DnsName(n)] if n.as_str() == "nodo2.lan"
        ));
        assert!(node_key("no es url").is_err());

        let dir = tempfile::tempdir().unwrap();
        let tls = dir.path().join("tls");
        std::fs::create_dir(&tls).unwrap();
        std::fs::write(tls.join("key.pem"), "vieja").unwrap();
        std::fs::set_permissions(tls.join("key.pem"), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        write_node_tls(dir.path(), &k, "CERT", "CA").unwrap();
        let key = tls.join("key.pem");
        assert_eq!(std::fs::read_to_string(&key).unwrap(), k.key);
        assert_eq!(
            std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read_to_string(tls.join("cert.pem")).unwrap(),
            "CERT"
        );
        assert_eq!(
            std::fs::read_to_string(tls.join("control-ca.pem")).unwrap(),
            "CA"
        );
        assert_eq!(
            std::fs::read_to_string(tls.join("sans")).unwrap(),
            "nodo2.lan"
        );
    }

    #[test]
    fn vm_path_rejects_unsafe_names() {
        assert!(vm_path("web-1").is_ok());
        for bad in ["", "../x", "a/b", "a?b"] {
            assert!(vm_path(bad).is_err(), "{bad}");
        }
    }
}
