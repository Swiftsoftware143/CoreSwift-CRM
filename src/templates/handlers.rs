//! `/api/templates` — the template library every door reads (kanban t_cf475ea4, spec A).
//!
//! Routes (session door; the SAME route set is mounted under `/api/v1/templates` for an issued key):
//!   GET    /api/templates                 grouped by category row, with capacity
//!   GET    /api/templates/capacity        "X of Y used" + the plan
//!   POST   /api/templates/categories      add a category row
//!   PATCH  /api/templates/categories/:id  rename a category row
//!   PATCH  /api/templates/:id             rename / recategorise / edit steps
//!   POST   /api/templates/:id/install     create a DRAFT campaign from the template

use super::gate;
use super::seed;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, State},
    response::IntoResponse,
    Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

/// The credential-free arms. The console wraps them in a session middleware; `/api/v1` wraps the
/// same arms in key-or-session, so a key can never reach a capability the console lacks.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", axum::routing::get(list))
        .route("/capacity", axum::routing::get(capacity))
        .route("/categories", axum::routing::post(create_category))
        .route("/categories/:id", axum::routing::patch(rename_category))
        .route("/:id", axum::routing::patch(update_template))
        .route("/:id/install", axum::routing::post(install))
}

pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(axum::middleware::from_fn_with_state(
        state,
        crate::auth::middleware::auth_middleware,
    ))
}

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

async fn ensure_catalogue(s: &AppState, tenant_id: Uuid) -> Result<(), AppError> {
    let have: i64 =
        sqlx::query_scalar("SELECT count(*) FROM campaign_templates WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_one(&s.db)
            .await?;
    if have == 0 {
        let mut conn = s.db.acquire().await?;
        seed::seed_catalogue(&mut conn, tenant_id).await?;
    }
    Ok(())
}

/// GET /api/templates
pub async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    ensure_catalogue(&s, t).await?;

    #[derive(sqlx::FromRow)]
    struct CategoryRow {
        id: Uuid,
        name: String,
        position: i32,
    }
    #[derive(sqlx::FromRow)]
    struct TemplateRow {
        id: Uuid,
        code: String,
        name: String,
        category_id: Option<Uuid>,
        description: String,
        goal: String,
        steps: Value,
        min_plan_rank: i32,
        status: String,
        min_plan: String,
        installed_campaign_id: Option<Uuid>,
        category: Option<String>,
    }

    let cats: Vec<CategoryRow> = sqlx::query_as(
        "SELECT id, name, position FROM template_categories
          WHERE tenant_id = $1 ORDER BY position, lower(name)",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;

    let rows: Vec<TemplateRow> = sqlx::query_as(
        "SELECT t.id, t.code, t.name, t.category_id, t.description, t.goal, t.steps,
                t.min_plan_rank, t.status, t.min_plan, t.installed_campaign_id, c.name AS category
           FROM campaign_templates t
           LEFT JOIN template_categories c ON c.id = t.category_id
          WHERE t.tenant_id = $1
          ORDER BY t.code",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;

    let as_json = |r: &TemplateRow| {
        json!({
            "id": r.id,
            "code": r.code,
            "name": r.name,
            "category_id": r.category_id,
            "category": r.category,
            "description": r.description,
            "goal": r.goal,
            "steps": r.steps,
            "step_count": r.steps.as_array().map(|a| a.len()).unwrap_or(0),
            "min_plan_rank": r.min_plan_rank,
            "min_plan": r.min_plan,
            "status": r.status,
            "installed_campaign_id": r.installed_campaign_id,
        })
    };

    let mut grouped = Vec::new();
    for cat in &cats {
        let templates: Vec<Value> = rows
            .iter()
            .filter(|r| r.category_id == Some(cat.id))
            .map(as_json)
            .collect();
        grouped.push(
            json!({"id": cat.id, "name": cat.name, "position": cat.position,
                            "templates": templates}),
        );
    }
    // A template whose category row was deleted still has to be reachable.
    let orphans: Vec<Value> = rows
        .iter()
        .filter(|r| r.category_id.is_none())
        .map(as_json)
        .collect();
    if !orphans.is_empty() {
        grouped.push(
            json!({"id": Value::Null, "name": "Uncategorised", "position": 999,
                            "templates": orphans}),
        );
    }

    let plan = gate::tenant_plan_slug(&s.db, t).await;
    let (limit, _) = gate::capacity_of_plan(&plan);
    let used = gate::used_sequences(&s.db, t).await;
    Ok(Json(json!({
        "categories": grouped,
        "capacity": {"used": used, "limit": limit, "plan": plan,
                     "plan_label": gate::plan_label(gate::rank_of_plan(&plan))},
        "count": rows.len(),
    })))
}

/// GET /api/templates/capacity — the "X of Y used" chip, on its own so a screen can poll it.
pub async fn capacity(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let plan = gate::tenant_plan_slug(&s.db, t).await;
    let (seq_limit, pb_limit) = gate::capacity_of_plan(&plan);
    let used = gate::used_sequences(&s.db, t).await;
    let playbooks: i64 = sqlx::query_scalar("SELECT count(*) FROM playbooks WHERE tenant_id = $1")
        .bind(t)
        .fetch_one(&s.db)
        .await
        .unwrap_or(0);
    Ok(Json(json!({
        "sequences": {"used": used, "limit": seq_limit},
        "playbooks": {"used": playbooks, "limit": pb_limit},
        "plan": plan,
        "plan_label": gate::plan_label(gate::rank_of_plan(&plan)),
    })))
}

#[derive(Debug, Deserialize)]
pub struct CategoryRequest {
    pub name: String,
}

/// POST /api/templates/categories
pub async fn create_category(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CategoryRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let name = crate::security::free_text::single_line(&r.name, "Category name", 80)?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO template_categories (tenant_id, name, position)
         VALUES ($1, $2, (SELECT coalesce(max(position), 0) + 1 FROM template_categories WHERE tenant_id = $1))
         RETURNING id",
    )
    .bind(t)
    .bind(&name)
    .fetch_one(&s.db)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref d) = e {
            if d.constraint() == Some("uq_template_categories_tenant_name") {
                return AppError::Duplicate(format!("Category '{name}' already exists"));
            }
        }
        AppError::Database(e)
    })?;
    Ok(Json(json!({"id": id, "name": name})))
}

