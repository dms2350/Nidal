//! Doble factor: códigos de un solo uso de una aplicación (TOTP, RFC 6238) y claves de recuperación.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum_extra::extract::CookieJar;
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit, Mac};
use qrcodegen::{QrCode, QrCodeEcc};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sqlx::SqlitePool;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::users::{user_exists, validation};
use crate::auth::{AuthUser, close_sessions, now, password_matches, random_hex, sha256_hex};
use crate::error::ApiError;
use crate::perm::Priv;
use crate::{AppState, db};

const STEP: i64 = 30;
const MAX_FAILURES: i64 = 5;
const LOCK_SECS: i64 = 300;
const RECOVERY_CODES: usize = 10;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(new_totp))
        .routes(routes!(enable_totp, disable_totp))
        .routes(routes!(renew_recovery))
        .routes(routes!(remove_user_totp))
}

/// Código de 6 cifras del intervalo `step` (RFC 4226, con SHA-1: lo que usan las aplicaciones).
fn code_at(key: &[u8], step: i64) -> Option<String> {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).ok()?;
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let at = usize::from(h[19] & 0xf);
    let n = u32::from_be_bytes([h[at] & 0x7f, h[at + 1], h[at + 2], h[at + 3]]);
    Some(format!("{:06}", n % 1_000_000))
}

/// Intervalo al que corresponde `code`, posterior a `last`. Vale también el anterior y el siguiente: los relojes no
/// van iguales.
fn matching_step(secret: &str, code: &str, last: i64, at: i64) -> Option<i64> {
    let key = BASE32_NOPAD.decode(secret.as_bytes()).ok()?;
    let step = at / STEP;
    (step - 1..=step + 1).find(|s| *s > last && code_at(&key, *s).as_deref() == Some(code))
}

/// Sin espacios ni guiones: las aplicaciones y la gente los separan de muchas maneras.
fn normalize(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Segundo paso del inicio de sesión, con la contraseña ya comprobada: 400 en el campo `code` si el usuario tiene
/// doble factor y el código falta o no vale.
pub async fn check_login(
    pool: &SqlitePool,
    user_id: &str,
    code: Option<&str>,
) -> Result<(), ApiError> {
    // Con el turno de escritura: dos intentos a la vez no usan el mismo código ni se saltan el tope.
    let mut tx = db::begin_write(pool).await?;
    let row: Option<(String, i64, i64)> =
        sqlx::query_as("SELECT secret, last_step, locked_until FROM user_totp WHERE user_id = ?")
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((secret, last, locked_until)) = row else {
        return Ok(());
    };
    let code = normalize(code.unwrap_or_default());
    if code.is_empty() {
        return Err(validation(
            "code",
            "escribe el código de tu aplicación, o una clave de recuperación",
        ));
    }
    let t = now();
    if code.len() == 6 {
        if locked_until > t {
            return Err(validation(
                "code",
                "demasiados códigos fallidos: espera 5 minutos o usa una clave de recuperación",
            ));
        }
        if let Some(step) = matching_step(&secret, &code, last, t) {
            sqlx::query("UPDATE user_totp SET last_step = ?, failures = 0 WHERE user_id = ?")
                .bind(step)
                .bind(user_id)
                .execute(&mut *tx)
                .await?;
            return Ok(tx.commit().await?);
        }
        // Tras el tope, cada fallo más vuelve a bloquear: un intento cada 5 minutos.
        sqlx::query(
            "UPDATE user_totp SET failures = failures + 1,
                 locked_until = CASE WHEN failures + 1 >= ?1 THEN ?2 ELSE 0 END WHERE user_id = ?3",
        )
        .bind(MAX_FAILURES)
        .bind(t + LOCK_SECS)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    } else {
        // Las claves de recuperación son de 80 bits: no se adivinan, y sirven aunque haya bloqueo.
        let used = sqlx::query("DELETE FROM recovery_codes WHERE user_id = ? AND code_hash = ?")
            .bind(user_id)
            .bind(sha256_hex(&code))
            .execute(&mut *tx)
            .await?;
        if used.rows_affected() > 0 {
            return Ok(tx.commit().await?);
        }
    }
    tx.commit().await?;
    Err(validation(
        "code",
        "no vale. Prueba con el siguiente y comprueba la hora del teléfono y la del nodo",
    ))
}

/// Quita el doble factor de un usuario por su nombre: `nidal-server --remove-2fa`, para quien se queda fuera.
pub async fn remove_by_name(pool: &SqlitePool, username: &str) -> anyhow::Result<()> {
    let done = sqlx::query(
        "DELETE FROM user_totp WHERE user_id = (SELECT id FROM users WHERE username = ?)",
    )
    .bind(username)
    .execute(pool)
    .await?;
    anyhow::ensure!(
        done.rows_affected() > 0,
        "{username} no existe o no tiene doble factor"
    );
    Ok(())
}

#[derive(Serialize, ToSchema)]
struct NewTotp {
    /// En base32, para escribirla a mano. Todavía no está guardada.
    secret: String,
    /// La misma, como enlace `otpauth://`.
    uri: String,
    /// Lado del código QR, en cuadros.
    qr_size: i32,
    /// Trazado SVG de sus cuadros oscuros.
    qr_path: String,
}

#[utoipa::path(post, path = "/api/auth/totp/new", responses(
    (status = 200, body = NewTotp, description = "Clave nueva; no se guarda hasta confirmarla con `PUT /api/auth/totp`"),
    (status = 401, description = "Sin credenciales"),
))]
async fn new_totp(State(s): State<AppState>, u: AuthUser) -> Result<Json<NewTotp>, ApiError> {
    let mut key = [0u8; 20];
    getrandom::fill(&mut key).map_err(|e| ApiError::Internal(e.to_string()))?;
    let secret = BASE32_NOPAD.encode(&key);
    let user: String = sqlx::query_scalar("SELECT username FROM users WHERE id = ?")
        .bind(&u.user_id)
        .fetch_one(&s.pool)
        .await?;
    // El nombre del equipo distingue en la aplicación un Nidal de otro.
    let host: String = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-.".contains(*c))
        .collect();
    let uri = format!("otpauth://totp/Nidal:{user}%40{host}?secret={secret}&issuer=Nidal");
    let qr = QrCode::encode_text(&uri, QrCodeEcc::Medium)
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let qr_size = qr.size();
    let qr_path = (0..qr_size)
        .flat_map(|y| (0..qr_size).map(move |x| (x, y)))
        .filter(|(x, y)| qr.get_module(*x, *y))
        .map(|(x, y)| format!("M{x} {y}h1v1h-1z"))
        .collect();
    Ok(Json(NewTotp {
        secret,
        uri,
        qr_size,
        qr_path,
    }))
}

