//! Contenedores Linux: alta y plantillas (docs/fase65-plan.md). Lo demás es común con las VMs (`instances`).

use axum::Json;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use nidal_common::{
    CONTAINER_SUFFIX, CreateContainerRequest, CreateInstanceRequest, Instance, is_container_image,
    validate_container,
};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::images::{exists, field, image_error, start_download};
use super::instances::{NewContainer, create};
use super::tasks::TaskRef;
use crate::AppState;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;
use crate::{reconcile, tasks};

const DEFAULT_DISK_GB: u32 = 8;
/// Una plantilla comprimida nunca se acerca a esto.
const MAX_TEMPLATE_BYTES: u64 = 4 << 30;

pub fn routes() -> OpenApiRouter<AppState> {
    let upload = OpenApiRouter::new()
        .routes(routes!(upload_template))
        .layer(DefaultBodyLimit::disable());
    OpenApiRouter::new()
        .routes(routes!(create_container))
        .routes(routes!(list_templates))
        .routes(routes!(download_template))
        .merge(upload)
}

/// Resumen de una contraseña como los de `/etc/shadow`. La contraseña va por la entrada estándar.
async fn hash_password(password: &str) -> Result<String, ApiError> {
    let fail = |e: String| ApiError::Internal(format!("openssl: {e}"));
    let mut child = tokio::process::Command::new("openssl")
        .args(["passwd", "-6", "-stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| fail(e.to_string()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let line = format!("{password}\n");
        let sent = stdin.write_all(line.as_bytes()).await;
        sent.map_err(|e| fail(e.to_string()))?;
    }
    let out = child.wait_with_output().await;
    let out = out.map_err(|e| fail(e.to_string()))?;
    let hash = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !out.status.success() || !hash.starts_with("$6$") {
        return Err(fail("no dio el resumen de la contraseña".into()));
    }
    Ok(hash)
}

/// Crea un contenedor. Aísla menos que una VM: comparte el núcleo del nodo.
#[utoipa::path(post, path = "/api/containers", request_body = CreateContainerRequest, responses(
    (status = 201, body = Instance),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta VM.Allocate"),
    (status = 404, description = "La plantilla o el almacén no existen"),
    (status = 409, description = "Nombre o número en uso, sin IPs libres o sin memoria en el nodo"),
))]
async fn create_container(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<CreateContainerRequest>,
) -> Result<(StatusCode, Json<Instance>), ApiError> {
    u.require(Priv::VmAllocate, None)?;
    validate_container(&req).map_err(ApiError::Validation)?;
    let root_hash = match &req.password {
        Some(p) => Some(hash_password(p).await?),
        None => None,
    };
    let base = CreateInstanceRequest {
        name: req.name,
        image: req.template,
        vcpus: req.vcpus,
        memory_mb: req.memory_mb,
        disk_gb: Some(req.disk_gb.unwrap_or(DEFAULT_DISK_GB)),
        ssh_keys: req.ssh_keys,
        network: req.network,
        ip: req.ip,
        gateway: req.gateway,
        autostart: req.autostart,
        node: req.node,
        store: req.store,
        start: req.start,
        start_order: req.start_order,
        tags: req.tags,
        number: req.number,
        firmware: None,
        user: Some("root".into()),
        extra_iso: None,
        disk_bus: None,
        nic_model: None,
        cpu: None,
        tpm: false,
        secure_boot: false,
        guest_agent: Some(false),
        ha: false,
        data_disks: vec![],
        extra_nics: vec![],
        rtc_local: false,
        shutdown_timeout: None,
    };
    let new = NewContainer {
        config: req.config,
        root_hash,
    };
    create(&s, &u, base, Some(new)).await
}

/// Nombre que tendrá la imagen, título y dónde está en el índice público. `*` es la última versión.
const TEMPLATES: [(&str, &str, &str); 4] = [
    ("debian-13.ct", "Debian 13", "lxc:debian:trixie"),
    ("ubuntu-26.04.ct", "Ubuntu 26.04 LTS", "lxc:ubuntu:resolute"),
    ("ubuntu-24.04.ct", "Ubuntu 24.04 LTS", "lxc:ubuntu:noble"),
    ("alpine.ct", "Alpine Linux", "lxc:alpine:*"),
];

#[derive(Serialize, ToSchema)]
struct ContainerTemplate {
    /// También el nombre que tendrá la imagen.
    name: String,
    title: String,
    /// ¿Está ya descargada?
    present: bool,
}

