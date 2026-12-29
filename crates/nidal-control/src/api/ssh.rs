//! Acceso SSH de root a un nodo (docs/fase52-plan.md). Todo pide ser administrador: quien entra por aquí
//! manda en el equipo.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use nidal_common::{FieldError, HostSsh, NIDAL_SSH_KEY, NodeApi, SshChange, is_ssh_key};
use serde::{Deserialize, Serialize};
use ssh_key::getrandom::SysRng;
use ssh_key::rand_core::UnwrapErr;
use ssh_key::{Algorithm, LineEnding, PrivateKey};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::node::find_node;
use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;
use crate::tasks;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_ssh, put_ssh))
        .routes(routes!(add_key))
        .routes(routes!(remove_key))
        .routes(routes!(create_key))
}

#[derive(Deserialize, ToSchema)]
struct SshRequest {
    /// Que root pueda entrar con su contraseña, además de con las llaves.
    password: bool,
}

#[derive(Deserialize, ToSchema)]
struct SshKeyRequest {
    /// La pública, en una línea: `tipo llave [comentario]`.
    key: String,
}

/// Sin `Debug`: la frase no puede acabar en un registro.
#[derive(Deserialize, ToSchema)]
struct NewSshKeyRequest {
    /// Cifra la llave privada. No se guarda: sin ella la llave no sirve.
    passphrase: String,
}

#[derive(Serialize, ToSchema)]
struct NewSshKey {
    /// En formato OpenSSH, cifrada con la frase. Solo se entrega esta vez.
    private_key: String,
    fingerprint: String,
}

fn conflict(e: anyhow::Error) -> ApiError {
    ApiError::Conflict(format!("{e:#}"))
}

fn invalid(field: &'static str, message: &str) -> ApiError {
    ApiError::Validation(vec![FieldError {
        field,
        message: message.into(),
    }])
}

async fn state(node: &dyn NodeApi) -> Result<HostSsh, ApiError> {
    let ssh = node.host_ssh().await.map_err(conflict)?;
    ssh.ok_or_else(|| ApiError::Conflict("este equipo no tiene servidor SSH".into()))
}

/// Hace el cambio y lo apunta en «Tareas»; devuelve cómo queda.
async fn change(
    s: &AppState,
    u: &AuthUser,
    id: &str,
    change: SshChange,
    what: &str,
) -> Result<HostSsh, ApiError> {
    let node = find_node(s, id)?;
    node.change_ssh(&change).await.map_err(conflict)?;
    tasks::record(s, &u.user_id, "node_ssh", id, what).await;
    state(&*node).await
}

/// Cómo entra root por SSH.
#[utoipa::path(get, path = "/api/nodes/{id}/ssh", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = HostSsh),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify, que solo tienen los administradores"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El equipo no tiene servidor SSH, o el nodo no pudo leerlo"),
))]
async fn get_ssh(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<HostSsh>, ApiError> {
    u.require(Priv::UserModify, None)?;
    Ok(Json(state(&*find_node(&s, &id)?).await?))
}

/// Deja que root entre con contraseña, o no.
#[utoipa::path(put, path = "/api/nodes/{id}/ssh", params(("id" = String, Path, description = "Id del nodo")), request_body = SshRequest, responses(
    (status = 200, body = HostSsh, description = "Como queda"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify, que solo tienen los administradores"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo cambiarlo, y sigue como estaba"),
))]
async fn put_ssh(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<SshRequest>,
) -> Result<Json<HostSsh>, ApiError> {
    u.require(Priv::UserModify, None)?;
    let what = if req.password {
        "entrar con contraseña: activado"
    } else {
        "entrar con contraseña: desactivado"
    };
    let new = SshChange::Password(req.password);
    Ok(Json(change(&s, &u, &id, new, what).await?))
}

