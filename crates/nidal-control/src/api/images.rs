//! Imágenes: listado, subida y descarga de ISOs y borrado. Las filas las mantiene la
//! reconciliación (`sync_images`), que se vuelve a ejecutar tras cada alta.

use axum::Json;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, header::CONTENT_LENGTH};
use futures_util::TryStreamExt;
use nidal_common::{
    DEFAULT_PROJECT_ID, DownloadSpec, FieldError, ImageError, download_url, is_container_image,
    is_image_name, is_iso_name,
};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::tasks::TaskRef;
use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::ha::BEAT_TIMEOUT;
use crate::perm::Priv;
use crate::{reconcile, tasks};

pub fn routes() -> OpenApiRouter<AppState> {
    // Sin el límite por defecto, y solo en la subida: el tope lo aplica el agente mientras escribe.
    let upload = OpenApiRouter::new()
        .routes(routes!(upload_iso))
        .routes(routes!(import_disk))
        .layer(DefaultBodyLimit::disable());
    OpenApiRouter::new()
        .routes(routes!(list_images))
        .routes(routes!(download_iso))
        .routes(routes!(list_cloud_images))
        .routes(routes!(download_cloud_image))
        .routes(routes!(delete_image))
        .routes(routes!(copy_image))
        .merge(upload)
}

#[derive(Serialize, ToSchema)]
pub struct ImageView {
    id: String,
    name: String,
    format: String,
    size_bytes: i64,
    /// Una instancia la usa como disco base o en una ranura de CD.
    in_use: bool,
    /// Nodos que la tienen (solo se rellena en el listado; si un nodo no responde, no sale).
    nodes: Vec<String>,
}

async fn fetch_images(s: &AppState, only: Option<&str>) -> Result<Vec<ImageView>, ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let rows = sqlx::query!(
        r#"SELECT i.id AS "id!", i.name AS "name!", i.format AS "format!", i.size_bytes AS "size_bytes!",
                  EXISTS (SELECT 1 FROM instances x WHERE x.image_id = i.id OR x.cdrom0_image_id = i.id OR x.cdrom1_image_id = i.id) AS "in_use!: bool"
           FROM images i WHERE i.project_id = ? AND (? IS NULL OR i.name = ?) ORDER BY i.name"#,
        project,
        only,
        only
    )
    .fetch_all(&s.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| ImageView {
            id: r.id,
            name: r.name,
            format: r.format,
            size_bytes: r.size_bytes,
            in_use: r.in_use,
            nodes: vec![],
        })
        .collect())
}

/// Rellena `nodes`: las filas son las del nodo local (`sync_images`); a los demás se les pregunta.
// shortcut: una imagen que solo está en un nodo remoto no sale en el listado; si hace falta,
// añadir sus filas aquí.
async fn fill_nodes(s: &AppState, images: &mut [ImageView]) {
    for (id, node) in s.all_nodes() {
        let names: Vec<String> = if id == "local" {
            images.iter().map(|i| i.name.clone()).collect()
        } else if s.down.since(&id).is_some() {
            continue;
        } else {
            match timeout(BEAT_TIMEOUT, node.list_images()).await {
                Ok(Ok(l)) => l.into_iter().map(|i| i.name).collect(),
                Ok(Err(e)) => {
                    tracing::warn!("el nodo {id} no lista sus imágenes: {e:#}");
                    continue;
                }
                Err(_) => {
                    tracing::warn!("el nodo {id} no lista sus imágenes a tiempo");
                    continue;
                }
            }
        };
        for i in images.iter_mut().filter(|i| names.contains(&i.name)) {
            i.nodes.push(id.clone());
        }
    }
}

