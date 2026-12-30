//! GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17).
//!
//! ONE record per government bid opportunity — title, agency, solicitation number, link, the
//! business that bids, the questions deadline, the due date AND TIME (an instant plus the zone the
//! operator typed it in), status, notes, tracked files and the agency CONTACT.
//!
//! * **Statuses**: Reviewing, Bidding, Submitted, Won, Lost, No bid.
//! * **The owner's own reminder tasks** live in the normal `tasks` table (they are David's to-do
//!   list, not an email): 14, 7 and 2 days before the due date and 2 days before the questions
//!   deadline — starting values, editable per workspace (`tenants.settings -> 'bid_reminders'`).
//! * **Moving a deadline moves its tasks.** A closed bid (Submitted, Lost or No bid) clears the
//!   tasks that are still open. A bid added late skips the dates that have passed and creates one
//!   task right away.
//! * **A bid contact is NEVER messaged automatically.** [`messaging_block`] is called by every
//!   automated send door (automations, drip campaigns, broadcasts, the waiting-list release), so a
//!   contact connected to a bid is refused with a readable sentence instead of quietly mailed.
//! * **A bid with no due date** carries `needs_due_date` so the screen shows the warning; it gets
//!   no due-date tasks until a date exists.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

/// Every status a bid can be in, in the order the screen lists them.
pub const STATUSES: [&str; 6] = ["reviewing", "bidding", "submitted", "won", "lost", "no_bid"];

/// The statuses that CLEAR the tasks still open for the bid — the bid is no longer being worked.
/// `won` is not here: a won bid's tasks were already cleared when it was marked Submitted.
pub const CLOSING: [&str; 3] = ["submitted", "lost", "no_bid"];

/// David's starting values (Card 17): three due-date tasks and one questions-deadline task.
pub const DEFAULT_DUE_DAYS: [i32; 3] = [14, 7, 2];
pub const DEFAULT_QUESTION_DAYS: [i32; 1] = [2];

/// The most days before a deadline a reminder may be scheduled, and the most reminders per kind.
pub const MAX_DAYS_BEFORE: i32 = 90;
pub const MAX_REMINDERS: usize = 8;

/// The task vocabulary every machine-written task uses (migration 253 widened the check).
const TASK_SOURCE: &str = "automation";

macro_rules! bid_cols {
    () => {
        "id, tenant_id, title, agency, solicitation_number, link, bidding_business, \
         question_deadline, due_at, deadline_tz, status, notes, files, contact_id, created_at, \
         updated_at"
    };
}
pub(crate) use bid_cols;

/// One bid row.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Bid {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub title: String,
    pub agency: String,
    pub solicitation_number: String,
    pub link: String,
    pub bidding_business: String,
    pub question_deadline: Option<DateTime<Utc>>,
    pub due_at: Option<DateTime<Utc>>,
    pub deadline_tz: String,
    pub status: String,
    pub notes: String,
    pub files: Value,
    pub contact_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One scheduled reminder task (a row of `bid_tasks`).
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct BidTask {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub bid_id: Uuid,
    pub kind: String,
    pub days_before: i32,
    pub anchor_date: NaiveDate,
    pub due_date: NaiveDate,
    pub status: String,
    pub task_id: Option<Uuid>,
    pub cleared_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The reminder days a workspace wants, stored on `tenants.settings -> 'bid_reminders'`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BidSettings {
    pub due_days_before: Vec<i32>,
    pub question_days_before: Vec<i32>,
}

impl Default for BidSettings {
    fn default() -> Self {
        Self {
            due_days_before: DEFAULT_DUE_DAYS.to_vec(),
            question_days_before: DEFAULT_QUESTION_DAYS.to_vec(),
        }
    }
}

/// The status as David reads it.
pub fn status_label(status: &str) -> &'static str {
    match status {
        "reviewing" => "Reviewing",
        "bidding" => "Bidding",
        "submitted" => "Submitted",
        "won" => "Won",
        "lost" => "Lost",
        "no_bid" => "No bid",
        _ => "Reviewing",
    }
}

// ── Time zones: a deadline is a moment in the AGENCY's day ────────────────────────────────────

/// Resolve a zone name, falling back to US Eastern (the fleet's home zone) when the stored name
/// is not one chrono-tz knows — a bid must never fail to render over a zone string.
pub fn tz_of(name: &str) -> Tz {
    name.trim()
        .parse::<Tz>()
        .unwrap_or(chrono_tz::America::New_York)
}

/// Is this a zone name we can store?
pub fn valid_tz(name: &str) -> bool {
    !name.trim().is_empty() && name.trim().parse::<Tz>().is_ok()
}

/// The local CALENDAR DATE of an instant in a zone — the day a reminder task lands on.
pub fn local_date(ts: DateTime<Utc>, tz_name: &str) -> NaiveDate {
    ts.with_timezone(&tz_of(tz_name)).date_naive()
}

/// Today's date in the bid's own zone.
pub fn local_today(tz_name: &str) -> NaiveDate {
    Utc::now().with_timezone(&tz_of(tz_name)).date_naive()
}

/// Parse a deadline the operator typed. Accepted:
///   * a full instant with its offset — `2027-01-15T14:00:00-05:00` or `...Z`;
///   * a wall clock in the bid's own zone — `2027-01-15T14:00` (also with a space, with seconds);
///   * a bare date — `2027-01-15`, which means the END of that day (11:59 PM) in the bid's zone.
/// An empty string is "no deadline".
pub fn parse_deadline(raw: &str, tz_name: &str) -> Result<Option<DateTime<Utc>>, AppError> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(Some(dt.with_timezone(&Utc)));
    }
    let tz = tz_of(tz_name);
    let naive = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S"))
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M"))
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M"))
        .ok();
    if let Some(n) = naive {
        return tz
            .from_local_datetime(&n)
            .earliest()
            .map(|d| Some(d.with_timezone(&Utc)))
            .ok_or_else(|| {
                AppError::Validation(format!(
                    "That time does not exist in {} (a clock change skipped it) — pick another time",
                    tz_name
                ))
            });
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let n = d
            .and_hms_opt(23, 59, 0)
            .ok_or_else(|| AppError::Validation("That date is not valid".into()))?;
        return tz
            .from_local_datetime(&n)
            .earliest()
            .map(|d| Some(d.with_timezone(&Utc)))
            .ok_or_else(|| AppError::Validation("That date is not valid".into()));
    }
    Err(AppError::Validation(
        "A deadline needs a date and a time, like 2027-01-15T14:00 (in the bid's own time zone) or 2027-01-15T14:00:00-05:00".into(),
    ))
}

