//! Almacenes de copias de seguridad: `local` (la carpeta de cada nodo, siempre presente),
//! recursos NFS que cada nodo monta (plan en docs/fase5-plan.md) y buckets S3 (docs/fase42-plan.md).

use std::collections::HashSet;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{FieldError, S3Store, S3Target, is_export, is_hostname, is_server, validate_s3};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;

pub const LOCAL: &str = "local";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_stores, create_store))
        .routes(routes!(delete_store))
        .routes(routes!(change_keys))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct BackupStore {
    /// `local` o el nombre dado al crearlo.
    pub name: String,
    /// Servidor NFS (nombre o IP); `null` en los demás.
    pub server: Option<String>,
    /// Ruta exportada, p. ej. `/srv/nidal`; `null` en los demás.
    pub export: Option<String>,
    /// Bucket S3, sin la clave secreta; `null` en los demás. Solo guarda copias.
    pub s3: Option<S3Target>,
}

/// Un recurso NFS (`server` y `export`) o un bucket S3 (`s3`).
#[derive(Deserialize, ToSchema)]
pub struct CreateBackupStore {
    pub name: String,
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub export: String,
    pub s3: Option<S3Store>,
}

#[derive(Deserialize, ToSchema)]
pub struct S3Keys {
    pub access_key: String,
    pub secret_key: String,
}

#[derive(sqlx::FromRow)]
struct StoreRow {
    name: String,
    server: String,
    export: String,
    /// JSON de `S3Store`.
    s3: Option<String>,
}

fn parse_s3(json: &str) -> Result<S3Store, ApiError> {
    serde_json::from_str(json).map_err(|e| ApiError::Internal(format!("almacén S3: {e}")))
}

async fn rows(s: &AppState) -> Result<Vec<StoreRow>, sqlx::Error> {
    sqlx::query_as("SELECT name, server, export, s3 FROM backup_stores ORDER BY name")
        .fetch_all(&s.pool)
        .await
}

/// `Some` si el almacén `name` es un S3.
pub(crate) async fn s3_store(s: &AppState, name: &str) -> Result<Option<S3Store>, ApiError> {
    let json: Option<String> =
        sqlx::query_scalar("SELECT s3 FROM backup_stores WHERE name = ? AND s3 IS NOT NULL")
            .bind(name)
            .fetch_optional(&s.pool)
            .await?;
    json.as_deref().map(parse_s3).transpose()
}

/// Da el almacén al nodo local, que comprueba que puede escribir en él; si no, 400.
async fn try_s3(s: &AppState, name: &str, s3: &S3Store) -> Result<(), ApiError> {
    super::backups::node_by_id(s, LOCAL)?
        .set_s3_store(name, s3)
        .await
        .map_err(|e| {
            ApiError::Validation(vec![FieldError {
                field: "endpoint",
                message: format!("no se puede escribir en el almacén: {e:#}"),
            }])
        })
}

fn validate(req: &CreateBackupStore) -> Result<(), ApiError> {
    let mut errs = Vec::new();
    if !is_hostname(&req.name) || req.name == LOCAL {
        errs.push(FieldError {
            field: "name",
            message: "minúsculas, cifras y guiones, empezando por letra; `local` está reservado"
                .into(),
        });
    }
    if let Some(s3) = &req.s3 {
        errs.extend(validate_s3(s3));
    } else if !is_server(&req.server) {
        errs.push(FieldError {
            field: "server",
            message: "nombre DNS o dirección IP".into(),
        });
    }
    if req.s3.is_none() && !is_export(&req.export) {
        errs.push(FieldError {
            field: "export",
            message: "ruta absoluta sin espacios, comas, dos puntos ni `..`".into(),
        });
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Validation(errs))
    }
}

pub async fn fetch_stores(s: &AppState) -> Result<Vec<BackupStore>, ApiError> {
    let mut stores = vec![BackupStore {
        name: LOCAL.into(),
        server: None,
        export: None,
        s3: None,
    }];
    for r in rows(s).await? {
        let s3 = r.s3.as_deref().map(parse_s3).transpose()?;
        let nfs = s3.is_none();
        stores.push(BackupStore {
            name: r.name,
            server: nfs.then_some(r.server),
            export: nfs.then_some(r.export),
            s3: s3.map(|s| s.target),
        });
    }
    Ok(stores)
}

