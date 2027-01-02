//! Opciones generales: aviso al entrar, MAC de las tarjetas nuevas, colores de las etiquetas y límites de
//! velocidad de las copias.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use futures_util::StreamExt;
use nidal_common::{DEFAULT_PROJECT_ID, FieldError, Limit, Pace, normalize_mac};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncRead;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::users::validation;
use crate::AppState;
use crate::auth::{AuthUser, random_hex};
use crate::error::ApiError;
use crate::perm::Priv;

const MAX_NOTICE: usize = 2000;
const MAX_COLORS: usize = 200;
/// En MiB/s; el mismo tope que la base de datos.
const MAX_LIMIT: u32 = 100_000;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_options, put_options))
        .routes(routes!(login_notice))
}

/// Velocidad máxima de cada tarea, en MiB/s. Vacío en `general`, o 0 donde sea: sin límite. Vacío en los
/// demás: el general.
#[derive(Clone, Copy, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Limits {
    pub general: Option<u32>,
    pub backup: Option<u32>,
    pub restore: Option<u32>,
    /// Migraciones y réplicas.
    pub migration: Option<u32>,
    pub move_disks: Option<u32>,
}

/// Qué se copia: cada cosa tiene su límite.
#[derive(Clone, Copy)]
pub enum Copies {
    Backup,
    Restore,
    Migration,
    Move,
}

/// Idioma de los avisos que salen por correo, webhook o Gotify: ahí no hay nadie mirando que lo elija.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum NoticeLang {
    #[default]
    Es,
    En,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Options {
    /// Texto que se ve en la página de entrada, antes de entrar; vacío, ninguno.
    pub login_notice: String,
    /// Primeros tres pares de la MAC de las tarjetas nuevas.
    pub mac_prefix: String,
    /// Color (`#rrggbb`) de las etiquetas que lo tienen.
    pub tag_colors: BTreeMap<String, String>,
    pub limits: Limits,
    #[schema(required)]
    pub notice_lang: NoticeLang,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            login_notice: String::new(),
            mac_prefix: "52:54:00".into(),
            tag_colors: BTreeMap::new(),
            limits: Limits::default(),
            notice_lang: NoticeLang::default(),
        }
    }
}

async fn read(c: &mut sqlx::SqliteConnection) -> anyhow::Result<Options> {
    let raw: String = sqlx::query_scalar("SELECT options FROM projects WHERE id = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .fetch_one(c)
        .await?;
    Ok(serde_json::from_str(&raw)?)
}

async fn load(c: &mut sqlx::SqliteConnection) -> Result<Options, ApiError> {
    let read = read(c).await;
    read.map_err(|e| ApiError::Internal(format!("opciones guardadas: {e}")))
}

/// Sin poder leerlo, español: un aviso no se pierde por su idioma.
pub async fn notice_lang(pool: &sqlx::SqlitePool) -> NoticeLang {
    let lang = async { anyhow::Ok(read(&mut *pool.acquire().await?).await?.notice_lang) };
    lang.await.unwrap_or_default()
}

/// Límite de una copia de `what`; `own` es el de su tarea, si lo tiene.
pub async fn limit(
    pool: &sqlx::SqlitePool,
    what: Copies,
    own: Option<u32>,
) -> anyhow::Result<Limit> {
    let l = read(&mut *pool.acquire().await?).await?.limits;
    let kind = match what {
        Copies::Backup => l.backup,
        Copies::Restore => l.restore,
        Copies::Migration => l.migration,
        Copies::Move => l.move_disks,
    };
    let mib = own.or(kind).or(l.general).filter(|l| *l > 0);
    Ok(mib.map(|l| u64::from(l) << 20))
}

pub fn limit_error(field: &'static str, limit: Option<u32>) -> Option<FieldError> {
    limit.filter(|l| *l > MAX_LIMIT).map(|_| FieldError {
        field,
        message: format!("como mucho {MAX_LIMIT} MB/s"),
    })
}

/// `data`, que se deja leer a `limit` como mucho.
pub fn paced(
    data: Box<dyn AsyncRead + Send + Unpin>,
    limit: Limit,
) -> Box<dyn AsyncRead + Send + Unpin> {
    if limit.is_none() {
        return data;
    }
    let chunks = tokio_util::io::ReaderStream::with_capacity(data, 64 << 10);
    let slow = futures_util::stream::unfold((chunks, Pace::new(limit)), |(mut s, mut p)| async {
        let chunk = s.next().await?;
        if let Ok(c) = &chunk {
            p.spend(c.len()).await;
        }
        Some((chunk, (s, p)))
    });
    Box::new(tokio_util::io::StreamReader::new(Box::pin(slow)))
}

/// MAC nueva que no tiene ninguna otra tarjeta, con el prefijo de las opciones.
pub async fn new_mac(tx: &mut sqlx::SqliteConnection) -> Result<String, ApiError> {
    let prefix = load(&mut *tx).await?.mac_prefix;
    loop {
        let r = random_hex(3)?;
        let mac = format!("{prefix}:{}:{}:{}", &r[..2], &r[2..4], &r[4..]);
        let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM nics WHERE mac = ?)")
            .bind(&mac)
            .fetch_one(&mut *tx)
            .await?;
        if !taken {
            return Ok(mac);
        }
    }
}

