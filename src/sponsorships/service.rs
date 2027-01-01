//! SPONSORSHIP RECORDS AND REBOOKING — the record, the ending reminders, the rebooking, the
//! Lapsed Sponsors list (kanban t_a3ccbad0, Card 16).
//!
//! Nothing in this file renews or charges a sponsorship. The status vocabulary is the card's own:
//! `upcoming` (starts later), `active` (inside the booked span), `ended` (the last booked slot has
//! passed with no rebooking), `rebooked` (the same sponsor booked the same city with a later end
//! date, which is what stops the remaining reminders).

use std::collections::HashMap;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// The ending reminders: 30, 14 and 7 days before the end date. These are the defaults — a
/// workspace can add a day through its "Sponsorship ending" automation rules (see
/// `reminder_days_for`).
pub const REMINDER_DAYS: [i32; 3] = [30, 14, 7];

/// ONE lapsed list per workspace, with a city tag on each person (David, 2026-12-28).
pub const LAPSED_LIST_NAME: &str = "Lapsed Sponsors";

/// The same base the campaign renderer uses for a booking link (`campaigns::render`).
const BOOKING_BASE: &str = "https://booking.coreswiftcrm.com";

macro_rules! sp_cols {
    () => {
        "id, tenant_id, calendar_id, resource_id, contact_id, sponsor_name, sponsor_email, city, \
         city_slug, placement, start_date, end_date, manual_start_date, manual_end_date, status, \
         rebooked_at, rebooked_by, ended_at, lapsed_at, ending_fired_at, source, created_at, updated_at"
    };
}

macro_rules! rem_cols {
    () => {
        "id, tenant_id, sponsorship_id, days_before, due_date, anchor, status, template_id, \
         to_email, subject, body, outbound_message_id, sent_at, held_at, reason, created_at, updated_at"
    };
}

pub(crate) use rem_cols;
pub(crate) use sp_cols;

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct Sponsorship {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub calendar_id: Uuid,
    pub resource_id: Uuid,
    pub contact_id: Option<Uuid>,
    pub sponsor_name: String,
    pub sponsor_email: String,
    pub city: String,
    pub city_slug: String,
    pub placement: String,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub manual_start_date: Option<NaiveDate>,
    pub manual_end_date: Option<NaiveDate>,
    pub status: String,
    pub rebooked_at: Option<DateTime<Utc>>,
    pub rebooked_by: Option<Uuid>,
    pub ended_at: Option<DateTime<Utc>>,
    pub lapsed_at: Option<DateTime<Utc>>,
    pub ending_fired_at: Option<DateTime<Utc>>,
    pub source: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct Reminder {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub sponsorship_id: Uuid,
    pub days_before: i32,
    pub due_date: NaiveDate,
    pub anchor: NaiveDate,
    pub status: String,
    pub template_id: Option<Uuid>,
    pub to_email: Option<String>,
    pub subject: Option<String>,
    pub body: Option<String>,
    pub outbound_message_id: Option<Uuid>,
    pub sent_at: Option<DateTime<Utc>>,
    pub held_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct TemplateRef {
    pub id: Uuid,
    pub subject: String,
    pub body: String,
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Report {
    pub upcoming: i64,
    pub active: i64,
    pub ended: i64,
    pub rebooked: i64,
    pub lapsed: i64,
    pub with_no_end_date: i64,
    pub reminders_scheduled: i64,
    pub reminders_sent: i64,
    pub reminders_held: i64,
    pub reminders_cancelled: i64,
}

// ── The rebook link ───────────────────────────────────────────────────────────────────────────

/// Percent-encode one query value. The placement names carry spaces and an em dash
/// ("Email — TOP"), so the link is built from bytes, never by hand.
pub fn encode_param(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 8);
    for b in v.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            other => out.push_str(&format!("%{:02X}", other)),
        }
    }
    out
}

/// The link a reminder carries: the right city's own booking calendar, with the placement
/// preselected on the page (`?placement=`).
pub fn rebook_link(calendar_slug: &str, placement: &str) -> String {
    format!(
        "{}/book/{}?placement={}",
        BOOKING_BASE,
        calendar_slug,
        encode_param(placement)
    )
}

// ── Small helpers ─────────────────────────────────────────────────────────────────────────────

fn today_in(tz: Tz) -> NaiveDate {
    Utc::now().with_timezone(&tz).date_naive()
}

async fn calendar_tz(db: &PgPool, calendar_id: Uuid) -> Tz {
    let name: Option<String> =
        sqlx::query_scalar("SELECT timezone FROM booking_calendars WHERE id = $1")
            .bind(calendar_id)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
    name.as_deref()
        .and_then(|t| t.parse::<Tz>().ok())
        .unwrap_or(chrono_tz::America::New_York)
}

/// A date a person reads: "February 28, 2027".
pub fn human_date(d: NaiveDate) -> String {
    d.format("%B %-d, %Y").to_string()
}

/// The city a calendar's sponsor tag (or its publication, or its slug) names, from the SAME city
/// vocabulary a message's `{{city}}` is filled from. Returns (city, city_slug).
///
/// Data-driven: nothing here names a city. `sponsor_tag` ("PB - Sponsor") resolves through the
/// city's own tag code; a calendar with no sponsor tag falls back to its publication name.
pub async fn city_of_calendar(db: &PgPool, tenant_id: Uuid, calendar_id: Uuid) -> (String, String) {
    let row: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT name, slug, sponsor_tag FROM booking_calendars WHERE id = $1 AND tenant_id = $2",
    )
    .bind(calendar_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let Some((name, slug, sponsor_tag)) = row else {
        return (String::new(), String::new());
    };
    let vocab = crate::merge_tokens::city_vocab(db, tenant_id).await;
    let mut city = String::new();
    if let Some(tag) = sponsor_tag
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        if let Some(c) = vocab.city_for_tag(tag, "") {
            city = c;
        }
    }
    if city.is_empty() {
        let head = name.split('—').next().unwrap_or(&name).trim().to_string();
        for cand in [name.trim(), head.as_str(), slug.as_str()] {
            if let Some(c) = vocab.city_for_name(cand) {
                city = c;
                break;
            }
        }
    }
    if city.is_empty() {
        return (String::new(), String::new());
    }
    let city_slug: Option<String> = sqlx::query_scalar(
        "SELECT city_slug FROM newsletter_public_lists \
          WHERE tenant_id = $1 AND lower(city) = lower($2) AND disabled_at IS NULL LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&city)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    (
        city.clone(),
        city_slug.unwrap_or_else(|| slug.split('-').next().unwrap_or("").to_string()),
    )
}

