//! Cortafuegos por VM y del centro de datos: se guarda en la DB y el agente lo aplica
//! en nft. Las reglas del centro de datos van delante de las de cada VM con el cortafuegos activo.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use nidal_common::{
    DEFAULT_PROJECT_ID, Firewall, FirewallRule, FwAction, FwDirection, FwProto, MAX_FW_ADDRESSES,
    NodeApi, VmFirewall, firewall_errors, list_name, parse_cidr4,
};
use serde::{Deserialize, Serialize};
use tracing::warn;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::api::history;
use crate::api::instances::{node_id_of, resolve_any, resolve_as};
use crate::api::users::{check_name, validation};
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::perm::Priv;
use crate::{AppState, db};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_firewall, put_firewall))
        .routes(routes!(get_dc_firewall, put_dc_firewall))
        .routes(routes!(list_groups))
        .routes(routes!(put_group, delete_group))
        .routes(routes!(list_lists))
        .routes(routes!(put_list, delete_list))
}

/// Grupos de reglas y listas de direcciones, por nombre.
#[derive(Default)]
struct Catalog {
    groups: BTreeMap<String, Vec<FirewallRule>>,
    lists: BTreeMap<String, Vec<String>>,
}

impl Catalog {
    async fn load(c: &mut sqlx::SqliteConnection) -> Result<Self, ApiError> {
        async fn rows<T: serde::de::DeserializeOwned>(
            c: &mut sqlx::SqliteConnection,
            sql: &'static str,
        ) -> Result<BTreeMap<String, T>, ApiError> {
            let rows: Vec<(String, String)> = sqlx::query_as(sql)
                .bind(DEFAULT_PROJECT_ID.to_string())
                .fetch_all(c)
                .await?;
            rows.into_iter()
                .map(|(name, raw)| Ok((name, from_json(&raw)?)))
                .collect()
        }
        Ok(Catalog {
            groups: rows(
                c,
                "SELECT name, rules FROM firewall_groups WHERE project_id = ?",
            )
            .await?,
            lists: rows(
                c,
                "SELECT name, addresses FROM firewall_lists WHERE project_id = ?",
            )
            .await?,
        })
    }

    /// Errores de lo que cita `fw` y no existe.
    fn check(&self, fw: &Firewall) -> Result<(), ApiError> {
        if let Some(g) = fw.groups.iter().find(|g| !self.groups.contains_key(*g)) {
            return Err(validation(
                "groups",
                &format!("no existe el grupo de reglas {g}"),
            ));
        }
        if let Some(l) = used_lists(&fw.rules).find(|l| !self.lists.contains_key(*l)) {
            return Err(validation(
                "rules",
                &format!("no existe la lista de direcciones {l}"),
            ));
        }
        Ok(())
    }

    /// Las reglas de `fw` y las de sus grupos, ya sueltas: solo las activas, y una por dirección de cada lista.
    ///
    /// Una copia restaurada puede citar algo ya borrado. Ante la duda se bloquea: sin el grupo no pasa nada de lo que
    /// las reglas anteriores no digan, y sin la lista no se permite nada o se bloquea a todos.
    // shortcut: una regla por dirección; con listas mucho más largas, usar conjuntos de nft en el agente.
    fn expand(&self, fw: &Firewall) -> Vec<FirewallRule> {
        let mut out = vec![];
        self.expand_rules(&fw.rules, &mut out);
        for g in &fw.groups {
            match self.groups.get(g) {
                Some(rules) => self.expand_rules(rules, &mut out),
                None => {
                    warn!("el cortafuegos usa el grupo {g}, que no existe: se bloquea el resto");
                    out.extend([FwDirection::In, FwDirection::Out].map(block_all));
                }
            }
        }
        out
    }

    fn expand_rules(&self, rules: &[FirewallRule], out: &mut Vec<FirewallRule>) {
        for r in rules.iter().filter(|r| r.enabled) {
            let Some(name) = rule_list(r) else {
                out.push(r.clone());
                continue;
            };
            let with = |addr: Option<String>| {
                let mut r = r.clone();
                match r.direction {
                    FwDirection::In => r.source = addr,
                    FwDirection::Out => r.dest = addr,
                }
                r
            };
            match self.lists.get(name) {
                Some(addrs) => out.extend(addrs.iter().map(|a| with(Some(a.clone())))),
                None => {
                    warn!("el cortafuegos usa la lista {name}, que no existe");
                    if r.action == FwAction::Drop {
                        out.push(with(None));
                    }
                }
            }
        }
    }
}