/// `2027-01-15T14:00` — the wall clock the operator typed it as.
pub fn local_clock(ts: DateTime<Utc>, tz_name: &str) -> String {
    ts.with_timezone(&tz_of(tz_name))
        .format("%Y-%m-%dT%H:%M")
        .to_string()
}

/// `Jan 15, 2027 2:00 PM` — plain English, for task titles and notes.
pub fn local_words(ts: DateTime<Utc>, tz_name: &str) -> String {
    ts.with_timezone(&tz_of(tz_name))
        .format("%b %-d, %Y %-I:%M %p")
        .to_string()
}

// ── Settings ─────────────────────────────────────────────────────────────────────────────────

/// Read the workspace's reminder days. Absent keys answer David's starting values (never "off").
pub async fn read_settings(db: &PgPool, tenant_id: Uuid) -> BidSettings {
    let raw: Option<Value> = sqlx::query_scalar("SELECT settings FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
    let stored = raw.as_ref().and_then(|s| s.get("bid_reminders"));
    let mut out = BidSettings::default();
    if let Some(v) = stored {
        if let Some(a) = v.get("due_days_before").and_then(|x| x.as_array()) {
            out.due_days_before = a
                .iter()
                .filter_map(|n| n.as_i64())
                .map(|n| n as i32)
                .filter(|n| (0..=MAX_DAYS_BEFORE).contains(n))
                .collect();
        }
        if let Some(a) = v.get("question_days_before").and_then(|x| x.as_array()) {
            out.question_days_before = a
                .iter()
                .filter_map(|n| n.as_i64())
                .map(|n| n as i32)
                .filter(|n| (0..=MAX_DAYS_BEFORE).contains(n))
                .collect();
        }
    }
    out
}

/// Normalise one list of day offsets: each 1..=MAX_DAYS_BEFORE, no duplicates, sorted longest
/// first (the order the reminders are created in), at most MAX_REMINDERS.
fn clean_days(raw: &[i64], field: &str) -> Result<Vec<i32>, AppError> {
    if raw.len() > MAX_REMINDERS {
        return Err(AppError::Validation(format!(
            "{field} can carry at most {MAX_REMINDERS} numbers"
        )));
    }
    let mut out: Vec<i32> = Vec::new();
    for &n in raw {
        if !(1..=MAX_DAYS_BEFORE as i64).contains(&n) {
            return Err(AppError::Validation(format!(
                "{field}: every number must be between 1 and {MAX_DAYS_BEFORE} days before the deadline"
            )));
        }
        if !out.contains(&(n as i32)) {
            out.push(n as i32);
        }
    }
    out.sort_unstable_by(|a, b| b.cmp(a));
    Ok(out)
}

/// Validate a caller's change and merge it onto what is stored.
pub fn merge_settings(
    current: &BidSettings,
    due: Option<&[i64]>,
    question: Option<&[i64]>,
) -> Result<BidSettings, AppError> {
    let mut next = current.clone();
    if let Some(d) = due {
        next.due_days_before = clean_days(d, "due_days_before")?;
    }
    if let Some(q) = question {
        next.question_days_before = clean_days(q, "question_days_before")?;
    }
    Ok(next)
}

/// Persist the settings object (`jsonb_set` with create_missing keeps every other key).
pub async fn save_settings(
    db: &PgPool,
    tenant_id: Uuid,
    change: &BidSettings,
) -> Result<BidSettings, AppError> {
    let value = json!({
        "due_days_before": change.due_days_before,
        "question_days_before": change.question_days_before,
    });
    let updated: Option<Uuid> = sqlx::query_scalar(
        "UPDATE tenants \
            SET settings = jsonb_set(COALESCE(settings, '{}'::jsonb), '{bid_reminders}', $2::jsonb, true), \
                updated_at = NOW() \
          WHERE id = $1 \
          RETURNING id",
    )
    .bind(tenant_id)
    .bind(value)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    if updated.is_none() {
        return Err(AppError::NotFound(format!(
            "Workspace {tenant_id} not found"
        )));
    }
    Ok(change.clone())
}

/// Re-schedule every open bid of the workspace — what a settings change calls so the tasks in the
/// owner's list follow the new days right away.
pub async fn reschedule_all(db: &PgPool, tenant_id: Uuid) -> Result<usize, AppError> {
    let bids: Vec<Bid> = sqlx::query_as(concat!(
        "SELECT ",
        bid_cols!(),
        " FROM bids WHERE tenant_id = $1 ORDER BY created_at"
    ))
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    for b in &bids {
        reconcile_bid_tasks(db, tenant_id, b).await?;
    }
    Ok(bids.len())
}

// ── The reminder tasks ───────────────────────────────────────────────────────────────────────

/// The `tasks.source_key` for one reminder: the bid, the kind of deadline and the offset.
///
/// It does NOT carry the deadline date on purpose. Moving a deadline MOVES the task (the same row
/// in the owner's list, with the same id, taking the new date) instead of deleting it and writing
/// a new one — a task the owner opened or assigned stays the same task. The date it belongs to is
/// recorded on the `bid_tasks` row (`anchor_date`), which is what the ledger keys on.
fn task_key(bid_id: Uuid, kind: &str, days_before: i32) -> String {
    format!("bid:{bid_id}:{kind}:{days_before}")
}

fn deadline_label(kind: &str) -> &'static str {
    if kind == "question" {
        "questions deadline"
    } else {
        "due date"
    }
}

/// A task the owner still has to do for this bid is READ by the console; `bid_tasks` is the record
/// of what was scheduled, moved or cleared.
#[derive(Debug, Clone)]
pub struct Plan {
    pub kind: &'static str,
    pub days_before: i32,
    pub anchor_date: NaiveDate,
    pub due_date: NaiveDate,
}

