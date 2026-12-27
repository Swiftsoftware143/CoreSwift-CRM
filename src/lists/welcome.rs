//! THE WELCOME AUTOMATION EVERY LIST CARRIES (David, 2026-12-11).
//!
//! "In each list you should have an automation set up - welcome email is always going to be 60
//! seconds after the person gets on the list. Even with the affiliate list I can always go in and
//! change things."
//!
//! WHY 60 SECONDS: he tags someone at an event while they are standing there. Under a minute feels
//! immediate; a day later is a lost lead.
//!
//! WHAT THIS MODULE OWNS
//!
//!   * [`ensure_for_list`] — called INSIDE the list-create transaction, so a list and its welcome
//!     automation are one write. A list that exists without it is an incomplete list.
//!   * [`state`] — what the list screen shows: per channel, whether it is ON, the wait, and the
//!     template's subject/body. The wait is reported in SECONDS because 60s and 1 minute are the
//!     same thing to the engine but not to the person reading the screen.
//!   * [`update_channel`] — edits ONE list's email or SMS channel. It never touches another list:
//!     each list owns its own rules and its own templates.
//!   * the quiet-hours calendar for a text ([`next_allowed_instant`]) and the workspace's SMS price
//!     and monthly ceiling.
//!
//! THE TEMPLATES START AS A MARKED DRAFT. Editing one list's wording must never change another's,
//! so each list gets its own template row per channel — and the draft says, in brackets, that it is
//! a draft: no invented sentences pretending to be the owner's voice.
//!
//! THE SMS CHANNEL GOES THROUGH THE FLEET'S ONE SMS GATEWAY (MissedCall Respondr). A phone number is
//! not consent: only a contact carrying a recorded opt-in is ever queued, and the gateway re-checks
//! the same consent, STOP, SHAFT copy and quiet hours before a carrier sees anything.

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// `trigger_config.welcome` — the marker that says "this rule IS a list's welcome automation".
pub const WELCOME_FLAG: &str = "welcome";

/// The channel spellings this module uses. `action_type` is what the engine dispatches on.
pub const CHANNEL_EMAIL: &str = "send_email";
pub const CHANNEL_SMS: &str = "send_sms";

/// The four waits the list screen offers, in seconds. 0 = as soon as the join is seen.
pub const WAITS: [(i64, &str); 4] = [(0, "0s"), (60, "60s"), (3_600, "1h"), (86_400, "1d")];

/// The fleet's quiet window for a text, in the CONTACT's local time: 09:00–20:00.
pub const QUIET_START_HOUR: u32 = 9;
pub const QUIET_END_HOUR: u32 = 20;

/// The workspace's timezone when neither the contact nor a calendar names one. The fleet lives here.
pub const DEFAULT_TZ: &str = "America/New_York";

/// A list's welcome rule was minted by this module (never a customer-authored lookalike).
pub fn is_welcome_rule(rule: &super::super::automation::models::AutomationRule) -> bool {
    rule.trigger_config
        .get(WELCOME_FLAG)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Has this contact ALREADY been welcomed in this workspace — on ANY list, in THIS channel?
///
/// David, 2026-12-26: "if someone goes from one automation to another there shouldn't be another
/// welcoming email." The guard used to be per rule (and the rule IS the list+channel), so a
/// contact who joined a second list — or the master list after a city list — entered the second
/// welcome rule and got a SECOND welcome. Measured in the SwiftSoftware workspace: a new contact
/// was put on the dynamic "All Prospects" list at creation and got THREE welcome emails for one
/// sign-up (All Prospects, then list A, then list B). The queue row is the ledger: a
/// `delayed_actions` row whose source rule carries `trigger_config.welcome = true` for THIS
/// contact in THIS channel is proof the contact was already welcomed that way here.
///
/// WHY PER CHANNEL, NOT ONE ROW TOTAL (kanban t_b4dc54ed): a channel-agnostic guard makes the
/// owner's welcome-TEXT switch a control that does nothing — every new contact is already
/// welcome-mailed by the catch-all list seconds before they reach any list, so no text could ever
/// queue (`list-welcome-acceptance.py` legs F/H proved the text channel dead). Email and text are
/// two channels of one welcome, not two lists; each fires at most once per contact, whichever list
/// they are first on. The same-rule arm stays, so the same-list re-entry block holds even if a
/// rule's welcome flag were ever cleared.
///
/// A welcome rule is ALWAYS queued (see `engine::fire_rule`), so every welcome the engine fires
/// leaves exactly one ledger row — a 0-second wait included.
pub async fn welcome_already_queued(
    db: &PgPool,
    tenant_id: Uuid,
    rule_id: Uuid,
    action_type: &str,
    contact_id: Uuid,
) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM delayed_actions \
                        WHERE source_rule_id = $1 AND entity_id = $2) \
            OR EXISTS(SELECT 1 FROM delayed_actions da \
                        JOIN automation_rules ar ON ar.id = da.source_rule_id \
                       WHERE da.tenant_id = $4 \
                         AND da.entity_id = $2 \
                         AND da.action_type = $3 \
                         AND ar.tenant_id = $4 \
                         AND ar.action_type = $3 \
                         AND ar.trigger_config->>'welcome' = 'true')",
    )
    .bind(rule_id)
    .bind(contact_id)
    .bind(action_type)
    .bind(tenant_id)
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

