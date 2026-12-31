//! Win-back builder and report (kanban t_8b82d1c2, Card 9).
//!
//! A four-step setup — WHO (past customers or old leads), HOW LONG QUIET (30/60/90 days or a
//! custom number), OFFER (none or an IncentiveSwift campaign), MESSAGES (choose a win-back template
//! then edit it) — that creates a NORMAL automation in DRAFT (an `automation_rules` row with
//! `automation_type = 'win-back'`, `trigger_type = 'contact.inactive'`, `trigger_config.winback =
//! true` and `is_active = false`). Nothing sends until the operator turns it on.
//!
//! ## The matching definition (preview and scan share ONE statement)
//! * **Quiet** = no reply, link click, booking, call or purchase in the chosen period. An email
//!   OPEN is never a touch. A contact with no signal at all is quiet from its creation date.
//! * **Left out** = anyone who asked not to be contacted (an email suppression or a revoked
//!   consent), has no email address, has an OPEN DEAL, an OPEN TICKET, or an UPCOMING BOOKING.
//! * **Who**: `past_customers` = bought before (a paid purchase or a won deal); `old_leads` =
//!   never bought.
//! * **180-day re-entry**: a person enters the SAME win-back at most once every 180 days — the
//!   ledger is `win_back_entries`, checked under a per-(rule, contact) advisory lock.
//!
//! ## The report
//! People entered (one per `win_back_entries` row), replied, booked, bought and revenue, all
//! measured from the entry's own `entered_at`. Revenue is the SAME money the revenue report
//! (Card 3, `analytics::sales`) counts: a won deal (money actually paid on its invoices or its own
//! purchase rows, else its value) and a paid invoice not on a won deal. A paid purchase with no
//! deal or invoice is counted as bought and carries no revenue here, exactly as the revenue report
//! lists it separately under `paid_without_a_deal`.
//!
//! Follow the stop rules and the message cap: the builder only creates a normal rule, and
//! `automation::engine::fire_rule` queues its preset steps — the same stop rules, message cap,
//! sending hours and consent gate every other automation obeys at send time.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::auth::Claims;
use crate::automation::models::{rule_columns, AutomationRule};
use crate::errors::AppError;
use crate::AppState;

/// A person may enter the same win-back once every 180 days.
pub const REENTRY_DAYS: i64 = 180;
/// One scan pass is capped so a large workspace cannot stampede the queue.
const SCAN_LIMIT: i64 = 200;
/// How many matching people the preview returns as examples (the count is exact).
const PREVIEW_SAMPLE: i64 = 25;
/// Most messages one win-back may carry.
const MAX_STEPS: usize = 10;

pub const AUDIENCE_PAST_CUSTOMERS: &str = "past_customers";
pub const AUDIENCE_OLD_LEADS: &str = "old_leads";

fn audience_label(audience: &str) -> Option<&'static str> {
    match audience {
        AUDIENCE_PAST_CUSTOMERS => Some("Past customers"),
        AUDIENCE_OLD_LEADS => Some("Old leads"),
        _ => None,
    }
}

fn require_audience(raw: Option<&str>) -> Result<String, AppError> {
    let a = raw.unwrap_or("").trim().to_ascii_lowercase();
    if audience_label(&a).is_none() {
        return Err(AppError::Validation(
            "Choose who this win-back is for: past customers or old leads.".into(),
        ));
    }
    Ok(a)
}

fn parse_days(raw: Option<i64>) -> Result<i64, AppError> {
    let Some(d) = raw else {
        return Err(AppError::Validation(
            "Choose how long a person must be quiet: 30, 60, 90 days or your own number of days."
                .into(),
        ));
    };
    if !(1..=3650).contains(&d) {
        return Err(AppError::Validation(
            "Choose a quiet period between 1 and 3650 days.".into(),
        ));
    }
    Ok(d)
}

fn parse_days_str(raw: Option<&str>) -> Result<i64, AppError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(AppError::Validation(
            "Choose how long a person must be quiet: 30, 60, 90 days or your own number of days."
                .into(),
        ));
    };
    let d: i64 = s.parse().map_err(|_| {
        AppError::Validation("The quiet period must be a whole number of days.".into())
    })?;
    parse_days(Some(d))
}

fn parse_days_value(raw: Option<&Value>) -> Result<i64, AppError> {
    match raw {
        None | Some(Value::Null) => parse_days(None),
        Some(Value::Number(n)) => parse_days(n.as_i64()),
        Some(Value::String(s)) => parse_days_str(Some(s)),
        _ => Err(AppError::Validation(
            "The quiet period must be a whole number of days.".into(),
        )),
    }
}

fn money(cents: i64, currency: &str) -> String {
    format!("{:.2} {}", cents as f64 / 100.0, currency)
}

// ── the ONE matching statement (preview + scan) ─────────────────────────────────────────────

/// Every signal that counts as activity: a reply, a link click, a booking, a call or a purchase.
/// An email OPEN is deliberately absent (it is `email_events` / `outbound_messages.opened_at`).
/// Also read by the milestone scans (src/milestones/scan.rs), so "active" means one thing everywhere.
macro_rules! winback_signal {
    () => {
        r#"GREATEST(
            (SELECT max(pm.received_at) FROM private_email_messages pm
              WHERE pm.tenant_id = c.tenant_id AND pm.direction = 'inbound'
                AND lower(pm.from_address) = lower(btrim(c.email))),
            (SELECT max(e.created_at) FROM events e
              WHERE e.tenant_id = c.tenant_id AND e.entity_type = 'contact'
                AND e.entity_id = c.id
                AND lower(e.event_type) IN ('email.reply','emailed.reply','reply','inbound.email','email_received')),
            (SELECT max(lc.clicked_at) FROM link_clicks lc
              WHERE lc.tenant_id = c.tenant_id AND lc.contact_id = c.id AND lc.is_bot = false),
            (SELECT max(bo.created_at) FROM booking_orders bo
              WHERE bo.tenant_id = c.tenant_id AND bo.contact_id = c.id),
            (SELECT max(cr.created_at) FROM call_results cr
              WHERE cr.tenant_id = c.tenant_id AND cr.contact_id = c.id),
            (SELECT max(COALESCE(p.paid_at, p.created_at)) FROM purchases p
              WHERE p.tenant_id = c.tenant_id AND p.contact_id = c.id AND lower(p.status) = 'paid')
        )"#
    };
}
pub(crate) use winback_signal;