fn block_all(direction: FwDirection) -> FirewallRule {
    FirewallRule {
        enabled: true,
        direction,
        action: FwAction::Drop,
        proto: FwProto::Any,
        port: None,
        source: None,
        dest: None,
        comment: String::new(),
    }
}

/// Lista de direcciones que usa una regla.
fn rule_list(r: &FirewallRule) -> Option<&str> {
    let addr = match r.direction {
        FwDirection::In => &r.source,
        FwDirection::Out => &r.dest,
    };
    addr.as_deref().and_then(list_name)
}

fn used_lists(rules: &[FirewallRule]) -> impl Iterator<Item = &str> {
    rules.iter().filter_map(rule_list)
}

fn from_json<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, ApiError> {
    serde_json::from_str(raw).map_err(|e| ApiError::Internal(format!("cortafuegos guardado: {e}")))
}

fn to_json<T: Serialize>(v: &T) -> Result<String, ApiError> {
    serde_json::to_string(v).map_err(|e| ApiError::Internal(e.to_string()))
}

/// Aplica en cada nodo el cortafuegos de sus VMs que lo tienen activo. Un nodo que falla no
/// impide aplicarlo en los demás; se devuelve el último error.
pub async fn sync(s: &AppState) -> Result<(), ApiError> {
    sync_nodes(s, s.all_nodes()).await
}

/// Como `sync`, solo en el nodo donde vive la VM `id`: antes de encenderla o reanudarla ahí, que la
/// vuelta periódica puede tardar 30 s.
pub async fn sync_node_of(s: &AppState, id: Uuid) -> Result<(), ApiError> {
    let node = (node_id_of(s, id).await?, s.node_of(id).await?);
    sync_nodes(s, vec![node]).await
}

async fn sync_nodes(s: &AppState, nodes: Vec<(String, Arc<dyn NodeApi>)>) -> Result<(), ApiError> {
    let project = DEFAULT_PROJECT_ID.to_string();
    let dc = dc_firewall(s).await?;
    let catalog = Catalog::load(&mut *s.pool.acquire().await?).await?;
    let dc = if dc.enabled {
        catalog.expand(&dc)
    } else {
        vec![]
    };
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT node_id, id, firewall FROM instances WHERE project_id = ? ORDER BY created_at",
    )
    .bind(project)
    .fetch_all(&s.pool)
    .await?;
    let mut vms = vec![];
    for (node_id, id, raw) in rows {
        let fw: Firewall = from_json(&raw)?;
        if fw.enabled {
            let id = Uuid::parse_str(&id).map_err(|e| ApiError::Internal(e.to_string()))?;
            vms.push((
                node_id,
                VmFirewall {
                    id,
                    rules: dc.iter().cloned().chain(catalog.expand(&fw)).collect(),
                },
            ));
        }
    }
    let mut result = Ok(());
    for (node_id, node) in nodes {
        let mine: Vec<VmFirewall> = vms
            .iter()
            .filter(|(n, _)| *n == node_id)
            .map(|(_, v)| v.clone())
            .collect();
        if let Err(e) = node.apply_firewall(&mine).await {
            result = Err(ApiError::from(e));
        }
    }
    result
}

/// Recorta los campos de texto (vacío = sin valor) y valida.
fn clean(fw: &mut Firewall) -> Result<(), ApiError> {
    let mut seen = std::collections::BTreeSet::new();
    fw.groups.retain(|g| seen.insert(g.clone()));
    for r in &mut fw.rules {
        for field in [&mut r.port, &mut r.source, &mut r.dest] {
            *field = field
                .take()
                .map(|p| p.trim().to_owned())
                .filter(|p| !p.is_empty());
        }
        r.comment = r.comment.trim().to_owned();
    }
    let errs = firewall_errors(fw);
    if !errs.is_empty() {
        return Err(ApiError::Validation(errs));
    }
    Ok(())
}