/// The draft email body. Bracket-marked, so it can never be mistaken for the owner's words.
pub fn draft_email_body(list_name: &str) -> String {
    format!(
        "Hi {{{{first_name}}}},\n\n[Draft — write your welcome message for the \"{}\" list here. \
         Replace this line with your own words before this email reaches a real contact.]\n\n\
         {{{{brand_name}}}}",
        list_name
    )
}

/// The draft text body. The gateway adds the business name and the first-message STOP footer.
pub fn draft_sms_body() -> String {
    "[Draft] Welcome to {{brand_name}}. Replace this line with your own text.".to_string()
}

/// The draft email subject.
pub fn draft_email_subject() -> &'static str {
    "Welcome to {{brand_name}}"
}

/// The wait, in SECONDS, a rule carries.
///
/// `delay_seconds` is the exact spelling this module writes (60 means 60). `delay_minutes` is the
/// historical spelling the console still writes elsewhere, kept so older rules read the same.
pub fn wait_seconds(cfg: &Value) -> i64 {
    if let Some(s) = cfg.get("delay_seconds").and_then(|v| v.as_i64()) {
        return s.clamp(0, 31_536_000);
    }
    super::super::automation::engine::delay_minutes(cfg) * 60
}

/// Mint the two channels for one list. Safe to call twice (idempotent by channel).
///
/// Runs on the caller's connection so the list INSERT and this INSERT commit together.
pub async fn ensure_for_list(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    list_id: Uuid,
    list_name: &str,
) -> Result<(), sqlx::Error> {
    for (channel, action_type, active, subject, body) in [
        (
            "email",
            CHANNEL_EMAIL,
            true,
            Some(draft_email_subject().to_string()),
            draft_email_body(list_name),
        ),
        ("sms", CHANNEL_SMS, false, None, draft_sms_body()),
    ] {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM automation_rules \
              WHERE list_id = $1 AND action_type = $2)",
        )
        .bind(list_id)
        .bind(action_type)
        .fetch_one(&mut *conn)
        .await?;
        if exists {
            continue;
        }

        let template_id: Uuid = sqlx::query_scalar(
            "INSERT INTO message_templates (tenant_id, name, channel, subject, body) \
             VALUES ($1, $2, $3, $4, $5) RETURNING id",
        )
        .bind(tenant_id)
        .bind(format!(
            "Welcome {} — {}",
            if channel == "email" { "email" } else { "text" },
            list_name
        ))
        .bind(channel)
        .bind(&subject)
        .bind(&body)
        .fetch_one(&mut *conn)
        .await?;

        sqlx::query(
            "INSERT INTO automation_rules \
                (id, tenant_id, name, description, trigger_type, trigger_config, action_type, \
                 action_config, is_active, list_id) \
             VALUES ($1, $2, $3, $4, 'ListAdded', $5, $6, $7, $8, $9)",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(format!(
            "Welcome {} — {}",
            if channel == "email" { "email" } else { "text" },
            list_name
        ))
        .bind(if channel == "email" {
            "Sent 60 seconds after a contact joins this list. Edit the wait, the wording or switch \
             it off here; no other list changes."
        } else {
            "A welcome text 60 seconds after a contact with a recorded SMS opt-in joins this list. \
             Off until you switch it on; the fleet SMS gateway sends it."
        })
        .bind(json!({
            "welcome": true,
            "channel": channel,
            "list_id": list_id.to_string(),
            "delay_seconds": 60,
            "default_cadence": true,
            "cadence_step": "list_welcome",
        }))
        .bind(action_type)
        .bind(json!({ "template_id": template_id.to_string() }))
        .bind(active)
        .bind(list_id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// One channel as the list screen needs it.
pub async fn channel_state(
    db: &PgPool,
    tenant_id: Uuid,
    list_id: Uuid,
    action_type: &str,
) -> Result<Option<Value>, sqlx::Error> {
    let row: Option<(
        Uuid,
        bool,
        Value,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT r.id, COALESCE(r.is_active, true), r.trigger_config, \
                r.action_config->>'template_id', t.subject, t.body \
           FROM automation_rules r \
           LEFT JOIN message_templates t \
                  ON t.id = NULLIF(r.action_config->>'template_id', '')::uuid \
                 AND t.tenant_id = r.tenant_id \
          WHERE r.list_id = $1 AND r.tenant_id = $2 AND r.action_type = $3 \
          ORDER BY r.created_at ASC LIMIT 1",
    )
    .bind(list_id)
    .bind(tenant_id)
    .bind(action_type)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(rule_id, on, cfg, template_id, subject, body)| {
        json!({
            "rule_id": rule_id,
            "on": on,
            "delay_seconds": wait_seconds(&cfg),
            "template_id": template_id,
            "subject": subject,
            "body": body,
        })
    }))
}

