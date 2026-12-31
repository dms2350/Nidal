//! Certificado que Nidal pide y renueva solo, con ACME y comprobación por DNS (docs/fase62-plan.md).
//!
//! El que hay puesto no se toca hasta tener el nuevo comprobado, y va por el mismo camino que uno puesto a mano.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Query, State};
use axum::http::{Request, Response, StatusCode};
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, BodyWrapper, BytesResponse, ChallengeType,
    HttpClient, Identifier, NewAccount, NewOrder, Order, OrderStatus, RetryPolicy,
};
use nidal_common::{DEFAULT_PROJECT_ID, FieldError, Progress, VERSION, is_domain};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{OwnedMutexGuard, mpsc};
use tracing::error;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::certificate::{self, CertificateInfo};
use super::tasks::TaskRef;
use crate::AppState;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;
use crate::tasks;

const KIND: &str = "certificate_order";
/// Candado de la configuración y del pedido en curso, en `AppState::locks`.
const LOCK: Uuid = Uuid::from_u128(62);
const CHECK_EVERY: Duration = Duration::from_secs(600);
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// Marca los TXT de Nidal en Cloudflare: solo se borran esos.
const COMMENT: &str = "Nidal ACME";
const DUCKDNS: &str = ".duckdns.org";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_acme, put_acme, delete_acme))
        .routes(routes!(get_terms))
        .routes(routes!(order_certificate))
}

/// Direcciones de los servicios de fuera. Solo las cambian las pruebas.
pub struct Endpoints {
    letsencrypt: String,
    staging: String,
    duckdns: String,
    cloudflare: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            letsencrypt: "https://acme-v02.api.letsencrypt.org/directory".into(),
            staging: "https://acme-staging-v02.api.letsencrypt.org/directory".into(),
            duckdns: "https://www.duckdns.org".into(),
            cloudflare: "https://api.cloudflare.com/client/v4".into(),
        }
    }
}

