//! Carpetas compartidas: las de cada nodo, y cuáles usa una VM (docs/fase59-plan.md).

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{
    FieldError, FolderUse, ObservedState, VmFolder, is_folder_name, is_folder_path,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::instances::{fetch_instance, node_id_of};
use super::node::find_node;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;
use crate::{AppState, db};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_folders, create_folder))
        .routes(routes!(delete_folder))
}

#[derive(Serialize, ToSchema)]
struct SharedFolder {
    name: String,
    path: String,
    comment: String,
    /// VMs que la usan.
    vms: Vec<String>,
}

#[derive(Deserialize, ToSchema)]
struct NewSharedFolder {
    /// Minúsculas, cifras, `-` y `_`, hasta 32. Dentro de la VM, `mount -t virtiofs <name> <carpeta>`.
    name: String,
    /// Ruta absoluta de una carpeta que ya existe en el nodo.
    path: String,
    #[serde(default)]
    comment: String,
}

fn invalid(field: &'static str, message: String) -> ApiError {
    ApiError::Validation(vec![FieldError { field, message }])
}

/// Carpetas de un nodo que se pueden dar a sus VMs.
#[utoipa::path(get, path = "/api/nodes/{id}/folders", params(("id" = String, Path, description = "Id del nodo")), responses(
    (status = 200, body = Vec<SharedFolder>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
    (status = 404, description = "No existe el nodo"),
))]
async fn list_folders(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Vec<SharedFolder>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    find_node(&s, &id)?;
    let rows: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT f.name, f.path, f.comment, i.name
         FROM shared_folders f
         LEFT JOIN instance_folders x ON x.folder_id = f.id
         LEFT JOIN instances i ON i.id = x.instance_id
         WHERE f.node_id = ? ORDER BY f.name, i.name",
    )
    .bind(&id)
    .fetch_all(&s.pool)
    .await?;
    let mut out: Vec<SharedFolder> = vec![];
    for (name, path, comment, vm) in rows {
        if out.last().is_none_or(|f| f.name != name) {
            out.push(SharedFolder {
                name,
                path,
                comment,
                vms: vec![],
            });
        }
        if let Some(f) = out.last_mut() {
            f.vms.extend(vm);
        }
    }
    Ok(Json(out))
}

/// Ofrece una carpeta del nodo a sus VMs. No la crea ni cambia lo que tiene.
#[utoipa::path(post, path = "/api/nodes/{id}/folders", params(("id" = String, Path, description = "Id del nodo")), request_body = NewSharedFolder, responses(
    (status = 201, description = "Añadida"),
    (status = 400, description = "Nombre, ruta o comentario no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe el nodo"),
    (status = 409, description = "Ya hay una con ese nombre, o el nodo no puede compartirla: no existe o es del sistema"),
))]
async fn create_folder(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<NewSharedFolder>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let node = find_node(&s, &id)?;
    if !is_folder_name(&req.name) {
        let help =
            "hasta 32 minúsculas, cifras, guiones y guiones bajos; empieza por letra o cifra";
        return Err(invalid("name", help.into()));
    }
    if !is_folder_path(&req.path) {
        let help = "una ruta absoluta, como /srv/fotos, sin comillas ni «..» ni barra final";
        return Err(invalid("path", help.into()));
    }
    if req.comment.chars().count() > 200 {
        return Err(invalid("comment", "200 caracteres como mucho".into()));
    }
    let ok = node.check_folder(&req.path).await;
    ok.map_err(|e| ApiError::Conflict(format!("{e:#}")))?;
    let new = sqlx::query(
        "INSERT INTO shared_folders (node_id, name, path, comment) VALUES (?, ?, ?, ?)
         ON CONFLICT (node_id, name) DO NOTHING",
    )
    .bind(&id)
    .bind(&req.name)
    .bind(&req.path)
    .bind(&req.comment)
    .execute(&s.pool)
    .await?;
    if new.rows_affected() == 0 {
        return Err(ApiError::Conflict(format!(
            "el nodo ya tiene una carpeta compartida {}",
            req.name
        )));
    }
    Ok(StatusCode::CREATED)
}

