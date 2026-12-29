//! Destinos de los avisos (docs/fase52-plan.md): webhooks y servidores Gotify, además del webhook de
//! `NIDAL_NOTIFY_WEBHOOK`. Cada aviso va a todos los activos.

use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::FieldError;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use tracing::error;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_targets, create_target))
        .routes(routes!(update_target, delete_target))
        .routes(routes!(test_target))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
enum TargetKind {
    /// POST con el aviso en JSON.
    Webhook,
    Gotify,
}

/// De qué trata un aviso.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Topic {
    /// Copias que fallan, al hacerlas, comprobarlas o restaurarlas.
    Backups,
    /// Las demás tareas que fallan.
    Tasks,
    /// Nodos que no responden o vuelven, y sus watchdogs.
    Nodes,
    /// Poco disco o poca memoria, y cuando se arregla.
    Space,
}

impl Topic {
    fn of(body: &Value) -> Topic {
        let text = |key: &str| body[key].as_str().unwrap_or_default();
        match text("event") {
            "task_failed" => match text("kind") {
                "restore" => Topic::Backups,
                kind if kind.starts_with("backup") => Topic::Backups,
                _ => Topic::Tasks,
            },
            event if event.starts_with("node_") || event.starts_with("watchdog_") => Topic::Nodes,
            _ => Topic::Space,
        }
    }
}

/// Temas elegidos, en JSON en la base de datos.
#[derive(Clone, Serialize, Deserialize)]
struct Topics(Vec<Topic>);

impl TryFrom<Option<String>> for Topics {
    type Error = serde_json::Error;

    fn try_from(json: Option<String>) -> Result<Self, Self::Error> {
        json.map_or_else(|| Ok(Topics(all_topics())), |j| serde_json::from_str(&j))
    }
}

fn all_topics() -> Vec<Topic> {
    vec![Topic::Backups, Topic::Tasks, Topic::Nodes, Topic::Space]
}

/// Lo que hace falta para enviar; no sale nunca de la API.
#[derive(Clone, Serialize, Deserialize)]
struct Config {
    url: String,
    /// De una aplicación de Gotify; vacío en un webhook.
    #[serde(default)]
    token: String,
}

impl TryFrom<String> for Config {
    type Error = serde_json::Error;

    fn try_from(json: String) -> Result<Self, Self::Error> {
        serde_json::from_str(&json)
    }
}

#[derive(sqlx::FromRow)]
struct Target {
    id: String,
    name: String,
    kind: TargetKind,
    #[sqlx(try_from = "String")]
    config: Config,
    comment: String,
    enabled: bool,
    #[sqlx(try_from = "Option<String>")]
    topics: Topics,
}

#[derive(Serialize, ToSchema)]
struct NotifyTarget {
    id: Uuid,
    name: String,
    kind: TargetKind,
    /// De un webhook, solo el servidor: el resto de la URL suele llevar su clave.
    address: String,
    comment: String,
    enabled: bool,
    /// Qué avisos recibe.
    topics: Vec<Topic>,
    /// Es el de `NIDAL_NOTIFY_WEBHOOK`: se cambia en la configuración del servidor.
    fixed: bool,
}

#[derive(Deserialize, ToSchema)]
struct NotifyTargetRequest {
    name: String,
    kind: TargetKind,
    /// Obligatoria al crear; al cambiar, sin ella sigue la que hay.
    url: Option<String>,
    /// Clave de la aplicación en Gotify; igual que `url`.
    token: Option<String>,
    #[serde(default)]
    comment: String,
    #[serde(default = "yes")]
    enabled: bool,
    /// Qué avisos recibe; sin ella, todos.
    #[serde(default = "all_topics")]
    topics: Vec<Topic>,
}

fn yes() -> bool {
    true
}

fn env_target(url: &str) -> Target {
    Target {
        id: Uuid::nil().to_string(),
        name: "NIDAL_NOTIFY_WEBHOOK".into(),
        kind: TargetKind::Webhook,
        config: Config {
            url: url.into(),
            token: String::new(),
        },
        comment: String::new(),
        enabled: true,
        topics: Topics(all_topics()),
    }
}

