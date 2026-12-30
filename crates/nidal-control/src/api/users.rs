//! Usuarios, roles propios y permisos (roles para todo el nodo o para una VM). Gestionarlos pide `User.Modify`,
//! que solo da el rol Administrator asignado para todo el nodo.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum_extra::extract::CookieJar;
use nidal_common::{DEFAULT_PROJECT_ID, FieldError};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::instances::{resolve, to_db};
use crate::auth::{
    AuthUser, SESSION_COOKIE, effective, hash_password, load_grants, now, sha256_hex,
};
use crate::error::ApiError;
use crate::perm::{Priv, Role, parse_privs};
use crate::{AppState, db};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_users, create_user))
        .routes(routes!(update_user, delete_user))
        .routes(routes!(set_password))
        .routes(routes!(user_permissions))
        .routes(routes!(add_grant))
        .routes(routes!(delete_grant))
        .routes(routes!(list_roles, create_role))
        .routes(routes!(update_role, delete_role))
}

/// Rol asignado a un usuario.
#[derive(Serialize, ToSchema)]
pub struct GrantView {
    pub id: i64,
    pub role: String,
    /// VM a la que se limita; sin ella vale para todo el nodo.
    pub vm_id: Option<String>,
    pub vm_name: Option<String>,
}

/// Lo que un administrador puede cambiar de un usuario.
#[derive(Clone, Serialize, Deserialize, ToSchema, sqlx::FromRow)]
pub struct UserProfile {
    #[serde(default)]
    pub full_name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub comment: String,
    /// Desactivado no puede entrar, y sus tokens no valen.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Desde cuándo no puede entrar (segundos Unix); sin ella, no caduca.
    #[serde(default)]
    pub expires_at: Option<i64>,
}

fn yes() -> bool {
    true
}

fn check_profile(p: UserProfile) -> Result<UserProfile, ApiError> {
    let p = UserProfile {
        full_name: p.full_name.trim().to_owned(),
        email: p.email.trim().to_owned(),
        comment: p.comment.trim().to_owned(),
        ..p
    };
    if p.full_name.chars().count() > 100 {
        return Err(validation("full_name", "100 caracteres como mucho"));
    }
    if !p.email.is_empty() && p.email.parse::<lettre::Address>().is_err() {
        return Err(validation("email", "una dirección como ana@ejemplo.com"));
    }
    if p.comment.chars().count() > 200 {
        return Err(validation("comment", "200 caracteres como mucho"));
    }
    Ok(p)
}

/// 409 si con lo que se acaba de hacer no quedaría un administrador que pueda entrar siempre: nadie podría arreglarlo.
async fn keep_an_admin(tx: &mut sqlx::SqliteConnection) -> Result<(), ApiError> {
    let left: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users u JOIN acl a ON a.user_id = u.id
         WHERE a.role = ? AND a.vm_id IS NULL AND u.enabled = 1 AND u.expires_at IS NULL)",
    )
    .bind(to_db(&Role::Administrator))
    .fetch_one(tx)
    .await?;
    if left {
        return Ok(());
    }
    Err(ApiError::Conflict(
        "tiene que quedar al menos un administrador activo y que no caduque".into(),
    ))
}

#[derive(sqlx::FromRow)]
struct UserRow {
    id: String,
    username: String,
    created_at: i64,
    #[sqlx(flatten)]
    profile: UserProfile,
}

#[derive(Serialize, ToSchema)]
pub struct UserView {
    pub id: String,
    pub username: String,
    pub created_at: i64,
    #[serde(flatten)]
    pub profile: UserProfile,
    pub grants: Vec<GrantView>,
}

#[derive(Serialize, ToSchema)]
pub struct RoleView {
    pub role: String,
    /// Predefinido: no se cambia ni se borra.
    pub builtin: bool,
    pub privileges: Vec<Priv>,
}

pub(super) fn validation(field: &'static str, message: &str) -> ApiError {
    ApiError::Validation(vec![FieldError {
        field,
        message: message.into(),
    }])
}

/// 409 con `msg` si lo que se guardaba ya existía.
pub(super) fn unique_or<T>(
    r: Result<T, sqlx::Error>,
    msg: impl FnOnce() -> String,
) -> Result<T, ApiError> {
    match r {
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Err(ApiError::Conflict(msg())),
        r => Ok(r?),
    }
}

/// Nombre de usuario, de rol o de grupo.
pub(super) fn check_name(field: &'static str, name: &str) -> Result<(), ApiError> {
    let valid = (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if !valid {
        return Err(validation(
            field,
            "de 1 a 32 caracteres: letras, números, punto, guion y guion bajo",
        ));
    }
    Ok(())
}

fn check_password(p: &str) -> Result<(), ApiError> {
    if p.chars().count() < 8 || p.len() > 256 {
        return Err(validation("password", "debe tener de 8 a 256 caracteres"));
    }
    Ok(())
}

async fn hash(p: String) -> Result<String, ApiError> {
    tokio::task::spawn_blocking(move || hash_password(&p))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(e.to_string()))
}