async fn dc_firewall(s: &AppState) -> Result<Firewall, ApiError> {
    let raw: String = sqlx::query_scalar("SELECT firewall FROM projects WHERE id = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .fetch_one(&s.pool)
        .await?;
    from_json(&raw)
}

#[utoipa::path(get, path = "/api/firewall", responses(
    (status = 200, body = Firewall),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit"),
))]
async fn get_dc_firewall(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Firewall>, ApiError> {
    u.require(Priv::SysAudit, None)?;
    Ok(Json(dc_firewall(&s).await?))
}

#[utoipa::path(put, path = "/api/firewall", request_body = Firewall, responses(
    (status = 200, body = Firewall, description = "Guardado y aplicado en todos los nodos"),
    (status = 400, description = "Regla no válida"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
))]
async fn put_dc_firewall(
    State(s): State<AppState>,
    u: AuthUser,
    Json(mut fw): Json<Firewall>,
) -> Result<Json<Firewall>, ApiError> {
    u.require(Priv::SysModify, None)?;
    clean(&mut fw)?;
    let mut tx = db::begin_write(&s.pool).await?;
    Catalog::load(&mut tx).await?.check(&fw)?;
    sqlx::query("UPDATE projects SET firewall = ? WHERE id = ?")
        .bind(to_json(&fw)?)
        .bind(DEFAULT_PROJECT_ID.to_string())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    sync(&s).await?;
    Ok(Json(fw))
}

#[utoipa::path(get, path = "/api/instances/{id}/firewall",params(("id" = String, Path, description = "UUID, número o nombre")), responses(
    (status = 200, body = Firewall),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn get_firewall(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
) -> Result<Json<Firewall>, ApiError> {
    let sid = resolve_as(&s, &u, &key, Priv::VmAudit).await?.to_string();
    let raw = sqlx::query_scalar!(
        r#"SELECT firewall AS "f!" FROM instances WHERE id = ?"#,
        sid
    )
    .fetch_one(&s.pool)
    .await?;
    Ok(Json(from_json(&raw)?))
}

#[utoipa::path(put, path = "/api/instances/{id}/firewall", params(("id" = String, Path, description = "UUID, número o nombre")),
    request_body = Firewall, responses(
    (status = 200, body = Firewall, description = "Guardado y aplicado"),
    (status = 400, description = "Regla no válida"),
    (status = 401, description = "Sin credenciales"),
    (status = 404, description = "No existe"),
))]
async fn put_firewall(
    State(s): State<AppState>,
    u: AuthUser,
    Path(key): Path<String>,
    Json(mut fw): Json<Firewall>,
) -> Result<Json<Firewall>, ApiError> {
    let id = resolve_any(&s, &u, &key, Priv::VmConfig).await?;
    clean(&mut fw)?;
    let raw = to_json(&fw)?;
    let sid = id.to_string();
    let mut tx = db::begin_write(&s.pool).await?;
    Catalog::load(&mut tx).await?.check(&fw)?;
    sqlx::query!("UPDATE instances SET firewall = ? WHERE id = ?", raw, sid)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let r = sync_node_of(&s, id).await;
    history::record(&s, id, Some(&u), "firewall", &r).await;
    r?;
    Ok(Json(fw))
}

/// Quien puede cambiar algún cortafuegos necesita ver qué grupos y listas hay.
fn can_read(u: &AuthUser) -> Result<(), ApiError> {
    let any = |p: Priv| u.grants.iter().any(|g| g.privs.contains(&p));
    if any(Priv::SysAudit) || any(Priv::VmConfig) {
        return Ok(());
    }
    u.require(Priv::SysAudit, None)
}

/// Los cortafuegos de todas las VMs y el del centro de datos.
async fn all_firewalls(c: &mut sqlx::SqliteConnection) -> Result<Vec<Firewall>, ApiError> {
    let raws: Vec<String> = sqlx::query_scalar(
        "SELECT firewall FROM instances WHERE project_id = ?1
         UNION ALL SELECT firewall FROM projects WHERE id = ?1",
    )
    .bind(DEFAULT_PROJECT_ID.to_string())
    .fetch_all(c)
    .await?;
    raws.iter().map(|r| from_json(r)).collect()
}

async fn group_uses(c: &mut sqlx::SqliteConnection, name: &str) -> Result<usize, ApiError> {
    let all = all_firewalls(c).await?;
    Ok(all
        .iter()
        .filter(|f| f.groups.iter().any(|g| g == name))
        .count())
}