/// PATCH /api/templates/categories/:id
pub async fn rename_category(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<CategoryRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let name = crate::security::free_text::single_line(&r.name, "Category name", 80)?;
    let changed = sqlx::query(
        "UPDATE template_categories SET name = $3, updated_at = now()
          WHERE id = $2 AND tenant_id = $1",
    )
    .bind(t)
    .bind(id)
    .bind(&name)
    .execute(&s.db)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref d) = e {
            if d.constraint() == Some("uq_template_categories_tenant_name") {
                return AppError::Duplicate(format!("Category '{name}' already exists"));
            }
        }
        AppError::Database(e)
    })?
    .rows_affected();
    if changed == 0 {
        return Err(AppError::NotFound("Category not found".into()));
    }
    Ok(Json(json!({"id": id, "name": name})))
}

#[derive(Debug, Deserialize)]
pub struct UpdateTemplateRequest {
    pub name: Option<String>,
    pub category_id: Option<Uuid>,
    pub description: Option<String>,
    pub goal: Option<String>,
    pub steps: Option<Value>,
}

fn clean_steps(steps: &Value) -> Result<Value, AppError> {
    let list = steps
        .as_array()
        .ok_or_else(|| AppError::Validation("Steps must be a list.".into()))?;
    if list.is_empty() {
        return Err(AppError::Validation(
            "A template needs at least one step.".into(),
        ));
    }
    let mut out = Vec::new();
    for (i, step) in list.iter().enumerate() {
        let subject = step
            .get("subject")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let body = step
            .get("body")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if body.is_empty() {
            return Err(AppError::Validation(format!(
                "Step {} has no message body.",
                i + 1
            )));
        }
        if subject.chars().count() > 300 {
            return Err(AppError::Validation(format!(
                "Step {} subject is longer than 300 characters.",
                i + 1
            )));
        }
        let delay = step.get("delay_days").and_then(|v| v.as_i64()).unwrap_or(0);
        if !(0..=365).contains(&delay) {
            return Err(AppError::Validation(format!(
                "Step {} delay must be between 0 and 365 days.",
                i + 1
            )));
        }
        out.push(json!({
            "subject": subject,
            "body": body,
            "delay_days": delay,
            "purpose": step.get("purpose").and_then(|v| v.as_str()).unwrap_or(""),
        }));
    }
    Ok(Value::Array(out))
}

