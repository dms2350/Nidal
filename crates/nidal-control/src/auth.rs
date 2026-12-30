//! Autenticación: argon2id, sesiones por cookie y tokens de API opacos.

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::header::{AUTHORIZATION, HOST, ORIGIN, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::{Json, response::IntoResponse};
use axum_extra::extract::CookieJar;
use nidal_common::{ADMIN_PASSWORD_LOG, DEFAULT_PROJECT_ID, FieldError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::sync::Semaphore;
use tracing::warn;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::api::totp;
use crate::error::ApiError;
use crate::perm::{self, Grant, Priv, Role};

pub const SESSION_COOKIE: &str = "nidal_session";
const SESSION_SECS: i64 = 43_200;
/// Comprobar una contraseña ocupa unos 19 MiB y un núcleo, y cualquiera puede pedirlo sin
/// credenciales: solo unas pocas a la vez, para no quitar la memoria a las VMs.
const MAX_LOGINS: usize = 4;
static LOGINS: Semaphore = Semaphore::const_new(MAX_LOGINS);

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn hash_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    Ok(Argon2::default()
        .hash_password(password.as_bytes())?
        .to_string())
}

pub fn verify_password(hash: &str, password: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

/// `verify_password` en otro hilo, y solo unas pocas a la vez.
pub async fn password_matches(hash: String, password: String) -> Result<bool, ApiError> {
    let permit = LOGINS
        .acquire()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    tokio::task::spawn_blocking(move || {
        // Aquí dentro: si el cliente corta, la comprobación sigue y cuenta hasta que acaba.
        let _permit = permit;
        verify_password(&hash, &password)
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))
}

/// Cierra las sesiones de un usuario. Si es el que lo pide, sigue abierta la suya; con un token de API no hay ninguna
/// que dejar.
pub async fn close_sessions(
    tx: &mut sqlx::SqliteConnection,
    u: &AuthUser,
    user_id: &str,
    jar: &CookieJar,
) -> Result<(), ApiError> {
    let keep = jar
        .get(SESSION_COOKIE)
        .filter(|_| user_id == u.user_id && u.expires_at.is_some())
        .map(|c| sha256_hex(c.value()))
        .unwrap_or_default();
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND token_hash != ?")
        .bind(user_id)
        .bind(keep)
        .execute(tx)
        .await?;
    Ok(())
}

/// Hash de un usuario inexistente, para que el login tarde igual exista o no el usuario.
fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| hash_password("nidal-dummy").unwrap_or_default())
}

