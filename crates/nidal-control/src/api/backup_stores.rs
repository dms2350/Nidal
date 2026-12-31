//! Almacenes de copias de seguridad: `local` (la carpeta de cada nodo, siempre presente),
//! recursos NFS que cada nodo monta (plan en docs/fase5-plan.md) y buckets S3 (docs/fase42-plan.md).

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use futures_util::future::join_all;
use nidal_common::{FieldError, S3Store, S3Target, is_export, is_hostname, is_server, validate_s3};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::ha::BEAT_TIMEOUT;
use crate::perm::Priv;

pub const LOCAL: &str = "local";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_stores, create_store))
        .routes(routes!(store_status))
        .routes(routes!(update_store, delete_store))
        .routes(routes!(change_keys))
        .routes(routes!(create_disk_store))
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
    /// Desactivado, no se monta en ningún nodo.
    pub enabled: bool,
    /// Id del nodo que tiene el disco, si es la carpeta de un disco: solo guarda copias de sus VMs.
    pub node: Option<String>,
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

/// Solo cambia lo que venga. El nombre, el bucket y su carpeta no se cambian.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateBackupStore {
    pub enabled: Option<bool>,
    /// De un NFS, y con él desactivado.
    pub server: Option<String>,
    /// De un NFS, y con él desactivado.
    pub export: Option<String>,
    /// De un S3, como los siguientes.
    pub endpoint: Option<String>,
    pub region: Option<String>,
    pub access_key: Option<String>,
    pub secret_key: Option<String>,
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
    enabled: bool,
    /// Nodo que tiene el disco, y el UUID de su sistema de ficheros; `None` en los demás.
    node_id: Option<String>,
    disk: Option<String>,
}

impl StoreRow {
    fn disk(&self) -> Result<Option<Uuid>, ApiError> {
        let uuid = self.disk.as_deref().map(Uuid::parse_str).transpose();
        uuid.map_err(|e| ApiError::Internal(format!("disco del almacén {}: {e}", self.name)))
    }

    /// ¿Lo usa ese nodo? Uno en un disco es solo del suyo.
    fn is_on(&self, node: &str) -> bool {
        self.node_id.as_deref().is_none_or(|n| n == node)
    }
}

fn parse_s3(json: &str) -> Result<S3Store, ApiError> {
    serde_json::from_str(json).map_err(|e| ApiError::Internal(format!("almacén S3: {e}")))
}

async fn rows(s: &AppState) -> Result<Vec<StoreRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT name, server, export, s3, enabled, node_id, disk FROM backup_stores ORDER BY name",
    )
    .fetch_all(&s.pool)
    .await
}

async fn row(s: &AppState, name: &str) -> Result<Option<StoreRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT name, server, export, s3, enabled, node_id, disk FROM backup_stores WHERE name = ?",
    )
    .bind(name)
    .fetch_optional(&s.pool)
    .await
}

/// 409 si el almacén está desactivado. `local` y los pools no se desactivan.
pub(crate) async fn check_enabled(s: &AppState, name: &str) -> Result<(), ApiError> {
    match row(s, name).await? {
        Some(r) if !r.enabled => Err(ApiError::Conflict(format!(
            "el almacén {name} está desactivado: actívalo antes"
        ))),
        _ => Ok(()),
    }
}

/// Nodo que tiene el almacén en un disco suyo; `None` si es de otro tipo.
pub(crate) async fn disk_node(s: &AppState, name: &str) -> Result<Option<String>, sqlx::Error> {
    Ok(row(s, name).await?.and_then(|r| r.node_id))
}

/// Lo quita de todos los nodos. Devuelve los que fallaron: (nodo, motivo).
async fn unmount_everywhere(s: &AppState, name: &str) -> Vec<(String, String)> {
    let all = s.all_nodes().into_iter().map(|(id, node)| async move {
        if s.down.since(&id).is_some() {
            return Some((id, "el nodo no responde".to_owned()));
        }
        let e = node.unmount_backup_store(name).await.err()?;
        tracing::error!(node = %id, "desmontar el almacén {name}: {e:#}");
        Some((id, format!("{e:#}")))
    });
    join_all(all).await.into_iter().flatten().collect()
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

fn name_error(name: &str) -> Option<FieldError> {
    (!is_hostname(name) || name == LOCAL).then(|| FieldError {
        field: "name",
        message: "minúsculas, cifras y guiones, empezando por letra; `local` está reservado".into(),
    })
}

fn taken(name: &str) -> ApiError {
    ApiError::Conflict(format!("ya existe el almacén {name}"))
}

fn insert_error(name: &str, e: sqlx::Error) -> ApiError {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => taken(name),
        _ => e.into(),
    }
}