/// The shared eligibility WHERE clause. Bind order: $1 tenant, $2 audience, $3 days,
/// $4 reentry days, $5 rule id (nullable — NULL means "preview before saving").
macro_rules! winback_where {
    () => {
        concat!(
            r#"c.tenant_id = $1
AND COALESCE(c.is_active, true)
AND NULLIF(btrim(COALESCE(c.email, '')), '') IS NOT NULL
AND NOT EXISTS (SELECT 1 FROM email_suppressions es
                 WHERE es.tenant_id = c.tenant_id
                   AND lower(es.address) = lower(btrim(c.email))
                   AND es.mail_class IN ('all', 'bulk', 'notification'))
AND NOT EXISTS (SELECT 1 FROM email_consent ec
                 WHERE ec.tenant_id = c.tenant_id
                   AND lower(ec.address) = lower(btrim(c.email))
                   AND ec.state = 'revoked')
AND NOT EXISTS (SELECT 1 FROM opportunities o
                 WHERE o.tenant_id = c.tenant_id AND o.contact_id = c.id
                   AND NOT o.is_won AND NOT o.is_lost)
AND NOT EXISTS (SELECT 1 FROM tickets t
                 WHERE t.tenant_id = c.tenant_id AND t.contact_id = c.id
                   AND t.status IN ('new', 'open', 'pending', 'on_hold'))
AND NOT EXISTS (SELECT 1 FROM booking_bookings bb
                 JOIN booking_orders bo ON bo.id = bb.order_id AND bo.tenant_id = bb.tenant_id
                 WHERE bb.tenant_id = c.tenant_id AND bo.contact_id = c.id
                   AND bb.starts_at > now() AND bb.status IN ('confirmed', 'pending'))
AND (($2::text = 'past_customers' AND (
        EXISTS (SELECT 1 FROM purchases p
                 WHERE p.tenant_id = c.tenant_id AND p.contact_id = c.id AND lower(p.status) = 'paid')
        OR EXISTS (SELECT 1 FROM opportunities w
                    WHERE w.tenant_id = c.tenant_id AND w.contact_id = c.id AND w.is_won)))
  OR ($2::text = 'old_leads' AND NOT (
        EXISTS (SELECT 1 FROM purchases p
                 WHERE p.tenant_id = c.tenant_id AND p.contact_id = c.id AND lower(p.status) = 'paid')
        OR EXISTS (SELECT 1 FROM opportunities w
                    WHERE w.tenant_id = c.tenant_id AND w.contact_id = c.id AND w.is_won))))
AND COALESCE("#,
            winback_signal!(),
            r#", c.created_at) < now() - make_interval(days => $3::int)
AND ($5::uuid IS NULL OR NOT EXISTS (
        SELECT 1 FROM win_back_entries wb
         WHERE wb.tenant_id = c.tenant_id AND wb.rule_id = $5::uuid AND wb.contact_id = c.id
           AND wb.entered_at > now() - make_interval(days => $4::int)))"#
        )
    };
}

macro_rules! winback_count_sql {
    () => {
        concat!(
            "SELECT count(*)::bigint FROM contacts c WHERE ",
            winback_where!()
        )
    };
}

macro_rules! winback_list_sql {
    () => {
        concat!(
            "SELECT c.id, NULLIF(btrim(concat_ws(' ', c.first_name, c.last_name)), '') AS name, \
             c.email, c.created_at, ",
            winback_signal!(),
            " AS last_signal FROM contacts c WHERE ",
            winback_where!(),
            " ORDER BY c.id LIMIT $6"
        )
    };
}

#[derive(Debug, sqlx::FromRow)]
struct Candidate {
    id: Uuid,
    name: Option<String>,
    email: Option<String>,
    created_at: DateTime<Utc>,
    last_signal: Option<DateTime<Utc>>,
}

async fn candidate_count(
    db: &PgPool,
    tenant: Uuid,
    audience: &str,
    days: i64,
    rule_id: Option<Uuid>,
) -> Result<i64, AppError> {
    let n: i64 = sqlx::query_scalar(winback_count_sql!())
        .bind(tenant)
        .bind(audience)
        .bind(days as i32)
        .bind(REENTRY_DAYS as i32)
        .bind(rule_id)
        .fetch_one(db)
        .await?;
    Ok(n)
}

async fn candidates(
    db: &PgPool,
    tenant: Uuid,
    audience: &str,
    days: i64,
    rule_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<Candidate>, AppError> {
    let rows = sqlx::query_as::<_, Candidate>(winback_list_sql!())
        .bind(tenant)
        .bind(audience)
        .bind(days as i32)
        .bind(REENTRY_DAYS as i32)
        .bind(rule_id)
        .bind(limit)
        .fetch_all(db)
        .await?;
    Ok(rows)
}

// ── options (step 3 offers + step 4 templates) ──────────────────────────────────────────────

pub async fn options(db: &PgPool, tenant: Uuid) -> Result<Value, AppError> {
    let rows: Vec<(Uuid, String, String, String, Value)> = sqlx::query_as(
        "SELECT id, code, name, description, steps FROM campaign_templates \
          WHERE tenant_id = $1 \
            AND (lower(name) LIKE '%win-back%' OR lower(name) LIKE '%win back%' \
                 OR lower(name) LIKE '%winback%' \
                 OR COALESCE(trigger_event, '') LIKE 'customer.inactive%') \
          ORDER BY code",
    )
    .bind(tenant)
    .fetch_all(db)
    .await?;
    let templates: Vec<Value> = rows
        .into_iter()
        .map(|(id, code, name, description, steps)| {
            let st: Vec<Value> = template_steps(&steps);
            json!({
                "id": id, "code": code, "name": name, "description": description, "steps": st
            })
        })
        .collect();

    let connected = crate::incentiveswift::client::connection(db, tenant)
        .await?
        .is_some();
    let mut campaigns: Vec<Value> = Vec::new();
    let mut stale = false;
    let mut live_error: Option<String> = None;
    if connected {
        let listed = crate::incentiveswift::client::live_or_saved(db, tenant).await?;
        let now = Utc::now();
        campaigns = listed
            .campaigns
            .iter()
            .filter(|c| crate::incentiveswift::client::is_live(c, now))
            .map(|c| {
                json!({
                    "id": c.id, "name": c.name, "url": c.url, "ends_at": c.ends_at
                })
            })
            .collect();
        stale = listed.stale;
        live_error = listed.live_error;
    }
    Ok(json!({
        "templates": templates,
        "offers": {
            "connected": connected,
            "campaigns": campaigns,
            "stale": stale,
            "live_error": live_error,
            "note": if connected { Value::Null } else {
                json!("Connect your IncentiveSwift account under Integration Center to offer a campaign. You can also save with no offer.")
            }
        }
    }))
}

/// A template's steps, normalised to the four fields the builder edits. A win-back from this
/// builder is an EMAIL automation (the preset's action is send_email), so an SMS step a mixed
/// pack template carries is skipped — choosing any win-back template therefore yields editable
/// email messages with a real subject.
fn template_steps(steps: &Value) -> Vec<Value> {
    steps
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|s| {
                    !s.get("channel")
                        .and_then(|v| v.as_str())
                        .unwrap_or("email")
                        .eq_ignore_ascii_case("sms")
                })
                .map(|s| {
                    json!({
                        "subject": s.get("subject").and_then(|v| v.as_str()).unwrap_or(""),
                        "body": s.get("body").and_then(|v| v.as_str()).unwrap_or(""),
                        "delay_days": s.get("delay_days").and_then(|v| v.as_i64()).unwrap_or(0),
                        "channel": "email",
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

// ── preview ─────────────────────────────────────────────────────────────────────────────────

pub async fn preview(
    db: &PgPool,
    tenant: Uuid,
    audience_raw: Option<&str>,
    days_raw: Option<&str>,
    rule_id: Option<Uuid>,
) -> Result<Value, AppError> {
    let audience = require_audience(audience_raw)?;
    let days = parse_days_str(days_raw)?;
    let count = candidate_count(db, tenant, &audience, days, rule_id).await?;
    let rows = candidates(db, tenant, &audience, days, rule_id, PREVIEW_SAMPLE).await?;
    let now = Utc::now();
    let people: Vec<Value> = rows
        .iter()
        .map(|c| {
            let anchor = c.last_signal.unwrap_or(c.created_at);
            json!({
                "contact_id": c.id,
                "name": c.name,
                "email": c.email,
                "last_activity_at": anchor.to_rfc3339(),
                "days_quiet": (now - anchor).num_days().max(0),
            })
        })
        .collect();
    Ok(json!({
        "audience": audience,
        "audience_label": audience_label(&audience).unwrap_or(""),
        "days": days,
        "count": count,
        "people": people,
        "quiet_definition": "Quiet means no reply, click, booking, call or purchase in the chosen period — email opens do not count.",
        "left_out": "Do-not-contact people, contacts with no email, and anyone with an open deal, open ticket or upcoming booking are left out.",
        "reentry": format!("A person enters the same win-back at most once every {REENTRY_DAYS} days."),
    }))
}

// ── create (a NORMAL automation in draft) ───────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct CreateWinBackRequest {
    pub audience: Option<String>,
    pub days: Option<Value>,
    pub offer_campaign_id: Option<String>,
    pub template_id: Option<Uuid>,
    pub steps: Option<Value>,
    pub name: Option<String>,
}

fn clean_steps(raw: &Value) -> Result<Vec<Value>, AppError> {
    let arr = raw.as_array().ok_or_else(|| {
        AppError::Validation(
            "The messages must be a list of messages, each with a subject and a body.".into(),
        )
    })?;
    if arr.is_empty() {
        return Err(AppError::Validation(
            "Add at least one message: choose a template or write one.".into(),
        ));
    }
    if arr.len() > MAX_STEPS {
        return Err(AppError::Validation(format!(
            "A win-back can carry at most {MAX_STEPS} messages."
        )));
    }
    let mut out = Vec::new();
    for (i, st) in arr.iter().enumerate() {
        let subject = st
            .get("subject")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::Validation(format!("Message {} needs a subject.", i + 1)))?;
        let body = st
            .get("body")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::Validation(format!("Message {} needs a body.", i + 1)))?;
        if subject.chars().count() > 300 {
            return Err(AppError::Validation(format!(
                "Message {} subject is too long (300 characters at most).",
                i + 1
            )));
        }
        if body.chars().count() > 20000 {
            return Err(AppError::Validation(format!(
                "Message {} body is too long (20,000 characters at most).",
                i + 1
            )));
        }
        let delay_days = match st.get("delay_days").and_then(|v| v.as_i64()) {
            Some(d) => d,
            None => match st.get("offset_minutes").and_then(|v| v.as_i64()) {
                Some(m) => m / 1440,
                None => 0,
            },
        };
        if !(0..=365).contains(&delay_days) {
            return Err(AppError::Validation(format!(
                "Message {} wait must be between 0 and 365 days.",
                i + 1
            )));
        }
        out.push(json!({
            "anchor": "trigger",
            "offset_minutes": delay_days * 1440,
            "subject": subject,
            "body": body,
        }));
    }
    Ok(out)
}

pub async fn create(
    s: &AppState,
    c: &Claims,
    req: CreateWinBackRequest,
) -> Result<Value, AppError> {
    let tenant = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let audience = require_audience(req.audience.as_deref())?;
    let days = parse_days_value(req.days.as_ref())?;

    // (4) messages: the edited steps if sent, else the chosen template's steps.
    let mut steps: Vec<Value> = if let Some(raw) = req.steps.as_ref().filter(|v| !v.is_null()) {
        clean_steps(raw)?
    } else if let Some(tid) = req.template_id {
        let tpl: Option<Value> = sqlx::query_scalar(
            "SELECT steps FROM campaign_templates WHERE id = $1 AND tenant_id = $2",
        )
        .bind(tid)
        .bind(tenant)
        .fetch_optional(&s.db)
        .await?;
        let tpl = tpl.ok_or_else(|| {
            AppError::NotFound("That message template is not on this account.".into())
        })?;
        let norm = template_steps(&tpl);
        if norm.is_empty() {
            return Err(AppError::Validation(
                "That message template has no email messages to copy.".into(),
            ));
        }
        clean_steps(&Value::Array(norm))?
    } else {
        return Err(AppError::Validation(
            "Choose a message template, or write at least one message.".into(),
        ));
    };

    // (3) offer: none, or one of this account's live IncentiveSwift campaigns.
    let mut offer_campaign_id: Option<Uuid> = None;
    let mut offer_campaign_name: Option<String> = None;
    let mut offer_campaign_url: Option<String> = None;
    let mut offer_link_id: Option<Uuid> = None;
    if let Some(raw) = req
        .offer_campaign_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("none"))
    {
        let cid = Uuid::parse_str(raw).map_err(|_| {
            AppError::Validation("That offer is not a valid IncentiveSwift campaign id.".into())
        })?;
        if crate::incentiveswift::client::connection(&s.db, tenant)
            .await?
            .is_none()
        {
            return Err(AppError::Validation(
                "Connect your IncentiveSwift account under Integration Center first, or choose no offer."
                    .into(),
            ));
        }
        let (campaign, _listed) = crate::incentiveswift::client::own_campaign(&s.db, tenant, cid)
            .await?
            .ok_or_else(|| {
                AppError::Validation(
                    "That IncentiveSwift campaign is not on this account's connected list.".into(),
                )
            })?;
        if !crate::incentiveswift::client::is_live(&campaign, Utc::now()) {
            return Err(AppError::Validation(format!(
                "The IncentiveSwift campaign '{}' has ended, so it cannot be offered.",
                campaign.name
            )));
        }
        let url = campaign
            .url
            .as_deref()
            .map(str::trim)
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .map(str::to_string)
            .ok_or_else(|| {
                AppError::Validation(format!(
                    "The IncentiveSwift campaign '{}' has no public link yet, so it cannot be offered.",
                    campaign.name
                ))
            })?;
        // ONE tracked link per campaign (the same writer every campaign pick uses).
        let boxed =
            crate::incentiveswift::handlers::ensure_campaign_link(s, tenant, &campaign).await?;
        offer_link_id = boxed
            .get("link_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok());
        // The offer link rides on the first message (the email gate turns any link into the
        // tracked link at send time).
        if let Some(first) = steps.first_mut() {
            let body = first
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !body.contains(url.as_str()) {
                if let Some(obj) = first.as_object_mut() {
                    obj.insert(
                        "body".to_string(),
                        json!(format!("{}\n\n{}: {}", body.trim_end(), campaign.name, url)),
                    );
                }
            }
        }
        offer_campaign_id = Some(campaign.id);
        offer_campaign_name = Some(campaign.name.clone());
        offer_campaign_url = Some(url);
    }

    let name = match req.name.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(n) => n.to_string(),
        None => format!(
            "Win-back — {} quiet {} days",
            audience_label(&audience).unwrap_or("").to_lowercase(),
            days
        ),
    };

    let first = steps[0].clone();
    let first_subject = first
        .get("subject")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let first_body = first
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let trigger_config = json!({
        "days": days,
        "winback": true,
        "audience": audience,
        "audience_label": audience_label(&audience).unwrap_or(""),
        "reentry_days": REENTRY_DAYS,
        "offer_campaign_id": offer_campaign_id,
        "offer_campaign_name": offer_campaign_name,
        "offer_campaign_url": offer_campaign_url,
        "offer_link_id": offer_link_id,
    });

    let rule_req = crate::automation::models::CreateRuleRequest {
        name,
        description: Some(
            "Built with the win-back builder — saves as a draft; nothing sends until you turn it on."
                .to_string(),
        ),
        automation_type: Some("win-back".to_string()),
        trigger_type: Some("contact.inactive".to_string()),
        trigger_config: Some(trigger_config),
        action_type: Some("send_email".to_string()),
        action_config: Some(json!({ "subject": first_subject, "body": first_body })),
        steps: Some(Value::Array(steps)),
        sending_hours: None,
        counts_toward_cap: None,
        stop_rules: None,
        priority: None,
        is_active: Some(false),
    };
    let rule = crate::automation::handlers::create_rule_inner(s, c, rule_req).await?;
    Ok(json!({
        "rule": rule,
        "message": "Win-back saved as a DRAFT automation. Nothing sends until you turn it on (under Rules, or with the Turn on button here).",
    }))
}

// ── list ────────────────────────────────────────────────────────────────────────────────────

pub async fn list_rules(db: &PgPool, tenant: Uuid) -> Result<Value, AppError> {
    let rows = sqlx::query(
        "SELECT r.id, r.name, COALESCE(r.is_active, true) AS is_active, r.automation_type, \
                r.trigger_config, r.stop_rules, r.created_at, \
                (SELECT count(*)::bigint FROM win_back_entries w \
                  WHERE w.tenant_id = r.tenant_id AND w.rule_id = r.id) AS entered_total \
           FROM automation_rules r \
          WHERE r.tenant_id = $1 AND r.trigger_type = 'contact.inactive' \
            AND COALESCE(r.trigger_config->>'winback', 'false') = 'true' \
          ORDER BY r.created_at DESC",
    )
    .bind(tenant)
    .fetch_all(db)
    .await?;
    let mut rules = Vec::new();
    for r in &rows {
        let cfg: Value = r.try_get("trigger_config").unwrap_or_else(|_| json!({}));
        rules.push(json!({
            "id": r.try_get::<Uuid, _>("id").ok(),
            "name": r.try_get::<String, _>("name").ok(),
            "is_active": r.try_get::<bool, _>("is_active").unwrap_or(false),
            "automation_type": r.try_get::<Option<String>, _>("automation_type").ok().flatten(),
            "audience": cfg.get("audience").cloned().unwrap_or(Value::Null),
            "days": cfg.get("days").cloned().unwrap_or(Value::Null),
            "offer_campaign_name": cfg.get("offer_campaign_name").cloned().unwrap_or(Value::Null),
            "entered_total": r.try_get::<i64, _>("entered_total").unwrap_or(0),
            "created_at": r.try_get::<DateTime<Utc>, _>("created_at").ok(),
        }));
    }
    Ok(json!({ "rules": rules }))
}

// ── report ──────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, sqlx::FromRow)]
struct EntryRow {
    id: Uuid,
    contact_id: Uuid,
    entered_at: DateTime<Utc>,
    name: String,
    email: Option<String>,
    replied_at: Option<DateTime<Utc>>,
    booked_at: Option<DateTime<Utc>>,
    bought_at: Option<DateTime<Utc>>,
}

#[derive(Debug, sqlx::FromRow)]
struct DealRow {
    id: Uuid,
    contact_id: Option<Uuid>,
    occurred_at: DateTime<Utc>,
    currency: String,
    value: f64,
}

struct EntryReport {
    row: EntryRow,
    revenue: BTreeMap<String, i64>,
    sales: Vec<Value>,
}

fn attribute_entry<'a>(
    entries: &'a mut [EntryReport],
    contact_id: Uuid,
    occurred_at: DateTime<Utc>,
) -> Option<&'a mut EntryReport> {
    // entries are ordered newest first: the first entry of this contact at or before the sale is
    // the cycle that owns it.
    entries
        .iter_mut()
        .find(|e| e.row.contact_id == contact_id && e.row.entered_at <= occurred_at)
}

