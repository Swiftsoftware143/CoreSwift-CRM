//! DISPATCH ARM — the fulfilment half of a directory booking (kanban t_e5e36ed6, David 2026-12-30).
//!
//! CoreSwift owns the BOOKING; dispatch owns the WORK. This module is the one place the job's
//! STATUS MACHINE lives, so every door (the issued-key API, the console, a future subcontractor
//! portal) moves a job through exactly the same steps in exactly the same order.
//!
//! THE MACHINE (forward-only, one door per step):
//!
//! ```text
//! booked → assigned → accepted → en_route → in_progress → done → paid
//! ```
//!
//! `done` NEVER means paid: finishing the work writes a PENDING payout, and the job only reaches
//! `paid` when that payout is confirmed. A job may be cancelled from any state it has not yet
//! finished.
//!
//! SHIPS OFF: [`dispatch_enabled`] reads `tenants.settings -> dispatch -> enabled`. Absent means
//! off, so a workspace gets the honest 503 sentence from every job door and an empty contractor
//! list until its owner switches dispatch on — never a 404 and never a silent empty answer.

use crate::errors::AppError;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// The sentence every job door answers while dispatch is off for the account.
pub const DISPATCH_OFF: &str = "Dispatch is not switched on for this account yet.";

/// Every status a job can be in, in the order the machine allows.
pub const STATUSES: [&str; 8] = [
    "booked",
    "assigned",
    "accepted",
    "en_route",
    "in_progress",
    "done",
    "paid",
    "cancelled",
];

/// Is dispatch switched on for this workspace? Absent setting = off (the default for every
/// account, including a brand-new one).
pub async fn dispatch_enabled(db: &PgPool, tenant_id: Uuid) -> bool {
    let raw: Option<Value> = sqlx::query_scalar("SELECT settings FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
    raw.as_ref()
        .and_then(|s| s.get("dispatch"))
        .and_then(|d| d.get("enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// The per-account dispatch settings, read from `tenants.settings -> dispatch`.
///
/// `enabled` is ABSENT until the owner switches it on (absent = off, for every account including a
/// brand-new one). `accept_minutes` is how long a subcontractor has to accept a job before the
/// board paints it red — a setting, never a constant in the code.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct DispatchSettings {
    pub enabled: bool,
    pub accept_minutes: i64,
}

impl Default for DispatchSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            accept_minutes: 60,
        }
    }
}

/// Never below 5 minutes: a deadline shorter than that would paint every job red before anybody
/// could have seen the text message.
pub const MIN_ACCEPT_MINUTES: i64 = 5;
/// A day is long enough to be meaningless as an acceptance deadline.
pub const MAX_ACCEPT_MINUTES: i64 = 1440;

