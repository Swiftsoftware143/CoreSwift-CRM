//! Task handlers — the workspace's own task list.
//!
//! Every statement binds the caller's workspace id (`claims.aid`) as `$1`; a row that belongs to
//! another workspace answers 404 rather than 403, so the refusal never confirms the row exists.

use super::models::*;
use super::writer;
use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;

fn tenant_of(claims: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)
}

/// `YYYY-MM-DD` → a date, with a refusal that names the field instead of a 500 from the binder.
fn parse_due_date(raw: Option<&str>) -> Result<Option<chrono::NaiveDate>, AppError> {
    match raw {
        None => Ok(None),
        Some(s) if s.trim().is_empty() => Ok(None),
        Some(s) => chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
            .map(Some)
            .map_err(|_| AppError::Validation("due_date must be a date like 2026-12-05".into())),
    }
}

fn parse_priority(raw: Option<&str>, fallback: &str) -> Result<String, AppError> {
    match raw {
        None => Ok(fallback.to_string()),
        Some(p) => {
            let p = p.trim().to_ascii_lowercase();
            if TASK_PRIORITIES.contains(&p.as_str()) {
                Ok(p)
            } else {
                Err(AppError::Validation(
                    "priority must be low, normal or high".into(),
                ))
            }
        }
    }
}

/// GET /api/tasks — the list, newest work first and soonest due at the top of the open list.
pub async fn list(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(params): Query<ListTasksParams>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&claims)?;
    let status = params.status.unwrap_or_else(|| "open".into());
    if !matches!(status.as_str(), "open" | "done" | "all") {
        return Err(AppError::Validation(
            "status must be open, done or all".into(),
        ));
    }
    let limit = params.limit.unwrap_or(100).clamp(1, 200);
    let offset = params.offset.unwrap_or(0).max(0);

    // ONE literal statement with binds for both filters — `$2 = 'all'` and a nullable contact id.
    // A query BUILT at run time is refused by the pre-build gate (rule 5d), and three copies of the
    // same SQL for three status values is how they drift.
    let rows = sqlx::query_as::<_, TaskWithLead>(
        "SELECT t.id, t.title, t.notes, t.due_date, t.status, t.priority, t.contact_id, \
                NULLIF(TRIM(CONCAT(c.first_name, ' ', c.last_name)), '') AS contact_name, \
                c.email AS contact_email, \
                s.total_score AS contact_score, s.category AS contact_category, \
                t.opportunity_id, t.assigned_to, t.source, t.trigger_score, t.trigger_category, \
                t.completed_at, t.created_at, t.updated_at \
           FROM tasks t \
           LEFT JOIN contacts c ON c.id = t.contact_id AND c.tenant_id = t.tenant_id \
           LEFT JOIN scores s ON s.contact_id = t.contact_id AND s.tenant_id = t.tenant_id \
          WHERE t.tenant_id = $1 \
            AND ($2 = 'all' OR t.status = $2) \
            AND ($3::uuid IS NULL OR t.contact_id = $3) \
          ORDER BY CASE WHEN t.status = 'done' THEN 1 ELSE 0 END, \
                   t.due_date ASC NULLS LAST, t.created_at DESC \
          LIMIT $4 OFFSET $5",
    )
    .bind(tenant_id)
    .bind(&status)
    .bind(params.contact_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;

    let open: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM tasks WHERE tenant_id = $1 AND status = 'open'",
    )
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;
    let overdue: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM tasks \
          WHERE tenant_id = $1 AND status = 'open' AND due_date < CURRENT_DATE",
    )
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;
    let generated: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM tasks \
          WHERE tenant_id = $1 AND source = 'score_threshold'",
    )
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(json!({
        "tasks": rows,
        "status": status,
        "limit": limit,
        "offset": offset,
        "open_count": open,
        "overdue_count": overdue,
        "generated_count": generated,
    })))
}