/// What the list screen reads: both channels plus what a text would cost and whether the fleet's
/// gateway is connected for this workspace.
pub async fn state(db: &PgPool, tenant_id: Uuid, list_id: Uuid) -> Result<Value, sqlx::Error> {
    let email = channel_state(db, tenant_id, list_id, CHANNEL_EMAIL).await?;
    let sms = channel_state(db, tenant_id, list_id, CHANNEL_SMS).await?;
    let gateway = super::super::automation::engine::sms_gateway_ready(db, tenant_id).await;
    let settings = sms_settings(db, tenant_id).await?;
    let sent_this_month = sms_sent_this_month(db, tenant_id).await.unwrap_or(0);
    Ok(json!({
        "list_id": list_id,
        "email": email,
        "sms": sms,
        "sms_gateway": gateway,
        "sms_price_cents_per_message": settings.0,
        "sms_monthly_cap_cents": settings.1,
        "sms_sent_this_month": sent_this_month,
        "waits": WAITS.iter().map(|(s, label)| json!({"seconds": s, "label": label})).collect::<Vec<_>>(),
        "quiet_hours": {"start": QUIET_START_HOUR, "end": QUIET_END_HOUR, "tz_default": DEFAULT_TZ},
    }))
}

/// Edit ONE channel of ONE list. Returns the per-channel state after the write.
///
/// Every field is optional: the screen sends what changed. A rule of another list is never touched,
/// because the UPDATE is keyed by (list_id, tenant, action_type).
pub async fn update_channel(
    db: &PgPool,
    tenant_id: Uuid,
    list_id: Uuid,
    action_type: &str,
    body: &Value,
) -> Result<Option<Value>, sqlx::Error> {
    let Some(rule_id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM automation_rules \
          WHERE list_id = $1 AND tenant_id = $2 AND action_type = $3 LIMIT 1",
    )
    .bind(list_id)
    .bind(tenant_id)
    .bind(action_type)
    .fetch_optional(db)
    .await?
    else {
        return Ok(None);
    };

    let current = channel_state(db, tenant_id, list_id, action_type)
        .await?
        .ok_or_else(|| sqlx::Error::RowNotFound)?;
    let mut on = current.get("on").and_then(|v| v.as_bool()).unwrap_or(true);
    let mut wait = current
        .get("delay_seconds")
        .and_then(|v| v.as_i64())
        .unwrap_or(60);
    let mut template_id = current
        .get("template_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    if let Some(v) = body.get("on").and_then(|v| v.as_bool()) {
        on = v;
    }
    if let Some(v) = body.get("delay_seconds").and_then(|v| v.as_i64()) {
        // The screen offers 0s / 60s / 1h / 1d. Any non-negative wait is accepted from an API
        // caller, clamped so a nonsense value cannot wrap the interval.
        wait = v.clamp(0, 31_536_000);
    }
    if let Some(v) = body.get("template_id").and_then(|v| v.as_str()) {
        if !v.is_empty() {
            let ok: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM message_templates WHERE id = $1 AND tenant_id = $2)",
            )
            .bind(Uuid::parse_str(v).unwrap_or(Uuid::nil()))
            .bind(tenant_id)
            .fetch_one(db)
            .await?;
            if !ok {
                return Err(sqlx::Error::RowNotFound);
            }
            template_id = Some(v.to_string());
        }
    }

    // The wording: an explicit subject/body edit lands on the template the rule currently names.
    let subject_edit = body.get("subject").and_then(|v| v.as_str());
    let body_edit = body.get("body").and_then(|v| v.as_str());
    if (subject_edit.is_some() || body_edit.is_some()) && template_id.is_some() {
        sqlx::query(
            "UPDATE message_templates SET \
                subject = COALESCE($1, subject), \
                body = COALESCE($2, body), \
                updated_at = NOW() \
              WHERE id = $3 AND tenant_id = $4",
        )
        .bind(subject_edit)
        .bind(body_edit)
        .bind(Uuid::parse_str(template_id.as_deref().unwrap_or_default()).unwrap_or(Uuid::nil()))
        .bind(tenant_id)
        .execute(db)
        .await?;
    }

    let template_json = template_id
        .as_deref()
        .and_then(|v| Uuid::parse_str(v).ok())
        .map(|id| json!({ "template_id": id.to_string() }))
        .unwrap_or_else(|| json!({}));

    sqlx::query(
        "UPDATE automation_rules SET \
            is_active = $1, \
            trigger_config = (trigger_config - 'delay_minutes') || $2::jsonb, \
            action_config = action_config || $3::jsonb, \
            updated_at = NOW() \
          WHERE id = $4 AND tenant_id = $5",
    )
    .bind(on)
    .bind(json!({ "delay_seconds": wait }))
    .bind(template_json)
    .bind(rule_id)
    .bind(tenant_id)
    .execute(db)
    .await?;

    channel_state(db, tenant_id, list_id, action_type).await
}

