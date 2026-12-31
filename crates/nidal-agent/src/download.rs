//! Descarga de ISOs y discos por URL sin SSRF: el agente corre como root, así que una URL no puede hacer
//! que el nodo consulte redes internas, metadatos de la nube ni el propio host.
//!
//! Defensa en capas: la URL se valida (esquema, credenciales, IP literal), el resolver de DNS
//! rechaza cualquier nombre que apunte a una dirección no pública (se conecta a lo comprobado,
//! sin ventana para *DNS rebinding*), las redirecciones se vuelven a comprobar y se ignora el
//! proxy del entorno.
//!
//! Con el proxy de las opciones, lo mismo: el nombre se resuelve y se comprueba aquí, y al proxy solo se le
//! pide un túnel a esa IP. Si lo resolviera él, un nombre que apunte a la red interna serviría para entrar.

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::StreamExt;
use hyper::Uri;
use hyper::http::{Request, header};
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioIo};
use nidal_common::{
    DownloadSpec, ImageError, Progress, Proxy, VERSION, is_container_image, is_image_name,
    is_iso_name, is_public_ip, validate_download_url,
};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::{Attempt, Policy};
use sha2::{Digest, Sha256, Sha512};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::import;
use crate::storage::{self, Partial, StorageError};

const MAX_REDIRECTS: usize = 5;
const PROGRESS_EVERY: Duration = Duration::from_secs(1);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("URL no válida: {0}")]
    Invalid(String),
    #[error("dirección bloqueada: {0}")]
    Blocked(String),
    #[error("HTTP: {0}")]
    Http(String),
    #[error("el servidor respondió {0}")]
    Status(u16),
    #[error("la suma de comprobación no coincide: esperado {expected}, obtenido {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
}

/// `reqwest::Error` solo muestra "error sending request"; la causa (p. ej. el resolver) va en la cadena.
impl From<reqwest::Error> for DownloadError {
    fn from(e: reqwest::Error) -> Self {
        DownloadError::Http(chain(&e))
    }
}

fn chain(e: &dyn std::error::Error) -> String {
    let mut msg = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        source = s.source();
    }
    msg
}

impl From<ImageError> for DownloadError {
    fn from(e: ImageError) -> Self {
        StorageError::Image(e).into()
    }
}

/// Resuelve con el sistema y falla si alguna dirección no es pública.
async fn public_addrs(host: &str, port: u16) -> Result<Vec<SocketAddr>, DownloadError> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await?.collect();
    if let Some(bad) = addrs.iter().find(|a| !is_public_ip(a.ip())) {
        return Err(DownloadError::Blocked(format!(
            "{host} resuelve a {} (no es una dirección pública)",
            bad.ip()
        )));
    }
    Ok(addrs)
}

struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs = public_addrs(&host, 0).await?;
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// Veredicto de una redirección: pocos saltos, solo http(s) y, si el destino es una IP literal
/// (reqwest no la pasa por el resolver), pública.
fn redirect_verdict(
    hops: usize,
    url: &reqwest::Url,
    allow_private: bool,
) -> Result<(), DownloadError> {
    if hops >= MAX_REDIRECTS {
        return Err(DownloadError::Invalid("demasiadas redirecciones".into()));
    }
    if !matches!(url.scheme(), "http" | "https") {
        return Err(DownloadError::Blocked(format!(
            "redirección a {}://",
            url.scheme()
        )));
    }
    let literal = url
        .host_str()
        .and_then(|h| h.trim_matches(['[', ']']).parse::<IpAddr>().ok());
    if !allow_private && literal.is_some_and(|ip| !is_public_ip(ip)) {
        let host = url.host_str().unwrap_or_default();
        return Err(DownloadError::Blocked(format!("redirección a {host}")));
    }
    Ok(())
}

fn check_redirect(attempt: Attempt<'_>, allow_private: bool) -> reqwest::redirect::Action {
    match redirect_verdict(attempt.previous().len(), attempt.url(), allow_private) {
        Ok(()) => attempt.follow(),
        Err(e) => attempt.error(e),
    }
}