fn validate(req: &CreateBackupStore) -> Result<(), ApiError> {
    let mut errs = Vec::from_iter(name_error(&req.name));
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
        enabled: true,
        node: None,
    }];
    for r in rows(s).await? {
        let s3 = r.s3.as_deref().map(parse_s3).transpose()?;
        let nfs = s3.is_none() && r.disk.is_none();
        stores.push(BackupStore {
            name: r.name,
            server: nfs.then_some(r.server),
            export: nfs.then_some(r.export),
            s3: s3.map(|s| s.target),
            enabled: r.enabled,
            node: r.node_id,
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

#[derive(Clone, Copy, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum StoreKind {
    /// La carpeta de datos de un nodo: imágenes, copias y discos de VMs.
    Local,
    /// Copias y discos de VMs, desde todos los nodos.
    Nfs,
    /// Solo copias, desde todos los nodos.
    S3,
    /// Pool de volúmenes finos de un nodo: solo discos de VMs.
    Lvm,
    /// Carpeta en un disco de un nodo: solo copias de sus VMs.
    Disk,
}

/// Un almacén, con lo que guarda y cómo está.
#[derive(Serialize, ToSchema)]
pub struct StoreStatus {
    pub name: String,
    pub kind: StoreKind,
    /// Id del nodo que lo tiene; `null` si es de todos.
    pub node: Option<String>,
    /// De dónde sale, en un NFS o un S3.
    pub target: Option<String>,
    /// En bytes; `null` si no se sabe. Un S3 no lo dice.
    pub total: Option<u64>,
    pub free: Option<u64>,
    /// VMs con sus discos aquí.
    pub vms: i64,
    pub backups: i64,
    /// Lo que ocupan sus copias.
    pub backup_bytes: i64,
    /// Desactivado, no se monta en ningún nodo.
    pub enabled: bool,
    /// Nodos que no lo pueden usar ahora.
    pub problems: Vec<StoreProblem>,
}

#[derive(Serialize, ToSchema)]
pub struct StoreProblem {
    /// Id del nodo.
    pub node: String,
    pub message: String,
}

/// Todos los almacenes de todos los nodos, con su espacio y su contenido.
#[utoipa::path(get, path = "/api/stores", responses(
    (status = 200, body = Vec<StoreStatus>, description = "Los de cada nodo primero"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Audit"),
))]
async fn store_status(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<StoreStatus>>, ApiError> {
    u.require(Priv::DatastoreAudit, None)?;
    Ok(Json(all_status(&s).await?))
}

/// Pregunta a todos los nodos a la vez; uno que no contesta cuesta como mucho `BEAT_TIMEOUT`.
pub(crate) async fn all_status(s: &AppState) -> Result<Vec<StoreStatus>, ApiError> {
    let vms: Vec<(String, String, i64)> =
        sqlx::query_as("SELECT store, node_id, COUNT(*) FROM instances GROUP BY store, node_id")
            .fetch_all(&s.pool)
            .await?;
    let backups: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT store, node_id, COUNT(*), COALESCE(SUM(size_bytes), 0) FROM backups GROUP BY store, node_id",
    )
    .fetch_all(&s.pool)
    .await?;
    let status = |name: &str, kind, node: Option<&str>| {
        let here = |store: &str, id: &str| store == name && node.is_none_or(|n| n == id);
        let kept = || backups.iter().filter(|b| here(&b.0, &b.1));
        StoreStatus {
            name: name.to_owned(),
            kind,
            node: node.map(str::to_owned),
            target: None,
            total: None,
            free: None,
            vms: vms.iter().filter(|v| here(&v.0, &v.1)).map(|v| v.2).sum(),
            backups: kept().map(|b| b.2).sum(),
            backup_bytes: kept().map(|b| b.3).sum(),
            enabled: true,
            problems: vec![],
        }
    };

    let nodes = join_all(s.all_nodes().into_iter().map(|(id, node)| {
        let down = s.down.since(&id).is_some();
        async move {
            if down {
                return (id, vec![], Err("el nodo no responde".to_owned()));
            }
            let (info, mounted) = tokio::join!(
                timeout(BEAT_TIMEOUT, node.host_info()),
                timeout(BEAT_TIMEOUT, node.mounted_stores()),
            );
            let pools = info.ok().and_then(Result::ok).map(|i| i.thin_pools);
            let mounted = match mounted {
                Ok(r) => r.map_err(|e| format!("{e:#}")),
                Err(_) => Err("el nodo no responde".to_owned()),
            };
            (id, pools.unwrap_or_default(), mounted)
        }
    }))
    .await;

    let mut out = vec![];
    for (id, pools, _) in &nodes {
        let mut local = status(LOCAL, StoreKind::Local, Some(id));
        if s.down.since(id).is_some() {
            local.problems.push(StoreProblem {
                node: id.clone(),
                message: "el nodo no responde".into(),
            });
        } else if let Some(usage) = s.metrics.node_usage(id) {
            local.total = Some(usage.point.disk_total_bytes);
            local.free = Some(usage.point.disk_total_bytes - usage.point.disk_used_bytes);
        }
        out.push(local);
        out.extend(pools.iter().map(|p| StoreStatus {
            total: Some(p.size),
            free: Some(p.free),
            ..status(&p.name, StoreKind::Lvm, Some(id))
        }));
    }
    let errors = s.store_errors.lock().unwrap().clone();
    for r in rows(s).await? {
        let s3 = r.s3.as_deref().map(parse_s3).transpose()?.map(|s| s.target);
        let kind = if s3.is_some() {
            StoreKind::S3
        } else if r.disk.is_some() {
            StoreKind::Disk
        } else {
            StoreKind::Nfs
        };
        let mut store = status(&r.name, kind, r.node_id.as_deref());
        store.enabled = r.enabled;
        store.target = r.disk.is_none().then(|| match s3 {
            Some(t) => {
                let parts = [t.endpoint, t.bucket, t.prefix];
                let parts: Vec<_> = parts.into_iter().filter(|p| !p.is_empty()).collect();
                parts.join("/")
            }
            None => format!("{}:{}", r.server, r.export),
        });
        for (id, _, mounted) in nodes.iter().filter(|n| r.is_on(&n.0)) {
            let error = errors.get(&(id.clone(), r.name.clone())).cloned();
            let problem = match mounted.as_ref().map(|m| m.get(&r.name)) {
                // Desactivado, solo falla si sigue montado porque algo lo usa.
                Ok(Some(_)) if !r.enabled && error.is_some() => error.unwrap_or_default(),
                _ if !r.enabled => continue,
                Ok(Some(Some((total, free)))) => {
                    (store.total, store.free) = (Some(*total), Some(*free));
                    continue;
                }
                Ok(Some(None)) if kind == StoreKind::S3 => continue,
                Ok(Some(None)) if kind == StoreKind::Disk => "el disco no responde".to_owned(),
                Ok(Some(None)) => "el servidor NFS no responde".to_owned(),
                Ok(None) => error.unwrap_or_else(|| "todavía no está montado".into()),
                Err(e) => e.clone(),
            };
            store.problems.push(StoreProblem {
                node: id.clone(),
                message: problem,
            });
        }
        out.push(store);
    }
    Ok(out)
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
    let mut json = None;
    if let Some(s3) = &req.s3 {
        // Antes de dárselo al nodo, que lo cambiaría por el que ya hay.
        if super::backups::check_store(&s, &req.name).await.is_ok() {
            return Err(taken(&req.name));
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
    .map_err(|e| insert_error(&req.name, e))?;
    s.stores_changed.notify_one();
    let nfs = req.s3.is_none();
    Ok((
        StatusCode::CREATED,
        Json(BackupStore {
            name: req.name,
            server: nfs.then_some(req.server),
            export: nfs.then_some(req.export),
            s3: req.s3.map(|s| s.target),
            enabled: true,
            node: None,
        }),
    ))
}

#[derive(Deserialize, ToSchema)]
struct CreateDiskStore {
    /// Disco vacío del nodo, como `/dev/sdb`.
    disk: String,
    /// Nombre del almacén.
    name: String,
}

/// Da formato a un disco vacío y lo deja como almacén de copias de ese nodo.
#[utoipa::path(post, path = "/api/nodes/{id}/disk-stores", params(("id" = String, Path, description = "Id del nodo")), request_body = CreateDiskStore, responses(
    (status = 201, description = "Creado; se monta al momento"),
    (status = 400, description = "Nombre no válido"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify o Datastore.Allocate"),
    (status = 404, description = "No existe el nodo"),
    (status = 409, description = "El disco no está vacío o no existe, ya hay un almacén con ese nombre, o el nodo no pudo"),
))]
async fn create_disk_store(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<CreateDiskStore>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    u.require(Priv::DatastoreAllocate, None)?;
    let node = super::backups::node_by_id(&s, &id)?;
    if let Some(e) = name_error(&req.name) {
        return Err(ApiError::Validation(vec![e]));
    }
    let uuid = Uuid::new_v4();
    // Antes que el disco: reserva el nombre. Hasta que tenga formato, montarlo falla sin más.
    sqlx::query(
        "INSERT INTO backup_stores (name, server, export, node_id, disk, created_at) VALUES (?, '', '', ?, ?, ?)",
    )
    .bind(&req.name)
    .bind(&id)
    .bind(uuid.to_string())
    .bind(now())
    .execute(&s.pool)
    .await
    .map_err(|e| insert_error(&req.name, e))?;
    if let Err(e) = node.format_disk(&req.disk, uuid).await {
        sqlx::query("DELETE FROM backup_stores WHERE name = ?")
            .bind(&req.name)
            .execute(&s.pool)
            .await?;
        return Err(ApiError::Conflict(format!("{e:#}")));
    }
    tracing::info!(node = %id, "el usuario {} creó el almacén {} en {}", u.user_id, req.name, req.disk);
    s.stores_changed.notify_one();
    Ok(StatusCode::CREATED)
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
    s.stores_changed.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(patch, path = "/api/backup-stores/{name}", params(("name" = String, Path, description = "Almacén")), request_body = UpdateBackupStore, responses(
    (status = 204, description = "Cambiado. Si algún nodo aún lo usa, lo suelta cuando acaba"),
    (status = 400, description = "Datos no válidos, o con ellos no se puede escribir en el bucket: siguen los de antes"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Allocate"),
    (status = 404, description = "No existe, o es `local`"),
    (status = 409, description = "Tiene VMs encendidas; o es un NFS activado o que algún nodo no ha soltado, y no se puede cambiar su dirección"),
))]
async fn update_store(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
    Json(req): Json<UpdateBackupStore>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    let old = row(&s, &name)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("almacén {name} no encontrado")))?;
    let mut s3 = old.s3.as_deref().map(parse_s3).transpose()?;
    let nfs_fields = req.server.is_some() || req.export.is_some();
    let s3_fields = [&req.endpoint, &req.region, &req.access_key, &req.secret_key]
        .iter()
        .any(|f| f.is_some());
    let nfs = s3.is_none() && old.disk.is_none();
    if !nfs && nfs_fields || s3.is_none() && s3_fields {
        return Err(ApiError::Validation(vec![FieldError {
            field: if nfs_fields { "server" } else { "endpoint" },
            message: "este almacén es de otro tipo".into(),
        }]));
    }
    let mut new = CreateBackupStore {
        name: name.clone(),
        server: req.server.unwrap_or_else(|| old.server.clone()),
        export: req.export.unwrap_or_else(|| old.export.clone()),
        s3: None,
    };
    if let Some(s3) = &mut s3 {
        let set = |field: &mut String, value: Option<String>| {
            if let Some(v) = value {
                *field = v;
            }
        };
        set(&mut s3.target.endpoint, req.endpoint);
        set(&mut s3.target.region, req.region);
        set(&mut s3.target.access_key, req.access_key);
        set(&mut s3.secret_key, req.secret_key);
    }
    new.s3 = s3;
    if old.disk.is_none() {
        validate(&new)?;
    }

    let enabled = req.enabled.unwrap_or(old.enabled);
    if old.enabled && !enabled {
        // Las que esperan a que se monte están apagadas.
        let on: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM instances WHERE store = ? AND waiting_store IS NULL
             AND (desired_state = 'running' OR observed_state NOT IN ('stopped', 'hibernated'))",
        )
        .bind(&name)
        .fetch_one(&s.pool)
        .await?;
        if on > 0 {
            return Err(ApiError::Conflict(format!(
                "{on} VMs encendidas tienen sus discos en {name}: apágalas antes"
            )));
        }
    }
    if (&new.server, &new.export) != (&old.server, &old.export) {
        // Un nodo que siga con la dirección de antes montada escribiría en otro sitio que los demás.
        if old.enabled {
            return Err(ApiError::Conflict(format!(
                "desactiva el almacén {name} antes de cambiar su dirección"
            )));
        }
        if let Some((node, e)) = unmount_everywhere(&s, &name).await.first() {
            return Err(ApiError::Conflict(format!(
                "el nodo {} no ha soltado la dirección de antes: {e}",
                s.node_name(node).await
            )));
        }
    }
    let json = match &new.s3 {
        Some(s3) => {
            if s3_fields {
                try_s3(&s, &name, s3).await?;
            }
            Some(serde_json::to_string(s3).map_err(|e| ApiError::Internal(e.to_string()))?)
        }
        None => None,
    };
    sqlx::query(
        "UPDATE backup_stores SET server = ?, export = ?, s3 = ?, enabled = ? WHERE name = ?",
    )
    .bind(&new.server)
    .bind(&new.export)
    .bind(json)
    .bind(enabled)
    .bind(&name)
    .execute(&s.pool)
    .await?;
    if !enabled {
        // El que no pueda ahora, en la próxima vuelta de `mount_all`.
        unmount_everywhere(&s, &name).await;
    }
    s.stores_changed.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/backup-stores/{name}", params(("name" = String, Path, description = "Almacén")), responses(
    (status = 204, description = "Borrado (lo que haya en el recurso NFS, en el bucket o en el disco no se toca)"),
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
    ensure_unused(&s, &name).await?;
    let node = disk_node(&s, &name).await?;
    let gone = sqlx::query("DELETE FROM backup_stores WHERE name = ?")
        .bind(&name)
        .execute(&s.pool)
        .await?
        .rows_affected();
    if gone == 0 {
        return Err(ApiError::NotFound(format!("almacén {name} no encontrado")));
    }
    sqlx::query("DELETE FROM store_metrics WHERE store_id = ?")
        .bind(crate::metrics::store_key(node.as_deref(), &name))
        .execute(&s.pool)
        .await?;
    // Después de borrar la fila, para que el reconciliador no lo vuelva a montar.
    unmount_everywhere(&s, &name).await;
    Ok(StatusCode::NO_CONTENT)
}