fn add_sale(entry: &mut EntryReport, currency: &str, cents: i64, sale: Value) {
    if cents > 0 {
        *entry.revenue.entry(currency.to_string()).or_insert(0) += cents;
    }
    entry.sales.push(sale);
}

pub async fn report(s: &AppState, tenant: Uuid, rule_id: Uuid) -> Result<Value, AppError> {
    let db = &s.db;
    let rule: AutomationRule = sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(rule_id)
    .bind(tenant)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound("That win-back was not found on this account.".into()))?;
    let cfg = &rule.trigger_config;
    if cfg
        .get("winback")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        != true
    {
        return Err(AppError::Validation(
            "That automation is not a win-back, so it has no win-back report.".into(),
        ));
    }

    let rows = sqlx::query_as::<_, EntryRow>(
        r#"SELECT w.id, w.contact_id, w.entered_at,
                  COALESCE(NULLIF(btrim(concat_ws(' ', c.first_name, c.last_name)), ''), c.email, '') AS name,
                  c.email,
                  GREATEST(
                    (SELECT max(pm.received_at) FROM private_email_messages pm
                      WHERE pm.tenant_id = w.tenant_id AND c.email IS NOT NULL AND pm.direction = 'inbound'
                        AND lower(pm.from_address) = lower(c.email) AND pm.received_at >= w.entered_at),
                    (SELECT max(e.created_at) FROM events e
                      WHERE e.tenant_id = w.tenant_id AND e.entity_type = 'contact'
                        AND e.entity_id = w.contact_id
                        AND lower(e.event_type) IN ('email.reply','emailed.reply','reply','inbound.email','email_received')
                        AND e.created_at >= w.entered_at)
                  ) AS replied_at,
                  (SELECT max(bo.created_at) FROM booking_orders bo
                    WHERE bo.tenant_id = w.tenant_id AND bo.contact_id = w.contact_id
                      AND bo.created_at >= w.entered_at) AS booked_at,
                  GREATEST(
                    (SELECT max(COALESCE(p.paid_at, p.created_at)) FROM purchases p
                      WHERE p.tenant_id = w.tenant_id AND p.contact_id = w.contact_id
                        AND lower(p.status) = 'paid' AND COALESCE(p.paid_at, p.created_at) >= w.entered_at),
                    (SELECT max(COALESCE(o.updated_at, o.created_at)) FROM opportunities o
                      WHERE o.tenant_id = w.tenant_id AND o.contact_id = w.contact_id AND o.is_won
                        AND COALESCE(o.updated_at, o.created_at) >= w.entered_at)
                  ) AS bought_at
             FROM win_back_entries w
             JOIN contacts c ON c.id = w.contact_id AND c.tenant_id = w.tenant_id
            WHERE w.tenant_id = $1 AND w.rule_id = $2
            ORDER BY w.entered_at DESC, w.id"#,
    )
    .bind(tenant)
    .bind(rule_id)
    .fetch_all(db)
    .await?;

    let mut entries: Vec<EntryReport> = rows
        .into_iter()
        .map(|row| EntryReport {
            row,
            revenue: BTreeMap::new(),
            sales: Vec::new(),
        })
        .collect();

    let mut notes: Vec<String> = Vec::new();
    if !entries.is_empty() {
        let contact_ids: Vec<Uuid> = entries.iter().map(|e| e.row.contact_id).collect();
        let since = entries
            .iter()
            .map(|e| e.row.entered_at)
            .min()
            .unwrap_or_else(Utc::now);

        // ── revenue source 1: WON DEALS (Card 3's rule, mirrored) ──────────────────────────
        let deals = sqlx::query_as::<_, DealRow>(
            "SELECT o.id, o.contact_id, COALESCE(o.updated_at, o.created_at) AS occurred_at, \
                    COALESCE(NULLIF(o.currency, ''), 'USD') AS currency, \
                    COALESCE(o.value, 0)::float8 AS value \
               FROM opportunities o \
              WHERE o.tenant_id = $1 AND o.is_won AND o.contact_id IS NOT NULL \
                AND o.contact_id = ANY($2) \
                AND COALESCE(o.updated_at, o.created_at) >= $3",
        )
        .bind(tenant)
        .bind(&contact_ids)
        .bind(since)
        .fetch_all(db)
        .await?;
        for d in &deals {
            let Some(cid) = d.contact_id else { continue };
            // Invoice money on the deal wins; else the deal's own purchase row; else its value.
            let inv_rows = sqlx::query(
                "SELECT p.currency, \
                        COALESCE(SUM(CASE WHEN p.status IN ('paid', 'cancelled') THEN p.amount_cents ELSE 0 END), 0)::bigint AS cents \
                   FROM purchases p \
                   JOIN invoices i ON i.id::text = split_part(p.external_ref, ':', 1) AND i.tenant_id = p.tenant_id \
                  WHERE p.tenant_id = $1 AND p.source = 'invoice' AND i.deal_id = $2 \
                  GROUP BY p.currency",
            )
            .bind(tenant)
            .bind(d.id)
            .fetch_all(db)
            .await?;
            let mut lines: Vec<(String, i64)> = Vec::new();
            if !inv_rows.is_empty() {
                for r in inv_rows {
                    lines.push((
                        r.try_get::<String, _>("currency")?,
                        r.try_get::<i64, _>("cents")?,
                    ));
                }
            } else {
                let deal_rows = sqlx::query(
                    "SELECT p.currency, \
                            COALESCE(SUM(CASE WHEN p.status IN ('paid', 'cancelled') THEN p.amount_cents ELSE 0 END), 0)::bigint AS cents \
                       FROM purchases p \
                      WHERE p.tenant_id = $1 AND p.source = 'deal' AND p.external_ref = $2::text \
                      GROUP BY p.currency",
                )
                .bind(tenant)
                .bind(d.id)
                .fetch_all(db)
                .await?;
                if !deal_rows.is_empty() {
                    for r in deal_rows {
                        lines.push((
                            r.try_get::<String, _>("currency")?,
                            r.try_get::<i64, _>("cents")?,
                        ));
                    }
                } else {
                    let cents = ((d.value * 100.0).round() as i64).max(0);
                    lines.push((d.currency.clone(), cents));
                }
            }
            for (currency, cents) in lines {
                if let Some(entry) = attribute_entry(&mut entries, cid, d.occurred_at) {
                    let sale = json!({
                        "kind": "deal",
                        "id": d.id,
                        "label": "Won deal",
                        "occurred_at": d.occurred_at,
                        "currency": currency,
                        "revenue_cents": cents,
                        "revenue": money(cents, &currency),
                    });
                    add_sale(entry, &currency, cents, sale);
                }
            }
        }

        // ── revenue source 2: PAID INVOICES not on a won deal ───────────────────────────────
        let inv_rows = sqlx::query(
            "SELECT p.contact_id, COALESCE(p.paid_at, p.created_at) AS occurred_at, \
                    p.currency, p.amount_cents AS cents, i.invoice_number AS label \
               FROM purchases p \
               JOIN invoices i ON i.id::text = split_part(p.external_ref, ':', 1) AND i.tenant_id = p.tenant_id \
              WHERE p.tenant_id = $1 AND p.source = 'invoice' \
                AND p.status IN ('paid', 'cancelled') AND p.contact_id = ANY($2) \
                AND COALESCE(p.paid_at, p.created_at) >= $3 \
                AND NOT EXISTS (SELECT 1 FROM opportunities o \
                                 WHERE o.tenant_id = p.tenant_id AND o.id = i.deal_id AND o.is_won)",
        )
        .bind(tenant)
        .bind(&contact_ids)
        .bind(since)
        .fetch_all(db)
        .await?;
        for r in inv_rows {
            let cid: Uuid = r.try_get("contact_id")?;
            let occurred_at: DateTime<Utc> = r.try_get("occurred_at")?;
            let currency: String = r.try_get("currency")?;
            let cents: i64 = r.try_get("cents")?;
            let label: Option<String> = r.try_get("label").ok().flatten();
            if let Some(entry) = attribute_entry(&mut entries, cid, occurred_at) {
                let sale = json!({
                    "kind": "invoice",
                    "label": label.unwrap_or_else(|| "Paid invoice".to_string()),
                    "occurred_at": occurred_at,
                    "currency": currency,
                    "revenue_cents": cents,
                    "revenue": money(cents, &currency),
                });
                add_sale(entry, &currency, cents, sale);
            }
        }
    } else {
        notes.push("No one has entered this win-back yet — the report is empty.".to_string());
    }

    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    let mut replied = 0i64;
    let mut booked = 0i64;
    let mut bought = 0i64;
    let mut people: Vec<Value> = Vec::new();
    for e in &entries {
        if e.row.replied_at.is_some() {
            replied += 1;
        }
        if e.row.booked_at.is_some() {
            booked += 1;
        }
        if e.row.bought_at.is_some() {
            bought += 1;
        }
        for (cur, cents) in &e.revenue {
            *totals.entry(cur.clone()).or_insert(0) += *cents;
        }
        let rev: Vec<Value> = e
            .revenue
            .iter()
            .map(|(cur, cents)| json!({ "currency": cur, "revenue_cents": cents, "revenue": money(*cents, cur) }))
            .collect();
        people.push(json!({
            "entry_id": e.row.id,
            "contact_id": e.row.contact_id,
            "name": e.row.name,
            "email": e.row.email,
            "entered_at": e.row.entered_at,
            "replied": e.row.replied_at.is_some(),
            "replied_at": e.row.replied_at,
            "booked": e.row.booked_at.is_some(),
            "booked_at": e.row.booked_at,
            "bought": e.row.bought_at.is_some(),
            "bought_at": e.row.bought_at,
            "revenue": rev,
            "sales": e.sales,
        }));
    }
    let revenue_totals: Vec<Value> = totals
        .iter()
        .map(|(cur, cents)| json!({ "currency": cur, "revenue_cents": cents, "revenue": money(*cents, cur) }))
        .collect();

    let audience = cfg
        .get("audience")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Ok(json!({
        "rule": {
            "id": rule.id,
            "name": rule.name,
            "is_active": rule.is_active,
            "audience": audience,
            "audience_label": cfg.get("audience_label").cloned().unwrap_or(Value::Null),
            "days": cfg.get("days").cloned().unwrap_or(Value::Null),
            "offer_campaign_name": cfg.get("offer_campaign_name").cloned().unwrap_or(Value::Null),
            "offer_campaign_id": cfg.get("offer_campaign_id").cloned().unwrap_or(Value::Null),
            "reentry_days": REENTRY_DAYS,
        },
        "as_of": Utc::now(),
        "entered": entries.len(),
        "replied": replied,
        "booked": booked,
        "bought": bought,
        "revenue": revenue_totals,
        "people": people,
        "notes": notes,
        "scope": "Counts are per entry (a person can enter the same win-back again after 180 days). Replied, booked, bought and revenue are measured from the moment each person entered. Revenue counts the same money the revenue report counts: a won deal (money paid on its invoices or its own purchase rows, else its value) and a paid invoice not on a won deal; a paid purchase with no deal or invoice is counted as bought and has no revenue here.",
    }))
}

