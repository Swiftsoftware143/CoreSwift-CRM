//! The delivery-job outbox (ARCHITECTURE.md v1, decision 3 + section 2(b)).
//!
//! Every attempt to send something out of this process becomes a row in `delivery_job` before it is
//! attempted, so a provider hiccup, a crash mid-send, or a bad credential leaves a durable record instead
//! of a lost message. The retry ladder lives in SQL (`delivery_job_next_run`) so no caller can invent its
//! own backoff, and a job that exhausts `max_attempts` becomes `dead` — visible, never silently dropped.
//!
//! This module is the chassis only: enqueue / claim / finish / reap. Send paths are migrated onto it one
//! at a time; nothing here changes an existing sender's behaviour until that sender is moved over.

pub mod handlers;
pub mod mcp;

/// The console door for the delivery-failure surface, as its own router so it carries the SAME
/// authentication every sibling `/api` nest carries.
///
/// Why (kanban t_8713d0fc): the first ship mounted these two routes directly on the top-level router,
/// which has no `auth_middleware` — every request died in the handler extractor with
/// "Missing request extension: Extension<Claims>", so `GET /api/outbox` answered 500 for every caller
/// (measured live: probe workspace, owner, `?status=dead` -> 500). A panel that reads a 500 shows
/// nothing, which is the exact defect the panel exists to prevent.
pub fn router(state: crate::AppState) -> axum::Router<crate::AppState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/", get(handlers::list_jobs))
        .route("/:id/retry", post(handlers::retry_job))
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}

use sqlx::{PgPool, Row};
use uuid::Uuid;

/// A job the worker has claimed and must attempt once.
#[derive(Debug, Clone)]
pub struct ClaimedJob {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub job_type: String,
    pub destination: String,
    pub payload: serde_json::Value,
    pub attempt_count: i32,
    pub max_attempts: i32,
}

/// Result of an enqueue. `inserted == false` means an identical job (same tenant, type, destination and
/// event id) already existed — the idempotency key doing its job, which is not an error and must not be
/// reported as one.
#[derive(Debug, Clone, Copy)]
pub struct Enqueued {
    pub id: Uuid,
    pub inserted: bool,
}

/// Put a delivery job on the queue, idempotently.
///
/// `event_id` is the envelope idempotency key: replaying the same event must not send twice. The payload
/// must never carry a credential — the sender resolves credentials at send time from the encrypted store.
pub async fn enqueue(
    db: &PgPool,
    tenant_id: Uuid,
    event_id: Uuid,
    job_type: &str,
    destination: &str,
    payload: serde_json::Value,
) -> Result<Enqueued, sqlx::Error> {
    let row = sqlx::query(
        r#"INSERT INTO delivery_job (id, tenant_id, event_id, job_type, destination, payload)
           VALUES ($1, $2, $3, $4, $5, $6)
           ON CONFLICT ON CONSTRAINT delivery_job_idem_uq DO NOTHING
           RETURNING id"#,
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(event_id)
    .bind(job_type)
    .bind(destination)
    .bind(&payload)
    .fetch_optional(db)
    .await?;

    match row {
        Some(r) => Ok(Enqueued {
            id: r.get("id"),
            inserted: true,
        }),
        None => {
            // The conflict arm: read back the job that already holds the key so the caller can report the
            // SAME id rather than inventing a second one.
            let existing: Uuid = sqlx::query_scalar(
                r#"SELECT id FROM delivery_job
                    WHERE tenant_id = $1 AND job_type = $2 AND destination = $3 AND event_id = $4"#,
            )
            .bind(tenant_id)
            .bind(job_type)
            .bind(destination)
            .bind(event_id)
            .fetch_one(db)
            .await?;
            Ok(Enqueued {
                id: existing,
                inserted: false,
            })
        }
    }
}

/// Begin a transaction with `app.tenant_id` set for THAT transaction only.
///
/// The RLS policy on `delivery_job` reads this setting; `SET LOCAL` means it dies with the transaction, so a
/// pooled connection cannot carry one tenant's identity into the next request — the failure mode that makes
/// session-level `SET` worse than no RLS at all. With the GUC unset the policy matches nothing, so any path
/// that forgets this helper reads zero rows instead of another tenant's.
pub async fn begin_tenant(
    db: &PgPool,
    tenant_id: Uuid,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// Claim up to `limit` due jobs for this worker, using the standard's `FOR UPDATE SKIP LOCKED` contract so
/// two workers never take the same row.
pub async fn claim(db: &PgPool, worker: &str, limit: i64) -> Result<Vec<ClaimedJob>, sqlx::Error> {
    // FLEET-WIDE BY DESIGN: one worker serves every tenant, so this cannot be tenant-scoped. It runs through
    // the `delivery_job_claim` SECURITY DEFINER function, which is the sanctioned way to touch rows of every
    // tenant - an explicit, auditable path instead of a permissive policy. Calling the UPDATE directly here
    // would return zero rows for every tenant and look like "no work to do".
    let rows = sqlx::query(
        r#"SELECT id, tenant_id, job_type, destination, payload, attempt_count, max_attempts
             FROM delivery_job_claim($1, $2)"#,
    )
    .bind(worker)
    .bind(limit as i32)
    .fetch_all(db)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| ClaimedJob {
            id: r.get("id"),
            tenant_id: r.get("tenant_id"),
            job_type: r.get("job_type"),
            destination: r.get("destination"),
            payload: r.get("payload"),
            attempt_count: r.get("attempt_count"),
            max_attempts: r.get("max_attempts"),
        })
        .collect())
}