/// Añade una llave pública.
#[utoipa::path(post, path = "/api/nodes/{id}/ssh/keys", params(("id" = String, Path, description = "Id del nodo")), request_body = SshKeyRequest, responses(
    (status = 201, body = HostSsh, description = "Como queda"),
    (status = 400, description = "No es una llave pública"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify, que solo tienen los administradores"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Ya está, o el nodo no pudo añadirla"),
))]
async fn add_key(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<SshKeyRequest>,
) -> Result<(StatusCode, Json<HostSsh>), ApiError> {
    u.require(Priv::UserModify, None)?;
    let key = req.key.trim();
    if key.contains("PRIVATE KEY") {
        return Err(invalid(
            "key",
            "esa es la llave privada: aquí va la pública, la del fichero .pub",
        ));
    }
    if !is_ssh_key(key) {
        return Err(invalid(
            "key",
            "una sola línea que empiece por ssh-ed25519, ssh-rsa, ecdsa-sha2- o sk-",
        ));
    }
    if key.ends_with(NIDAL_SSH_KEY) {
        return Err(invalid(
            "key",
            "ese comentario es el de las llaves que crea Nidal: pon otro",
        ));
    }
    let comment = key.split_whitespace().skip(2).collect::<Vec<_>>().join(" ");
    let what = format!("llave añadida: {comment}");
    let new = change(&s, &u, &id, SshChange::AddKey(key.into()), &what).await?;
    Ok((StatusCode::CREATED, Json(new)))
}

/// Quita una llave. Las sesiones ya abiertas con ella siguen.
#[utoipa::path(delete, path = "/api/nodes/{id}/ssh/keys/{key}", params(("id" = String, Path, description = "Id del nodo"), ("key" = String, Path, description = "Id de la llave")), responses(
    (status = 200, body = HostSsh, description = "Como queda"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify, que solo tienen los administradores"),
    (status = 404, description = "No existe el nodo o la llave"),
    (status = 409, description = "El nodo no pudo quitarla"),
))]
async fn remove_key(
    State(s): State<AppState>,
    u: AuthUser,
    Path((id, key)): Path<(String, String)>,
) -> Result<Json<HostSsh>, ApiError> {
    u.require(Priv::UserModify, None)?;
    let now = state(&*find_node(&s, &id)?).await?;
    let found = now.keys.into_iter().find(|k| k.id == key);
    let k = found.ok_or_else(|| ApiError::NotFound("esa llave no está en el nodo".into()))?;
    let what = format!("llave quitada: {} {}", k.fingerprint, k.comment);
    Ok(Json(
        change(&s, &u, &id, SshChange::RemoveKey(key), &what).await?,
    ))
}

/// Pareja nueva: la privada ya cifrada, la línea de la pública y su huella. Tarda, a propósito, lo que
/// tarda en cifrarse.
fn new_key(passphrase: &str) -> ssh_key::Result<(String, String, String)> {
    let mut key = PrivateKey::random(&mut UnwrapErr(SysRng), Algorithm::Ed25519)?;
    key.set_comment(NIDAL_SSH_KEY);
    let private = key.encrypt(&mut SysRng, passphrase)?;
    Ok((
        private.to_openssh(LineEnding::LF)?.to_string(),
        key.public_key().to_openssh()?,
        key.fingerprint(Default::default()).to_string(),
    ))
}