fn plan_title(bid: &Bid, p: &Plan) -> String {
    let what = if p.days_before == 0 {
        if p.kind == "question" {
            format!("Questions are closing for bid: {}", bid.title)
        } else {
            format!("Bid deadline is close: {}", bid.title)
        }
    } else {
        format!(
            "Bid {} in {} days: {}",
            deadline_label(p.kind),
            p.days_before,
            bid.title
        )
    };
    if bid.agency.trim().is_empty() {
        what
    } else {
        format!("{what} — {}", bid.agency.trim())
    }
}

fn plan_notes(bid: &Bid, p: &Plan) -> String {
    let when = match p.kind {
        "question" => bid
            .question_deadline
            .map(|t| local_words(t, &bid.deadline_tz)),
        _ => bid.due_at.map(|t| local_words(t, &bid.deadline_tz)),
    }
    .unwrap_or_else(|| "no date set".to_string());
    let sol = if bid.solicitation_number.trim().is_empty() {
        String::new()
    } else {
        format!("Solicitation {}. ", bid.solicitation_number.trim())
    };
    let biz = if bid.bidding_business.trim().is_empty() {
        String::new()
    } else {
        format!("Bidding business: {}. ", bid.bidding_business.trim())
    };
    format!(
        "{sol}{biz}The {} is {when} ({}). {}\n\nScheduled automatically from the bid record (Government Bids). \
         Marking the bid Submitted, Lost or No bid clears the reminders that are still open.",
        deadline_label(p.kind),
        bid.deadline_tz,
        if bid.link.trim().is_empty() {
            String::new()
        } else {
            format!("Link: {}", bid.link.trim())
        }
    )
}

/// Create (or re-open) the `tasks` row for one reminder and return its id.
async fn ensure_task(db: &PgPool, tenant_id: Uuid, bid: &Bid, p: &Plan) -> Option<Uuid> {
    let key = task_key(bid.id, p.kind, p.days_before);
    let new = crate::tasks::models::NewTask {
        title: plan_title(bid, p),
        notes: Some(plan_notes(bid, p)),
        due_date: Some(p.due_date),
        priority: if p.days_before <= 2 { "high" } else { "normal" }.to_string(),
        contact_id: None,
        opportunity_id: None,
        assigned_to: None,
        created_by: None,
        source: TASK_SOURCE.to_string(),
        source_key: Some(key.clone()),
        trigger_score: None,
        trigger_category: None,
    };
    match crate::tasks::writer::insert(db, tenant_id, &new).await {
        Ok(Some(t)) => Some(t.id),
        Ok(None) => {
            // The key already exists: a task closed earlier for the same bid, deadline and offset.
            // Re-open it at the new date — the bid is being worked again.
            let existing: Option<(Uuid, String, Option<NaiveDate>)> = sqlx::query_as(
                "SELECT id, status, due_date FROM tasks WHERE tenant_id = $1 AND source_key = $2",
            )
            .bind(tenant_id)
            .bind(&key)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
            match existing {
                Some((id, status, due)) => {
                    if status != "open" {
                        let _ = sqlx::query(
                            "UPDATE tasks SET status = 'open', completed_at = NULL, due_date = $3, \
                                title = $4, notes = $5, updated_at = now() \
                              WHERE id = $1 AND tenant_id = $2",
                        )
                        .bind(id)
                        .bind(tenant_id)
                        .bind(p.due_date)
                        .bind(plan_title(bid, p))
                        .bind(plan_notes(bid, p))
                        .execute(db)
                        .await;
                    } else if due != Some(p.due_date) {
                        let _ = sqlx::query(
                            "UPDATE tasks SET due_date = $3, updated_at = now() WHERE id = $1 AND tenant_id = $2",
                        )
                        .bind(id)
                        .bind(tenant_id)
                        .bind(p.due_date)
                        .execute(db)
                        .await;
                    }
                    Some(id)
                }
                None => None,
            }
        }
        Err(e) => {
            tracing::warn!(task = %key, error = %e, "the bid reminder task could not be written");
            None
        }
    }
}

/// Write (or re-open) the ledger row and link it to the task.
async fn upsert_plan_row(
    db: &PgPool,
    tenant_id: Uuid,
    bid_id: Uuid,
    p: &Plan,
    task_id: Option<Uuid>,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO bid_tasks (id, tenant_id, bid_id, kind, days_before, anchor_date, due_date, \
             status, task_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'open', $8) \
         ON CONFLICT (bid_id, kind, days_before, anchor_date) DO UPDATE \
            SET status = 'open', due_date = EXCLUDED.due_date, task_id = EXCLUDED.task_id, \
                cleared_reason = NULL, updated_at = now()",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(bid_id)
    .bind(p.kind)
    .bind(p.days_before)
    .bind(p.anchor_date)
    .bind(p.due_date)
    .bind(task_id)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    Ok(())
}

/// Remove the OPEN task of one reminder (the reminder is no longer wanted) and mark the ledger row
/// cleared with a reason. A task the owner already completed is left as history.
async fn clear_plan_row(
    db: &PgPool,
    tenant_id: Uuid,
    bid_id: Uuid,
    kind: &str,
    days_before: i32,
    anchor_date: NaiveDate,
    reason: &str,
) -> Result<(), AppError> {
    let key = task_key(bid_id, kind, days_before);
    let _ = sqlx::query(
        "DELETE FROM tasks WHERE tenant_id = $1 AND source_key = $2 AND status = 'open'",
    )
    .bind(tenant_id)
    .bind(&key)
    .execute(db)
    .await;
    let _ = sqlx::query(
        "UPDATE bid_tasks SET status = 'cleared', cleared_reason = $5, task_id = NULL, \
            updated_at = now() \
          WHERE bid_id = $1 AND tenant_id = $2 AND kind = $3 AND days_before = $4 \
            AND anchor_date = $6 AND status = 'open'",
    )
    .bind(bid_id)
    .bind(tenant_id)
    .bind(kind)
    .bind(days_before)
    .bind(reason)
    .bind(anchor_date)
    .execute(db)
    .await;
    Ok(())
}