fn check(o: Options) -> Result<Options, ApiError> {
    let notice = o.login_notice.trim().to_owned();
    if notice.chars().count() > MAX_NOTICE {
        return Err(validation(
            "login_notice",
            &format!("como mucho {MAX_NOTICE} caracteres"),
        ));
    }
    let bad_mac = || {
        validation(
            "mac_prefix",
            "tres pares como 52:54:00, con el primero par y distintos de cero",
        )
    };
    let prefix = o.mac_prefix.trim().to_ascii_lowercase();
    // Con todo a cero detrás se comprueba el prefijo solo.
    let mac = normalize_mac(&format!("{prefix}:00:00:00")).map_err(|_| bad_mac())?;
    let color = |c: &str| {
        c.strip_prefix('#')
            .is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if o.tag_colors.len() > MAX_COLORS || !o.tag_colors.values().all(|c| color(c)) {
        return Err(validation("tag_colors", "colores como #1d4ed8"));
    }
    let l = &o.limits;
    let errs: Vec<_> = [
        ("limits.general", l.general),
        ("limits.backup", l.backup),
        ("limits.restore", l.restore),
        ("limits.migration", l.migration),
        ("limits.move_disks", l.move_disks),
    ]
    .into_iter()
    .filter_map(|(field, limit)| limit_error(field, limit))
    .collect();
    if !errs.is_empty() {
        return Err(ApiError::Validation(errs));
    }
    Ok(Options {
        limits: o.limits,
        notice_lang: o.notice_lang,
        login_notice: notice,
        mac_prefix: mac[..8].to_owned(),
        tag_colors: o.tag_colors,
    })
}

#[utoipa::path(get, path = "/api/options", responses(
    (status = 200, body = Options),
    (status = 401, description = "Sin credenciales"),
))]
async fn get_options(State(s): State<AppState>, _u: AuthUser) -> Result<Json<Options>, ApiError> {
    Ok(Json(load(&mut *s.pool.acquire().await?).await?))
}

#[utoipa::path(put, path = "/api/options", request_body = Options, responses(
    (status = 200, body = Options),
    (status = 400, description = "Algún valor no es válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
))]
async fn put_options(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<Options>,
) -> Result<Json<Options>, ApiError> {
    u.require(Priv::SysModify, None)?;
    let o = check(req)?;
    let raw = serde_json::to_string(&o).map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query("UPDATE projects SET options = ? WHERE id = ?")
        .bind(raw)
        .bind(DEFAULT_PROJECT_ID.to_string())
        .execute(&s.pool)
        .await?;
    Ok(Json(o))
}

#[derive(Serialize, ToSchema)]
struct LoginNotice {
    text: String,
}