async fn require_password(s: &AppState, u: &AuthUser, password: String) -> Result<(), ApiError> {
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(&u.user_id)
        .fetch_one(&s.pool)
        .await?;
    if password_matches(hash, password).await? {
        return Ok(());
    }
    Err(validation("password", "no es tu contraseña"))
}

/// Cambia las claves de recuperación por otras; devuelve las nuevas.
async fn replace_recovery(
    tx: &mut sqlx::SqliteConnection,
    user_id: &str,
) -> Result<Vec<String>, ApiError> {
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let mut out = Vec::with_capacity(RECOVERY_CODES);
    for _ in 0..RECOVERY_CODES {
        let code = random_hex(10)?;
        sqlx::query("INSERT INTO recovery_codes (user_id, code_hash) VALUES (?, ?)")
            .bind(user_id)
            .bind(sha256_hex(&code))
            .execute(&mut *tx)
            .await?;
        out.push(format!(
            "{}-{}-{}-{}",
            &code[..5],
            &code[5..10],
            &code[10..15],
            &code[15..]
        ));
    }
    Ok(out)
}

#[derive(Deserialize, ToSchema)]
struct EnableTotp {
    /// La de `POST /api/auth/totp/new`.
    secret: String,
    /// El código que da la aplicación con esa clave.
    code: String,
    /// La contraseña actual.
    password: String,
}

#[derive(Serialize, ToSchema)]
struct RecoveryCodes {
    /// Cada una vale una vez. Solo se muestran en esta respuesta.
    recovery_codes: Vec<String>,
}