// ── the scan (worker) and the run-now arm ───────────────────────────────────────────────────

fn parse_rule_settings(rule: &AutomationRule) -> Result<(String, i64), AppError> {
    let cfg = &rule.trigger_config;
    let audience = require_audience(cfg.get("audience").and_then(|v| v.as_str()))?;
    let days = parse_days(cfg.get("days").and_then(|v| v.as_i64()))?;
    Ok((audience, days))
}

fn is_winback_rule(rule: &AutomationRule) -> bool {
    rule.trigger_type == "contact.inactive"
        && rule
            .trigger_config
            .get("winback")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
}

/// Enter ONE contact into the rule (under a per-(rule, contact) lock): inserts the ledger row and
/// queues the rule's preset steps through the ONE automation engine. Returns false when the person
/// already entered this win-back inside the last 180 days.
async fn enter_one(db: &PgPool, rule: &AutomationRule, contact_id: Uuid) -> Result<bool, AppError> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text), hashtext($2::text))")
        .bind(rule.id)
        .bind(contact_id)
        .execute(&mut *tx)
        .await?;
    let recent: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM win_back_entries \
          WHERE tenant_id = $1 AND rule_id = $2 AND contact_id = $3 \
            AND entered_at > now() - make_interval(days => $4))",
    )
    .bind(rule.tenant_id)
    .bind(rule.id)
    .bind(contact_id)
    .bind(REENTRY_DAYS as i32)
    .fetch_one(&mut *tx)
    .await?;
    if recent {
        tx.rollback().await?;
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO win_back_entries (id, tenant_id, rule_id, contact_id, entered_via) \
         VALUES ($1, $2, $3, $4, 'scan')",
    )
    .bind(Uuid::new_v4())
    .bind(rule.tenant_id)
    .bind(rule.id)
    .bind(contact_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    // Queue the preset steps through the ONE engine: stop rules, message cap, sending hours and
    // consent are all applied there exactly as on every other automation.
    if let Err(e) =
        crate::automation::engine::fire_rule(db, rule, rule.tenant_id, "contact", contact_id, true)
            .await
    {
        tracing::warn!(rule = %rule.id, contact = %contact_id, error = %e,
            "win-back entered the contact but could not queue its messages");
    }
    Ok(true)
}