async fn list_uses(c: &mut sqlx::SqliteConnection, name: &str) -> Result<usize, ApiError> {
    let uses = |rules: &[FirewallRule]| used_lists(rules).any(|l| l == name);
    let all = all_firewalls(&mut *c).await?;
    let groups = Catalog::load(c).await?.groups;
    Ok(all.iter().filter(|f| uses(&f.rules)).count() + groups.values().filter(|r| uses(r)).count())
}

fn check_comment(c: &str) -> Result<String, ApiError> {
    let c = c.trim();
    if c.chars().count() > 200 {
        return Err(validation("comment", "200 caracteres como mucho"));
    }
    Ok(c.to_owned())
}

/// Grupo de reglas para usar en varios cortafuegos.
#[derive(Serialize, ToSchema)]
struct FirewallGroup {
    name: String,
    comment: String,
    rules: Vec<FirewallRule>,
    /// En cuántos cortafuegos está.
    uses: usize,
}

#[derive(Deserialize, ToSchema)]
struct FirewallGroupRequest {
    #[serde(default)]
    comment: String,
    rules: Vec<FirewallRule>,
}

#[utoipa::path(get, path = "/api/firewall/groups", responses(
    (status = 200, body = Vec<FirewallGroup>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit, o VM.Config en alguna VM"),
))]
async fn list_groups(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<FirewallGroup>>, ApiError> {
    can_read(&u)?;
    let mut c = s.pool.acquire().await?;
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT name, comment, rules FROM firewall_groups WHERE project_id = ? ORDER BY name",
    )
    .bind(DEFAULT_PROJECT_ID.to_string())
    .fetch_all(&mut *c)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for (name, comment, raw) in rows {
        out.push(FirewallGroup {
            uses: group_uses(&mut c, &name).await?,
            rules: from_json(&raw)?,
            name,
            comment,
        });
    }
    Ok(Json(out))
}

#[utoipa::path(put, path = "/api/firewall/groups/{name}", params(("name" = String, Path, description = "Nombre del grupo")),
    request_body = FirewallGroupRequest, responses(
    (status = 204, description = "Creado o cambiado, y aplicado donde se usa"),
    (status = 400, description = "Nombre o regla no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
))]
async fn put_group(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
    Json(req): Json<FirewallGroupRequest>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    check_name("name", &name)?;
    let comment = check_comment(&req.comment)?;
    let mut fw = Firewall {
        rules: req.rules,
        ..Default::default()
    };
    clean(&mut fw)?;
    let mut tx = db::begin_write(&s.pool).await?;
    Catalog::load(&mut tx).await?.check(&fw)?;
    sqlx::query(
        "INSERT INTO firewall_groups (project_id, name, comment, rules) VALUES (?, ?, ?, ?)
         ON CONFLICT DO UPDATE SET comment = excluded.comment, rules = excluded.rules",
    )
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(name)
    .bind(comment)
    .bind(to_json(&fw.rules)?)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    sync(&s).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn deleted(rows: u64, what: &str) -> Result<StatusCode, ApiError> {
    if rows == 0 {
        return Err(ApiError::NotFound(format!("{what} no existe")));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/firewall/groups/{name}", params(("name" = String, Path, description = "Nombre del grupo")), responses(
    (status = 204, description = "Borrado"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Algún cortafuegos lo usa"),
))]
async fn delete_group(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let mut tx = db::begin_write(&s.pool).await?;
    let uses = group_uses(&mut tx, &name).await?;
    if uses > 0 {
        return Err(ApiError::Conflict(format!(
            "el grupo {name} se usa en {uses} cortafuegos: quítalo antes de ellos"
        )));
    }
    let done = sqlx::query("DELETE FROM firewall_groups WHERE project_id = ? AND name = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .bind(name)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    deleted(done.rows_affected(), "el grupo")
}

/// Lista de direcciones para usar en las reglas como `@nombre`.
#[derive(Serialize, ToSchema)]
struct FirewallList {
    name: String,
    comment: String,
    addresses: Vec<String>,
    /// En cuántos cortafuegos y grupos está.
    uses: usize,
}

#[derive(Deserialize, ToSchema)]
struct FirewallListRequest {
    #[serde(default)]
    comment: String,
    /// IPs o redes IPv4.
    addresses: Vec<String>,
}

#[utoipa::path(get, path = "/api/firewall/lists", responses(
    (status = 200, body = Vec<FirewallList>),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Audit, o VM.Config en alguna VM"),
))]
async fn list_lists(
    State(s): State<AppState>,
    u: AuthUser,
) -> Result<Json<Vec<FirewallList>>, ApiError> {
    can_read(&u)?;
    let mut c = s.pool.acquire().await?;
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT name, comment, addresses FROM firewall_lists WHERE project_id = ? ORDER BY name",
    )
    .bind(DEFAULT_PROJECT_ID.to_string())
    .fetch_all(&mut *c)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for (name, comment, raw) in rows {
        out.push(FirewallList {
            uses: list_uses(&mut c, &name).await?,
            addresses: from_json(&raw)?,
            name,
            comment,
        });
    }
    Ok(Json(out))
}