fn client(allow_private: bool) -> Result<reqwest::Client, reqwest::Error> {
    let mut b = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .user_agent(format!("nidal/{VERSION}"))
        .redirect(Policy::custom(move |a| check_redirect(a, allow_private)));
    if !allow_private {
        b = b.dns_resolver(PublicOnly);
    }
    b.build()
}

/// Conexión con `to`, ya comprobado, a través del proxy.
async fn tunnel(proxy: &Proxy, to: SocketAddr) -> Result<TcpStream, DownloadError> {
    let fail = |e: String| DownloadError::Http(format!("proxy {}: {e}", proxy.address));
    let url = reqwest::Url::parse(&proxy.address).map_err(|e| fail(e.to_string()))?;
    let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
    let port = url.port_or_known_default().unwrap_or(80);
    let open = async {
        let mut c = TcpStream::connect((host, port)).await?;
        let mut ask = format!("CONNECT {to} HTTP/1.1\r\nHost: {to}\r\n");
        if !proxy.username.is_empty() {
            let who = STANDARD.encode(format!("{}:{}", proxy.username, proxy.password));
            ask += &format!("Proxy-Authorization: Basic {who}\r\n");
        }
        c.write_all(format!("{ask}\r\n").as_bytes()).await?;
        // De uno en uno: lo que venga detrás ya es del destino.
        let mut head = vec![];
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() == 8 << 10 {
                return Err(std::io::Error::other("respuesta demasiado larga"));
            }
            head.push(c.read_u8().await?);
        }
        std::io::Result::Ok((c, head))
    };
    let (c, head) = match timeout(CONNECT_TIMEOUT, open).await {
        Ok(r) => r.map_err(|e| fail(e.to_string()))?,
        Err(_) => return Err(fail("no contesta".into())),
    };
    let head = String::from_utf8_lossy(&head);
    let first = head.lines().next().unwrap_or_default();
    match first.split(' ').nth(1).unwrap_or_default() {
        s if s.len() == 3 && s.starts_with('2') => Ok(c),
        "407" => Err(fail("no acepta el usuario o la contraseña".into())),
        s => Err(fail(format!(
            "no deja conectar con {to} (respuesta {})",
            s.chars().take(3).collect::<String>()
        ))),
    }
}