/// `(price_cents_per_message, monthly_cap_cents)` for a workspace. A missing row is the default.
pub async fn sms_settings(db: &PgPool, tenant_id: Uuid) -> Result<(i32, i32), sqlx::Error> {
    let row: Option<(i32, i32)> = sqlx::query_as(
        "SELECT price_cents_per_message, monthly_cap_cents FROM tenant_sms_settings \
          WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    Ok(row.unwrap_or((3, 2000)))
}

/// How many texts this workspace has actually sent since the first of the month.
pub async fn sms_sent_this_month(db: &PgPool, tenant_id: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM outbound_messages \
          WHERE tenant_id = $1 AND channel = 'sms' \
            AND created_at >= date_trunc('month', now()) \
            AND status IN ('sent', 'queued', 'held')",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await
}

/// The contact details the SMS arm needs: number, consent, and its own timezone.
pub struct SmsSubject {
    pub phone: Option<String>,
    pub sms_opt_in: bool,
    pub timezone: Option<String>,
}

pub async fn sms_subject(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<Option<SmsSubject>, sqlx::Error> {
    let row: Option<(Option<String>, bool, Option<String>)> = sqlx::query_as(
        "SELECT NULLIF(trim(phone), ''), sms_opt_in, NULLIF(trim(timezone), '') \
           FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(phone, opt_in, timezone)| SmsSubject {
        phone,
        sms_opt_in: opt_in,
        timezone,
    }))
}

