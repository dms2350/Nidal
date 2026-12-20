//! CLI `nidal`.

mod config;

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};
use config::Config;
use nidal_common::{CreateInstanceRequest, Firmware, ImageFormat, Instance};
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
    /// Gestión de máquinas virtuales.
    #[command(subcommand)]
    Vm(VmCmd),
}

#[derive(Debug, Subcommand)]
enum VmCmd {
    Create(CreateArgs),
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
}

fn parse_firmware(s: &str) -> Result<Firmware, String> {
    match s {
        "bios" => Ok(Firmware::Bios),
        "uefi" => Ok(Firmware::Uefi),
        _ => Err("debe ser bios o uefi".into()),
    }
}

#[tokio::main]
async fn main() {
    if let Err(e) = run(Cli::parse()).await {
        eprintln!("error: {e:#}");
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
    }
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
    let mut msg = body["error"]
        .as_str()
        .unwrap_or("error desconocido")
        .to_owned();
    for f in body["fields"].as_array().into_iter().flatten() {
        msg += &format!(
            "\n  {}: {}",
            f["field"].as_str().unwrap_or("?"),
            f["message"].as_str().unwrap_or("")
        );
    }
    bail!("{status}: {msg}")
}

fn read_password() -> anyhow::Result<String> {
    match std::env::var("NIDAL_PASSWORD") {
        Ok(p) if !p.is_empty() => Ok(p),
        _ => Ok(rpassword::prompt_password("Contraseña: ")?),
    }
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map_or_else(|_| "host".into(), |h| h.trim().to_owned())
}

async fn login(server: String, ca_cert: PathBuf, user: String) -> anyhow::Result<()> {
    let server = server.trim_end_matches('/').to_owned();
    let http = client(&ca_cert)?;
    let res = check(
        http.post(format!("{server}/api/auth/login"))
            .json(&json!({"username": user, "password": read_password()?}))
            .send()
            .await
            .context("no se pudo conectar con el servidor")?,
    )
    .await?;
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
    println!("Sesión guardada en {}", config::default_path()?.display());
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

/// Nombre o UUID: se interpola en la URL, así que solo caracteres seguros.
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

fn create_request(args: CreateArgs, home: &Path) -> anyhow::Result<CreateInstanceRequest> {
    let paths = if args.ssh_keys.is_empty() {
        default_ssh_keys(home)
    } else {
        args.ssh_keys
    };
    let ssh_keys = paths
        .iter()
        .map(|p| {
            Ok(std::fs::read_to_string(p)
                .with_context(|| p.display().to_string())?
                .trim()
                .to_owned())
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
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
    })
}

async fn vm(cmd: VmCmd) -> anyhow::Result<()> {
    let api = Api::load()?;
    match cmd {
        VmCmd::Create(args) => {
            let home = PathBuf::from(std::env::var_os("HOME").context("HOME no está definido")?);
            let req = create_request(args, &home)?;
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
            print!("{} {:?} ip={ip}", vm.name, vm.observed_state);
            // Una VM desde ISO no tiene usuario ni claves: se entra por la consola.
            if vm.image_format == ImageFormat::Qcow2 {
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
                "{:<20} {:<12} {:>4} {:>7}  {:<15} STATE",
                "NAME", "IMAGE", "CPU", "RAM", "IP"
            );
            for v in vms {
                let state = serde_json::to_value(v.observed_state)?;
                println!(
                    "{:<20} {:<12} {:>4} {:>7}  {:<15} {}",
                    v.name,
                    v.image,
                    v.vcpus,
                    v.memory_mb,
                    v.ip.as_deref().unwrap_or("dhcp"),
                    state.as_str().unwrap_or("?")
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
            println!("{vm}: iniciada");
        }
        VmCmd::Stop { vm, force } => {
            let req = api
                .req(Method::POST, &format!("{}/stop", vm_path(&vm)?))
                .json(&json!({"force": force}));
            check(req.send().await?).await?;
            println!("{vm}: detenida");
        }
        VmCmd::Delete { vm } => {
            check(api.req(Method::DELETE, &vm_path(&vm)?).send().await?).await?;
            println!("{vm}: borrada");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
            args,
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
    fn vm_path_rejects_unsafe_names() {
        assert!(vm_path("web-1").is_ok());
        for bad in ["", "../x", "a/b", "a?b"] {
            assert!(vm_path(bad).is_err(), "{bad}");
        }
    }
}
