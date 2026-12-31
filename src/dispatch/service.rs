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
    /// How far from the job's own coordinates a "started on site" press may come from before it is
    /// FLAGGED on the board. Miles; the account sets it, the default is a quarter of a mile.
    pub gps_tolerance_miles: f64,
    /// MUST a job be paid for before the work starts (David 2026-12-31)? Off by default — the
    /// account decides. When it is on, a job created without proof of prepayment is refused, and
    /// the refusal says how to fix it rather than only saying no.
    pub prepay_required: bool,
}

impl Default for DispatchSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            accept_minutes: 60,
            gps_tolerance_miles: 0.2,
            prepay_required: false,
        }
    }
}

/// Never below 5 minutes: a deadline shorter than that would paint every job red before anybody
/// could have seen the text message.
pub const MIN_ACCEPT_MINUTES: i64 = 5;
/// A day is long enough to be meaningless as an acceptance deadline.
pub const MAX_ACCEPT_MINUTES: i64 = 1440;
/// The on-site check's tolerance: nothing below a twentieth of a mile (GPS noise inside a building)
/// and nothing above five miles (that would call anywhere in town "on site").
pub const MIN_GPS_TOLERANCE_MILES: f64 = 0.05;
pub const MAX_GPS_TOLERANCE_MILES: f64 = 5.0;