/// The workspace's fallback timezone (the first active booking calendar's), else the fleet default.
pub async fn workspace_tz(db: &PgPool, tenant_id: Uuid) -> String {
    let row: Option<String> = sqlx::query_scalar(
        "SELECT timezone FROM booking_calendars \
          WHERE tenant_id = $1 AND is_active = true AND timezone <> '' \
          ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    row.unwrap_or_else(|| DEFAULT_TZ.to_string())
}

fn parse_tz(name: &str) -> Tz {
    name.parse::<Tz>().unwrap_or(chrono_tz::America::New_York)
}

/// The next instant at or after `now` that is inside the contact's allowed window (09:00–20:00
/// local). A time already inside the window returns `now`.
pub fn next_allowed_instant(now: DateTime<Utc>, timezone: &str) -> DateTime<Utc> {
    let tz = parse_tz(timezone);
    let local = now.with_timezone(&tz);
    let start = NaiveTime::from_hms_opt(QUIET_START_HOUR, 0, 0).unwrap_or_default();
    let end = NaiveTime::from_hms_opt(QUIET_END_HOUR, 0, 0).unwrap_or_default();
    let time = local.time();
    if time >= start && time < end {
        return now;
    }
    let target_date = if time < start {
        local.date_naive()
    } else {
        local.date_naive() + Duration::days(1)
    };
    // A DST change can make a local 09:00 ambiguous or nonexistent; `single()` takes the one instant
    // a wall clock exists, and `earliest()` resolves spring-forward without inventing a time.
    match tz.from_local_datetime(&target_date.and_time(start)) {
        chrono::LocalResult::Single(dt) => dt.with_timezone(&Utc),
        chrono::LocalResult::Ambiguous(a, b) => a.min(b).with_timezone(&Utc),
        chrono::LocalResult::None => {
            // The clock skipped 02:00–03:00, never 09:00; fall back to a fixed 09:00 offset.
            (target_date.and_time(start).and_utc()) - Duration::hours(5)
        }
    }
}

/// The workspace's MissedCall Respondr credential, opened for use (sealed at rest).
pub async fn gateway_credential(db: &PgPool, tenant_id: Uuid) -> Option<(String, String)> {
    let row: Option<(serde_json::Value, Option<String>)> = sqlx::query_as(
        "SELECT credentials, NULLIF(credentials->>'base_url','') FROM app_connections \
          WHERE tenant_id = $1 AND app_slug IN \
                ('missedcall-responder','missedcallrespondr','missedcall_responder') \
          ORDER BY (status = 'connected') DESC, updated_at DESC LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let (credentials, stored_base) = row?;
    let opened = crate::native_apps::credentials::open_for_use(tenant_id, &credentials).ok()?;
    let key = opened.get("api_key").and_then(|v| v.as_str())?.to_string();
    let base = opened
        .get("base_url")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or(stored_base)?;
    Some((key, base))
}

/// Record the contact's SMS consent with the fleet gateway — the ONE consent record every app reads.
///
/// Best effort by design: the local mirror is already written, and a gateway that is not connected
/// must not fail a contact edit. The list screen shows the gateway's state, so an unmade record is
/// visible rather than silent. `source` must be one of form · checkout · import · manual.
pub async fn record_consent_with_gateway(
    db: &PgPool,
    tenant_id: Uuid,
    phone: &str,
    opt_in: bool,
    source: &str,
) {
    let Some((key, base)) = gateway_credential(db, tenant_id).await else {
        return;
    };
    let source = match source.to_lowercase().as_str() {
        "form" => "form",
        "checkout" => "checkout",
        "import" => "import",
        _ => "manual",
    };
    let payload = json!({ "phone": phone, "source": source, "opt_in": opt_in });
    if let Err(e) = reqwest::Client::new()
        .post(format!("{}/api/v1/sms/opt-in", base.trim_end_matches('/')))
        .header("Authorization", format!("Bearer {key}"))
        .json(&payload)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
    {
        tracing::warn!(tenant = %tenant_id, error = %e,
            "SMS consent could not be recorded with the fleet gateway; the local record stands and \
             the gateway will re-ask before it texts");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(h: u32, m: u32) -> DateTime<Utc> {
        // 2026-07-01 12:00 UTC = 08:00 New York (EDT).
        Utc.with_ymd_and_hms(2026, 7, 1, h, m, 0).unwrap()
    }

    #[test]
    fn wait_reads_seconds_exactly() {
        assert_eq!(wait_seconds(&json!({"delay_seconds": 60})), 60);
        assert_eq!(wait_seconds(&json!({"delay_minutes": 3})), 180);
        assert_eq!(wait_seconds(&json!({})), 0);
    }

    #[test]
    fn quiet_window_holds_an_evening_text_until_nine() {
        // 23:40 in New York on 2026-07-02 is 03:40 UTC on 2026-07-03.
        let now = Utc.with_ymd_and_hms(2026, 7, 3, 3, 40, 0).unwrap();
        let next = next_allowed_instant(now, "America/New_York");
        let local = next.with_timezone(&chrono_tz::America::New_York);
        assert_eq!(
            local.format("%Y-%m-%d %H:%M").to_string(),
            "2026-07-03 09:00"
        );
    }

    #[test]
    fn a_morning_text_goes_now() {
        let now = at(13, 0); // 09:00 EDT
        assert_eq!(next_allowed_instant(now, "America/New_York"), now);
    }

    #[test]
    fn an_unknown_timezone_falls_back_to_the_fleet_timezone() {
        let now = at(2, 0); // 22:00 EDT the previous day
        let next = next_allowed_instant(now, "Not/AZone");
        let local = next.with_timezone(&chrono_tz::America::New_York);
        assert_eq!(local.format("%H:%M").to_string(), "09:00");
    }
}
