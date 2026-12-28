//! Daily call list — the ONE service (kanban t_60fb3c21).
//!
//! "Call today" is up to 25 people, ranked by the FIRST reason that fits:
//!
//!   1. a callback due today or overdue        (a `call_results` row, outcome `callback`)
//!   2. a reply waiting for an answer          (the open "Reply needed" task Card 1 writes)
//!   3. ready now                              (the scoring engine's 72-hour `ready_until`:
//!                                              booked, asked for a quote, or called in)
//!   4. a quote viewed but not accepted        (reads `quotes` when that feature exists)
//!   5. an invoice overdue                     (reads `invoices` when that feature exists)
//!   6. a hot score                            (the scoring engine's band)
//!
//! Nothing is stored to "build" the list: it is read from the rows that already describe each
//! contact, so it is the list for TODAY in the account's own time zone on every load, and a result
//! saved on this screen leaves the list on the next read (nothing can go stale overnight).
//!
//! What keeps somebody OFF the list:
//!   * the account has been told to stop contacting them — an `email_suppressions` row with reason
//!     `unsubscribed`, `complaint` or `manual` for their address (a `hard_bounce` is a delivery
//!     problem, not the person saying stop, so it does not exclude them);
//!   * their latest call result is "Not interested" (which also stops Sales follow-up);
//!   * no phone number this app can dial (7–15 digits after the formatting is stripped);
//!   * they were called in the last 24 hours — unless a callback is due today or overdue;
//!   * a callback they asked for is still in the FUTURE — they come back on the day it is due.
//!
//! Reasons 4 and 5 belong to features this CRM does not have yet (quotes and invoices). They are
//! READY TO FILL, never guessed: the service looks for the table and the columns it needs, uses
//! them when they exist, and otherwise the screen says those two reasons are not available yet
//! instead of inventing a row.

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

/// The screen shows up to this many people.
pub const LIST_LIMIT: i64 = 25;

/// The five results a person can pick after a call. The order is the order the screen shows.
pub const OUTCOMES: [&str; 5] = [
    "reached",
    "voicemail",
    "no_answer",
    "not_interested",
    "callback",
];

/// Reason ranks, in the card's order.
pub const R_CALLBACK: i32 = 1;
pub const R_REPLY: i32 = 2;
pub const R_READY: i32 = 3;
pub const R_QUOTE_VIEWED: i32 = 4;
pub const R_INVOICE_OVERDUE: i32 = 5;
pub const R_HOT: i32 = 6;

/// The visible words for a result. One place, so the list, the timeline and the event agree.
pub fn outcome_label(outcome: &str) -> &'static str {
    match outcome {
        "reached" => "Reached",
        "voicemail" => "Voice mail",
        "no_answer" => "No answer",
        "not_interested" => "Not interested",
        "callback" => "Call back",
        _ => "Call result",
    }
}

/// `tel:` link for a stored phone, or `None` when the value is not a number a phone can dial.
///
/// 7–15 digits is what E.164 allows after the formatting is stripped. A number with no country code
/// and ten digits is a North American one (+1), and an eleven-digit one already carries its `1`.
pub fn dial_uri(phone: &str) -> Option<(String, String)> {
    let raw = phone.trim();
    if raw.is_empty() {
        return None;
    }
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if !(7..=15).contains(&digits.len()) {
        return None;
    }
    let mut number = digits.clone();
    if digits.len() == 10 && !raw.starts_with('+') {
        number = format!("1{digits}");
    }
    let international = raw.starts_with('+') || digits.len() >= 10;
    let uri = if international {
        format!("tel:+{number}")
    } else {
        format!("tel:{number}")
    };
    Some((uri, digits))
}

/// Today's date in the account's own time zone (the workspace calendar's, else the app default).
pub async fn account_today(db: &PgPool, tenant_id: Uuid) -> (NaiveDate, String) {
    let tz = crate::lists::welcome::workspace_tz(db, tenant_id).await;
    let parsed = tz
        .parse::<chrono_tz::Tz>()
        .unwrap_or(chrono_tz::America::New_York);
    let today = Utc::now().with_timezone(&parsed).date_naive();
    (today, tz)
}