/// `GET` a través del proxy, siguiendo redirecciones: cada salto se resuelve y se comprueba aquí.
async fn get_through(
    proxy: Proxy,
    mut url: reqwest::Url,
) -> Result<reqwest::Response, DownloadError> {
    let connect = tower::service_fn(move |to: Uri| {
        let proxy = proxy.clone();
        async move {
            let host = to.host().unwrap_or_default().trim_matches(['[', ']']);
            let https = to.scheme_str() == Some("https");
            let port = to.port_u16().unwrap_or(if https { 443 } else { 80 });
            let mut addrs = public_addrs(host, port).await.map_err(|e| match e {
                DownloadError::Io(e) => DownloadError::Http(format!(
                    "este nodo no encuentra {host}, y con un proxy también tiene que comprobar su dirección: {e}"
                )),
                e => e,
            })?;
            // Muchos proxies no salen por IPv6.
            addrs.sort_by_key(SocketAddr::is_ipv6);
            let mut last = DownloadError::Http(format!("{host} no tiene ninguna dirección"));
            for addr in addrs {
                match tunnel(&proxy, addr).await {
                    Ok(c) => return Ok(TokioIo::new(c)),
                    Err(e) => last = e,
                }
            }
            Err(last)
        }
    });
    let https = hyper_rustls::HttpsConnectorBuilder::new()
        .with_provider_and_platform_verifier(rustls::crypto::aws_lc_rs::default_provider())
        .map_err(|e| DownloadError::Http(e.to_string()))?
        .https_or_http()
        .enable_http1()
        .wrap_connector(connect);
    let client = Client::builder(TokioExecutor::new()).build::<_, reqwest::Body>(https);
    let mut hops = 0;
    loop {
        url.set_fragment(None);
        let req = Request::get(url.as_str())
            .header(header::USER_AGENT, format!("nidal/{VERSION}"))
            .body(reqwest::Body::default())
            .map_err(|e| DownloadError::Invalid(e.to_string()))?;
        let res = timeout(READ_TIMEOUT, client.request(req))
            .await
            .map_err(|_| DownloadError::Http(format!("{url} no contesta")))?
            .map_err(|e| DownloadError::Http(chain(&e)))?;
        let next = match res.status().as_u16() {
            301 | 302 | 303 | 307 | 308 => res.headers().get(header::LOCATION),
            _ => None,
        };
        let Some(next) = next else {
            return Ok(res.map(reqwest::Body::wrap).into());
        };
        let next = next.to_str().ok().and_then(|n| url.join(n).ok());
        url = next.ok_or_else(|| DownloadError::Invalid("redirección no válida".into()))?;
        hops += 1;
        redirect_verdict(hops, &url, false)?;
        // No van a ninguna parte: los pone quien redirige.
        let _ = url.set_username("");
        let _ = url.set_password(None);
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Con `allow_private` solo cambia la comprobación de la IP literal: esquema y credenciales
/// se exigen siempre.
fn parse_url(s: &str, allow_private: bool) -> Result<reqwest::Url, DownloadError> {
    match validate_download_url(s) {
        Ok(u) => Ok(u),
        Err(_) if allow_private => {
            let u = reqwest::Url::parse(s).map_err(|e| DownloadError::Invalid(e.to_string()))?;
            let ok = matches!(u.scheme(), "http" | "https")
                && u.host().is_some()
                && u.username().is_empty()
                && u.password().is_none();
            ok.then_some(u)
                .ok_or_else(|| DownloadError::Invalid("solo http(s) sin credenciales".into()))
        }
        Err(e) if e.message.contains("no pública") => Err(DownloadError::Blocked(e.message)),
        Err(e) => Err(DownloadError::Invalid(e.message)),
    }
}

async fn fetch(url: reqwest::Url, allow_private: bool) -> Result<reqwest::Response, DownloadError> {
    let proxy = if allow_private {
        nidal_common::proxy_for(url.as_str()).await
    } else {
        nidal_common::proxy()
    };
    let res = match proxy {
        Some(proxy) => get_through(proxy, url).await?,
        None => client(allow_private)?.get(url).send().await?,
    };
    if !res.status().is_success() {
        return Err(DownloadError::Status(res.status().as_u16()));
    }
    Ok(res)
}

/// La suma de `file` en un `SHA256SUMS` o `SHA512SUMS`: `<suma>  <fichero>`, o con `*` delante del nombre.
fn find_sum(sums: &str, file: &str) -> Option<String> {
    let line = |l: &str| {
        let (sum, name) = l.split_once(' ')?;
        let hex = sum.bytes().all(|b| b.is_ascii_hexdigit());
        let is_it = name.trim_start_matches([' ', '*']) == file;
        (is_it && hex && [64, 128].contains(&sum.len())).then(|| sum.to_owned())
    };
    sums.lines().find_map(line)
}

async fn small_text(url: &str, max: usize, allow_private: bool) -> Result<String, DownloadError> {
    let mut stream = fetch(parse_url(url, allow_private)?, allow_private)
        .await?
        .bytes_stream();
    let mut text = vec![];
    while let Some(chunk) = stream.next().await {
        text.extend_from_slice(&chunk?);
        if text.len() > max {
            return Err(DownloadError::Http(format!("{url} es demasiado grande")));
        }
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// La suma que tiene ahora en `sums` el fichero de `url`.
async fn published_sum(
    sums: &str,
    url: &reqwest::Url,
    allow_private: bool,
) -> Result<String, DownloadError> {
    let text = small_text(sums, 1 << 20, allow_private).await?;
    let file = url.path().rsplit('/').next().unwrap_or_default();
    find_sum(&text, file)
        .ok_or_else(|| DownloadError::Http(format!("{sums} no tiene la suma de {file}")))
}

/// Descarga `spec.url` y la publica como la imagen `spec.name`. Devuelve los bytes descargados. Si el futuro se
/// cancela (*drop*) o falla, el parcial se borra.
pub async fn download(
    data_dir: &std::path::Path,
    spec: &DownloadSpec,
    progress: mpsc::Sender<Progress>,
) -> Result<(u64, uuid::Uuid), DownloadError> {
    match download_once(data_dir, spec, progress.clone()).await {
        // Pudieron publicar otra versión entre leer su suma y bajar el fichero.
        Err(DownloadError::HashMismatch { .. })
            if spec.sums.is_some() || spec.url.starts_with(LXC) =>
        {
            let again =
                "la suma no coincide: se vuelve a intentar por si acaban de cambiar el fichero";
            let _ = progress.send(Progress::Log(again.into())).await;
            download_once(data_dir, spec, progress).await
        }
        r => r,
    }
}

/// Principio de la «dirección» de una plantilla del índice público: `lxc:debian:trixie`.
const LXC: &str = "lxc:";
const LXC_SERVER: &str = "https://images.linuxcontainers.org";

/// Dónde está ahora esa plantilla y su suma: el servidor solo guarda las tres últimas.
async fn find_lxc(want: &str) -> Result<(String, String), DownloadError> {
    let index = format!("{LXC_SERVER}/streams/v1/images.json");
    let text = small_text(&index, 32 << 20, false).await?;
    let index = serde_json::from_str(&text).map_err(|e| DownloadError::Http(e.to_string()))?;
    let (path, sum) = crate::containers::find_template(&index, want)
        .ok_or_else(|| DownloadError::Http(format!("{LXC_SERVER} no tiene la plantilla {want}")))?;
    Ok((format!("{LXC_SERVER}/{path}"), sum))
}

/// El token es el del fichero que queda por convertir, si es una plantilla de contenedor.
async fn download_once(
    data_dir: &std::path::Path,
    spec: &DownloadSpec,
    progress: mpsc::Sender<Progress>,
) -> Result<(u64, uuid::Uuid), DownloadError> {
    let found = match spec.url.strip_prefix(LXC) {
        Some(want) => {
            let (url, sum) = find_lxc(want).await?;
            Some(DownloadSpec {
                url,
                sha256: Some(sum),
                ..spec.clone()
            })
        }
        None => None,
    };
    let spec = found.as_ref().unwrap_or(spec);
    let iso = is_iso_name(&spec.name);
    if !iso && (!is_image_name(&spec.name) || spec.name.ends_with(".iso")) {
        return Err(ImageError::InvalidName.into());
    }
    let file_name = if iso {
        spec.name.clone()
    } else {
        format!("{}.qcow2", spec.name)
    };
    let url = parse_url(&spec.url, spec.allow_private)?;
    if let Some(sha) = &spec.sha256
        && (sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(DownloadError::Invalid("sha256 no válido".into()));
    }
    tokio::fs::create_dir_all(data_dir.join("images")).await?;
    if tokio::fs::try_exists(data_dir.join("images").join(&file_name)).await? {
        return Err(ImageError::AlreadyExists.into());
    }

    let expected = match &spec.sums {
        Some(sums) => Some(published_sum(sums, &url, spec.allow_private).await?),
        None => spec.sha256.clone(),
    };
    let _ = progress
        .send(Progress::Log(format!("descargando {url}")))
        .await;
    let res = fetch(url, spec.allow_private).await?;
    let total = res.content_length();
    if total.is_some_and(|t| t > spec.max_bytes) {
        return Err(ImageError::TooLarge.into());
    }

    storage::ensure_space(&data_dir.join("images"), total.unwrap_or(0)).await?;

    let token = uuid::Uuid::new_v4();
    let part = if iso {
        Partial::new(data_dir, &spec.name)
    } else {
        Partial(import::staged(data_dir, token))
    };
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part.0)
        .await?;
    let (mut got, mut hasher, mut last) = (0u64, Sha256::new(), Instant::now());
    let mut long = expected
        .as_ref()
        .filter(|sum| sum.len() == 128)
        .map(|_| Sha512::new());
    let mut stream = res.bytes_stream();
    while let Some(chunk) = timeout(READ_TIMEOUT, stream.next())
        .await
        .map_err(|_| DownloadError::Http("la descarga se ha parado".into()))?
    {
        let chunk = chunk?;
        got += chunk.len() as u64;
        if got > spec.max_bytes {
            return Err(ImageError::TooLarge.into());
        }
        hasher.update(&chunk);
        if let Some(long) = &mut long {
            long.update(&chunk);
        }
        file.write_all(&chunk).await?;
        if last.elapsed() >= PROGRESS_EVERY {
            last = Instant::now();
            let p = match total {
                Some(t) if t > 0 => Progress::Percent((got * 100 / t).min(100) as u8),
                _ => Progress::Bytes(got),
            };
            let _ = progress.send(p).await;
        }
    }
    file.sync_all().await?;
    drop(file);

    let sha256 = hex(&hasher.finalize());
    if let Some(expected) = &expected {
        let (kind, actual) = match long {
            Some(long) => ("sha512", hex(&long.finalize())),
            None => ("sha256", sha256.clone()),
        };
        if !expected.eq_ignore_ascii_case(&actual) {
            return Err(DownloadError::HashMismatch {
                expected: expected.to_ascii_lowercase(),
                actual,
            });
        }
        let _ = progress
            .send(Progress::Log(format!("{kind} verificado")))
            .await;
    }
    let _ = progress
        .send(Progress::Log(format!(
            "{got} bytes descargados (sha256 {sha256})"
        )))
        .await;
    if iso {
        storage::publish(data_dir, &part, &spec.name).await?;
    } else if is_container_image(&spec.name) {
        // La convierte `Agent::build_template`, que también la borra.
        std::mem::forget(part);
    } else {
        let _ = progress
            .send(Progress::Log("comprobando y convirtiendo el disco".into()))
            .await;
        // Desde aquí lo borra `import`.
        std::mem::forget(part);
        import::import(data_dir, token, &spec.name, progress).await?;
    }
    Ok((got, token))
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::Router;
    use axum::body::Body;
    use axum::http::header::LOCATION;
    use axum::http::{HeaderValue, StatusCode};
    use axum::response::Response;
    use axum::routing::get;

    use super::*;

    fn fake_iso() -> Vec<u8> {
        let mut v = vec![0u8; 40 * 1024];
        v[0x8001..0x8006].copy_from_slice(b"CD001");
        v
    }

    fn spec(url: String, name: &str) -> DownloadSpec {
        DownloadSpec {
            url,
            name: name.into(),
            sha256: None,
            sums: None,
            max_bytes: 1 << 20,
            allow_private: true,
        }
    }

    async fn serve(app: Router) -> SocketAddr {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await });
        addr
    }

    async fn iso_server() -> SocketAddr {
        serve(
            Router::new()
                .route("/x.iso", get(|| async { fake_iso() }))
                .route(
                    "/chunked.iso",
                    get(|| async {
                        // Sin Content-Length: el límite se aplica contando bytes.
                        let chunks = fake_iso()
                            .chunks(4096)
                            .map(|c| Ok::<_, std::io::Error>(c.to_vec()))
                            .collect::<Vec<_>>();
                        Body::from_stream(futures_util::stream::iter(chunks))
                    }),
                )
                .route(
                    "/redir",
                    get(|| async {
                        let mut r = Response::new(Body::empty());
                        *r.status_mut() = StatusCode::FOUND;
                        r.headers_mut()
                            .insert(LOCATION, HeaderValue::from_static("/x.iso"));
                        r
                    }),
                )
                .route(
                    "/slow.iso",
                    get(|| async {
                        let first = futures_util::stream::once(async {
                            Ok::<_, std::io::Error>(vec![0u8; 1024])
                        });
                        Body::from_stream(first.chain(futures_util::stream::pending()))
                    }),
                ),
        )
        .await
    }

    fn images(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_dir(dir.join("images"))
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    #[tokio::test]
    async fn private_destinations_are_rejected_without_connecting() {
        let tmp = tempfile::tempdir().unwrap();
        let (tx, _rx) = mpsc::channel(16);
        // Con allow_private = false, aunque haya un servidor escuchando.
        let addr = iso_server().await;
        for url in [
            format!("http://127.0.0.1:{}/x.iso", addr.port()),
            format!("http://localhost:{}/x.iso", addr.port()),
            format!("http://[::1]:{}/x.iso", addr.port()),
            "http://169.254.169.254/latest/meta-data".to_owned(),
            "file:///etc/passwd".to_owned(),
        ] {
            let mut s = spec(url.clone(), "x.iso");
            s.allow_private = false;
            let err = download(tmp.path(), &s, tx.clone()).await.unwrap_err();
            let msg = err.to_string();
            assert!(
                msg.contains("bloqueada") || msg.contains("solo se admiten"),
                "{url}: {msg}"
            );
        }
        // `localhost` falla en el resolver, no al conectar.
        let mut s = spec(format!("http://localhost:{}/x.iso", addr.port()), "x.iso");
        s.allow_private = false;
        let msg = download(tmp.path(), &s, tx).await.unwrap_err().to_string();
        assert!(msg.contains("bloqueada"), "{msg}");
        assert!(images(tmp.path()).is_empty());
    }

    #[tokio::test]
    async fn downloads_and_verifies_sha256() {
        let tmp = tempfile::tempdir().unwrap();
        let addr = iso_server().await;
        let (tx, mut rx) = mpsc::channel(16);
        let mut s = spec(format!("http://{addr}/x.iso"), "x.iso");
        s.sha256 = Some(sha(&fake_iso()).to_uppercase());
        let (n, _) = download(tmp.path(), &s, tx).await.unwrap();
        assert_eq!(n, fake_iso().len() as u64);
        assert_eq!(images(tmp.path()), ["x.iso"]);
        let mut logs = vec![];
        while let Ok(p) = rx.try_recv() {
            logs.push(p);
        }
        assert!(logs.iter().any(|p| matches!(p, Progress::Log(_))));

        // sigue redirecciones (a la misma máquina, con allow_private)
        let s = spec(format!("http://{addr}/redir"), "y.iso");
        download(tmp.path(), &s, mpsc::channel(16).0).await.unwrap();
    }

    #[tokio::test]
    async fn a_disk_is_checked_with_the_published_sums_and_converted() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let tmp = tempfile::tempdir().unwrap();
        let qcow2 = tmp.path().join("x.qcow2");
        let made = std::process::Command::new("qemu-img")
            .args(["create", "-q", "-f", "qcow2"])
            .arg(&qcow2)
            .arg("8M")
            .status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("sin qemu-img: test omitido");
            return;
        }
        let disk = std::fs::read(&qcow2).unwrap();
        let sums = |sum: String| format!("{}  otro.img\n{sum} *x.img\n", "0".repeat(sum.len()));
        let good = sums(hex(&Sha512::digest(&disk)));
        let (old, new) = (sums("1".repeat(64)), sums(sha(&disk)));
        // La primera vez dan todavía la suma de la versión anterior.
        let reads = std::sync::Arc::new(AtomicU32::new(0));
        let addr = serve(
            Router::new()
                .route("/x.img", get(move || async { disk }))
                .route("/SHA512SUMS", get(move || async { good }))
                .route("/OTRO", get(|| async { "nada" }))
                .route(
                    "/SHA256SUMS",
                    get(move || async move {
                        let first = reads.fetch_add(1, Ordering::SeqCst) == 0;
                        if first { old } else { new }
                    }),
                ),
        )
        .await;
        let ask = async |name: &str, sums: &str| {
            let mut s = spec(format!("http://{addr}/x.img"), name);
            s.sums = Some(format!("http://{addr}/{sums}"));
            download(tmp.path(), &s, mpsc::channel(64).0).await
        };
        ask("debian-13", "SHA512SUMS").await.unwrap();
        ask("ubuntu", "SHA256SUMS").await.unwrap();
        let e = ask("otra", "OTRO").await.unwrap_err().to_string();
        assert!(e.contains("no tiene la suma de x.img"), "{e}");
        let e = ask("debian-13", "SHA512SUMS").await.unwrap_err();
        assert!(e.to_string().contains("ya existe"), "{e}");
        let mut found = images(tmp.path());
        found.sort();
        assert_eq!(found, ["debian-13.qcow2", "ubuntu.qcow2"], "sin restos");
        // Sin permiso para redes privadas, tampoco se lee de ellas la suma.
        let mut s = spec("https://1.1.1.1/x.img".into(), "y");
        (s.sums, s.allow_private) = (Some(format!("http://{addr}/SHA512SUMS")), false);
        let e = download(tmp.path(), &s, mpsc::channel(64).0).await;
        assert!(e.unwrap_err().to_string().contains("bloqueada"));
    }

    #[tokio::test]
    async fn wrong_sha256_and_oversize_leave_no_files() {
        let tmp = tempfile::tempdir().unwrap();
        let addr = iso_server().await;
        let tx = mpsc::channel(16).0;

        let mut s = spec(format!("http://{addr}/x.iso"), "x.iso");
        s.sha256 = Some("0".repeat(64));
        let err = download(tmp.path(), &s, tx.clone()).await.unwrap_err();
        assert!(matches!(err, DownloadError::HashMismatch { .. }), "{err}");
        assert!(images(tmp.path()).is_empty());

        // Content-Length conocido: se rechaza antes de descargar.
        let mut s = spec(format!("http://{addr}/x.iso"), "x.iso");
        s.max_bytes = 1000;
        let err = download(tmp.path(), &s, tx.clone()).await.unwrap_err();
        assert!(
            matches!(
                err,
                DownloadError::Storage(StorageError::Image(ImageError::TooLarge))
            ),
            "{err}"
        );
        // Sin Content-Length: se corta al contar.
        let mut s = spec(format!("http://{addr}/chunked.iso"), "x.iso");
        s.max_bytes = 10_000;
        let err = download(tmp.path(), &s, tx.clone()).await.unwrap_err();
        assert!(
            matches!(
                err,
                DownloadError::Storage(StorageError::Image(ImageError::TooLarge))
            ),
            "{err}"
        );
        assert!(images(tmp.path()).is_empty());

        // 404 y sha256 mal formado
        let err = download(
            tmp.path(),
            &spec(format!("http://{addr}/no"), "x.iso"),
            tx.clone(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, DownloadError::Status(404)), "{err}");
        let mut s = spec(format!("http://{addr}/x.iso"), "x.iso");
        s.sha256 = Some("zz".into());
        assert!(matches!(
            download(tmp.path(), &s, tx).await,
            Err(DownloadError::Invalid(_))
        ));
    }

    #[tokio::test]
    async fn cancelling_removes_the_partial_file() {
        let tmp = tempfile::tempdir().unwrap();
        let addr = iso_server().await;
        let s = spec(format!("http://{addr}/slow.iso"), "slow.iso");
        let fut = download(tmp.path(), &s, mpsc::channel(16).0);
        // Espera a que exista el parcial y entonces suelta el futuro.
        let r = tokio::time::timeout(Duration::from_millis(800), fut).await;
        assert!(r.is_err(), "debería seguir descargando");
        assert!(images(tmp.path()).is_empty(), "{:?}", images(tmp.path()));
    }

    /// Un proxy que apunta lo que le piden y lleva todos los túneles a `to`.
    async fn fake_proxy(to: SocketAddr, answer: &'static str) -> (Proxy, mpsc::Receiver<String>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = Proxy {
            address: format!("http://{}", l.local_addr().unwrap()),
            username: "ana".into(),
            password: "se:creto".into(),
        };
        let (tx, rx) = mpsc::channel(16);
        tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                let mut head = vec![];
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(c.read_u8().await.unwrap());
                }
                tx.send(String::from_utf8(head).unwrap()).await.unwrap();
                c.write_all(format!("HTTP/1.1 {answer}\r\n\r\n").as_bytes())
                    .await
                    .unwrap();
                if answer.starts_with('2') {
                    let mut up = TcpStream::connect(to).await.unwrap();
                    tokio::spawn(async move {
                        let _ = tokio::io::copy_bidirectional(&mut c, &mut up).await;
                    });
                }
            }
        });
        (proxy, rx)
    }

    #[tokio::test]
    async fn the_proxy_only_gets_checked_public_addresses() {
        let to = |url: &'static str| {
            get(move || async move {
                (
                    StatusCode::FOUND,
                    [(LOCATION, HeaderValue::from_static(url))],
                )
            })
        };
        let web = serve(
            Router::new()
                .route("/x.iso", get(|| async { "hola" }))
                .route("/ok", to("/x.iso"))
                .route("/ip", to("http://169.254.169.254/latest"))
                .route("/nombre", to("http://localhost/x.iso"))
                .route("/otro", to("ftp://1.1.1.1/x.iso"))
                .route("/vueltas", to("/vueltas")),
        )
        .await;
        let u = |s: &str| s.parse::<reqwest::Url>().unwrap();
        let (proxy, mut asked) = fake_proxy(web, "200 OK").await;
        let res = get_through(proxy.clone(), u("http://1.1.1.1/ok"))
            .await
            .unwrap();
        assert_eq!(res.text().await.unwrap(), "hola");
        let head = asked.recv().await.unwrap();
        assert!(
            head.starts_with("CONNECT 1.1.1.1:80 HTTP/1.1\r\n"),
            "{head}"
        );
        assert!(head.contains("Basic YW5hOnNlOmNyZXRv\r\n"), "{head}");
        while asked.try_recv().is_ok() {}

        // Ni directamente ni tras una redirección: el proxy no recibe nada de esos destinos.
        for url in [
            "http://127.0.0.1/x",
            "http://localhost/x",
            "http://[::1]/x",
            "https://10.0.0.1/x",
        ] {
            let e = get_through(proxy.clone(), u(url)).await.unwrap_err();
            assert!(
                e.to_string().contains("no es una dirección pública"),
                "{url}: {e}"
            );
        }
        assert!(asked.try_recv().is_err());
        for path in ["ip", "nombre", "otro", "vueltas"] {
            let url = u(&format!("http://1.1.1.1/{path}"));
            get_through(proxy.clone(), url).await.unwrap_err();
        }
        while let Ok(head) = asked.try_recv() {
            assert!(head.starts_with("CONNECT 1.1.1.1:80 "), "{head}");
        }

        // Un proxy que se niega: se dice, sin su contraseña.
        for (answer, why) in [
            ("403 Forbidden", "no deja conectar con 1.1.1.1:443"),
            ("407 No", "contraseña"),
        ] {
            let (proxy, _asked) = fake_proxy(web, answer).await;
            let e = get_through(proxy, u("https://1.1.1.1/"))
                .await
                .unwrap_err()
                .to_string();
            assert!(e.contains(why) && !e.contains("creto"), "{e}");
        }
    }

    #[test]
    fn redirect_policy_rejects_private_and_foreign_schemes() {
        let u = |s: &str| s.parse::<reqwest::Url>().unwrap();
        for bad in [
            "http://169.254.169.254/",
            "http://[::1]/",
            "file:///etc/passwd",
            "ftp://x/",
        ] {
            assert!(redirect_verdict(1, &u(bad), false).is_err(), "{bad}");
        }
        assert!(redirect_verdict(1, &u("https://dl-cdn.alpinelinux.org/x.iso"), false).is_ok());
        assert!(redirect_verdict(1, &u("http://10.0.0.1/"), true).is_ok());
        assert!(redirect_verdict(MAX_REDIRECTS, &u("https://a.example/"), true).is_err());
    }
}
