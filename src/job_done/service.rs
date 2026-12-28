//! "Mark job done" (kanban t_7b2f3629) — the operator action on a deal and on a booking that
//! starts the JobDone automation trigger.
//!
//! One mark per job: `job_done_at` is stamped only where it is still NULL, so pressing the button
//! twice (or a booking being marked from two screens) writes one timestamp, one timeline row and
//! ONE automation entry. The trigger itself is fired by [`crate::automation::engine::fire_job_done`].

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

pub struct Marked {
    pub contact_id: Option<Uuid>,
    pub job_done_at: DateTime<Utc>,
    pub already_done: bool,
    pub automations_started: usize,
}

/// A deal or a booking was marked done.
pub async fn mark(
    db: &PgPool,
    tenant_id: Uuid,
    actor: Option<Uuid>,
    kind: &str,
    id: Uuid,
) -> Result<Marked, AppError> {
    let (contact_id, job_done_at, already_done) = match kind {
        "deal" => mark_deal(db, tenant_id, actor, id).await?,
        "booking" => mark_booking(db, tenant_id, actor, id).await?,
        other => {
            return Err(AppError::Validation(format!(
                "kind must be 'deal' or 'booking', not '{other}'"
            )))
        }
    };

    if already_done {
        return Ok(Marked {
            contact_id,
            job_done_at,
            already_done: true,
            automations_started: 0,
        });
    }

    // The contact's own timeline carries the mark (the same shape the other contact events use).
    let label = if kind == "deal" { "Deal" } else { "Booking" };
    if let Some(cid) = contact_id {
        let _ = sqlx::query(
            "INSERT INTO events (id, tenant_id, title, description, event_type, source, \
                    entity_type, entity_id, contact_id, payload, created_at) \
             VALUES (gen_random_uuid(), $1, $2, $3, 'job_done', 'job_done', 'contact', $4, $4, $5, NOW())",
        )
        .bind(tenant_id)
        .bind("Job marked done")
        .bind(format!("{label} marked done — the review and referral requests can start."))
        .bind(cid)
        .bind(json!({ "kind": kind, "id": id, "marked_by": actor }))
        .execute(db)
        .await;
    }

    let automations_started = match contact_id {
        Some(cid) => crate::automation::engine::fire_job_done(db, tenant_id, cid, "job_done").await,
        None => 0,
    };

    Ok(Marked {
        contact_id,
        job_done_at,
        already_done: false,
        automations_started,
    })
}

async fn mark_deal(
    db: &PgPool,
    tenant_id: Uuid,
    actor: Option<Uuid>,
    id: Uuid,
) -> Result<(Option<Uuid>, DateTime<Utc>, bool), AppError> {
    let updated: Option<(Option<Uuid>, DateTime<Utc>)> = sqlx::query_as(
        "UPDATE opportunities \
            SET job_done_at = NOW(), job_done_by = COALESCE(job_done_by, $3), updated_at = NOW() \
          WHERE id = $1 AND tenant_id = $2 AND job_done_at IS NULL \
         RETURNING contact_id, job_done_at",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(actor)
    .fetch_optional(db)
    .await?;
    if let Some((contact_id, at)) = updated {
        return Ok((contact_id, at, false));
    }
    let existing: Option<(Option<DateTime<Utc>>, Option<Uuid>)> = sqlx::query_as(
        "SELECT job_done_at, contact_id FROM opportunities WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    match existing {
        Some((Some(at), contact_id)) => Ok((contact_id, at, true)),
        Some((None, _)) => Err(AppError::Internal(
            "the deal could not be marked done".into(),
        )),
        None => Err(AppError::NotFound(
            "that deal is not on this account".into(),
        )),
    }
}

async fn mark_booking(
    db: &PgPool,
    tenant_id: Uuid,
    actor: Option<Uuid>,
    id: Uuid,
) -> Result<(Option<Uuid>, DateTime<Utc>, bool), AppError> {
    let updated: Option<(Option<Uuid>, DateTime<Utc>)> = sqlx::query_as(
        "UPDATE booking_orders \
            SET job_done_at = NOW(), job_done_by = COALESCE(job_done_by, $3) \
          WHERE id = $1 AND tenant_id = $2 AND job_done_at IS NULL \
         RETURNING contact_id, job_done_at",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(actor)
    .fetch_optional(db)
    .await?;
    if let Some((contact_id, at)) = updated {
        return Ok((contact_id, at, false));
    }
    let existing: Option<(Option<DateTime<Utc>>, Option<Uuid>, Option<String>)> = sqlx::query_as(
        "SELECT job_done_at, contact_id, customer_email FROM booking_orders \
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    match existing {
        Some((Some(at), contact_id, _)) => Ok((contact_id, at, true)),
        Some((None, None, email)) => {
            // The booking was made without a contact: tie it by the email the booking carries. No
            // email at all means there is nobody to send to — refuse with the sentence that says so.
            let email = email
                .as_deref()
                .map(str::trim)
                .filter(|e| !e.is_empty())
                .ok_or_else(|| {
                    AppError::Validation(
                        "This booking has no customer email on file, so there is nobody to send a \
                         review request to."
                            .into(),
                    )
                })?;
            let found: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) \
                  ORDER BY created_at ASC LIMIT 1",
            )
            .bind(tenant_id)
            .bind(email)
            .fetch_optional(db)
            .await?;
            let cid = found.ok_or_else(|| {
                AppError::Validation(
                    "This booking's customer is not on this account's contacts yet — add the \
                     contact first."
                        .into(),
                )
            })?;
            let at: DateTime<Utc> = sqlx::query_scalar(
                "UPDATE booking_orders SET job_done_at = NOW(), \
                        job_done_by = COALESCE(job_done_by, $3), contact_id = $4 \
                  WHERE id = $1 AND tenant_id = $2 RETURNING job_done_at",
            )
            .bind(id)
            .bind(tenant_id)
            .bind(actor)
            .bind(cid)
            .fetch_one(db)
            .await?;
            Ok((Some(cid), at, false))
        }
        Some((None, Some(cid), _)) => {
            let at: DateTime<Utc> = sqlx::query_scalar(
                "UPDATE booking_orders SET job_done_at = NOW(), \
                        job_done_by = COALESCE(job_done_by, $3) \
                  WHERE id = $1 AND tenant_id = $2 RETURNING job_done_at",
            )
            .bind(id)
            .bind(tenant_id)
            .bind(actor)
            .fetch_one(db)
            .await?;
            Ok((Some(cid), at, false))
        }
        None => Err(AppError::NotFound(
            "that booking is not on this account".into(),
        )),
    }
}

pub fn marked_json(kind: &str, id: Uuid, m: &Marked) -> Value {
    json!({
        "kind": kind,
        "id": id,
        "contact_id": m.contact_id,
        "job_done_at": m.job_done_at,
        "already_done": m.already_done,
        "automations_started": m.automations_started,
    })
}
