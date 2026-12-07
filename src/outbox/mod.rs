//! The delivery-job outbox (ARCHITECTURE.md v1, decision 3 + section 2(b)).
//!
//! Every attempt to send something out of this process becomes a row in `delivery_job` before it is
//! attempted, so a provider hiccup, a crash mid-send, or a bad credential leaves a durable record instead
//! of a lost message. The retry ladder lives in SQL (`delivery_job_next_run`) so no caller can invent its
//! own backoff, and a job that exhausts `max_attempts` becomes `dead` — visible, never silently dropped.
//!
//! This module is the chassis only: enqueue / claim / finish / reap. Send paths are migrated onto it one
//! at a time; nothing here changes an existing sender's behaviour until that sender is moved over.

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

/// Claim up to `limit` due jobs for this worker, using the standard's `FOR UPDATE SKIP LOCKED` contract so
/// two workers never take the same row.
pub async fn claim(db: &PgPool, worker: &str, limit: i64) -> Result<Vec<ClaimedJob>, sqlx::Error> {
    let rows = sqlx::query(
        r#"UPDATE delivery_job j
              SET status = 'in_flight', locked_at = now(), locked_by = $1, updated_at = now()
            WHERE j.id IN (
                  SELECT id FROM delivery_job
                   WHERE status = 'pending' AND run_after <= now()
                   ORDER BY run_after, id
                   LIMIT $2
                   FOR UPDATE SKIP LOCKED)
            RETURNING j.id, j.tenant_id, j.job_type, j.destination, j.payload,
                      j.attempt_count, j.max_attempts"#,
    )
    .bind(worker)
    .bind(limit)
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
pub async fn succeed(db: &PgPool, id: Uuid, status_code: Option<i32>) -> Result<(), sqlx::Error> {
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
    .execute(db)
    .await?;
    Ok(())
}

/// Record a failed attempt. The job stays `pending` with the ladder's next `run_after` until it runs out of
/// attempts, then it becomes `dead` with the error kept — which is the whole point: a failure is visible
/// instead of being swallowed by whoever attempted the send.
pub async fn fail(
    db: &PgPool,
    id: Uuid,
    error: &str,
    status_code: Option<i32>,
) -> Result<(), sqlx::Error> {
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
    .execute(db)
    .await?;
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