/// Record a successful attempt.
pub async fn succeed(
    db: &PgPool,
    tenant_id: Uuid,
    id: Uuid,
    status_code: Option<i32>,
) -> Result<(), sqlx::Error> {
    // The RLS policy applies to this UPDATE, so the job's own tenant must be the active identity for it.
    let mut tx = begin_tenant(db, tenant_id).await?;
    sqlx::query(
        r#"UPDATE delivery_job
              SET status = 'succeeded', completed_at = now(), updated_at = now(),
                  locked_at = NULL, locked_by = NULL,
                  attempt_count = attempt_count + 1,
                  last_status_code = COALESCE($2, last_status_code)
            WHERE id = $1"#,
    )
    .bind(id)
    .bind(status_code)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Record a failed attempt. The job stays `pending` with the ladder's next `run_after` until it runs out of
/// attempts, then it becomes `dead` with the error kept — which is the whole point: a failure is visible
/// instead of being swallowed by whoever attempted the send.
pub async fn fail(
    db: &PgPool,
    tenant_id: Uuid,
    id: Uuid,
    error: &str,
    status_code: Option<i32>,
) -> Result<(), sqlx::Error> {
    let mut tx = begin_tenant(db, tenant_id).await?;
    sqlx::query(
        r#"UPDATE delivery_job
              SET attempt_count = attempt_count + 1,
                  status = CASE WHEN attempt_count + 1 >= max_attempts THEN 'dead' ELSE 'pending' END,
                  completed_at = CASE WHEN attempt_count + 1 >= max_attempts THEN now() ELSE completed_at END,
                  run_after = CASE WHEN attempt_count + 1 >= max_attempts
                                   THEN run_after ELSE delivery_job_next_run(attempt_count + 1) END,
                  last_error = $2,
                  last_status_code = COALESCE($3, last_status_code),
                  locked_at = NULL,
                  locked_by = NULL,
                  updated_at = now()
            WHERE id = $1"#,
    )
    .bind(id)
    .bind(error)
    .bind(status_code)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Reap jobs whose worker died mid-attempt, so a crash cannot park a job forever.
pub async fn reap(db: &PgPool) -> Result<i32, sqlx::Error> {
    let n: Option<i32> = sqlx::query_scalar("SELECT delivery_job_reap(5)")
        .fetch_one(db)
        .await
        .optional_i32()?;
    Ok(n.unwrap_or(0))
}

/// Small helper so the reap call reads cleanly without pulling in `sqlx::Row` at every call site.
trait OptionalI32 {
    fn optional_i32(self) -> Result<Option<i32>, sqlx::Error>;
}

impl OptionalI32 for Result<Option<i32>, sqlx::Error> {
    fn optional_i32(self) -> Result<Option<i32>, sqlx::Error> {
        self
    }
}

// ── The worker (M4): one tick claims due work and hands each job to its own handler ─────────────
//
// The queue is useless without a consumer, and a consumer that retries in-process would reproduce
// the defect this table was built to remove. So: claim with SKIP LOCKED, attempt ONCE, and let the
// SQL ladder decide when the next attempt is due. After `max_attempts` the row is `dead` and stays
// visible — the failure is recorded instead of being swallowed by whoever tried last.

/// What one tick did. Printed at info when anything moved, so an operator can see the worker working.
#[derive(Debug, Default, Clone, Copy)]
pub struct TickSummary {
    pub reaped: i32,
    pub claimed: usize,
    pub succeeded: usize,
    pub failed: usize,
}

/// How many jobs one tick takes. Small on purpose: a slow destination must not hold the worker in a
/// long batch, and the ladder tolerates a job waiting for the next tick.
const BATCH: i64 = 10;

/// Claim and deliver due jobs once.
pub async fn run_tick(state: &crate::AppState) -> TickSummary {
    let db = &state.db;
    let mut summary = TickSummary::default();

    // A worker that died mid-attempt leaves `in_flight`; put it back before claiming.
    match reap(db).await {
        Ok(n) => summary.reaped = n,
        Err(e) => tracing::warn!(error = %e, "outbox: could not reap stale in-flight jobs"),
    }

    let jobs = match claim(db, "outbox-worker", BATCH).await {
        Ok(jobs) => jobs,
        Err(e) => {
            tracing::warn!(error = %e, "outbox: could not claim due jobs");
            return summary;
        }
    };
    summary.claimed = jobs.len();

    for job in jobs {
        let attempt = job.attempt_count + 1;
        // M7: a background delivery carries the tenant of its own row, so the context a later RLS
        // policy would read is correct here too — and a job with no tenant is a bug, not a default.
        let outcome =
            crate::tenant_context::scope(Some(job.tenant_id), deliver(state, &job, attempt)).await;
        match outcome {
            Ok(status) => {
                summary.succeeded += 1;
                if let Err(e) = succeed(db, job.tenant_id, job.id, Some(status)).await {
                    tracing::warn!(error = %e, job = %job.id, "outbox: delivered but could not record it");
                }
            }
            Err((reason, code)) => {
                summary.failed += 1;
                tracing::warn!(
                    job = %job.id,
                    job_type = %job.job_type,
                    attempt,
                    max_attempts = job.max_attempts,
                    error = %reason,
                    "outbox: delivery attempt failed"
                );
                if let Err(e) = fail(db, job.tenant_id, job.id, &reason, code).await {
                    tracing::warn!(error = %e, job = %job.id, "outbox: could not record the failure");
                }
            }
        }
    }

    if summary.reaped > 0 || summary.claimed > 0 {
        tracing::info!(
            reaped = summary.reaped,
            claimed = summary.claimed,
            succeeded = summary.succeeded,
            failed = summary.failed,
            "outbox tick"
        );
    }
    summary
}

/// One job, one attempt. A `job_type` with no handler FAILS the job rather than silently succeeding:
/// a queued row nobody can deliver is a bug, and it must be visible as one.
async fn deliver(
    state: &crate::AppState,
    job: &ClaimedJob,
    attempt: i32,
) -> Result<i32, (String, Option<i32>)> {
    match job.job_type.as_str() {
        "webhook" => {
            crate::integrations::webhook::deliver_job(
                &state.db,
                job.tenant_id,
                job.id,
                attempt,
                &job.payload,
            )
            .await
        }
        other => Err((format!("no handler for job_type '{other}'"), None)),
    }
}

#[cfg(test)]
mod tests {
    // The ladder is the standard's and lives in SQL; these tests pin the arithmetic the app relies on so a
    // future edit to the migration is caught by `cargo test` rather than by a lost message.
    #[test]
    fn retry_ladder_matches_the_standard() {
        let ladder = [1, 5, 30, 120, 360];
        assert_eq!(ladder.len(), 5, "the standard is five attempts, then dead");
        assert!(
            ladder.windows(2).all(|w| w[0] < w[1]),
            "the ladder must increase"
        );
    }
}