pub(crate) async fn user_exists(s: &AppState, id: &str) -> Result<(), ApiError> {
    sqlx::query_scalar!(r#"SELECT 1 AS "x!: i64" FROM users WHERE id = ?"#, id)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(|| ApiError::NotFound("usuario no encontrado".into()))?;
    Ok(())
}

#[utoipa::path(get, path = "/api/roles", responses(
    (status = 200, body = Vec<RoleView>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_roles(
    State(s): State<AppState>,
    _u: AuthUser,
) -> Result<Json<Vec<RoleView>>, ApiError> {
    let custom: Vec<(String, String)> =
        sqlx::query_as("SELECT name, privileges FROM roles ORDER BY name")
            .fetch_all(&s.pool)
            .await?;
    let builtin = Role::ALL.iter().map(|r| RoleView {
        role: to_db(r),
        builtin: true,
        privileges: r.privs().to_vec(),
    });
    let custom = custom.into_iter().map(|(role, p)| RoleView {
        role,
        builtin: false,
        privileges: parse_privs(&p),
    });
    Ok(Json(builtin.chain(custom).collect()))
}

/// Privilegios de un rol propio, ordenados y sin repetir. `User.Modify` no se admite: quien
/// gestiona usuarios puede asignarse Administrator, y así siempre queda un administrador.
fn check_privs(mut p: Vec<Priv>) -> Result<Vec<Priv>, ApiError> {
    p.sort();
    p.dedup();
    if p.is_empty() {
        return Err(validation("privileges", "elige al menos un privilegio"));
    }
    if p.contains(&Priv::UserModify) {
        return Err(validation(
            "privileges",
            "User.Modify solo lo da el rol Administrator",
        ));
    }
    Ok(p)
}

fn privs_json(p: &[Priv]) -> Result<String, ApiError> {
    serde_json::to_string(p).map_err(|e| ApiError::Internal(e.to_string()))
}

fn not_builtin(name: &str) -> Result<(), ApiError> {
    if Role::ALL
        .iter()
        .any(|r| to_db(r).eq_ignore_ascii_case(name))
    {
        return Err(ApiError::Conflict(format!("{name} es un rol predefinido")));
    }
    Ok(())
}

#[derive(Deserialize, ToSchema)]
struct CreateRole {
    role: String,
    privileges: Vec<Priv>,
}

#[utoipa::path(post, path = "/api/roles", request_body = CreateRole, responses(
    (status = 201, body = RoleView),
    (status = 400, description = "Nombre o privilegios no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 409, description = "Ya existe"),
))]
async fn create_role(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CreateRole>,
) -> Result<(StatusCode, Json<RoleView>), ApiError> {
    u.require(Priv::UserModify, None)?;
    let role = req.role.trim().to_owned();
    check_name("role", &role)?;
    not_builtin(&role)?;
    let privileges = check_privs(req.privileges)?;
    let r = sqlx::query("INSERT INTO roles (name, project_id, privileges) VALUES (?, ?, ?)")
        .bind(&role)
        .bind(DEFAULT_PROJECT_ID.to_string())
        .bind(privs_json(&privileges)?)
        .execute(&s.pool)
        .await;
    unique_or(r, || format!("ya existe el rol {role}"))?;
    Ok((
        StatusCode::CREATED,
        Json(RoleView {
            role,
            builtin: false,
            privileges,
        }),
    ))
}

#[derive(Deserialize, ToSchema)]
struct UpdateRole {
    privileges: Vec<Priv>,
}

