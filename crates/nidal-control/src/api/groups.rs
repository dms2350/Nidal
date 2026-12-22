//! Grupos de usuarios: cada miembro suma a sus roles los del grupo. Gestionarlos pide `User.Modify`.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::DEFAULT_PROJECT_ID;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::instances::to_db;
use super::users::{
    AddGrant, GrantView, check_name, resolve_grant, unique_or, user_exists, validation,
};
use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::{Priv, Role};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_groups, create_group))
        .routes(routes!(delete_group))
        .routes(routes!(add_member, remove_member))
        .routes(routes!(add_group_grant))
        .routes(routes!(delete_group_grant))
}

#[derive(Serialize, ToSchema)]
pub struct GroupView {
    pub id: i64,
    pub name: String,
    /// IDs de los usuarios que pertenecen al grupo.
    pub members: Vec<String>,
    pub grants: Vec<GrantView>,
}

/// Grupo, id del permiso, rol, id y nombre de la VM.
type GrantRow = (i64, i64, String, Option<String>, Option<String>);

async fn group_exists(s: &AppState, id: i64) -> Result<(), ApiError> {
    sqlx::query_scalar::<_, i64>("SELECT id FROM user_groups WHERE id = ?")
        .bind(id)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(|| ApiError::NotFound("grupo no encontrado".into()))?;
    Ok(())
}

#[utoipa::path(get, path = "/api/groups", responses(
    (status = 200, body = Vec<GroupView>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
))]
async fn list_groups(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<GroupView>>, ApiError> {
    u.require(Priv::UserModify, None)?;
    let groups: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, name FROM user_groups ORDER BY name")
            .fetch_all(&s.pool)
            .await?;
    let members: Vec<(i64, String)> = sqlx::query_as(
        "SELECT m.group_id, m.user_id FROM group_members m JOIN users u ON u.id = m.user_id ORDER BY u.username",
    )
    .fetch_all(&s.pool)
    .await?;
    let grants: Vec<GrantRow> = sqlx::query_as(
        "SELECT a.group_id, a.id, a.role, a.vm_id, i.name
         FROM group_acl a LEFT JOIN instances i ON i.id = a.vm_id ORDER BY a.vm_id IS NOT NULL, i.name, a.id",
    )
    .fetch_all(&s.pool)
    .await?;
    let out = groups.into_iter().map(|(id, name)| GroupView {
        id,
        name,
        members: members
            .iter()
            .filter(|m| m.0 == id)
            .map(|m| m.1.clone())
            .collect(),
        grants: grants
            .iter()
            .filter(|g| g.0 == id)
            .map(|(_, id, role, vm_id, vm_name)| GrantView {
                id: *id,
                role: role.clone(),
                vm_id: vm_id.clone(),
                vm_name: vm_name.clone(),
            })
            .collect(),
    });
    Ok(Json(out.collect()))
}

#[derive(Deserialize, ToSchema)]
struct CreateGroup {
    name: String,
}

#[utoipa::path(post, path = "/api/groups", request_body = CreateGroup, responses(
    (status = 201, body = GroupView),
    (status = 400, description = "Nombre no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 409, description = "Ya existe"),
))]
async fn create_group(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CreateGroup>,
) -> Result<(StatusCode, Json<GroupView>), ApiError> {
    u.require(Priv::UserModify, None)?;
    let name = req.name.trim().to_owned();
    check_name("name", &name)?;
    let r = sqlx::query("INSERT INTO user_groups (project_id, name) VALUES (?, ?)")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .bind(&name)
        .execute(&s.pool)
        .await;
    let r = unique_or(r, || format!("ya existe el grupo {name}"))?;
    Ok((
        StatusCode::CREATED,
        Json(GroupView {
            id: r.last_insert_rowid(),
            name,
            members: vec![],
            grants: vec![],
        }),
    ))
}