pub async fn read_settings(db: &PgPool, tenant_id: Uuid) -> DispatchSettings {
    let raw: Option<Value> = sqlx::query_scalar("SELECT settings FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
    let mut out = DispatchSettings::default();
    if let Some(d) = raw.as_ref().and_then(|s| s.get("dispatch")) {
        if let Some(e) = d.get("enabled").and_then(|v| v.as_bool()) {
            out.enabled = e;
        }
        if let Some(m) = d.get("accept_minutes").and_then(|v| v.as_i64()) {
            out.accept_minutes = m.clamp(MIN_ACCEPT_MINUTES, MAX_ACCEPT_MINUTES);
        }
    }
    out
}

/// Write both settings back onto the account in ONE jsonb merge, so a save can never leave the
/// account with `enabled` from one save and `accept_minutes` from another.
pub async fn write_settings(
    db: &PgPool,
    tenant_id: Uuid,
    s: &DispatchSettings,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE tenants
            SET settings = jsonb_set(
                    COALESCE(settings, '{}'::jsonb),
                    '{dispatch}',
                    jsonb_build_object('enabled', $2::boolean, 'accept_minutes', $3::bigint),
                    true),
                updated_at = now()
          WHERE id = $1",
    )
    .bind(tenant_id)
    .bind(s.enabled)
    .bind(
        s.accept_minutes
            .clamp(MIN_ACCEPT_MINUTES, MAX_ACCEPT_MINUTES),
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Refuse the caller with the plain sentence while dispatch is off.
pub async fn require_enabled(db: &PgPool, tenant_id: Uuid) -> Result<(), AppError> {
    if dispatch_enabled(db, tenant_id).await {
        Ok(())
    } else {
        Err(AppError::ServiceUnavailable(DISPATCH_OFF.to_string()))
    }
}

/// The step one action takes, as `(required_from, to)`.
pub fn step(action: &str) -> Option<(&'static str, &'static str)> {
    match action {
        "assign" => Some(("booked", "assigned")),
        "accept" => Some(("assigned", "accepted")),
        "en_route" => Some(("accepted", "en_route")),
        "start" => Some(("en_route", "in_progress")),
        "complete" => Some(("in_progress", "done")),
        "settle" => Some(("done", "paid")),
        _ => None,
    }
}

/// One job as the API answers it: the field list the directory was given, verbatim.
pub async fn load_job(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
) -> Result<Option<Value>, sqlx::Error> {
    let row = sqlx::query(
        r#"SELECT id, booking_id, customer, niche, scheduled_at, location, status,
                  subcontractor_id, paid, accept_by, pay_cents, created_at, updated_at
             FROM dispatch_jobs
            WHERE id = $1 AND tenant_id = $2"#,
    )
    .bind(job_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    let proof = sqlx::query(
        r#"SELECT photo_url, gps, created_at
             FROM dispatch_job_proof
            WHERE tenant_id = $1 AND job_id = $2
            ORDER BY created_at ASC"#,
    )
    .bind(tenant_id)
    .bind(job_id)
    .fetch_all(db)
    .await?;

    let photos: Vec<Value> = proof
        .iter()
        .map(|p| {
            json!({
                "photo_url": p.get::<String, _>("photo_url"),
                "gps": p.get::<Option<Value>, _>("gps"),
                "at": p.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
            })
        })
        .collect();
    let gps = proof
        .iter()
        .rev()
        .find_map(|p| p.get::<Option<Value>, _>("gps"));

    let payout = sqlx::query(
        r#"SELECT amount_cents, currency, status, paid_at
             FROM dispatch_payouts
            WHERE tenant_id = $1 AND job_id = $2"#,
    )
    .bind(tenant_id)
    .bind(job_id)
    .fetch_optional(db)
    .await?;

    let mut out = json!({
        "id": row.get::<Uuid, _>("id"),
        "booking_id": row.get::<String, _>("booking_id"),
        "customer": row.get::<Value, _>("customer"),
        "niche": row.get::<String, _>("niche"),
        "scheduled_at": row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("scheduled_at"),
        "location": row.get::<Value, _>("location"),
        "status": row.get::<String, _>("status"),
        "subcontractor_id": row.get::<Option<Uuid>, _>("subcontractor_id"),
        "paid": row.get::<bool, _>("paid"),
        "accept_by": row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("accept_by"),
        "pay_cents": row.get::<Option<i64>, _>("pay_cents"),
        "proof": { "photos": photos, "gps": gps },
        "created_at": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
        "updated_at": row.get::<chrono::DateTime<chrono::Utc>, _>("updated_at"),
    });

    // RED on the owner's board: sent to a subcontractor and still not accepted when the deadline
    // passed. Computed here so every door (board, job read, the directory) agrees on the answer.
    let overdue = row.get::<String, _>("status") == "assigned"
        && row
            .get::<Option<chrono::DateTime<chrono::Utc>>, _>("accept_by")
            .is_some_and(|t| t < chrono::Utc::now());
    out["acceptance_overdue"] = json!(overdue);
    // The subcontractor's own link (the owner texts it to them; the portal is that link).
    out["portal_token"] = json!(current_portal_token(db, tenant_id, job_id).await);

    if let Some(p) = payout {
        out["payout"] = json!({
            "amount_cents": p.get::<i64, _>("amount_cents"),
            "currency": p.get::<String, _>("currency").trim().to_string(),
            "status": p.get::<String, _>("status"),
            "paid_at": p.get::<Option<chrono::DateTime<chrono::Utc>>, _>("paid_at"),
        });
    }

    Ok(Some(out))
}

/// Move one job through one step, atomically. The row is locked, the current status is checked
/// against the step's required FROM status, the move is recorded in `dispatch_job_events` and the
/// job's own row is updated in the same transaction — so two callers racing the same step cannot
/// both win: the second one reads the already-moved status and is refused with a plain sentence.
///
/// Answers the job as it now stands plus the status it moved FROM (which is what the outbound
/// `job.status_changed` carries).
pub async fn move_job(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    action: &str,
    subcontractor: Option<Uuid>,
    actor: Option<Uuid>,
    metadata: Value,
) -> Result<(Value, String), AppError> {
    let (from_required, to) = step(action)
        .ok_or_else(|| AppError::Validation(format!("unknown dispatch step: {action}")))?;

    let mut tx = db.begin().await?;

    let current: Option<String> = sqlx::query_scalar(
        "SELECT status FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(job_id)
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;

    let current = current.ok_or_else(|| AppError::NotFound(format!("job {job_id}")))?;

    if current != from_required {
        tx.rollback().await?;
        return Err(AppError::Conflict(format!(
            "This job is {current}, so it cannot be {to} yet — that step needs it to be {from_required}."
        )));
    }

    // Sending the job to a subcontractor STARTS THE ACCEPTANCE CLOCK (gate 1): the deadline is the
    // account's own `accept_minutes`, written on the row so the board can paint it red without
    // recomputing anything.
    let accept_minutes = if to == "assigned" {
        read_settings(db, tenant_id).await.accept_minutes
    } else {
        0
    };

    sqlx::query(
        "UPDATE dispatch_jobs
            SET status = $3,
                subcontractor_id = COALESCE($4, subcontractor_id),
                paid = CASE WHEN $3 = 'paid' THEN true ELSE paid END,
                accept_by = CASE WHEN $3 = 'assigned'
                                 THEN now() + make_interval(mins => $5::int)
                                 ELSE accept_by END,
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(job_id)
    .bind(tenant_id)
    .bind(to)
    .bind(subcontractor)
    .bind(accept_minutes as i32)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO dispatch_job_events (id, tenant_id, job_id, from_status, to_status, actor_id, metadata)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(job_id)
    .bind(&current)
    .bind(to)
    .bind(actor)
    .bind(&metadata)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    let job = load_job(db, tenant_id, job_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {job_id}")))?;
    Ok((job, current))
}

/// CANCEL a job. Allowed from any state the work has not finished in; a finished job cannot be
/// cancelled (it is paid or awaiting payment). Every live subcontractor link for the job is REVOKED
/// in the same transaction, so a cancelled job's link stops working immediately.
pub async fn cancel_job(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    actor: Option<Uuid>,
    metadata: Value,
) -> Result<(Value, String), AppError> {
    let mut tx = db.begin().await?;
    let current: Option<String> = sqlx::query_scalar(
        "SELECT status FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(job_id)
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    let current = current.ok_or_else(|| AppError::NotFound(format!("job {job_id}")))?;
    if matches!(current.as_str(), "done" | "paid" | "cancelled") {
        tx.rollback().await?;
        return Err(AppError::Conflict(format!(
            "This job is {current}, so it cannot be cancelled."
        )));
    }
    sqlx::query("UPDATE dispatch_jobs SET status = 'cancelled', updated_at = now() WHERE id = $1 AND tenant_id = $2")
        .bind(job_id)
        .bind(tenant_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO dispatch_job_events (id, tenant_id, job_id, from_status, to_status, actor_id, metadata)
         VALUES ($1, $2, $3, $4, 'cancelled', $5, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(job_id)
    .bind(&current)
    .bind(actor)
    .bind(&metadata)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE dispatch_portal_links SET revoked_at = now()
          WHERE tenant_id = $1 AND job_id = $2 AND revoked_at IS NULL",
    )
    .bind(tenant_id)
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let job = load_job(db, tenant_id, job_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {job_id}")))?;
    Ok((job, current))
}

/// GIVE THE JOB TO SOMEBODY ELSE. Allowed once it has been sent to a subcontractor and before the
/// work has finished. The status returns to `assigned`, the acceptance clock restarts for the new
/// subcontractor, and every live link is REVOKED in the same transaction — the previous
/// subcontractor's link dies the moment the job is taken away from them.
pub async fn reassign_job(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    contractor_id: Uuid,
    actor: Option<Uuid>,
) -> Result<(Value, String, Option<Uuid>), AppError> {
    let accept_minutes = read_settings(db, tenant_id).await.accept_minutes;
    let mut tx = db.begin().await?;
    let row = sqlx::query(
        "SELECT status, subcontractor_id FROM dispatch_jobs
          WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(job_id)
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    let row = row.ok_or_else(|| AppError::NotFound(format!("job {job_id}")))?;
    let current: String = row.get("status");
    let previous: Option<Uuid> = row.get("subcontractor_id");
    if !matches!(current.as_str(), "assigned" | "accepted") {
        tx.rollback().await?;
        return Err(AppError::Conflict(format!(
            "This job is {current}, so it cannot be given to somebody else — that works only while it is assigned or accepted."
        )));
    }
    if previous == Some(contractor_id) {
        tx.rollback().await?;
        return Err(AppError::Validation(
            "That subcontractor already has this job.".into(),
        ));
    }
    sqlx::query(
        "UPDATE dispatch_jobs
            SET status = 'assigned',
                subcontractor_id = $3,
                accept_by = now() + make_interval(mins => $4::int),
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(job_id)
    .bind(tenant_id)
    .bind(contractor_id)
    .bind(accept_minutes as i32)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO dispatch_job_events (id, tenant_id, job_id, from_status, to_status, actor_id, metadata)
         VALUES ($1, $2, $3, $4, 'assigned', $5, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(job_id)
    .bind(&current)
    .bind(actor)
    .bind(json!({ "reassigned_to": contractor_id, "reassigned_from": previous, "accept_minutes": accept_minutes }))
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE dispatch_portal_links SET revoked_at = now()
          WHERE tenant_id = $1 AND job_id = $2 AND revoked_at IS NULL",
    )
    .bind(tenant_id)
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let job = load_job(db, tenant_id, job_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {job_id}")))?;
    Ok((job, current, previous))
}

/// The outbound `job.status_changed` every move emits onto the workspace's own signed webhooks
/// (the same delivery, retries and log that already carry `booking.created`).
pub async fn emit_status_changed(db: &PgPool, tenant_id: Uuid, job: &Value, from: &str, to: &str) {
    let payload = json!({
        "job_id": job.get("id").cloned().unwrap_or(Value::Null),
        "booking_id": job.get("booking_id").cloned().unwrap_or(Value::Null),
        "from_status": from,
        "to_status": to,
        "status": to,
        "subcontractor_id": job.get("subcontractor_id").cloned().unwrap_or(Value::Null),
        "niche": job.get("niche").cloned().unwrap_or(Value::Null),
        // The whole job record travels with the event so the subscriber never has to call back to
        // fill its own row: the directory's receiver reads customer, location and niche off the
        // payload (its upsert would otherwise store a job with no customer on it).
        "customer": job.get("customer").cloned().unwrap_or(Value::Null),
        "location": job.get("location").cloned().unwrap_or(Value::Null),
        "scheduled_at": job.get("scheduled_at").cloned().unwrap_or(Value::Null),
        "paid": job.get("paid").cloned().unwrap_or(Value::Bool(false)),
        "occurred_at": chrono::Utc::now(),
    });
    crate::integrations::webhook::dispatch_webhook(db, tenant_id, "job.status_changed", &payload)
        .await;
}

// -------------------------------------------------------------------------------------------------
// THE SUBCONTRACTOR'S LINK
// -------------------------------------------------------------------------------------------------

/// How long a subcontractor's link stays good. Long enough for a job that is booked weeks out,
/// short enough that a link left in an old text thread cannot be used months later.
pub const PORTAL_LINK_DAYS: i64 = 14;
/// A link lasts SEVEN DAYS AFTER THE JOB'S OWN DATE, not a flat window from when it was minted: a job
/// booked three weeks out must still open on the day (David, 2026-12-30).
pub const PORTAL_LINK_DAYS_AFTER_JOB: i64 = 7;
/// Fallback when the job carries no date yet.
pub const PORTAL_LINK_FALLBACK_DAYS: i64 = 14;

/// Mint a link for ONE job and ONE subcontractor. The token is 64 random hex characters and is the
/// only credential the portal needs.
pub async fn create_portal_link(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    contractor_id: Uuid,
) -> Result<String, AppError> {
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    // The expiry is read off the JOB in the same statement, so a missing job mints nothing.
    let minted = sqlx::query(
        "INSERT INTO dispatch_portal_links (id, tenant_id, job_id, contractor_id, token, expires_at)
         SELECT $1, $2, $3, $4, $5,
                GREATEST(now() + interval '1 day',
                         COALESCE((SELECT scheduled_at + make_interval(days => $6::int)
                                     FROM dispatch_jobs
                                    WHERE id = $3 AND tenant_id = $2),
                                  now() + make_interval(days => $7::int)))
          WHERE EXISTS (SELECT 1 FROM dispatch_jobs WHERE id = $3 AND tenant_id = $2)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(job_id)
    .bind(contractor_id)
    .bind(&token)
    .bind(PORTAL_LINK_DAYS_AFTER_JOB as i32)
    .bind(PORTAL_LINK_FALLBACK_DAYS as i32)
    .execute(db)
    .await?;
    if minted.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("job {job_id}")));
    }
    Ok(token)
}

/// Kill every live link for a job — called the moment a job is CANCELLED or GIVEN TO SOMEBODY ELSE,
/// so an old link stops working at once instead of waiting for its date to pass.
pub async fn revoke_portal_links(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
) -> Result<u64, AppError> {
    let done = sqlx::query(
        "UPDATE dispatch_portal_links
            SET revoked_at = now()
          WHERE tenant_id = $1 AND job_id = $2 AND revoked_at IS NULL",
    )
    .bind(tenant_id)
    .bind(job_id)
    .execute(db)
    .await?;
    Ok(done.rows_affected())
}

/// What a link names: the job and the subcontractor it is scoped to. A missing, expired or revoked
/// token is the same 404, so a wrong token learns nothing about whether the job exists.
pub struct PortalLink {
    pub tenant_id: Uuid,
    pub job_id: Uuid,
    pub contractor_id: Uuid,
}

pub async fn resolve_portal_link(db: &PgPool, token: &str) -> Result<PortalLink, AppError> {
    let row = sqlx::query(
        "SELECT tenant_id, job_id, contractor_id
           FROM dispatch_portal_links
          WHERE token = $1 AND revoked_at IS NULL AND expires_at > now()",
    )
    .bind(token)
    .fetch_optional(db)
    .await?;
    match row {
        Some(r) => Ok(PortalLink {
            tenant_id: r.get::<Uuid, _>("tenant_id"),
            job_id: r.get::<Uuid, _>("job_id"),
            contractor_id: r.get::<Uuid, _>("contractor_id"),
        }),
        None => Err(AppError::NotFound("this link is no longer valid".into())),
    }
}

/// The newest live link token for a job (what the owner's screen puts in the text message).
pub async fn current_portal_token(db: &PgPool, tenant_id: Uuid, job_id: Uuid) -> Option<String> {
    sqlx::query_scalar(
        "SELECT token FROM dispatch_portal_links
          WHERE tenant_id = $1 AND job_id = $2 AND revoked_at IS NULL AND expires_at > now()
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(job_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// Store the photos a job's proof consists of. ONE place, so the owner's console and the
/// subcontractor's portal can never disagree about what counts as proof.
pub async fn store_proof(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    urls: &[String],
    gps: &Value,
    actor: Option<Uuid>,
) -> Result<usize, AppError> {
    for url in urls {
        sqlx::query(
            "INSERT INTO dispatch_job_proof (id, tenant_id, job_id, photo_url, gps, submitted_by)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(job_id)
        .bind(url)
        .bind(gps)
        .bind(actor)
        .execute(db)
        .await?;
    }
    Ok(urls.len())
}

/// How many proof photos a job has on file.
pub async fn proof_count(db: &PgPool, tenant_id: Uuid, job_id: Uuid) -> Result<i64, AppError> {
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM dispatch_job_proof WHERE tenant_id = $1 AND job_id = $2",
    )
    .bind(tenant_id)
    .bind(job_id)
    .fetch_one(db)
    .await?;
    Ok(n)
}

/// One subcontractor, decoded by column name. EVERY column here is NOT NULL in the schema, so a
/// typed decode can never meet a NULL (the gate's own rule) — and no `Row::get` is used at all, so
/// the column read can never drift from the statement that produced it.
#[derive(Debug, sqlx::FromRow)]
pub struct ContractorRow {
    pub id: Uuid,
    pub name: String,
    pub email: String,
    pub phone: String,
    pub status: String,
    pub niches: Vec<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// A contractor row as the API answers it.
pub fn contractor_view(c: &ContractorRow) -> Value {
    json!({
        "id": c.id,
        "name": c.name,
        "email": c.email,
        "phone": c.phone,
        "status": c.status,
        "niches": c.niches,
        "created_at": c.created_at,
    })
}

/// The subcontractor must belong to THIS workspace or the caller is refused — the same 404 a
/// missing one gets, so an id cannot probe another workspace's people.
pub async fn owned_contractor(
    db: &PgPool,
    tenant_id: Uuid,
    contractor_id: Uuid,
) -> Result<String, AppError> {
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM dispatch_contractors WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contractor_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    match status {
        None => Err(AppError::NotFound(format!(
            "contractor {contractor_id} not found"
        ))),
        Some(s) if s != "active" => Err(AppError::Validation(
            "That subcontractor is not active, so work cannot be sent to them.".to_string(),
        )),
        Some(s) => Ok(s),
    }
}
