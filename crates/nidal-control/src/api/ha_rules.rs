//! Reglas de afinidad (docs/fase53-plan.md): en qué nodos se enciende una VM al recuperarla, y qué VMs van juntas o
//! separadas. Solo las mira la recuperación (`ha.rs`): encender o migrar a mano no las tiene en cuenta.

use std::collections::{BTreeSet, HashMap};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{DesiredState, FieldError};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::api::instances::to_db;
use crate::auth::{AuthUser, now};
use crate::error::ApiError;
use crate::perm::Priv;
use crate::{AppState, db};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_rules, create_rule))
        .routes(routes!(update_rule, delete_rule))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub(crate) enum HaRuleKind {
    /// Las VMs van a uno de esos nodos.
    Nodes,
    /// Las VMs van todas al mismo nodo.
    Together,
    /// Cada VM va a un nodo distinto.
    Separate,
}

/// Identificadores, en JSON al leerlos de la base de datos.
struct Ids(Vec<String>);

impl TryFrom<String> for Ids {
    type Error = serde_json::Error;

    fn try_from(json: String) -> Result<Self, Self::Error> {
        serde_json::from_str(&json).map(Ids)
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct Rule {
    id: String,
    pub(crate) name: String,
    pub(crate) kind: HaRuleKind,
    pub(crate) strict: bool,
    enabled: bool,
    comment: String,
    #[sqlx(try_from = "String")]
    vms: Ids,
    #[sqlx(try_from = "String")]
    nodes: Ids,
}

impl Rule {
    /// ¿Se cumple con `vm` en `node`? `at` dice en qué nodo está cada VM en marcha.
    pub(crate) fn holds(&self, vm: &str, node: &str, at: &HashMap<String, String>) -> bool {
        let vms = self.vms.0.iter().filter(|v| *v != vm);
        let mut others = vms.filter_map(|v| at.get(v));
        match self.kind {
            HaRuleKind::Nodes => self.nodes.0.is_empty() || self.nodes.0.iter().any(|n| n == node),
            HaRuleKind::Together => others.all(|n| n == node),
            HaRuleKind::Separate => others.all(|n| n != node),
        }
    }
}

async fn rules(pool: &SqlitePool) -> sqlx::Result<Vec<Rule>> {
    sqlx::query_as(
        "SELECT id, name, kind, strict, enabled, comment,
                (SELECT json_group_array(instance_id) FROM ha_rule_vms WHERE rule_id = r.id) AS vms,
                (SELECT json_group_array(node_id) FROM ha_rule_nodes WHERE rule_id = r.id) AS nodes
         FROM ha_rules r ORDER BY name",
    )
    .fetch_all(pool)
    .await
}

/// Las reglas activas de una VM.
pub(crate) async fn of_vm(s: &AppState, vm: &str) -> sqlx::Result<Vec<Rule>> {
    let mut all = rules(&s.pool).await?;
    all.retain(|r| r.enabled && r.vms.0.iter().any(|v| v == vm));
    Ok(all)
}

/// En qué nodo está cada VM en marcha, sin las de los nodos que no responden.
pub(crate) async fn placement(s: &AppState) -> sqlx::Result<HashMap<String, String>> {
    let mut at: HashMap<String, String> =
        sqlx::query_as("SELECT id, node_id FROM instances WHERE desired_state = ?")
            .bind(to_db(&DesiredState::Running))
            .fetch_all(&s.pool)
            .await?
            .into_iter()
            .collect();
    at.retain(|_, node| s.down.since(node).is_none());
    Ok(at)
}

#[derive(Serialize, ToSchema)]
struct HaRule {
    id: Uuid,
    name: String,
    kind: HaRuleKind,
    vms: Vec<String>,
    /// Solo en una de tipo `nodes`.
    nodes: Vec<String>,
    /// Obligatoria: si ningún nodo la cumple, la VM no se recupera.
    strict: bool,
    enabled: bool,
    comment: String,
    /// ¿La cumplen ahora las VMs en marcha?
    ok: bool,
}

#[derive(Deserialize, ToSchema)]
struct HaRuleRequest {
    name: String,
    kind: HaRuleKind,
    /// Una o más si es de nodos; si no, dos o más.
    vms: BTreeSet<Uuid>,
    /// Obligatorio si es de nodos; en las demás no cuenta.
    #[serde(default)]
    nodes: BTreeSet<String>,
    #[serde(default)]
    strict: bool,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    comment: String,
}

fn yes() -> bool {
    true
}

async fn views(s: &AppState) -> Result<Vec<HaRule>, ApiError> {
    let at = placement(s).await?;
    let view = |r: Rule| {
        let mut on = r.vms.0.iter().filter_map(|v| Some((v, at.get(v)?)));
        Ok(HaRule {
            ok: on.all(|(vm, node)| r.holds(vm, node, &at)),
            id: Uuid::parse_str(&r.id).map_err(|e| ApiError::Internal(e.to_string()))?,
            name: r.name,
            kind: r.kind,
            vms: r.vms.0,
            nodes: r.nodes.0,
            strict: r.strict,
            enabled: r.enabled,
            comment: r.comment,
        })
    };
    rules(&s.pool).await?.into_iter().map(view).collect()
}

fn not_found(id: Uuid) -> ApiError {
    ApiError::NotFound(format!("no existe la regla {id}"))
}

fn invalid(field: &'static str, message: String) -> ApiError {
    ApiError::Validation(vec![FieldError { field, message }])
}

fn check(req: &HaRuleRequest) -> Result<(), ApiError> {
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
    match req.kind {
        HaRuleKind::Nodes => {
            if req.vms.is_empty() {
                bad("vms", "elige al menos una");
            }
            if req.nodes.is_empty() {
                bad("nodes", "elige al menos uno");
            }
        }
        _ if req.vms.len() < 2 => bad("vms", "elige al menos dos"),
        _ => {}
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Validation(errs))
    }
}

/// Crea la regla `id`, o la cambia si `old`, y la devuelve.
async fn save(s: &AppState, id: Uuid, old: bool, req: HaRuleRequest) -> Result<HaRule, ApiError> {
    check(&req)?;
    for vm in &req.vms {
        super::instances::ensure_vm(s, *vm).await?;
    }
    let sid = id.to_string();
    let mut tx = db::begin_write(&s.pool).await?;
    let sql = if old {
        "UPDATE ha_rules SET name = ?2, kind = ?3, strict = ?4, enabled = ?5, comment = ?6 WHERE id = ?1"
    } else {
        "INSERT INTO ha_rules (id, name, kind, strict, enabled, comment, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
    };
    let mut query = sqlx::query(sql)
        .bind(&sid)
        .bind(req.name.trim())
        .bind(req.kind)
        .bind(req.strict)
        .bind(req.enabled)
        .bind(req.comment.trim());
    if !old {
        query = query.bind(now());
    }
    let saved = query.execute(&mut *tx).await.map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            ApiError::Conflict("ya hay una regla con ese nombre".into())
        }
        _ => e.into(),
    })?;
    if saved.rows_affected() == 0 {
        return Err(not_found(id));
    }
    for sql in [
        "DELETE FROM ha_rule_vms WHERE rule_id = ?",
        "DELETE FROM ha_rule_nodes WHERE rule_id = ?",
    ] {
        sqlx::query(sql).bind(&sid).execute(&mut *tx).await?;
    }
    let missing = |field, what: String| {
        move |e: sqlx::Error| match &e {
            sqlx::Error::Database(d) if d.is_foreign_key_violation() => invalid(field, what),
            _ => e.into(),
        }
    };
    for vm in &req.vms {
        sqlx::query("INSERT INTO ha_rule_vms (rule_id, instance_id) VALUES (?, ?)")
            .bind(&sid)
            .bind(vm.to_string())
            .execute(&mut *tx)
            .await
            .map_err(missing("vms", format!("no existe la VM {vm}")))?;
    }
    for node in req.nodes.iter().filter(|_| req.kind == HaRuleKind::Nodes) {
        sqlx::query("INSERT INTO ha_rule_nodes (rule_id, node_id) VALUES (?, ?)")
            .bind(&sid)
            .bind(node)
            .execute(&mut *tx)
            .await
            .map_err(missing("nodes", format!("no existe el nodo {node}")))?;
    }
    // Dos VMs juntas en una regla y separadas en otra no podrían cumplir las dos.
    let clash: Option<String> = sqlx::query_scalar(
        "SELECT o.name FROM ha_rules r
         JOIN ha_rules o ON o.enabled = 1 AND o.kind != r.kind AND o.kind != 'nodes'
         JOIN ha_rule_vms a ON a.rule_id = r.id
         JOIN ha_rule_vms b ON b.rule_id = o.id AND b.instance_id = a.instance_id
         WHERE r.id = ? AND r.enabled = 1 AND r.kind != 'nodes'
         GROUP BY o.id HAVING COUNT(*) > 1 LIMIT 1",
    )
    .bind(&sid)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(name) = clash {
        return Err(ApiError::Conflict(format!(
            "la regla «{name}» pide lo contrario para dos de esas VMs"
        )));
    }
    tx.commit().await?;
    let mut all = views(s).await?.into_iter();
    all.find(|r| r.id == id).ok_or_else(|| not_found(id))
}