#[utoipa::path(put, path = "/api/roles/{role}", params(("role" = String, Path, description = "Nombre del rol")),
    request_body = UpdateRole, responses(
    (status = 204, description = "Cambiado; vale desde la siguiente petición de quien lo tenga"),
    (status = 400, description = "Privilegios no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Es un rol predefinido"),
))]
async fn update_role(
    State(s): State<AppState>,
    u: AuthUser,
    Path(role): Path<String>,
    Json(req): Json<UpdateRole>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    not_builtin(&role)?;
    let done = sqlx::query("UPDATE roles SET privileges = ? WHERE name = ?")
        .bind(privs_json(&check_privs(req.privileges)?)?)
        .bind(&role)
        .execute(&s.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::NotFound("rol no encontrado".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/roles/{role}", params(("role" = String, Path, description = "Nombre del rol")), responses(
    (status = 204, description = "Borrado"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Es un rol predefinido, o algún usuario o grupo lo tiene"),
))]
async fn delete_role(
    State(s): State<AppState>,
    u: AuthUser,
    Path(role): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    not_builtin(&role)?;
    let name = custom_role(&s, &role)
        .await?
        .ok_or_else(|| ApiError::NotFound("rol no encontrado".into()))?;
    let done = sqlx::query(
        "DELETE FROM roles WHERE name = ?1 AND NOT EXISTS (SELECT 1 FROM acl WHERE role = ?1)
         AND NOT EXISTS (SELECT 1 FROM group_acl WHERE role = ?1)",
    )
    .bind(&name)
    .execute(&s.pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::Conflict(format!(
            "algún usuario o grupo tiene el rol {name}; quítaselo primero"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Nombre exacto de un rol propio, si existe.
async fn custom_role(s: &AppState, name: &str) -> Result<Option<String>, ApiError> {
    Ok(sqlx::query_scalar("SELECT name FROM roles WHERE name = ?")
        .bind(name)
        .fetch_optional(&s.pool)
        .await?)
}

#[utoipa::path(get, path = "/api/users", responses(
    (status = 200, body = Vec<UserView>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
))]
async fn list_users(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<UserView>>, ApiError> {
    u.require(Priv::UserModify, None)?;
    let users: Vec<UserRow> = sqlx::query_as(
        "SELECT id, username, created_at, full_name, email, comment, enabled, expires_at FROM users ORDER BY username",
    )
    .fetch_all(&s.pool)
    .await?;
    let grants = sqlx::query!(
        r#"SELECT a.id AS "id!", a.user_id, a.role, a.vm_id, i.name AS "vm_name?"
           FROM acl a LEFT JOIN instances i ON i.id = a.vm_id ORDER BY a.vm_id IS NOT NULL, i.name, a.id"#
    )
    .fetch_all(&s.pool)
    .await?;
    let mut out = Vec::with_capacity(users.len());
    for r in users {
        let mut mine = Vec::new();
        for g in grants.iter().filter(|g| g.user_id == r.id) {
            mine.push(GrantView {
                id: g.id,
                role: g.role.clone(),
                vm_id: g.vm_id.clone(),
                vm_name: g.vm_name.clone(),
            });
        }
        out.push(UserView {
            id: r.id,
            username: r.username,
            created_at: r.created_at,
            profile: r.profile,
            grants: mine,
        });
    }
    Ok(Json(out))
}

#[derive(Deserialize, ToSchema)]
struct CreateUser {
    username: String,
    password: String,
    #[serde(flatten)]
    profile: UserProfile,
}

#[utoipa::path(post, path = "/api/users", request_body = CreateUser, responses(
    (status = 201, body = UserView),
    (status = 400, description = "Nombre o contraseña no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 409, description = "Ya existe"),
))]
async fn create_user(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CreateUser>,
) -> Result<(StatusCode, Json<UserView>), ApiError> {
    u.require(Priv::UserModify, None)?;
    let name = req.username.trim().to_owned();
    check_name("username", &name)?;
    check_password(&req.password)?;
    let profile = check_profile(req.profile)?;
    let taken = sqlx::query_scalar!(
        r#"SELECT 1 AS "x!: i64" FROM users WHERE username = ?"#,
        name
    )
    .fetch_optional(&s.pool)
    .await?;
    if taken.is_some() {
        return Err(ApiError::Conflict(format!("ya existe el usuario {name}")));
    }
    let (id, created, h) = (Uuid::new_v4().to_string(), now(), hash(req.password).await?);
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, created_at, full_name, email, comment, enabled, expires_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&name)
    .bind(h)
    .bind(created)
    .bind(&profile.full_name)
    .bind(&profile.email)
    .bind(&profile.comment)
    .bind(profile.enabled)
    .bind(profile.expires_at)
    .execute(&s.pool)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(UserView {
            id,
            username: name,
            created_at: created,
            profile,
            grants: vec![],
        }),
    ))
}