/// The first and last booked day a sponsor holds on one placement of one city, over every live
/// (not cancelled) booking. `None` when there is no live booking at all.
async fn bookings_span(
    db: &PgPool,
    tenant_id: Uuid,
    calendar_id: Uuid,
    resource_id: Uuid,
    email: &str,
    tzname: &str,
) -> (Option<NaiveDate>, Option<NaiveDate>) {
    sqlx::query_as(
        "SELECT MIN((b.starts_at AT TIME ZONE $5::text)::date), \
                MAX((b.starts_at AT TIME ZONE $5::text)::date) \
           FROM booking_bookings b \
           JOIN booking_orders o ON o.id = b.order_id \
          WHERE o.tenant_id = $1 AND o.calendar_id = $2 AND b.resource_id = $3 \
            AND lower(btrim(o.customer_email)) = $4 \
            AND b.status <> 'cancelled' AND o.status = 'confirmed'",
    )
    .bind(tenant_id)
    .bind(calendar_id)
    .bind(resource_id)
    .bind(email)
    .bind(tzname)
    .fetch_one(db)
    .await
    .map(|(a, b): (Option<NaiveDate>, Option<NaiveDate>)| (a, b))
    .unwrap_or((None, None))
}

/// The reminder copy a workspace has loaded for each number of days, read from the two
/// "Sponsorship ending" automation rules (their `days_before` and `template_id` ARE the timing and
/// the copy). Any day a rule does not name falls back to a template named "Sponsorship ending"
/// that carries the day in its name — so a workspace that loaded the 14-day copy but never added
/// the 14-day rule still gets it, instead of holding a reminder for "no copy loaded".
pub async fn reminder_templates(db: &PgPool, tenant_id: Uuid) -> HashMap<i32, TemplateRef> {
    let mut out: HashMap<i32, TemplateRef> = HashMap::new();
    let rows: Vec<(i32, Uuid, String, String)> = sqlx::query_as(
        "SELECT (r.trigger_config->>'days_before')::int AS days, t.id, \
                COALESCE(t.subject, ''), COALESCE(t.body, '') \
           FROM automation_rules r \
           JOIN message_templates t ON t.id::text = r.action_config->>'template_id' \
                                   AND t.tenant_id = r.tenant_id \
          WHERE r.tenant_id = $1 AND r.trigger_type = 'date.renewal' \
            AND r.trigger_config->>'field' = 'sponsor_renewal_date'",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for (days, id, subject, body) in rows {
        out.insert(days, TemplateRef { id, subject, body });
    }
    let fallback: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT id, name, COALESCE(subject, ''), COALESCE(body, '') \
           FROM message_templates \
          WHERE tenant_id = $1 AND lower(name) LIKE '%sponsorship ending%'",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for (id, name, subject, body) in fallback {
        let days = if name.contains("14 day") || name.contains("(14") {
            14
        } else if name.contains("7 day") || name.contains("(7") {
            7
        } else {
            30
        };
        out.entry(days).or_insert(TemplateRef { id, subject, body });
    }
    out
}

/// The reminder days a workspace schedules: the three defaults (30, 14 and 7) UNION every
/// `days_before` its "Sponsorship ending" rules name — the rules are the per-workspace setting
/// (asked for 2026-12-31), so setting up a 45-day rule schedules a 45-day reminder too. Days are
/// clamped to 1..=365 and returned in a stable descending order.
pub fn reminder_days_for(rule_days: &[i32]) -> Vec<i32> {
    let mut days: Vec<i32> = REMINDER_DAYS.to_vec();
    for d in rule_days {
        if (1..=365).contains(d) && !days.contains(d) {
            days.push(*d);
        }
    }
    days.sort_unstable_by(|a, b| b.cmp(a));
    days
}

/// Record a once-only fact. `true` when this call was the first one (the caller fires the trigger).
async fn record_event(
    db: &PgPool,
    tenant_id: Uuid,
    sponsorship_id: Uuid,
    kind: &str,
    dedupe_key: &str,
    detail: Value,
) -> bool {
    sqlx::query(
        "INSERT INTO sponsorship_events (tenant_id, sponsorship_id, kind, dedupe_key, detail) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (tenant_id, dedupe_key) DO NOTHING",
    )
    .bind(tenant_id)
    .bind(sponsorship_id)
    .bind(kind)
    .bind(dedupe_key)
    .bind(detail)
    .execute(db)
    .await
    .map(|r| r.rows_affected() > 0)
    .unwrap_or(false)
}

async fn fire_trigger(db: &PgPool, tenant_id: Uuid, contact_id: Option<Uuid>, event: &str) {
    if let Some(cid) = contact_id {
        crate::invoices::service::fire_trigger(db, tenant_id, cid, event).await;
    }
}

// ── The task David gets when a message cannot be sent or a date is missing ───────────────────

/// One open task for David, deduplicated by its key. `source` is `automation` because that is the
/// vocabulary the tasks table accepts for a machine-written task.
async fn raise_task(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Option<Uuid>,
    source_key: &str,
    title: &str,
    notes: &str,
) {
    let new = crate::tasks::models::NewTask {
        title: title.to_string(),
        notes: Some(notes.to_string()),
        due_date: Some(Utc::now().date_naive()),
        priority: "high".to_string(),
        contact_id,
        opportunity_id: None,
        assigned_to: None,
        created_by: None,
        source: "automation".to_string(),
        source_key: Some(source_key.to_string()),
        trigger_score: None,
        trigger_category: None,
    };
    if let Err(e) = crate::tasks::writer::insert(db, tenant_id, &new).await {
        tracing::warn!(task = source_key, error = %e, "the sponsorship task could not be written");
    }
}

/// Close the open task for a key, once the missing fact has arrived. The done stamp is required by
/// the table's own check constraint.
async fn close_task(db: &PgPool, tenant_id: Uuid, source_key: &str) {
    let _ = sqlx::query(
        "UPDATE tasks SET status = 'done', completed_at = now(), updated_at = now() \
          WHERE tenant_id = $1 AND source_key = $2 AND status = 'open'",
    )
    .bind(tenant_id)
    .bind(source_key)
    .execute(db)
    .await;
}

fn no_end_task_key(sp: &Sponsorship) -> String {
    format!("sponsorship:{}:no-end-date", sp.id)
}

async fn ensure_no_end_task(db: &PgPool, sp: &Sponsorship) {
    let city = if sp.city.trim().is_empty() {
        "your city"
    } else {
        sp.city.as_str()
    };
    let who = if sp.sponsor_name.trim().is_empty() {
        sp.sponsor_email.as_str()
    } else {
        sp.sponsor_name.as_str()
    };
    let title = format!("Add an end date for the {city} sponsorship — {who}");
    let notes = format!(
        "The sponsorship for {who} ({}) in {city} ({}) has no end date, so no ending reminder is \
         scheduled and no email can go out. Add the end date on Partners → Sponsorships, or book \
         the slot the sponsorship covers.",
        sp.sponsor_email, sp.placement
    );
    raise_task(
        db,
        sp.tenant_id,
        sp.contact_id,
        &no_end_task_key(sp),
        &title,
        &notes,
    )
    .await;
}

// ── Reminders ────────────────────────────────────────────────────────────────────────────────