#[utoipa::path(get, path = "/api/backup-stores", responses(
    (status = 200, body = Vec<BackupStore>, description = "`local` primero"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Audit"),
))]
async fn list_stores(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<BackupStore>>, ApiError> {
    u.require(Priv::DatastoreAudit, None)?;
    Ok(Json(fetch_stores(&s).await?))
}

#[utoipa::path(post, path = "/api/backup-stores", request_body = CreateBackupStore, responses(
    (status = 201, body = BackupStore),
    (status = 400, description = "Datos no válidos, o no se puede escribir en el bucket"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Allocate"),
    (status = 409, description = "Ya existe uno con ese nombre"),
))]
async fn create_store(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CreateBackupStore>,
) -> Result<(StatusCode, Json<BackupStore>), ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    validate(&req)?;
    let taken = || ApiError::Conflict(format!("ya existe el almacén {}", req.name));
    let mut json = None;
    if let Some(s3) = &req.s3 {
        // Antes de dárselo al nodo, que lo cambiaría por el que ya hay.
        if super::backups::check_store(&s, &req.name).await.is_ok() {
            return Err(taken());
        }
        try_s3(&s, &req.name, s3).await?;
        json = Some(serde_json::to_string(s3).map_err(|e| ApiError::Internal(e.to_string()))?);
    }
    let nfs = |v: &str| {
        if json.is_some() {
            String::new()
        } else {
            v.to_owned()
        }
    };
    let (server, export) = (nfs(&req.server), nfs(&req.export));
    sqlx::query(
        "INSERT INTO backup_stores (name, server, export, s3, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&req.name)
    .bind(server)
    .bind(export)
    .bind(&json)
    .bind(now())
    .execute(&s.pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => taken(),
        _ => e.into(),
    })?;
    let nfs = req.s3.is_none();
    Ok((
        StatusCode::CREATED,
        Json(BackupStore {
            name: req.name,
            server: nfs.then_some(req.server),
            export: nfs.then_some(req.export),
            s3: req.s3.map(|s| s.target),
        }),
    ))
}