async fn scan_one(db: &PgPool, rule: &AutomationRule) -> Result<usize, AppError> {
    let (audience, days) = parse_rule_settings(rule)?;
    let rows = candidates(
        db,
        rule.tenant_id,
        &audience,
        days,
        Some(rule.id),
        SCAN_LIMIT,
    )
    .await?;
    let mut entered = 0usize;
    for c in rows {
        if enter_one(db, rule, c.id).await? {
            entered += 1;
        }
    }
    Ok(entered)
}

/// The worker pass: every ACTIVE win-back automation, the same entitlement question every other
/// automation asks. A draft (`is_active = false`) is never matched — nothing sends until the
/// operator turns it on.
pub async fn run_scans(db: &PgPool) {
    let rules = match sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE trigger_type = 'contact.inactive' \
          AND is_active IS NOT FALSE \
          AND COALESCE(trigger_config->>'winback', 'false') = 'true' \
          ORDER BY tenant_id"
    ))
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "Win-back scan: could not load rules");
            return;
        }
    };
    for rule in rules {
        let automations = crate::automation::engine::automations_enabled(db, rule.tenant_id).await;
        if !crate::automation::engine::rule_allowed(automations, &rule) {
            continue;
        }
        match scan_one(db, &rule).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(rule = %rule.id, entered = n, "Win-back scan entered contacts"),
            Err(e) => tracing::warn!(rule = %rule.id, error = %e, "Win-back scan failed"),
        }
    }
}