#[utoipa::path(get, path = "/api/images", responses(
    (status = 200, body = Vec<ImageView>),
    (status = 401, description = "Sin credenciales"),
))]
async fn list_images(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<ImageView>>, ApiError> {
    // Quien configura alguna VM necesita ver las ISOs para su CD-ROM, aunque no tenga
    // Datastore.Audit para todo el nodo.
    let configures_a_vm = u.grants.iter().any(|g| g.privs.contains(&Priv::VmConfig));
    if !configures_a_vm {
        u.require(Priv::DatastoreAudit, None)?;
    }
    let mut images = fetch_images(&s, None).await?;
    fill_nodes(&s, &mut images).await;
    Ok(Json(images))
}

#[derive(Deserialize, ToSchema)]
struct CopyRequest {
    /// Nodo de destino (`GET /api/nodes`).
    node: String,
}

#[utoipa::path(post, path = "/api/images/{name}/copy", params(("name" = String, Path, description = "Nombre de la imagen")),
    request_body = CopyRequest, responses(
    (status = 202, body = TaskRef, description = "Tarea `image_copy` en curso"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "La imagen o el nodo no existen"),
    (status = 409, description = "El nodo ya tiene la imagen"),
))]
/// Copia una imagen del nodo local a otro nodo.
async fn copy_image(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
    Json(req): Json<CopyRequest>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    if !exists(&s, &name).await? {
        return Err(ApiError::NotFound(format!("imagen {name} no encontrada")));
    }
    let dest = s.nodes.read().unwrap().get(&req.node).cloned();
    let dest = dest.ok_or_else(|| ApiError::NotFound(format!("el nodo {} no existe", req.node)))?;
    if dest.list_images().await?.iter().any(|i| i.name == name) {
        return Err(ApiError::Conflict(format!(
            "el nodo {} ya tiene la imagen {name}",
            s.node_name(&req.node).await
        )));
    }
    let src = s.node.clone();
    let state = s.clone();
    let id = tasks::spawn(
        &s,
        Some(&u.user_id),
        "image_copy",
        Some(&name.clone()),
        move |progress| {
            Box::pin(async move {
                let (size, data) = src.read_image(&name).await?;
                ensure_fits(&state, &req.node, size)
                    .await
                    .map_err(|e| anyhow::anyhow!(e.summary()))?;
                if is_iso_name(&name) {
                    dest.store_iso(&name, data, size).await?;
                } else {
                    // La importación valida el qcow2 (sin disco base) como si se subiera.
                    let token = dest.stage_import(data, size).await?;
                    dest.import_disk(token, &name, progress).await?;
                }
                Ok(())
            })
        },
    )
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(TaskRef {
            task_id: id.to_string(),
        }),
    ))
}

pub(crate) fn field(field: &'static str, message: &str) -> ApiError {
    ApiError::Validation(vec![FieldError {
        field,
        message: message.into(),
    }])
}

/// Traduce los errores esperables del agente a códigos HTTP.
pub(crate) fn image_error(e: anyhow::Error) -> ApiError {
    match e.downcast_ref::<ImageError>() {
        Some(ImageError::InvalidName) => field("name", "nombre de imagen no válido"),
        Some(ImageError::NotAnIso) => field("body", "el contenido no es una ISO (ISO 9660 o UDF)"),
        Some(ImageError::AlreadyExists) => ApiError::Conflict("la imagen ya existe".into()),
        Some(ImageError::TooLarge) => {
            ApiError::TooLarge("el fichero supera el tamaño máximo".into())
        }
        Some(ImageError::BadDisk(m)) => field("body", m),
        None => e.into(),
    }
}

/// 409 si en la carpeta de datos del nodo no caben `bytes` dejando 1 GiB libre. Lo que el agente
/// convierte o copia lo comprueba él.
async fn ensure_fits(s: &AppState, node_id: &str, bytes: u64) -> Result<(), ApiError> {
    let node = s.nodes.read().unwrap().get(node_id).cloned();
    let node = node.ok_or_else(|| ApiError::NotFound(format!("el nodo {node_id} no existe")))?;
    let free = node.host_sample().await?.disk_available;
    if bytes.saturating_add(1 << 30) <= free {
        return Ok(());
    }
    let gib = |n: u64| n as f64 / (1u64 << 30) as f64;
    Err(ApiError::Conflict(format!(
        "no cabe en el disco del nodo {}: hacen falta {:.1} GB y quedan {:.1} GB libres (se deja siempre 1 GB)",
        s.node_name(node_id).await,
        gib(bytes),
        gib(free)
    )))
}

pub(crate) async fn exists(s: &AppState, name: &str) -> Result<bool, ApiError> {
    Ok(!fetch_images(s, Some(name)).await?.is_empty())
}