impl Endpoints {
    fn directory(&self, a: Authority) -> &str {
        match a {
            Authority::Letsencrypt => &self.letsencrypt,
            Authority::Staging => &self.staging,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Authority {
    Letsencrypt,
    /// El entorno de pruebas de Let's Encrypt: sus certificados no los conoce ningún navegador.
    Staging,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Provider {
    Duckdns,
    Cloudflare,
}

/// Lo guardado en `projects.acme`, con las claves dentro: no sale por la API.
#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    email: String,
    authority: Authority,
    domain: String,
    provider: Provider,
    token: String,
    wait_secs: u16,
    /// Condiciones aceptadas y cuándo.
    terms: String,
    terms_at: i64,
    /// Cuenta en la autoridad, con su clave; `None` hasta el primer pedido.
    account: Option<Value>,
    /// Se renueva y se reintenta solo.
    enabled: bool,
    /// El certificado de ahora salió de aquí.
    issued: bool,
    /// Pedidos seguidos sin acabar bien.
    failures: u32,
    next_at: Option<i64>,
    /// La autoridad ha dicho que no se le pida nada antes.
    limited_until: Option<i64>,
}

#[derive(Serialize, ToSchema)]
struct AcmeView {
    email: String,
    authority: Authority,
    domain: String,
    provider: Provider,
    has_token: bool,
    wait_secs: u16,
    /// Las condiciones que se aceptaron, y cuándo (segundos Unix).
    terms: String,
    terms_at: i64,
    /// Se renueva solo. Se apaga al quitar el certificado o al poner otro a mano.
    enabled: bool,
    /// Cuándo se pedirá solo la próxima vez.
    next_at: Option<i64>,
    /// Se está pidiendo ahora.
    running: bool,
    /// Cuándo acabó el último pedido, y por qué falló si falló.
    last_at: Option<i64>,
    error: Option<String>,
}

#[derive(Deserialize, ToSchema)]
struct AcmeRequest {
    /// Para la cuenta en la autoridad.
    email: String,
    authority: Authority,
    /// Un nombre completo, sin comodín.
    domain: String,
    provider: Provider,
    /// DuckDNS: la clave de la cuenta. Cloudflare: un token que pueda editar el DNS de esa zona. Sin ella sigue la que
    /// hay, si el proveedor es el mismo.
    #[serde(default)]
    token: Option<String>,
    /// Segundos entre poner el registro y avisar a la autoridad.
    #[serde(default = "default_wait")]
    wait_secs: u16,
    /// Dirección de las condiciones que el usuario acepta, la de `/api/acme/terms`. Hace falta la primera vez y al
    /// cambiar de correo o de autoridad.
    #[serde(default)]
    accepted_terms: Option<String>,
}

fn default_wait() -> u16 {
    30
}

#[derive(Deserialize, IntoParams)]
struct TermsParams {
    #[param(inline)]
    authority: Authority,
}

#[derive(Serialize, ToSchema)]
struct Terms {
    url: String,
}

async fn load(s: &AppState) -> Result<Option<Saved>, ApiError> {
    let raw: Option<String> = sqlx::query_scalar("SELECT acme FROM projects WHERE id = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .fetch_one(&s.pool)
        .await?;
    raw.map(|r| serde_json::from_str(&r))
        .transpose()
        .map_err(|e| ApiError::Internal(format!("certificado automático guardado: {e}")))
}

async fn save(s: &AppState, c: Option<&Saved>) -> Result<(), ApiError> {
    let raw = c.map(serde_json::to_string).transpose();
    let raw = raw.map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query("UPDATE projects SET acme = ? WHERE id = ?")
        .bind(raw)
        .bind(DEFAULT_PROJECT_ID.to_string())
        .execute(&s.pool)
        .await?;
    Ok(())
}

/// Turno para cambiar el certificado o su configuración: durante un pedido no se puede.
pub(super) fn turn(s: &AppState) -> Result<OwnedMutexGuard<()>, ApiError> {
    s.locks.try_lock(LOCK).ok_or_else(|| {
        ApiError::Conflict("se está pidiendo el certificado: espera a que acabe".into())
    })
}

/// Deja de renovar: el certificado lo lleva ahora el usuario. Con el turno cogido.
pub(super) async fn stop(s: &AppState) -> Result<(), ApiError> {
    let Some(mut c) = load(s).await? else {
        return Ok(());
    };
    (c.enabled, c.issued, c.failures, c.next_at) = (false, false, 0, None);
    save(s, Some(&c)).await
}

/// Cuándo toca renovar: con un tercio de vida por delante, o la mitad si dura menos de 10 días.
fn renew_at(c: &CertificateInfo) -> i64 {
    let life = c.expires_at - c.not_before;
    c.expires_at - if life < 10 * DAY { life / 2 } else { life / 3 }
}

/// Espera tras `failures` fallos seguidos: 1, 2, 4, 8 y 16 horas, y después un día.
fn backoff(failures: u32) -> i64 {
    (HOUR << failures.saturating_sub(1).min(5)).min(DAY)
}

async fn client(url: &str) -> anyhow::Result<reqwest::Client> {
    let proxy = nidal_common::proxy_for(url).await;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(format!("nidal/{VERSION}"))
        // Las claves no se van detrás de una redirección.
        .redirect(reqwest::redirect::Policy::none());
    Ok(super::about::through(client, proxy)?.build()?)
}

/// `reqwest` para `instant-acme`; apunta hasta cuándo pide esperar la autoridad.
struct Http {
    client: reqwest::Client,
    retry_at: Arc<AtomicI64>,
}

type AcmeError = instant_acme::Error;

impl HttpClient for Http {
    fn request(
        &self,
        req: Request<BodyWrapper<Bytes>>,
    ) -> Pin<Box<dyn Future<Output = Result<BytesResponse, AcmeError>> + Send>> {
        let (client, retry_at) = (self.client.clone(), self.retry_at.clone());
        Box::pin(async move {
            let (parts, body) = req.into_parts();
            let body = axum::body::to_bytes(Body::new(body), usize::MAX).await;
            let body = body.map_err(|e| AcmeError::Other(Box::new(e)))?;
            let other = |e: reqwest::Error| AcmeError::Other(Box::new(e));
            let req =
                reqwest::Request::try_from(Request::from_parts(parts, body)).map_err(other)?;
            let res = client.execute(req).await.map_err(other)?;
            if matches!(res.status().as_u16(), 429 | 503) {
                let secs = res.headers().get("retry-after");
                let secs = secs.and_then(|v| v.to_str().ok()?.trim().parse::<u32>().ok());
                if let Some(secs) = secs {
                    retry_at.store(now() + i64::from(secs), Ordering::Relaxed);
                }
            }
            Ok(BytesResponse::from(Response::<reqwest::Body>::from(res)))
        })
    }
}

/// El error de la autoridad, con sus palabras.
fn authority_error(e: AcmeError) -> anyhow::Error {
    match e {
        AcmeError::Api(p) => {
            anyhow::anyhow!("la autoridad respondió: {}", p.detail.unwrap_or_default())
        }
        AcmeError::Timeout(_) => anyhow::anyhow!("la autoridad no ha acabado a tiempo"),
        e => anyhow::Error::from(e).context("no se pudo hablar con la autoridad"),
    }
}

/// Donde se pone el TXT que mira la autoridad.
struct Dns<'a> {
    c: &'a Saved,
    base: &'a str,
    http: reqwest::Client,
}

impl<'a> Dns<'a> {
    async fn new(s: &'a AppState, c: &'a Saved) -> anyhow::Result<Self> {
        let base = match c.provider {
            Provider::Duckdns => &s.acme.duckdns,
            Provider::Cloudflare => &s.acme.cloudflare,
        };
        let http = client(base).await?;
        Ok(Dns { c, base, http })
    }

    async fn set(&self, value: &str) -> anyhow::Result<()> {
        match self.c.provider {
            Provider::Duckdns => self.duckdns(&[("txt", value)]).await,
            Provider::Cloudflare => {
                let zone = self.zone().await?;
                // Lo que dejara un pedido cortado.
                self.remove_ours(&zone).await?;
                let record = json!({
                    "type": "TXT",
                    "name": self.name(),
                    "content": format!("\"{value}\""),
                    "ttl": 60,
                    "comment": COMMENT,
                });
                let path = format!("/zones/{zone}/dns_records");
                let req = self.http.post(format!("{}{path}", self.base));
                self.cloudflare(req.json(&record)).await.map(drop)
            }
        }
    }

    async fn clear(&self) -> anyhow::Result<()> {
        match self.c.provider {
            Provider::Duckdns => self.duckdns(&[("txt", ""), ("clear", "true")]).await,
            Provider::Cloudflare => {
                let zone = self.zone().await?;
                self.remove_ours(&zone).await
            }
        }
    }

    fn name(&self) -> String {
        format!("_acme-challenge.{}", self.c.domain)
    }

    /// <https://www.duckdns.org/spec.jsp>: el TXT es uno por dominio y vale también para lo que cuelga de él.
    async fn duckdns(&self, what: &[(&str, &str)]) -> anyhow::Result<()> {
        let sub = self.c.domain.trim_end_matches(DUCKDNS);
        let sub = sub.rsplit('.').next().unwrap_or(sub);
        let res = self
            .http
            .get(format!("{}/update", self.base))
            .query(&[("domains", sub), ("token", &self.c.token)])
            .query(what)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status);
        // Sin la URL, que lleva la clave.
        let res = res.map_err(|e| anyhow::Error::from(e.without_url()).context("DuckDNS"))?;
        let body = res.text().await.map_err(reqwest::Error::without_url)?;
        ensure!(
            body.trim_start().starts_with("OK"),
            "DuckDNS no acepta el cambio: mira que «{sub}» sea de tu cuenta y que la clave sea la suya"
        );
        Ok(())
    }

    /// <https://developers.cloudflare.com/api/>: todo responde con `success`, `errors` y `result`.
    async fn cloudflare(&self, req: reqwest::RequestBuilder) -> anyhow::Result<Value> {
        let res = req.bearer_auth(&self.c.token).send().await;
        let res = res.map_err(|e| anyhow::Error::from(e.without_url()).context("Cloudflare"))?;
        let status = res.status();
        let mut body: Value = res.json().await.unwrap_or_default();
        if body["success"] != true {
            let why = body["errors"][0]["message"].as_str().unwrap_or_default();
            bail!("Cloudflare respondió {status}: {why}");
        }
        Ok(body["result"].take())
    }

    /// La zona de Cloudflare donde está el dominio: él mismo o uno de los que tiene por encima.
    async fn zone(&self) -> anyhow::Result<String> {
        let mut name = self.c.domain.as_str();
        while name.contains('.') {
            let req = self.http.get(format!("{}/zones", self.base));
            let found = self.cloudflare(req.query(&[("name", name)])).await?;
            if let Some(id) = found[0]["id"].as_str() {
                return Ok(id.to_owned());
            }
            name = name.split_once('.').map_or("", |(_, parent)| parent);
        }
        bail!(
            "el token de Cloudflare no llega a ninguna zona de {}",
            self.c.domain
        )
    }

    async fn remove_ours(&self, zone: &str) -> anyhow::Result<()> {
        let url = format!("{}/zones/{zone}/dns_records", self.base);
        let req = self.http.get(&url).query(&[
            ("type", "TXT"),
            ("name.exact", &self.name()),
            ("comment.exact", COMMENT),
        ]);
        let found = self.cloudflare(req).await?;
        for r in found.as_array().into_iter().flatten() {
            // Aunque el filtro no se aplicara, un registro de otro no se toca.
            if let (Some(id), Some(COMMENT)) = (r["id"].as_str(), r["comment"].as_str()) {
                self.cloudflare(self.http.delete(format!("{url}/{id}")))
                    .await?;
            }
        }
        Ok(())
    }
}

async fn log(tx: &mpsc::Sender<Progress>, percent: u8, line: String) {
    let _ = tx.send(Progress::Log(line)).await;
    let _ = tx.send(Progress::Percent(percent)).await;
}

const POLL: RetryPolicy = RetryPolicy::new().timeout(Duration::from_secs(180));

/// Demuestra a la autoridad que el dominio es del usuario.
async fn prove(
    order: &mut Order,
    dns: &Dns<'_>,
    tx: &mpsc::Sender<Progress>,
) -> anyhow::Result<()> {
    let mut all = order.authorizations();
    while let Some(authz) = all.next().await {
        let mut authz = authz.map_err(authority_error)?;
        if authz.status == AuthorizationStatus::Valid {
            continue;
        }
        let mut challenge = authz
            .challenge(ChallengeType::Dns01)
            .context("la autoridad no ofrece la comprobación por DNS")?;
        dns.set(&challenge.key_authorization().dns_value()).await?;
        let wait = dns.c.wait_secs;
        log(
            tx,
            30,
            format!("registro {} puesto; espera de {wait} s", dns.name()),
        )
        .await;
        tokio::time::sleep(Duration::from_secs(wait.into())).await;
        challenge.set_ready().await.map_err(authority_error)?;
    }
    if order.poll_ready(&POLL).await.map_err(authority_error)? == OrderStatus::Ready {
        return Ok(());
    }
    // El motivo está en la comprobación, no en el pedido.
    let mut all = order.authorizations();
    while let Some(Ok(mut authz)) = all.next().await {
        let state = authz.refresh().await.map_err(authority_error)?;
        let problem = state.challenges.iter().find_map(|c| c.error.as_ref());
        if let Some(why) = problem.and_then(|p| p.detail.as_ref()) {
            bail!("la autoridad no ha visto bien el registro: {why}");
        }
    }
    bail!("la autoridad no ha dado por bueno el dominio")
}

/// Pide el certificado y lo pone.
async fn obtain(
    s: &AppState,
    c: &mut Saved,
    retry_at: Arc<AtomicI64>,
    tx: &mpsc::Sender<Progress>,
) -> anyhow::Result<CertificateInfo> {
    let directory = s.acme.directory(c.authority).to_owned();
    let http = Http {
        client: client(&directory).await?,
        retry_at,
    };
    let builder = Account::builder_with_http(Box::new(http));
    let account = match &c.account {
        Some(saved) => {
            let saved: AccountCredentials =
                serde_json::from_value(saved.clone()).context("cuenta guardada")?;
            builder
                .from_credentials(saved)
                .await
                .map_err(authority_error)?
        }
        None => {
            let new = NewAccount {
                contact: &[&format!("mailto:{}", c.email)],
                terms_of_service_agreed: true,
                only_return_existing: false,
            };
            let made = builder.create(&new, directory, None).await;
            let (account, credentials) = made.map_err(authority_error)?;
            // Ya: perderla obligaría a crear otra en cada intento, y también tienen límite.
            c.account = Some(serde_json::to_value(credentials)?);
            save(s, Some(c))
                .await
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            log(tx, 10, "cuenta creada en la autoridad".into()).await;
            account
        }
    };
    let names = [Identifier::Dns(c.domain.clone())];
    let order = account.new_order(&NewOrder::new(&names)).await;
    let mut order = order.map_err(authority_error)?;
    log(tx, 20, format!("certificado pedido para {}", c.domain)).await;
    if order.state().status == OrderStatus::Pending {
        let dns = Dns::new(s, c).await?;
        let proved = prove(&mut order, &dns, tx).await;
        if let Err(e) = dns.clear().await {
            let line = format!("no se pudo borrar el registro {}: {e:#}", dns.name());
            log(tx, 60, line).await;
        }
        proved?;
        log(tx, 60, "dominio comprobado".into()).await;
    }
    let key = rcgen::KeyPair::generate()?;
    let mut params = rcgen::CertificateParams::new(vec![c.domain.clone()])?;
    params.distinguished_name = rcgen::DistinguishedName::new();
    let csr = params.serialize_request(&key)?;
    let sent = order.finalize_csr(csr.der()).await;
    sent.map_err(authority_error)?;
    let cert = order.poll_certificate(&POLL).await;
    let cert = cert.map_err(authority_error)?;
    let info = certificate::store(s)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?
        .install(&cert, &key.serialize_pem(), &c.domain)?;
    log(tx, 100, format!("puesto; lo firma {}", info.issuer)).await;
    Ok(info)
}

/// Lanza el pedido. El fallo se apunta antes de empezar: si Nidal cae a medias, no se repite en bucle.
async fn start(
    s: &AppState,
    turn: OwnedMutexGuard<()>,
    mut c: Saved,
    user_id: Option<&str>,
) -> Result<Uuid, ApiError> {
    c.failures = c.failures.saturating_add(1);
    c.next_at = Some(now() + backoff(c.failures));
    c.enabled = true;
    save(s, Some(&c)).await?;
    let (state, domain) = (s.clone(), c.domain.clone());
    tasks::spawn(s, user_id, KIND, Some(&domain), move |tx| {
        Box::pin(async move {
            let _turn = turn;
            let retry_at = Arc::new(AtomicI64::new(0));
            let done = obtain(&state, &mut c, retry_at.clone(), &tx).await;
            let retry_at = retry_at.load(Ordering::Relaxed);
            match &done {
                Ok(info) => {
                    (c.issued, c.failures, c.limited_until) = (true, 0, None);
                    c.next_at = Some(renew_at(info));
                }
                Err(_) if retry_at > now() => {
                    c.limited_until = Some(retry_at);
                    c.next_at = c.next_at.max(c.limited_until);
                }
                Err(_) => {}
            }
            let saved = save(&state, Some(&c)).await;
            done?;
            saved.map_err(|e| anyhow::anyhow!("{e:?}"))
        })
    })
    .await
}

/// Pide el certificado si toca renovarlo o reintentarlo, o si el que se puso ya no está.
async fn renew_if_due(s: &AppState) -> Result<Option<Uuid>, ApiError> {
    let Ok(turn) = turn(s) else { return Ok(None) };
    let Some(c) = load(s).await?.filter(|c| c.enabled) else {
        return Ok(None);
    };
    let lost = c.issued && c.failures == 0 && certificate::store(s)?.current(&c.domain).is_none();
    if lost || c.next_at.is_some_and(|at| at <= now()) {
        return start(s, turn, c, None).await.map(Some);
    }
    Ok(None)
}

pub fn spawn_renewer(s: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(CHECK_EVERY);
        loop {
            tick.tick().await;
            if let Err(e) = renew_if_due(&s).await {
                error!("renovar el certificado: {e:?}");
            }
        }
    });
}

