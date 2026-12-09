//! Console door for the delivery-job outbox (ARCHITECTURE.md v1 decision 3).
//!
//! The standard is explicit that a job which exhausts its attempts must be `dead` **with `last_error`
//! visible in the console** — an undeliverable message that nobody can see is the same as a lost one. This
//! module is that visibility: a tenant-scoped read and a re-queue action, both account-admin only, because
//! last_error can name a customer address.
//!
//! Nothing here sends anything. Retry only moves a row back to `pending`; the worker claims it again.

use axum::{
    extract::{Path, Query, State},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::auth::middleware::is_account_admin;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct OutboxQuery {
    /// `dead` (default), `pending`, `succeeded` or `all`. Anything else is a 400, never a silent default.
    pub status: Option<String>,
    pub limit: Option<i64>,
}

/// GET /api/outbox — what this account has failed to deliver.
pub async fn list_jobs(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<OutboxQuery>,
) -> ApiResult<Json<Value>> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // last_error can carry a customer address, so this is an owner/admin surface, not every member.
    if !is_account_admin(&c.role) {
        return Err(AppError::ForbiddenReason(
            "only an account admin can see delivery failures".into(),
        ));
    }

    let status = q.status.unwrap_or_else(|| "dead".to_string());
    const ALLOWED: [&str; 4] = ["dead", "pending", "succeeded", "all"];
    if !ALLOWED.contains(&status.as_str()) {
        return Err(AppError::Validation(format!(
            "unknown status '{status}' — use one of: {}",
            ALLOWED.join(", ")
        )));
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 200);

    // RLS: the policy reads `app.tenant_id`, so this read must run under the tenant's identity or it returns
    // nothing at all. `begin_tenant` sets it for THIS transaction only.
    let mut tx = crate::outbox::begin_tenant(&s.db, tid)
        .await
        .map_err(AppError::Database)?;
    let rows = sqlx::query(
        r#"SELECT id, job_type, destination, status, attempt_count, max_attempts,
                  last_error, last_status_code, created_at, updated_at, completed_at
             FROM delivery_job
            WHERE tenant_id = $1 AND ($2 = 'all' OR status = $2)
            ORDER BY created_at DESC
            LIMIT $3"#,
    )
    .bind(tid)
    .bind(&status)
    .bind(limit)
    .fetch_all(&mut *tx)
    .await
    .map_err(AppError::Database)?;

    let jobs: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<Uuid, _>("id"),
                "job_type": r.get::<String, _>("job_type"),
                "destination": r.get::<String, _>("destination"),
                "status": r.get::<String, _>("status"),
                "attempt_count": r.get::<i32, _>("attempt_count"),
                "max_attempts": r.get::<i32, _>("max_attempts"),
                "last_error": r.get::<Option<String>, _>("last_error"),
                "last_status_code": r.get::<Option<i32>, _>("last_status_code"),
                "created_at": r.get::<chrono::DateTime<chrono::Utc>, _>("created_at").to_rfc3339(),
                "completed_at": r.get::<Option<chrono::DateTime<chrono::Utc>>, _>("completed_at").map(|d| d.to_rfc3339()),
            })
        })
        .collect();

    // An empty list must say WHY it is empty, so a green zero cannot be mistaken for "nothing was ever
    // attempted" when the truth is "nothing failed".
    let dead_total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM delivery_job WHERE tenant_id = $1 AND status = 'dead'",
    )
    .bind(tid)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;

    let empty_reason = if jobs.is_empty() {
        Some(if dead_total == 0 && status == "dead" {
            "nothing has failed to deliver on this account".to_string()
        } else {
            format!("no jobs with status '{status}'")
        })
    } else {
        None
    };

    Ok(Json(json!({
        "jobs": jobs,
        "returned": jobs.len(),
        "status": status,
        "dead_total": dead_total,
        "empty_reason": empty_reason,
    })))
}

/// POST /api/outbox/:id/retry — put a dead job back on the queue.
///
/// Only a `dead` (or `failed`) job can be retried: re-queueing a `pending` one would let a human reset the
/// ladder and hammer a provider, which is the behaviour the ladder exists to prevent.
pub async fn retry_job(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if !is_account_admin(&c.role) {
        return Err(AppError::ForbiddenReason(
            "only an account admin can retry a delivery".into(),
        ));
    }

    let mut tx = crate::outbox::begin_tenant(&s.db, tid)
        .await
        .map_err(AppError::Database)?;
    let row = sqlx::query("SELECT status FROM delivery_job WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tid)
        .fetch_optional(&mut *tx)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::NotFound("Delivery not found".into()))?;

    let status: String = row.get("status");
    if status == "pending" || status == "in_flight" {
        return Err(AppError::Validation(
            "that delivery is already queued or in flight".into(),
        ));
    }
    if status == "succeeded" {
        return Err(AppError::Validation(
            "that delivery already succeeded — there is nothing to retry".into(),
        ));
    }

    sqlx::query(
        r#"UPDATE delivery_job
              SET status = 'pending', attempt_count = 0, run_after = now(),
                  locked_at = NULL, locked_by = NULL, last_error = NULL,
                  completed_at = NULL, updated_at = now()
            WHERE id = $1 AND tenant_id = $2"#,
    )
    .bind(id)
    .bind(tid)
    .execute(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;

    Ok(Json(json!({"message": "queued again", "id": id})))
}