#[utoipa::path(put, path = "/api/isos/{name}",
    params(("name" = String, Path, description = "Nombre de la ISO; debe acabar en .iso")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses(
        (status = 201, body = ImageView),
        (status = 400, description = "Nombre o contenido no válidos"),
        (status = 401, description = "Sin credenciales"),
        (status = 409, description = "Ya existe o no cabe en el disco"),
        (status = 413, description = "Supera el tamaño máximo"),
))]
async fn upload_iso(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<ImageView>), ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    if !is_iso_name(&name) {
        return Err(field(
            "name",
            "el nombre debe acabar en .iso (letras, números, . _ -)",
        ));
    }
    let max = s.limits.max_iso_bytes;
    let declared = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > max) {
        return Err(ApiError::TooLarge("la ISO supera el tamaño máximo".into()));
    }
    ensure_fits(&s, "local", declared.unwrap_or(0)).await?;
    let reader =
        tokio_util::io::StreamReader::new(body.into_data_stream().map_err(std::io::Error::other));
    s.node
        .store_iso(&name, Box::new(reader), max)
        .await
        .map_err(image_error)?;
    reconcile::sync_images(&s).await?;
    let image = fetch_images(&s, Some(&name)).await?.pop();
    Ok((
        StatusCode::CREATED,
        Json(image.ok_or_else(|| ApiError::Internal("la ISO subida no quedó registrada".into()))?),
    ))
}

#[utoipa::path(put, path = "/api/images/import/{name}",
    params(("name" = String, Path, description = "Nombre de la imagen qcow2 resultante")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream",
        description = "Disco de VMware (VMDK u OVA), Hyper-V (VHDX o VHD), qcow2 o raw"),
    responses(
        (status = 202, body = TaskRef, description = "Tarea `disk_import`: convierte el disco a qcow2"),
        (status = 400, description = "Nombre no válido o fichero vacío"),
        (status = 401, description = "Sin credenciales"),
        (status = 409, description = "Ya existe o no cabe en el disco"),
        (status = 413, description = "Supera el tamaño máximo"),
))]
async fn import_disk(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    if !is_image_name(&name) || is_iso_name(&name) || is_container_image(&name) {
        return Err(field(
            "name",
            "nombre no válido: letras, números, . _ - y que no acabe en .iso ni en .ct",
        ));
    }
    if exists(&s, &name).await? {
        return Err(ApiError::Conflict(format!("la imagen {name} ya existe")));
    }
    let max = s.limits.max_import_bytes;
    let declared = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > max) {
        return Err(ApiError::TooLarge(
            "el disco supera el tamaño máximo (NIDAL_MAX_IMPORT_GB)".into(),
        ));
    }
    ensure_fits(&s, "local", declared.unwrap_or(0)).await?;
    let reader =
        tokio_util::io::StreamReader::new(body.into_data_stream().map_err(std::io::Error::other));
    let token = s
        .node
        .stage_import(Box::new(reader), max)
        .await
        .map_err(image_error)?;
    let state = s.clone();
    let task_name = name.clone();
    let id = tasks::spawn(
        &s,
        Some(&u.user_id),
        "disk_import",
        Some(&name),
        move |progress| {
            Box::pin(async move {
                state.node.import_disk(token, &task_name, progress).await?;
                reconcile::sync_images(&state)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e:?}"))
            })
        },
    )
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(TaskRef {
            task_id: id.to_string(),
        }),
    ))
}

#[derive(Deserialize, ToSchema)]
struct DownloadRequest {
    url: String,
    /// Si acaba en `.iso` se espera una ISO; si no, un disco (qcow2, img, raw, VMDK, VHDX…), que se convierte a qcow2
    /// como al importarlo. Por defecto, el último segmento de la ruta de la URL, sin la extensión si es un disco.
    name: Option<String>,
    /// SHA-256 esperado (64 caracteres hexadecimales).
    sha256: Option<String>,
}