#[utoipa::path(put, path = "/api/auth/totp", request_body = EnableTotp, responses(
    (status = 200, body = RecoveryCodes, description = "Activado; se cierran tus demás sesiones"),
    (status = 400, description = "Clave, código o contraseña no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 409, description = "Ya lo tienes activado"),
))]
async fn enable_totp(
    State(s): State<AppState>,
    u: AuthUser,
    jar: CookieJar,
    Json(req): Json<EnableTotp>,
) -> Result<Json<RecoveryCodes>, ApiError> {
    require_password(&s, &u, req.password).await?;
    if BASE32_NOPAD
        .decode(req.secret.as_bytes())
        .map_or(0, |k| k.len())
        != 20
    {
        return Err(validation("secret", "no es una clave de Nidal"));
    }
    let t = now();
    let step = matching_step(&req.secret, &normalize(&req.code), 0, t).ok_or_else(|| {
        validation(
            "code",
            "no vale. Prueba con el siguiente y comprueba la hora del teléfono y la del nodo",
        )
    })?;
    let mut tx = db::begin_write(&s.pool).await?;
    let done = sqlx::query(
        "INSERT INTO user_totp (user_id, secret, created_at, last_step) VALUES (?, ?, ?, ?)
         ON CONFLICT DO NOTHING",
    )
    .bind(&u.user_id)
    .bind(&req.secret)
    .bind(t)
    .bind(step)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::Conflict("ya tienes doble factor".into()));
    }
    let recovery_codes = replace_recovery(&mut tx, &u.user_id).await?;
    // Las demás se abrieron solo con la contraseña.
    close_sessions(&mut tx, &u, &u.user_id, &jar).await?;
    tx.commit().await?;
    Ok(Json(RecoveryCodes { recovery_codes }))
}

#[derive(Deserialize, ToSchema)]
struct CurrentPassword {
    /// La contraseña actual.
    password: String,
}

#[utoipa::path(delete, path = "/api/auth/totp", request_body = CurrentPassword, responses(
    (status = 204, description = "Quitado, con sus claves de recuperación"),
    (status = 400, description = "Contraseña no válida"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No lo tienes activado"),
))]
async fn disable_totp(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CurrentPassword>,
) -> Result<StatusCode, ApiError> {
    require_password(&s, &u, req.password).await?;
    remove(&s, &u.user_id).await
}

#[utoipa::path(post, path = "/api/auth/totp/recovery", request_body = CurrentPassword, responses(
    (status = 200, body = RecoveryCodes, description = "Claves nuevas; las anteriores dejan de valer"),
    (status = 400, description = "Contraseña no válida"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No tienes doble factor"),
))]
async fn renew_recovery(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CurrentPassword>,
) -> Result<Json<RecoveryCodes>, ApiError> {
    require_password(&s, &u, req.password).await?;
    let mut tx = db::begin_write(&s.pool).await?;
    let on: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM user_totp WHERE user_id = ?)")
        .bind(&u.user_id)
        .fetch_one(&mut *tx)
        .await?;
    if !on {
        return Err(ApiError::NotFound("no tiene doble factor".into()));
    }
    let recovery_codes = replace_recovery(&mut tx, &u.user_id).await?;
    tx.commit().await?;
    Ok(Json(RecoveryCodes { recovery_codes }))
}

