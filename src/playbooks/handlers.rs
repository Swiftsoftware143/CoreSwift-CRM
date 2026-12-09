//! `/api/playbooks` handlers (kanban t_cf475ea4, spec B).

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, State},
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// Every link another node can point at, in both shapes the schema accepts: a flat `next` and an
/// arm list (`branches` / `conditions` / `split_test`).
fn edges(node: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let id = node.get("id").and_then(|v| v.as_str()).unwrap_or("");
    for key in ["next", "goto", "target"] {
        if let Some(target) = node.get(key).and_then(|v| v.as_str()) {
            out.push((id.to_string(), target.to_string()));
        }
    }
    for key in ["branches", "conditions", "split_test"] {
        if let Some(list) = node.get(key).and_then(|v| v.as_array()) {
            for arm in list {
                if let Some(target) = arm
                    .get("next")
                    .or_else(|| arm.get("goto"))
                    .and_then(|v| v.as_str())
                {
                    out.push((id.to_string(), target.to_string()));
                }
            }
        }
    }
    out
}

fn cycle_error(path: &[String]) -> AppError {
    AppError::Validation(format!(
        "This playbook has a loop, so it is refused at save: {}. A person would be sent round \
         forever — remove one link and save again.",
        path.join(" → ")
    ))
}

/// Validate the definition and refuse a cycle. Returns the plain-English reason, never an id alone.
pub fn validate_definition(def: &Value) -> Result<(), AppError> {
    let obj = def
        .as_object()
        .ok_or_else(|| AppError::Validation("The playbook must be an object.".into()))?;
    for key in ["goal", "audience_rule"] {
        let ok = obj.get(key).map(|v| match v {
            Value::String(s) => !s.trim().is_empty(),
            Value::Object(m) => !m.is_empty(),
            Value::Array(a) => !a.is_empty(),
            _ => false,
        });
        if ok != Some(true) {
            return Err(AppError::Validation(format!(
                "The playbook needs a {}.",
                if key == "goal" {
                    "goal"
                } else {
                    "audience rule"
                }
            )));
        }
    }
    let steps = obj
        .get("steps")
        .and_then(|v| v.as_array())
        .ok_or_else(|| AppError::Validation("The playbook needs a list of steps.".into()))?;
    if steps.is_empty() {
        return Err(AppError::Validation(
            "The playbook needs at least one step.".into(),
        ));
    }
    let stops = obj
        .get("stop_conditions")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            AppError::Validation(
                "The playbook needs its mandatory stop conditions — at least one, never empty."
                    .into(),
            )
        })?;
    if stops.is_empty() || stops.iter().any(|s| !s.is_string()) {
        return Err(AppError::Validation(
            "The playbook needs its mandatory stop conditions — at least one, never empty.".into(),
        ));
    }

    let mut ids: Vec<String> = Vec::new();
    for (i, node) in steps.iter().enumerate() {
        let id = node
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| AppError::Validation(format!("Step {} has no id.", i + 1)))?;
        if ids.iter().any(|x| x == id) {
            return Err(AppError::Validation(format!(
                "Step id '{id}' is used twice; every step needs its own id."
            )));
        }
        let kind = node
            .get("type")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::Validation(format!("Step '{id}' has no type.")))?;
        if !["send", "wait", "condition", "split_test", "end"].contains(&kind) {
            return Err(AppError::Validation(format!(
                "Step '{id}' has type '{kind}'; the schema allows send, wait, condition, \
                 split_test or end."
            )));
        }
        ids.push(id.to_string());
    }

    let known: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    for node in steps {
        for (from, to) in edges(node) {
            if !known.contains(to.as_str()) {
                return Err(AppError::Validation(format!(
                    "Step '{from}' points at '{to}', which is not a step in this playbook."
                )));
            }
            adj.entry(from).or_default().push(to);
        }
    }

    // Depth-first cycle search. A back-edge to a node already on the stack is a loop; report the
    // path from that node so the sentence names the exact steps.
    let mut state: HashMap<String, u8> = HashMap::new(); // 0 unseen, 1 on stack, 2 done
    fn walk(
        id: &str,
        adj: &HashMap<String, Vec<String>>,
        state: &mut HashMap<String, u8>,
        stack: &mut Vec<String>,
    ) -> Result<(), AppError> {
        state.insert(id.to_string(), 1);
        stack.push(id.to_string());
        if let Some(nexts) = adj.get(id) {
            for next in nexts {
                match state.get(next).copied().unwrap_or(0) {
                    1 => {
                        let start = stack.iter().position(|x| x == next).unwrap_or(0);
                        let mut path = stack[start..].to_vec();
                        path.push(next.clone());
                        return Err(cycle_error(&path));
                    }
                    0 => walk(next, adj, state, stack)?,
                    _ => {}
                }
            }
        }
        stack.pop();
        state.insert(id.to_string(), 2);
        Ok(())
    }
    let mut stack: Vec<String> = Vec::new();
    for id in &ids {
        if state.get(id).copied().unwrap_or(0) == 0 {
            walk(id, &adj, &mut state, &mut stack)?;
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct CreatePlaybookRequest {
    pub name: String,
    pub template_code: Option<String>,
    pub definition: Value,
}

#[derive(Debug, Deserialize)]
pub struct SaveVersionRequest {
    pub definition: Value,
}

/// GET /api/playbooks
pub async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let rows: Vec<(
        Uuid,
        String,
        Option<String>,
        i32,
        Value,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
        "SELECT p.id, p.name, p.template_code, p.current_version,
                    coalesce(v.definition, '{}'::jsonb), p.updated_at
               FROM playbooks p
               LEFT JOIN playbook_versions v
                 ON v.playbook_id = p.id AND v.version = p.current_version
              WHERE p.tenant_id = $1
              ORDER BY p.updated_at DESC",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let playbooks: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, code, version, def, updated)| {
            json!({
                "id": id,
                "name": name,
                "template_code": code,
                "current_version": version,
                "goal": def.get("goal").cloned().unwrap_or(Value::Null),
                "step_count": def.get("steps").and_then(|v| v.as_array())
                    .map(|a| a.len()).unwrap_or(0),
                "updated_at": updated,
            })
        })
        .collect();
    Ok(Json(json!({"playbooks": playbooks})))
}