#[utoipa::path(post, path = "/api/isos/download", request_body = DownloadRequest, responses(
    (status = 202, body = TaskRef, description = "Tarea `iso_download` (o `image_download`, si es un disco) en curso"),
    (status = 400, description = "URL, nombre o hash no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 409, description = "Ya existe"),
))]
async fn download_iso(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<DownloadRequest>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    let url = download_url(&req.url, s.limits.allow_private_downloads)
        .map_err(|e| ApiError::Validation(vec![e]))?;
    let name = req.name.clone().or_else(|| {
        let file = url.path_segments().and_then(|mut p| p.next_back())?;
        let disk = [".qcow2", ".img", ".raw", ".vmdk", ".ova", ".vhdx", ".vhd"];
        let disk = disk.iter().find_map(|ext| file.strip_suffix(ext));
        disk.or(is_iso_name(file).then_some(file))
            .map(str::to_owned)
    });
    let name = name.filter(|n| is_image_name(n)).ok_or_else(|| {
        field(
            "name",
            "indica un nombre: letras, números, . _ -; el de una ISO acaba en .iso",
        )
    })?;
    if let Some(h) = &req.sha256
        && !(h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(field("sha256", "deben ser 64 caracteres hexadecimales"));
    }
    let sha256 = req.sha256.map(|h| h.to_ascii_lowercase());
    start_download(&s, &u, url.to_string(), name, sha256, None).await
}

/// Imágenes cloud de las webs oficiales que se descargan con un clic. Las direcciones son las de «la última versión»,
/// y la suma se lee al descargar: siguen valiendo cuando publican otra.
const CLOUD_IMAGES: [(&str, &str, &str, &str); 3] = [
    (
        "ubuntu-26.04",
        "Ubuntu Server 26.04 LTS",
        "https://cloud-images.ubuntu.com/releases/26.04/release/ubuntu-26.04-server-cloudimg-amd64.img",
        "SHA256SUMS",
    ),
    (
        "ubuntu-24.04",
        "Ubuntu Server 24.04 LTS",
        "https://cloud-images.ubuntu.com/releases/24.04/release/ubuntu-24.04-server-cloudimg-amd64.img",
        "SHA256SUMS",
    ),
    (
        "debian-13",
        "Debian 13",
        "https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2",
        "SHA512SUMS",
    ),
];

#[derive(Serialize, ToSchema)]
struct CloudImage {
    /// También el nombre que tendrá la imagen.
    name: String,
    title: String,
    url: String,
    /// ¿Hay ya una imagen con ese nombre?
    present: bool,
}

/// Imágenes cloud oficiales que se pueden descargar con `POST /api/cloud-images/{name}`.
#[utoipa::path(get, path = "/api/cloud-images", responses(
    (status = 200, body = Vec<CloudImage>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Audit"),
))]
async fn list_cloud_images(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<CloudImage>>, ApiError> {
    u.require(Priv::DatastoreAudit, None)?;
    let have = fetch_images(&s, None).await?;
    let view = |(name, title, url, _): (&str, &str, &str, &str)| CloudImage {
        present: have.iter().any(|i| i.name == name),
        name: name.into(),
        title: title.into(),
        url: url.into(),
    };
    Ok(Json(CLOUD_IMAGES.map(view).into()))
}

/// Descarga la última versión de una de ellas y comprueba su suma.
#[utoipa::path(post, path = "/api/cloud-images/{name}", params(("name" = String, Path, description = "De `GET /api/cloud-images`")), responses(
    (status = 202, body = TaskRef, description = "Tarea `image_download` en curso"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Allocate"),
    (status = 404, description = "No está en la lista"),
    (status = 409, description = "Ya existe"),
))]
async fn download_cloud_image(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    let found = CLOUD_IMAGES.iter().find(|i| i.0 == name);
    let (_, _, url, sums) =
        found.ok_or_else(|| ApiError::NotFound(format!("{name} no está en la lista")))?;
    let folder = url.rsplit_once('/').map_or("", |(folder, _)| folder);
    let sums = Some(format!("{folder}/{sums}"));
    start_download(&s, &u, (*url).into(), name, None, sums).await
}