fn day_label(d: NaiveDate) -> String {
    format!("{} {}", d.format("%b"), d.day())
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CallRow {
    pub id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub score: i32,
    pub category: Option<String>,
    pub reason_rank: i32,
    pub today: NaiveDate,
    pub last_outcome: Option<String>,
    pub last_callback_on: Option<NaiveDate>,
    pub last_called_at: Option<DateTime<Utc>>,
    pub reply_since: Option<DateTime<Utc>>,
    pub ready_until: Option<DateTime<Utc>>,
    pub ready_event: Option<String>,
    pub reason_total: i64,
    pub total: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct ActivityRow {
    contact_id: Uuid,
    kind: String,
    what: String,
    at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CallResultRow {
    pub id: Uuid,
    pub contact_id: Uuid,
    pub outcome: String,
    pub callback_on: Option<NaiveDate>,
    pub note: Option<String>,
    pub channel: String,
    pub reason_code: Option<String>,
    pub client_ref: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// The columns the two not-built-yet reasons need. Read from the catalog, never assumed: a table
/// this CRM does not have yet answers an empty list instead of a 500.
async fn table_columns(db: &PgPool, table: &str) -> Result<Vec<String>, AppError> {
    let cols: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = $1",
    )
    .bind(table)
    .fetch_all(db)
    .await?;
    Ok(cols)
}

/// Reason 4 — a quote that was VIEWED and is still not accepted. Card 4 (quotes) is not built yet;
/// when its `quotes` table carries tenant_id / contact_id / status this fills in by itself.
/// `None` = the feature is not here yet (the screen says so); `Some(ids)` = the reason is live.
async fn quote_viewed_ids(db: &PgPool, tenant_id: Uuid) -> Result<Option<Vec<Uuid>>, AppError> {
    let cols = table_columns(db, "quotes").await?;
    let has = |c: &str| cols.iter().any(|x| x == c);
    if !(has("tenant_id") && has("contact_id") && has("status")) {
        return Ok(None);
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT contact_id FROM quotes
          WHERE tenant_id = $1 AND contact_id IS NOT NULL AND lower(status) = 'viewed'",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await?;
    Ok(Some(ids))
}

/// Reason 5 — an invoice past its due date. Card 6 (invoices) is not built yet; same rule: it fills
/// in when an `invoices` table with tenant_id / contact_id / status / due_date exists.
async fn invoice_overdue_ids(db: &PgPool, tenant_id: Uuid) -> Result<Option<Vec<Uuid>>, AppError> {
    let cols = table_columns(db, "invoices").await?;
    let has = |c: &str| cols.iter().any(|x| x == c);
    if !(has("tenant_id") && has("contact_id") && has("status") && has("due_date")) {
        return Ok(None);
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT contact_id FROM invoices
          WHERE tenant_id = $1 AND contact_id IS NOT NULL
            AND (lower(status) = 'overdue'
                 OR (due_date IS NOT NULL AND due_date < CURRENT_DATE
                     AND lower(status) NOT IN ('paid', 'void', 'refunded', 'draft', 'overdue')))",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await?;
    Ok(Some(ids))
}

/// The whole list for today, in the account's time zone, ready to render.
pub async fn build(db: &PgPool, tenant_id: Uuid) -> Result<Value, AppError> {
    let (today, tz) = account_today(db, tenant_id).await;

    let quotes = quote_viewed_ids(db, tenant_id).await?;
    let invoices = invoice_overdue_ids(db, tenant_id).await?;
    let quote_ids: Vec<Uuid> = quotes.clone().unwrap_or_default();
    let invoice_ids: Vec<Uuid> = invoices.clone().unwrap_or_default();

    let rows: Vec<CallRow> = sqlx::query_as(
        r#"
        WITH acct AS (SELECT $2::date AS today),
        last_call AS (
            SELECT DISTINCT ON (contact_id) contact_id, outcome, callback_on, created_at
              FROM call_results
             WHERE tenant_id = $1
             ORDER BY contact_id, created_at DESC, id DESC
        ),
        open_reply AS (
            SELECT contact_id, min(created_at) AS since
              FROM tasks
             WHERE tenant_id = $1
               AND status = 'open'
               AND contact_id IS NOT NULL
               AND source_key LIKE 'reply-needed:%'
             GROUP BY contact_id
        ),
        optout AS (
            SELECT DISTINCT lower(address) AS addr
              FROM email_suppressions
             WHERE tenant_id = $1
               AND reason IN ('unsubscribed', 'complaint', 'manual')
        ),
        cand AS (
            SELECT c.id,
                   c.first_name,
                   c.last_name,
                   c.phone,
                   c.email,
                   COALESCE(s.total_score, c.score, 0) AS score,
                   COALESCE(s.category, c.score_category) AS category,
                   s.ready_until,
                   s.last_event_type AS ready_event,
                   lc.outcome AS last_outcome,
                   lc.callback_on AS last_callback_on,
                   lc.created_at AS last_called_at,
                   orp.since AS reply_since
              FROM contacts c
              LEFT JOIN scores s ON s.contact_id = c.id AND s.tenant_id = c.tenant_id
              LEFT JOIN last_call lc ON lc.contact_id = c.id
              LEFT JOIN open_reply orp ON orp.contact_id = c.id
             WHERE c.tenant_id = $1
               AND COALESCE(c.is_active, true) = true
        ),
        ranked AS (
            SELECT cand.*,
                   (SELECT today FROM acct) AS today,
                   CASE
                     WHEN cand.last_outcome = 'callback'
                          AND cand.last_callback_on <= (SELECT today FROM acct) THEN 1
                     WHEN cand.reply_since IS NOT NULL THEN 2
                     WHEN cand.ready_until IS NOT NULL AND cand.ready_until > now() THEN 3
                     WHEN cand.id = ANY($3::uuid[]) THEN 4
                     WHEN cand.id = ANY($4::uuid[]) THEN 5
                     WHEN upper(COALESCE(cand.category, '')) = 'HOT' OR cand.score >= 70 THEN 6
                     ELSE NULL
                   END AS reason_rank
              FROM cand
             WHERE cand.phone IS NOT NULL
               AND length(regexp_replace(cand.phone, '[^0-9]', '', 'g')) BETWEEN 7 AND 15
               AND COALESCE(cand.last_outcome, '') <> 'not_interested'
               AND NOT EXISTS (
                   SELECT 1 FROM optout o
                    WHERE o.addr <> '' AND o.addr = lower(COALESCE(cand.email, ''))
               )
               AND NOT (cand.last_called_at IS NOT NULL
                        AND cand.last_called_at > now() - interval '24 hours'
                        AND NOT (COALESCE(cand.last_outcome, '') = 'callback'
                                 AND cand.last_callback_on <= (SELECT today FROM acct)))
               AND NOT (COALESCE(cand.last_outcome, '') = 'callback'
                        AND cand.last_callback_on > (SELECT today FROM acct))
        ),
        listed AS (
            SELECT ranked.*,
                   CASE ranked.reason_rank
                     WHEN 1 THEN EXTRACT(EPOCH FROM ranked.last_callback_on::timestamptz)
                     WHEN 2 THEN EXTRACT(EPOCH FROM ranked.reply_since)
                     WHEN 3 THEN EXTRACT(EPOCH FROM ranked.ready_until)
                     ELSE 0
                   END AS sort_key
              FROM ranked
             WHERE ranked.reason_rank IS NOT NULL
        )
        SELECT id, first_name, last_name, phone, email, score, category, reason_rank, today,
               last_outcome, last_callback_on, last_called_at, reply_since, ready_until,
               ready_event,
               (count(*) OVER (PARTITION BY reason_rank))::bigint AS reason_total,
               (count(*) OVER ())::bigint AS total
          FROM listed
         ORDER BY reason_rank, sort_key ASC, score DESC, id
         LIMIT $5
        "#,
    )
    .bind(tenant_id)
    .bind(today)
    .bind(&quote_ids)
    .bind(&invoice_ids)
    .bind(LIST_LIMIT)
    .fetch_all(db)
    .await?;

    // Last activity for the people actually shown: the newest of what we emailed/texted them, a
    // call, a tracked link they clicked, or the day they were added. One query for the page.
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let activity: Vec<ActivityRow> = if ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            r#"
            SELECT DISTINCT ON (contact_id) contact_id, kind, what, at
              FROM (
                SELECT contact_id,
                       'emailed' AS kind,
                       CASE WHEN channel = 'sms' THEN 'Texted' ELSE 'Emailed' END AS what,
                       created_at AS at
                  FROM outbound_messages
                 WHERE tenant_id = $1 AND contact_id = ANY($2)
                UNION ALL
                SELECT contact_id,
                       'called' AS kind,
                       CASE outcome
                         WHEN 'reached' THEN 'Called — Reached'
                         WHEN 'voicemail' THEN 'Called — Voice mail'
                         WHEN 'no_answer' THEN 'Called — No answer'
                         WHEN 'not_interested' THEN 'Called — Not interested'
                         ELSE 'Called — Call back' END AS what,
                       created_at AS at
                  FROM call_results
                 WHERE tenant_id = $1 AND contact_id = ANY($2)
                UNION ALL
                SELECT contact_id, 'clicked', 'Clicked a tracked link', clicked_at
                  FROM link_clicks
                 WHERE tenant_id = $1 AND contact_id = ANY($2) AND is_bot = false
                UNION ALL
                SELECT id, 'added', 'Added to contacts', created_at
                  FROM contacts
                 WHERE tenant_id = $1 AND id = ANY($2)
              ) t
             ORDER BY contact_id, at DESC
            "#,
        )
        .bind(tenant_id)
        .bind(&ids)
        .fetch_all(db)
        .await?
    };
    let activity_of = |id: Uuid| activity.iter().find(|a| a.contact_id == id);

    // How the Call button works for THIS account: MissedCall Respondr when it is connected,
    // otherwise the phone's own dialer. CoreSwift never places a call itself — it only builds the
    // link the person taps.
    let gateway = crate::automation::engine::sms_gateway_ready(db, tenant_id).await;
    let respondr_connected = gateway
        .get("connected")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let respondr_base = gateway
        .get("base_url")
        .and_then(|v| v.as_str())
        .map(|s| s.trim_end_matches('/').to_string());

    let mut entries: Vec<Value> = Vec::with_capacity(rows.len());
    let mut reasons = json!({});
    for r in &rows {
        let name = format!("{} {}", r.first_name.trim(), r.last_name.trim())
            .trim()
            .to_string();
        let reason = reason_of(r);
        let (tel, digits) = r
            .phone
            .as_deref()
            .and_then(dial_uri)
            .unwrap_or_else(|| (String::new(), String::new()));
        let (mode, href, call_label) = match (&respondr_connected, &respondr_base) {
            (true, Some(base)) => (
                "respondr",
                format!("{base}/leads?phone={digits}"),
                "Call with MissedCall Respondr",
            ),
            _ => ("dialer", tel.clone(), "Call"),
        };
        let last = match activity_of(r.id) {
            Some(a) => json!({ "at": a.at, "kind": a.kind, "what": a.what }),
            None => Value::Null,
        };
        entries.push(json!({
            "contact_id": r.id,
            "name": name,
            "phone": r.phone,
            "email": r.email,
            "score": r.score,
            "band": band_of(r),
            "reason": reason,
            "last_activity": last,
            "callback_on": r.last_callback_on,
            "ready_until": r.ready_until,
            "call": { "mode": mode, "href": href, "label": call_label },
        }));
        // The count per reason is the TRUE count over everyone eligible (the window function is
        // computed before LIMIT), not how many of that reason happen to be inside the 25 shown.
        let key = r.reason_rank.to_string();
        if let Some(obj) = reasons.as_object_mut() {
            obj.insert(key, json!(r.reason_total));
        }
    }

    let total = rows.first().map(|r| r.total).unwrap_or(0);
    let mut notes: Vec<String> = Vec::new();
    if quotes.is_none() {
        notes.push(
            "Quotes are not part of this CRM yet, so 'Quote viewed but not accepted' cannot rank anyone today."
                .to_string(),
        );
    }
    if invoices.is_none() {
        notes.push(
            "Invoices are not part of this CRM yet, so 'Invoice overdue' cannot rank anyone today."
                .to_string(),
        );
    }

    Ok(json!({
        "today": today,
        "weekday": today.format("%A").to_string(),
        "timezone": tz,
        "limit": LIST_LIMIT,
        "total": total,
        "shown": entries.len(),
        "reason_counts": reasons,
        "call": {
            "mode": if respondr_connected { "respondr" } else { "dialer" },
            "respondr_connected": respondr_connected,
            "line": if respondr_connected {
                "Call opens MissedCall Respondr (this account has it connected). CoreSwift never places a call itself."
            } else {
                "Call opens your phone's dialer. CoreSwift never places a call itself."
            },
        },
        "notes": notes,
        "entries": entries,
    }))
}

fn band_of(r: &CallRow) -> String {
    match r.category.as_deref().unwrap_or("") {
        "hot" => "Hot".to_string(),
        "warm" => "Warm".to_string(),
        "cool" => "Cool".to_string(),
        "cold" => "Cold".to_string(),
        _ => {
            if r.score >= 70 {
                "Hot".to_string()
            } else if r.score >= 40 {
                "Warm".to_string()
            } else if r.score >= 15 {
                "Cool".to_string()
            } else {
                "Cold".to_string()
            }
        }
    }
}

/// The one reason a person is on the list for — the FIRST that fits them, with the words a person
/// reads on the screen and a sentence saying why.
fn reason_of(r: &CallRow) -> Value {
    match r.reason_rank {
        R_CALLBACK => {
            let due = r.last_callback_on.unwrap_or(r.today);
            if due == r.today {
                json!({
                    "rank": 1, "code": "callback_due", "label": "Callback due today",
                    "detail": "You asked to call them back today."
                })
            } else {
                json!({
                    "rank": 1, "code": "callback_due", "label": "Callback overdue",
                    "detail": format!("You asked to call them back on {} — that date has passed.", day_label(due))
                })
            }
        }
        R_REPLY => {
            let when = r
                .reply_since
                .map(|t| day_label(t.date_naive()))
                .unwrap_or_else(|| "recently".to_string());
            json!({
                "rank": 2, "code": "reply_waiting", "label": "Reply waiting for an answer",
                "detail": format!("They replied on {} and nobody has answered them yet.", when)
            })
        }
        R_READY => {
            let what = match r.ready_event.as_deref().unwrap_or("") {
                "booking_completed" => "They booked an appointment",
                "quote_requested" => "They asked for a quote",
                "call_logged" => "They called in",
                _ => "Something they did",
            };
            json!({
                "rank": 3, "code": "ready_now", "label": "Ready now",
                "detail": format!("{what} in the last 72 hours — they are ready to talk.")
            })
        }
        R_QUOTE_VIEWED => json!({
            "rank": 4, "code": "quote_viewed", "label": "Quote viewed but not accepted",
            "detail": "Their quote was opened and is still not accepted."
        }),
        R_INVOICE_OVERDUE => json!({
            "rank": 5, "code": "invoice_overdue", "label": "Invoice overdue",
            "detail": "An invoice for them is past its due date."
        }),
        _ => json!({
            "rank": 6, "code": "hot_lead", "label": "Hot lead",
            "detail": format!("Score {} ({}).", r.score, band_of(r))
        }),
    }
}

#[derive(Debug, Deserialize)]
pub struct RecordBody {
    pub contact_id: Uuid,
    pub outcome: String,
    #[serde(default)]
    pub callback_on: Option<NaiveDate>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub client_ref: Option<String>,
    #[serde(default)]
    pub reason_code: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
}

fn row_json(r: &CallResultRow, duplicate: bool) -> Value {
    json!({
        "id": r.id,
        "contact_id": r.contact_id,
        "outcome": r.outcome,
        "outcome_label": outcome_label(&r.outcome),
        "callback_on": r.callback_on,
        "note": r.note,
        "channel": r.channel,
        "reason_code": r.reason_code,
        "created_at": r.created_at,
        "duplicate": duplicate,
    })
}

/// Save ONE result after a call. A repeated `client_ref` is the same result: the stored row comes
/// back, and nothing is written a second time (no second timeline entry, no second stop).
pub async fn record(
    db: &PgPool,
    tenant_id: Uuid,
    user_id: Option<Uuid>,
    body: RecordBody,
) -> Result<Value, AppError> {
    let outcome = body.outcome.trim().to_ascii_lowercase();
    if !OUTCOMES.contains(&outcome.as_str()) {
        return Err(AppError::Validation(
            "outcome must be one of: reached, voicemail, no_answer, not_interested, callback"
                .into(),
        ));
    }
    let callback_on = if outcome == "callback" {
        match body.callback_on {
            Some(d) => Some(d),
            None => {
                return Err(AppError::Validation(
                    "Pick the date to call them back".into(),
                ))
            }
        }
    } else {
        None
    };
    let channel = match body.channel.as_deref().unwrap_or("dialer").trim() {
        "respondr" => "respondr",
        _ => "dialer",
    };
    let note: Option<String> = body
        .note
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(2000).collect::<String>())
        .map(|s| crate::security::free_text::strip_nul(&s));
    let client_ref: Option<String> = match body.client_ref.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => Some(crate::security::free_text::single_line(
            raw,
            "client_ref",
            120,
        )?),
        _ => None,
    };
    let reason_code: Option<String> = body.reason_code.as_deref().map(|s| {
        s.trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(40)
            .collect::<String>()
    });

    // The contact must be THIS account's. Another workspace's id answers 404, never a row.
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(body.contact_id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?;
    if exists.is_none() {
        return Err(AppError::NotFound("Contact not found".into()));
    }

    let inserted = sqlx::query_as::<_, CallResultRow>(
        "INSERT INTO call_results (id, tenant_id, contact_id, user_id, outcome, callback_on, note, \
                channel, reason_code, client_ref) \
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7, $8, $9) \
         ON CONFLICT (tenant_id, client_ref) WHERE client_ref IS NOT NULL DO NOTHING \
         RETURNING id, contact_id, outcome, callback_on, note, channel, reason_code, client_ref, created_at",
    )
    .bind(tenant_id)
    .bind(body.contact_id)
    .bind(user_id)
    .bind(&outcome)
    .bind(callback_on)
    .bind(&note)
    .bind(channel)
    .bind(&reason_code)
    .bind(&client_ref)
    .fetch_optional(db)
    .await?;

    let row = match inserted {
        Some(r) => r,
        None => {
            // Only a repeated client_ref can land here: the same press, already saved.
            let existing: Option<CallResultRow> =
                match client_ref.as_deref() {
                    Some(cr) => sqlx::query_as::<_, CallResultRow>(
                        "SELECT id, contact_id, outcome, callback_on, note, channel, reason_code, \
                                client_ref, created_at \
                           FROM call_results WHERE tenant_id = $1 AND client_ref = $2",
                    )
                    .bind(tenant_id)
                    .bind(cr)
                    .fetch_optional(db)
                    .await?,
                    None => None,
                };
            return match existing {
                Some(r) => Ok(json!({
                    "result": row_json(&r, true),
                    "sales_followup_stopped": false,
                    "reply_task_closed": false,
                })),
                None => Err(AppError::Internal(
                    "the call result could not be saved".into(),
                )),
            };
        }
    };

    // The contact's own timeline: one event row, the same shape the other contact events use.
    let title = match (outcome.as_str(), callback_on) {
        ("callback", Some(d)) => format!("Called — Call back on {}", day_label(d)),
        (o, _) => format!("Called — {}", outcome_label(o)),
    };
    let mut description = note.clone().unwrap_or_default();
    if outcome == "callback" {
        if let Some(d) = callback_on {
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(&format!("Call back on {}.", day_label(d)));
        }
    }
    let description = if description.is_empty() {
        None
    } else {
        Some(description)
    };
    let payload = json!({
        "call_result_id": row.id,
        "outcome": outcome,
        "callback_on": callback_on,
        "note": note,
        "channel": channel,
        "reason_code": reason_code,
        "recorded_by": user_id,
    });
    let _ = sqlx::query(
        "INSERT INTO events (id, tenant_id, title, description, event_type, source, entity_type, \
                entity_id, contact_id, payload, created_at) \
         VALUES (gen_random_uuid(), $1, $2, $3, 'call_result', 'call_list', 'contact', $4, $4, $5, NOW())",
    )
    .bind(tenant_id)
    .bind(&title)
    .bind(&description)
    .bind(row.contact_id)
    .bind(&payload)
    .execute(db)
    .await;

    // "Not interested" stops the Sales follow-up (the SAME stop Card 1's reply rule uses) and the
    // latest-result rule keeps them off every future list.
    let mut sales_stopped = 0usize;
    if outcome == "not_interested" {
        sales_stopped = crate::automation::stop_rules::stop_sales_for_contact(
            db,
            tenant_id,
            row.contact_id,
            "they are not interested",
            "call_list",
        )
        .await;
    }

    // Reaching somebody ANSWERS their waiting reply — the open "Reply needed" task is closed, so
    // reason 2 stops ranking them the moment the call lands.
    let mut reply_closed = 0u64;
    if outcome == "reached" {
        let done = sqlx::query(
            "UPDATE tasks SET status = 'done', completed_at = COALESCE(completed_at, NOW()), \
                    updated_at = NOW() \
              WHERE tenant_id = $1 AND contact_id = $2 AND status = 'open' \
                AND source_key LIKE 'reply-needed:%'",
        )
        .bind(tenant_id)
        .bind(row.contact_id)
        .execute(db)
        .await?;
        reply_closed = done.rows_affected();
    }

    Ok(json!({
        "result": row_json(&row, false),
        "sales_followup_stopped": sales_stopped > 0,
        "reply_task_closed": reply_closed > 0,
    }))
}

/// One contact's call history — the same rows the contact timeline renders.
pub async fn history(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> Result<Value, AppError> {
    let who: Option<(String, String)> = sqlx::query_as(
        "SELECT first_name, last_name FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let Some((first, last)) = who else {
        return Err(AppError::NotFound("Contact not found".into()));
    };
    let rows: Vec<CallResultRow> = sqlx::query_as(
        "SELECT id, contact_id, outcome, callback_on, note, channel, reason_code, client_ref, created_at \
           FROM call_results WHERE tenant_id = $1 AND contact_id = $2 \
          ORDER BY created_at DESC LIMIT 100",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(db)
    .await?;
    let results: Vec<Value> = rows.iter().map(|r| row_json(r, false)).collect();
    let not_interested = rows
        .first()
        .map(|r| r.outcome == "not_interested")
        .unwrap_or(false);
    Ok(json!({
        "contact_id": contact_id,
        "name": format!("{} {}", first.trim(), last.trim()).trim().to_string(),
        "not_interested": not_interested,
        "count": results.len(),
        "results": results,
    }))
}