/// Crea una llave de acceso y entrega la privada, cifrada con la frase. La anterior creada así deja de valer.
#[utoipa::path(post, path = "/api/nodes/{id}/ssh/new-key", params(("id" = String, Path, description = "Id del nodo")), request_body = NewSshKeyRequest, responses(
    (status = 201, body = NewSshKey, description = "Nidal no guarda la privada: no se puede volver a pedir"),
    (status = 400, description = "La frase es corta"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify, que solo tienen los administradores"),
    (status = 404, description = "No existe"),
    (status = 409, description = "El nodo no pudo añadirla"),
))]
async fn create_key(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<NewSshKeyRequest>,
) -> Result<Response, ApiError> {
    u.require(Priv::UserModify, None)?;
    find_node(&s, &id)?;
    let length = req.passphrase.chars().count();
    if !(12..=128).contains(&length) || req.passphrase.chars().any(char::is_control) {
        return Err(invalid("passphrase", "de 12 a 128 caracteres"));
    }
    let made = tokio::task::spawn_blocking(move || new_key(&req.passphrase));
    let (private_key, public, fingerprint) = made
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let what = format!("llave creada por Nidal: {fingerprint}");
    change(&s, &u, &id, SshChange::NidalKey(public), &what).await?;
    let body = NewSshKey {
        private_key,
        fingerprint,
    };
    let no_store = [(header::CACHE_CONTROL, "no-store")];
    Ok((StatusCode::CREATED, no_store, Json(body)).into_response())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testutil::TestApp;

    #[tokio::test]
    async fn only_admins_open_ssh_and_the_private_key_stays_out() {
        let app = TestApp::new().await;
        let ssh = "/api/nodes/local/ssh";
        let (keys, new) = (format!("{ssh}/keys"), format!("{ssh}/new-key"));
        let (st, v) = app.call("GET", ssh, None).await;
        assert_eq!((st, &v["password"]), (StatusCode::OK, &json!(false)));

        let before = app.node.calls().len();
        for (uri, body, field) in [
            (&keys, json!({"key": "hola"}), "key"),
            (
                &keys,
                json!({"key": "-----BEGIN OPENSSH PRIVATE KEY-----"}),
                "key",
            ),
            (
                &keys,
                json!({"key": format!("ssh-ed25519 AAAA {NIDAL_SSH_KEY}")}),
                "key",
            ),
            (&new, json!({"passphrase": "corta"}), "passphrase"),
        ] {
            let (st, v) = app.call("POST", uri, Some(body)).await;
            assert_eq!(
                (st, &v["fields"][0]["field"]),
                (StatusCode::BAD_REQUEST, &json!(field))
            );
        }
        assert_eq!(app.node.calls().len(), before, "no llega al nodo");

        let (st, v) = app.call("PUT", ssh, Some(json!({"password": true}))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(
            app.node.calls().last().unwrap(),
            "change_ssh Password(true)"
        );

        let phrase = "una frase de paso";
        let (st, v) = app
            .call("POST", &new, Some(json!({"passphrase": phrase})))
            .await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let private = v["private_key"].as_str().unwrap();
        let key = PrivateKey::from_openssh(private).unwrap();
        assert!(key.is_encrypted() && key.decrypt("otra").is_err());
        let public = key
            .decrypt(phrase)
            .unwrap()
            .public_key()
            .to_openssh()
            .unwrap();
        // Al nodo solo llega la pública, y la base de datos no guarda ni la privada ni la frase.
        let sent = app.node.calls().last().unwrap().clone();
        assert_eq!(sent, format!("change_ssh NidalKey({public:?})"));
        let (_, tasks) = app.call("GET", "/api/tasks", None).await;
        assert_eq!(
            (&tasks[0]["kind"], &tasks[0]["user"], &tasks[0]["status"]),
            (&json!("node_ssh"), &json!("admin"), &json!("succeeded"))
        );
        let logs: Vec<String> = sqlx::query_scalar("SELECT log FROM tasks ORDER BY rowid")
            .fetch_all(&app.pool)
            .await
            .unwrap();
        assert_eq!(logs.len(), 2);
        assert!(
            logs[1].contains("SHA256:") && !logs[1].contains(phrase),
            "{logs:?}"
        );

        let (st, _) = app.call("DELETE", &format!("{keys}/nada"), None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Un rol propio con Sys.Modify no basta: SSH da más que cualquier rol.
        let (id, token) = app.user_with_token("ana").await;
        let role = json!({"role": "Tecnico", "privileges": ["Sys.Audit", "Sys.Modify"]});
        let (st, v) = app.call("POST", "/api/roles", Some(role)).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let grant = json!({"role": "Tecnico", "vm": null});
        let (st, v) = app
            .call("POST", &format!("/api/users/{id}/grants"), Some(grant))
            .await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let key = json!({"key": "ssh-ed25519 AAAA ana"});
        for (method, uri, body) in [
            ("GET", ssh, None),
            ("PUT", ssh, Some(json!({"password": true}))),
            ("POST", &*keys, Some(key)),
            ("POST", &*new, Some(json!({"passphrase": phrase}))),
            ("DELETE", &*format!("{keys}/nada"), None),
        ] {
            let (st, _) = app.call_as(&token, method, uri, body).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{method} {uri}");
        }
    }
}