pub fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn random_hex(bytes: usize) -> Result<String, ApiError> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// Si no hay usuarios, crea `admin`. Sin contraseña dada, genera una y la registra una sola vez.
pub async fn bootstrap_admin(pool: &SqlitePool, password: Option<String>) -> anyhow::Result<()> {
    let n = sqlx::query_scalar!(r#"SELECT count(*) AS "n!: i64" FROM users"#)
        .fetch_one(pool)
        .await?;
    if n > 0 {
        return Ok(());
    }
    let password = match password.filter(|p| !p.is_empty()) {
        Some(p) => p,
        None => {
            let p = random_hex(12).map_err(|_| anyhow::anyhow!("sin entropía"))?;
            warn!("{ADMIN_PASSWORD_LOG} (se muestra una sola vez): {p}");
            p
        }
    };
    let hash = hash_password(&password).map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
    let (id, created) = (Uuid::new_v4().to_string(), now());
    // Los dos o ninguno: un admin sin su rol no se volvería a crear.
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "INSERT INTO users (id, username, password_hash, created_at) VALUES (?, 'admin', ?, ?)",
        id,
        hash,
        created
    )
    .execute(&mut *tx)
    .await?;
    let project = DEFAULT_PROJECT_ID.to_string();
    sqlx::query!(
        "INSERT INTO acl (project_id, user_id, vm_id, role) VALUES (?, ?, NULL, 'Administrator')",
        project,
        id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// `true` si la petición es del mismo origen. Sin `Origin` (CLI, curl) se permite; con `Origin`
/// debe ser `https://<Host>`. `Origin: null` y cualquier otro esquema se rechazan. Con HTTP/2 no
/// hay cabecera `Host`: se usa la autoridad de la URI.
pub fn same_origin(headers: &HeaderMap, uri: &Uri) -> bool {
    let Some(origin) = headers.get(ORIGIN) else {
        return true;
    };
    let host = headers
        .get(HOST)
        .and_then(|h| h.to_str().ok())
        .or_else(|| uri.authority().map(|a| a.as_str()));
    match (
        origin
            .to_str()
            .ok()
            .and_then(|o| o.strip_prefix("https://")),
        host,
    ) {
        (Some(o), Some(h)) => o.eq_ignore_ascii_case(h),
        _ => false,
    }
}

/// Usuario autenticado por `Authorization: Bearer` o por la cookie de sesión, con sus permisos.
pub struct AuthUser {
    pub user_id: String,
    /// Caducidad de la sesión (segundos Unix); `None` con un token de API.
    pub expires_at: Option<i64>,
    /// Entró con un token de API que caduca.
    pub temporary: bool,
    pub grants: Vec<Grant>,
    /// Cuándo llegó la petición: el historial dice lo que tardó.
    pub since: Instant,
}

impl AuthUser {
    /// ¿Tiene el privilegio, para todo el nodo (`vm` = `None`) o para esa VM?
    pub fn can(&self, p: Priv, vm: Option<&str>) -> bool {
        perm::allows(&self.grants, p, vm)
    }

    /// 403 con un token que caduca: serviría para seguir entrando después.
    pub fn require_lasting(&self) -> Result<(), ApiError> {
        if self.temporary {
            return Err(ApiError::Forbidden(
                "con un token que caduca no se pueden crear ni cambiar tokens, ni la contraseña propia"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Como `can`, con 403 si falta.
    pub fn require(&self, p: Priv, vm: Option<&str>) -> Result<(), ApiError> {
        if self.can(p, vm) {
            Ok(())
        } else {
            Err(ApiError::Forbidden(format!(
                "te falta el permiso {}",
                crate::api::instances::to_db(&p)
            )))
        }
    }
}

/// Privilegios para todo el nodo, y los de más en VMs concretas, por id de VM.
pub fn effective(grants: &[Grant]) -> (Vec<Priv>, BTreeMap<String, Vec<Priv>>) {
    let privileges: Vec<Priv> = Priv::ALL
        .into_iter()
        .filter(|p| perm::allows(grants, *p, None))
        .collect();
    let mut vms: BTreeMap<String, Vec<Priv>> = BTreeMap::new();
    for g in grants {
        if let Some(vm) = &g.vm {
            let set = vms.entry(vm.clone()).or_default();
            for p in &g.privs {
                if p.per_vm() && !privileges.contains(p) && !set.contains(p) {
                    set.push(*p);
                }
            }
            set.sort();
        }
    }
    vms.retain(|_, v| !v.is_empty());
    (privileges, vms)
}

/// Privilegios asignados al usuario, a él o a sus grupos. Un rol que ya no existe no da ninguno.
pub async fn load_grants(pool: &SqlitePool, user_id: &str) -> Result<Vec<Grant>, ApiError> {
    let rows: Vec<(Option<String>, String, Option<String>)> = sqlx::query_as(
        "SELECT a.vm_id, a.role, r.privileges FROM (
             SELECT vm_id, role FROM acl WHERE user_id = ?1
             UNION ALL
             SELECT g.vm_id, g.role FROM group_acl g JOIN group_members m ON m.group_id = g.group_id
             WHERE m.user_id = ?1
         ) a LEFT JOIN roles r ON r.name = a.role",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(vm, role, custom)| Grant {
            vm,
            privs: match Role::by_name(&role) {
                Some(r) => r.privs().to_vec(),
                None => perm::parse_privs(custom.as_deref().unwrap_or("[]")),
            },
        })
        .collect())
}

impl AuthUser {
    /// El usuario de las credenciales de `headers`, con los permisos que tiene ahora. Lo que se
    /// queda abierto (consolas, métricas) lo repite: la sesión puede cerrarse o perder permisos.
    pub async fn from_headers(pool: &SqlitePool, headers: &HeaderMap) -> Result<Self, ApiError> {
        if let Some(h) = headers.get(AUTHORIZATION) {
            let token = h
                .to_str()
                .ok()
                .and_then(|v| v.strip_prefix("Bearer "))
                .ok_or(ApiError::Unauthorized)?;
            let hash = sha256_hex(token);
            let t = now();
            let (token_id, user_id, token_end): (String, String, Option<i64>) = sqlx::query_as(
                "SELECT t.id, t.user_id, t.expires_at FROM api_tokens t JOIN users u ON u.id = t.user_id
                 WHERE t.token_hash = ?1 AND t.revoked_at IS NULL
                   AND (t.expires_at IS NULL OR t.expires_at > ?2)
                   AND u.enabled = 1 AND (u.expires_at IS NULL OR u.expires_at > ?2)",
            )
            .bind(hash)
            .bind(t)
            .fetch_optional(pool)
            .await?
            .ok_or(ApiError::Unauthorized)?;
            sqlx::query!(
                "UPDATE api_tokens SET last_used_at = ? WHERE id = ?",
                t,
                token_id
            )
            .execute(pool)
            .await?;
            return Ok(AuthUser {
                grants: load_grants(pool, &user_id).await?,
                user_id,
                expires_at: None,
                temporary: token_end.is_some(),
                since: Instant::now(),
            });
        }
        let jar = CookieJar::from_headers(headers);
        let cookie = jar.get(SESSION_COOKIE).ok_or(ApiError::Unauthorized)?;
        let hash = sha256_hex(cookie.value());
        let t = now();
        let (user_id, expires_at): (String, i64) = sqlx::query_as(
            "SELECT s.user_id, s.expires_at FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = ?1 AND s.expires_at > ?2
               AND u.enabled = 1 AND (u.expires_at IS NULL OR u.expires_at > ?2)",
        )
        .bind(hash)
        .bind(t)
        .fetch_optional(pool)
        .await?
        .ok_or(ApiError::Unauthorized)?;
        Ok(AuthUser {
            grants: load_grants(pool, &user_id).await?,
            user_id,
            expires_at: Some(expires_at),
            temporary: false,
            since: Instant::now(),
        })
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let user = Self::from_headers(&state.pool, &parts.headers).await?;
        // CSRF: el navegador adjunta la cookie solo; el Bearer, no.
        let safe = matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS)
            || parts.headers.contains_key(AUTHORIZATION);
        if !safe && !same_origin(&parts.headers, &parts.uri) {
            return Err(ApiError::Forbidden("origen no permitido".into()));
        }
        Ok(user)
    }
}

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(login))
        .routes(routes!(logout))
        .routes(routes!(me))
        .routes(routes!(list_tokens, create_token))
        .routes(routes!(update_token, revoke_token))
}