/// Comprueba la petición y devuelve lo que se guarda; `old` es lo que había.
fn check(req: AcmeRequest, old: Option<Saved>) -> Result<Saved, ApiError> {
    let email = req.email.trim().to_owned();
    let domain = req.domain.trim().trim_end_matches('.').to_ascii_lowercase();
    let same_provider = old.as_ref().filter(|o| o.provider == req.provider);
    let token = req.token.as_deref().map(str::trim);
    let token = token
        .filter(|t| !t.is_empty())
        .or(same_provider.map(|o| o.token.as_str()))
        .unwrap_or_default()
        .to_owned();
    let mut errs = vec![];
    let mut bad = |field, message: &str| {
        errs.push(FieldError {
            field,
            message: message.into(),
        })
    };
    // En `mailto:`, la coma y la interrogación separan otras cosas.
    if email.parse::<lettre::Address>().is_err() || !email.is_ascii() || email.contains([',', '?'])
    {
        bad("email", "una dirección como ana@ejemplo.com");
    }
    let last = domain.rsplit('.').next().unwrap_or_default();
    // Delante va `_acme-challenge.`, y un nombre no pasa de 253.
    let named = is_domain(&domain) && domain.contains('.') && domain.len() <= 237;
    if !named || last.bytes().all(|b| b.is_ascii_digit()) {
        bad("domain", "un nombre completo como nidal.ejemplo.com, sin *");
    } else if req.provider == Provider::Duckdns && !domain.ends_with(DUCKDNS) {
        bad("domain", "en DuckDNS acaba en .duckdns.org");
    }
    if token.is_empty() || token.len() > 200 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        bad("token", "la clave que da el proveedor");
    }
    if req.wait_secs > 600 {
        bad("wait_secs", "hasta 600 segundos");
    }
    let accepted = req
        .accepted_terms
        .filter(|t| t.starts_with("https://") && t.len() <= 500);
    let account = old
        .as_ref()
        .filter(|o| o.email == email && o.authority == req.authority);
    let (terms, terms_at) = match (accepted, account) {
        (Some(t), _) => (t, now()),
        (None, Some(o)) => (o.terms.clone(), o.terms_at),
        (None, None) => {
            bad("accepted_terms", "hay que aceptar las condiciones");
            Default::default()
        }
    };
    if !errs.is_empty() {
        return Err(ApiError::Validation(errs));
    }
    let new = Saved {
        account: account.and_then(|o| o.account.clone()),
        email,
        authority: req.authority,
        domain,
        provider: req.provider,
        token,
        wait_secs: req.wait_secs,
        terms,
        terms_at,
        enabled: false,
        issued: false,
        failures: 0,
        next_at: None,
        limited_until: None,
    };
    // Con otro dominio u otra autoridad es otro certificado: hasta que se pida, nada se renueva.
    Ok(match old {
        Some(o) if o.authority == new.authority && o.domain == new.domain => Saved {
            enabled: o.enabled,
            issued: o.issued,
            failures: o.failures,
            next_at: o.next_at,
            limited_until: o.limited_until,
            ..new
        },
        _ => new,
    })
}