#[utoipa::path(put, path = "/api/users/{id}", params(("id" = String, Path, description = "ID del usuario")),
    request_body = UserProfile, responses(
    (status = 204, description = "Cambiado; al desactivarlo se cierran sus sesiones"),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Eres tú, o no quedaría ningún administrador que pueda entrar siempre"),
))]
async fn update_user(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UserProfile>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    let p = check_profile(req)?;
    if id == u.user_id && (!p.enabled || p.expires_at.is_some()) {
        return Err(ApiError::Conflict(
            "no puedes desactivarte ni ponerte caducidad a ti mismo".into(),
        ));
    }
    user_exists(&s, &id).await?;
    let mut tx = db::begin_write(&s.pool).await?;
    sqlx::query(
        "UPDATE users SET full_name = ?, email = ?, comment = ?, enabled = ?, expires_at = ? WHERE id = ?",
    )
    .bind(&p.full_name)
    .bind(&p.email)
    .bind(&p.comment)
    .bind(p.enabled)
    .bind(p.expires_at)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    keep_an_admin(&mut tx).await?;
    if !p.enabled {
        sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/users/{id}", params(("id" = String, Path, description = "ID del usuario")), responses(
    (status = 204, description = "Borrado, con sus sesiones, tokens y permisos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Eres tú, o no quedaría ningún administrador que pueda entrar siempre"),
))]
async fn delete_user(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    if id == u.user_id {
        return Err(ApiError::Conflict("no puedes borrarte a ti mismo".into()));
    }
    user_exists(&s, &id).await?;
    let mut tx = db::begin_write(&s.pool).await?;
    // Las tareas guardan quién las lanzó sin borrado en cascada: quedan sin usuario.
    sqlx::query!("UPDATE tasks SET user_id = NULL WHERE user_id = ?", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM users WHERE id = ?", id)
        .execute(&mut *tx)
        .await?;
    keep_an_admin(&mut tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
struct SetPassword {
    password: String,
}

#[utoipa::path(put, path = "/api/users/{id}/password", params(("id" = String, Path, description = "ID del usuario")),
    request_body = SetPassword, responses(
    (status = 204, description = "Cambiada; se cierran las sesiones del usuario salvo la tuya"),
    (status = 400, description = "Contraseña no válida"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Otro usuario sin User.Modify, o la propia con un token que caduca"),
    (status = 404, description = "No existe"),
))]
async fn set_password(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    jar: CookieJar,
    Json(req): Json<SetPassword>,
) -> Result<StatusCode, ApiError> {
    if id != u.user_id {
        u.require(Priv::UserModify, None)?;
    } else {
        u.require_lasting()?;
    }
    check_password(&req.password)?;
    user_exists(&s, &id).await?;
    let h = hash(req.password).await?;
    sqlx::query!("UPDATE users SET password_hash = ? WHERE id = ?", h, id)
        .execute(&s.pool)
        .await?;
    // Al cambiar la propia sigue abierta esta sesión; con un token de API no hay ninguna que dejar.
    let keep = jar
        .get(SESSION_COOKIE)
        .filter(|_| id == u.user_id && u.expires_at.is_some())
        .map(|c| sha256_hex(c.value()))
        .unwrap_or_default();
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND token_hash != ?")
        .bind(&id)
        .bind(keep)
        .execute(&s.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Lo que puede hacer de verdad un usuario: lo suyo y lo de sus grupos.
#[derive(Serialize, ToSchema)]
struct UserPermissions {
    /// Para todo el nodo (valen también para cada VM).
    privileges: Vec<Priv>,
    /// De más en VMs concretas, por id de VM.
    vm_privileges: BTreeMap<String, Vec<Priv>>,
}

#[utoipa::path(get, path = "/api/users/{id}/permissions", params(("id" = String, Path, description = "ID del usuario")), responses(
    (status = 200, body = UserPermissions),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Otro usuario sin User.Modify"),
    (status = 404, description = "No existe"),
))]
async fn user_permissions(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<UserPermissions>, ApiError> {
    if id != u.user_id {
        u.require(Priv::UserModify, None)?;
    }
    user_exists(&s, &id).await?;
    let (privileges, vm_privileges) = effective(&load_grants(&s.pool, &id).await?);
    Ok(Json(UserPermissions {
        privileges,
        vm_privileges,
    }))
}

#[derive(Deserialize, ToSchema)]
pub(super) struct AddGrant {
    /// Rol predefinido o propio.
    role: String,
    /// UUID o nombre de la VM; sin ella, para todo el nodo.
    #[serde(default)]
    vm: Option<String>,
}

/// Rol y VM pedidos, comprobados; el `id` se pone al guardarlo.
pub(super) async fn resolve_grant(s: &AppState, req: &AddGrant) -> Result<GrantView, ApiError> {
    let vm_id = match &req.vm {
        Some(key) => Some(resolve(s, key).await?.to_string()),
        None => None,
    };
    let vm_name = match &vm_id {
        Some(v) => {
            sqlx::query_scalar!("SELECT name FROM instances WHERE id = ?", v)
                .fetch_optional(&s.pool)
                .await?
        }
        None => None,
    };
    let role = match Role::by_name(&req.role) {
        Some(r) => to_db(&r),
        None => custom_role(s, &req.role)
            .await?
            .ok_or_else(|| validation("role", "no existe ese rol"))?,
    };
    Ok(GrantView {
        id: 0,
        role,
        vm_id,
        vm_name,
    })
}

#[utoipa::path(post, path = "/api/users/{id}/grants", params(("id" = String, Path, description = "ID del usuario")),
    request_body = AddGrant, responses(
    (status = 201, body = GrantView),
    (status = 400, description = "No existe el rol"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe el usuario o la VM"),
    (status = 409, description = "Ya lo tiene"),
))]
async fn add_grant(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<AddGrant>,
) -> Result<(StatusCode, Json<GrantView>), ApiError> {
    u.require(Priv::UserModify, None)?;
    user_exists(&s, &id).await?;
    let mut g = resolve_grant(&s, &req).await?;
    let project = DEFAULT_PROJECT_ID.to_string();
    let r = sqlx::query!(
        "INSERT INTO acl (project_id, user_id, vm_id, role) VALUES (?, ?, ?, ?)",
        project,
        id,
        g.vm_id,
        g.role
    )
    .execute(&s.pool)
    .await;
    g.id = unique_or(r, || "ya tiene ese rol ahí".into())?.last_insert_rowid();
    Ok((StatusCode::CREATED, Json(g)))
}

#[utoipa::path(delete, path = "/api/users/{id}/grants/{grant}", params(
    ("id" = String, Path, description = "ID del usuario"),
    ("grant" = i64, Path, description = "ID del permiso"),
), responses(
    (status = 204, description = "Quitado"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Es tu propio rol de administrador, o no quedaría ningún administrador que pueda entrar siempre"),
))]
async fn delete_grant(
    State(s): State<AppState>,
    u: AuthUser,
    Path((id, grant)): Path<(String, i64)>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    let row = sqlx::query!(
        "SELECT role, vm_id FROM acl WHERE id = ? AND user_id = ?",
        grant,
        id
    )
    .fetch_optional(&s.pool)
    .await?
    .ok_or_else(|| ApiError::NotFound("permiso no encontrado".into()))?;
    // Quien gestiona usuarios es administrador de todo el nodo: si no se lo quita a sí mismo,
    // siempre queda al menos uno.
    if id == u.user_id && row.vm_id.is_none() && row.role == to_db(&Role::Administrator) {
        return Err(ApiError::Conflict(
            "no puedes quitarte tu propio rol de administrador".into(),
        ));
    }
    let mut tx = db::begin_write(&s.pool).await?;
    sqlx::query!("DELETE FROM acl WHERE id = ?", grant)
        .execute(&mut *tx)
        .await?;
    keep_an_admin(&mut tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{Value, json};

    use crate::testutil::{TEST_KEY, TestApp};

    fn vm(name: &str) -> Value {
        json!({"name": name, "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]})
    }

    /// Desactivado o caducado no entra, ni con sus tokens; y siempre queda un administrador que pueda entrar.
    #[tokio::test]
    async fn disabled_and_expired_users_are_out() {
        let app = TestApp::new().await;
        let (uid, t) = app.user_with_token("ana").await;
        let url = format!("/api/users/{uid}");
        let me = async || app.call_as(&t, "GET", "/api/auth/me", None).await.0;
        let set = async |body| app.call("PUT", &url, Some(body)).await.0;
        let login = async || {
            let body = json!({"username": "ana", "password": "contraseña"});
            app.call("POST", "/api/auth/login", Some(body)).await.0
        };
        assert_eq!(
            (me().await, login().await),
            (StatusCode::OK, StatusCode::NO_CONTENT)
        );
        assert_eq!(
            set(json!({"email": "no es"})).await,
            StatusCode::BAD_REQUEST
        );
        let past = crate::auth::now() - 1;
        for body in [json!({"enabled": false}), json!({"expires_at": past})] {
            assert_eq!(set(body).await, StatusCode::NO_CONTENT);
            assert_eq!(me().await, StatusCode::UNAUTHORIZED);
            assert_eq!(login().await, StatusCode::UNAUTHORIZED);
        }
        let later =
            json!({"expires_at": past + 3600, "email": "ana@ejemplo.com", "full_name": "Ana"});
        assert_eq!(set(later).await, StatusCode::NO_CONTENT);
        assert_eq!(
            (me().await, login().await),
            (StatusCode::OK, StatusCode::NO_CONTENT)
        );
        let (_, v) = app.call("GET", "/api/users", None).await;
        let find = |name: &str| {
            v.as_array()
                .unwrap()
                .iter()
                .find(|u| u["username"] == name)
                .unwrap()
                .clone()
        };
        assert_eq!(
            (&find("ana")["email"], &find("ana")["enabled"]),
            (&json!("ana@ejemplo.com"), &json!(true))
        );

        // Un administrador que caduca no puede quitar de en medio al único que no.
        grant(&app, &uid, "Administrator", None).await;
        let boss = find("admin");
        let (id, role) = (boss["id"].as_str().unwrap(), &boss["grants"][0]["id"]);
        let boss_url = format!("/api/users/{id}");
        for (method, uri, body) in [
            ("PUT", boss_url.clone(), Some(json!({"enabled": false}))),
            ("DELETE", boss_url.clone(), None),
            ("DELETE", format!("{boss_url}/grants/{role}"), None),
        ] {
            let (st, v) = app.call_as(&t, method, &uri, body).await;
            assert_eq!(st, StatusCode::CONFLICT, "{method} {uri}: {v}");
        }
        // Ni nadie a sí mismo; si Ana deja de caducar, sí puede.
        let (st, _) = app
            .call("PUT", &boss_url, Some(json!({"enabled": false})))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(set(json!({})).await, StatusCode::NO_CONTENT);
        let (st, v) = app.call_as(&t, "DELETE", &boss_url, None).await;
        assert_eq!(st, StatusCode::NO_CONTENT, "{v}");
    }

    /// Los tokens caducan, cada uno ve y cambia los suyos, y uno que caduca no sirve para seguir entrando después.
    #[tokio::test]
    async fn tokens_expire_and_belong_to_their_user() {
        let app = TestApp::new().await;
        let (uid, ana) = app.user_with_token("ana").await;
        let t = crate::auth::now();
        let new =
            json!({"name": "ci", "user_id": uid, "comment": " copias ", "expires_at": t + 3600});
        let (st, v) = app.call("POST", "/api/tokens", Some(new.clone())).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let url = format!("/api/tokens/{}", v["id"].as_str().unwrap());
        let ci = v["token"].as_str().unwrap();
        let me = async || app.call_as(ci, "GET", "/api/auth/me", None).await;
        assert_eq!(me().await.1["username"], "ana");
        // Con él no se consigue una credencial que dure más.
        for (method, uri, body) in [
            ("POST", "/api/tokens".to_owned(), json!({"name": "x"})),
            ("PUT", url.clone(), json!({})),
            (
                "PUT",
                format!("/api/users/{uid}/password"),
                json!({"password": "otra-clave"}),
            ),
        ] {
            let (st, _) = app.call_as(ci, method, &uri, Some(body)).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{method} {uri}");
        }
        let (_, mine) = app.call_as(&ana, "GET", "/api/tokens", None).await;
        assert_eq!(mine.as_array().unwrap().len(), 2);
        assert_eq!(mine[1]["comment"], "copias");
        let (st, _) = app.call_as(&ana, "GET", "/api/tokens?all=true", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (_, all) = app.call("GET", "/api/tokens?all=true", None).await;
        assert_eq!(all.as_array().unwrap().len(), 3);

        let (st, _) = app
            .call_as(&ana, "PUT", &url, Some(json!({"expires_at": t - 1})))
            .await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert_eq!(me().await.0, StatusCode::UNAUTHORIZED);

        // Los de otro, ni verlos ni tocarlos; el administrador sí.
        let (luis_id, luis) = app.user_with_token("luis").await;
        for (method, body) in [("PUT", Some(json!({}))), ("DELETE", None)] {
            let (st, _) = app.call_as(&luis, method, &url, body).await;
            assert_eq!(st, StatusCode::NOT_FOUND, "{method}");
        }
        let (st, _) = app.call_as(&luis, "POST", "/api/tokens", Some(new)).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _) = app.call("DELETE", &url, None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, _) = app.call("PUT", &url, Some(json!({}))).await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Permisos reales: los propios los ve cualquiera; los de otro, el administrador.
        let perms = format!("/api/users/{luis_id}/permissions");
        let (st, _) = app.call_as(&ana, "GET", &perms, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        grant(&app, &luis_id, "Auditor", None).await;
        let (_, a) = app.call("GET", &perms, None).await;
        let (_, b) = app.call_as(&luis, "GET", &perms, None).await;
        assert_eq!(a, b);
        assert_eq!(
            a["privileges"],
            json!(["Sys.Audit", "VM.Audit", "Datastore.Audit"])
        );
    }

    async fn grant(app: &TestApp, user: &str, role: &str, vm: Option<&str>) -> Value {
        let (st, v) = app
            .call(
                "POST",
                &format!("/api/users/{user}/grants"),
                Some(json!({"role": role, "vm": vm})),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        v
    }

    /// VMUser sobre una VM: la ve, la enciende y apaga y abre su consola; no la configura ni
    /// la borra, y las demás VMs no existen para él.
    #[tokio::test]
    async fn vm_user_only_reaches_its_vm() {
        let app = TestApp::new().await;
        for n in ["web", "db"] {
            app.call("POST", "/api/instances", Some(vm(n))).await;
        }
        let (uid, t) = app.user_with_token("ana").await;
        let (st, list) = app.call_as(&t, "GET", "/api/instances", None).await;
        assert_eq!(
            (st, list.as_array().map(Vec::len)),
            (StatusCode::OK, Some(0))
        );

        grant(&app, &uid, "VMUser", Some("web")).await;
        let (_, list) = app.call_as(&t, "GET", "/api/instances", None).await;
        assert_eq!(list[0]["name"], "web");
        assert_eq!(list.as_array().unwrap().len(), 1);

        let (st, _) = app
            .call_as(
                &t,
                "POST",
                "/api/instances/web/stop",
                Some(json!({"force": true})),
            )
            .await;
        assert_eq!(st, StatusCode::OK);
        let (st, v) = app
            .call_as(
                &t,
                "PATCH",
                "/api/instances/web",
                Some(json!({"notes": "x"})),
            )
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
        assert!(v["error"].as_str().unwrap().contains("VM.Config"));
        let (st, _) = app.call_as(&t, "DELETE", "/api/instances/web", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        for (m, uri) in [
            ("GET", "/api/instances/db"),
            ("POST", "/api/instances/db/stop"),
        ] {
            let (st, _) = app.call_as(&t, m, uri, None).await;
            assert_eq!(st, StatusCode::NOT_FOUND, "{m} {uri}");
        }
        for (m, uri) in [
            ("GET", "/api/node"),
            ("GET", "/api/users"),
            ("GET", "/api/images"),
            ("GET", "/api/backup-jobs"),
        ] {
            let (st, _) = app.call_as(&t, m, uri, None).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{m} {uri}");
        }
        let (st, _) = app
            .call_as(&t, "POST", "/api/instances", Some(vm("otra")))
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (_, me) = app.call_as(&t, "GET", "/api/auth/me", None).await;
        assert_eq!(me["privileges"], json!([]));
        let web = list[0]["id"].as_str().unwrap();
        assert_eq!(
            me["vm_privileges"][web],
            json!(["VM.Audit", "VM.Console", "VM.PowerMgmt", "VM.Backup"])
        );
    }

    /// Asignado para todo el nodo, el rol vale para todas las VMs y las nuevas.
    #[tokio::test]
    async fn global_vm_admin_creates_and_configures_any_vm() {
        let app = TestApp::new().await;
        let (uid, t) = app.user_with_token("luis").await;
        grant(&app, &uid, "VMAdmin", None).await;
        let (st, _) = app
            .call_as(&t, "POST", "/api/instances", Some(vm("web")))
            .await;
        assert_eq!(st, StatusCode::CREATED);
        let (st, _) = app
            .call_as(
                &t,
                "PATCH",
                "/api/instances/web",
                Some(json!({"notes": "x"})),
            )
            .await;
        assert_eq!(st, StatusCode::OK);
        // Los USB son del nodo: los quita, pero no los da.
        let usb = async |list: Value| {
            let body = Some(json!({ "usb": list }));
            app.call_as(&t, "PATCH", "/api/instances/web", body).await.0
        };
        assert_eq!(usb(json!(["1-2"])).await, StatusCode::FORBIDDEN);
        let body = Some(json!({"usb": ["1-2", "1-9"]}));
        let (st, v) = app.call("PATCH", "/api/instances/web", body).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(usb(json!(["1-9"])).await, StatusCode::OK);
        assert_eq!(usb(json!(["1-9", "1-2"])).await, StatusCode::FORBIDDEN);
        let (st, _) = app.call_as(&t, "GET", "/api/nodes/local/usb", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _) = app.call_as(&t, "GET", "/api/images", None).await;
        assert_eq!(st, StatusCode::OK);
        let (st, _) = app.call_as(&t, "GET", "/api/users", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn users_are_managed_without_locking_out_the_admin() {
        let app = TestApp::new().await;
        let (_, me) = app.call("GET", "/api/auth/me", None).await;
        let admin = me["id"].as_str().unwrap().to_owned();
        assert_eq!(me["privileges"].as_array().unwrap().len(), 12);

        let (st, _) = app
            .call(
                "POST",
                "/api/users",
                Some(json!({"username": "ana", "password": "corta"})),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, _) = app
            .call(
                "POST",
                "/api/users",
                Some(json!({"username": "a b", "password": "contraseña"})),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (uid, t) = app.user_with_token("ana").await;
        let (st, _) = app
            .call(
                "POST",
                "/api/users",
                Some(json!({"username": "ana", "password": "contraseña"})),
            )
            .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let g = grant(&app, &uid, "Auditor", None).await;
        let (st, _) = app
            .call(
                "POST",
                &format!("/api/users/{uid}/grants"),
                Some(json!({"role": "Auditor"})),
            )
            .await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (st, _) = app.call_as(&t, "GET", "/api/node", None).await;
        assert_eq!(st, StatusCode::OK);
        let (_, users) = app.call("GET", "/api/users", None).await;
        assert_eq!(users[1]["grants"][0]["role"], "Auditor");

        // Su propia contraseña sí; la de otro, no.
        let pw = json!({"password": "otra-contraseña"});
        let (st, _) = app
            .call_as(
                &t,
                "PUT",
                &format!("/api/users/{uid}/password"),
                Some(pw.clone()),
            )
            .await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, _) = app
            .call_as(&t, "PUT", &format!("/api/users/{admin}/password"), Some(pw))
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // El admin no puede borrarse ni quitarse su rol.
        let (st, _) = app
            .call("DELETE", &format!("/api/users/{admin}"), None)
            .await;
        assert_eq!(st, StatusCode::CONFLICT);
        let own = users[0]["grants"][0]["id"].as_i64().unwrap();
        let (st, _) = app
            .call("DELETE", &format!("/api/users/{admin}/grants/{own}"), None)
            .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let (st, _) = app
            .call(
                "DELETE",
                &format!("/api/users/{uid}/grants/{}", g["id"]),
                None,
            )
            .await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, _) = app.call_as(&t, "GET", "/api/node", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _) = app.call("DELETE", &format!("/api/users/{uid}"), None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, _) = app.call_as(&t, "GET", "/api/auth/me", None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }

    /// Un rol propio da justo sus privilegios, se cambia al vuelo y no se borra mientras se use.
    #[tokio::test]
    async fn custom_roles() {
        let app = TestApp::new().await;
        for n in ["web", "db"] {
            app.call("POST", "/api/instances", Some(vm(n))).await;
        }
        let (uid, t) = app.user_with_token("ana").await;
        let role = |name: &str, p: Value| Some(json!({"role": name, "privileges": p}));
        for (body, want) in [
            (role("a b", json!(["VM.Audit"])), StatusCode::BAD_REQUEST),
            (role("Vacio", json!([])), StatusCode::BAD_REQUEST),
            (
                role("Jefe", json!(["VM.Audit", "User.Modify"])),
                StatusCode::BAD_REQUEST,
            ),
            (role("vmuser", json!(["VM.Audit"])), StatusCode::CONFLICT),
            (
                role("Soporte", json!(["VM.Console", "VM.Audit", "VM.Audit"])),
                StatusCode::CREATED,
            ),
            (role("soporte", json!(["VM.Audit"])), StatusCode::CONFLICT),
        ] {
            let (st, v) = app.call("POST", "/api/roles", body.clone()).await;
            assert_eq!(st, want, "{body:?} {v}");
        }
        let (_, roles) = app.call("GET", "/api/roles", None).await;
        assert_eq!(
            roles[5],
            json!({"role": "Soporte", "builtin": false, "privileges": ["VM.Audit", "VM.Console"]})
        );

        let (st, _) = app
            .call(
                "POST",
                &format!("/api/users/{uid}/grants"),
                Some(json!({"role": "Nada"})),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let g = grant(&app, &uid, "soporte", Some("web")).await;
        assert_eq!(g["role"], "Soporte");
        let (_, list) = app.call_as(&t, "GET", "/api/instances", None).await;
        assert_eq!(list.as_array().unwrap().len(), 1);
        let patch = Some(json!({"notes": "x"}));
        let (st, _) = app
            .call_as(&t, "PATCH", "/api/instances/web", patch.clone())
            .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Sin User.Modify no se tocan los roles.
        let more = Some(json!({"privileges": ["VM.Audit", "VM.Config"]}));
        for (m, uri, body) in [
            ("POST", "/api/roles", role("Otro", json!(["VM.Audit"]))),
            ("PUT", "/api/roles/Soporte", more.clone()),
            ("DELETE", "/api/roles/Soporte", None),
        ] {
            let (st, _) = app.call_as(&t, m, uri, body).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{m} {uri}");
        }

        let (st, _) = app.call("PUT", "/api/roles/Soporte", more.clone()).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, _) = app.call_as(&t, "PATCH", "/api/instances/web", patch).await;
        assert_eq!(st, StatusCode::OK);
        let (st, _) = app
            .call(
                "PUT",
                "/api/roles/Soporte",
                Some(json!({"privileges": ["User.Modify"]})),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        for (m, uri, want) in [
            ("PUT", "/api/roles/Auditor", StatusCode::CONFLICT),
            ("PUT", "/api/roles/Nada", StatusCode::NOT_FOUND),
            ("DELETE", "/api/roles/Auditor", StatusCode::CONFLICT),
            ("DELETE", "/api/roles/Nada", StatusCode::NOT_FOUND),
            ("DELETE", "/api/roles/Soporte", StatusCode::CONFLICT),
        ] {
            let body = (m == "PUT").then(|| more.clone().unwrap());
            let (st, _) = app.call(m, uri, body).await;
            assert_eq!(st, want, "{m} {uri}");
        }

        app.call(
            "DELETE",
            &format!("/api/users/{uid}/grants/{}", g["id"]),
            None,
        )
        .await;
        let (st, _) = app.call("DELETE", "/api/roles/Soporte", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
    }

    /// Un permiso con un rol que no existe no da nada ni impide entrar.
    #[tokio::test]
    async fn unknown_role_gives_nothing() {
        let app = TestApp::new().await;
        let (uid, t) = app.user_with_token("ana").await;
        grant(&app, &uid, "Auditor", None).await;
        sqlx::query("UPDATE acl SET role = 'Fantasma' WHERE user_id = ?")
            .bind(&uid)
            .execute(&app.pool)
            .await
            .unwrap();
        let (st, me) = app.call_as(&t, "GET", "/api/auth/me", None).await;
        assert_eq!((st, &me["privileges"]), (StatusCode::OK, &json!([])));
    }

    /// Al borrar la VM se borran los permisos sobre ella.
    #[tokio::test]
    async fn grants_go_away_with_their_vm() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(vm("web"))).await;
        let (uid, _) = app.user_with_token("ana").await;
        grant(&app, &uid, "VMAdmin", Some("web")).await;
        app.call(
            "POST",
            "/api/instances/web/stop",
            Some(json!({"force": true})),
        )
        .await;
        let (st, _) = app.call("DELETE", "/api/instances/web", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (_, users) = app.call("GET", "/api/users", None).await;
        assert_eq!(users[1]["grants"], json!([]));
    }
}
