//! Almacenes de copias de seguridad: `local` (la carpeta de cada nodo, siempre presente) y
//! recursos NFS que cada nodo monta (plan en docs/fase5-plan.md).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{FieldError, is_export, is_hostname, is_server};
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
}

#[derive(Serialize, Deserialize, ToSchema, sqlx::FromRow)]
pub struct BackupStore {
    /// `local` o el nombre dado al crearlo.
    pub name: String,
    /// Servidor NFS (nombre o IP); `null` en `local`.
    pub server: Option<String>,
    /// Ruta exportada, p. ej. `/srv/nidal`; `null` en `local`.
    pub export: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct CreateBackupStore {
    pub name: String,
    pub server: String,
    pub export: String,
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
    if !is_server(&req.server) {
        errs.push(FieldError {
            field: "server",
            message: "nombre DNS o dirección IP".into(),
        });
    }
    if !is_export(&req.export) {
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
    }];
    stores.extend(
        sqlx::query_as::<_, BackupStore>(
            "SELECT name, server, export FROM backup_stores ORDER BY name",
        )
        .fetch_all(&s.pool)
        .await?,
    );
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
    (status = 400, description = "Datos no válidos"),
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
    sqlx::query("INSERT INTO backup_stores (name, server, export, created_at) VALUES (?, ?, ?, ?)")
        .bind(&req.name)
        .bind(&req.server)
        .bind(&req.export)
        .bind(now())
        .execute(&s.pool)
        .await
        .map_err(|e| match &e {
            sqlx::Error::Database(d) if d.is_unique_violation() => {
                ApiError::Conflict(format!("ya existe el almacén {}", req.name))
            }
            _ => e.into(),
        })?;
    Ok((
        StatusCode::CREATED,
        Json(BackupStore {
            name: req.name,
            server: Some(req.server),
            export: Some(req.export),
        }),
    ))
}

#[utoipa::path(delete, path = "/api/backup-stores/{name}", params(("name" = String, Path, description = "Almacén")), responses(
    (status = 204, description = "Borrado (las copias del recurso NFS no se tocan)"),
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

/// Monta en cada nodo los almacenes NFS (el agente no hace nada si ya lo están). Un fallo se
/// registra y no corta: las copias a ese almacén fallarán con «no está montado».
pub async fn mount_all(s: &AppState) -> Result<(), ApiError> {
    for store in fetch_stores(s).await?.into_iter().skip(1) {
        let (Some(server), Some(export)) = (store.server, store.export) else {
            continue;
        };
        for (node_id, node) in s.all_nodes() {
            if let Err(e) = node.mount_backup_store(&store.name, &server, &export).await {
                tracing::error!(node = %node_id, "montar el almacén {}: {e:#}", store.name);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::json;

    use crate::testutil::TestApp;

    #[tokio::test]
    async fn stores_are_listed_created_and_deleted() {
        let app = TestApp::new().await;
        let (st, v) = app.call("GET", "/api/backup-stores", None).await;
        assert_eq!(
            (st, v),
            (
                StatusCode::OK,
                json!([{"name": "local", "server": null, "export": null}])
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
        crate::reconcile::reconcile(&app.state, false)
            .await
            .unwrap();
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