/// Clear EVERY open reminder of a bid (a closed bid, or a deleted one).
pub async fn clear_all_open(db: &PgPool, tenant_id: Uuid, bid_id: Uuid, reason: &str) -> usize {
    let open: Vec<(String, i32, NaiveDate)> = sqlx::query_as(
        "SELECT kind, days_before, anchor_date FROM bid_tasks \
          WHERE bid_id = $1 AND tenant_id = $2 AND status = 'open'",
    )
    .bind(bid_id)
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for (kind, days_before, anchor_date) in &open {
        let _ = clear_plan_row(
            db,
            tenant_id,
            bid_id,
            kind,
            *days_before,
            *anchor_date,
            reason,
        )
        .await;
    }
    open.len()
}

/// THE RECONCILE PASS. Brings a bid's reminder tasks in line with its deadlines, its status and
/// the workspace's settings. Idempotent: running it twice writes nothing the second time.
///
///  * a closed bid (Submitted / Lost / No bid) clears what is still open;
///  * a deadline that moved (or was cleared) clears the rows of the old date;
///  * a reminder date that is still ahead keeps its task and takes the new date;
///  * a reminder date that has PASSED is skipped — and if any date passed, ONE task is created
///    right away (due today) so a late-added bid is not silent.
pub async fn reconcile_bid_tasks(db: &PgPool, tenant_id: Uuid, bid: &Bid) -> Result<(), AppError> {
    if CLOSING.contains(&bid.status.as_str()) {
        let reason = format!("the bid was marked {}", status_label(&bid.status));
        clear_all_open(db, tenant_id, bid.id, &reason).await;
        return Ok(());
    }
    let settings = read_settings(db, tenant_id).await;
    let today = local_today(&bid.deadline_tz);
    // Every OPEN ledger row of this bid, whatever deadline date it was scheduled for.
    let open: Vec<(String, i32, NaiveDate)> = sqlx::query_as(
        "SELECT kind, days_before, anchor_date FROM bid_tasks \
          WHERE bid_id = $1 AND tenant_id = $2 AND status = 'open'",
    )
    .bind(bid.id)
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;

    let due_anchor = bid.due_at.map(|t| local_date(t, &bid.deadline_tz));
    let q_anchor = bid
        .question_deadline
        .map(|t| local_date(t, &bid.deadline_tz));

    for (kind, anchor, days) in [
        ("due", due_anchor, settings.due_days_before.clone()),
        ("question", q_anchor, settings.question_days_before.clone()),
    ] {
        let mut any_passed = false;
        for off in days.clone() {
            let row = open
                .iter()
                .find(|(k, d, _)| k == kind && *d == off)
                .map(|(_, _, a)| *a);
            let target = anchor.map(|a| a - Duration::days(off as i64));
            // A reminder date that has already passed is skipped — whether or not a row was ever
            // written for it — and the bid then gets ONE task due today (the "added late" rule).
            let passed = target.is_some_and(|t| t < today);
            if passed {
                any_passed = true;
            }
            let live = matches!((anchor, target), (Some(_), Some(t)) if t >= today);
            match (row, anchor, target) {
                // The deadline is gone, or this reminder date has already passed: no task.
                (Some(old_anchor), _, _) if !live => {
                    let why = if anchor.is_none() {
                        "the deadline was cleared"
                    } else if target.is_some_and(|t| t < today) {
                        "that reminder date had already passed"
                    } else {
                        "the deadline moved"
                    };
                    if target.is_some_and(|t| t < today) {
                        any_passed = true;
                    }
                    clear_plan_row(db, tenant_id, bid.id, kind, off, old_anchor, why).await?;
                }
                // No task yet and the date is ahead: create it.
                (None, Some(anchor_date), Some(t)) if t >= today => {
                    let p = Plan {
                        kind,
                        days_before: off,
                        anchor_date,
                        due_date: t,
                    };
                    let task_id = ensure_task(db, tenant_id, bid, &p).await;
                    upsert_plan_row(db, tenant_id, bid.id, &p, task_id).await?;
                }
                // A task exists and the date is ahead: MOVE it to the new date (same task row).
                (Some(old_anchor), Some(anchor_date), Some(t)) if t >= today => {
                    move_plan_row(
                        db,
                        tenant_id,
                        bid,
                        &Plan {
                            kind,
                            days_before: off,
                            anchor_date,
                            due_date: t,
                        },
                        old_anchor,
                    )
                    .await?;
                }
                _ => {}
            }
        }
        // A reminder day that is no longer in the workspace's settings: its task goes (the owner
        // changed the days, so the old offset is not wanted any more).
        for (r_kind, r_days, r_anchor) in &open {
            if r_kind == kind && *r_days != 0 && !days.contains(r_days) {
                clear_plan_row(
                    db,
                    tenant_id,
                    bid.id,
                    r_kind,
                    *r_days,
                    *r_anchor,
                    "that reminder day is no longer in the settings",
                )
                .await?;
            }
        }
        // The task created RIGHT AWAY for a bid added late (or a deadline that already passed).
        let catchup = open
            .iter()
            .find(|(k, d, _)| k == kind && *d == 0)
            .map(|(_, _, a)| *a);
        match (catchup, anchor) {
            (Some(old_anchor), Some(anchor_date)) if any_passed => {
                move_plan_row(
                    db,
                    tenant_id,
                    bid,
                    &Plan {
                        kind,
                        days_before: 0,
                        anchor_date,
                        due_date: today,
                    },
                    old_anchor,
                )
                .await?;
            }
            (Some(old_anchor), Some(anchor_date)) if !any_passed => {
                clear_plan_row(
                    db,
                    tenant_id,
                    bid.id,
                    kind,
                    0,
                    old_anchor,
                    "every reminder date is ahead again",
                )
                .await?;
                let _ = anchor_date;
            }
            (Some(old_anchor), None) => {
                clear_plan_row(
                    db,
                    tenant_id,
                    bid.id,
                    kind,
                    0,
                    old_anchor,
                    "the deadline was cleared",
                )
                .await?;
            }
            (None, Some(anchor_date)) if any_passed => {
                let p = Plan {
                    kind,
                    days_before: 0,
                    anchor_date,
                    due_date: today,
                };
                let task_id = ensure_task(db, tenant_id, bid, &p).await;
                upsert_plan_row(db, tenant_id, bid.id, &p, task_id).await?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// MOVE one existing reminder to a new deadline date: the ledger row takes the new anchor and the
/// task keeps its id and takes the new date. A cleared row that happens to hold the new unique key
/// (bid, kind, offset, new date) is dropped first so the UNIQUE cannot refuse the move.
async fn move_plan_row(
    db: &PgPool,
    tenant_id: Uuid,
    bid: &Bid,
    p: &Plan,
    old_anchor: NaiveDate,
) -> Result<(), AppError> {
    if old_anchor == p.anchor_date {
        // Same deadline date: only the date can differ (a settings change).
        let _ = sqlx::query(
            "UPDATE tasks SET due_date = $3, updated_at = now() \
              WHERE tenant_id = $1 AND source_key = $2 AND status = 'open' \
                AND due_date IS DISTINCT FROM $3",
        )
        .bind(tenant_id)
        .bind(task_key(bid.id, p.kind, p.days_before))
        .bind(p.due_date)
        .execute(db)
        .await;
        let _ = sqlx::query(
            "UPDATE bid_tasks SET due_date = $4, updated_at = now() \
              WHERE bid_id = $1 AND tenant_id = $2 AND kind = $3 AND days_before = $5 \
                AND anchor_date = $6 AND status = 'open' AND due_date IS DISTINCT FROM $4",
        )
        .bind(bid.id)
        .bind(tenant_id)
        .bind(p.kind)
        .bind(p.due_date)
        .bind(p.days_before)
        .bind(old_anchor)
        .execute(db)
        .await;
        return Ok(());
    }
    let task_id = ensure_task(db, tenant_id, bid, p).await;
    let _ = sqlx::query(
        "DELETE FROM bid_tasks WHERE bid_id = $1 AND tenant_id = $2 AND kind = $3 \
            AND days_before = $4 AND anchor_date = $5 AND status = 'cleared'",
    )
    .bind(bid.id)
    .bind(tenant_id)
    .bind(p.kind)
    .bind(p.days_before)
    .bind(p.anchor_date)
    .execute(db)
    .await;
    sqlx::query(
        "UPDATE bid_tasks SET anchor_date = $5, due_date = $6, task_id = COALESCE($7, task_id), \
            updated_at = now() \
          WHERE bid_id = $1 AND tenant_id = $2 AND kind = $3 AND days_before = $4 \
            AND anchor_date = $8 AND status = 'open'",
    )
    .bind(bid.id)
    .bind(tenant_id)
    .bind(p.kind)
    .bind(p.days_before)
    .bind(p.anchor_date)
    .bind(p.due_date)
    .bind(task_id)
    .bind(old_anchor)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    Ok(())
}

// ── Never message a bid contact ──────────────────────────────────────────────────────────────

/// Is this contact connected to a government bid?
///
/// `Some(sentence)` means NO automated email or text may be sent to them, and names the bid so
/// the reason is readable on the screen and in the timeline. Called by every automated send door:
/// the message-cap gate ([`crate::message_cap::service::admit`] and `consent_block`), the two
/// automation actions, drip-campaign enrolment and the broadcast audience.
pub async fn messaging_block(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> Option<String> {
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT title, agency, status FROM bids \
          WHERE tenant_id = $1 AND contact_id = $2 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    row.map(|(title, agency, status)| {
        let who = if agency.trim().is_empty() {
            String::new()
        } else {
            format!(" ({})", agency.trim())
        };
        format!(
            "this contact is connected to the government bid \"{title}\"{who}, marked {} — a bid contact is never messaged automatically",
            status_label(&status)
        )
    })
}

/// The same question asked by ADDRESS (the broadcast audience and the campaign enrolment know the
/// contact's email, not always an id).
pub async fn messaging_block_for_address(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
) -> Option<String> {
    let email = address.trim().to_lowercase();
    if email.is_empty() {
        return None;
    }
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT b.title, b.agency, b.status FROM bids b \
           JOIN contacts c ON c.id = b.contact_id AND c.tenant_id = b.tenant_id \
          WHERE b.tenant_id = $1 AND lower(btrim(c.email)) = $2 \
          ORDER BY b.created_at DESC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    row.map(|(title, agency, status)| {
        let who = if agency.trim().is_empty() {
            String::new()
        } else {
            format!(" ({})", agency.trim())
        };
        format!(
            "connected to the government bid \"{title}\"{who}, marked {} — a bid contact is never messaged automatically",
            status_label(&status)
        )
    })
}

// ── Reading and writing the bid record ───────────────────────────────────────────────────────

/// The next deadline of a bid: the soonest deadline still ahead, else the earliest one that has
/// passed (an overdue bid sorts at the top), else none.
pub fn next_deadline(bid: &Bid) -> Option<DateTime<Utc>> {
    let now = Utc::now();
    let all: Vec<DateTime<Utc>> = [bid.due_at, bid.question_deadline]
        .into_iter()
        .flatten()
        .collect();
    if all.is_empty() {
        return None;
    }
    let ahead: Vec<DateTime<Utc>> = all.iter().copied().filter(|t| *t >= now).collect();
    if !ahead.is_empty() {
        return ahead.into_iter().min();
    }
    all.into_iter().min()
}

/// One bid as the screen and the API read it: the stored row plus the plain-English derivations
/// (local clocks, the status label, the warning flag, the next deadline, its reminder tasks).
pub async fn record_json(db: &PgPool, bid: &Bid, with_tasks: bool) -> Value {
    let contact_name: Option<String> = match bid.contact_id {
        Some(cid) => sqlx::query_scalar(
            "SELECT NULLIF(btrim(concat_ws(' ', first_name, last_name)), '') \
               FROM contacts WHERE id = $1 AND tenant_id = $2",
        )
        .bind(cid)
        .bind(bid.tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten(),
        None => None,
    };
    let next = next_deadline(bid);
    let today = local_today(&bid.deadline_tz);
    let days_to_due = bid.due_at.map(|t| {
        let d = local_date(t, &bid.deadline_tz);
        (d - today).num_days() as i32
    });
    let open_tasks: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM bid_tasks WHERE bid_id = $1 AND tenant_id = $2 AND status = 'open'",
    )
    .bind(bid.id)
    .bind(bid.tenant_id)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let mut out = json!({
        "id": bid.id,
        "title": bid.title,
        "agency": bid.agency,
        "solicitation_number": bid.solicitation_number,
        "link": bid.link,
        "bidding_business": bid.bidding_business,
        "status": bid.status,
        "status_label": status_label(&bid.status),
        "deadline_tz": bid.deadline_tz,
        "due_at": bid.due_at.map(|t| t.to_rfc3339()),
        "due_local": bid.due_at.map(|t| local_clock(t, &bid.deadline_tz)),
        "due_date": bid.due_at.map(|t| local_date(t, &bid.deadline_tz).format("%Y-%m-%d").to_string()),
        "question_deadline": bid.question_deadline.map(|t| t.to_rfc3339()),
        "question_local": bid.question_deadline.map(|t| local_clock(t, &bid.deadline_tz)),
        "question_date": bid.question_deadline.map(|t| local_date(t, &bid.deadline_tz).format("%Y-%m-%d").to_string()),
        "next_deadline": next.map(|t| t.to_rfc3339()),
        "next_deadline_local": next.map(|t| local_clock(t, &bid.deadline_tz)),
        "days_to_due": days_to_due,
        "needs_due_date": bid.due_at.is_none(),
        "notes": bid.notes,
        "files": bid.files,
        "contact_id": bid.contact_id,
        "contact_name": contact_name,
        "open_tasks": open_tasks,
        "created_at": bid.created_at.to_rfc3339(),
        "updated_at": bid.updated_at.to_rfc3339(),
    });
    if with_tasks {
        let tasks: Vec<BidTask> = sqlx::query_as(
            "SELECT id, tenant_id, bid_id, kind, days_before, anchor_date, due_date, status, \
                    task_id, cleared_reason, created_at, updated_at \
               FROM bid_tasks WHERE bid_id = $1 AND tenant_id = $2 \
              ORDER BY status, due_date, days_before DESC",
        )
        .bind(bid.id)
        .bind(bid.tenant_id)
        .fetch_all(db)
        .await
        .unwrap_or_default();
        let list: Vec<Value> = tasks
            .iter()
            .map(|t| {
                json!({
                    "id": t.id,
                    "kind": t.kind,
                    "kind_label": deadline_label(&t.kind),
                    "days_before": t.days_before,
                    "anchor_date": t.anchor_date.format("%Y-%m-%d").to_string(),
                    "due_date": t.due_date.format("%Y-%m-%d").to_string(),
                    "status": t.status,
                    "task_id": t.task_id,
                    "cleared_reason": t.cleared_reason,
                })
            })
            .collect();
        if let Some(obj) = out.as_object_mut() {
            obj.insert("tasks".into(), json!(list));
        }
    }
    out
}

/// Everything a create or update carries. `None` = leave as it is; `Some("")` for a deadline clears
/// it (the handler turns a JSON null or an empty string into that).
pub struct BidInput {
    pub title: Option<String>,
    pub agency: Option<String>,
    pub solicitation_number: Option<String>,
    pub link: Option<String>,
    pub bidding_business: Option<String>,
    pub question_deadline: Option<String>,
    pub due_at: Option<String>,
    pub deadline_tz: Option<String>,
    pub status: Option<String>,
    pub notes: Option<String>,
    pub files: Option<Value>,
    pub contact_id: Option<String>,
}

fn clean_text(raw: &str, max: usize) -> String {
    raw.trim().chars().take(max).collect()
}

/// `files` must be a list of `{name, url}` references (nothing is uploaded, nothing is invented).
fn clean_files(value: &Value) -> Result<Value, AppError> {
    let arr = value.as_array().ok_or_else(|| {
        AppError::Validation("files must be a list of { name, url } entries".into())
    })?;
    if arr.len() > 40 {
        return Err(AppError::Validation(
            "files can carry at most 40 entries".into(),
        ));
    }
    let mut out = Vec::new();
    for item in arr {
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| clean_text(s, 200))
            .unwrap_or_default();
        let url = item
            .get("url")
            .and_then(|v| v.as_str())
            .map(|s| clean_text(s, 1000))
            .unwrap_or_default();
        if name.is_empty() && url.is_empty() {
            continue;
        }
        if !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(AppError::Validation(format!(
                "The file \"{}\" needs a link that starts with http:// or https://",
                if name.is_empty() { "unnamed" } else { &name }
            )));
        }
        out.push(json!({
            "name": if name.is_empty() { url.clone() } else { name },
            "url": url,
            "added_at": Utc::now().to_rfc3339(),
        }));
    }
    Ok(json!(out))
}

fn clean_status(raw: &str) -> Result<String, AppError> {
    let s = raw.trim().to_lowercase().replace(' ', "_");
    if STATUSES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(AppError::Validation(format!(
            "status must be one of: Reviewing, Bidding, Submitted, Won, Lost, No bid (got \"{raw}\")"
        )))
    }
}

/// Refuse a contact that is not this workspace's (a crafted request must not connect another
/// account's contact to a bid and silence their automations).
async fn check_contact(db: &PgPool, tenant_id: Uuid, raw: &str) -> Result<Option<Uuid>, AppError> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let id = Uuid::parse_str(s)
        .map_err(|_| AppError::Validation("contact_id must be a contact id".into()))?;
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM contacts WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    if !ok {
        return Err(AppError::Validation(
            "That contact is not in this workspace".into(),
        ));
    }
    Ok(Some(id))
}

/// Create a bid. `Ok(bid)` — its reminder tasks are already in the owner's task list.
pub async fn create_bid(db: &PgPool, tenant_id: Uuid, input: &BidInput) -> Result<Bid, AppError> {
    let title = clean_text(input.title.as_deref().unwrap_or(""), 300);
    if title.is_empty() {
        return Err(AppError::Validation(
            "A bid needs a title — what the opportunity is".into(),
        ));
    }
    let tz_name = match input.deadline_tz.as_deref().map(str::trim) {
        Some(z) if !z.is_empty() => {
            if !valid_tz(z) {
                return Err(AppError::Validation(format!(
                    "\"{z}\" is not a time zone name (try America/New_York)"
                )));
            }
            z.to_string()
        }
        _ => "America/New_York".to_string(),
    };
    let status = match input.status.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => clean_status(s)?,
        _ => "reviewing".to_string(),
    };
    let due_at = parse_deadline(input.due_at.as_deref().unwrap_or(""), &tz_name)?;
    let question_deadline =
        parse_deadline(input.question_deadline.as_deref().unwrap_or(""), &tz_name)?;
    let contact_id = match input.contact_id.as_deref() {
        Some(c) => check_contact(db, tenant_id, c).await?,
        None => None,
    };
    let files = match input.files.as_ref() {
        Some(v) => clean_files(v)?,
        None => json!([]),
    };
    let link = clean_text(input.link.as_deref().unwrap_or(""), 1000);
    if !link.is_empty() && !(link.starts_with("http://") || link.starts_with("https://")) {
        return Err(AppError::Validation(
            "The bid link must start with http:// or https://".into(),
        ));
    }
    let bid: Bid = sqlx::query_as(concat!(
        "INSERT INTO bids (tenant_id, title, agency, solicitation_number, link, bidding_business, \
             question_deadline, due_at, deadline_tz, status, notes, files, contact_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING ",
        bid_cols!()
    ))
    .bind(tenant_id)
    .bind(&title)
    .bind(clean_text(input.agency.as_deref().unwrap_or(""), 300))
    .bind(clean_text(
        input.solicitation_number.as_deref().unwrap_or(""),
        200,
    ))
    .bind(&link)
    .bind(clean_text(
        input.bidding_business.as_deref().unwrap_or(""),
        300,
    ))
    .bind(question_deadline)
    .bind(due_at)
    .bind(&tz_name)
    .bind(&status)
    .bind(
        input
            .notes
            .as_deref()
            .unwrap_or("")
            .chars()
            .take(20000)
            .collect::<String>(),
    )
    .bind(&files)
    .bind(contact_id)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    reconcile_bid_tasks(db, tenant_id, &bid).await?;
    Ok(bid)
}