/// "Check now": run one win-back's scan immediately (the same matching + 180-day ledger the worker
/// uses). A draft is refused — nothing enters and nothing sends until it is turned on.
pub async fn run_rule(s: &AppState, tenant: Uuid, rule_id: Uuid) -> Result<Value, AppError> {
    let rule: AutomationRule = sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(rule_id)
    .bind(tenant)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("That win-back was not found on this account.".into()))?;
    if !is_winback_rule(&rule) {
        return Err(AppError::Validation(
            "That automation is not a win-back.".into(),
        ));
    }
    if !rule.is_active {
        return Err(AppError::Validation(
            "This win-back is still a draft. Turn it on before anyone can enter.".into(),
        ));
    }
    let automations = crate::automation::engine::automations_enabled(&s.db, tenant).await;
    if !crate::automation::engine::rule_allowed(automations, &rule) {
        return Err(AppError::UpgradeRequired(
            "Your plan does not include automations, so this win-back cannot run yet.".into(),
        ));
    }
    let (audience, days) = parse_rule_settings(&rule)?;
    let matched = candidate_count(&s.db, tenant, &audience, days, Some(rule.id)).await?;
    let entered = scan_one(&s.db, &rule).await?;
    Ok(json!({
        "rule_id": rule.id,
        "matched": matched,
        "entered": entered,
        "message": if entered > 0 {
            format!("{entered} {} entered this win-back.", if entered == 1 { "person" } else { "people" })
        } else {
            "No one matched right now (or everyone who matched entered within the last 180 days).".to_string()
        },
    }))
}