async fn targets(pool: &SqlitePool, webhook: Option<&str>) -> Result<Vec<Target>, sqlx::Error> {
    let saved: Vec<Target> = sqlx::query_as(
        "SELECT id, name, kind, config, comment, enabled, topics FROM notify_targets ORDER BY name",
    )
    .fetch_all(pool)
    .await?;
    Ok(webhook.map(env_target).into_iter().chain(saved).collect())
}

async fn find(s: &AppState, id: Uuid) -> Result<Target, ApiError> {
    let id = id.to_string();
    let all = targets(&s.pool, s.notify_webhook.as_deref()).await?;
    all.into_iter()
        .find(|t| t.id == id)
        .ok_or_else(|| ApiError::NotFound(format!("no existe el destino {id}")))
}

/// Envía el aviso a todos los destinos activos que quieren los de su tema; un fallo solo queda en el log. `body` lleva al menos
/// `event` y `text`.
pub(crate) async fn broadcast(pool: SqlitePool, webhook: Option<String>, body: Value) {
    let all = match targets(&pool, webhook.as_deref()).await {
        Ok(all) => all,
        Err(e) => {
            // El de la configuración no depende de la base de datos.
            error!("no se pudieron leer los destinos de los avisos: {e}");
            webhook.as_deref().map(env_target).into_iter().collect()
        }
    };
    let topic = Topic::of(&body);
    let wanted = |t: &&Target| t.enabled && t.topics.0.contains(&topic);
    let sends = all.iter().filter(wanted).map(|t| async {
        if let Err(e) = send(t, &body).await {
            error!("no se pudo enviar el aviso a {}: {e:#}", t.name);
        }
    });
    futures_util::future::join_all(sends).await;
}

async fn send(t: &Target, body: &Value) -> anyhow::Result<()> {
    let http = reqwest::Client::new();
    let req = match t.kind {
        TargetKind::Webhook => http.post(&t.config.url).json(body),
        TargetKind::Gotify => {
            let event = body["event"].as_str().unwrap_or_default();
            // En la aplicación de Gotify, a partir de 8 suena aunque el móvil no se esté usando.
            let good = event == "test" || event == "node_up" || event.ends_with("_ok");
            http.post(format!("{}/message", t.config.url.trim_end_matches('/')))
                .header("X-Gotify-Key", &t.config.token)
                .json(&json!({
                    "title": "Nidal",
                    "message": body["text"],
                    "priority": if good { 4 } else { 8 },
                }))
        }
    };
    let sent = req.timeout(Duration::from_secs(10)).send().await;
    // Sin la URL, que puede llevar la clave.
    sent.and_then(reqwest::Response::error_for_status)
        .map_err(reqwest::Error::without_url)?;
    Ok(())
}

fn view(t: Target) -> Result<NotifyTarget, ApiError> {
    let address = match t.kind {
        TargetKind::Gotify => t.config.url,
        TargetKind::Webhook => Url::parse(&t.config.url)
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default(),
    };
    let id = Uuid::parse_str(&t.id).map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(NotifyTarget {
        id,
        name: t.name,
        kind: t.kind,
        address,
        comment: t.comment,
        enabled: t.enabled,
        topics: t.topics.0,
        fixed: id.is_nil(),
    })
}