/// Load one bid of this workspace (404 shape when it is not ours).
pub async fn load_bid(db: &PgPool, tenant_id: Uuid, id: Uuid) -> Result<Bid, AppError> {
    let bid: Option<Bid> = sqlx::query_as(concat!(
        "SELECT ",
        bid_cols!(),
        " FROM bids WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    bid.ok_or_else(|| AppError::NotFound("Bid not found".into()))
}

/// Update a bid. Deadlines that are given are re-read in the (new or existing) zone; the reconcile
/// pass then moves the tasks, or clears them when the status closes the bid.
pub async fn update_bid(
    db: &PgPool,
    tenant_id: Uuid,
    id: Uuid,
    input: &BidInput,
) -> Result<Bid, AppError> {
    let mut bid = load_bid(db, tenant_id, id).await?;
    if let Some(z) = input
        .deadline_tz
        .as_deref()
        .map(str::trim)
        .filter(|z| !z.is_empty())
    {
        if !valid_tz(z) {
            return Err(AppError::Validation(format!(
                "\"{z}\" is not a time zone name (try America/New_York)"
            )));
        }
        // A zone change with no new deadline keeps the same INSTANT (the moment of the deadline
        // does not move because the display zone changed).
        bid.deadline_tz = z.to_string();
    }
    if let Some(title) = input.title.as_deref() {
        let t = clean_text(title, 300);
        if t.is_empty() {
            return Err(AppError::Validation("A bid needs a title".into()));
        }
        bid.title = t;
    }
    if let Some(v) = input.agency.as_deref() {
        bid.agency = clean_text(v, 300);
    }
    if let Some(v) = input.solicitation_number.as_deref() {
        bid.solicitation_number = clean_text(v, 200);
    }
    if let Some(v) = input.link.as_deref() {
        let l = clean_text(v, 1000);
        if !l.is_empty() && !(l.starts_with("http://") || l.starts_with("https://")) {
            return Err(AppError::Validation(
                "The bid link must start with http:// or https://".into(),
            ));
        }
        bid.link = l;
    }
    if let Some(v) = input.bidding_business.as_deref() {
        bid.bidding_business = clean_text(v, 300);
    }
    if let Some(v) = input.notes.as_deref() {
        bid.notes = v.chars().take(20000).collect();
    }
    if let Some(v) = input.files.as_ref() {
        bid.files = clean_files(v)?;
    }
    if let Some(v) = input.contact_id.as_deref() {
        bid.contact_id = check_contact(db, tenant_id, v).await?;
    }
    if let Some(v) = input
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        bid.status = clean_status(v)?;
    }
    if let Some(v) = input.due_at.as_deref() {
        bid.due_at = parse_deadline(v, &bid.deadline_tz)?;
    }
    if let Some(v) = input.question_deadline.as_deref() {
        bid.question_deadline = parse_deadline(v, &bid.deadline_tz)?;
    }
    let updated: Bid = sqlx::query_as(concat!(
        "UPDATE bids SET title = $3, agency = $4, solicitation_number = $5, link = $6, \
             bidding_business = $7, question_deadline = $8, due_at = $9, deadline_tz = $10, \
             status = $11, notes = $12, files = $13, contact_id = $14, updated_at = now() \
          WHERE id = $1 AND tenant_id = $2 RETURNING ",
        bid_cols!()
    ))
    .bind(id)
    .bind(tenant_id)
    .bind(&bid.title)
    .bind(&bid.agency)
    .bind(&bid.solicitation_number)
    .bind(&bid.link)
    .bind(&bid.bidding_business)
    .bind(bid.question_deadline)
    .bind(bid.due_at)
    .bind(&bid.deadline_tz)
    .bind(&bid.status)
    .bind(&bid.notes)
    .bind(&bid.files)
    .bind(bid.contact_id)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    reconcile_bid_tasks(db, tenant_id, &updated).await?;
    Ok(updated)
}

/// Delete a bid (its reminder tasks go with it — the open ones are removed, its row cascades).
pub async fn delete_bid(db: &PgPool, tenant_id: Uuid, id: Uuid) -> Result<(), AppError> {
    let _ = load_bid(db, tenant_id, id).await?;
    clear_all_open(db, tenant_id, id, "the bid was deleted").await;
    sqlx::query("DELETE FROM bids WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_id)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
    Ok(())
}

/// The report the screen's top strip and the API carry.
pub async fn report(db: &PgPool, tenant_id: Uuid) -> Value {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT status, count(*)::bigint FROM bids WHERE tenant_id = $1 GROUP BY status",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let mut by_status = serde_json::Map::new();
    let mut total: i64 = 0;
    for s in STATUSES {
        let n = rows
            .iter()
            .find(|(k, _)| k == s)
            .map(|(_, n)| *n)
            .unwrap_or(0);
        total += n;
        by_status.insert(s.to_string(), json!(n));
    }
    let no_due: Vec<(String, String)> = sqlx::query_as(
        "SELECT id::text, title FROM bids WHERE tenant_id = $1 AND due_at IS NULL \
          ORDER BY created_at DESC",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let open_tasks: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM bid_tasks WHERE tenant_id = $1 AND status = 'open'",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let overdue: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM bids \
          WHERE tenant_id = $1 AND due_at IS NOT NULL AND due_at < now() \
            AND status NOT IN ('submitted', 'won', 'lost', 'no_bid')",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    json!({
        "total": total,
        "by_status": by_status,
        "no_due_date": no_due.len(),
        "no_due_date_bids": no_due
            .into_iter()
            .map(|(id, title)| json!({ "id": id, "title": title }))
            .collect::<Vec<_>>(),
        "open_tasks": open_tasks,
        "overdue": overdue,
    })
}

/// The book, sorted by the NEXT DEADLINE (soonest first; a bid with no deadline at all goes last).
pub fn sort_by_next_deadline(bids: &mut [Bid]) {
    let key = |b: &Bid| next_deadline(b);
    bids.sort_by(|a, b| match (key(a), key(b)) {
        (Some(x), Some(y)) => x.cmp(&y).then_with(|| a.title.cmp(&b.title)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.title.cmp(&b.title),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_days_are_davids_starting_values() {
        let s = BidSettings::default();
        assert_eq!(s.due_days_before, vec![14, 7, 2]);
        assert_eq!(s.question_days_before, vec![2]);
    }

    #[test]
    fn reminder_days_are_validated_by_name() {
        let s = BidSettings::default();
        let err = merge_settings(&s, Some(&[0]), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("due_days_before"), "names the field: {err}");
        let err = merge_settings(&s, None, Some(&[365]))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("question_days_before"),
            "names the field: {err}"
        );
        let ok = merge_settings(&s, Some(&[10, 3, 10, 1]), None).unwrap();
        assert_eq!(ok.due_days_before, vec![10, 3, 1], "sorted, de-duplicated");
        assert_eq!(ok.question_days_before, vec![2], "untouched is kept");
    }

    #[test]
    fn a_deadline_keeps_the_zone_it_was_typed_in() {
        // 2:00 PM in Miami on Jan 15 is 19:00 UTC (EST, UTC-5).
        let utc = parse_deadline("2027-01-15T14:00", "America/New_York")
            .unwrap()
            .unwrap();
        assert_eq!(
            utc.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            "2027-01-15T19:00:00Z"
        );
        assert_eq!(local_clock(utc, "America/New_York"), "2027-01-15T14:00");
        // A full instant is taken as given, whatever zone the bid is stored in.
        let utc = parse_deadline("2027-01-15T14:00:00-05:00", "America/Chicago")
            .unwrap()
            .unwrap();
        assert_eq!(
            utc.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            "2027-01-15T19:00:00Z"
        );
        // A bare date means the end of that day, in the bid's own zone.
        let utc = parse_deadline("2027-01-15", "America/New_York")
            .unwrap()
            .unwrap();
        assert_eq!(local_clock(utc, "America/New_York"), "2027-01-15T23:59");
        // Empty is "no deadline".
        assert!(parse_deadline("   ", "America/New_York").unwrap().is_none());
        // Garbage is refused, not guessed.
        assert!(parse_deadline("next tuesday", "America/New_York").is_err());
    }

    #[test]
    fn statuses_that_close_a_bid_clear_its_tasks() {
        for s in ["submitted", "lost", "no_bid"] {
            assert!(CLOSING.contains(&s), "{s} must clear the open tasks");
        }
        assert!(!CLOSING.contains(&"won"));
        assert!(!CLOSING.contains(&"bidding"));
        assert_eq!(clean_status("No bid").unwrap(), "no_bid");
        assert!(clean_status("maybe").is_err());
    }

    #[test]
    fn the_local_date_is_the_zone_date_not_the_utc_date() {
        // 2027-01-16 02:00 UTC is still 9:00 PM on the 15th in Miami.
        let t = Utc.with_ymd_and_hms(2027, 1, 16, 2, 0, 0).unwrap();
        assert_eq!(
            local_date(t, "America/New_York")
                .format("%Y-%m-%d")
                .to_string(),
            "2027-01-15"
        );
        assert_eq!(
            local_date(t, "UTC").format("%Y-%m-%d").to_string(),
            "2027-01-16"
        );
    }

    #[test]
    fn files_are_links_and_a_bare_filename_is_refused() {
        let ok = clean_files(&json!([{ "name": "RFP.pdf", "url": "https://example.gov/rfp.pdf" }]))
            .unwrap();
        assert_eq!(ok.as_array().unwrap().len(), 1);
        assert!(clean_files(&json!([{ "name": "RFP.pdf", "url": "ftp://x" }])).is_err());
        assert!(clean_files(&json!({ "name": "x" })).is_err());
    }
}