/// Cancel every reminder this sponsorship still has scheduled.
pub async fn cancel_remaining(db: &PgPool, sponsorship_id: Uuid, reason: &str) -> u64 {
    sqlx::query(
        "UPDATE sponsorship_reminders SET status = 'cancelled', reason = $2, updated_at = now() \
          WHERE sponsorship_id = $1 AND status = 'scheduled'",
    )
    .bind(sponsorship_id)
    .bind(reason)
    .execute(db)
    .await
    .map(|r| r.rows_affected())
    .unwrap_or(0)
}

/// Schedule the ending reminders for this record. Idempotent: a pair for the same end date is
/// written once; a pair for an OLD end date is cancelled and a fresh pair is scheduled at the new
/// dates (adding a later slot moves the reminders; a shorter span moves them too).
pub async fn schedule_reminders(db: &PgPool, sp: &Sponsorship) -> Result<(), String> {
    let Some(end) = sp.end_date else {
        return Ok(());
    };
    if matches!(sp.status.as_str(), "ended" | "rebooked") {
        return Ok(());
    }
    let tz = calendar_tz(db, sp.calendar_id).await;
    let today = today_in(tz);
    sqlx::query(
        "UPDATE sponsorship_reminders SET status = 'cancelled', reason = 'end date moved', \
                updated_at = now() \
          WHERE sponsorship_id = $1 AND status = 'scheduled' AND anchor <> $2",
    )
    .bind(sp.id)
    .bind(end)
    .execute(db)
    .await
    .map_err(|e| e.to_string())?;
    let templates = reminder_templates(db, sp.tenant_id).await;
    // The workspace's own rules may add a day (a rule whose trigger_config says days_before 45
    // schedules a 45-day reminder on top of the 30/14/7 defaults).
    let rule_days: Vec<i32> = sqlx::query_scalar(
        "SELECT DISTINCT (trigger_config->>'days_before')::int \
           FROM automation_rules \
          WHERE tenant_id = $1 AND trigger_type = 'date.renewal' \
            AND trigger_config->>'field' = 'sponsor_renewal_date' \
            AND (trigger_config->>'days_before') IS NOT NULL",
    )
    .bind(sp.tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for days in reminder_days_for(&rule_days) {
        let Some(due) = end.checked_sub_signed(Duration::days(days as i64)) else {
            continue;
        };
        // A reminder whose day has already passed is not scheduled; the next one still is.
        if due < today {
            continue;
        }
        let template_id = templates.get(&days).map(|t| t.id);
        sqlx::query(
            "INSERT INTO sponsorship_reminders \
                 (tenant_id, sponsorship_id, days_before, due_date, anchor, status, template_id) \
             VALUES ($1, $2, $3, $4, $5, 'scheduled', $6) \
             ON CONFLICT (sponsorship_id, days_before, anchor) DO NOTHING",
        )
        .bind(sp.tenant_id)
        .bind(sp.id)
        .bind(days)
        .bind(due)
        .bind(end)
        .bind(template_id)
        .execute(db)
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The merge fields for one sponsorship: the four the card names (city, placement, end date, rebook
/// link) plus the start date. The calendar's own slug is read for the link.
pub async fn merge_extra(db: &PgPool, sp: &Sponsorship) -> Value {
    let slug: String = sqlx::query_scalar("SELECT slug FROM booking_calendars WHERE id = $1")
        .bind(sp.calendar_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let mut extra = serde_json::Map::new();
    extra.insert("sponsorship.city".into(), json!(sp.city.trim()));
    extra.insert("sponsorship.placement".into(), json!(sp.placement.trim()));
    extra.insert(
        "sponsorship.end_date".into(),
        json!(sp.end_date.map(human_date).unwrap_or_default()),
    );
    extra.insert(
        "sponsorship.start_date".into(),
        json!(sp.start_date.map(human_date).unwrap_or_default()),
    );
    if !slug.trim().is_empty() && !sp.placement.trim().is_empty() {
        extra.insert(
            "sponsorship.rebook_link".into(),
            json!(rebook_link(&slug, sp.placement.trim())),
        );
    } else {
        extra.insert("sponsorship.rebook_link".into(), json!(""));
    }
    Value::Object(extra)
}

/// Send every due ending reminder. Returns the number sent.
///
/// A message is HELD (never sent) when any field it asks for would print blank or a raw name — the
/// sponsor's city, placement, end date or rebook link, or any other token with no value and no
/// written fallback — and David gets a task naming the missing field.
pub async fn send_due_reminders(db: &PgPool, only_tenant: Option<Uuid>) -> Result<u64, String> {
    let due: Vec<Reminder> = sqlx::query_as(concat!(
        "SELECT ",
        rem_cols!(),
        " FROM sponsorship_reminders \
          WHERE status = 'scheduled' \
            AND ($1::uuid IS NULL OR tenant_id = $1) \
          ORDER BY due_date LIMIT 500"
    ))
    .bind(only_tenant)
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?;
    let mut sent = 0u64;
    for rem in due {
        let sp: Option<Sponsorship> = sqlx::query_as(concat!(
            "SELECT ",
            sp_cols!(),
            " FROM sponsorships WHERE id = $1 AND tenant_id = $2"
        ))
        .bind(rem.sponsorship_id)
        .bind(rem.tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
        let Some(sp) = sp else { continue };
        let tz = calendar_tz(db, sp.calendar_id).await;
        let today = today_in(tz);
        if rem.due_date > today {
            continue;
        }
        // The record is checked again immediately before the send: a sponsorship that ended, was
        // rebooked, or whose end date moved no longer sends this reminder.
        if matches!(sp.status.as_str(), "ended" | "rebooked") {
            let _ = sqlx::query(
                "UPDATE sponsorship_reminders SET status = 'cancelled', reason = $2, updated_at = now() \
                  WHERE id = $1 AND status = 'scheduled'",
            )
            .bind(rem.id)
            .bind(format!("sponsorship is {}", sp.status))
            .execute(db)
            .await;
            continue;
        }
        if sp.end_date != Some(rem.anchor) {
            let _ = sqlx::query(
                "UPDATE sponsorship_reminders SET status = 'cancelled', reason = 'end date moved', \
                        updated_at = now() WHERE id = $1 AND status = 'scheduled'",
            )
            .bind(rem.id)
            .execute(db)
            .await;
            continue;
        }
        let templates = reminder_templates(db, sp.tenant_id).await;
        let Some(tpl) = rem
            .template_id
            .and_then(|id| templates.values().find(|t| t.id == id).cloned())
            .or_else(|| templates.get(&rem.days_before).cloned())
        else {
            hold_reminder(
                db,
                &rem,
                &sp,
                "no reminder message is loaded for this account",
                &["message copy".to_string()],
            )
            .await;
            continue;
        };
        let email = if sp.sponsor_email.trim().is_empty() {
            String::new()
        } else {
            sp.sponsor_email.trim().to_string()
        };
        let contact = match sp.contact_id {
            Some(cid) => crate::merge_tokens::ContactVars::load(db, sp.tenant_id, cid).await,
            None => crate::merge_tokens::ContactVars::load_by_email(db, sp.tenant_id, &email).await,
        };
        let extra = merge_extra(db, &sp).await;
        let vars = crate::merge_tokens::build_vars(db, sp.tenant_id, contact.as_ref(), &extra)
            .await
            .to_value();
        let mut blank: Vec<String> = Vec::new();
        for t in crate::merge_tokens::blank_tokens(&tpl.subject, &vars) {
            if !blank.contains(&t) {
                blank.push(t);
            }
        }
        for t in crate::merge_tokens::blank_tokens(&tpl.body, &vars) {
            if !blank.contains(&t) {
                blank.push(t);
            }
        }
        if email.is_empty() {
            blank.push("the sponsor's email address".to_string());
        }
        if !blank.is_empty() {
            let reason = format!("blank field(s): {}", blank.join(", "));
            hold_reminder(db, &rem, &sp, &reason, &blank).await;
            continue;
        }
        let (subject, _) = crate::merge_tokens::render(&tpl.subject, &vars);
        let (body, _) = crate::merge_tokens::render(&tpl.body, &vars);
        if subject.trim().is_empty() || body.trim().is_empty() {
            hold_reminder(
                db,
                &rem,
                &sp,
                "the reminder rendered empty",
                &["message copy".to_string()],
            )
            .await;
            continue;
        }
        match crate::email::send_plain_email_tracked(db, sp.tenant_id, &email, &subject, &body)
            .await
        {
            Ok(outbound_id) => {
                let _ = sqlx::query(
                    "UPDATE sponsorship_reminders \
                        SET status = 'sent', to_email = $2, subject = $3, body = $4, \
                            outbound_message_id = $5, sent_at = now(), reason = NULL, \
                            updated_at = now() \
                      WHERE id = $1 AND status = 'scheduled'",
                )
                .bind(rem.id)
                .bind(&email)
                .bind(&subject)
                .bind(&body)
                .bind(outbound_id)
                .execute(db)
                .await;
                sent += 1;
            }
            Err(e) => {
                tracing::warn!(reminder = %rem.id, error = %e, "a sponsorship reminder could not be queued");
                let _ = sqlx::query(
                    "UPDATE sponsorship_reminders SET status = 'failed', reason = $2, updated_at = now() \
                      WHERE id = $1 AND status = 'scheduled'",
                )
                .bind(rem.id)
                .bind(format!("could not queue: {e}"))
                .execute(db)
                .await;
            }
        }
    }
    Ok(sent)
}

/// Hold one reminder: nothing is sent, the reason and the missing fields are kept, and David gets
/// one task (deduplicated per reminder) naming exactly what is blank.
async fn hold_reminder(
    db: &PgPool,
    rem: &Reminder,
    sp: &Sponsorship,
    reason: &str,
    _blank: &[String],
) {
    let _ = sqlx::query(
        "UPDATE sponsorship_reminders \
            SET status = 'held', held_at = now(), reason = $2, to_email = $3, \
                subject = $4, body = $5, updated_at = now() \
          WHERE id = $1 AND status = 'scheduled'",
    )
    .bind(rem.id)
    .bind(reason)
    .bind(&sp.sponsor_email)
    .bind(&rem.subject)
    .bind(&rem.body)
    .execute(db)
    .await;
    let key = format!(
        "sponsorship:{}:held:{}-{}",
        sp.id, rem.days_before, rem.anchor
    );
    let title = format!(
        "Sponsorship reminder held — {} in {}",
        if sp.placement.trim().is_empty() {
            "a placement"
        } else {
            sp.placement.as_str()
        },
        if sp.city.trim().is_empty() {
            "an unnamed city"
        } else {
            sp.city.as_str()
        }
    );
    let notes = format!(
        "The {} ({} days before the end date) reminder for {} was not sent: {}. Fix the missing \
         detail on Partners → Sponsorships and send it from there.",
        sp.sponsor_email, rem.days_before, sp.sponsor_email, reason
    );
    raise_task(db, sp.tenant_id, sp.contact_id, &key, &title, &notes).await;
}

// ── The record: sync from bookings ───────────────────────────────────────────────────────────

/// Create or refresh the sponsorship record for one sponsor, city and placement from the live
/// bookings, then schedule its reminders.
#[allow(clippy::too_many_arguments)]
async fn refresh_record(
    db: &PgPool,
    tenant_id: Uuid,
    calendar_id: Uuid,
    resource_id: Uuid,
    placement: &str,
    email: &str,
    contact_id: Option<Uuid>,
    sponsor_name: &str,
) -> Result<Option<Sponsorship>, String> {
    let tzname: String = sqlx::query_scalar(
        "SELECT COALESCE(timezone, 'America/New_York') FROM booking_calendars WHERE id = $1",
    )
    .bind(calendar_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .unwrap_or_else(|| "America/New_York".to_string());
    let (b_start, b_end) =
        bookings_span(db, tenant_id, calendar_id, resource_id, email, &tzname).await;
    let (city, city_slug) = city_of_calendar(db, tenant_id, calendar_id).await;
    let sp: Sponsorship = sqlx::query_as(concat!(
        "INSERT INTO sponsorships \
             (tenant_id, calendar_id, resource_id, contact_id, sponsor_name, sponsor_email, city, \
              city_slug, placement, start_date, end_date) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) \
         ON CONFLICT (calendar_id, resource_id, sponsor_email) DO UPDATE SET \
             contact_id = COALESCE(EXCLUDED.contact_id, sponsorships.contact_id), \
             sponsor_name = CASE WHEN btrim(EXCLUDED.sponsor_name) <> '' \
                                 THEN EXCLUDED.sponsor_name ELSE sponsorships.sponsor_name END, \
             city = CASE WHEN btrim(EXCLUDED.city) <> '' THEN EXCLUDED.city ELSE sponsorships.city END, \
             city_slug = CASE WHEN btrim(EXCLUDED.city_slug) <> '' \
                              THEN EXCLUDED.city_slug ELSE sponsorships.city_slug END, \
             placement = CASE WHEN btrim(EXCLUDED.placement) <> '' \
                              THEN EXCLUDED.placement ELSE sponsorships.placement END, \
             start_date = LEAST(sponsorships.manual_start_date, EXCLUDED.start_date), \
             end_date = GREATEST(sponsorships.manual_end_date, EXCLUDED.end_date), \
             updated_at = now() \
         RETURNING ",
        sp_cols!()
    ))
    .bind(tenant_id)
    .bind(calendar_id)
    .bind(resource_id)
    .bind(contact_id)
    .bind(sponsor_name.trim())
    .bind(email)
    .bind(&city)
    .bind(&city_slug)
    .bind(placement.trim())
    .bind(b_start)
    .bind(b_end)
    .fetch_one(db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(Some(sp))
}

/// After any record changes: status, reminders, and the task for a record with no end date.
pub async fn after_record_change(db: &PgPool, sp: &Sponsorship) -> Result<(), String> {
    if sp.end_date.is_none() {
        cancel_remaining(db, sp.id, "no end date").await;
        ensure_no_end_task(db, sp).await;
        return Ok(());
    }
    close_task(db, sp.tenant_id, &no_end_task_key(sp)).await;
    schedule_reminders(db, sp).await
}

/// Sync every sponsorship the bookings of ONE order describe. Returns how many records were
/// touched. Safe to call on a held, confirmed or cancelled order alike: the record always mirrors
/// the CONFIRMED bookings, so a hold that is never paid creates no sponsorship and no reminder,
/// and a cancelled booking stops counting.
pub async fn sync_for_order(db: &PgPool, order_id: Uuid) -> Result<usize, String> {
    let ord: Option<(Uuid, Uuid, String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT tenant_id, calendar_id, customer_email, customer_name, contact_id \
           FROM booking_orders WHERE id = $1",
    )
    .bind(order_id)
    .fetch_optional(db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((tenant_id, calendar_id, email, name, contact_id)) = ord else {
        return Ok(0);
    };
    let email = email.trim().to_lowercase();
    if email.is_empty() {
        return Ok(0);
    }
    let cal: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT kind, sponsor_tag FROM booking_calendars WHERE id = $1 AND tenant_id = $2",
    )
    .bind(calendar_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(|e| e.to_string())?;
    let Some((kind, sponsor_tag)) = cal else {
        return Ok(0);
    };
    // Only an ad-slot calendar (inventory positions with a sponsor tag) books sponsorships. A plain
    // inventory calendar for another kind of business must never grow sponsorship records.
    if kind != "inventory" || sponsor_tag.unwrap_or_default().trim().is_empty() {
        return Ok(0);
    }
    // Every placement this sponsor holds a live booking on, in this city…
    let live: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT r.id, r.name FROM booking_bookings b \
           JOIN booking_orders o ON o.id = b.order_id \
           JOIN booking_resources r ON r.id = b.resource_id \
          WHERE o.tenant_id = $1 AND o.calendar_id = $2 \
            AND lower(btrim(o.customer_email)) = $3 \
            AND b.status <> 'cancelled' AND o.status = 'confirmed' \
          GROUP BY r.id, r.name",
    )
    .bind(tenant_id)
    .bind(calendar_id)
    .bind(&email)
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?;
    // …and every placement it already has a record on (a cancelled booking shrinks its end date).
    let existing: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT resource_id, placement FROM sponsorships \
          WHERE tenant_id = $1 AND calendar_id = $2 AND sponsor_email = $3",
    )
    .bind(tenant_id)
    .bind(calendar_id)
    .bind(&email)
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?;
    let mut seen: Vec<Uuid> = Vec::new();
    let mut touched = 0usize;
    for (resource_id, placement) in live.into_iter().chain(existing.into_iter()) {
        if seen.contains(&resource_id) {
            continue;
        }
        seen.push(resource_id);
        let row = refresh_record(
            db,
            tenant_id,
            calendar_id,
            resource_id,
            &placement,
            &email,
            contact_id,
            &name,
        )
        .await?;
        if let Some(sp) = row {
            rebook_pass(db, tenant_id, calendar_id, &email).await?;
            let fresh: Option<Sponsorship> = sqlx::query_as(concat!(
                "SELECT ",
                sp_cols!(),
                " FROM sponsorships WHERE id = $1"
            ))
            .bind(sp.id)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
            if let Some(sp) = fresh {
                after_record_change(db, &sp).await?;
            }
            touched += 1;
        }
    }
    Ok(touched)
}

/// Record a sponsorship by hand (a legacy or offline sponsorship no booking row describes). The
/// end date is optional: without one, no reminder is scheduled and David gets a task.
pub async fn create_manual(
    db: &PgPool,
    tenant_id: Uuid,
    calendar_id: Uuid,
    resource_id: Uuid,
    sponsor_email: &str,
    sponsor_name: &str,
    start_date: Option<NaiveDate>,
    end_date: Option<NaiveDate>,
) -> Result<Sponsorship, String> {
    let email = sponsor_email.trim().to_lowercase();
    let (city, city_slug) = city_of_calendar(db, tenant_id, calendar_id).await;
    let placement: Option<String> =
        sqlx::query_scalar("SELECT name FROM booking_resources WHERE id = $1 AND calendar_id = $2")
            .bind(resource_id)
            .bind(calendar_id)
            .fetch_optional(db)
            .await
            .map_err(|e| e.to_string())?;
    let placement =
        placement.ok_or_else(|| "that placement is not on this calendar".to_string())?;
    let contact_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = $2 LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let tzname: String = sqlx::query_scalar(
        "SELECT COALESCE(timezone, 'America/New_York') FROM booking_calendars WHERE id = $1",
    )
    .bind(calendar_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .unwrap_or_else(|| "America/New_York".to_string());
    let (b_start, b_end) =
        bookings_span(db, tenant_id, calendar_id, resource_id, &email, &tzname).await;
    let start = match (start_date, b_start) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let end = match (end_date, b_end) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let sp: Sponsorship = sqlx::query_as(concat!(
        "INSERT INTO sponsorships \
             (tenant_id, calendar_id, resource_id, contact_id, sponsor_name, sponsor_email, city, \
              city_slug, placement, start_date, end_date, manual_start_date, manual_end_date, source) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,'manual') \
         ON CONFLICT (calendar_id, resource_id, sponsor_email) DO UPDATE SET \
             sponsor_name = CASE WHEN btrim(EXCLUDED.sponsor_name) <> '' \
                                 THEN EXCLUDED.sponsor_name ELSE sponsorships.sponsor_name END, \
             contact_id = COALESCE(EXCLUDED.contact_id, sponsorships.contact_id), \
             manual_start_date = EXCLUDED.manual_start_date, \
             manual_end_date = EXCLUDED.manual_end_date, \
             start_date = EXCLUDED.start_date, \
             end_date = EXCLUDED.end_date, \
             updated_at = now() \
         RETURNING ",
        sp_cols!()
    ))
    .bind(tenant_id)
    .bind(calendar_id)
    .bind(resource_id)
    .bind(contact_id)
    .bind(sponsor_name.trim())
    .bind(&email)
    .bind(&city)
    .bind(&city_slug)
    .bind(&placement)
    .bind(start)
    .bind(end)
    .bind(start_date)
    .bind(end_date)
    .fetch_one(db)
    .await
    .map_err(|e| e.to_string())?;
    rebook_pass(db, tenant_id, calendar_id, &email).await?;
    let fresh: Option<Sponsorship> = sqlx::query_as(concat!(
        "SELECT ",
        sp_cols!(),
        " FROM sponsorships WHERE id = $1"
    ))
    .bind(sp.id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let sp = fresh.unwrap_or(sp);
    after_record_change(db, &sp).await?;
    Ok(sp)
}

/// Move (or set) the end date of one record by hand, then move its reminders with it.
pub async fn set_end_date(
    db: &PgPool,
    tenant_id: Uuid,
    sponsorship_id: Uuid,
    end_date: Option<NaiveDate>,
) -> Result<Sponsorship, String> {
    let sp: Sponsorship = sqlx::query_as(concat!(
        "SELECT ",
        sp_cols!(),
        " FROM sponsorships WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(sponsorship_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "that sponsorship was not found".to_string())?;
    let tzname: String = sqlx::query_scalar(
        "SELECT COALESCE(timezone, 'America/New_York') FROM booking_calendars WHERE id = $1",
    )
    .bind(sp.calendar_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .unwrap_or_else(|| "America/New_York".to_string());
    let (_bs, b_end) = bookings_span(
        db,
        tenant_id,
        sp.calendar_id,
        sp.resource_id,
        &sp.sponsor_email,
        &tzname,
    )
    .await;
    let end = match (end_date, b_end) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let start = match (sp.start_date, end) {
        (Some(s), Some(e)) if s > e => Some(e),
        (s, _) => s,
    };
    sqlx::query(
        "UPDATE sponsorships SET manual_end_date = $2, end_date = $3, start_date = $4, \
                status = CASE WHEN status = 'rebooked' THEN status \
                              WHEN $3::date IS NULL THEN 'upcoming' \
                              ELSE status END, \
                updated_at = now() \
          WHERE id = $1",
    )
    .bind(sponsorship_id)
    .bind(end_date)
    .bind(end)
    .bind(start)
    .execute(db)
    .await
    .map_err(|e| e.to_string())?;
    let sp: Sponsorship = sqlx::query_as(concat!(
        "SELECT ",
        sp_cols!(),
        " FROM sponsorships WHERE id = $1"
    ))
    .bind(sponsorship_id)
    .fetch_one(db)
    .await
    .map_err(|e| e.to_string())?;
    after_record_change(db, &sp).await?;
    Ok(sp)
}

// ── Rebooking ────────────────────────────────────────────────────────────────────────────────

/// The same sponsor booked the same city with a later end date: every earlier-ending record of
/// that sponsor in that city is `rebooked` and its remaining reminders stop.
async fn rebook_pass(
    db: &PgPool,
    tenant_id: Uuid,
    calendar_id: Uuid,
    email: &str,
) -> Result<(), String> {
    let rows: Vec<Sponsorship> = sqlx::query_as(concat!(
        "SELECT ",
        sp_cols!(),
        " FROM sponsorships WHERE tenant_id = $1 AND calendar_id = $2 AND sponsor_email = $3"
    ))
    .bind(tenant_id)
    .bind(calendar_id)
    .bind(email)
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?;
    let latest = rows
        .iter()
        .filter(|s| s.status != "ended")
        .filter_map(|s| s.end_date.map(|d| (s.id, d)))
        .max_by_key(|(_, d)| *d);
    let Some((top_id, top_end)) = latest else {
        return Ok(());
    };
    for s in &rows {
        let Some(end) = s.end_date else { continue };
        if top_end > end && matches!(s.status.as_str(), "upcoming" | "active") {
            sqlx::query(
                "UPDATE sponsorships SET status = 'rebooked', rebooked_at = now(), \
                        rebooked_by = $2, updated_at = now() \
                  WHERE id = $1 AND status IN ('upcoming', 'active')",
            )
            .bind(s.id)
            .bind(top_id)
            .execute(db)
            .await
            .map_err(|e| e.to_string())?;
            cancel_remaining(db, s.id, "rebooked").await;
            let key = format!("rebooked:{}:{}", s.id, top_end);
            if record_event(
                db,
                tenant_id,
                s.id,
                "rebooked",
                &key,
                json!({
                    "new_end_date": top_end.to_string(),
                    "superseded_by": top_id.to_string(),
                    "superseding_end_date": top_end.to_string(),
                }),
            )
            .await
            {
                fire_trigger(db, tenant_id, s.contact_id, "SponsorshipRebooked").await;
            }
        }
    }
    Ok(())
}

// ── Lapsed Sponsors ──────────────────────────────────────────────────────────────────────────

/// The ONE "Lapsed Sponsors" list for the workspace, created on first use.
async fn lapsed_list_id(db: &PgPool, tenant_id: Uuid) -> Option<Uuid> {
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM lists WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(LAPSED_LIST_NAME)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if let Some(id) = existing {
        return Some(id);
    }
    let id = Uuid::new_v4();
    let _ = sqlx::query(
        "INSERT INTO lists (id, tenant_id, name, description, list_type, is_active, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'static', true, now(), now()) \
         ON CONFLICT (tenant_id, name) DO NOTHING",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(LAPSED_LIST_NAME)
    .bind("Sponsors whose sponsorship ended and who did not rebook. One list; each person carries the city tag.")
    .execute(db)
    .await;
    sqlx::query_scalar(
        "SELECT id FROM lists WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(LAPSED_LIST_NAME)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// The sponsor's CRM contact: the one on the record, else matched by email, else written so the
/// person can carry the city tag. Never a second contact for the same address.
async fn contact_for(db: &PgPool, sp: &Sponsorship) -> Option<Uuid> {
    if let Some(cid) = sp.contact_id {
        return Some(cid);
    }
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = $2 LIMIT 1",
    )
    .bind(sp.tenant_id)
    .bind(sp.sponsor_email.to_lowercase())
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if existing.is_some() {
        return existing;
    }
    let id = Uuid::new_v4();
    let name = sp.sponsor_name.trim();
    let (first, last) = match name.split_once(' ') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (name.to_string(), String::new()),
    };
    let ok = sqlx::query(
        "INSERT INTO contacts (id, tenant_id, first_name, last_name, email, phone, company, \
                               source, is_active, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, NULL, NULL, NULL, true, now(), now())",
    )
    .bind(id)
    .bind(sp.tenant_id)
    .bind(&first)
    .bind(&last)
    .bind(sp.sponsor_email.trim())
    .execute(db)
    .await
    .is_ok();
    if ok {
        let _ = sqlx::query(
            "UPDATE sponsorships SET contact_id = $2, updated_at = now() WHERE id = $1",
        )
        .bind(sp.id)
        .bind(id)
        .execute(db)
        .await;
        Some(id)
    } else {
        None
    }
}

/// The day after a sponsorship ends without a rebooking: the sponsor joins the ONE Lapsed Sponsors
/// list and carries the CITY TAG. Returns true when something changed.
async fn add_to_lapsed(db: &PgPool, sp: &Sponsorship) -> bool {
    let Some(contact_id) = contact_for(db, sp).await else {
        return false;
    };
    let mut changed = false;
    if let Some(list_id) = lapsed_list_id(db, sp.tenant_id).await {
        let inserted = sqlx::query(
            "INSERT INTO list_members (id, list_id, contact_id, tenant_id, added_manually) \
             VALUES ($1, $2, $3, $4, false) ON CONFLICT DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(list_id)
        .bind(contact_id)
        .bind(sp.tenant_id)
        .execute(db)
        .await;
        if let Ok(r) = inserted {
            if r.rows_affected() > 0 {
                changed = true;
                let _ = sqlx::query(
                    "UPDATE lists SET member_count = \
                         (SELECT count(*) FROM list_members WHERE list_id = $1), updated_at = now() \
                      WHERE id = $1",
                )
                .bind(list_id)
                .execute(db)
                .await;
                crate::automation::engine::fire_list_trigger(
                    db,
                    sp.tenant_id,
                    contact_id,
                    list_id,
                    "ListAdded",
                )
                .await;
            }
        }
    }
    // The city tag: the city's own existing tag (e.g. "Boca Raton"), created only when the
    // workspace has none.
    let city = sp.city.trim();
    if !city.is_empty() {
        match crate::tags::apply_by_name(db, sp.tenant_id, "contact", contact_id, city, None).await
        {
            Ok(Some(_)) => changed = true,
            Ok(None) => {
                if crate::tags::apply_or_create_by_name(
                    db,
                    sp.tenant_id,
                    "contact",
                    contact_id,
                    city,
                    None,
                )
                .await
                .is_ok()
                {
                    changed = true;
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "the city tag could not be applied to a lapsed sponsor")
            }
        }
    }
    changed
}

// ── The reconcile pass ───────────────────────────────────────────────────────────────────────

/// Recompute every sponsorship from its bookings, move the status, schedule or cancel the
/// reminders, fire the ending trigger on the day the last booked slot arrives, and add the sponsors
/// who did not rebook to Lapsed Sponsors the day after. Idempotent: run it twice, nothing doubles.
pub async fn reconcile(db: &PgPool, only_tenant: Option<Uuid>) -> Result<Report, String> {
    let rows: Vec<Sponsorship> = sqlx::query_as(concat!(
        "SELECT ",
        sp_cols!(),
        " FROM sponsorships WHERE ($1::uuid IS NULL OR tenant_id = $1) \
          ORDER BY created_at LIMIT 2000"
    ))
    .bind(only_tenant)
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?;
    let mut cities: Vec<(Uuid, Uuid, String)> = Vec::new();
    for mut sp in rows {
        let tzname: String = sqlx::query_scalar(
            "SELECT COALESCE(timezone, 'America/New_York') FROM booking_calendars WHERE id = $1",
        )
        .bind(sp.calendar_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "America/New_York".to_string());
        let tz: Tz = tzname.parse().unwrap_or(chrono_tz::America::New_York);
        let today = today_in(tz);
        let (b_start, b_end) = bookings_span(
            db,
            sp.tenant_id,
            sp.calendar_id,
            sp.resource_id,
            &sp.sponsor_email,
            &tzname,
        )
        .await;
        let start = match (sp.manual_start_date, b_start) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let end = match (sp.manual_end_date, b_end) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        if sp.start_date != start || sp.end_date != end {
            let _ = sqlx::query(
                "UPDATE sponsorships SET start_date = $2, end_date = $3, updated_at = now() \
                  WHERE id = $1",
            )
            .bind(sp.id)
            .bind(start)
            .bind(end)
            .execute(db)
            .await;
            sp.start_date = start;
            sp.end_date = end;
        }
        if sp.status != "rebooked" {
            let want = match (sp.end_date, sp.start_date) {
                (None, _) => "upcoming",
                (Some(_), Some(s)) if today < s => "upcoming",
                (Some(e), _) if today <= e => "active",
                (Some(_), _) => "ended",
            };
            if want != sp.status {
                let _ = sqlx::query(
                    "UPDATE sponsorships SET status = $2, \
                            ended_at = CASE WHEN $2 = 'ended' THEN COALESCE(ended_at, now()) ELSE NULL END, \
                            updated_at = now() \
                      WHERE id = $1",
                )
                .bind(sp.id)
                .bind(want)
                .execute(db)
                .await;
                sp.status = want.to_string();
            }
        }
        match sp.status.as_str() {
            "ended" => {
                cancel_remaining(db, sp.id, "sponsorship ended").await;
                if sp.lapsed_at.is_none() {
                    // The DAY AFTER the last booked slot, with no rebooking: Lapsed Sponsors.
                    let lapsed = add_to_lapsed(db, &sp).await;
                    let _ = sqlx::query(
                        "UPDATE sponsorships SET lapsed_at = now(), updated_at = now() WHERE id = $1",
                    )
                    .bind(sp.id)
                    .execute(db)
                    .await;
                    let _ = record_event(
                        db,
                        sp.tenant_id,
                        sp.id,
                        "lapsed",
                        &format!(
                            "lapsed:{}:{}",
                            sp.id,
                            sp.end_date.map(|d| d.to_string()).unwrap_or_default()
                        ),
                        json!({ "city": sp.city, "added_to_list": lapsed }),
                    )
                    .await;
                }
            }
            "upcoming" | "active" => {
                if let Some(end) = sp.end_date {
                    if today >= end && sp.ending_fired_at.is_none() {
                        let key = format!("ending:{}:{}", sp.id, end);
                        if record_event(
                            db,
                            sp.tenant_id,
                            sp.id,
                            "ending",
                            &key,
                            json!({ "end_date": end.to_string(), "city": sp.city }),
                        )
                        .await
                        {
                            fire_trigger(db, sp.tenant_id, sp.contact_id, "SponsorshipEnding")
                                .await;
                        }
                        let _ = sqlx::query(
                            "UPDATE sponsorships SET ending_fired_at = now(), updated_at = now() \
                              WHERE id = $1",
                        )
                        .bind(sp.id)
                        .execute(db)
                        .await;
                    }
                }
                if sp.end_date.is_some() {
                    close_task(db, sp.tenant_id, &no_end_task_key(&sp)).await;
                    let _ = schedule_reminders(db, &sp).await;
                } else {
                    ensure_no_end_task(db, &sp).await;
                }
            }
            "rebooked" => {
                cancel_remaining(db, sp.id, "rebooked").await;
            }
            _ => {}
        }
        cities.push((sp.tenant_id, sp.calendar_id, sp.sponsor_email.clone()));
    }
    // The rebook pass over each (tenant, city, sponsor) pair, after the dates are fresh.
    cities.sort();
    cities.dedup();
    for (tenant_id, calendar_id, email) in cities {
        let _ = rebook_pass(db, tenant_id, calendar_id, &email).await;
        // A rebooking that no longer exists (the later booking was cancelled) puts an earlier record
        // back on the calendar: restore its status and its reminders.
        restore_rebooks(db, tenant_id, calendar_id, &email).await;
    }
    report_for(db, only_tenant).await
}

/// A `rebooked` record whose later sponsorship is gone (cancelled, moved earlier or ended) comes
/// back: status from its own dates, reminders rescheduled.
async fn restore_rebooks(db: &PgPool, tenant_id: Uuid, calendar_id: Uuid, email: &str) {
    let rows: Vec<Sponsorship> = sqlx::query_as(concat!(
        "SELECT ",
        sp_cols!(),
        " FROM sponsorships WHERE tenant_id = $1 AND calendar_id = $2 AND sponsor_email = $3"
    ))
    .bind(tenant_id)
    .bind(calendar_id)
    .bind(email)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let top = rows
        .iter()
        .filter(|s| s.status != "ended")
        .filter_map(|s| s.end_date.map(|d| (s.id, d)))
        .max_by_key(|(_, d)| *d);
    let Some((top_id, top_end)) = top else { return };
    for s in rows.iter().filter(|s| s.status == "rebooked") {
        let Some(end) = s.end_date else { continue };
        if top_id == s.id || top_end <= end {
            let tz = calendar_tz(db, calendar_id).await;
            let today = today_in(tz);
            let want = match (s.start_date, s.end_date) {
                (Some(st), Some(_)) if today < st => "upcoming",
                (_, Some(e)) if today <= e => "active",
                (_, Some(_)) => "ended",
                (_, None) => "upcoming",
            };
            let _ = sqlx::query(
                "UPDATE sponsorships SET status = $2, rebooked_at = NULL, rebooked_by = NULL, \
                        updated_at = now() WHERE id = $1",
            )
            .bind(s.id)
            .bind(want)
            .execute(db)
            .await;
            if want != "ended" {
                let mut fresh = s.clone();
                fresh.status = want.to_string();
                let _ = schedule_reminders(db, &fresh).await;
            }
        }
    }
}

// ── The report ───────────────────────────────────────────────────────────────────────────────

pub async fn report_for(db: &PgPool, only_tenant: Option<Uuid>) -> Result<Report, String> {
    let row: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT \
             count(*) FILTER (WHERE status = 'upcoming'), \
             count(*) FILTER (WHERE status = 'active'), \
             count(*) FILTER (WHERE status = 'ended'), \
             count(*) FILTER (WHERE status = 'rebooked'), \
             count(*) FILTER (WHERE lapsed_at IS NOT NULL), \
             count(*) FILTER (WHERE end_date IS NULL) \
           FROM sponsorships WHERE ($1::uuid IS NULL OR tenant_id = $1)",
    )
    .bind(only_tenant)
    .fetch_one(db)
    .await
    .map_err(|e| e.to_string())?;
    let rem: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT \
             count(*) FILTER (WHERE status = 'scheduled'), \
             count(*) FILTER (WHERE status = 'sent'), \
             count(*) FILTER (WHERE status = 'held'), \
             count(*) FILTER (WHERE status = 'cancelled') \
           FROM sponsorship_reminders WHERE ($1::uuid IS NULL OR tenant_id = $1)",
    )
    .bind(only_tenant)
    .fetch_one(db)
    .await
    .map_err(|e| e.to_string())?;
    Ok(Report {
        upcoming: row.0,
        active: row.1,
        ended: row.2,
        rebooked: row.3,
        lapsed: row.4,
        with_no_end_date: row.5,
        reminders_scheduled: rem.0,
        reminders_sent: rem.1,
        reminders_held: rem.2,
        reminders_cancelled: rem.3,
    })
}

/// The daily pass: reconcile, then send what is due.
pub async fn run_jobs(db: &PgPool, only_tenant: Option<Uuid>) -> Result<Report, String> {
    let rep = reconcile(db, only_tenant).await?;
    let _ = send_due_reminders(db, only_tenant).await?;
    Ok(rep)
}

/// One record as the console, the API and the rebook link need it.
pub async fn record_json(db: &PgPool, sp: &Sponsorship) -> Value {
    let slug: String = sqlx::query_scalar("SELECT slug FROM booking_calendars WHERE id = $1")
        .bind(sp.calendar_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let contact: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT concat_ws(' ', first_name, last_name), email FROM contacts \
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(sp.contact_id)
    .bind(sp.tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let link = if slug.trim().is_empty() || sp.placement.trim().is_empty() {
        String::new()
    } else {
        rebook_link(&slug, sp.placement.trim())
    };
    json!({
        "id": sp.id,
        "calendar_id": sp.calendar_id,
        "resource_id": sp.resource_id,
        "contact_id": sp.contact_id,
        "sponsor_name": sp.sponsor_name,
        "sponsor_email": sp.sponsor_email,
        "contact_name": contact.as_ref().and_then(|c| c.0.clone()),
        "city": sp.city,
        "city_slug": sp.city_slug,
        "placement": sp.placement,
        "start_date": sp.start_date.map(|d| d.to_string()),
        "end_date": sp.end_date.map(|d| d.to_string()),
        "status": sp.status,
        "status_label": match sp.status.as_str() {
            "upcoming" => "Upcoming",
            "active" => "Active",
            "ended" => "Ended",
            "rebooked" => "Rebooked",
            other => other,
        },
        "rebook_link": link,
        "rebooked_at": sp.rebooked_at.map(|d| d.to_rfc3339()),
        "rebooked_by": sp.rebooked_by,
        "ended_at": sp.ended_at.map(|d| d.to_rfc3339()),
        "lapsed_at": sp.lapsed_at.map(|d| d.to_rfc3339()),
        "source": sp.source,
        "created_at": sp.created_at.to_rfc3339(),
        "updated_at": sp.updated_at.to_rfc3339(),
    })
}

/// Days from today (the calendar's own day) until the end date; negative once it has passed.
pub fn days_to_end(end: Option<NaiveDate>, tz: Tz) -> Option<i64> {
    let today = today_in(tz);
    end.map(|e| (e - today).num_days())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rebook_link_opens_the_city_calendar_on_its_placement() {
        let l = rebook_link("br-sponsor-signup", "Email — TOP");
        assert_eq!(
            l,
            "https://booking.coreswiftcrm.com/book/br-sponsor-signup?placement=Email%20%E2%80%94%20TOP"
        );
        assert!(l.contains("br-sponsor-signup"));
    }

    #[test]
    fn a_date_reads_the_way_a_letter_reads_it() {
        let d = NaiveDate::from_ymd_opt(2027, 2, 28).unwrap();
        assert_eq!(human_date(d), "February 28, 2027");
        assert_eq!(d.format("%Y").to_string(), "2027");
    }

    #[test]
    fn the_three_default_reminder_days_and_any_rule_day_are_scheduled() {
        assert_eq!(reminder_days_for(&[]), vec![30, 14, 7]);
        assert_eq!(reminder_days_for(&[30, 7]), vec![30, 14, 7]);
        assert_eq!(reminder_days_for(&[45]), vec![45, 30, 14, 7]);
        // nonsense days never schedule a reminder
        assert_eq!(reminder_days_for(&[0, -5, 9999]), vec![30, 14, 7]);
    }
}