/// 409 si el almacén tiene copias, tareas que lo usan o discos de VMs.
pub(super) async fn ensure_unused(s: &AppState, name: &str) -> Result<(), ApiError> {
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM backups WHERE store = ?")
        .bind(name)
        .fetch_one(&s.pool)
        .await?;
    if used > 0 {
        return Err(ApiError::Conflict(format!(
            "el almacén {name} tiene {used} copias: bórralas antes"
        )));
    }
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM backup_jobs WHERE store = ?")
        .bind(name)
        .fetch_one(&s.pool)
        .await?;
    if jobs > 0 {
        return Err(ApiError::Conflict(format!(
            "{jobs} tareas programadas guardan sus copias en {name}: cámbialas antes"
        )));
    }
    let vms: i64 = sqlx::query_scalar("SELECT count(*) FROM instances WHERE store = ?")
        .bind(name)
        .fetch_one(&s.pool)
        .await?;
    if vms > 0 {
        return Err(ApiError::Conflict(format!(
            "{vms} VMs tienen sus discos en {name}: bórralas antes"
        )));
    }
    Ok(())
}

/// Da a cada nodo el proxy de salida, monta en él los almacenes NFS y le da los S3 (el agente no hace nada si ya los tiene), y le
/// quita los desactivados. Un fallo se registra y no corta: las copias a ese almacén fallarán con «no
/// está montado». Devuelve los que no se pueden usar, también los desactivados: (nodo, almacén).
pub async fn mount_all(s: &AppState) -> Result<HashSet<(String, String)>, ApiError> {
    // Antes que los S3, que pueden necesitarlo.
    super::proxy::give(s).await?;
    let mut failed = HashMap::new();
    let mut unmounted = HashSet::new();
    for StoreRow { name, .. } in rows(s).await? {
        // Se lee otra vez: con uno caído delante puede pasar un minuto, y haber cambiado.
        let Some(store) = row(s, &name).await? else {
            continue;
        };
        if !store.enabled {
            unmounted.extend(s.all_nodes().into_iter().map(|(n, _)| (n, name.clone())));
            for (node_id, e) in unmount_everywhere(s, &name).await {
                failed.insert((node_id, name.clone()), e);
            }
            continue;
        }
        let s3 = store.s3.as_deref().map(parse_s3).transpose()?;
        let disk = store.disk()?;
        for (node_id, node) in s.all_nodes() {
            if !store.is_on(&node_id) {
                continue;
            }
            let r = match (&s3, disk) {
                (Some(s3), _) => node.set_s3_store(&store.name, s3).await,
                (None, Some(disk)) => node.mount_disk_store(&store.name, disk).await,
                (None, None) => {
                    node.mount_backup_store(&store.name, &store.server, &store.export)
                        .await
                }
            };
            if let Err(e) = r {
                tracing::error!(node = %node_id, "montar el almacén {}: {e:#}", store.name);
                failed.insert((node_id, store.name.clone()), format!("{e:#}"));
            }
        }
    }
    unmounted.extend(failed.keys().cloned());
    *s.store_errors.lock().unwrap() = failed;
    Ok(unmounted)
}