async fn view(s: &AppState, c: Saved) -> Result<AcmeView, ApiError> {
    let last: Option<(String, Option<i64>, Option<String>)> = sqlx::query_as(
        "SELECT status, finished_at, error FROM tasks WHERE kind = ? AND target_id = ?
         ORDER BY created_at DESC, rowid DESC LIMIT 1",
    )
    .bind(KIND)
    .bind(&c.domain)
    .fetch_optional(&s.pool)
    .await?;
    let (status, last_at, error) = last.unwrap_or_default();
    Ok(AcmeView {
        email: c.email,
        authority: c.authority,
        domain: c.domain,
        provider: c.provider,
        has_token: !c.token.is_empty(),
        wait_secs: c.wait_secs,
        terms: c.terms,
        terms_at: c.terms_at,
        enabled: c.enabled,
        next_at: c.next_at,
        running: status == "running",
        last_at,
        error,
    })
}

#[utoipa::path(get, path = "/api/acme", responses(
    (status = 200, body = Option<AcmeView>, description = "Sin las claves; `null` si no se ha configurado"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn get_acme(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Option<AcmeView>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(match load(&s).await? {
        Some(c) => Some(view(&s, c).await?),
        None => None,
    }))
}

#[utoipa::path(put, path = "/api/acme", request_body = AcmeRequest, responses(
    (status = 200, body = AcmeView, description = "Guardado; no pide nada todavía"),
    (status = 400, description = "Algún valor no es válido, o faltan por aceptar las condiciones"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 409, description = "Se está pidiendo el certificado"),
))]
async fn put_acme(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<AcmeRequest>,
) -> Result<Json<AcmeView>, ApiError> {
    u.require(Priv::SysModify, None)?;
    certificate::store(&s)?;
    let _turn = turn(&s)?;
    let c = check(req, load(&s).await?)?;
    save(&s, Some(&c)).await?;
    Ok(Json(view(&s, c).await?))
}

#[utoipa::path(delete, path = "/api/acme", responses(
    (status = 204, description = "Borrada, con sus claves: el certificado puesto sigue hasta que caduque"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 409, description = "Se está pidiendo el certificado"),
))]
async fn delete_acme(State(s): State<AppState>, u: AuthUser) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let _turn = turn(&s)?;
    save(&s, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/acme/terms", params(TermsParams), responses(
    (status = 200, body = Terms, description = "Dónde están ahora las condiciones de la autoridad"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 409, description = "No se pudo preguntar a la autoridad"),
))]
async fn get_terms(
    State(s): State<AppState>,
    u: AuthUser,
    Query(q): Query<TermsParams>,
) -> Result<Json<Terms>, ApiError> {
    u.require(Priv::SysModify, None)?;
    let url = s.acme.directory(q.authority);
    let ask = async {
        let res = client(url).await?.get(url).send().await?;
        let v: Value = res.error_for_status()?.json().await?;
        let terms = v["meta"]["termsOfService"].as_str();
        // Va a un enlace de la página.
        let terms = terms.filter(|t| t.starts_with("https://"));
        anyhow::Ok(terms.context("no dice cuáles son")?.to_owned())
    };
    let url = ask.await.map_err(|e| {
        ApiError::Conflict(format!(
            "no se pudieron pedir las condiciones a la autoridad: {e:#}"
        ))
    })?;
    Ok(Json(Terms { url }))
}

