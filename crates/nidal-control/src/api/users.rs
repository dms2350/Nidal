//! Usuarios y sus permisos (roles para todo el nodo o para una VM). Gestionarlos pide `User.Modify`,
//! que solo da el rol Administrator asignado para todo el nodo.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{DEFAULT_PROJECT_ID, FieldError};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::instances::{from_db, resolve, to_db};
use crate::AppState;
use crate::auth::{AuthUser, hash_password, now};
use crate::error::ApiError;
use crate::perm::{Priv, Role};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_users, create_user))
        .routes(routes!(delete_user))
        .routes(routes!(set_password))
        .routes(routes!(add_grant))
        .routes(routes!(delete_grant))
        .routes(routes!(list_roles))
}

/// Rol asignado a un usuario.
#[derive(Serialize, ToSchema)]
pub struct GrantView {
    pub id: i64,
    pub role: Role,
    /// VM a la que se limita; sin ella vale para todo el nodo.
    pub vm_id: Option<String>,
    pub vm_name: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct UserView {
    pub id: String,
    pub username: String,
    pub created_at: i64,
    pub grants: Vec<GrantView>,
}

#[derive(Serialize, ToSchema)]
pub struct RoleView {
    pub role: Role,
    pub privileges: Vec<Priv>,
}

fn validation(field: &'static str, message: &str) -> ApiError {
    ApiError::Validation(vec![FieldError {
        field,
        message: message.into(),
    }])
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

async fn user_exists(s: &AppState, id: &str) -> Result<(), ApiError> {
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
async fn list_roles(_u: AuthUser) -> Json<Vec<RoleView>> {
    Json(
        Role::ALL
            .iter()
            .map(|r| RoleView {
                role: *r,
                privileges: r.privs().to_vec(),
            })
            .collect(),
    )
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
    let users = sqlx::query!("SELECT id, username, created_at FROM users ORDER BY username")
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
                role: from_db(&g.role)?,
                vm_id: g.vm_id.clone(),
                vm_name: g.vm_name.clone(),
            });
        }
        out.push(UserView {
            id: r.id,
            username: r.username,
            created_at: r.created_at,
            grants: mine,
        });
    }
    Ok(Json(out))
}

#[derive(Deserialize, ToSchema)]
struct CreateUser {
    username: String,
    password: String,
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
    let valid = (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if !valid {
        return Err(validation(
            "username",
            "de 1 a 32 caracteres: letras, números, punto, guion y guion bajo",
        ));
    }
    check_password(&req.password)?;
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
    sqlx::query!(
        "INSERT INTO users (id, username, password_hash, created_at) VALUES (?, ?, ?, ?)",
        id,
        name,
        h,
        created
    )
    .execute(&s.pool)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(UserView {
            id,
            username: name,
            created_at: created,
            grants: vec![],
        }),
    ))
}

#[utoipa::path(delete, path = "/api/users/{id}", params(("id" = String, Path, description = "ID del usuario")), responses(
    (status = 204, description = "Borrado, con sus sesiones, tokens y permisos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "No puedes borrarte a ti mismo"),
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
    let mut tx = s.pool.begin().await?;
    // Las tareas guardan quién las lanzó sin borrado en cascada: quedan sin usuario.
    sqlx::query!("UPDATE tasks SET user_id = NULL WHERE user_id = ?", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM users WHERE id = ?", id)
        .execute(&mut *tx)
        .await?;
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
    (status = 403, description = "Otro usuario sin User.Modify"),
    (status = 404, description = "No existe"),
))]
async fn set_password(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<SetPassword>,
) -> Result<StatusCode, ApiError> {
    if id != u.user_id {
        u.require(Priv::UserModify, None)?;
    }
    check_password(&req.password)?;
    user_exists(&s, &id).await?;
    let h = hash(req.password).await?;
    sqlx::query!("UPDATE users SET password_hash = ? WHERE id = ?", h, id)
        .execute(&s.pool)
        .await?;
    if id != u.user_id {
        sqlx::query!("DELETE FROM sessions WHERE user_id = ?", id)
            .execute(&s.pool)
            .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
struct AddGrant {
    role: Role,
    /// UUID o nombre de la VM; sin ella, para todo el nodo.
    #[serde(default)]
    vm: Option<String>,
}

#[utoipa::path(post, path = "/api/users/{id}/grants", params(("id" = String, Path, description = "ID del usuario")),
    request_body = AddGrant, responses(
    (status = 201, body = GrantView),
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
    let vm = match &req.vm {
        Some(key) => Some(resolve(&s, key).await?.to_string()),
        None => None,
    };
    let vm_name = match &vm {
        Some(v) => {
            sqlx::query_scalar!("SELECT name FROM instances WHERE id = ?", v)
                .fetch_optional(&s.pool)
                .await?
        }
        None => None,
    };
    let (project, role) = (DEFAULT_PROJECT_ID.to_string(), to_db(&req.role));
    let r = sqlx::query!(
        "INSERT INTO acl (project_id, user_id, vm_id, role) VALUES (?, ?, ?, ?)",
        project,
        id,
        vm,
        role
    )
    .execute(&s.pool)
    .await;
    let r = match r {
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            return Err(ApiError::Conflict("ya tiene ese rol ahí".into()));
        }
        r => r?,
    };
    Ok((
        StatusCode::CREATED,
        Json(GrantView {
            id: r.last_insert_rowid(),
            role: req.role,
            vm_id: vm,
            vm_name,
        }),
    ))
}

#[utoipa::path(delete, path = "/api/users/{id}/grants/{grant}", params(
    ("id" = String, Path, description = "ID del usuario"),
    ("grant" = i64, Path, description = "ID del permiso"),
), responses(
    (status = 204, description = "Quitado"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "No puedes quitarte tu propio rol de administrador"),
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
    sqlx::query!("DELETE FROM acl WHERE id = ?", grant)
        .execute(&s.pool)
        .await?;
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