/// Monta en los nodos `nodes` los NFS donde tienen discos sus VMs. Devuelve los que no se pueden
/// usar, como `mount_all`.
pub async fn mount_for_vms(
    s: &AppState,
    nodes: &HashSet<String>,
) -> Result<HashSet<(String, String)>, ApiError> {
    let mut failed = HashSet::new();
    let used: Vec<(String, String, String, String, bool)> = sqlx::query_as(
        "SELECT DISTINCT i.node_id, b.name, b.server, b.export, b.enabled
         FROM instances i JOIN backup_stores b ON b.name = i.store WHERE b.s3 IS NULL",
    )
    .fetch_all(&s.pool)
    .await?;
    for (node_id, name, server, export, enabled) in used {
        if !nodes.contains(&node_id) {
            continue;
        }
        if !enabled {
            failed.insert((node_id, name));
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
    async fn status_joins_every_node_and_says_what_fails() {
        let app = TestApp::new().await;
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        let nodes = || app.state.nodes.write().unwrap();
        nodes().insert("n2".into(), other.clone());
        *other.thin_pools.lock().unwrap() = vec![nidal_common::ThinPool {
            name: "vg0/vms".into(),
            size: 100,
            free: 60,
            ..Default::default()
        }];
        let nas = json!({"name": "nas", "server": "nas.lan", "export": "/srv"});
        app.call("POST", "/api/backup-stores", Some(nas)).await;
        let nube = json!({"name": "nube", "s3": {"endpoint": "https://s3.example.com", "region": "eu",
            "bucket": "copias", "access_key": "AK", "secret_key": "secreta1"}});
        app.call("POST", "/api/backup-stores", Some(nube)).await;
        for (id, node, store, size) in [
            ("b1", "local", "local", 1),
            ("b2", "n2", "local", 2),
            ("b3", "local", "nas", 4),
            ("b4", "n2", "nas", 8),
        ] {
            sqlx::query(
                "INSERT INTO backups (id, project_id, instance_name, created_at, size_bytes, file, vcpus, memory_mb, disk_gb, store, node_id)
                 VALUES (?1, (SELECT id FROM projects LIMIT 1), 'web', 0, ?2, ?1, 1, 512, 10, ?3, ?4)",
            )
            .bind(id)
            .bind(size)
            .bind(store)
            .bind(node)
            .execute(&app.pool)
            .await
            .unwrap();
        }
        // El local tiene los dos; en n2, el NFS no se monta y del S3 aún no sabe nada.
        *app.node.mounted.lock().unwrap() =
            [("nas".into(), Some((1000, 400))), ("nube".into(), None)].into();
        other
            .fail_mount
            .store(true, std::sync::atomic::Ordering::SeqCst);
        super::mount_all(&app.state).await.unwrap();

        let (st, v) = app.call("GET", "/api/stores", None).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert!(!v.to_string().contains("secreta1"), "{v}");
        let brief: Vec<_> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                json!([
                    r["name"],
                    r["kind"],
                    r["node"],
                    r["free"],
                    r["backups"],
                    r["backup_bytes"]
                ])
            })
            .collect();
        assert_eq!(
            json!(brief),
            json!([
                ["local", "local", "local", null, 1, 1],
                ["local", "local", "n2", null, 1, 2],
                ["vg0/vms", "lvm", "n2", 60, 0, 0],
                ["nas", "nfs", null, 400, 2, 12],
                ["nube", "s3", null, null, 0, 0],
            ])
        );
        assert_eq!(v[3]["target"], "nas.lan:/srv");
        assert_eq!(
            v[3]["problems"],
            json!([{"node": "n2", "message": "fallo programado"}])
        );
        assert_eq!(v[4]["target"], "https://s3.example.com/copias");
        assert_eq!(
            v[4]["problems"],
            json!([{"node": "n2", "message": "todavía no está montado"}])
        );
        // Montado, pero sin contestar.
        app.node.mounted.lock().unwrap().insert("nas".into(), None);
        let (_, v) = app.call("GET", "/api/stores", None).await;
        assert_eq!(
            v[3]["problems"][0]["message"],
            "el servidor NFS no responde"
        );
        assert_eq!(v[3]["total"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn stores_are_disabled_and_edited() {
        use nidal_common::ObservedState;
        let app = TestApp::new().await;
        let patch = |name: &str, body| {
            let url = format!("/api/backup-stores/{name}");
            let app = &app;
            async move { app.call("PATCH", &url, Some(body)).await }
        };
        let nas = json!({"name": "nas", "server": "viejo.lan", "export": "/srv"});
        app.call("POST", "/api/backup-stores", Some(nas)).await;
        let body = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512});
        let (st, v) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let id = uuid::Uuid::parse_str(v["id"].as_str().unwrap()).unwrap();
        sqlx::query("UPDATE instances SET store = 'nas'")
            .execute(&app.pool)
            .await
            .unwrap();

        // Con una VM encendida en él no se desactiva, y activado no cambia de dirección.
        let (st, v) = patch("nas", json!({"enabled": false})).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        let (st, v) = patch("nas", json!({"server": "nuevo.lan"})).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        app.call(
            "POST",
            "/api/instances/web/stop",
            Some(json!({"force": true})),
        )
        .await;
        app.node.set_state(id, ObservedState::Stopped);
        let (st, v) = patch("nas", json!({"enabled": false})).await;
        assert_eq!(st, StatusCode::NO_CONTENT, "{v}");
        let calls = |what: &str| app.node.calls().iter().filter(|c| *c == what).count();
        assert_eq!(calls("unmount_backup_store nas"), 1);

        // Desactivado: ni se monta, ni admite copias o discos, ni enciende sus VMs, ni es un fallo.
        let unusable = super::mount_all(&app.state).await.unwrap();
        assert!(unusable.contains(&("local".into(), "nas".into())));
        assert_eq!(calls("mount_backup_store nas viejo.lan:/srv"), 0);
        for (url, body) in [
            ("/api/instances/web/start", None),
            ("/api/instances/web/backup", Some(json!({"store": "nas"}))),
        ] {
            let (st, v) = app.call("POST", url, body).await;
            assert_eq!(st, StatusCode::CONFLICT, "{url}: {v}");
            assert!(v["error"].as_str().unwrap().contains("desactivado"), "{v}");
        }
        let e = crate::api::instances::check_disk_store(&app.state, "local", "nas").await;
        assert!(
            matches!(e, Err(crate::error::ApiError::Conflict(_))),
            "{e:?}"
        );
        let (_, v) = app.call("GET", "/api/stores", None).await;
        assert_eq!(
            (&v[1]["enabled"], &v[1]["problems"]),
            (&json!(false), &json!([]))
        );

        let (st, v) = patch("nas", json!({"server": "no vale"})).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        let (st, v) = patch("nas", json!({"region": "eu"})).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "de un S3: {v}");
        let (st, v) = patch("nas", json!({"server": "nuevo.lan", "enabled": true})).await;
        assert_eq!(st, StatusCode::NO_CONTENT, "{v}");
        super::mount_all(&app.state).await.unwrap();
        assert_eq!(calls("mount_backup_store nas nuevo.lan:/srv"), 1);
        let (st, v) = app.call("POST", "/api/instances/web/start", None).await;
        assert_eq!(st, StatusCode::OK, "{v}");

        // Un S3 cambia sin desactivarlo, si con lo nuevo se puede escribir.
        let nube = json!({"name": "nube", "s3": {"endpoint": "https://s3.example.com", "region": "eu",
            "bucket": "copias", "access_key": "AK", "secret_key": "secreta1"}});
        app.call("POST", "/api/backup-stores", Some(nube)).await;
        let (st, _) = patch("nube", json!({"secret_key": "mala"})).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, _) = patch("nube", json!({"endpoint": "https://otro.example.com"})).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let s3 = super::s3_store(&app.state, "nube").await.unwrap().unwrap();
        assert_eq!(
            (s3.target.endpoint.as_str(), s3.secret_key.as_str()),
            ("https://otro.example.com", "secreta1")
        );
        let (st, _) = patch("local", json!({"enabled": false})).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    /// Un almacén en un disco es de un solo nodo: no se monta en los demás ni guarda copias de sus VMs.
    #[tokio::test]
    async fn a_disk_store_belongs_to_one_node() {
        let app = TestApp::new().await;
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        let nodes = || app.state.nodes.write().unwrap();
        nodes().insert("n2".into(), other.clone());
        let url = "/api/nodes/n2/disk-stores";
        let body = |disk: &str, name: &str| Some(json!({ "disk": disk, "name": name }));
        let (st, _) = app.call("POST", url, body("/dev/sda", "local")).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, v) = app.call("POST", url, body("/dev/sdb", "copias")).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v.to_string().contains("no está vacío"), "{v}");
        // El nombre queda libre si el nodo se niega.
        let (st, v) = app.call("POST", url, body("/dev/sda", "copias")).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let (st, _) = app.call("POST", url, body("/dev/sda", "copias")).await;
        assert_eq!(st, StatusCode::CONFLICT, "ya existe");
        let formats = |c: &&String| c.starts_with("format_disk");
        assert_eq!(other.calls().iter().filter(formats).count(), 2);

        super::mount_all(&app.state).await.unwrap();
        let mount = "mount_disk_store copias".to_owned();
        assert!(other.calls().contains(&mount));
        assert!(!app.node.calls().contains(&mount));
        *other.mounted.lock().unwrap() = [("copias".into(), Some((1000, 400)))].into();
        let (_, v) = app.call("GET", "/api/stores", None).await;
        let store = v.as_array().unwrap().last().unwrap();
        assert_eq!(
            (
                &store["kind"],
                &store["node"],
                &store["free"],
                &store["target"]
            ),
            (&json!("disk"), &json!("n2"), &json!(400), &json!(null))
        );
        assert_eq!(store["problems"], json!([]), "el otro nodo no cuenta");
        let (_, v) = app.call("GET", "/api/backup-stores", None).await;
        assert_eq!(
            (&v[1]["node"], &v[1]["server"]),
            (&json!("n2"), &json!(null))
        );

        let e = crate::api::instances::check_disk_store(&app.state, "n2", "copias").await;
        assert!(
            matches!(e, Err(crate::error::ApiError::Conflict(_))),
            "{e:?}"
        );
        let vm = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "node": "local", "ssh_keys": [crate::testutil::TEST_KEY]});
        let (st, v) = app.call("POST", "/api/instances", Some(vm)).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let into = Some(json!({ "store": "copias" }));
        let (st, v) = app.call("POST", "/api/instances/web/backup", into).await;
        assert_eq!(st, StatusCode::CONFLICT, "la VM está en otro nodo: {v}");

        let patch = async |body| {
            app.call("PATCH", "/api/backup-stores/copias", Some(body))
                .await
                .0
        };
        assert_eq!(
            patch(json!({"server": "nas"})).await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            patch(json!({"enabled": false})).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            patch(json!({"enabled": true})).await,
            StatusCode::NO_CONTENT
        );
        let (st, _) = app.call("DELETE", "/api/backup-stores/copias", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert!(
            other
                .calls()
                .contains(&"unmount_backup_store copias".to_owned())
        );
    }

    #[tokio::test]
    async fn stores_are_listed_created_and_deleted() {
        let app = TestApp::new().await;
        let (st, v) = app.call("GET", "/api/backup-stores", None).await;
        assert_eq!(
            (st, v),
            (
                StatusCode::OK,
                json!([{"name": "local", "server": null, "export": null, "s3": null, "enabled": true, "node": null}])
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