#[utoipa::path(post, path = "/api/acme/order", responses(
    (status = 202, body = TaskRef, description = "Tarea `certificate_order` en curso"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 409, description = "Falta configurarlo, ya se está pidiendo, el que hay aún sirve o la autoridad pide esperar"),
))]
async fn order_certificate(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let store = certificate::store(&s)?;
    let turn = turn(&s)?;
    let c = load(&s)
        .await?
        .ok_or_else(|| ApiError::Conflict("guarda antes el dominio y su proveedor".into()))?;
    if let Some(left) = c.limited_until.map(|at| at - now()).filter(|l| *l > 0) {
        return Err(ApiError::Conflict(format!(
            "la autoridad pide esperar: vuelve a probar dentro de {} minutos",
            left / 60 + 1
        )));
    }
    let good = store.current(&c.domain).filter(|_| c.issued);
    if good.is_some_and(|i| now() < renew_at(&i)) {
        return Err(ApiError::Conflict(
            "el que hay aún sirve y se renueva solo: la autoridad limita cuántos da".into(),
        ));
    }
    let id = start(&s, turn, c, Some(&u.user_id)).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(TaskRef {
            task_id: id.to_string(),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;

    use axum::Router;
    use axum::http::{HeaderMap, Method, Uri};
    use axum::response::IntoResponse;
    use axum::routing::{any, get};
    use base64::Engine;
    use base64::prelude::BASE64_URL_SAFE_NO_PAD as B64;
    use rcgen::{CertificateParams, CertificateSigningRequestParams, IsCa, Issuer, KeyPair};
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::api::certificate::Certificates;
    use crate::testutil::TestApp;

    const DUCK: &str = "nidal.casa.duckdns.org";
    const TOKEN: &str = "clave-secreta-123";
    const TERMS: &str = "https://autoridad.test/condiciones.pdf";

    /// Una autoridad y dos proveedores de DNS de mentira, que se fían entre sí solo por el TXT.
    #[derive(Default)]
    struct Net {
        /// (id, nombre, valor, comentario).
        txt: Vec<(String, String, String, String)>,
        nonces: HashSet<String>,
        thumb: String,
        domain: String,
        order: &'static str,
        cert: String,
        /// Lo que dura lo que firma, en días.
        days: i64,
        accounts: u32,
        orders: u32,
        /// Pide esperar estos segundos.
        limited: Option<u32>,
        /// El TXT no llega a verse.
        blind: bool,
        /// No contesta a la comprobación: el pedido se queda a medias.
        stuck: bool,
        next_id: u32,
    }

    type Shared = Arc<Mutex<Net>>;

    fn problem(status: u16, kind: &str, detail: &str) -> (StatusCode, HeaderMap, String) {
        let v = json!({"type": format!("urn:ietf:params:acme:error:{kind}"), "detail": detail, "status": status});
        (
            StatusCode::from_u16(status).unwrap(),
            HeaderMap::new(),
            v.to_string(),
        )
    }

    async fn ca(
        State(net): State<Shared>,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: String,
    ) -> axum::response::Response {
        let base = format!("http://{}/ca", headers["host"].to_str().unwrap());
        let (stuck, path) = (net.lock().unwrap().stuck, uri.path().to_owned());
        if stuck && path == "/ca/chal" {
            std::future::pending::<()>().await;
        }
        let mut n = net.lock().unwrap();
        n.next_id += 1;
        let nonce = format!("n{}", n.next_id);
        n.nonces.insert(nonce.clone());
        let mut res = if method == Method::POST {
            signed(&mut n, &base, &path, &body)
        } else if path == "/ca/directory" {
            let v = json!({
                "newNonce": format!("{base}/nonce"), "newAccount": format!("{base}/acct"),
                "newOrder": format!("{base}/order"), "meta": {"termsOfService": TERMS},
            });
            (StatusCode::OK, HeaderMap::new(), v.to_string())
        } else {
            (StatusCode::OK, HeaderMap::new(), String::new())
        }
        .into_response();
        res.headers_mut()
            .insert("replay-nonce", nonce.parse().unwrap());
        res
    }

    fn signed(n: &mut Net, base: &str, path: &str, body: &str) -> (StatusCode, HeaderMap, String) {
        let jws: Value = serde_json::from_str(body).unwrap();
        let part = |k: &str| B64.decode(jws[k].as_str().unwrap()).unwrap();
        let head: Value = serde_json::from_slice(&part("protected")).unwrap();
        let payload: Value = serde_json::from_slice(&part("payload")).unwrap_or_default();
        // Cada número vale una vez.
        if !n.nonces.remove(head["nonce"].as_str().unwrap()) {
            return problem(400, "badNonce", "repetido");
        }
        assert_eq!(head["url"], format!("{base}{}", &path["/ca".len()..]));
        let mut h = HeaderMap::new();
        let order = |n: &Net| {
            let mut v = json!({
                "status": n.order, "authorizations": [format!("{base}/authz")], "finalize": format!("{base}/finalize"),
                "identifiers": [{"type": "dns", "value": n.domain}],
            });
            if n.order == "valid" {
                v["certificate"] = json!(format!("{base}/cert"));
            }
            v.to_string()
        };
        let out = match path {
            "/ca/acct" => {
                assert_eq!(payload["termsOfServiceAgreed"], true);
                assert_eq!(payload["contact"], json!(["mailto:ana@casa.es"]));
                let k = &head["jwk"];
                let jwk = format!(
                    r#"{{"crv":{},"kty":{},"x":{},"y":{}}}"#,
                    k["crv"], k["kty"], k["x"], k["y"]
                );
                n.thumb = B64.encode(Sha256::digest(jwk));
                n.accounts += 1;
                h.insert("location", format!("{base}/acct/1").parse().unwrap());
                r#"{"status":"valid"}"#.to_owned()
            }
            "/ca/order" => {
                assert_eq!(head["kid"], format!("{base}/acct/1"));
                if let Some(secs) = n.limited {
                    let mut p = problem(429, "rateLimited", "too many certificates");
                    p.1.insert("retry-after", secs.to_string().parse().unwrap());
                    return p;
                }
                n.orders += 1;
                n.order = "pending";
                n.domain = payload["identifiers"][0]["value"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                h.insert("location", format!("{base}/order/1").parse().unwrap());
                order(n)
            }
            "/ca/order/1" => order(n),
            "/ca/authz" | "/ca/chal" => {
                let name = format!("_acme-challenge.{}", n.domain);
                let want = B64.encode(Sha256::digest(format!("tok.{}", n.thumb)));
                if path == "/ca/chal" {
                    let seen = n.txt.iter().any(|t| t.1 == name && t.2 == want);
                    n.order = if seen && !n.blind { "ready" } else { "invalid" };
                }
                let mut chal = json!({"type": "dns-01", "url": format!("{base}/chal"), "token": "tok", "status": "pending"});
                let status = match n.order {
                    "invalid" if path == "/ca/authz" => {
                        chal["error"] = json!({"type": "x", "detail": "Incorrect TXT record"});
                        "invalid"
                    }
                    "ready" => "valid",
                    _ => "pending",
                };
                if path == "/ca/chal" {
                    chal.to_string()
                } else {
                    json!({"identifier": {"type": "dns", "value": n.domain}, "status": status, "challenges": [chal]})
                        .to_string()
                }
            }
            "/ca/finalize" => {
                assert_eq!(n.order, "ready");
                let der = B64.decode(payload["csr"].as_str().unwrap()).unwrap();
                n.cert = sign(der, n.days);
                n.order = "valid";
                order(n)
            }
            "/ca/cert" => n.cert.clone(),
            other => panic!("{other}"),
        };
        (StatusCode::OK, h, out)
    }

    fn sign(csr: Vec<u8>, days: i64) -> String {
        let key = KeyPair::generate().unwrap();
        let mut p = CertificateParams::new(Vec::<String>::new()).unwrap();
        p.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let mut csr = CertificateSigningRequestParams::from_der(&csr.into()).unwrap();
        // `rcgen` pone fechas del calendario: se parte de una conocida.
        let base = rcgen::date_time_ymd(2026, 1, 1);
        let since = Duration::from_secs((now() - base.unix_timestamp()) as u64);
        csr.params.not_before = base + since;
        csr.params.not_after = base + since + Duration::from_secs((days * DAY) as u64);
        csr.signed_by(&Issuer::new(p, key)).unwrap().pem()
    }

    async fn duck(
        State(net): State<Shared>,
        Query(q): Query<HashMap<String, String>>,
    ) -> &'static str {
        if q["token"] != TOKEN || q["domains"] != "casa" {
            return "KO";
        }
        let mut n = net.lock().unwrap();
        n.txt.clear();
        if !q.contains_key("clear") {
            let name = format!("_acme-challenge.{DUCK}");
            n.txt
                .push((String::new(), name, q["txt"].clone(), String::new()));
        }
        "OK"
    }

    async fn cloudflare(
        State(net): State<Shared>,
        method: Method,
        uri: Uri,
        Query(q): Query<HashMap<String, String>>,
        headers: HeaderMap,
        body: String,
    ) -> (StatusCode, Json<Value>) {
        if headers["authorization"] != format!("Bearer {TOKEN}") {
            let v = json!({"success": false, "errors": [{"code": 10000, "message": "Authentication error"}]});
            return (StatusCode::FORBIDDEN, Json(v));
        }
        let mut n = net.lock().unwrap();
        let path = uri.path().trim_start_matches("/cf");
        let result = match (method.as_str(), path) {
            ("GET", "/zones") if q["name"] == "casa.es" => json!([{"id": "z1"}]),
            ("GET", "/zones") => json!([]),
            // Sin aplicar el filtro del comentario: Nidal tiene que mirarlo.
            ("GET", "/zones/z1/dns_records") => n
                .txt
                .iter()
                .filter(|t| t.1 == q["name.exact"])
                .map(|t| json!({"id": t.0, "comment": t.3}))
                .collect(),
            ("POST", "/zones/z1/dns_records") => {
                let v: Value = serde_json::from_str(&body).unwrap();
                let text = |k: &str| v[k].as_str().unwrap().trim_matches('"').to_owned();
                n.next_id += 1;
                let id = format!("r{}", n.next_id);
                n.txt
                    .push((id, text("name"), text("content"), text("comment")));
                json!({})
            }
            ("DELETE", p) => {
                let id = p.rsplit('/').next().unwrap();
                n.txt.retain(|t| t.0 != id);
                json!({})
            }
            other => panic!("{other:?}"),
        };
        (
            StatusCode::OK,
            Json(json!({"success": true, "errors": [], "result": result})),
        )
    }

    struct Fixture {
        app: TestApp,
        net: Shared,
        dir: tempfile::TempDir,
    }

    async fn fixture() -> Fixture {
        let net: Shared = Arc::new(Mutex::new(Net {
            days: 90,
            ..Net::default()
        }));
        let router = Router::new()
            .route("/ca/{*path}", any(ca))
            .route("/duck/update", get(duck))
            .route("/cf/{*path}", any(cloudflare))
            .with_state(net.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let tls = dir.path().join("tls");
        std::fs::create_dir(&tls).unwrap();
        let key = KeyPair::generate().unwrap();
        let own = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        std::fs::write(tls.join("cert.pem"), own.self_signed(&key).unwrap().pem()).unwrap();
        std::fs::write(tls.join("key.pem"), key.serialize_pem()).unwrap();
        let certs =
            Certificates::load(dir.path(), &tls.join("cert.pem"), &tls.join("key.pem")).unwrap();
        let mut app = TestApp::new().await;
        app.state.certificates = Some(Arc::new(certs));
        app.state.acme = Arc::new(Endpoints {
            letsencrypt: format!("{base}/ca/directory"),
            staging: format!("{base}/ca/directory"),
            duckdns: format!("{base}/duck"),
            cloudflare: format!("{base}/cf"),
        });
        app.router = crate::router(app.state.clone());
        Fixture { app, net, dir }
    }

    fn body(provider: &str, domain: &str) -> Value {
        json!({
            "email": "ana@casa.es", "authority": "staging", "domain": domain, "provider": provider,
            "token": TOKEN, "wait_secs": 0, "accepted_terms": TERMS,
        })
    }

    impl Fixture {
        async fn put(&self, v: Value) -> (StatusCode, Value) {
            self.app.call("PUT", "/api/acme", Some(v)).await
        }

        async fn view(&self) -> Value {
            self.app.call("GET", "/api/acme", None).await.1
        }

        async fn custom(&self) -> Value {
            self.app.call("GET", "/api/certificate", None).await.1["custom"].take()
        }

        async fn finished(&self, id: &str) -> Value {
            for _ in 0..500 {
                let (_, v) = self
                    .app
                    .call("GET", &format!("/api/tasks/{id}"), None)
                    .await;
                // El turno se suelta justo después de cerrar la tarea.
                if v["status"] != "running" && turn(&self.app.state).is_ok() {
                    return v;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("la tarea no terminó");
        }

        async fn order(&self) -> Value {
            let (st, v) = self.app.call("POST", "/api/acme/order", None).await;
            assert_eq!(st, StatusCode::ACCEPTED, "{v}");
            self.finished(v["task_id"].as_str().unwrap()).await
        }

        async fn renew(&self) -> Option<Value> {
            let id = renew_if_due(&self.app.state).await.unwrap()?;
            Some(self.finished(&id.to_string()).await)
        }

        /// Hace como que ya ha llegado la hora.
        async fn time_passes(&self) {
            let mut c = load(&self.app.state).await.unwrap().unwrap();
            c.next_at = Some(now());
            save(&self.app.state, Some(&c)).await.unwrap();
        }
    }

    #[test]
    fn renews_with_a_third_left_and_backs_off_up_to_a_day() {
        let info = |days: i64| {
            renew_at(&CertificateInfo {
                names: vec![],
                issuer: String::new(),
                not_before: 0,
                expires_at: days * DAY,
            })
        };
        assert_eq!((info(90), info(6)), (60 * DAY, 3 * DAY));
        let hours: Vec<i64> = [1, 2, 3, 4, 5, 6, 7, 400]
            .iter()
            .map(|n| backoff(*n) / HOUR)
            .collect();
        assert_eq!(hours, [1, 2, 4, 8, 16, 24, 24, 24]);
    }

    #[tokio::test]
    async fn the_settings_are_checked_and_the_keys_never_come_back() {
        let f = fixture().await;
        assert_eq!(f.view().await, Value::Null);
        for (key, value) in [
            ("email", json!("ana")),
            ("email", json!("ana@casa.es?x=1")),
            ("domain", json!("*.casa.duckdns.org")),
            ("domain", json!("duckdns")),
            ("domain", json!("nidal.casa.es")),
            ("token", json!("")),
            ("token", json!("a b")),
            ("wait_secs", json!(601)),
            ("accepted_terms", json!(null)),
            ("accepted_terms", json!("javascript:alert(1)")),
        ] {
            let mut v = body("duckdns", DUCK);
            v[key] = value;
            let (st, out) = f.put(v.clone()).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
            assert_eq!(out["fields"][0]["field"], key, "{v} {out}");
        }
        let (st, v) = f.app.call("POST", "/api/acme/order", None).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        let (st, v) = f.put(body("duckdns", "Nidal.Casa.duckdns.org.")).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!((&v["domain"], &v["terms"]), (&json!(DUCK), &json!(TERMS)));
        assert_eq!(
            (&v["has_token"], &v["enabled"]),
            (&json!(true), &json!(false))
        );
        assert!(!v.to_string().contains(TOKEN));

        // Sin escribirla sigue la clave, pero no con otro proveedor; la cuenta ya aceptada no pregunta más.
        let mut same = body("duckdns", DUCK);
        (same["token"], same["accepted_terms"]) = (json!(""), json!(null));
        assert_eq!(f.put(same.clone()).await.0, StatusCode::OK);
        let mut other = same.clone();
        (other["provider"], other["domain"]) = (json!("cloudflare"), json!("nidal.casa.es"));
        let (_, v) = f.put(other).await;
        assert_eq!(v["fields"][0]["field"], "token");
        let mut other = same;
        other["authority"] = json!("letsencrypt");
        let (_, v) = f.put(other).await;
        assert_eq!(v["fields"][0]["field"], "accepted_terms");

        let terms = "/api/acme/terms?authority=letsencrypt";
        assert_eq!(f.app.call("GET", terms, None).await.1["url"], TERMS);

        let (_, t) = f.app.user_with_token("ana").await;
        for (method, path, b) in [
            ("GET", "/api/acme", None),
            ("PUT", "/api/acme", Some(body("duckdns", DUCK))),
            ("DELETE", "/api/acme", None),
            ("GET", terms, None),
            ("POST", "/api/acme/order", None),
        ] {
            let (st, _) = f.app.call_as(&t, method, path, b).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{method} {path}");
        }
        assert_eq!(
            f.app.call("DELETE", "/api/acme", None).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(f.view().await, Value::Null);
    }

    #[tokio::test]
    async fn a_certificate_is_ordered_renewed_and_given_back() {
        let f = fixture().await;
        f.put(body("duckdns", DUCK)).await;
        let task = f.order().await;
        assert_eq!(task["status"], "succeeded", "{task}");
        assert_eq!(f.custom().await["names"], json!([DUCK]));
        assert!(f.net.lock().unwrap().txt.is_empty());
        let v = f.view().await;
        assert_eq!((&v["enabled"], &v["error"]), (&json!(true), &json!(null)));
        let left = v["next_at"].as_i64().unwrap() - now();
        assert!((59 * DAY..=60 * DAY).contains(&left), "{left}");
        // Ni la clave de la cuenta ni la del proveedor.
        for secret in [TOKEN, "key_pkcs8"] {
            assert!(!format!("{v}{task}").contains(secret));
        }

        // Aún sirve: ni sola ni con el botón.
        assert!(f.renew().await.is_none());
        let (st, _) = f.app.call("POST", "/api/acme/order", None).await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Al llegar la hora se renueva, con la misma cuenta.
        let before = f.net.lock().unwrap().cert.clone();
        f.time_passes().await;
        assert_eq!(f.renew().await.unwrap()["status"], "succeeded");
        {
            let n = f.net.lock().unwrap();
            assert_ne!(n.cert, before);
            assert_eq!((n.accounts, n.orders), (1, 2));
        }

        // Con otro dominio no se renueva nada hasta pedirlo.
        let (_, v) = f.put(body("duckdns", "casa.duckdns.org")).await;
        assert_eq!(
            (&v["enabled"], &v["next_at"]),
            (&json!(false), &json!(null))
        );
        f.put(body("duckdns", DUCK)).await;
        assert_eq!(f.order().await["status"], "succeeded");

        // Al quitarlo vuelve el de Nidal y no se pide otro.
        let (st, _) = f.app.call("DELETE", "/api/certificate", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert_eq!(f.custom().await, Value::Null);
        assert_eq!(f.view().await["enabled"], false);
        assert!(f.renew().await.is_none());
    }

    #[tokio::test]
    async fn cloudflare_finds_the_zone_and_only_removes_its_own_records() {
        let f = fixture().await;
        let name = "_acme-challenge.nidal.casa.es";
        for (id, comment) in [("ajeno", "otro programa"), ("viejo", COMMENT)] {
            let record = (id.into(), name.into(), "x".into(), comment.into());
            f.net.lock().unwrap().txt.push(record);
        }
        f.put(body("cloudflare", "nidal.casa.es")).await;
        let task = f.order().await;
        assert_eq!(task["status"], "succeeded", "{task}");
        let left: Vec<String> = {
            let n = f.net.lock().unwrap();
            n.txt.iter().map(|t| t.0.clone()).collect()
        };
        assert_eq!(left, ["ajeno"]);

        f.put(body("cloudflare", "nidal.otra.es")).await;
        let task = f.order().await;
        assert!(task["error"].as_str().unwrap().contains("ninguna zona"));
        let mut bad = body("cloudflare", "nidal.casa.es");
        bad["token"] = json!("mala");
        f.put(bad).await;
        let task = f.order().await;
        let error = task["error"].as_str().unwrap();
        assert!(error.contains("Authentication error"), "{error}");
        assert!(!task.to_string().contains("mala"));
    }

    #[tokio::test]
    async fn a_failure_keeps_the_certificate_and_waits_longer_each_time() {
        let f = fixture().await;
        f.put(body("duckdns", DUCK)).await;
        f.order().await;
        let before = f.custom().await;
        assert!(before.is_object());

        // La autoridad no ve el registro.
        f.net.lock().unwrap().blind = true;
        for hours in [1, 2, 4] {
            f.time_passes().await;
            let task = f.renew().await.unwrap();
            let error = task["error"].as_str().unwrap();
            assert!(error.contains("Incorrect TXT record"), "{error}");
            let v = f.view().await;
            assert_eq!(v["error"], task["error"]);
            let left = v["next_at"].as_i64().unwrap() - now();
            assert!((hours * HOUR - 60..=hours * HOUR).contains(&left), "{left}");
            // Aún no toca.
            assert!(f.renew().await.is_none());
        }
        assert_eq!(f.custom().await, before);
        assert!(f.net.lock().unwrap().txt.is_empty());

        // DuckDNS dice que no.
        let mut bad = body("duckdns", DUCK);
        bad["token"] = json!("mala");
        f.put(bad).await;
        f.time_passes().await;
        let task = f.renew().await.unwrap();
        assert!(
            task["error"]
                .as_str()
                .unwrap()
                .contains("DuckDNS no acepta")
        );
        assert!(!task.to_string().contains("mala"));

        // Un certificado que no vale no sustituye al que hay.
        f.net.lock().unwrap().blind = false;
        f.put(body("duckdns", DUCK)).await;
        f.net.lock().unwrap().days = 0;
        f.time_passes().await;
        let task = f.renew().await.unwrap();
        assert!(
            task["error"].as_str().unwrap().contains("ha caducado"),
            "{task}"
        );
        assert_eq!(f.custom().await, before);

        // Arreglado, vuelve al ritmo normal.
        f.net.lock().unwrap().days = 90;
        f.time_passes().await;
        assert_eq!(f.renew().await.unwrap()["status"], "succeeded");
        let v = f.view().await;
        assert!(v["next_at"].as_i64().unwrap() > now() + 59 * DAY);
        assert_eq!(v["error"], Value::Null);
    }

    #[tokio::test]
    async fn the_limit_of_the_authority_is_respected() {
        let f = fixture().await;
        f.net.lock().unwrap().limited = Some(200_000);
        f.put(body("duckdns", DUCK)).await;
        let task = f.order().await;
        assert!(
            task["error"].as_str().unwrap().contains("too many"),
            "{task}"
        );
        let left = f.view().await["next_at"].as_i64().unwrap() - now();
        assert!((199_900..=200_000).contains(&left), "{left}");
        // Con el botón tampoco, ni volviendo a guardar lo mismo.
        f.net.lock().unwrap().limited = None;
        f.put(body("duckdns", DUCK)).await;
        let (st, v) = f.app.call("POST", "/api/acme/order", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v["error"].as_str().unwrap().contains("pide esperar"));
        assert_eq!(f.net.lock().unwrap().orders, 0);
        // La cuenta que ya se creó no se pierde.
        let c = load(&f.app.state).await.unwrap().unwrap();
        assert!(c.account.is_some());
    }

    #[tokio::test]
    async fn an_order_cut_short_counts_as_a_failure_and_blocks_changes_meanwhile() {
        let f = fixture().await;
        f.net.lock().unwrap().stuck = true;
        f.put(body("duckdns", DUCK)).await;
        let (_, v) = f.app.call("POST", "/api/acme/order", None).await;
        let id = v["task_id"].as_str().unwrap().to_owned();
        for _ in 0..500 {
            if !f.net.lock().unwrap().txt.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(f.view().await["running"], true);
        for (method, path, b) in [
            ("PUT", "/api/acme", Some(body("duckdns", DUCK))),
            ("DELETE", "/api/acme", None),
            ("POST", "/api/acme/order", None),
            ("DELETE", "/api/certificate", None),
        ] {
            let (st, _) = f.app.call(method, path, b).await;
            assert_eq!(st, StatusCode::CONFLICT, "{method} {path}");
        }
        // Se corta como lo cortaría un reinicio: sin ejecutar nada más.
        assert!(f.app.state.tasks.abort(Uuid::parse_str(&id).unwrap()));
        tasks::fail_interrupted(&f.app.pool).await.unwrap();
        f.finished(&id).await;
        assert!(f.renew().await.is_none());
        let left = f.view().await["next_at"].as_i64().unwrap() - now();
        assert!((HOUR - 60..=HOUR).contains(&left), "{left}");

        f.net.lock().unwrap().stuck = false;
        f.time_passes().await;
        assert_eq!(f.renew().await.unwrap()["status"], "succeeded");
        let n = f.net.lock().unwrap();
        assert_eq!((n.accounts, n.txt.len()), (1, 0));
    }

    #[tokio::test]
    async fn a_certificate_set_by_hand_stops_the_renewal_and_a_lost_one_is_asked_again() {
        let f = fixture().await;
        f.put(body("duckdns", DUCK)).await;
        f.order().await;
        // El fichero se estropea: al arrancar no hay certificado, y se pide otro sin esperar.
        let tls = f.dir.path().join("tls");
        std::fs::write(tls.join("custom.pem"), "roto").unwrap();
        let certs =
            Certificates::load(f.dir.path(), &tls.join("cert.pem"), &tls.join("key.pem")).unwrap();
        let mut state = f.app.state.clone();
        state.certificates = Some(Arc::new(certs));
        let id = renew_if_due(&state).await.unwrap().unwrap();
        assert_eq!(f.finished(&id.to_string()).await["status"], "succeeded");
        assert!(state.certificates.unwrap().current(DUCK).is_some());

        let key = KeyPair::generate().unwrap();
        let mine = CertificateParams::new(vec![DUCK.to_owned()]).unwrap();
        let cert = mine.self_signed(&key).unwrap().pem();
        let b = json!({"cert": cert, "key": key.serialize_pem()});
        let (st, _) = f.app.call("PUT", "/api/certificate", Some(b)).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        f.time_passes().await;
        assert!(f.renew().await.is_none());
        assert_eq!(f.net.lock().unwrap().orders, 2);
    }
}