/// Comprueba la petición y devuelve lo que se guarda; `old` es lo que había, si se está cambiando.
fn config(req: &NotifyTargetRequest, old: Option<Config>) -> Result<Config, ApiError> {
    let given = |new: &Option<String>, old: Option<&String>| {
        let new = new.as_deref().map(str::trim).filter(|v| !v.is_empty());
        new.or(old.map(String::as_str))
            .unwrap_or_default()
            .to_owned()
    };
    let c = Config {
        url: given(&req.url, old.as_ref().map(|o| &o.url)),
        token: match req.kind {
            TargetKind::Gotify => given(&req.token, old.as_ref().map(|o| &o.token)),
            TargetKind::Webhook => String::new(),
        },
    };
    let mut errs = vec![];
    let mut bad = |field, message: &str| {
        errs.push(FieldError {
            field,
            message: message.into(),
        })
    };
    if req.name.trim().is_empty() || req.name.chars().count() > 64 {
        bad("name", "de 1 a 64 caracteres");
    }
    if req.comment.chars().count() > 200 {
        bad("comment", "200 caracteres como mucho");
    }
    if req.topics.is_empty() {
        bad("topics", "elige al menos uno, o desactiva el destino");
    }
    let url = Url::parse(&c.url).ok();
    if !url.is_some_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host()) {
        bad("url", "una dirección http:// o https://");
    }
    let ascii = c.token.chars().all(|c| c.is_ascii_graphic());
    if req.kind == TargetKind::Gotify && (c.token.is_empty() || !ascii) {
        bad("token", "la clave de una aplicación de Gotify");
    }
    if errs.is_empty() {
        Ok(c)
    } else {
        Err(ApiError::Validation(errs))
    }
}

fn name_conflict(e: sqlx::Error) -> ApiError {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            ApiError::Conflict("ya hay un destino con ese nombre".into())
        }
        _ => e.into(),
    }
}

fn to_json(c: &impl Serialize) -> Result<String, ApiError> {
    serde_json::to_string(c).map_err(|e| ApiError::Internal(e.to_string()))
}

#[utoipa::path(get, path = "/api/notify-targets", responses(
    (status = 200, body = Vec<NotifyTarget>, description = "Sin las claves"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn list_targets(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<NotifyTarget>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    let all = targets(&s.pool, s.notify_webhook.as_deref()).await?;
    Ok(Json(all.into_iter().map(view).collect::<Result<_, _>>()?))
}

#[utoipa::path(post, path = "/api/notify-targets", request_body = NotifyTargetRequest, responses(
    (status = 201, body = NotifyTarget),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 409, description = "Ya hay uno con ese nombre"),
))]
async fn create_target(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<NotifyTargetRequest>,
) -> Result<(StatusCode, Json<NotifyTarget>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let config = config(&req, None)?;
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO notify_targets (id, name, kind, config, comment, enabled, topics, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id.to_string())
    .bind(req.name.trim())
    .bind(req.kind)
    .bind(to_json(&config)?)
    .bind(req.comment.trim())
    .bind(req.enabled)
    .bind(to_json(&req.topics)?)
    .bind(now())
    .execute(&s.pool)
    .await
    .map_err(name_conflict)?;
    Ok((StatusCode::CREATED, Json(view(find(&s, id).await?)?)))
}

#[utoipa::path(put, path = "/api/notify-targets/{id}", params(("id" = Uuid, Path, description = "Destino")),
    request_body = NotifyTargetRequest, responses(
    (status = 200, body = NotifyTarget),
    (status = 400, description = "Datos no válidos, o se pide otro tipo"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Ya hay otro con ese nombre, o es el de la configuración"),
))]
async fn update_target(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<NotifyTargetRequest>,
) -> Result<Json<NotifyTarget>, ApiError> {
    u.require(Priv::SysModify, None)?;
    let old = find(&s, id).await?;
    check_not_fixed(id)?;
    // Con otro tipo, la clave guardada acabaría en otro servicio.
    if old.kind != req.kind {
        return Err(ApiError::Validation(vec![FieldError {
            field: "kind",
            message: "el tipo no se cambia: crea otro destino".into(),
        }]));
    }
    let config = config(&req, Some(old.config))?;
    sqlx::query(
        "UPDATE notify_targets SET name = ?, config = ?, comment = ?, enabled = ?, topics = ? WHERE id = ?",
    )
    .bind(req.name.trim())
    .bind(to_json(&config)?)
    .bind(req.comment.trim())
    .bind(req.enabled)
    .bind(to_json(&req.topics)?)
    .bind(id.to_string())
    .execute(&s.pool)
    .await
    .map_err(name_conflict)?;
    Ok(Json(view(find(&s, id).await?)?))
}

fn check_not_fixed(id: Uuid) -> Result<(), ApiError> {
    if !id.is_nil() {
        return Ok(());
    }
    Err(ApiError::Conflict(
        "este destino se cambia en la configuración del servidor (NIDAL_NOTIFY_WEBHOOK)".into(),
    ))
}