#[utoipa::path(get, path = "/api/ha-rules", responses(
    (status = 200, body = Vec<HaRule>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn list_rules(State(s): State<AppState>, u: AuthUser) -> Result<Json<Vec<HaRule>>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(views(&s).await?))
}

#[utoipa::path(post, path = "/api/ha-rules", request_body = HaRuleRequest, responses(
    (status = 201, body = HaRule),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 409, description = "Ya hay una con ese nombre, u otra pide lo contrario"),
))]
async fn create_rule(
    State(s): State<AppState>,
    u: AuthUser,
    Json(req): Json<HaRuleRequest>,
) -> Result<(StatusCode, Json<HaRule>), ApiError> {
    u.require(Priv::SysModify, None)?;
    let rule = save(&s, Uuid::new_v4(), false, req).await?;
    Ok((StatusCode::CREATED, Json(rule)))
}

#[utoipa::path(put, path = "/api/ha-rules/{id}", params(("id" = Uuid, Path, description = "Regla")),
    request_body = HaRuleRequest, responses(
    (status = 200, body = HaRule),
    (status = 400, description = "Datos no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Ya hay otra con ese nombre, u otra pide lo contrario"),
))]
async fn update_rule(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<HaRuleRequest>,
) -> Result<Json<HaRule>, ApiError> {
    u.require(Priv::SysModify, None)?;
    Ok(Json(save(&s, id, true, req).await?))
}