/// PATCH /api/templates/:id — names, categories and steps are editable; the code is not.
pub async fn update_template(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateTemplateRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let name = match r.name.as_deref() {
        Some(raw) => Some(crate::security::free_text::single_line(
            raw,
            "Template name",
            200,
        )?),
        None => None,
    };
    let description = r
        .description
        .as_deref()
        .map(|v| crate::security::free_text::strip_nul(v))
        .map(|v| v.chars().take(2000).collect::<String>());
    let goal = r
        .goal
        .as_deref()
        .map(|v| crate::security::free_text::strip_nul(v))
        .map(|v| v.chars().take(500).collect::<String>());
    let steps = match r.steps.as_ref() {
        Some(v) => Some(clean_steps(v)?),
        None => None,
    };

    if let Some(category_id) = r.category_id {
        let owns: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM template_categories WHERE id = $1 AND tenant_id = $2)",
        )
        .bind(category_id)
        .bind(t)
        .fetch_one(&s.db)
        .await?;
        if !owns {
            return Err(AppError::NotFound("Category not found".into()));
        }
    }

    let row: Option<(Uuid, String, Value)> = sqlx::query_as(
        "UPDATE campaign_templates
            SET name = coalesce($3, name),
                category_id = coalesce($4, category_id),
                description = coalesce($5, description),
                goal = coalesce($6, goal),
                steps = coalesce($7, steps),
                updated_at = now()
          WHERE id = $2 AND tenant_id = $1
          RETURNING id, code, steps",
    )
    .bind(t)
    .bind(id)
    .bind(name)
    .bind(r.category_id)
    .bind(description)
    .bind(goal)
    .bind(steps)
    .fetch_optional(&s.db)
    .await?;
    let Some((id, code, steps)) = row else {
        return Err(AppError::NotFound("Template not found".into()));
    };
    Ok(Json(json!({"id": id, "code": code, "steps": steps})))
}

/// POST /api/templates/:id/install — create a DRAFT campaign from one template.
pub async fn install(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let uid = Uuid::parse_str(&c.sub).ok();

    let row: Option<(String, i32, String, Option<String>, Option<Uuid>)> = sqlx::query_as(
        "SELECT code, min_plan_rank, status, trigger_event, installed_campaign_id
           FROM campaign_templates WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?;
    let Some((code, min_rank, status, trigger_event, already_campaign)) = row else {
        return Err(AppError::NotFound("Template not found".into()));
    };
    if status == "archived" {
        return Err(AppError::Validation(
            "This template is archived and cannot be installed.".into(),
        ));
    }
    if already_campaign.is_some() {
        return Err(AppError::Conflict(
            "This template is already installed in this workspace.".into(),
        ));
    }

    let plan = gate::tenant_plan_slug(&s.db, t).await;
    if gate::rank_of_plan(&plan) < min_rank {
        return Err(gate::plan_refusal(min_rank, &plan));
    }
    let (used, limit) = gate::ensure_sequence_capacity(&s.db, t).await?;

    let mut conn = s.db.acquire().await?;
    let created = seed::install_one(&mut conn, t, &code, trigger_event.as_deref(), uid)
        .await
        .map_err(|e| {
            if let sqlx::Error::Database(ref d) = e {
                if d.is_unique_violation() {
                    return AppError::Duplicate(
                        "This template is already installed in this workspace.".into(),
                    );
                }
            }
            AppError::Database(e)
        })?;
    if !created {
        return Err(AppError::Conflict(
            "This template could not be installed — its row is missing.".into(),
        ));
    }

    let campaign_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT installed_campaign_id FROM campaign_templates WHERE tenant_id = $1 AND code = $2",
    )
    .bind(t)
    .bind(&code)
    .fetch_optional(&s.db)
    .await?
    .flatten();

    Ok(Json(json!({
        "installed": true,
        "code": code,
        "campaign_id": campaign_id,
        "capacity": {"used": used + 1, "limit": limit},
        "message": "Installed as a draft. Nothing is sent until you activate it.",
    })))
}