#[derive(Deserialize, ToSchema)]
struct LoginRequest {
    username: String,
    password: String,
    /// Con doble factor: el código de la aplicación o una clave de recuperación.
    #[serde(default)]
    code: Option<String>,
}

/// Inicia sesión; la sesión viaja en la cookie `nidal_session`.
#[utoipa::path(post, path = "/api/auth/login", request_body = LoginRequest, responses(
    (status = 204, description = "Sesión iniciada (Set-Cookie)"),
    (status = 400, description = "La contraseña vale, pero en `code` falta el código del doble factor o no vale"),
    (status = 401, description = "Credenciales incorrectas"),
))]
async fn login(
    State(s): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<impl IntoResponse, ApiError> {
    // Uno desactivado o caducado contesta igual, y tarda lo mismo, que uno que no existe.
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT id, password_hash FROM users
         WHERE username = ?1 AND enabled = 1 AND (expires_at IS NULL OR expires_at > ?2)",
    )
    .bind(&req.username)
    .bind(now())
    .fetch_optional(&s.pool)
    .await?;
    let hash = row
        .as_ref()
        .map_or_else(|| dummy_hash().to_owned(), |r| r.1.clone());
    let valid = password_matches(hash, req.password).await?;
    let (user_id, _) = row.filter(|_| valid).ok_or(ApiError::Unauthorized)?;
    totp::check_login(&s.pool, &user_id, req.code.as_deref()).await?;

    let token = random_hex(32)?;
    let (hash, expires) = (sha256_hex(&token), now() + SESSION_SECS);
    sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(now())
        .execute(&s.pool)
        .await?;
    sqlx::query!(
        "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)",
        hash,
        user_id,
        expires
    )
    .execute(&s.pool)
    .await?;
    Ok((
        StatusCode::NO_CONTENT,
        [(SET_COOKIE, session_cookie(&token, SESSION_SECS))],
    ))
}

fn session_cookie(value: &str, max_age: i64) -> HeaderValue {
    let c = format!(
        "{SESSION_COOKIE}={value}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={max_age}"
    );
    HeaderValue::from_str(&c).unwrap_or_else(|_| HeaderValue::from_static(""))
}