/// Plantillas que se pueden bajar con `POST /api/container-templates/{name}`.
#[utoipa::path(get, path = "/api/container-templates", responses(
    (status = 200, body = Vec<ContainerTemplate>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Audit"),
))]
async fn list_templates(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<ContainerTemplate>>, ApiError> {
    u.require(Priv::DatastoreAudit, None)?;
    let mut all = vec![];
    for (name, title, _) in TEMPLATES {
        all.push(ContainerTemplate {
            name: name.into(),
            title: title.into(),
            present: exists(&s, name).await?,
        });
    }
    Ok(Json(all))
}

/// Descarga la última construcción de una de ellas, comprueba su SHA-256 y la prepara.
#[utoipa::path(post, path = "/api/container-templates/{name}", params(("name" = String, Path, description = "De `GET /api/container-templates`")), responses(
    (status = 202, body = TaskRef, description = "Tarea `image_download` en curso"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Datastore.Allocate"),
    (status = 404, description = "No está en la lista"),
    (status = 409, description = "Ya existe"),
))]
async fn download_template(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    let found = TEMPLATES.iter().find(|t| t.0 == name);
    let (_, _, from) =
        found.ok_or_else(|| ApiError::NotFound(format!("{name} no está en la lista")))?;
    start_download(&s, &u, (*from).into(), name, None, None).await
}