/// Sin credenciales: se enseña antes de entrar.
#[utoipa::path(get, path = "/api/login-notice", responses((status = 200, body = LoginNotice)))]
async fn login_notice(State(s): State<AppState>) -> Result<Json<LoginNotice>, ApiError> {
    let text = load(&mut *s.pool.acquire().await?).await?.login_notice;
    Ok(Json(LoginNotice { text }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use super::Copies;
    use crate::testutil::{TEST_KEY, TestApp};

    #[tokio::test]
    async fn each_copy_has_its_limit() {
        let app = TestApp::new().await;
        let set = async |limits| {
            let body = Some(json!({"limits": limits}));
            assert_eq!(
                app.call("PUT", "/api/options", body).await.0,
                StatusCode::OK
            );
        };
        let get = async |what, own| super::limit(&app.pool, what, own).await.unwrap();
        assert_eq!(get(Copies::Backup, None).await, None);
        assert_eq!(get(Copies::Backup, Some(3)).await, Some(3 << 20));
        set(json!({"general": 10, "restore": 0, "migration": 5})).await;
        assert_eq!(get(Copies::Backup, None).await, Some(10 << 20));
        assert_eq!(get(Copies::Backup, Some(0)).await, None);
        assert_eq!(get(Copies::Restore, None).await, None);
        assert_eq!(get(Copies::Migration, None).await, Some(5 << 20));
        assert_eq!(get(Copies::Move, None).await, Some(10 << 20));
    }

    #[tokio::test(start_paused = true)]
    async fn a_paced_reader_takes_its_time() {
        let data = || Box::new(std::io::Cursor::new(vec![1u8; 4 << 20]));
        for (limit, secs) in [(None, 0), (Some(1 << 20), 4)] {
            let start = tokio::time::Instant::now();
            let mut out = vec![];
            let mut r = super::paced(data(), limit);
            tokio::io::AsyncReadExt::read_to_end(&mut r, &mut out)
                .await
                .unwrap();
            assert_eq!(out.len(), 4 << 20);
            assert_eq!(start.elapsed().as_secs(), secs);
        }
    }

    #[tokio::test]
    async fn options_are_checked_saved_and_used() {
        let app = TestApp::new().await;
        let (st, o) = app.call("GET", "/api/options", None).await;
        assert_eq!((st, &o["mac_prefix"]), (StatusCode::OK, &json!("52:54:00")));
        for bad in [
            json!({"mac_prefix": "53:54:00"}),
            json!({"mac_prefix": "00:00:00"}),
            json!({"mac_prefix": "52:54"}),
            json!({"mac_prefix": "52:54:00:11"}),
            json!({"tag_colors": {"web": "red; x"}}),
            json!({"login_notice": "x".repeat(2001)}),
            json!({"limits": {"backup": 100_001}}),
        ] {
            let (st, v) = app.call("PUT", "/api/options", Some(bad.clone())).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{bad} {v}");
        }
        let good = json!({"login_notice": " Solo personal ", "mac_prefix": "BC:24:11", "tag_colors": {"web": "#1d4ed8"}});
        let (st, v) = app.call("PUT", "/api/options", Some(good)).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["mac_prefix"], "bc:24:11");
        let (st, _, v) = app.raw("GET", "/api/login-notice", None, None).await;
        assert_eq!((st, v), (StatusCode::OK, json!({"text": "Solo personal"})));
        let (st, _, _) = app.raw("GET", "/api/options", None, None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        let vm = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        let (st, v) = app.call("POST", "/api/instances", Some(vm)).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let mac: String = sqlx::query_scalar("SELECT mac FROM nics")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert!(mac.starts_with("bc:24:11:") && mac.len() == 17, "{mac}");

        let (_, t) = app.user_with_token("ana").await;
        let (st, _) = app.call_as(&t, "GET", "/api/options", None).await;
        assert_eq!(st, StatusCode::OK);
        let (st, _) = app
            .call_as(&t, "PUT", "/api/options", Some(json!({})))
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
}