#[utoipa::path(post, path = "/api/auth/logout", responses(
    (status = 204, description = "Sesión cerrada"),
    (status = 401, description = "Sin credenciales"),
))]
async fn logout(
    State(s): State<AppState>,
    _u: AuthUser,
    jar: CookieJar,
) -> Result<impl IntoResponse, ApiError> {
    if let Some(c) = jar.get(SESSION_COOKIE) {
        let hash = sha256_hex(c.value());
        sqlx::query!("DELETE FROM sessions WHERE token_hash = ?", hash)
            .execute(&s.pool)
            .await?;
    }
    Ok((
        StatusCode::NO_CONTENT,
        [(SET_COOKIE, session_cookie("", 0))],
    ))
}

/// Doble factor del usuario.
#[derive(Serialize, ToSchema, sqlx::FromRow)]
struct TwoFactor {
    created_at: i64,
    /// Claves de recuperación sin usar.
    recovery_left: i64,
}

#[derive(Serialize, ToSchema)]
struct Me {
    id: String,
    username: String,
    /// Privilegios para todo el nodo (valen también para cada VM).
    privileges: Vec<Priv>,
    /// Privilegios de más en VMs concretas, por id de VM.
    vm_privileges: BTreeMap<String, Vec<Priv>>,
    /// Sin él, no lo tiene activado.
    two_factor: Option<TwoFactor>,
}

#[utoipa::path(get, path = "/api/auth/me", responses(
    (status = 200, body = Me),
    (status = 401, description = "Sin credenciales"),
))]
async fn me(State(s): State<AppState>, u: AuthUser) -> Result<Json<Me>, ApiError> {
    let r = sqlx::query!("SELECT id, username FROM users WHERE id = ?", u.user_id)
        .fetch_one(&s.pool)
        .await?;
    let two_factor = sqlx::query_as(
        "SELECT created_at, (SELECT count(*) FROM recovery_codes r WHERE r.user_id = t.user_id) AS recovery_left
         FROM user_totp t WHERE user_id = ?",
    )
    .bind(&u.user_id)
    .fetch_optional(&s.pool)
    .await?;
    let (privileges, vm_privileges) = effective(&u.grants);
    Ok(Json(Me {
        id: r.id,
        username: r.username,
        privileges,
        vm_privileges,
        two_factor,
    }))
}

#[derive(Serialize, ToSchema, sqlx::FromRow)]
struct TokenInfo {
    id: String,
    name: String,
    user_id: String,
    username: String,
    comment: String,
    created_at: i64,
    /// Desde cuándo no vale (segundos Unix); sin ella, no caduca.
    expires_at: Option<i64>,
    last_used_at: Option<i64>,
    revoked_at: Option<i64>,
}

#[derive(Deserialize)]
struct TokenQuery {
    #[serde(default)]
    all: bool,
}

#[utoipa::path(get, path = "/api/tokens", params(
    ("all" = Option<bool>, Query, description = "Los de todos los usuarios, no solo los tuyos"),
), responses(
    (status = 200, body = Vec<TokenInfo>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Los de todos, sin User.Modify"),
))]
async fn list_tokens(
    State(s): State<AppState>,
    u: AuthUser,
    Query(q): Query<TokenQuery>,
) -> Result<Json<Vec<TokenInfo>>, ApiError> {
    if q.all {
        u.require(Priv::UserModify, None)?;
    }
    let rows = sqlx::query_as(
        "SELECT t.id, t.name, t.user_id, u.username, t.comment, t.created_at, t.expires_at,
                t.last_used_at, t.revoked_at
         FROM api_tokens t JOIN users u ON u.id = t.user_id
         WHERE ?1 OR t.user_id = ?2 ORDER BY t.created_at, t.id",
    )
    .bind(q.all)
    .bind(&u.user_id)
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(rows))
}

/// Lo que se puede cambiar de un token.
#[derive(Deserialize, ToSchema)]
struct TokenDetails {
    #[serde(default)]
    comment: String,
    /// Desde cuándo no vale (segundos Unix); sin ella, no caduca.
    #[serde(default)]
    expires_at: Option<i64>,
}