#[utoipa::path(delete, path = "/api/ha-rules/{id}", params(("id" = Uuid, Path, description = "Regla")), responses(
    (status = 204, description = "Quitada"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
))]
async fn delete_rule(
    State(s): State<AppState>,
    u: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let gone = sqlx::query("DELETE FROM ha_rules WHERE id = ?")
        .bind(id.to_string())
        .execute(&s.pool)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(not_found(id));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testutil::{TEST_KEY, TestApp};

    #[tokio::test]
    async fn rules_are_checked_and_follow_their_vms() {
        let app = TestApp::new().await;
        let mut ids = vec![];
        for name in ["a", "b"] {
            let body = json!({"name": name, "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
            let (_, v) = app.call("POST", "/api/instances", Some(body)).await;
            ids.push(v["id"].as_str().unwrap().to_owned());
        }
        let post = async |body| app.call("POST", "/api/ha-rules", Some(body)).await;
        for (body, field) in [
            (
                json!({"name": "x", "kind": "nodes", "vms": [ids[0]]}),
                "nodes",
            ),
            (
                json!({"name": "x", "kind": "nodes", "vms": [ids[0]], "nodes": ["n9"]}),
                "nodes",
            ),
            (
                json!({"name": "x", "kind": "together", "vms": [ids[0], ids[0]]}),
                "vms",
            ),
            (
                json!({"name": "x", "kind": "separate", "vms": [ids[0], Uuid::nil()]}),
                "vms",
            ),
            (json!({"name": " ", "kind": "separate", "vms": ids}), "name"),
        ] {
            let (st, v) = post(body).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
            assert!(v.to_string().contains(&format!("\"{field}\"")), "{v}");
        }
        let (st, v) = post(json!({"name": "par", "kind": "together", "vms": ids})).await;
        assert_eq!((st, &v["ok"]), (StatusCode::CREATED, &json!(true)), "{v}");
        let url = format!("/api/ha-rules/{}", v["id"].as_str().unwrap());
        // Lo contrario para las mismas VMs, no; desactivada sí se guarda.
        let mut apart = json!({"name": "lejos", "kind": "separate", "vms": ids});
        assert_eq!(post(apart.clone()).await.0, StatusCode::CONFLICT);
        apart["enabled"] = json!(false);
        assert_eq!(post(apart.clone()).await.0, StatusCode::CREATED);
        assert_eq!(post(apart).await.0, StatusCode::CONFLICT, "mismo nombre");
        // Con las dos en marcha en el mismo nodo, separadas no se cumple.
        sqlx::query("UPDATE instances SET desired_state = 'running'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        let (_, v) = app.call("GET", "/api/ha-rules", None).await;
        assert_eq!((&v[0]["ok"], &v[1]["ok"]), (&json!(false), &json!(true)));
        let to_node =
            json!({"name": "par", "kind": "nodes", "vms": ids, "nodes": ["local"], "strict": true});
        let (st, v) = app.call("PUT", &url, Some(to_node)).await;
        assert_eq!(
            (st, &v["nodes"]),
            (StatusCode::OK, &json!(["local"])),
            "{v}"
        );
        // Una VM borrada sale de sus reglas.
        sqlx::query("DELETE FROM instances WHERE name = 'a'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        let (_, v) = app.call("GET", "/api/ha-rules", None).await;
        assert_eq!(v[1]["vms"], json!([ids[1]]));
        assert_eq!(
            app.call("DELETE", &url, None).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            app.call("DELETE", &url, None).await.0,
            StatusCode::NOT_FOUND
        );
    }
}