pub(crate) async fn start_download(
    s: &AppState,
    u: &AuthUser,
    url: String,
    name: String,
    sha256: Option<String>,
    sums: Option<String>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    if exists(s, &name).await? {
        return Err(ApiError::Conflict(format!("la imagen {name} ya existe")));
    }
    let iso = is_iso_name(&name);
    let spec = DownloadSpec {
        url,
        name: name.clone(),
        sha256,
        sums,
        max_bytes: if iso {
            s.limits.max_iso_bytes
        } else {
            s.limits.max_import_bytes
        },
        allow_private: s.limits.allow_private_downloads,
    };
    let state = s.clone();
    let id = tasks::spawn(
        s,
        Some(&u.user_id),
        if iso {
            "iso_download"
        } else {
            "image_download"
        },
        Some(&name),
        move |progress| {
            Box::pin(async move {
                state.node.download_iso(&spec, progress).await?;
                reconcile::sync_images(&state)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e:?}"))
            })
        },
    )
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(TaskRef {
            task_id: id.to_string(),
        }),
    ))
}

#[utoipa::path(delete, path = "/api/images/{name}", params(("name" = String, Path, description = "Nombre de la imagen")), responses(
    (status = 204, description = "Borrada"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Una instancia la usa"),
))]
async fn delete_image(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    let image = fetch_images(&s, Some(&name))
        .await?
        .pop()
        .ok_or_else(|| ApiError::NotFound(format!("imagen {name} no encontrada")))?;
    if image.in_use {
        return Err(ApiError::Conflict(format!(
            "la imagen {name} la usa una instancia"
        )));
    }
    // Primero la fila: la clave ajena la protege de una VM que se esté creando con ella.
    let project = DEFAULT_PROJECT_ID.to_string();
    sqlx::query!(
        "DELETE FROM images WHERE project_id = ? AND name = ?",
        project,
        name
    )
    .execute(&s.pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_foreign_key_violation() => {
            ApiError::Conflict(format!("la imagen {name} la usa una instancia"))
        }
        _ => e.into(),
    })?;
    s.node.delete_image(&name).await.map_err(image_error)?;
    // También las copias de los demás nodos: si luego se sube otra con el mismo nombre, una VM con
    // los discos en un NFS que pasara a ese nodo se apoyaría en la antigua y se estropearía.
    // shortcut: un nodo caído conserva la suya; si pasa, comparar las imágenes antes de migrar.
    for (id, node) in s.all_nodes() {
        if id == "local" {
            continue;
        }
        match timeout(BEAT_TIMEOUT, node.delete_image(&name)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("el nodo {id} conserva la imagen {name}: {e:#}"),
            Err(_) => tracing::warn!("el nodo {id} conserva la imagen {name}: no responde"),
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::ensure_fits;
    use crate::error::ApiError;
    use crate::testutil::{TEST_KEY, TEST_TOKEN, TestApp};

    async fn put(app: &TestApp, name: &str, body: Vec<u8>) -> (StatusCode, Value) {
        let req = Request::builder()
            .method("PUT")
            .uri(format!("/api/isos/{name}"))
            .header("authorization", format!("Bearer {TEST_TOKEN}"))
            .header("content-type", "application/octet-stream")
            .body(Body::from(body))
            .unwrap();
        let res = app.router.clone().oneshot(req).await.unwrap();
        let st = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn task_status(app: &TestApp, id: &str) -> Value {
        for _ in 0..200 {
            let (_, v) = app.call("GET", &format!("/api/tasks/{id}"), None).await;
            if v["status"] != "running" {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("la tarea no terminó");
    }

    #[tokio::test]
    async fn uploads_leave_a_gib_free() {
        let app = TestApp::new().await;
        app.node
            .full
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(ensure_fits(&app.state, "local", 1 << 30).await.is_ok());
        match ensure_fits(&app.state, "local", (1 << 30) + 1).await {
            Err(ApiError::Conflict(m)) => assert!(m.starts_with("no cabe"), "{m}"),
            r => panic!("{r:?}"),
        }
    }

    /// Una dirección sirve para una ISO o para un disco, según el nombre, y las oficiales se bajan con un clic.
    #[tokio::test]
    async fn disks_are_downloaded_too() {
        let app = TestApp::new().await;
        let get = async |body: Value| app.call("POST", "/api/isos/download", Some(body)).await;
        let format = async |name: &str| {
            let (_, list) = app.call("GET", "/api/images", None).await;
            let list = list.as_array().unwrap().clone();
            let found = list.into_iter().find(|i| i["name"] == name);
            found.map(|i| i["format"].as_str().unwrap().to_owned())
        };
        let (st, v) = get(json!({"url": "https://example.com/a/fedora-43.x86_64.qcow2"})).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        let t = task_status(&app, v["task_id"].as_str().unwrap()).await;
        assert_eq!(
            (&t["status"], &t["kind"]),
            (&json!("succeeded"), &json!("image_download"))
        );
        assert_eq!(format("fedora-43.x86_64").await.as_deref(), Some("qcow2"));
        for body in [
            json!({"url": "https://example.com/bajar?id=3"}),
            json!({"url": "https://example.com/a.qcow2", "name": "../a"}),
        ] {
            assert_eq!(get(body).await.0, StatusCode::BAD_REQUEST);
        }
        let (_, list) = app.call("GET", "/api/cloud-images", None).await;
        assert_eq!(list[0]["name"], "ubuntu-26.04");
        assert_eq!(list[0]["present"], false);
        // La de las pruebas ya está.
        assert_eq!(
            (&list[2]["name"], &list[2]["present"]),
            (&json!("debian-13"), &json!(true))
        );
        let post = async |name: &str| {
            let (st, v) = app
                .call("POST", &format!("/api/cloud-images/{name}"), None)
                .await;
            (st, v["task_id"].as_str().unwrap_or_default().to_owned())
        };
        let (st, id) = post("ubuntu-24.04").await;
        assert_eq!(st, StatusCode::ACCEPTED);
        task_status(&app, &id).await;
        assert_eq!(format("ubuntu-24.04").await.as_deref(), Some("qcow2"));
        assert_eq!(post("ubuntu-24.04").await.0, StatusCode::CONFLICT);
        assert_eq!(post("otra").await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn upload_lists_the_iso_and_rejects_bad_requests() {
        let app = TestApp::new().await;
        let (st, v) = put(&app, "alpine.iso", vec![1; 100]).await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(
            (v["name"].as_str(), v["format"].as_str()),
            (Some("alpine.iso"), Some("iso"))
        );
        assert_eq!(v["in_use"], false);
        let (_, list) = app.call("GET", "/api/images", None).await;
        assert!(
            list.as_array()
                .unwrap()
                .iter()
                .any(|i| i["name"] == "alpine.iso" && i["format"] == "iso")
        );

        // el nombre no puede salirse del directorio ni faltarle la extensión
        for bad in ["a.txt", ".x.iso"] {
            let (st, _) = put(&app, bad, vec![1]).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
        }
        let (st, _) = put(&app, "..%2Fa.iso", vec![1]).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, _) = put(&app, "alpine.iso", vec![1]).await;
        assert_eq!(st, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn too_big_uploads_are_413_without_reading_the_body() {
        let mut app = TestApp::new().await;
        app.state.limits.max_iso_bytes = 10;
        app.router = crate::router(app.state.clone());
        // declarado en Content-Length: el nodo ni se entera
        let req = Request::builder()
            .method("PUT")
            .uri("/api/isos/big.iso")
            .header("authorization", format!("Bearer {TEST_TOKEN}"))
            .header("content-length", "1000")
            .body(Body::from(vec![0u8; 1000]))
            .unwrap();
        let res = app.router.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(app.node.calls().is_empty());
        // sin Content-Length fiable manda el tope del nodo
        let (st, _) = put(&app, "big2.iso", vec![0; 11]).await;
        assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn download_runs_as_a_task_and_validates_the_request() {
        let app = TestApp::new().await;
        let url = "https://example.com/dist/alpine-virt.iso";
        let (st, v) = app
            .call("POST", "/api/isos/download", Some(json!({"url": url})))
            .await;
        assert_eq!(st, StatusCode::ACCEPTED);
        let task = task_status(&app, v["task_id"].as_str().unwrap()).await;
        assert_eq!(
            (task["status"].as_str(), task["kind"].as_str()),
            (Some("succeeded"), Some("iso_download"))
        );
        let (_, list) = app.call("GET", "/api/images", None).await;
        assert!(
            list.as_array()
                .unwrap()
                .iter()
                .any(|i| i["name"] == "alpine-virt.iso")
        );
        // ya existe
        let (st, _) = app
            .call("POST", "/api/isos/download", Some(json!({"url": url})))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);

        for bad in [
            json!({"url": "ftp://example.com/a.iso"}),
            json!({"url": "file:///etc/passwd"}),
            json!({"url": "http://u:p@example.com/a.iso"}),
            json!({"url": "http://10.0.0.1/a.iso"}),
            json!({"url": "https://example.com/"}),
            json!({"url": "https://example.com/a.iso", "sha256": "abc"}),
            json!({"url": "https://example.com/a", "name": "../x.iso"}),
        ] {
            let (st, _) = app
                .call("POST", "/api/isos/download", Some(bad.clone()))
                .await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
        }
        // con el permiso, las redes privadas se admiten
        let mut app = app;
        app.state.limits.allow_private_downloads = true;
        app.router = crate::router(app.state.clone());
        let (st, _) = app
            .call(
                "POST",
                "/api/isos/download",
                Some(json!({"url": "http://10.0.0.1/p.iso"})),
            )
            .await;
        assert_eq!(st, StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn failed_download_ends_failed() {
        let app = TestApp::new().await;
        app.node
            .fail_download
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let (_, v) = app
            .call(
                "POST",
                "/api/isos/download",
                Some(json!({"url": "https://example.com/a.iso"})),
            )
            .await;
        let task = task_status(&app, v["task_id"].as_str().unwrap()).await;
        assert_eq!(task["status"], "failed");
    }

    #[tokio::test]
    async fn delete_is_refused_while_an_instance_uses_the_image() {
        let app = TestApp::new().await;
        let body = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        app.call("POST", "/api/instances", Some(body)).await;
        let (st, _) = app.call("DELETE", "/api/images/debian-13", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (_, list) = app.call("GET", "/api/images", None).await;
        assert_eq!(list[0]["in_use"], true);

        put(&app, "otra.iso", vec![1]).await;
        let (st, _) = app.call("DELETE", "/api/images/otra.iso", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, _) = app.call("DELETE", "/api/images/otra.iso", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert!(app.node.calls().contains(&"delete_image".to_owned()));
    }

    #[tokio::test]
    async fn copy_sends_the_image_to_another_node_and_lists_where_it_is() {
        let app = TestApp::new().await;
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        put(&app, "alpine.iso", b"CD001".to_vec()).await;
        let app = &app;
        let copy = |image: &'static str, node: &'static str| async move {
            let path = format!("/api/images/{image}/copy");
            app.call("POST", &path, Some(json!({"node": node}))).await
        };
        assert_eq!(copy("nada", "n2").await.0, StatusCode::NOT_FOUND);
        assert_eq!(copy("debian-13", "nada").await.0, StatusCode::NOT_FOUND);
        assert_eq!(copy("debian-13", "local").await.0, StatusCode::CONFLICT);

        for image in ["debian-13", "alpine.iso"] {
            let (st, v) = copy(image, "n2").await;
            assert_eq!(st, StatusCode::ACCEPTED, "{v}");
            let task = task_status(app, v["task_id"].as_str().unwrap()).await;
            assert_eq!(
                (task["status"].as_str(), task["kind"].as_str()),
                (Some("succeeded"), Some("image_copy")),
                "{task}"
            );
        }
        let calls = other.calls();
        assert!(
            calls.contains(&"import_disk".to_owned()),
            "qcow2: importada"
        );
        assert!(calls.contains(&"store_iso".to_owned()), "ISO: guardada");
        assert_eq!(copy("debian-13", "n2").await.0, StatusCode::CONFLICT);

        let (_, list) = app.call("GET", "/api/images", None).await;
        let nodes: Vec<_> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["nodes"].clone())
            .collect();
        assert!(nodes.iter().all(|n| *n == json!(["local", "n2"])), "{list}");

        // Al borrarla no queda en ningún nodo.
        let (st, _) = app.call("DELETE", "/api/images/alpine.iso", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let left = other.images.lock().unwrap().clone();
        assert!(left.iter().all(|i| i.name != "alpine.iso"), "{left:?}");
    }
}