/// Deja de ofrecerla. Lo que tiene dentro no se toca.
#[utoipa::path(delete, path = "/api/nodes/{id}/folders/{name}", params(
    ("id" = String, Path, description = "Id del nodo"),
    ("name" = String, Path, description = "Nombre de la carpeta compartida"),
), responses(
    (status = 204, description = "Quitada"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "La usa alguna VM"),
))]
async fn delete_folder(
    State(s): State<AppState>,
    u: AuthUser,
    Path((id, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let mut tx = db::begin_write(&s.pool).await?;
    let used: Option<String> = sqlx::query_scalar(
        "SELECT i.name FROM shared_folders f
         JOIN instance_folders x ON x.folder_id = f.id JOIN instances i ON i.id = x.instance_id
         WHERE f.node_id = ? AND f.name = ? ORDER BY i.name LIMIT 1",
    )
    .bind(&id)
    .bind(&name)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(vm) = used {
        return Err(ApiError::Conflict(format!(
            "la VM {vm} usa la carpeta {name}: quítasela antes"
        )));
    }
    let gone = sqlx::query("DELETE FROM shared_folders WHERE node_id = ? AND name = ?")
        .bind(&id)
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::NotFound(format!(
            "el nodo no tiene la carpeta compartida {name}"
        )));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Las de cada VM, por su id.
pub(super) async fn in_use(
    s: &AppState,
    only: Option<&str>,
) -> Result<HashMap<String, Vec<FolderUse>>, ApiError> {
    let rows: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT x.instance_id, f.name, x.read_only
         FROM instance_folders x JOIN shared_folders f ON f.id = x.folder_id
         WHERE (?1 IS NULL OR x.instance_id = ?1) ORDER BY f.name",
    )
    .bind(only)
    .fetch_all(&s.pool)
    .await?;
    let mut out: HashMap<String, Vec<FolderUse>> = HashMap::new();
    for (vm, name, read_only) in rows {
        let folder = FolderUse { name, read_only };
        out.entry(vm).or_default().push(folder);
    }
    Ok(out)
}

/// Las de una VM, con su ruta en el nodo.
pub(super) async fn of_vm(s: &AppState, id: &str) -> Result<Vec<VmFolder>, ApiError> {
    let rows: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT f.name, f.path, x.read_only
         FROM instance_folders x JOIN shared_folders f ON f.id = x.folder_id
         WHERE x.instance_id = ? ORDER BY f.name",
    )
    .bind(id)
    .fetch_all(&s.pool)
    .await?;
    let folder = |(name, path, read_only)| VmFolder {
        name,
        path,
        read_only,
    };
    Ok(rows.into_iter().map(folder).collect())
}