#[utoipa::path(put, path = "/api/backup-stores/{name}/keys", params(("name" = String, Path, description = "Almacén S3")), request_body = S3Keys, responses(
    (status = 204, description = "Cambiadas"),
    (status = 400, description = "Claves no válidas, o con ellas no se puede escribir en el bucket: siguen las de antes"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Allocate"),
    (status = 404, description = "No hay un almacén S3 con ese nombre"),
))]
async fn change_keys(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
    Json(keys): Json<S3Keys>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    let mut s3 = s3_store(&s, &name)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("almacén S3 {name} no encontrado")))?;
    s3.target.access_key = keys.access_key;
    s3.secret_key = keys.secret_key;
    let errs = validate_s3(&s3);
    if !errs.is_empty() {
        return Err(ApiError::Validation(errs));
    }
    try_s3(&s, &name, &s3).await?;
    let json = serde_json::to_string(&s3).map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query("UPDATE backup_stores SET s3 = ? WHERE name = ?")
        .bind(json)
        .bind(&name)
        .execute(&s.pool)
        .await?;
    // Los demás nodos las reciben en la próxima vuelta del reconciliador.
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/backup-stores/{name}", params(("name" = String, Path, description = "Almacén")), responses(
    (status = 204, description = "Borrado (lo que haya en el recurso NFS o en el bucket no se toca)"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Allocate"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Es `local`, aún tiene copias registradas o discos de VMs"),
))]
async fn delete_store(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    if name == LOCAL {
        return Err(ApiError::Conflict("el almacén local no se borra".into()));
    }
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM backups WHERE store = ?")
        .bind(&name)
        .fetch_one(&s.pool)
        .await?;
    if used > 0 {
        return Err(ApiError::Conflict(format!(
            "el almacén {name} tiene {used} copias: bórralas antes"
        )));
    }
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM backup_jobs WHERE store = ?")
        .bind(&name)
        .fetch_one(&s.pool)
        .await?;
    if jobs > 0 {
        return Err(ApiError::Conflict(format!(
            "{jobs} tareas programadas guardan sus copias en {name}: cámbialas antes"
        )));
    }
    let vms: i64 = sqlx::query_scalar("SELECT count(*) FROM instances WHERE store = ?")
        .bind(&name)
        .fetch_one(&s.pool)
        .await?;
    if vms > 0 {
        return Err(ApiError::Conflict(format!(
            "{vms} VMs tienen sus discos en {name}: bórralas antes"
        )));
    }
    let gone = sqlx::query("DELETE FROM backup_stores WHERE name = ?")
        .bind(&name)
        .execute(&s.pool)
        .await?
        .rows_affected();
    if gone == 0 {
        return Err(ApiError::NotFound(format!("almacén {name} no encontrado")));
    }
    // Después de borrar la fila, para que el reconciliador no lo vuelva a montar.
    for (node_id, node) in s.all_nodes() {
        if let Err(e) = node.unmount_backup_store(&name).await {
            tracing::error!(node = %node_id, "desmontar el almacén {name}: {e:#}");
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Monta en cada nodo los almacenes NFS y le da los S3 (el agente no hace nada si ya los tiene). Un
/// fallo se registra y no corta: las copias a ese almacén fallarán con «no está montado». Devuelve
/// los que fallaron: (nodo, almacén).
pub async fn mount_all(s: &AppState) -> Result<HashSet<(String, String)>, ApiError> {
    let mut failed = HashSet::new();
    for store in rows(s).await? {
        let s3 = store.s3.as_deref().map(parse_s3).transpose()?;
        for (node_id, node) in s.all_nodes() {
            let r = match &s3 {
                Some(s3) => node.set_s3_store(&store.name, s3).await,
                None => {
                    node.mount_backup_store(&store.name, &store.server, &store.export)
                        .await
                }
            };
            if let Err(e) = r {
                tracing::error!(node = %node_id, "montar el almacén {}: {e:#}", store.name);
                failed.insert((node_id, store.name.clone()));
            }
        }
    }
    Ok(failed)
}

/// Monta en los nodos `nodes` los NFS donde tienen discos sus VMs. Devuelve los que fallaron, como
/// `mount_all`.
pub async fn mount_for_vms(
    s: &AppState,
    nodes: &HashSet<String>,
) -> Result<HashSet<(String, String)>, ApiError> {
    let mut failed = HashSet::new();
    let used: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT DISTINCT i.node_id, b.name, b.server, b.export
         FROM instances i JOIN backup_stores b ON b.name = i.store WHERE b.s3 IS NULL",
    )
    .fetch_all(&s.pool)
    .await?;
    for (node_id, name, server, export) in used {
        if !nodes.contains(&node_id) {
            continue;
        }
        let node = super::backups::node_by_id(s, &node_id)?;
        if let Err(e) = node.mount_backup_store(&name, &server, &export).await {
            tracing::error!(node = %node_id, "montar el almacén {name}: {e:#}");
            failed.insert((node_id, name));
        }
    }
    Ok(failed)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use crate::testutil::TestApp;

    #[tokio::test]
    async fn s3_stores_keep_their_secret_and_hold_no_disks() {
        let app = TestApp::new().await;
        let calls = |what: &str| app.node.calls().iter().filter(|c| *c == what).count();
        let given = "set_s3_store nube copias";
        let nube = |secret: &str| {
            json!({"name": "nube", "s3": {"endpoint": "https://s3.example.com", "region": "eu",
                "bucket": "copias", "prefix": "casa", "access_key": "AK", "secret_key": secret}})
        };
        let post = |body| app.call("POST", "/api/backup-stores", Some(body));

        // Con claves que no valen no se crea; con un campo mal, ni se prueba.
        let (st, v) = post(nube("mala")).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert_eq!(v["fields"][0]["field"], "endpoint", "{v}");
        let (st, v) = post(nube("")).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert_eq!(v["fields"][0]["field"], "secret_key", "{v}");
        assert_eq!(calls(given), 1);

        let (st, v) = post(nube("secreta1")).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        assert!(!v.to_string().contains("secreta1"), "{v}");
        let (st, _) = post(nube("secreta1")).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(calls(given), 2, "el que ya existe no se cambia");
        let (_, v) = app.call("GET", "/api/backup-stores", None).await;
        assert!(!v.to_string().contains("secreta1"), "{v}");
        assert_eq!(v[1]["s3"]["bucket"], "copias");
        assert_eq!(v[1]["server"], serde_json::Value::Null);

        super::mount_all(&app.state).await.unwrap();
        assert_eq!(calls(given), 3, "se reparte a los nodos");

        // Otras claves: las que no valen no sustituyen a las de antes.
        let keys = |secret: &str| Some(json!({"access_key": "AK2", "secret_key": secret}));
        let url = "/api/backup-stores/nube/keys";
        let (st, _) = app.call("PUT", url, keys("mala")).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let saved = async || super::s3_store(&app.state, "nube").await.unwrap().unwrap();
        assert_eq!(saved().await.secret_key, "secreta1");
        let (st, _) = app.call("PUT", url, keys("secreta2")).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let s3 = saved().await;
        assert_eq!(
            (s3.target.access_key.as_str(), s3.secret_key.as_str()),
            ("AK2", "secreta2")
        );
        let (st, _) = app
            .call("PUT", "/api/backup-stores/otro/keys", keys("x"))
            .await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // Vale para copias, no para discos.
        let e = crate::api::instances::check_disk_store(&app.state, "local", "nube").await;
        assert!(
            matches!(e, Err(crate::error::ApiError::Conflict(_))),
            "{e:?}"
        );
        crate::api::backups::check_store(&app.state, "nube")
            .await
            .unwrap();

        let (st, _) = app.call("DELETE", "/api/backup-stores/nube", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert_eq!(calls("unmount_backup_store nube"), 1);
    }

    #[tokio::test]
    async fn stores_are_listed_created_and_deleted() {
        let app = TestApp::new().await;
        let (st, v) = app.call("GET", "/api/backup-stores", None).await;
        assert_eq!(
            (st, v),
            (
                StatusCode::OK,
                json!([{"name": "local", "server": null, "export": null, "s3": null}])
            )
        );

        let nas = json!({"name": "nas", "server": "192.168.1.5", "export": "/srv/nidal"});
        let (st, _) = app
            .call("POST", "/api/backup-stores", Some(nas.clone()))
            .await;
        assert_eq!(st, StatusCode::CREATED);
        let (st, _) = app.call("POST", "/api/backup-stores", Some(nas)).await;
        assert_eq!(st, StatusCode::CONFLICT);
        let bad = json!({"name": "local", "server": "nas", "export": "x"});
        let (st, v) = app.call("POST", "/api/backup-stores", Some(bad)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");

        let (_, v) = app.call("GET", "/api/backup-stores", None).await;
        assert_eq!(v[1]["export"], "/srv/nidal");
        super::mount_all(&app.state).await.unwrap();
        let mount = "mount_backup_store nas 192.168.1.5:/srv/nidal".to_owned();
        assert!(app.node.calls().contains(&mount));

        sqlx::query(
            "INSERT INTO backups (id, project_id, instance_name, created_at, size_bytes, file, vcpus, memory_mb, disk_gb, store)
             VALUES ('b1', (SELECT id FROM projects LIMIT 1), 'web', 0, 0, 'b1.qcow2', 1, 512, 10, 'nas')",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        let (st, _) = app.call("DELETE", "/api/backup-stores/nas", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        sqlx::query("DELETE FROM backups")
            .execute(&app.pool)
            .await
            .unwrap();
        let (st, _) = app.call("DELETE", "/api/backup-stores/nas", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert!(
            app.node
                .calls()
                .contains(&"unmount_backup_store nas".to_owned())
        );
        let (st, _) = app.call("DELETE", "/api/backup-stores/nas", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _) = app.call("DELETE", "/api/backup-stores/local", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
    }
}