fn check_comment(c: &str) -> Result<String, ApiError> {
    let c = c.trim();
    if c.chars().count() > 200 {
        return Err(ApiError::Validation(vec![FieldError {
            field: "comment",
            message: "200 caracteres como mucho".into(),
        }]));
    }
    Ok(c.to_owned())
}

#[derive(Deserialize, ToSchema)]
struct CreateToken {
    name: String,
    /// ID del usuario al que da acceso; sin él, el tuyo.
    #[serde(default)]
    user_id: Option<String>,
    #[serde(flatten)]
    details: TokenDetails,
}

#[derive(Serialize, ToSchema)]
struct TokenCreated {
    id: String,
    name: String,
    /// Solo se muestra en esta respuesta.
    token: String,
}

#[utoipa::path(post, path = "/api/tokens", request_body = CreateToken, responses(
    (status = 201, body = TokenCreated),
    (status = 400, description = "Nombre o comentario no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Para otro usuario, sin User.Modify, o con un token que caduca"),
    (status = 404, description = "No existe el usuario"),
))]
async fn create_token(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CreateToken>,
) -> Result<(StatusCode, Json<TokenCreated>), ApiError> {
    u.require_lasting()?;
    let owner = req.user_id.unwrap_or_else(|| u.user_id.clone());
    if owner != u.user_id {
        u.require(Priv::UserModify, None)?;
        crate::api::users::user_exists(&s, &owner).await?;
    }
    if req.name.is_empty() || req.name.len() > 64 || req.name.chars().any(char::is_control) {
        return Err(ApiError::Validation(vec![FieldError {
            field: "name",
            message: "debe tener de 1 a 64 caracteres sin control".into(),
        }]));
    }
    let comment = check_comment(&req.details.comment)?;
    let token = format!("nidal_{}", random_hex(32)?);
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO api_tokens (id, project_id, user_id, name, token_hash, created_at, comment, expires_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(owner)
    .bind(&req.name)
    .bind(sha256_hex(&token))
    .bind(now())
    .bind(comment)
    .bind(req.details.expires_at)
    .execute(&s.pool)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(TokenCreated {
            id,
            name: req.name,
            token,
        }),
    ))
}