// ── turn on / pause (the win-back surface's own switch; a NORMAL automation underneath) ─────

pub async fn set_active(
    s: &AppState,
    tenant: Uuid,
    rule_id: Uuid,
    active: bool,
) -> Result<Value, AppError> {
    let rule: AutomationRule = sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(rule_id)
    .bind(tenant)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("That win-back was not found on this account.".into()))?;
    if !is_winback_rule(&rule) {
        return Err(AppError::Validation(
            "That automation is not a win-back.".into(),
        ));
    }
    if active {
        let automations = crate::automation::engine::automations_enabled(&s.db, tenant).await;
        if !crate::automation::engine::rule_allowed(automations, &rule) {
            return Err(AppError::UpgradeRequired(
                "Your plan does not include automations, so this win-back cannot be turned on yet."
                    .into(),
            ));
        }
    }
    let updated: AutomationRule = sqlx::query_as::<_, AutomationRule>(concat!(
        "UPDATE automation_rules SET is_active = $3, updated_at = now() \
          WHERE id = $1 AND tenant_id = $2 RETURNING ",
        rule_columns!()
    ))
    .bind(rule_id)
    .bind(tenant)
    .bind(active)
    .fetch_one(&s.db)
    .await?;
    let cancelled = if active {
        0
    } else {
        crate::automation::handlers::cancel_pending_for_rule(&s.db, tenant, rule_id).await?
    };
    Ok(json!({
        "rule": updated,
        "cancelled_pending": cancelled,
        "message": if active {
            "Turned on. The next scan enters matching people and the first message sends within the hour."
        } else {
            "Paused. Any message still waiting is cancelled; nobody enters."
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audience_and_days_are_validated_in_words() {
        assert!(require_audience(Some("past_customers")).is_ok());
        assert!(require_audience(Some("old_leads")).is_ok());
        assert!(require_audience(Some("everyone")).is_err());
        assert!(parse_days(Some(30)).is_ok());
        assert!(parse_days(Some(0)).is_err());
        assert!(parse_days(None).is_err());
        assert!(parse_days_str(Some("45")).is_ok());
        assert!(parse_days_str(Some("abc")).is_err());
    }

    #[test]
    fn a_winback_rule_is_marked_by_its_own_trigger_config() {
        let mut rule = AutomationRule {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            name: "Win-back".into(),
            description: None,
            trigger_type: "contact.inactive".into(),
            trigger_config: json!({"winback": true, "audience": "old_leads", "days": 60}),
            action_type: "send_email".into(),
            action_config: json!({}),
            is_active: false,
            automation_type: Some("win-back".into()),
            automation_group: Some("sales".into()),
            counts_toward_cap: true,
            sending_hours: None,
            preset_snapshot: None,
            stop_rules: None,
            priority: "normal".into(),
            paused_reason: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        assert!(is_winback_rule(&rule));
        assert_eq!(
            parse_rule_settings(&rule).unwrap(),
            ("old_leads".to_string(), 60)
        );
        // a normal contact.inactive rule is NOT a win-back rule
        rule.trigger_config = json!({"days": 30, "default_cadence": true});
        assert!(!is_winback_rule(&rule));
    }

    #[test]
    fn steps_are_cleaned_and_delays_become_offset_minutes() {
        let raw = json!([
            {"subject": "We miss you", "body": "Hi there", "delay_days": 0},
            {"subject": "One more thing", "body": "Come back", "delay_days": 5}
        ]);
        let steps = clean_steps(&raw).unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[1]["offset_minutes"], json!(5 * 1440));
        assert!(clean_steps(&json!([{"subject": "", "body": "x"}])).is_err());
        assert!(clean_steps(&json!([])).is_err());
    }

    #[test]
    fn the_where_clause_reads_quiet_without_opens_and_keeps_reentry() {
        let sql = winback_where!();
        assert!(sql.contains("private_email_messages"));
        assert!(sql.contains("link_clicks"));
        assert!(sql.contains("booking_orders"));
        assert!(sql.contains("call_results"));
        assert!(sql.contains("purchases"));
        assert!(sql.contains("win_back_entries"));
        assert!(sql.contains("email_suppressions"));
        assert!(sql.contains("tickets"));
        assert!(sql.contains("booking_bookings"));
        // An email OPEN is never a touch: the quiet clock names no email_events / opened_at.
        assert!(!sql.contains("email_events"));
        assert!(!sql.contains("opened_at"));
        assert!(!sql.contains("outbound_messages"));
    }
}