#[utoipa::path(delete, path = "/api/groups/{id}", params(("id" = i64, Path, description = "ID del grupo")), responses(
    (status = 204, description = "Borrado; sus miembros pierden los roles que les daba"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe"),
))]
async fn delete_group(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    let done = sqlx::query("DELETE FROM user_groups WHERE id = ?")
        .bind(id)
        .execute(&s.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::NotFound("grupo no encontrado".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(put, path = "/api/groups/{id}/members/{user}", params(
    ("id" = i64, Path, description = "ID del grupo"),
    ("user" = String, Path, description = "ID del usuario"),
), responses(
    (status = 204, description = "Pertenece al grupo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe el grupo o el usuario"),
))]
async fn add_member(
    State(s): State<AppState>,
    u: AuthUser,
    Path((id, user)): Path<(i64, String)>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    group_exists(&s, id).await?;
    user_exists(&s, &user).await?;
    sqlx::query("INSERT OR IGNORE INTO group_members (group_id, user_id) VALUES (?, ?)")
        .bind(id)
        .bind(&user)
        .execute(&s.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/groups/{id}/members/{user}", params(
    ("id" = i64, Path, description = "ID del grupo"),
    ("user" = String, Path, description = "ID del usuario"),
), responses(
    (status = 204, description = "Ya no pertenece al grupo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No pertenecía al grupo"),
))]
async fn remove_member(
    State(s): State<AppState>,
    u: AuthUser,
    Path((id, user)): Path<(i64, String)>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    let done = sqlx::query("DELETE FROM group_members WHERE group_id = ? AND user_id = ?")
        .bind(id)
        .bind(&user)
        .execute(&s.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::NotFound("no pertenece al grupo".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/groups/{id}/grants", params(("id" = i64, Path, description = "ID del grupo")),
    request_body = AddGrant, responses(
    (status = 201, body = GrantView),
    (status = 400, description = "No existe el rol o es Administrator"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe el grupo o la VM"),
    (status = 409, description = "Ya lo tiene"),
))]
async fn add_group_grant(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<i64>,
    Json(req): Json<AddGrant>,
) -> Result<(StatusCode, Json<GrantView>), ApiError> {
    u.require(Priv::UserModify, None)?;
    group_exists(&s, id).await?;
    let mut g = resolve_grant(&s, &req).await?;
    // Un administrador lo es siempre por sí mismo: `delete_grant` cuenta con ello para que nunca
    // falte uno.
    if g.role == to_db(&Role::Administrator) {
        return Err(validation(
            "role",
            "Administrator se asigna a cada usuario, no a un grupo",
        ));
    }
    let r = sqlx::query(
        "INSERT INTO group_acl (project_id, group_id, vm_id, role) VALUES (?, ?, ?, ?)",
    )
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(id)
    .bind(&g.vm_id)
    .bind(&g.role)
    .execute(&s.pool)
    .await;
    g.id = unique_or(r, || "ya tiene ese rol ahí".into())?.last_insert_rowid();
    Ok((StatusCode::CREATED, Json(g)))
}

#[utoipa::path(delete, path = "/api/groups/{id}/grants/{grant}", params(
    ("id" = i64, Path, description = "ID del grupo"),
    ("grant" = i64, Path, description = "ID del permiso"),
), responses(
    (status = 204, description = "Quitado"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta User.Modify"),
    (status = 404, description = "No existe"),
))]
async fn delete_group_grant(
    State(s): State<AppState>,
    u: AuthUser,
    Path((id, grant)): Path<(i64, i64)>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::UserModify, None)?;
    let done = sqlx::query("DELETE FROM group_acl WHERE id = ? AND group_id = ?")
        .bind(grant)
        .bind(id)
        .execute(&s.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::NotFound("permiso no encontrado".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{Value, json};

    use crate::testutil::{TEST_KEY, TestApp};

    async fn visible(app: &TestApp, token: &str) -> usize {
        let (_, l) = app.call_as(token, "GET", "/api/instances", None).await;
        l.as_array().unwrap().len()
    }

    /// Los miembros suman los roles del grupo a los suyos, y los pierden al salir o al borrarlo.
    #[tokio::test]
    async fn members_get_the_roles_of_their_groups() {
        let app = TestApp::new().await;
        for n in ["web", "db"] {
            let vm = json!({"name": n, "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
            app.call("POST", "/api/instances", Some(vm)).await;
        }
        let (ana, ta) = app.user_with_token("ana").await;
        let (_, tl) = app.user_with_token("luis").await;

        for (name, want) in [
            ("a b", StatusCode::BAD_REQUEST),
            ("Soporte", StatusCode::CREATED),
            ("soporte", StatusCode::CONFLICT),
        ] {
            let (st, v) = app
                .call("POST", "/api/groups", Some(json!({"name": name})))
                .await;
            assert_eq!(st, want, "{name} {v}");
        }
        let (_, list) = app.call("GET", "/api/groups", None).await;
        let g = format!("/api/groups/{}", list[0]["id"]);
        let grants = format!("{g}/grants");
        let member = format!("{g}/members/{ana}");

        app.call(
            "POST",
            "/api/roles",
            Some(json!({"role": "Ver", "privileges": ["VM.Audit"]})),
        )
        .await;
        for (body, want) in [
            (json!({"role": "Administrator"}), StatusCode::BAD_REQUEST),
            (
                json!({"role": "Administrator", "vm": "web"}),
                StatusCode::BAD_REQUEST,
            ),
            (json!({"role": "Nada"}), StatusCode::BAD_REQUEST),
            (
                json!({"role": "VMUser", "vm": "nada"}),
                StatusCode::NOT_FOUND,
            ),
            (json!({"role": "ver", "vm": "web"}), StatusCode::CREATED),
            (json!({"role": "Ver", "vm": "web"}), StatusCode::CONFLICT),
        ] {
            let (st, v) = app.call("POST", &grants, Some(body.clone())).await;
            assert_eq!(st, want, "{body} {v}");
        }

        assert_eq!(visible(&app, &ta).await, 0);
        for _ in 0..2 {
            let (st, _) = app.call("PUT", &member, None).await;
            assert_eq!(st, StatusCode::NO_CONTENT);
        }
        assert_eq!(visible(&app, &ta).await, 1);
        assert_eq!(visible(&app, &tl).await, 0);
        let (_, list) = app.call("GET", "/api/groups", None).await;
        assert_eq!(list[0]["members"], json!([ana]));
        assert_eq!(list[0]["grants"][0]["vm_name"], "web");

        // Un miembro no gestiona grupos, y el rol no se borra mientras lo tenga el grupo.
        for (m, uri, body) in [
            ("GET", "/api/groups", None),
            ("POST", "/api/groups", Some(json!({"name": "otro"}))),
            ("POST", &*grants, Some(json!({"role": "VMAdmin"}))),
            ("PUT", &*member, None),
            ("DELETE", &*g, None),
        ] {
            let (st, _) = app.call_as(&ta, m, uri, body).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{m} {uri}");
        }
        let (st, _) = app.call("DELETE", "/api/roles/Ver", None).await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Se suman a los roles propios.
        let own = json!({"role": "VMUser", "vm": "db"});
        app.call("POST", &format!("/api/users/{ana}/grants"), Some(own))
            .await;
        assert_eq!(visible(&app, &ta).await, 2);

        let (st, _) = app.call("DELETE", &member, None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert_eq!(visible(&app, &ta).await, 1);
        app.call("PUT", &member, None).await;
        let grant = format!("{grants}/{}", list[0]["grants"][0]["id"]);
        let (st, _) = app.call("DELETE", &grant, None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert_eq!(visible(&app, &ta).await, 1);
        app.call("POST", &grants, Some(json!({"role": "Ver"})))
            .await;
        assert_eq!(visible(&app, &ta).await, 2);

        let (st, _) = app.call("DELETE", &g, None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert_eq!(visible(&app, &ta).await, 1);
        let (st, _) = app.call("DELETE", "/api/roles/Ver", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (_, list) = app.call("GET", "/api/groups", None).await;
        assert_eq!(list, Value::Array(vec![]));
        for (m, uri) in [
            ("PUT", &*member),
            ("DELETE", &*member),
            ("DELETE", &*grant),
            ("DELETE", &*g),
        ] {
            let (st, _) = app.call(m, uri, None).await;
            assert_eq!(st, StatusCode::NOT_FOUND, "{m} {uri}");
        }
    }

    /// Un usuario que pertenece a un grupo se puede borrar.
    #[tokio::test]
    async fn deleting_a_user_leaves_its_groups() {
        let app = TestApp::new().await;
        let (ana, _) = app.user_with_token("ana").await;
        let (_, g) = app
            .call("POST", "/api/groups", Some(json!({"name": "Soporte"})))
            .await;
        let member = format!("/api/groups/{}/members/{ana}", g["id"]);
        app.call("PUT", &member, None).await;
        let (st, _) = app.call("DELETE", &format!("/api/users/{ana}"), None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (_, list) = app.call("GET", "/api/groups", None).await;
        assert_eq!(list[0]["members"], json!([]));
    }
}