/// GREAT-CIRCLE DISTANCE IN MILES. The on-site check is judged with this, never with a straight
/// lat/lng subtraction.
pub fn miles_between(lat1: f64, lng1: f64, lat2: f64, lng2: f64) -> f64 {
    const EARTH_MILES: f64 = 3958.7613;
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = (lat2 - lat1).to_radians();
    let dl = (lng2 - lng1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * EARTH_MILES * a.sqrt().asin()
}

/// The job's own coordinates, if its location carries them (`location.lat` / `location.lng`).
pub fn job_coords(location: &Value) -> Option<(f64, f64)> {
    let lat = location.get("lat").and_then(|v| v.as_f64())?;
    let lng = location
        .get("lng")
        .or_else(|| location.get("lon"))
        .and_then(|v| v.as_f64())?;
    Some((lat, lng))
}

/// The GPS a caller sent, if it is a usable pair.
pub fn gps_coords(gps: &Value) -> Option<(f64, f64)> {
    let lat = gps.get("lat").and_then(|v| v.as_f64())?;
    let lng = gps
        .get("lng")
        .or_else(|| gps.get("lon"))
        .and_then(|v| v.as_f64())?;
    Some((lat, lng))
}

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
        if let Some(g) = d.get("gps_tolerance_miles").and_then(|v| v.as_f64()) {
            out.gps_tolerance_miles = g.clamp(MIN_GPS_TOLERANCE_MILES, MAX_GPS_TOLERANCE_MILES);
        }
        if let Some(p) = d.get("prepay_required").and_then(|v| v.as_bool()) {
            out.prepay_required = p;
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
                    jsonb_build_object('enabled', $2::boolean, 'accept_minutes', $3::bigint,
                                       'gps_tolerance_miles', $4::double precision,
                                       'prepay_required', $5::boolean),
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
    .bind(
        s.gps_tolerance_miles
            .clamp(MIN_GPS_TOLERANCE_MILES, MAX_GPS_TOLERANCE_MILES),
    )
    .bind(s.prepay_required)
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
                  subcontractor_id, paid, accept_by, pay_cents, checklist, signoff_deadline,
                  signoff_at, signoff_rating, signoff_problem, released_by, window_start, window_end,
                  start_gps_miles::float8 AS start_gps_miles, start_gps_flagged,
                  prepaid, prepaid_cents, prepaid_reference, prepaid_at, created_at,
                  price_cents, price_breakdown,
                  updated_at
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
        // THE CUSTOMER'S PRICE (kanban t_e5e36ed6): what the calculator gave for this job's
        // answers, as re-checked by the server — not the subcontractor's pay above.
        "price_cents": row.get::<Option<i64>, _>("price_cents"),
        "price_breakdown": row.get::<Option<Value>, _>("price_breakdown"),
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
    // THE HOLD, VISIBLE: the checklist, the customer's sign-off state and the deadline the payout
    // releases itself on.
    out["checklist"] = row.get::<Value, _>("checklist");
    out["signoff_deadline"] =
        json!(row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("signoff_deadline"));
    out["signoff_at"] = json!(row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("signoff_at"));
    out["signoff_rating"] = json!(row.get::<Option<i16>, _>("signoff_rating"));
    out["signoff_problem"] = json!(row.get::<Option<String>, _>("signoff_problem"));
    out["released_by"] = json!(row.get::<Option<String>, _>("released_by"));
    out["open_checklist_items"] = json!(open_checklist_items(&row.get::<Value, _>("checklist")));
    // ARRIVAL WINDOW + THE ON-SITE CHECK, VISIBLE: the two hours the customer was promised, the
    // measured distance of the "started on site" press from the job's own coordinates, and whether
    // that press was flagged.
    out["window_start"] =
        json!(row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("window_start"));
    out["window_end"] = json!(row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("window_end"));
    out["start_gps_miles"] = json!(row.get::<Option<f64>, _>("start_gps_miles"));
    out["start_gps_flagged"] = json!(row.get::<bool, _>("start_gps_flagged"));
    // PREPAY (David 2026-12-31): the customer paid before the work, so nobody collects at the door.
    // Read by the owner's board AND by the subcontractor's own link.
    out["prepaid"] = json!(row.get::<bool, _>("prepaid"));
    out["prepaid_cents"] = json!(row.get::<Option<i64>, _>("prepaid_cents"));
    out["prepaid_reference"] = json!(row.get::<Option<String>, _>("prepaid_reference"));
    out["prepaid_at"] = json!(row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("prepaid_at"));
    // RED ON THE BOARD: 15 minutes past the promised window and still nobody on site.
    let st = row.get::<String, _>("status");
    let arrival_overdue = matches!(st.as_str(), "assigned" | "accepted" | "en_route")
        && row
            .get::<Option<chrono::DateTime<chrono::Utc>>, _>("window_end")
            .is_some_and(|t| t + chrono::Duration::minutes(15) < chrono::Utc::now());
    out["arrival_overdue"] = json!(arrival_overdue);
    out["signoff_token"] = json!(current_signoff_token(db, tenant_id, job_id).await);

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

/// JUDGE A "STARTED ON SITE" PRESS against the job's own coordinates (GATE 2). The start is never
/// refused — the subcontractor IS on the job — but a press further than the account's own tolerance
/// FLAGS the job for the owner and keeps the measured distance as the evidence. No coordinates on
/// either side means no judgement: `(None, false)`.
pub async fn record_start_gps(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    gps: &Value,
) -> Result<(Option<f64>, bool), AppError> {
    let loc: Option<Value> =
        sqlx::query_scalar("SELECT location FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2")
            .bind(job_id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?;
    let loc = loc.unwrap_or(Value::Null);
    let (Some((jlat, jlng)), Some((glat, glng))) = (job_coords(&loc), gps_coords(gps)) else {
        return Ok((None, false));
    };
    let miles = miles_between(jlat, jlng, glat, glng);
    let tolerance = read_settings(db, tenant_id).await.gps_tolerance_miles;
    let flagged = miles > tolerance;
    sqlx::query(
        "UPDATE dispatch_jobs
            SET start_gps_miles = round($3::numeric, 3), start_gps_flagged = $4, updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(job_id)
    .bind(tenant_id)
    .bind(miles)
    .bind(flagged)
    .execute(db)
    .await?;
    Ok((Some(miles), flagged))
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
// OFFERS — expiry, re-offer, and OFFER-TO-ALL (first accept wins, atomically)
// -------------------------------------------------------------------------------------------------

/// How long a single offer waits before it expires, when the account has not said otherwise. The
/// account's own `accept_minutes` is used instead wherever it is set (it always is: default 60).
pub const OFFER_FALLBACK_MINUTES: i64 = 60;

/// Open an OFFER to one subcontractor: the row itself plus the subcontractor's own link, in one
/// transaction. Answers `(link_token, expires_at)`.
pub async fn create_offer(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    contractor_id: Uuid,
    minutes: i64,
) -> Result<String, AppError> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO dispatch_offers (id, tenant_id, job_id, contractor_id, expires_at)
         VALUES ($1, $2, $3, $4, now() + make_interval(mins => $5::int))
         ON CONFLICT (tenant_id, job_id, contractor_id) DO UPDATE
             SET status = 'pending', expires_at = EXCLUDED.expires_at, closed_at = NULL",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(job_id)
    .bind(contractor_id)
    .bind(minutes as i32)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    create_portal_link(db, tenant_id, job_id, contractor_id).await
}

/// Does this subcontractor hold a live OFFER on this job? (The portal link for an offered job is
/// minted before anybody has accepted, so the read has to accept an open offer as well as a job
/// that already names them.)
pub async fn has_open_offer(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    contractor_id: Uuid,
) -> Result<bool, AppError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM dispatch_offers
          WHERE tenant_id = $1 AND job_id = $2 AND contractor_id = $3
            AND status = 'pending' AND expires_at > now()",
    )
    .bind(tenant_id)
    .bind(job_id)
    .bind(contractor_id)
    .fetch_optional(db)
    .await?;
    Ok(found.is_some())
}

/// CLAIM THE JOB. This is the one place two subcontractors accepting at the same moment are
/// separated: the job row is locked, the job must still be `assigned` (nobody has taken it), and the
/// claimer's own offer must still be pending. Everything else happens inside the same transaction,
/// and the database ALSO refuses a second accepted offer for one job (partial unique index), so the
/// race cannot be lost twice — the loser is answered 409 with a plain sentence and their link dies.
pub async fn claim_offer(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    contractor_id: Uuid,
) -> Result<Value, AppError> {
    let mut tx = db.begin().await?;

    let row = sqlx::query(
        "SELECT status, subcontractor_id FROM dispatch_jobs
          WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(job_id)
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    let row = row.ok_or_else(|| AppError::NotFound("this link is no longer valid".into()))?;
    let status: String = row.get("status");
    let named: Option<Uuid> = row.get("subcontractor_id");
    if status != "assigned" {
        tx.rollback().await?;
        return Err(AppError::Conflict(match status.as_str() {
            "booked" => "This job is not being offered at the moment.".to_string(),
            "cancelled" => "This job was cancelled.".to_string(),
            other => format!(
                "This job is already {other} — somebody else took it, or the work has moved on."
            ),
        }));
    }

    // TWO WAYS A JOB REACHES A SUBCONTRACTOR, and both end here:
    //   * SENT TO THEM (assign) — the job already names them, and there is no offer row at all;
    //   * OFFERED TO SEVERAL (offer-to-all) — the job names nobody yet, so their own offer row is
    //     the thing being claimed, and it has to still be open and unexpired.
    if named != Some(contractor_id) {
        let claimed: Option<Uuid> = sqlx::query_scalar(
            "UPDATE dispatch_offers
                SET status = 'accepted', closed_at = now()
              WHERE tenant_id = $1 AND job_id = $2 AND contractor_id = $3
                AND status = 'pending' AND expires_at > now()
              RETURNING id",
        )
        .bind(tenant_id)
        .bind(job_id)
        .bind(contractor_id)
        .fetch_optional(&mut *tx)
        .await?;
        if claimed.is_none() {
            tx.rollback().await?;
            return Err(AppError::Conflict(
                "This offer has expired or was withdrawn.".to_string(),
            ));
        }
    }

    // Every other open offer on this job is closed the instant one is taken.
    sqlx::query(
        "UPDATE dispatch_offers
            SET status = 'expired', closed_at = now()
          WHERE tenant_id = $1 AND job_id = $2 AND contractor_id <> $3 AND status = 'pending'",
    )
    .bind(tenant_id)
    .bind(job_id)
    .bind(contractor_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE dispatch_jobs
            SET status = 'accepted', subcontractor_id = $3, updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(job_id)
    .bind(tenant_id)
    .bind(contractor_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO dispatch_job_events (id, tenant_id, job_id, from_status, to_status, actor_id, metadata)
         VALUES ($1, $2, $3, 'assigned', 'accepted', NULL, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(job_id)
    .bind(json!({ "via": "portal", "offer_accepted_by": contractor_id }))
    .execute(&mut *tx)
    .await?;

    // Everybody who did NOT win loses their link at once.
    sqlx::query(
        "UPDATE dispatch_portal_links SET revoked_at = now()
          WHERE tenant_id = $1 AND job_id = $2 AND contractor_id <> $3 AND revoked_at IS NULL",
    )
    .bind(tenant_id)
    .bind(job_id)
    .bind(contractor_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    load_job(db, tenant_id, job_id)
        .await?
        .ok_or_else(|| AppError::NotFound("this link is no longer valid".into()))
}

/// THE OFFER SWEEP (the worker calls this every minute). Two jobs for it:
///
///   1. OFFERS PAST THEIR WINDOW are closed (`expired`).
///   2. A JOB WITH NOBODY ON IT ANY MORE — `assigned`, its acceptance deadline passed, and no offer
///      left pending — goes back to `booked` so the owner can send it again (re-offer), and every
///      live link for it is revoked. A job nobody accepted must not sit looking assigned forever.
///
/// Answers the jobs it put back, so the caller can emit `job.status_changed`.
pub async fn expire_due_offers(db: &PgPool) -> Result<Vec<(Uuid, Uuid)>, AppError> {
    sqlx::query(
        "UPDATE dispatch_offers
            SET status = 'expired', closed_at = now()
          WHERE status = 'pending' AND expires_at <= now()",
    )
    .execute(db)
    .await?;

    let stale: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT j.tenant_id, j.id
           FROM dispatch_jobs j
          WHERE j.status = 'assigned'
            AND j.accept_by IS NOT NULL
            AND j.accept_by <= now()
            AND NOT EXISTS (
                SELECT 1 FROM dispatch_offers o
                 WHERE o.tenant_id = j.tenant_id AND o.job_id = j.id AND o.status = 'pending'
            )
          LIMIT 200",
    )
    .fetch_all(db)
    .await?;

    let mut released = Vec::new();
    for (tenant_id, job_id) in stale {
        let mut tx = db.begin().await?;
        let locked: Option<String> = sqlx::query_scalar(
            "SELECT status FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
        )
        .bind(job_id)
        .bind(tenant_id)
        .fetch_optional(&mut *tx)
        .await?;
        if locked.as_deref() != Some("assigned") {
            tx.rollback().await?;
            continue;
        }
        sqlx::query(
            "UPDATE dispatch_jobs
                SET status = 'booked', subcontractor_id = NULL, accept_by = NULL, updated_at = now()
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(job_id)
        .bind(tenant_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO dispatch_job_events (id, tenant_id, job_id, from_status, to_status, actor_id, metadata)
             VALUES ($1, $2, $3, 'assigned', 'booked', NULL, $4)",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(job_id)
        .bind(json!({ "reason": "offer_expired", "needs_reoffer": true }))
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
        released.push((tenant_id, job_id));
    }
    Ok(released)
}

// -------------------------------------------------------------------------------------------------
// THE PAYOUT HOLD — checklist, the customer's sign-off, and the 72-hour release
// -------------------------------------------------------------------------------------------------

/// How long the customer has to sign the work off (or report a problem) before the payout releases
/// itself. THE RULE (David, 2026-12-30): a subcontractor is never left unpaid because a customer
/// went quiet — 72 hours with no complaint releases the money automatically.
pub const SIGNOFF_HOLD_HOURS: i64 = 72;
/// How long the customer's sign-off link stays valid.
pub const SIGNOFF_LINK_DAYS: i64 = 30;

/// Mint the CUSTOMER'S sign-off link for a completed job (one per job, minted when the work is
/// marked done). The token is the credential, exactly like the subcontractor's.
pub async fn mint_signoff_link(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
) -> Result<String, AppError> {
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO dispatch_signoff_links (id, tenant_id, job_id, token, expires_at)
         VALUES ($1, $2, $3, $4, now() + make_interval(days => $5::int))",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(job_id)
    .bind(&token)
    .bind(SIGNOFF_LINK_DAYS as i32)
    .execute(db)
    .await?;
    Ok(token)
}

/// What a sign-off token names.
pub struct SignoffLink {
    pub tenant_id: Uuid,
    pub job_id: Uuid,
}

pub async fn resolve_signoff_link(db: &PgPool, token: &str) -> Result<SignoffLink, AppError> {
    let row = sqlx::query(
        "SELECT tenant_id, job_id FROM dispatch_signoff_links
          WHERE token = $1 AND revoked_at IS NULL AND expires_at > now()",
    )
    .bind(token)
    .fetch_optional(db)
    .await?;
    match row {
        Some(r) => Ok(SignoffLink {
            tenant_id: r.get::<Uuid, _>("tenant_id"),
            job_id: r.get::<Uuid, _>("job_id"),
        }),
        None => Err(AppError::NotFound("this link is no longer valid".into())),
    }
}

/// The customer's answers on a completed job: the rating, plus either a clean sign-off or the
/// problem they reported. A reported problem HOLDS the payout for the owner.
pub async fn record_signoff(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    rating: Option<i16>,
    problem: Option<&str>,
) -> Result<(), AppError> {
    if let Some(r) = rating {
        if !(1..=5).contains(&r) {
            return Err(AppError::Validation(
                "rating must be between 1 and 5.".into(),
            ));
        }
    }
    let problem = problem.map(str::trim).filter(|p| !p.is_empty());
    sqlx::query(
        "UPDATE dispatch_jobs
            SET signoff_at = now(),
                signoff_rating = COALESCE($3, signoff_rating),
                signoff_problem = $4,
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(job_id)
    .bind(tenant_id)
    .bind(rating)
    .bind(problem)
    .execute(db)
    .await?;
    Ok(())
}

/// Start the payout hold the moment the work is marked done: write the deadline the money releases
/// itself on, mint the customer's sign-off link, and answer that token (the owner sends it).
pub async fn start_signoff_hold(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
) -> Result<String, AppError> {
    sqlx::query(
        "UPDATE dispatch_jobs
            SET signoff_deadline = now() + make_interval(hours => $3::int),
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(job_id)
    .bind(tenant_id)
    .bind(SIGNOFF_HOLD_HOURS as i32)
    .execute(db)
    .await?;
    mint_signoff_link(db, tenant_id, job_id).await
}

/// The live customer sign-off token for a job (what the owner's screen puts in the message).
pub async fn current_signoff_token(db: &PgPool, tenant_id: Uuid, job_id: Uuid) -> Option<String> {
    sqlx::query_scalar(
        "SELECT token FROM dispatch_signoff_links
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

/// How many checklist items are still open. A job with no checklist has none to satisfy.
pub fn open_checklist_items(checklist: &Value) -> usize {
    checklist
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|i| !i.get("done").and_then(|d| d.as_bool()).unwrap_or(false))
                .count()
        })
        .unwrap_or(0)
}

/// Mark ONE checklist item done, from the subcontractor's portal. Answers how many remain open.
pub async fn mark_checklist_item(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    index: usize,
) -> Result<usize, AppError> {
    let mut tx = db.begin().await?;
    let raw: Option<Value> = sqlx::query_scalar(
        "SELECT checklist FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(job_id)
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    let raw = raw.ok_or_else(|| AppError::NotFound(format!("job {job_id}")))?;
    let mut items = raw.as_array().cloned().unwrap_or_default();
    let item = items.get_mut(index).ok_or_else(|| {
        AppError::Validation("that checklist item does not exist on this job.".into())
    })?;
    if let Some(obj) = item.as_object_mut() {
        obj.insert("done".into(), json!(true));
        obj.insert("done_at".into(), json!(chrono::Utc::now().to_rfc3339()));
    }
    let remaining = open_checklist_items(&Value::Array(items.clone()));
    sqlx::query(
        "UPDATE dispatch_jobs SET checklist = $3, updated_at = now() WHERE id = $1 AND tenant_id = $2",
    )
    .bind(job_id)
    .bind(tenant_id)
    .bind(Value::Array(items))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(remaining)
}

/// THE 72-HOUR RELEASE (the worker calls this every minute). Every completed job whose sign-off
/// deadline has passed with NO problem reported gets its pending payout released: the payout row is
/// marked paid, the job reaches `paid`, and the move is recorded. Answers the jobs it released so
/// the caller can emit `job.status_changed` for each.
pub async fn release_due_payouts(db: &PgPool) -> Result<Vec<(Uuid, Uuid)>, AppError> {
    let due: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT j.tenant_id, j.id
           FROM dispatch_jobs j
           JOIN dispatch_payouts p ON p.tenant_id = j.tenant_id AND p.job_id = j.id
          WHERE j.status = 'done'
            AND p.status = 'pending'
            AND j.signoff_problem IS NULL
            AND j.signoff_deadline IS NOT NULL
            AND j.signoff_deadline <= now()
          LIMIT 200",
    )
    .fetch_all(db)
    .await?;

    let mut released = Vec::new();
    for (tenant_id, job_id) in due {
        let mut tx = db.begin().await?;
        let locked: Option<String> = sqlx::query_scalar(
            "SELECT status FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
        )
        .bind(job_id)
        .bind(tenant_id)
        .fetch_optional(&mut *tx)
        .await?;
        if locked.as_deref() != Some("done") {
            tx.rollback().await?;
            continue;
        }
        sqlx::query(
            "UPDATE dispatch_payouts
                SET status = 'paid', paid_at = now(), updated_at = now()
              WHERE tenant_id = $1 AND job_id = $2 AND status = 'pending'",
        )
        .bind(tenant_id)
        .bind(job_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE dispatch_jobs
                SET status = 'paid', paid = true, released_by = 'auto_72h', updated_at = now()
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(job_id)
        .bind(tenant_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO dispatch_job_events (id, tenant_id, job_id, from_status, to_status, actor_id, metadata)
             VALUES ($1, $2, $3, 'done', 'paid', NULL, $4)",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(job_id)
        .bind(json!({ "released_by": "auto_72h", "hold_hours": SIGNOFF_HOLD_HOURS }))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        released.push((tenant_id, job_id));
    }
    Ok(released)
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
    /// The cities this subcontractor serves. EMPTY MEANS EVERYWHERE — see the migration comment:
    /// an account that has never narrowed a person's area must not lose them from every offer.
    pub service_cities: Vec<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// ZIP → CITY (David 2026-12-31). The directory books with a ZIP and often no city, and routing
/// needs the city: it is what the subcontractor reads before accepting, and it decides who is
/// offered the work. An unknown ZIP answers None — a city is never invented.
pub async fn city_for_zip(db: &PgPool, zip: &str) -> Option<(String, String)> {
    let digits: String = zip.chars().filter(|c| c.is_ascii_digit()).take(5).collect();
    if digits.len() != 5 {
        return None;
    }
    sqlx::query_as("SELECT city, COALESCE(state, '') FROM dispatch_zip_cities WHERE zip = $1")
        .bind(&digits)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
}

/// THE ROUTING FILTER: does this subcontractor serve this city?
///
/// A contractor with NO service cities serves everywhere (so no existing row loses work), and a job
/// with NO city matches everybody (there is nothing to narrow on). The comparison ignores case and
/// surrounding spaces, because "miami" and "Miami " are the same place.
pub fn serves_city(service_cities: &[String], job_city: Option<&str>) -> bool {
    let Some(city) = job_city.map(str::trim).filter(|c| !c.is_empty()) else {
        return true;
    };
    if service_cities.is_empty() {
        return true;
    }
    service_cities
        .iter()
        .any(|c| c.trim().eq_ignore_ascii_case(city))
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
        "service_cities": c.service_cities,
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

/// A SUBCONTRACTOR'S WORK HISTORY (David 2026-12-31) — what a directory needs to show a customer
/// that the person they are about to hire has done this before: the jobs this contractor was given,
/// newest first, and the counts that belong with them (how many finished, how many the customer
/// signed off, and the mean of the ratings they were given — `null` when nobody has rated them yet,
/// never 0, because 0 stars reads as a bad rating rather than no rating).
pub async fn contractor_history(
    db: &PgPool,
    tenant_id: Uuid,
    contractor_id: Uuid,
    limit: i64,
) -> Result<(Vec<Value>, Value), AppError> {
    let limit = limit.clamp(1, 100);
    let ids: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM dispatch_jobs
          WHERE tenant_id = $1 AND subcontractor_id = $2
          ORDER BY COALESCE(scheduled_at, created_at) DESC
          LIMIT $3",
    )
    .bind(tenant_id)
    .bind(contractor_id)
    .bind(limit)
    .fetch_all(db)
    .await?;

    // THROUGH load_job, not a fresh SELECT: a history row then carries exactly the same fields and
    // derived flags as the job screen (acceptance_overdue, arrival_overdue, done-is-not-paid …).
    let mut jobs = Vec::new();
    for (id,) in &ids {
        if let Some(job) = load_job(db, tenant_id, *id).await? {
            jobs.push(job);
        }
    }

    // THE VOCABULARY IS THE CHECK CONSTRAINT'S OWN: booked, assigned, accepted, en_route,
    // in_progress, done, paid, cancelled. A job is FINISHED at `done` and REVENUE at `paid` — there
    // is no `completed` value, so counting one would have missed every finished-but-unpaid job
    // (caught by the live proof, 2026-12-31).
    let (total, completed, average, rated): (i64, i64, Option<f64>, i64) = sqlx::query_as(
        "SELECT count(*)::bigint,
                count(*) FILTER (WHERE status IN ('done', 'paid'))::bigint,
                avg(signoff_rating)::float8,
                count(*) FILTER (WHERE signoff_rating IS NOT NULL)::bigint
           FROM dispatch_jobs
          WHERE tenant_id = $1 AND subcontractor_id = $2",
    )
    .bind(tenant_id)
    .bind(contractor_id)
    .fetch_one(db)
    .await?;

    let stats = json!({
        "jobs_total": total,
        "jobs_completed": completed,
        "job_done_percent": if total > 0 { ((completed as f64 / total as f64) * 100.0).round() as i64 } else { 0 },
        "average_rating": average,
        "ratings_given": rated,
    });
    Ok((jobs, stats))
}