fn token_changed(rows: u64) -> Result<StatusCode, ApiError> {
    if rows == 0 {
        return Err(ApiError::NotFound("token no encontrado".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(put, path = "/api/tokens/{id}", params(("id" = String, Path, description = "ID del token")),
    request_body = TokenDetails, responses(
    (status = 204, description = "Cambiado"),
    (status = 400, description = "Comentario no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Con un token que caduca"),
    (status = 404, description = "No existe, está revocado, o es de otro usuario y falta User.Modify"),
))]
async fn update_token(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<TokenDetails>,
) -> Result<StatusCode, ApiError> {
    u.require_lasting()?;
    let done = sqlx::query(
        "UPDATE api_tokens SET comment = ?, expires_at = ?
         WHERE id = ? AND revoked_at IS NULL AND (? OR user_id = ?)",
    )
    .bind(check_comment(&req.comment)?)
    .bind(req.expires_at)
    .bind(id)
    .bind(u.can(Priv::UserModify, None))
    .bind(&u.user_id)
    .execute(&s.pool)
    .await?;
    token_changed(done.rows_affected())
}

#[utoipa::path(delete, path = "/api/tokens/{id}", params(("id" = String, Path, description = "ID del token")), responses(
    (status = 204, description = "Revocado"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe, o es de otro usuario y falta User.Modify"),
))]
async fn revoke_token(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let done =
        sqlx::query("UPDATE api_tokens SET revoked_at = ? WHERE id = ? AND (? OR user_id = ?)")
            .bind(now())
            .bind(id)
            .bind(u.can(Priv::UserModify, None))
            .bind(&u.user_id)
            .execute(&s.pool)
            .await?;
    token_changed(done.rows_affected())
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::{Body, to_bytes};
    use axum::http::{HeaderMap, Request};
    use serde_json::{Value, json};
    use sqlx::sqlite::SqlitePoolOptions;
    use tower::ServiceExt;

    use super::*;

    async fn app() -> (Router, SqlitePool) {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::db::migrate(&pool).await.unwrap();
        bootstrap_admin(&pool, Some("secreto".into()))
            .await
            .unwrap();
        (
            crate::testutil::TestApp::bare(pool.clone()).await.router,
            pool,
        )
    }

    async fn call(
        app: &Router,
        method: &str,
        uri: &str,
        auth: Option<(&str, &str)>,
        body: Option<Value>,
    ) -> (StatusCode, HeaderMap, Value) {
        let mut b = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json");
        if let Some((k, v)) = auth {
            b = b.header(k, v);
        }
        let req = b
            .body(body.map_or_else(Body::empty, |v| Body::from(v.to_string())))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (
            status,
            headers,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn login_ok(app: &Router) -> String {
        let (st, h, _) = call(
            app,
            "POST",
            "/api/auth/login",
            None,
            Some(json!({"username":"admin","password":"secreto"})),
        )
        .await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let c = h.get(SET_COOKIE).unwrap().to_str().unwrap().to_owned();
        for flag in ["HttpOnly", "Secure", "SameSite=Strict"] {
            assert!(c.contains(flag), "{c}");
        }
        c.split(';').next().unwrap().to_owned()
    }

    #[tokio::test]
    async fn login_sets_secure_cookie_and_grants_access() {
        let (app, _) = app().await;
        let cookie = login_ok(&app).await;
        let (st, _, body) =
            call(&app, "GET", "/api/auth/me", Some(("cookie", &cookie)), None).await;
        assert_eq!(
            (st, body["username"].as_str()),
            (StatusCode::OK, Some("admin"))
        );
    }

    #[tokio::test]
    async fn wrong_password_and_unknown_user_are_401() {
        let (app, _) = app().await;
        for (u, p) in [("admin", "mala"), ("nadie", "secreto")] {
            let (st, _, _) = call(
                &app,
                "POST",
                "/api/auth/login",
                None,
                Some(json!({"username":u,"password":p})),
            )
            .await;
            assert_eq!(st, StatusCode::UNAUTHORIZED);
        }
        let (st, ..) = call(&app, "GET", "/api/auth/me", None, None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn token_works_until_revoked() {
        let (app, _) = app().await;
        let cookie = login_ok(&app).await;
        let (st, _, t) = call(
            &app,
            "POST",
            "/api/tokens",
            Some(("cookie", &cookie)),
            Some(json!({"name":"cli"})),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let (token, id) = (
            t["token"].as_str().unwrap().to_owned(),
            t["id"].as_str().unwrap().to_owned(),
        );
        assert!(token.starts_with("nidal_"));
        let bearer = format!("Bearer {token}");
        let (st, ..) = call(
            &app,
            "GET",
            "/api/auth/me",
            Some(("authorization", &bearer)),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, ..) = call(
            &app,
            "DELETE",
            &format!("/api/tokens/{id}"),
            Some(("authorization", &bearer)),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, ..) = call(
            &app,
            "GET",
            "/api/auth/me",
            Some(("authorization", &bearer)),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }

    /// Cambiar la contraseña propia echa a las demás sesiones, no a la que la cambia.
    #[tokio::test]
    async fn changing_your_password_closes_your_other_sessions() {
        let (app, pool) = app().await;
        let (mine, other) = (login_ok(&app).await, login_ok(&app).await);
        let me = |c: String| {
            let app = app.clone();
            async move { call(&app, "GET", "/api/auth/me", Some(("cookie", &c)), None).await }
        };
        let id = me(mine.clone()).await.2["id"].as_str().unwrap().to_owned();
        let (st, ..) = call(
            &app,
            "PUT",
            &format!("/api/users/{id}/password"),
            Some(("cookie", &mine)),
            Some(json!({"password": "secreto-nuevo"})),
        )
        .await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert_eq!(me(mine).await.0, StatusCode::OK);
        assert_eq!(me(other).await.0, StatusCode::UNAUTHORIZED);
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 1);
    }

    /// Con todos los huecos ocupados el login espera, y al entrar borra las sesiones caducadas.
    #[tokio::test]
    async fn logins_are_bounded_and_purge_expired_sessions() {
        let (app, pool) = app().await;
        login_ok(&app).await;
        sqlx::query("UPDATE sessions SET expires_at = 1")
            .execute(&pool)
            .await
            .unwrap();
        let all = LOGINS.acquire_many(MAX_LOGINS as u32).await.unwrap();
        let wait = std::time::Duration::from_millis(300);
        assert!(tokio::time::timeout(wait, login_ok(&app)).await.is_err());
        drop(all);
        login_ok(&app).await;
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 1);
    }

    #[tokio::test]
    async fn expired_session_is_401() {
        let (app, pool) = app().await;
        let cookie = login_ok(&app).await;
        sqlx::query("UPDATE sessions SET expires_at = 1")
            .execute(&pool)
            .await
            .unwrap();
        let (st, ..) = call(&app, "GET", "/api/auth/me", Some(("cookie", &cookie)), None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn secrets_are_not_stored_in_clear() {
        let (app, pool) = app().await;
        let cookie = login_ok(&app).await;
        let session = cookie.split('=').nth(1).unwrap().to_owned();
        let (_, _, t) = call(
            &app,
            "POST",
            "/api/tokens",
            Some(("cookie", &cookie)),
            Some(json!({"name":"cli"})),
        )
        .await;
        let token = t["token"].as_str().unwrap();
        for (q, secret) in [
            ("SELECT token_hash FROM sessions", &session),
            ("SELECT token_hash FROM api_tokens", &token.to_owned()),
        ] {
            let hashes: Vec<String> = sqlx::query_scalar(q).fetch_all(&pool).await.unwrap();
            assert_eq!(hashes, vec![sha256_hex(secret)]);
            assert_ne!(&hashes[0], secret);
        }
    }

    async fn call_h(app: &Router, method: &str, uri: &str, headers: &[(&str, &str)]) -> StatusCode {
        let mut b = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        app.clone()
            .oneshot(b.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn origin_is_checked_for_cookie_mutations_only() {
        let (app, _) = app().await;
        let cookie = login_ok(&app).await;
        let url = "/api/instances/x/start";
        let host = ("host", "nidal.test:8443");
        let c = ("cookie", cookie.as_str());
        let origin = |o| ("origin", o);

        // (a) origen ajeno con cookie
        let st = call_h(
            &app,
            "POST",
            url,
            &[host, c, origin("https://evil.example")],
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        // (e) Origin: null, y esquema http
        for o in ["null", "http://nidal.test:8443"] {
            assert_eq!(
                call_h(&app, "POST", url, &[host, c, origin(o)]).await,
                StatusCode::FORBIDDEN,
                "{o}"
            );
        }
        // (b) mismo origen (sin distinguir mayúsculas)
        for o in ["https://nidal.test:8443", "https://NIDAL.test:8443"] {
            let st = call_h(&app, "POST", url, &[host, c, origin(o)]).await;
            assert_eq!(st, StatusCode::NOT_FOUND, "{o}");
        }
        // (d) sin Origin
        assert_eq!(
            call_h(&app, "POST", url, &[host, c]).await,
            StatusCode::NOT_FOUND
        );
        // las lecturas no se comprueban
        let st = call_h(
            &app,
            "GET",
            "/api/instances",
            &[host, c, origin("https://evil.example")],
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        // el puerto cuenta
        let st = call_h(&app, "POST", url, &[host, c, origin("https://nidal.test")]).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // (c) con Bearer el Origin no importa
        let (_, _, t) = call(
            &app,
            "POST",
            "/api/tokens",
            Some(("cookie", &cookie)),
            Some(json!({"name":"cli"})),
        )
        .await;
        let bearer = format!("Bearer {}", t["token"].as_str().unwrap());
        let b = ("authorization", bearer.as_str());
        let st = call_h(
            &app,
            "POST",
            url,
            &[host, b, origin("https://evil.example")],
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    #[test]
    fn same_origin_falls_back_to_the_uri_authority_without_host() {
        let uri: Uri = "https://nidal.test:8443/api/x".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert(ORIGIN, HeaderValue::from_static("https://nidal.test:8443"));
        assert!(same_origin(&h, &uri));
        h.insert(ORIGIN, HeaderValue::from_static("https://otro.test:8443"));
        assert!(!same_origin(&h, &uri));
        assert!(!same_origin(&h, &Uri::from_static("/solo-ruta")));
    }

    #[tokio::test]
    async fn auth_user_carries_the_session_expiry() {
        let (app, pool) = app().await;
        let cookie = login_ok(&app).await;
        let node = std::sync::Arc::new(crate::testutil::FakeNode::default());
        let state = AppState::new(pool, node, vec![]);
        let mut parts = Request::builder()
            .header("cookie", cookie)
            .body(())
            .unwrap()
            .into_parts()
            .0;
        let u = AuthUser::from_request_parts(&mut parts, &state)
            .await
            .unwrap();
        assert!(u.expires_at.is_some_and(|e| e > now()));
    }
}