/// GET /api/playbooks/:id
pub async fn get(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row: Option<(Uuid, String, Option<String>, i32, Value)> = sqlx::query_as(
        "SELECT p.id, p.name, p.template_code, p.current_version,
                coalesce(v.definition, '{}'::jsonb)
           FROM playbooks p
           LEFT JOIN playbook_versions v
             ON v.playbook_id = p.id AND v.version = p.current_version
          WHERE p.id = $1 AND p.tenant_id = $2",
    )
    .bind(id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?;
    let Some((id, name, code, version, definition)) = row else {
        return Err(AppError::NotFound("Playbook not found".into()));
    };
    let versions: Vec<(i32, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT version, created_at FROM playbook_versions
          WHERE playbook_id = $1 ORDER BY version DESC",
    )
    .bind(id)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({
        "playbook": {"id": id, "name": name, "template_code": code,
                     "current_version": version},
        "definition": definition,
        "versions": versions.iter().map(|(v, at)| json!({"version": v, "created_at": at}))
            .collect::<Vec<_>>(),
    })))
}

/// POST /api/playbooks
pub async fn create(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreatePlaybookRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let uid = Uuid::parse_str(&c.sub).ok();
    let name = crate::security::free_text::single_line(&r.name, "Playbook name", 200)?;
    validate_definition(&r.definition)?;

    let plan = crate::templates::gate::tenant_plan_slug(&s.db, t).await;
    let (_, max_playbooks) = crate::templates::gate::capacity_of_plan(&plan);
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM playbooks WHERE tenant_id = $1")
        .bind(t)
        .fetch_one(&s.db)
        .await
        .unwrap_or(0);
    if used >= max_playbooks as i64 {
        return Err(AppError::UpgradeRequired(format!(
            "Your plan includes {max_playbooks} playbooks and {used} are already saved. Delete one \
             or upgrade your plan to save another."
        )));
    }

    let mut tx = s.db.begin().await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO playbooks (tenant_id, name, template_code, current_version, created_by)
         VALUES ($1,$2,$3,1,$4) RETURNING id",
    )
    .bind(t)
    .bind(&name)
    .bind(&r.template_code)
    .bind(uid)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref d) = e {
            if d.constraint() == Some("uq_playbooks_tenant_name") {
                return AppError::Duplicate(format!("A playbook named '{name}' already exists"));
            }
        }
        AppError::Database(e)
    })?;
    sqlx::query(
        "INSERT INTO playbook_versions (playbook_id, version, definition, created_by)
         VALUES ($1, 1, $2, $3)",
    )
    .bind(id)
    .bind(&r.definition)
    .bind(uid)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"id": id, "name": name, "current_version": 1})))
}

/// POST /api/playbooks/:id/versions — append a new immutable version.
pub async fn save_version(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<SaveVersionRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let uid = Uuid::parse_str(&c.sub).ok();
    validate_definition(&r.definition)?;

    let mut tx = s.db.begin().await?;
    let current: Option<i32> = sqlx::query_scalar(
        "SELECT current_version FROM playbooks WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(t)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current) = current else {
        return Err(AppError::NotFound("Playbook not found".into()));
    };
    let next = current + 1;
    sqlx::query(
        "INSERT INTO playbook_versions (playbook_id, version, definition, created_by)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(next)
    .bind(&r.definition)
    .bind(uid)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE playbooks SET current_version = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(next)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"id": id, "current_version": next})))
}
