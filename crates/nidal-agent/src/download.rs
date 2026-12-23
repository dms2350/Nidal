//! Descarga de ISOs por URL sin SSRF: el agente corre como root, así que una URL no puede hacer
//! que el nodo consulte redes internas, metadatos de la nube ni el propio host.
//!
//! Defensa en capas: la URL se valida (esquema, credenciales, IP literal), el resolver de DNS
//! rechaza cualquier nombre que apunte a una dirección no pública (se conecta a lo comprobado,
//! sin ventana para *DNS rebinding*), las redirecciones se vuelven a comprobar y se ignora el
//! proxy del entorno.

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use nidal_common::{
    DownloadSpec, ImageError, Progress, VERSION, is_iso_name, is_public_ip, validate_download_url,
};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::{Attempt, Policy};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

use crate::storage::{self, Partial, StorageError};

const MAX_REDIRECTS: usize = 5;
const PROGRESS_EVERY: Duration = Duration::from_secs(1);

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
    #[error("el sha256 no coincide: esperado {expected}, obtenido {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
}

/// `reqwest::Error` solo muestra "error sending request"; la causa (p. ej. el resolver) va en la cadena.
impl From<reqwest::Error> for DownloadError {
    fn from(e: reqwest::Error) -> Self {
        let mut msg = e.to_string();
        let mut source = std::error::Error::source(&e);
        while let Some(s) = source {
            msg.push_str(": ");
            msg.push_str(&s.to_string());
            source = std::error::Error::source(s);
        }
        DownloadError::Http(msg)
    }
}

impl From<ImageError> for DownloadError {
    fn from(e: ImageError) -> Self {
        StorageError::Image(e).into()
    }
}

/// Resuelve con el sistema y falla si alguna dirección no es pública.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            if let Some(bad) = addrs.iter().find(|a| !is_public_ip(a.ip())) {
                return Err(DownloadError::Blocked(format!(
                    "{host} resuelve a {} (no es una dirección pública)",
                    bad.ip()
                ))
                .into());
            }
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
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .user_agent(format!("nidal/{VERSION}"))
        .redirect(Policy::custom(move |a| check_redirect(a, allow_private)));
    if !allow_private {
        b = b.dns_resolver(PublicOnly);
    }
    b.build()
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

/// Descarga `spec.url` a `images/<spec.name>`. Devuelve los bytes escritos. Si el futuro se
/// cancela (*drop*) o falla, el parcial se borra.
pub async fn download(
    data_dir: &std::path::Path,
    spec: &DownloadSpec,
    progress: mpsc::Sender<Progress>,
) -> Result<u64, DownloadError> {
    if !is_iso_name(&spec.name) {
        return Err(ImageError::InvalidName.into());
    }
    let url = parse_url(&spec.url, spec.allow_private)?;
    if let Some(sha) = &spec.sha256
        && (sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(DownloadError::Invalid("sha256 no válido".into()));
    }
    tokio::fs::create_dir_all(data_dir.join("images")).await?;
    if tokio::fs::try_exists(data_dir.join("images").join(&spec.name)).await? {
        return Err(ImageError::AlreadyExists.into());
    }

    let _ = progress
        .send(Progress::Log(format!("descargando {url}")))
        .await;
    let res = client(spec.allow_private)?.get(url).send().await?;
    if !res.status().is_success() {
        return Err(DownloadError::Status(res.status().as_u16()));
    }
    let total = res.content_length();
    if total.is_some_and(|t| t > spec.max_bytes) {
        return Err(ImageError::TooLarge.into());
    }

    storage::ensure_space(&data_dir.join("images"), total.unwrap_or(0)).await?;

    let part = Partial::new(data_dir, &spec.name);
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part.0)
        .await?;
    let (mut got, mut hasher, mut last) = (0u64, Sha256::new(), Instant::now());
    let mut stream = res.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        got += chunk.len() as u64;
        if got > spec.max_bytes {
            return Err(ImageError::TooLarge.into());
        }
        hasher.update(&chunk);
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

    let actual = hex(&hasher.finalize());
    if let Some(expected) = &spec.sha256 {
        if !expected.eq_ignore_ascii_case(&actual) {
            return Err(DownloadError::HashMismatch {
                expected: expected.to_ascii_lowercase(),
                actual,
            });
        }
        let _ = progress
            .send(Progress::Log("sha256 verificado".into()))
            .await;
    }
    storage::publish(data_dir, &part, &spec.name).await?;
    let _ = progress
        .send(Progress::Log(format!(
            "{got} bytes guardados (sha256 {actual})"
        )))
        .await;
    Ok(got)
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
        let n = download(tmp.path(), &s, tx).await.unwrap();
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