async fn remove(s: &AppState, user_id: &str) -> Result<StatusCode, ApiError> {
    let done = sqlx::query("DELETE FROM user_totp WHERE user_id = ?")
        .bind(user_id)
        .execute(&s.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::NotFound("no tiene doble factor".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/users/{id}/totp", params(("id" = String, Path, description = "ID del usuario")), responses(
    (status = 204, description = "Quitado: vuelve a entrar solo con su contraseña"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe o no tiene doble factor"),
    (status = 409, description = "Eres tú: se quita con tu contraseña, en `DELETE /api/auth/totp`"),
))]
async fn remove_user_totp(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    if id == u.user_id {
        return Err(ApiError::Conflict(
            "el tuyo se quita en «Mi cuenta», con tu contraseña".into(),
        ));
    }
    user_exists(&s, &id).await?;
    remove(&s, &id).await
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::testutil::TestApp;

    /// Vectores del RFC 6238 (SHA-1), con las 6 últimas cifras.
    #[test]
    fn codes_match_the_rfc() {
        let key = b"12345678901234567890";
        for (t, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_234_567_890, "005924"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(code_at(key, t / STEP).unwrap(), code, "{t}");
        }
        let secret = BASE32_NOPAD.encode(key);
        assert_eq!(matching_step(&secret, "287082", 0, 59 + STEP), Some(1));
        assert_eq!(matching_step(&secret, "287082", 0, 59 + 2 * STEP), None);
        assert_eq!(matching_step(&secret, "287082", 1, 59), None, "ya usado");
    }

    #[tokio::test]
    async fn second_factor_guards_the_login() {
        let app = TestApp::new().await;
        let (uid, t) = app.user_with_token("ana").await;
        let login = async |code: Option<&str>| {
            let body = json!({"username": "ana", "password": "contraseña", "code": code});
            app.call("POST", "/api/auth/login", Some(body)).await
        };
        let field = |v: &Value| v["fields"][0]["field"].as_str().map(str::to_owned);
        assert_eq!(login(None).await.0, StatusCode::NO_CONTENT);

        let (_, new) = app.call_as(&t, "POST", "/api/auth/totp/new", None).await;
        let secret = new["secret"].as_str().unwrap().to_owned();
        let key = BASE32_NOPAD.decode(secret.as_bytes()).unwrap();
        let code = |delta: i64| code_at(&key, now() / STEP + delta).unwrap();
        let enable = async |code: String, password: &str| {
            let body = json!({"secret": secret, "code": code, "password": password});
            app.call_as(&t, "PUT", "/api/auth/totp", Some(body)).await
        };
        assert_eq!(
            field(&enable(code(0), "otra").await.1).as_deref(),
            Some("password")
        );
        assert_eq!(
            field(&enable("x".into(), "contraseña").await.1).as_deref(),
            Some("code")
        );
        // Aquí el actual y luego el siguiente: así da igual que el reloj cambie de intervalo entre medias.
        let (st, v) = enable(code(0), "contraseña").await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let recovery: Vec<String> = serde_json::from_value(v["recovery_codes"].clone()).unwrap();
        assert_eq!(recovery.len(), RECOVERY_CODES);
        let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = ?")
            .bind(&uid)
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(sessions, 0, "las de antes se cierran");
        assert_eq!(enable(code(0), "contraseña").await.0, StatusCode::CONFLICT);

        // La contraseña sola no basta, y una mala no dice que hay segundo factor.
        let (st, v) = login(None).await;
        assert_eq!(
            (st, field(&v).as_deref()),
            (StatusCode::BAD_REQUEST, Some("code"))
        );
        let bad = json!({"username": "ana", "password": "mala"});
        let (st, _) = app.call("POST", "/api/auth/login", Some(bad)).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        let good = code(1);
        assert_eq!(login(Some(&good)).await.0, StatusCode::NO_CONTENT);
        assert_eq!(
            login(Some(&good)).await.0,
            StatusCode::BAD_REQUEST,
            "repetido"
        );

        // Tras 5 fallos no vale ni uno bueno; una clave de recuperación sí, una vez.
        let wrong = if good == "000000" { "000001" } else { "000000" };
        for _ in 0..MAX_FAILURES {
            assert_eq!(login(Some(wrong)).await.0, StatusCode::BAD_REQUEST);
        }
        sqlx::query("UPDATE user_totp SET last_step = 0")
            .execute(&app.pool)
            .await
            .unwrap();
        assert_eq!(login(Some(&code(0))).await.0, StatusCode::BAD_REQUEST);
        let typed = recovery[0].to_uppercase();
        assert_eq!(login(Some(&typed)).await.0, StatusCode::NO_CONTENT);
        assert_eq!(login(Some(&typed)).await.0, StatusCode::BAD_REQUEST);
        sqlx::query("UPDATE user_totp SET locked_until = 0")
            .execute(&app.pool)
            .await
            .unwrap();
        assert_eq!(login(Some(&code(0))).await.0, StatusCode::NO_CONTENT);

        // Claves nuevas: las de antes no valen.
        let pw = json!({"password": "contraseña"});
        let (st, v) = app
            .call_as(&t, "POST", "/api/auth/totp/recovery", Some(pw.clone()))
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(login(Some(&recovery[1])).await.0, StatusCode::BAD_REQUEST);
        let (_, me) = app.call_as(&t, "GET", "/api/auth/me", None).await;
        assert_eq!(me["two_factor"]["recovery_left"], json!(RECOVERY_CODES));

        // Lo quita el administrador, o uno mismo con su contraseña; nadie más.
        let url = format!("/api/users/{uid}/totp");
        let (st, _) = app.call_as(&t, "DELETE", &url, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (_, users) = app.call("GET", "/api/users", None).await;
        let on: Vec<_> = users
            .as_array()
            .unwrap()
            .iter()
            .map(|u| &u["two_factor"])
            .collect();
        assert_eq!(on, [&json!(false), &json!(true)]);
        let (st, _) = app.call("DELETE", &url, None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert_eq!(login(None).await.0, StatusCode::NO_CONTENT);
        let (st, _) = app.call_as(&t, "DELETE", "/api/auth/totp", Some(pw)).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert!(remove_by_name(&app.pool, "ana").await.is_err());
    }
}