#[utoipa::path(delete, path = "/api/notify-targets/{id}", params(("id" = Uuid, Path, description = "Destino")), responses(
    (status = 204, description = "Quitado"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Es el de la configuración"),
))]
async fn delete_target(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    find(&s, id).await?;
    check_not_fixed(id)?;
    sqlx::query("DELETE FROM notify_targets WHERE id = ?")
        .bind(id.to_string())
        .execute(&s.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/notify-targets/{id}/test", params(("id" = Uuid, Path, description = "Destino")), responses(
    (status = 204, description = "Lo ha aceptado, aunque esté desactivado"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "No se pudo enviar, y por qué"),
))]
async fn test_target(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let t = find(&s, id).await?;
    let body = json!({"event": "test", "text": "Nidal: aviso de prueba"});
    send(&t, &body)
        .await
        .map_err(|e| ApiError::Conflict(format!("no se pudo enviar a {}: {e:#}", t.name)))?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{TestApp, webhook};

    #[test]
    fn every_notice_has_its_topic() {
        for (body, want) in [
            (
                json!({"event": "task_failed", "kind": "backup_job"}),
                Topic::Backups,
            ),
            (
                json!({"event": "task_failed", "kind": "restore"}),
                Topic::Backups,
            ),
            (
                json!({"event": "task_failed", "kind": "vm_clone"}),
                Topic::Tasks,
            ),
            (json!({"event": "node_up"}), Topic::Nodes),
            (json!({"event": "watchdog_failed"}), Topic::Nodes),
            (json!({"event": "pool_low"}), Topic::Space),
            (json!({"event": "memory_ok"}), Topic::Space),
        ] {
            assert_eq!(Topic::of(&body), want, "{body}");
        }
    }

    /// Un destino solo recibe los temas que tiene elegidos; los de antes de la v0.52.1, todos.
    #[tokio::test]
    async fn a_target_gets_only_its_topics() {
        let (url, mut hook) = webhook().await;
        let app = TestApp::new().await;
        let body = |topics: Value| {
            Some(json!({"name": "x", "kind": "webhook", "url": url, "topics": topics}))
        };
        let api = "/api/notify-targets";
        let (st, v) = app.call("POST", api, body(json!([]))).await;
        assert_eq!(
            (st, &v["fields"][0]["field"]),
            (StatusCode::BAD_REQUEST, &json!("topics"))
        );
        let (_, v) = app.call("POST", api, body(json!(["nodes"]))).await;
        assert_eq!(v["topics"], json!(["nodes"]));
        let send =
            |event: &str| broadcast(app.pool.clone(), None, json!({"event": event, "text": ""}));
        send("disk_low").await;
        send("node_down").await;
        assert_eq!(hook.recv().await.unwrap()["event"], "node_down");
        sqlx::query("UPDATE notify_targets SET topics = NULL")
            .execute(&app.pool)
            .await
            .unwrap();
        send("disk_low").await;
        assert_eq!(hook.recv().await.unwrap()["event"], "disk_low");
        let (_, list) = app.call("GET", api, None).await;
        assert_eq!(list[0]["topics"].as_array().unwrap().len(), 4);
    }

    /// Avisos llegan a todos los destinos activos, y las claves no salen por la API.
    #[tokio::test]
    async fn every_enabled_target_gets_the_notice() {
        let (url, mut hook) = webhook().await;
        let (tx, mut gotify) = tokio::sync::mpsc::channel(8);
        let route = axum::routing::post(
            move |h: axum::http::HeaderMap, Json(v): Json<Value>| async move {
                if h.get("x-gotify-key").is_none_or(|k| k != "clave-app") {
                    return StatusCode::UNAUTHORIZED;
                }
                tx.send(v).await.ok();
                StatusCode::OK
            },
        );
        let server = axum::Router::new().route("/avisos/message", route);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/avisos/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, server).await });

        let mut app = TestApp::new().await;
        app.state.notify_webhook = Some(url.clone());
        app.router = crate::router(app.state.clone());
        let api = "/api/notify-targets";
        for (body, field) in [
            (json!({"name": "", "kind": "webhook", "url": url}), "name"),
            (json!({"name": "x", "kind": "webhook"}), "url"),
            (
                json!({"name": "x", "kind": "webhook", "url": "file:///etc/passwd"}),
                "url",
            ),
            (json!({"name": "x", "kind": "gotify", "url": base}), "token"),
        ] {
            let (st, v) = app.call("POST", api, Some(body)).await;
            assert_eq!(
                (st, &v["fields"][0]["field"]),
                (StatusCode::BAD_REQUEST, &json!(field))
            );
        }
        let mal = json!({"name": "movil", "kind": "gotify", "url": base, "token": "clave-mala"});
        let (st, v) = app.call("POST", api, Some(mal.clone())).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        assert_eq!(
            app.call("POST", api, Some(mal)).await.0,
            StatusCode::CONFLICT
        );
        let one = format!("{api}/{}", v["id"].as_str().unwrap());
        let (st, v) = app.call("POST", &format!("{one}/test"), None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v["error"].as_str().unwrap().contains("401"), "{v}");

        let put = async |body: Value| app.call("PUT", &one, Some(body)).await.0;
        let named = |extra: Value| {
            let mut v = json!({"name": "movil", "kind": "gotify"});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            v
        };
        assert_eq!(
            put(named(json!({"token": "clave-app"}))).await,
            StatusCode::OK
        );
        assert_eq!(
            put(json!({"name": "movil", "kind": "webhook"})).await,
            StatusCode::BAD_REQUEST
        );
        // Sin mandarlas, siguen la dirección y la clave.
        assert_eq!(put(named(json!({"comment": "casa"}))).await, StatusCode::OK);
        let (st, v) = app.call("POST", &format!("{one}/test"), None).await;
        assert_eq!(st, StatusCode::NO_CONTENT, "{v}");
        let got = gotify.recv().await.unwrap();
        assert_eq!(
            (&got["message"], &got["priority"]),
            (&json!("Nidal: aviso de prueba"), &json!(4))
        );

        let (_, list) = app.call("GET", api, None).await;
        assert!(
            !list.to_string().contains("clave") && !list.to_string().contains("/hook"),
            "{list}"
        );
        assert_eq!(
            (&list[0]["fixed"], &list[1]["fixed"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(list[1]["comment"], "casa");
        let fixed = format!("{api}/{}", list[0]["id"].as_str().unwrap());
        assert_eq!(
            app.call("DELETE", &fixed, None).await.0,
            StatusCode::CONFLICT
        );

        let notice = |event: &str| {
            let body = json!({"event": event, "text": "algo"});
            broadcast(
                app.state.pool.clone(),
                app.state.notify_webhook.clone(),
                body,
            )
        };
        notice("disk_low").await;
        assert_eq!(hook.recv().await.unwrap()["event"], "disk_low");
        assert_eq!(gotify.recv().await.unwrap()["priority"], 8);
        assert_eq!(put(named(json!({"enabled": false}))).await, StatusCode::OK);
        notice("disk_ok").await;
        assert_eq!(hook.recv().await.unwrap()["event"], "disk_ok");
        assert!(gotify.try_recv().is_err(), "está desactivado");

        let (id, token) = app.user_with_token("ana").await;
        let auditor = json!({"role": "Auditor", "vm": null});
        app.call("POST", &format!("/api/users/{id}/grants"), Some(auditor))
            .await;
        let test = format!("{one}/test");
        for (method, uri, want) in [
            ("GET", api, StatusCode::OK),
            ("POST", &*test, StatusCode::FORBIDDEN),
            ("DELETE", &*one, StatusCode::FORBIDDEN),
        ] {
            assert_eq!(
                app.call_as(&token, method, uri, None).await.0,
                want,
                "{method}"
            );
        }
        assert_eq!(
            app.call("DELETE", &one, None).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            app.call("DELETE", &one, None).await.0,
            StatusCode::NOT_FOUND
        );
    }
}