/// POST /api/tasks — a person adds a task by hand.
pub async fn create(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<CreateTaskRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&claims)?;
    let title = crate::security::free_text::single_line(&req.title, "Title", 200)?;
    let notes = crate::security::free_text::optional_line(req.notes.as_deref(), "Notes", 4000)?;
    let priority = parse_priority(req.priority.as_deref(), "normal")?;
    let mut due_date = parse_due_date(req.due_date.as_deref())?;
    if due_date.is_none() {
        if let Some(days) = req.due_in_days {
            if !(0..=365).contains(&days) {
                return Err(AppError::Validation(
                    "due_in_days must be between 0 and 365".into(),
                ));
            }
            due_date = chrono::Utc::now()
                .date_naive()
                .checked_add_days(chrono::Days::new(days as u64));
        }
    }

    // A contact (and a deal) the caller names must be this workspace's — the FK would otherwise
    // accept another tenant's id and the task would point at a lead this workspace cannot see.
    if let Some(contact_id) = req.contact_id {
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
                .bind(contact_id)
                .bind(tenant_id)
                .fetch_optional(&state.db)
                .await?;
        if found.is_none() {
            return Err(AppError::NotFound(format!(
                "Contact {contact_id} not found"
            )));
        }
    }
    if let Some(opportunity_id) = req.opportunity_id {
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM opportunities WHERE id = $1 AND tenant_id = $2")
                .bind(opportunity_id)
                .bind(tenant_id)
                .fetch_optional(&state.db)
                .await?;
        if found.is_none() {
            return Err(AppError::NotFound(format!(
                "Deal {opportunity_id} not found"
            )));
        }
    }

    let created_by = Uuid::parse_str(&claims.sub).ok();
    let new = NewTask {
        title,
        notes,
        due_date,
        priority,
        contact_id: req.contact_id,
        opportunity_id: req.opportunity_id,
        assigned_to: req.assigned_to,
        created_by,
        source: "manual".to_string(),
        source_key: None,
        trigger_score: None,
        trigger_category: None,
    };
    let task = writer::insert(&state.db, tenant_id, &new)
        .await?
        .ok_or_else(|| AppError::Conflict("That task already exists".into()))?;
    Ok((StatusCode::CREATED, Json(json!(task))))
}

/// GET /api/tasks/:id — one task. Another workspace's id answers 404.
pub async fn get_one(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&claims)?;
    let task = sqlx::query_as::<_, Task>(concat!(
        "SELECT ",
        task_columns!(),
        " FROM tasks WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Task {id} not found")))?;
    Ok(Json(json!(task)))
}

/// PATCH /api/tasks/:id — change what is given, leave the rest alone.
pub async fn update(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateTaskRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&claims)?;

    let title = match req.title.as_deref() {
        Some(t) => Some(crate::security::free_text::single_line(t, "Title", 200)?),
        None => None,
    };
    let notes = crate::security::free_text::optional_line(req.notes.as_deref(), "Notes", 4000)?;
    let priority = match req.priority.as_deref() {
        Some(p) => Some(parse_priority(Some(p), "normal")?),
        None => None,
    };
    let due_date = parse_due_date(req.due_date.as_deref())?;

    if let Some(contact_id) = req.contact_id {
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
                .bind(contact_id)
                .bind(tenant_id)
                .fetch_optional(&state.db)
                .await?;
        if found.is_none() {
            return Err(AppError::NotFound(format!(
                "Contact {contact_id} not found"
            )));
        }
    }

    let task = sqlx::query_as::<_, Task>(concat!(
        "UPDATE tasks SET \
            title = COALESCE($3, title), \
            notes = COALESCE($4, notes), \
            due_date = COALESCE($5, due_date), \
            priority = COALESCE($6, priority), \
            contact_id = COALESCE($7, contact_id), \
            opportunity_id = COALESCE($8, opportunity_id), \
            assigned_to = COALESCE($9, assigned_to), \
            updated_at = NOW() \
          WHERE id = $1 AND tenant_id = $2 \
          RETURNING ",
        task_columns!()
    ))
    .bind(id)
    .bind(tenant_id)
    .bind(title)
    .bind(notes)
    .bind(due_date)
    .bind(priority)
    .bind(req.contact_id)
    .bind(req.opportunity_id)
    .bind(req.assigned_to)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Task {id} not found")))?;
    Ok(Json(json!(task)))
}

/// POST /api/tasks/:id/complete — stamp it done. `status` and `completed_at` are written together
/// so the row can never be "done" with no completion time (the table's CHECK enforces it too).
pub async fn complete(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&claims)?;
    let task = sqlx::query_as::<_, Task>(concat!(
        "UPDATE tasks SET status = 'done', completed_at = COALESCE(completed_at, NOW()), \
                updated_at = NOW() \
          WHERE id = $1 AND tenant_id = $2 \
          RETURNING ",
        task_columns!()
    ))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Task {id} not found")))?;
    Ok(Json(json!(task)))
}

/// POST /api/tasks/:id/reopen — clear the stamp with the status.
pub async fn reopen(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&claims)?;
    let task = sqlx::query_as::<_, Task>(concat!(
        "UPDATE tasks SET status = 'open', completed_at = NULL, updated_at = NOW() \
          WHERE id = $1 AND tenant_id = $2 \
          RETURNING ",
        task_columns!()
    ))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Task {id} not found")))?;
    Ok(Json(json!(task)))
}

/// DELETE /api/tasks/:id — remove it. Answers `{"deleted": true}` so the console can tell a real
/// delete from a no-op, and 404 when the id is not this workspace's.
pub async fn delete_one(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&claims)?;
    let gone: Option<Uuid> =
        sqlx::query_scalar("DELETE FROM tasks WHERE id = $1 AND tenant_id = $2 RETURNING id")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await?;
    if gone.is_none() {
        return Err(AppError::NotFound(format!("Task {id} not found")));
    }
    Ok(Json(json!({ "deleted": true, "id": id })))
}