/// Cambia las de una VM apagada. Dar acceso nuevo a ficheros del nodo exige poder cambiar el nodo.
pub(super) async fn set(
    s: &AppState,
    u: &AuthUser,
    id: Uuid,
    folders: &[FolderUse],
) -> Result<(), ApiError> {
    let vm = fetch_instance(s, id).await?;
    let mut want = folders.to_vec();
    want.sort_by(|a, b| a.name.cmp(&b.name));
    if vm.folders == want {
        return Ok(());
    }
    let gives = |f: &FolderUse| {
        let now = vm.folders.iter().find(|o| o.name == f.name);
        now.is_none_or(|o| o.read_only && !f.read_only)
    };
    if want.iter().any(gives) {
        u.require(Priv::SysModify, None)?;
    }
    if vm.ha && !want.is_empty() {
        return Err(ApiError::Conflict(
            "una VM con alta disponibilidad no puede usar las carpetas de un nodo".into(),
        ));
    }
    // Hibernada tampoco vale: su memoria tiene las carpetas de antes.
    if s.node_of(id).await?.observe(id).await? != ObservedState::Stopped {
        let what = "para cambiar sus carpetas compartidas";
        return Err(super::instances::turn_off_first(s, id, what).await);
    }
    let (sid, node) = (id.to_string(), node_id_of(s, id).await?);
    let mut tx = db::begin_write(&s.pool).await?;
    sqlx::query("DELETE FROM instance_folders WHERE instance_id = ?")
        .bind(&sid)
        .execute(&mut *tx)
        .await?;
    for f in &want {
        let added = sqlx::query(
            "INSERT INTO instance_folders (instance_id, folder_id, read_only)
             SELECT ?, id, ? FROM shared_folders WHERE node_id = ? AND name = ?",
        )
        .bind(&sid)
        .bind(f.read_only)
        .bind(&node)
        .bind(&f.name)
        .execute(&mut *tx)
        .await?;
        if added.rows_affected() == 0 {
            let message = format!("el nodo no tiene la carpeta compartida {:?}", f.name);
            return Err(invalid("folders", message));
        }
    }
    Ok(tx.commit().await?)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use serde_json::{Value, json};

    use super::*;
    use crate::testutil::{TEST_KEY, TestApp};

    /// Las da quien puede cambiar el nodo, con la VM apagada, y atan la VM a él.
    #[tokio::test]
    async fn folders_of_the_node_in_a_vm() {
        let app = TestApp::new().await;
        let url = "/api/nodes/local/folders";
        let create = async |name: &str, path: &str| {
            let body = Some(json!({"name": name, "path": path}));
            app.call("POST", url, body).await.0
        };
        for (name, path) in [
            ("", "/srv/a"),
            ("Fotos", "/srv/a"),
            ("-a", "/srv/a"),
            ("a", "srv"),
            ("a", "/"),
            ("a", "/srv/"),
            ("a", "/srv/../etc"),
            ("a", "/srv/\"x"),
            ("a", "/srv/$x"),
        ] {
            assert_eq!(
                create(name, path).await,
                StatusCode::BAD_REQUEST,
                "{name} {path}"
            );
        }
        app.node.fail_plug.store(true, Ordering::SeqCst);
        assert_eq!(
            create("fotos", "/etc").await,
            StatusCode::CONFLICT,
            "el nodo se niega"
        );
        app.node.fail_plug.store(false, Ordering::SeqCst);
        assert_eq!(create("fotos", "/srv/mis fotos").await, StatusCode::CREATED);
        assert_eq!(create("fotos", "/srv/otra").await, StatusCode::CONFLICT);
        assert_eq!(create("web", "/srv/web").await, StatusCode::CREATED);

        let body = json!({"name": "vm", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        app.call("POST", "/api/instances", Some(body)).await;
        let patch = async |folders: Value| {
            let body = Some(json!({ "folders": folders }));
            app.call("PATCH", "/api/instances/vm", body).await
        };
        let act = async |what: &str, body: Option<Value>| {
            app.call("POST", &format!("/api/instances/vm/{what}"), body)
                .await
        };
        let both =
            json!([{"name": "fotos", "read_only": true}, {"name": "web", "read_only": false}]);
        assert_eq!(
            patch(both.clone()).await.0,
            StatusCode::CONFLICT,
            "encendida"
        );
        act("stop", Some(json!({"force": true}))).await;
        for bad in [
            json!([{"name": "nada"}]),
            json!([{"name": "web"}, {"name": "web"}]),
        ] {
            assert_eq!(patch(bad.clone()).await.0, StatusCode::BAD_REQUEST, "{bad}");
        }
        let (st, v) = patch(both.clone()).await;
        assert_eq!((st, &v["folders"]), (StatusCode::OK, &both), "{v}");
        let (_, v) = app.call("GET", url, None).await;
        assert_eq!(v[0]["vms"], json!(["vm"]), "{v}");
        let (st, _) = app.call("DELETE", &format!("{url}/web"), None).await;
        assert_eq!(st, StatusCode::CONFLICT, "la usa la VM");

        act("start", None).await;
        let calls = app.node.calls();
        for start in ["fotos /srv/mis fotos true", "web /srv/web false"] {
            assert!(
                calls.contains(&format!("start con carpeta {start}")),
                "{calls:?}"
            );
        }
        let (st, v) = act("hibernate", None).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        // La RAM es fija con carpetas: el cambio espera al próximo arranque.
        let body = Some(json!({"memory_mb": 1024}));
        let (st, v) = app.call("PATCH", "/api/instances/vm", body).await;
        assert_eq!((st, &v["booted_memory_mb"]), (StatusCode::OK, &json!(512)));

        act("stop", Some(json!({"force": true}))).await;
        assert_eq!(patch(json!([])).await.0, StatusCode::OK);
        for (name, want) in [
            ("web", StatusCode::NO_CONTENT),
            ("web", StatusCode::NOT_FOUND),
        ] {
            let (st, _) = app.call("DELETE", &format!("{url}/{name}"), None).await;
            assert_eq!(st, want);
        }
        let (st, _) = app.call("GET", "/api/nodes/nadie/folders", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, v) = app.call("GET", "/api/nodes/local/pci", None).await;
        assert_eq!((st, &v[0]["iommu_group"]), (StatusCode::OK, &json!(14)));
    }
}