#[utoipa::path(put, path = "/api/firewall/lists/{name}", params(("name" = String, Path, description = "Nombre de la lista")),
    request_body = FirewallListRequest, responses(
    (status = 204, description = "Creada o cambiada, y aplicada donde se usa"),
    (status = 400, description = "Nombre o dirección no válidos"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
))]
async fn put_list(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
    Json(req): Json<FirewallListRequest>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    check_name("name", &name)?;
    let comment = check_comment(&req.comment)?;
    let addresses: Vec<&str> = req.addresses.iter().map(|a| a.trim()).collect();
    if addresses.is_empty() || addresses.len() > MAX_FW_ADDRESSES {
        return Err(validation(
            "addresses",
            &format!("de 1 a {MAX_FW_ADDRESSES} direcciones"),
        ));
    }
    if let Some(bad) = addresses.iter().find(|a| parse_cidr4(a).is_none()) {
        return Err(validation(
            "addresses",
            &format!("«{bad}» no es una IP o red IPv4 como 192.168.1.0/24"),
        ));
    }
    sqlx::query(
        "INSERT INTO firewall_lists (project_id, name, comment, addresses) VALUES (?, ?, ?, ?)
         ON CONFLICT DO UPDATE SET comment = excluded.comment, addresses = excluded.addresses",
    )
    .bind(DEFAULT_PROJECT_ID.to_string())
    .bind(name)
    .bind(comment)
    .bind(to_json(&addresses)?)
    .execute(&s.pool)
    .await?;
    sync(&s).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/api/firewall/lists/{name}", params(("name" = String, Path, description = "Nombre de la lista")), responses(
    (status = 204, description = "Borrada"),
    (status = 401, description = "Sin credenciales"),
    (status = 403, description = "Falta Sys.Modify"),
    (status = 404, description = "No existe"),
    (status = 409, description = "Alguna regla la usa"),
))]
async fn delete_list(
    State(s): State<AppState>,
    u: AuthUser,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    u.require(Priv::SysModify, None)?;
    let mut tx = db::begin_write(&s.pool).await?;
    let uses = list_uses(&mut tx, &name).await?;
    if uses > 0 {
        return Err(ApiError::Conflict(format!(
            "la lista {name} se usa en {uses} cortafuegos o grupos: quítala antes de sus reglas"
        )));
    }
    let done = sqlx::query("DELETE FROM firewall_lists WHERE project_id = ? AND name = ?")
        .bind(DEFAULT_PROJECT_ID.to_string())
        .bind(name)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    deleted(done.rows_affected(), "la lista")
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::testutil::{TEST_KEY, TestApp};

    fn rules(v: Value) -> Vec<FirewallRule> {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn groups_and_lists_expand_in_order_and_fail_closed() {
        let cat = Catalog {
            groups: [(
                "web".to_owned(),
                rules(json!([{"action": "accept", "proto": "tcp", "port": "443"}])),
            )]
            .into(),
            lists: [(
                "casa".to_owned(),
                vec!["10.0.0.1".into(), "10.1.0.0/16".into()],
            )]
            .into(),
        };
        let fw = |r: Value, groups: &[&str]| Firewall {
            enabled: true,
            rules: rules(r),
            groups: groups.iter().map(|g| g.to_string()).collect(),
        };
        let out = cat.expand(&fw(
            json!([
                {"action": "accept", "proto": "tcp", "port": "22", "source": "@casa"},
                {"action": "drop", "proto": "any", "enabled": false},
                {"direction": "out", "action": "drop", "proto": "any", "dest": "@casa"},
            ]),
            &["web"],
        ));
        let seen: Vec<_> = out
            .iter()
            .map(|r| (r.source.as_deref(), r.dest.as_deref(), r.port.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [
                (Some("10.0.0.1"), None, Some("22")),
                (Some("10.1.0.0/16"), None, Some("22")),
                (None, Some("10.0.0.1"), None),
                (None, Some("10.1.0.0/16"), None),
                (None, None, Some("443")),
            ]
        );
        // Lo que falta no abre nada.
        let out = cat.expand(&fw(
            json!([
                {"action": "accept", "proto": "any", "source": "@nada"},
                {"action": "drop", "proto": "tcp", "port": "22", "source": "@nada"},
            ]),
            &["nada"],
        ));
        assert!(
            out.iter()
                .all(|r| r.action == FwAction::Drop && r.source.is_none())
        );
        assert_eq!(out.len(), 3);
    }

    #[tokio::test]
    async fn groups_and_lists_are_applied_and_kept_while_used() {
        let app = TestApp::new().await;
        let vm = json!({"name": "web", "image": "debian-13", "vcpus": 1, "memory_mb": 512, "ssh_keys": [TEST_KEY]});
        app.call("POST", "/api/instances", Some(vm)).await;
        let put = async |uri: &str, body: Value| app.call("PUT", uri, Some(body)).await;
        let fw = |list: &str, groups: Value| {
            json!({"enabled": true, "groups": groups,
            "rules": [{"action": "accept", "proto": "tcp", "port": "22", "source": list}]})
        };
        let (list, group, of_vm) = (
            "/api/firewall/lists/casa",
            "/api/firewall/groups/web",
            "/api/instances/web/firewall",
        );
        for (uri, body) in [
            (of_vm, fw("@casa", json!([]))),
            (of_vm, fw("", json!(["web"]))),
            ("/api/firewall", fw("@casa", json!([]))),
            (list, json!({"addresses": []})),
            (list, json!({"addresses": ["10.0.0.1", "x"]})),
            (
                "/api/firewall/lists/con%20espacio",
                json!({"addresses": ["10.0.0.1"]}),
            ),
        ] {
            let (st, v) = put(uri, body).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{uri} {v}");
        }
        let two = json!({"addresses": [" 10.0.0.1 ", "10.1.0.0/16"]});
        assert_eq!(put(list, two).await.0, StatusCode::NO_CONTENT);
        let g = json!({"comment": "Web", "rules": [{"action": "accept", "proto": "tcp", "port": "443", "source": "@casa"}]});
        assert_eq!(put(group, g).await.0, StatusCode::NO_CONTENT);
        assert_eq!(
            put(of_vm, fw("@casa", json!(["web", "web"]))).await.0,
            StatusCode::OK
        );
        let applied = || app.node.firewall.lock().unwrap()[0].1;
        assert_eq!(applied(), 4);
        // Cambiar la lista se nota donde se usa.
        assert_eq!(
            put(list, json!({"addresses": ["10.0.0.1"]})).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(applied(), 2);
        let (_, v) = app.call("GET", "/api/firewall/lists", None).await;
        assert_eq!(
            (&v[0]["uses"], &v[0]["addresses"]),
            (&json!(2), &json!(["10.0.0.1"]))
        );
        let (_, v) = app.call("GET", "/api/firewall/groups", None).await;
        assert_eq!(
            (&v[0]["uses"], &v[0]["comment"]),
            (&json!(1), &json!("Web"))
        );
        for uri in [list, group] {
            assert_eq!(
                app.call("DELETE", uri, None).await.0,
                StatusCode::CONFLICT,
                "{uri}"
            );
        }
        let (_, t) = app.user_with_token("ana").await;
        let (st, _) = app.call_as(&t, "GET", "/api/firewall/groups", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(put(of_vm, fw("", json!([]))).await.0, StatusCode::OK);
        for uri in [group, list] {
            assert_eq!(
                app.call("DELETE", uri, None).await.0,
                StatusCode::NO_CONTENT,
                "{uri}"
            );
            assert_eq!(
                app.call("DELETE", uri, None).await.0,
                StatusCode::NOT_FOUND,
                "{uri}"
            );
        }
    }
}