/// Sube una plantilla propia: el sistema de ficheros de un contenedor en un `.tar.xz` o `.tar.gz`.
#[utoipa::path(put, path = "/api/container-templates/{name}",
    params(("name" = String, Path, description = "Nombre de la plantilla; debe acabar en .ct")),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses(
        (status = 202, body = TaskRef, description = "Tarea `disk_import`: la extrae en un disco"),
        (status = 400, description = "Nombre no válido, o no es un .tar.xz ni un .tar.gz"),
        (status = 401, description = "Sin credenciales"),
        (status = 403, description = "Falta Datastore.Allocate"),
        (status = 409, description = "Ya existe"),
        (status = 413, description = "Supera el tamaño máximo"),
))]
async fn upload_template(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
    body: Body,
) -> Result<(StatusCode, Json<TaskRef>), ApiError> {
    u.require(Priv::DatastoreAllocate, None)?;
    if !is_container_image(&name) || name == CONTAINER_SUFFIX {
        return Err(field(
            "name",
            "el nombre debe acabar en .ct (letras, números, . _ -)",
        ));
    }
    if exists(&s, &name).await? {
        return Err(ApiError::Conflict(format!("la plantilla {name} ya existe")));
    }
    let mut reader =
        tokio_util::io::StreamReader::new(body.into_data_stream().map_err(std::io::Error::other));
    // Un disco ya hecho no: montarlo daría al que lo hizo una entrada al núcleo del equipo.
    let mut head = vec![];
    let read = (&mut reader).take(6).read_to_end(&mut head).await;
    read.map_err(|e| ApiError::Internal(e.to_string()))?;
    if head != b"\xfd7zXZ\0" && !head.starts_with(b"\x1f\x8b") {
        return Err(field("body", "no es un .tar.xz ni un .tar.gz"));
    }
    let data = std::io::Cursor::new(head).chain(reader);
    let token = s
        .node
        .stage_import(Box::new(data), MAX_TEMPLATE_BYTES)
        .await
        .map_err(image_error)?;
    let (state, target) = (s.clone(), name.clone());
    let id = tasks::spawn(
        &s,
        Some(&u.user_id),
        "disk_import",
        Some(&name),
        move |progress| {
            Box::pin(async move {
                state.node.import_disk(token, &target, progress).await?;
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

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use nidal_common::{ImageFormat, ImageInfo};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use crate::reconcile;
    use crate::testutil::{TEST_KEY, TEST_TOKEN, TestApp};

    async fn app() -> TestApp {
        let app = TestApp::new().await;
        app.node.images.lock().unwrap().push(ImageInfo {
            name: "debian-13.ct".into(),
            path: "/x/debian-13.ct.qcow2".into(),
            size_bytes: 1 << 30,
            format: ImageFormat::Container,
        });
        reconcile::sync_images(&app.state).await.unwrap();
        app
    }

    fn body() -> Value {
        json!({"name": "web", "template": "debian-13.ct", "vcpus": 1, "memory_mb": 128, "password": "secreta-1"})
    }

    #[tokio::test]
    async fn a_container_shares_the_numbers_and_the_list_of_the_vms() {
        let app = app().await;
        let vm = json!({"name": "vm", "image": "debian-13", "vcpus": 1, "memory_mb": 1024, "ssh_keys": [TEST_KEY]});
        let (st, vm) = app.call("POST", "/api/instances", Some(vm)).await;
        assert_eq!((st, vm["container"].is_null()), (StatusCode::CREATED, true));
        let (st, ct) = app.call("POST", "/api/containers", Some(body())).await;
        assert_eq!(st, StatusCode::CREATED, "{ct}");
        assert_eq!(ct["number"].as_u64(), vm["number"].as_u64().map(|n| n + 1));
        assert_eq!(ct["container"]["swap_mb"], 512);
        assert_eq!(
            (&ct["observed_state"], &ct["disk_gb"]),
            (&json!("running"), &json!(8))
        );
        // La contraseña no llega ni en claro ni se queda en la base de datos.
        assert!(
            app.node
                .calls()
                .contains(&"create_container $6$".to_owned())
        );
        let row: String = sqlx::query_scalar(
            "SELECT container || ssh_keys || cloud_user || notes FROM instances WHERE name = 'web'",
        )
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
        assert!(!row.contains("$6$") && !row.contains("secreta"), "{row}");
        let (_, all) = app.call("GET", "/api/instances", None).await;
        assert_eq!(all.as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn templates_and_vm_images_do_not_mix() {
        let app = app().await;
        let mut bad = body();
        bad["template"] = json!("debian-13");
        let (st, e) = app.call("POST", "/api/containers", Some(bad)).await;
        assert_eq!(
            (st, &e["fields"][0]["field"]),
            (StatusCode::BAD_REQUEST, &json!("template"))
        );
        let vm =
            json!({"image": "debian-13.ct", "vcpus": 1, "memory_mb": 1024, "ssh_keys": [TEST_KEY]});
        let (st, _) = app.call("POST", "/api/instances", Some(vm)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        for (field, value, on) in [
            ("password", json!(null), "password"),
            ("password", json!("a\nroot::0"), "password"),
            ("memory_mb", json!(32), "memory_mb"),
            ("config", json!({"ip6": "fd00::5"}), "ip6"),
            ("config", json!({"dns": ["x; rm"]}), "dns"),
            ("config", json!({"gateway6": "fd00::1"}), "gateway6"),
        ] {
            let mut b = body();
            b[field] = value;
            let (st, e) = app.call("POST", "/api/containers", Some(b)).await;
            assert_eq!(
                (st, &e["fields"][0]["field"]),
                (StatusCode::BAD_REQUEST, &json!(on))
            );
        }
        // Un disco hecho por una VM no puede acabar como plantilla: ni importado ni guardado.
        let vm = json!({"name": "vm", "image": "debian-13", "vcpus": 1, "memory_mb": 1024, "ssh_keys": [TEST_KEY], "start": false});
        app.call("POST", "/api/instances", Some(vm)).await;
        let save = json!({"name": "x.ct"});
        let (st, _) = app
            .call("POST", "/api/instances/vm/save-image", Some(save))
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, _) = app
            .call("PUT", "/api/images/import/x.ct", Some(json!({})))
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn what_a_container_cannot_do_yet_says_so() {
        let app = app().await;
        app.call("POST", "/api/containers", Some(body())).await;
        for (method, path, b) in [
            ("POST", "snapshots", json!({"name": "a", "ram": true})),
            ("POST", "disks/1/give", json!({"to": "web"})),
            ("POST", "nics", json!({"network": "default"})),
            ("POST", "pause", json!(null)),
            ("POST", "hibernate", json!(null)),
            ("PUT", "cdroms/0", json!({"iso": null})),
        ] {
            let (st, e) = app
                .call(method, &format!("/api/instances/web/{path}"), Some(b))
                .await;
            assert_eq!(st, StatusCode::CONFLICT, "{path}: {e}");
            assert!(e["error"].to_string().contains("contenedor"), "{path}: {e}");
        }
        for b in [json!({"tpm": true}), json!({"usb": ["1-1"]})] {
            let (st, _) = app.call("PATCH", "/api/instances/web", Some(b)).await;
            assert_eq!(st, StatusCode::CONFLICT);
        }
    }

    async fn done(app: &TestApp, task: &Value) -> Value {
        let id = task["task_id"].as_str().unwrap_or_else(|| panic!("{task}"));
        for _ in 0..200 {
            let (_, t) = app.call("GET", &format!("/api/tasks/{id}"), None).await;
            if t["finished_at"].is_number() {
                return t;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("tarea sin acabar");
    }

    #[tokio::test]
    async fn its_data_is_copied_and_comes_back_as_a_container() {
        let app = app().await;
        let mut b = body();
        b["config"] = json!({"swap_mb": 7});
        app.call("POST", "/api/containers", Some(b)).await;
        let snap = json!({"name": "a"});
        let (st, _) = app
            .call("POST", "/api/instances/web/snapshots", Some(snap))
            .await;
        assert_eq!(st, StatusCode::CREATED);
        let (st, t) = app
            .call("POST", "/api/instances/web/backup", Some(json!({})))
            .await;
        assert_eq!(st, StatusCode::ACCEPTED, "{t}");
        assert_eq!(done(&app, &t).await["status"], "succeeded");
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let id = list[0]["id"].as_str().unwrap();
        // Encendido, lo que pide que se apague lo llama por su nombre.
        for path in [
            format!("/api/backups/{id}/restore"),
            "/api/instances/web/snapshots/a/revert".into(),
        ] {
            let (st, e) = app.call("POST", &path, None).await;
            assert_eq!(st, StatusCode::CONFLICT, "{path}");
            assert!(e.to_string().contains("apaga el contenedor"), "{path}: {e}");
        }
        let image = json!({"name": "robada"});
        let (st, _) = app
            .call("POST", &format!("/api/backups/{id}/image"), Some(image))
            .await;
        assert_eq!(st, StatusCode::CONFLICT, "no se convierte en VM");
        let (st, t) = app
            .call(
                "POST",
                &format!("/api/backups/{id}/instance"),
                Some(json!({"name": "vuelta"})),
            )
            .await;
        assert_eq!(st, StatusCode::ACCEPTED, "{t}");
        done(&app, &t).await;
        let (st, t) = app
            .call(
                "POST",
                "/api/instances/web/clone",
                Some(json!({"name": "clon"})),
            )
            .await;
        assert_eq!(st, StatusCode::ACCEPTED, "{t}");
        done(&app, &t).await;
        for name in ["vuelta", "clon"] {
            let (_, ct) = app
                .call("GET", &format!("/api/instances/{name}"), None)
                .await;
            assert_eq!(ct["container"]["swap_mb"], 7, "{name}: {ct}");
        }
        // Su plantilla se llama como las plantillas.
        app.call("POST", "/api/instances/web/stop", None).await;
        for (name, code) in [
            ("mia", StatusCode::BAD_REQUEST),
            ("mia.ct", StatusCode::ACCEPTED),
        ] {
            let save = json!({"name": name});
            let (st, _) = app
                .call("POST", "/api/instances/web/save-image", Some(save))
                .await;
            assert_eq!(st, code);
        }
    }

    #[tokio::test]
    async fn a_running_one_moves_by_stopping_and_starting() {
        let app = app().await;
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        let nodes = &app.state.nodes;
        nodes.write().unwrap().insert("n2".into(), other.clone());
        sqlx::query(
            "INSERT INTO nodes (id, name, url, created_at) VALUES ('n2', 'n2', 'https://n2', 0)",
        )
        .execute(&app.pool)
        .await
        .unwrap();
        app.call("POST", "/api/containers", Some(body())).await;
        let go = async |online: bool| {
            let b = json!({"node": "n2", "online": online});
            app.call("POST", "/api/instances/web/migrate", Some(b))
                .await
        };
        assert_eq!(
            go(true).await.0,
            StatusCode::CONFLICT,
            "le falta la plantilla"
        );
        let image = app.node.images.lock().unwrap().last().unwrap().clone();
        other.images.lock().unwrap().push(image);
        assert_eq!(go(false).await.0, StatusCode::CONFLICT, "encendido");
        let (st, t) = go(true).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{t}");
        let t = done(&app, &t).await;
        assert_eq!(t["status"], "succeeded", "{t}");
        let (_, ct) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(
            (&ct["node"], &ct["observed_state"]),
            (&json!("n2"), &json!("running"))
        );
        assert_eq!(ct["desired_state"], "running");
        assert!(other.calls().contains(&"start".to_owned()));
        // Llega, pero no enciende: la tarea lo dice y consta donde está.
        app.node
            .fail_start
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let back = json!({"node": "local", "online": true});
        let (_, t) = app
            .call("POST", "/api/instances/web/migrate", Some(back))
            .await;
        let t = done(&app, &t).await;
        assert!(
            t["error"].to_string().contains("ya está en el otro nodo"),
            "{t}"
        );
        let (_, ct) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(ct["node"], "local");
    }

    #[tokio::test]
    async fn more_disks_go_in_a_folder_of_their_own() {
        let app = app().await;
        let mut b = body();
        b["start"] = json!(false);
        app.call("POST", "/api/containers", Some(b)).await;
        let add = async |b: Value| app.call("POST", "/api/instances/web/disks", Some(b)).await;
        for mount in [
            "",
            "/",
            "/etc",
            "/usr/lib",
            "/a/../etc",
            "/con espacio",
            "/x\n",
        ] {
            let (st, _) = add(json!({"size_gb": 1, "mount": mount})).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{mount}");
        }
        assert_eq!(add(json!({"size_gb": 1})).await.0, StatusCode::BAD_REQUEST);
        let (st, d) = add(json!({"size_gb": 1, "mount": "/srv/datos", "read_only": true})).await;
        assert_eq!(
            (st, &d["options"]["mount"]),
            (StatusCode::CREATED, &json!("/srv/datos")),
            "{d}"
        );
        assert!(app.node.calls().contains(&"format_data_disk 1".to_owned()));
        let (st, _) = add(json!({"size_gb": 1, "mount": "/srv/datos"})).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "carpeta repetida");
        app.call("POST", "/api/instances/web/start", None).await;
        let (st, _) = add(json!({"size_gb": 1, "mount": "/srv/b"})).await;
        assert_eq!(st, StatusCode::CONFLICT, "en marcha no");
        // En una VM no hay carpeta.
        let vm = json!({"name": "vm", "image": "debian-13", "vcpus": 1, "memory_mb": 1024, "ssh_keys": [TEST_KEY], "start": false});
        app.call("POST", "/api/instances", Some(vm)).await;
        let b = json!({"size_gb": 1, "mount": "/srv/b"});
        let (st, _) = app.call("POST", "/api/instances/vm/disks", Some(b)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn resources_change_both_ways_while_running() {
        let app = app().await;
        app.call("POST", "/api/containers", Some(body())).await;
        let b =
            json!({"memory_mb": 64, "vcpus": 2, "container": {"swap_mb": 0, "dns": ["1.1.1.1"]}});
        let (st, ct) = app.call("PATCH", "/api/instances/web", Some(b)).await;
        assert_eq!(st, StatusCode::OK, "{ct}");
        assert_eq!(
            (&ct["memory_mb"], &ct["booted_memory_mb"]),
            (&json!(64), &json!(64))
        );
        assert_eq!(
            (&ct["container"]["swap_mb"], &ct["container"]["dns"][0]),
            (&json!(0), &json!("1.1.1.1"))
        );
        let live = || app.node.live_resize.lock().unwrap().clone().unwrap();
        assert_eq!((live().vcpus, live().memory_mb), (Some(2), Some(64)));
        let b = json!({"container": {"swap_mb": 256}});
        app.call("PATCH", "/api/instances/web", Some(b)).await;
        assert_eq!(live().swap_mb, Some(256));
        let (st, _) = app
            .call("PATCH", "/api/instances/web", Some(json!({"disk_gb": 20})))
            .await;
        assert_eq!(st, StatusCode::CONFLICT, "encendido no crece");
        app.call("POST", "/api/instances/web/stop", None).await;
        let (st, ct) = app
            .call("PATCH", "/api/instances/web", Some(json!({"disk_gb": 20})))
            .await;
        assert_eq!((st, &ct["disk_gb"]), (StatusCode::OK, &json!(20)));
        // Una VM sigue con su mínimo, y sin lo de los contenedores.
        let vm = json!({"name": "vm", "image": "debian-13", "vcpus": 1, "memory_mb": 1024, "ssh_keys": [TEST_KEY], "start": false});
        app.call("POST", "/api/instances", Some(vm)).await;
        for b in [json!({"memory_mb": 128}), json!({"container": {}})] {
            let (st, _) = app.call("PATCH", "/api/instances/vm", Some(b)).await;
            assert_eq!(st, StatusCode::BAD_REQUEST);
        }
    }

    #[tokio::test]
    async fn an_uploaded_disk_is_not_a_template() {
        let app = app().await;
        for (data, st) in [
            (&b"QFI\xfb0000"[..], StatusCode::BAD_REQUEST),
            (b"", StatusCode::BAD_REQUEST),
            (b"\x1f\x8b0000000", StatusCode::ACCEPTED),
        ] {
            let req = Request::put("/api/container-templates/mia.ct")
                .header("authorization", format!("Bearer {TEST_TOKEN}"))
                .body(Body::from(data.to_vec()))
                .unwrap();
            let res = app.router.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), st);
        }
    }
}
