//! MESSAGE CAP — the count, the wait and the drop (kanban t_3381e438).
//!
//! One person, one count, ACROSS EVERY CHANNEL. Every automated message sent to a contact — an
//! automation whose type is marked "Counts" (Card 1: `automation_rules.counts_toward_cap`) and
//! every campaign step — is counted in `contact_message_log`:
//!
//!   * **2 messages in any 24 hours, 5 in any 7 days** per contact (the account's own numbers,
//!     `message_cap_settings`, editable in the console's Message cap screen);
//!   * **inside that total**, at most **1 marketing text in a day and 3 in a week** — texts feel
//!     more intrusive, so they have their own sub-cap;
//!   * **service messages** (the Service group in Card 1 — appointment reminders, receipts,
//!     renewal notices) and **messages a person writes by hand** do NOT count and are never held.
//!
//! A message over the cap is NOT sent. It lands in `message_cap_held`, the contact's timeline gets a
//! "Held by message cap" note, and it WAITS. [`release_due`] (the worker's 60-second pass) sends
//! waiting messages when there is room — **priority first (High, Normal, Low), then oldest first** —
//! after **re-checking the stop rules and consent** for each one. A message still waiting after
//! **7 days** is **skipped**, logged, and the sequence moves on. A message whose stop lands while it
//! waits (a reply, a booking, a purchase, an opt-out) is **dropped** at once
//! ([`drop_blocked_held`], hooked into `automation::stop_rules::record_stop`).
//!
//! [`admit`] takes a per-contact advisory lock inside ONE transaction: two automations firing at the
//! same instant line up behind it, and the second reads the count the first committed. Neither can
//! slip under the same free slot.
//!
//! MissedCall Respondr reports its marketing texts through `POST /api/v1/message-cap/report` so they
//! count here too ([`report_marketing_text`]).

use chrono::{Duration, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::automation::models::{rule_columns, AutomationRule};

/// The four starting numbers (David, 2026-12-28).
pub const DEFAULT_DAILY_MAX: i32 = 2;
pub const DEFAULT_WEEKLY_MAX: i32 = 5;
pub const DEFAULT_SMS_DAILY_MAX: i32 = 1;
pub const DEFAULT_SMS_WEEKLY_MAX: i32 = 3;

/// How long a held message may wait before it is skipped and logged.
pub const HOLD_WINDOW_DAYS: i64 = 7;

/// The account's four cap numbers. No row in `message_cap_settings` = the starting values.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct Caps {
    pub daily_max: i32,
    pub weekly_max: i32,
    pub sms_daily_max: i32,
    pub sms_weekly_max: i32,
}

impl Default for Caps {
    fn default() -> Self {
        Caps {
            daily_max: DEFAULT_DAILY_MAX,
            weekly_max: DEFAULT_WEEKLY_MAX,
            sms_daily_max: DEFAULT_SMS_DAILY_MAX,
            sms_weekly_max: DEFAULT_SMS_WEEKLY_MAX,
        }
    }
}

/// How many counted messages this contact has had, all channels and texts only.
#[derive(Debug, Clone, Copy, Serialize, Default, PartialEq, Eq)]
pub struct Usage {
    pub last_24h: i64,
    pub last_7d: i64,
    pub sms_24h: i64,
    pub sms_7d: i64,
}

const COUNTS_SQL: &str = "SELECT \
        count(*) FILTER (WHERE sent_at > now() - interval '24 hours') AS last_24h, \
        count(*) AS last_7d, \
        count(*) FILTER (WHERE channel = 'sms' AND sent_at > now() - interval '24 hours') AS sms_24h, \
        count(*) FILTER (WHERE channel = 'sms') AS sms_7d \
    FROM contact_message_log \
    WHERE tenant_id = $1 AND contact_id = $2 AND sent_at > now() - interval '7 days'";

/// Mark one automated message for one contact ADMITTED (counted) or HELD (with the sentence why).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admit {
    Admitted(Uuid),
    Held { reason: String },
}

/// Everything the one count needs to know about the message it is admitting.
#[derive(Debug, Clone)]
pub struct AdmitRequest {
    pub tenant_id: Uuid,
    pub contact_id: Uuid,
    pub channel: String,
    pub source: String,
    pub rule_id: Option<Uuid>,
    pub campaign_id: Option<Uuid>,
    pub priority: String,
    pub detail: Value,
}

/// The row that waits in `message_cap_held`.
#[derive(Debug, Clone)]
pub struct HeldMessage {
    pub tenant_id: Uuid,
    pub contact_id: Uuid,
    pub channel: String,
    pub source: String,
    pub rule_id: Option<Uuid>,
    pub campaign_id: Option<Uuid>,
    pub enrolment_id: Option<Uuid>,
    pub step_order: Option<i32>,
    pub automation_name: Option<String>,
    pub automation_type: Option<String>,
    pub priority: String,
    pub action_type: Option<String>,
    pub action_config: Value,
    pub stop_seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReleaseReport {
    pub contacts: usize,
    pub sent: usize,
    pub skipped: usize,
    pub dropped: usize,
    pub released: usize,
    pub failed: usize,
}

pub fn normalise_priority(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "high" => "high".to_string(),
        "low" => "low".to_string(),
        _ => "normal".to_string(),
    }
}

/// What the API accepts for an automation's priority: High, Normal or Low (case-insensitive);
/// absent means Normal. Anything else is refused in words — never silently turned into Normal.
pub fn parse_priority(raw: Option<&str>) -> Result<String, String> {
    match raw.map(|s| s.trim().to_lowercase()).as_deref() {
        None | Some("") => Ok("normal".to_string()),
        Some(v @ ("high" | "normal" | "low")) => Ok(v.to_string()),
        Some(other) => Err(format!(
            "priority must be High, Normal or Low — got \"{}\"",
            other
        )),
    }
}

pub async fn caps_for(db: &PgPool, tenant_id: Uuid) -> Caps {
    sqlx::query_as::<_, (i32, i32, i32, i32)>(
        "SELECT daily_max, weekly_max, sms_daily_max, sms_weekly_max \
           FROM message_cap_settings WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .map(
        |(daily_max, weekly_max, sms_daily_max, sms_weekly_max)| Caps {
            daily_max,
            weekly_max,
            sms_daily_max,
            sms_weekly_max,
        },
    )
    .unwrap_or_default()
}

/// Refuse numbers that make no sense, in words a person can act on. `Ok` means the caps may be saved.
pub fn validate(caps: &Caps) -> Result<(), String> {
    if caps.daily_max < 0
        || caps.weekly_max < 0
        || caps.sms_daily_max < 0
        || caps.sms_weekly_max < 0
    {
        return Err("A cap cannot be a negative number.".to_string());
    }
    if caps.daily_max > 200
        || caps.weekly_max > 1000
        || caps.sms_daily_max > 200
        || caps.sms_weekly_max > 1000
    {
        return Err("That cap is larger than this setting accepts (at most 200 in a day and 1000 in a week).".to_string());
    }
    if caps.weekly_max < caps.daily_max {
        return Err("The 7-day cap cannot be lower than the 24-hour cap.".to_string());
    }
    if caps.sms_daily_max > caps.daily_max {
        return Err("The daily text cap cannot be higher than the overall daily cap, because texts count inside it.".to_string());
    }
    if caps.sms_weekly_max > caps.weekly_max {
        return Err("The weekly text cap cannot be higher than the overall weekly cap, because texts count inside it.".to_string());
    }
    if caps.sms_daily_max > caps.sms_weekly_max {
        return Err("The daily text cap cannot be higher than the weekly text cap.".to_string());
    }
    Ok(())
}

pub async fn save_caps(
    db: &PgPool,
    tenant_id: Uuid,
    caps: &Caps,
    by: Option<Uuid>,
) -> Result<Caps, sqlx::Error> {
    sqlx::query(
        "INSERT INTO message_cap_settings \
            (tenant_id, daily_max, weekly_max, sms_daily_max, sms_weekly_max, updated_at, updated_by) \
         VALUES ($1, $2, $3, $4, $5, now(), $6) \
         ON CONFLICT (tenant_id) DO UPDATE SET \
            daily_max = EXCLUDED.daily_max, weekly_max = EXCLUDED.weekly_max, \
            sms_daily_max = EXCLUDED.sms_daily_max, sms_weekly_max = EXCLUDED.sms_weekly_max, \
            updated_at = now(), updated_by = EXCLUDED.updated_by",
    )
    .bind(tenant_id)
    .bind(caps.daily_max)
    .bind(caps.weekly_max)
    .bind(caps.sms_daily_max)
    .bind(caps.sms_weekly_max)
    .bind(by)
    .execute(db)
    .await?;
    Ok(*caps)
}

pub async fn usage_for(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<Usage, sqlx::Error> {
    let (last_24h, last_7d, sms_24h, sms_7d): (i64, i64, i64, i64) = sqlx::query_as(COUNTS_SQL)
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?;
    Ok(Usage {
        last_24h,
        last_7d,
        sms_24h,
        sms_7d,
    })
}

/// THE comparison, pure so the unit tests pin every arm. `None` = there is room; `Some(sentence)` =
/// the message is over the cap and the sentence says which one.
pub fn over_cap(caps: &Caps, channel: &str, u: &Usage) -> Option<String> {
    if u.last_24h >= caps.daily_max as i64 {
        return Some(format!(
            "{} message(s) to this person in the last 24 hours — the cap is {}",
            u.last_24h, caps.daily_max
        ));
    }
    if u.last_7d >= caps.weekly_max as i64 {
        return Some(format!(
            "{} message(s) to this person in the last 7 days — the cap is {}",
            u.last_7d, caps.weekly_max
        ));
    }
    if channel == "sms" {
        if u.sms_24h >= caps.sms_daily_max as i64 {
            return Some(format!(
                "{} marketing text(s) to this person in the last 24 hours — the text cap is {}",
                u.sms_24h, caps.sms_daily_max
            ));
        }
        if u.sms_7d >= caps.sms_weekly_max as i64 {
            return Some(format!(
                "{} marketing text(s) to this person in the last 7 days — the text cap is {}",
                u.sms_7d, caps.sms_weekly_max
            ));
        }
    }
    None
}

const PREFERENCE_REFUSAL: &str = "they turned this off in their message preferences";

/// THE ONE COUNT. Takes a per-contact advisory lock in a transaction, reads the contact's counted
/// messages in the last 24 hours and 7 days (all channels, plus texts only), and either records the
/// message or answers Held with the reason. Nothing else in the codebase writes
/// `contact_message_log`.
pub async fn admit(db: &PgPool, req: &AdmitRequest) -> Result<Admit, sqlx::Error> {
    // NEVER MESSAGE A BID CONTACT (kanban t_60eb93ed, Card 17). This is the ONE admission gate the
    // automation and drip-campaign senders share, so the rule is enforced before any count is read:
    // a contact connected to a government bid is HELD with a readable reason and nothing is sent.
    if let Some(why) =
        crate::bids::service::messaging_block(db, req.tenant_id, req.contact_id).await
    {
        return Ok(Admit::Held { reason: why });
    }
    // THEIR OWN CHOICE (audit gap 12.8): the preferences page switched marketing off on this channel.
    if crate::milestones::service::marketing_refused(
        db,
        req.tenant_id,
        req.contact_id,
        &req.channel,
    )
    .await?
    {
        return Ok(Admit::Held {
            reason: PREFERENCE_REFUSAL.to_string(),
        });
    }
    let mut tx = db.begin().await?;
    // ONE LOCK PER CONTACT. A second automation firing at the same instant waits on this line and
    // then reads the count the first one committed — it cannot slip under the same free slot.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("message_cap:{}:{}", req.tenant_id, req.contact_id))
        .execute(&mut *tx)
        .await?;
    let caps = sqlx::query_as::<_, (i32, i32, i32, i32)>(
        "SELECT daily_max, weekly_max, sms_daily_max, sms_weekly_max \
           FROM message_cap_settings WHERE tenant_id = $1",
    )
    .bind(req.tenant_id)
    .fetch_optional(&mut *tx)
    .await?
    .map(
        |(daily_max, weekly_max, sms_daily_max, sms_weekly_max)| Caps {
            daily_max,
            weekly_max,
            sms_daily_max,
            sms_weekly_max,
        },
    )
    .unwrap_or_default();
    let (last_24h, last_7d, sms_24h, sms_7d): (i64, i64, i64, i64) = sqlx::query_as(COUNTS_SQL)
        .bind(req.tenant_id)
        .bind(req.contact_id)
        .fetch_one(&mut *tx)
        .await?;
    let usage = Usage {
        last_24h,
        last_7d,
        sms_24h,
        sms_7d,
    };
    if let Some(reason) = over_cap(&caps, &req.channel, &usage) {
        tx.rollback().await?;
        return Ok(Admit::Held { reason });
    }
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO contact_message_log \
            (id, tenant_id, contact_id, channel, source, rule_id, campaign_id, priority, detail) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(id)
    .bind(req.tenant_id)
    .bind(req.contact_id)
    .bind(&req.channel)
    .bind(&req.source)
    .bind(req.rule_id)
    .bind(req.campaign_id)
    .bind(normalise_priority(&req.priority))
    .bind(&req.detail)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Admit::Admitted(id))
}

/// The stop-ledger high-water mark for a contact right now — what a held message is measured
/// against when it is re-checked.
pub async fn latest_stop_seq(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT COALESCE(MAX(seq), 0) FROM automation_stops WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_one(db)
    .await
    .unwrap_or(0)
}

async fn timeline_note(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    title: &str,
    event_type: &str,
    payload: Value,
) {
    let _ = sqlx::query(
        "INSERT INTO events (id, tenant_id, title, source, event_type, entity_type, entity_id, payload, created_at) \
         VALUES (gen_random_uuid(), $1, $2, 'automation', $3, 'contact', $4, $5, NOW())",
    )
    .bind(tenant_id)
    .bind(title)
    .bind(event_type)
    .bind(contact_id)
    .bind(&payload)
    .execute(db)
    .await;
}

/// Put ONE message in the waiting list and write the "Held by message cap" note on the timeline.
pub async fn hold(db: &PgPool, msg: &HeldMessage, reason: &str) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO message_cap_held \
            (id, tenant_id, contact_id, channel, source, rule_id, campaign_id, enrolment_id, \
             step_order, automation_name, automation_type, priority, action_type, action_config, \
             entity_type, entity_id, stop_seq, status, reason, held_at, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, 'contact', $3, $15, \
                 'held', $16, now(), now() + make_interval(days => $17))",
    )
    .bind(id)
    .bind(msg.tenant_id)
    .bind(msg.contact_id)
    .bind(&msg.channel)
    .bind(&msg.source)
    .bind(msg.rule_id)
    .bind(msg.campaign_id)
    .bind(msg.enrolment_id)
    .bind(msg.step_order)
    .bind(&msg.automation_name)
    .bind(&msg.automation_type)
    .bind(normalise_priority(&msg.priority))
    .bind(&msg.action_type)
    .bind(&msg.action_config)
    .bind(msg.stop_seq)
    .bind(reason)
    .bind(HOLD_WINDOW_DAYS as i32)
    .execute(db)
    .await?;
    timeline_note(
        db,
        msg.tenant_id,
        msg.contact_id,
        "Held by message cap",
        "message_cap_held",
        json!({
            "reason": reason,
            "channel": msg.channel,
            "automation": msg.automation_name,
            "automation_type": msg.automation_type,
            "priority": normalise_priority(&msg.priority),
            "source": msg.source,
            "held_id": id,
        }),
    )
    .await;
    Ok(id)
}

/// The gate the automation send path calls (automation::actions). `true` = go ahead; `false` = the
/// message was HELD (its row is in `message_cap_held` and the timeline carries the note).
pub async fn admit_for_rule(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    contact_id: Uuid,
    channel: &str,
) -> Result<bool, sqlx::Error> {
    if !rule.counts_toward_cap {
        // NEVER MESSAGE A BID CONTACT (kanban t_60eb93ed, Card 17): a "service" automation is
        // normally never counted and never held, so it must NOT take this shortcut past the bid
        // rule — a contact connected to a government bid is refused whichever kind of rule it is.
        if let Some(why) = crate::bids::service::messaging_block(db, tenant_id, contact_id).await {
            let priority = normalise_priority(&rule.priority);
            let stop_seq = latest_stop_seq(db, tenant_id, contact_id).await;
            hold(
                db,
                &HeldMessage {
                    tenant_id,
                    contact_id,
                    channel: channel.to_string(),
                    source: "automation".to_string(),
                    rule_id: Some(rule.id),
                    campaign_id: None,
                    enrolment_id: None,
                    step_order: None,
                    automation_name: Some(rule.name.clone()),
                    automation_type: rule.automation_type.clone(),
                    priority,
                    action_type: Some(rule.action_type.clone()),
                    action_config: rule.action_config.clone(),
                    stop_seq,
                },
                &why,
            )
            .await?;
            return Ok(false);
        }
        return Ok(true);
    }
    let priority = normalise_priority(&rule.priority);
    let req = AdmitRequest {
        tenant_id,
        contact_id,
        channel: channel.to_string(),
        source: "automation".to_string(),
        rule_id: Some(rule.id),
        campaign_id: None,
        priority: priority.clone(),
        detail: json!({ "automation_name": rule.name, "automation_type": rule.automation_type }),
    };
    match admit(db, &req).await? {
        Admit::Admitted(_) => Ok(true),
        Admit::Held { reason } => {
            let stop_seq = latest_stop_seq(db, tenant_id, contact_id).await;
            hold(
                db,
                &HeldMessage {
                    tenant_id,
                    contact_id,
                    channel: channel.to_string(),
                    source: "automation".to_string(),
                    rule_id: Some(rule.id),
                    campaign_id: None,
                    enrolment_id: None,
                    step_order: None,
                    automation_name: Some(rule.name.clone()),
                    automation_type: rule.automation_type.clone(),
                    priority,
                    action_type: Some(rule.action_type.clone()),
                    action_config: rule.action_config.clone(),
                    stop_seq,
                },
                &reason,
            )
            .await?;
            Ok(false)
        }
    }
}

/// Would this message be allowed out NOW? `None` = yes; `Some(sentence)` = it may not go.
/// Consent for the channel: the contact still exists, has the address, opted in to texts, and the
/// address has not asked this account to stop mailing it.
pub async fn consent_block(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    channel: &str,
) -> Option<String> {
    let row: Option<(Option<String>, Option<String>, bool)> = sqlx::query_as(
        "SELECT NULLIF(trim(email), ''), NULLIF(trim(phone), ''), COALESCE(sms_opt_in, false) \
           FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let Some((email, phone, sms_opt_in)) = row else {
        return Some("this contact no longer exists".to_string());
    };
    // NEVER MESSAGE A BID CONTACT (kanban t_60eb93ed, Card 17): a contact connected to a government
    // bid is refused on every channel. This is also what a message waiting on the cap is re-checked
    // against when it is released, so a held bid contact message is dropped, never sent.
    if let Some(why) = crate::bids::service::messaging_block(db, tenant_id, contact_id).await {
        return Some(why);
    }
    // ...and what they switched off on the preferences page. Every message that reaches this check
    // is one that counts toward the cap, i.e. marketing. Unreadable = refused, never sent blind.
    if crate::milestones::service::marketing_refused(db, tenant_id, contact_id, channel)
        .await
        .unwrap_or(true)
    {
        return Some(PREFERENCE_REFUSAL.to_string());
    }
    if channel == "sms" {
        if phone.is_none() {
            return Some("this contact has no phone number".to_string());
        }
        if !sms_opt_in {
            return Some("this contact has no recorded SMS opt-in".to_string());
        }
    } else {
        let Some(addr) = email else {
            return Some("this contact has no email address".to_string());
        };
        if let Some(why) = crate::mail_compliance::suppression(
            db,
            tenant_id,
            &addr,
            crate::mail_compliance::CLASS_BULK,
        )
        .await
        {
            return Some(format!("this address asked not to be contacted ({})", why));
        }
    }
    None
}

#[derive(Debug, sqlx::FromRow)]
struct OpenHeld {
    id: Uuid,
    tenant_id: Uuid,
    contact_id: Uuid,
    channel: String,
    source: String,
    rule_id: Option<Uuid>,
    enrolment_id: Option<Uuid>,
    step_order: Option<i32>,
    priority: String,
    action_type: Option<String>,
    action_config: Value,
    stop_seq: i64,
    expires_at: chrono::DateTime<Utc>,
}

async fn load_rule(db: &PgPool, tenant_id: Uuid, rule_id: Uuid) -> Option<AutomationRule> {
    sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(rule_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

async fn mark_resolved(db: &PgPool, id: Uuid, status: &str, reason: &str) {
    let _ = sqlx::query(
        "UPDATE message_cap_held SET status = $2, reason = $3, resolved_at = now() \
          WHERE id = $1 AND status = 'held'",
    )
    .bind(id)
    .bind(status)
    .bind(reason)
    .execute(db)
    .await;
}

async fn drop_held(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    id: Uuid,
    why: &str,
    priority: &str,
    channel: &str,
) {
    mark_resolved(db, id, "dropped", why).await;
    timeline_note(
        db,
        tenant_id,
        contact_id,
        "Dropped by message cap",
        "message_cap_dropped",
        json!({ "reason": why, "held_id": id, "priority": priority, "channel": channel }),
    )
    .await;
}

/// A stop landed for this contact (a reply, a booking, a purchase, an opt-out, a stage stop): any
/// message WAITING for this contact whose stop now applies is dropped at once — "a held message is
/// dropped if the contact replies". Called from `automation::stop_rules::record_stop` (the ONE stop
/// ledger writer), so every door that records a stop gets this.
pub async fn drop_blocked_held(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> usize {
    let rows: Vec<(Uuid, Option<Uuid>, i64, String, String)> = sqlx::query_as(
        "SELECT id, rule_id, stop_seq, priority, channel FROM message_cap_held \
          WHERE tenant_id = $1 AND contact_id = $2 AND status = 'held' AND source = 'automation' \
          ORDER BY held_at",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let mut dropped = 0usize;
    for (id, rule_id, stop_seq, priority, channel) in rows {
        let why = match rule_id {
            None => Some("the automation was deleted".to_string()),
            Some(rid) => match load_rule(db, tenant_id, rid).await {
                None => Some("the automation was deleted".to_string()),
                Some(rule) => {
                    if !rule.is_active {
                        Some("the automation was paused".to_string())
                    } else {
                        crate::automation::stop_rules::pre_send_block_reason(
                            db,
                            tenant_id,
                            &rule,
                            "contact",
                            contact_id,
                            &json!({ "stop_seq": stop_seq }),
                        )
                        .await
                    }
                }
            },
        };
        if let Some(why) = why {
            drop_held(db, tenant_id, contact_id, id, &why, &priority, &channel).await;
            dropped += 1;
        }
    }
    dropped
}

/// The worker's pass: send waiting messages that now have room, skip the ones that waited 7 days,
/// drop the ones a stop or a missing consent blocks. Order inside one person: priority (High,
/// Normal, Low), then oldest first.
pub async fn release_due(db: &PgPool) -> ReleaseReport {
    let mut report = ReleaseReport {
        contacts: 0,
        sent: 0,
        skipped: 0,
        dropped: 0,
        released: 0,
        failed: 0,
    };
    let pairs: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT tenant_id, contact_id FROM message_cap_held \
          WHERE status = 'held' ORDER BY tenant_id, contact_id LIMIT 200",
    )
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for (tenant_id, contact_id) in pairs {
        report.contacts += 1;
        let rows: Vec<OpenHeld> = sqlx::query_as(
            "SELECT id, tenant_id, contact_id, channel, source, rule_id, enrolment_id, \
                    step_order, priority, action_type, action_config, stop_seq, expires_at \
               FROM message_cap_held \
              WHERE tenant_id = $1 AND contact_id = $2 AND status = 'held' \
              ORDER BY CASE priority WHEN 'high' THEN 0 WHEN 'normal' THEN 1 ELSE 2 END, \
                       held_at ASC, id",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_all(db)
        .await
        .unwrap_or_default();
        for row in rows {
            // 1) waited too long: skip it, log it, move on.
            if row.expires_at <= Utc::now() {
                expire_row(db, &row, &mut report).await;
                continue;
            }
            if row.source == "campaign" {
                if let Some(why) = consent_block(db, tenant_id, contact_id, &row.channel).await {
                    drop_held(
                        db,
                        tenant_id,
                        contact_id,
                        row.id,
                        &why,
                        &row.priority,
                        &row.channel,
                    )
                    .await;
                    report.dropped += 1;
                    continue;
                }
                let caps = caps_for(db, tenant_id).await;
                let usage = usage_for(db, tenant_id, contact_id)
                    .await
                    .unwrap_or_default();
                if over_cap(&caps, &row.channel, &usage).is_some() {
                    break;
                }
                // There is room: clear the campaign step to send on the runner's next tick. The
                // runner re-counts atomically, so a race can only re-hold it, never over-send.
                let _ = sqlx::query(
                    "UPDATE message_cap_held SET released_at = now() WHERE id = $1 AND status = 'held'",
                )
                .bind(row.id)
                .execute(db)
                .await;
                if let Some(enr) = row.enrolment_id {
                    let _ = sqlx::query(
                        "UPDATE email_campaign_enrollments SET next_send_at = now() WHERE id = $1",
                    )
                    .bind(enr)
                    .execute(db)
                    .await;
                }
                report.released += 1;
                break;
            }
            // 2) automation: re-check the stop rules, then consent.
            let Some(rid) = row.rule_id else {
                drop_held(
                    db,
                    tenant_id,
                    contact_id,
                    row.id,
                    "the automation was deleted",
                    &row.priority,
                    &row.channel,
                )
                .await;
                report.dropped += 1;
                continue;
            };
            let Some(mut rule) = load_rule(db, tenant_id, rid).await else {
                drop_held(
                    db,
                    tenant_id,
                    contact_id,
                    row.id,
                    "the automation was deleted",
                    &row.priority,
                    &row.channel,
                )
                .await;
                report.dropped += 1;
                continue;
            };
            if !rule.is_active {
                drop_held(
                    db,
                    tenant_id,
                    contact_id,
                    row.id,
                    "the automation was paused",
                    &row.priority,
                    &row.channel,
                )
                .await;
                report.dropped += 1;
                continue;
            }
            if let Some(why) = crate::automation::stop_rules::pre_send_block_reason(
                db,
                tenant_id,
                &rule,
                "contact",
                contact_id,
                &json!({ "stop_seq": row.stop_seq }),
            )
            .await
            {
                drop_held(
                    db,
                    tenant_id,
                    contact_id,
                    row.id,
                    &why,
                    &row.priority,
                    &row.channel,
                )
                .await;
                report.dropped += 1;
                continue;
            }
            if let Some(why) = consent_block(db, tenant_id, contact_id, &row.channel).await {
                drop_held(
                    db,
                    tenant_id,
                    contact_id,
                    row.id,
                    &why,
                    &row.priority,
                    &row.channel,
                )
                .await;
                report.dropped += 1;
                continue;
            }
            // 3) count it — atomically. No room now = nothing after this row goes either.
            let req = AdmitRequest {
                tenant_id,
                contact_id,
                channel: row.channel.clone(),
                source: "automation".to_string(),
                rule_id: Some(rid),
                campaign_id: None,
                priority: row.priority.clone(),
                detail: json!({
                    "automation_name": rule.name,
                    "automation_type": rule.automation_type,
                    "released_from_hold": row.id,
                }),
            };
            match admit(db, &req).await {
                Ok(Admit::Admitted(_)) => {}
                Ok(Admit::Held { .. }) => break,
                Err(e) => {
                    tracing::warn!(error = %e, held = %row.id, "message cap: admit failed while releasing");
                    break;
                }
            }
            // 4) send it through the ONE action executor, with the count already reserved.
            rule.action_config = row.action_config.clone();
            if let Some(at) = row.action_type.clone() {
                rule.action_type = at;
            }
            let claimed = sqlx::query(
                "UPDATE message_cap_held SET status = 'sent', resolved_at = now(), \
                        reason = 'sent when room freed' WHERE id = $1 AND status = 'held'",
            )
            .bind(row.id)
            .execute(db)
            .await
            .map(|r| r.rows_affected())
            .unwrap_or(0);
            if claimed == 0 {
                continue;
            }
            match crate::automation::actions::execute_action_reserved(
                db, &rule, tenant_id, "contact", contact_id,
            )
            .await
            {
                Ok(()) => {
                    let _ = sqlx::query(
                        "UPDATE automation_rules SET execution_count = execution_count + 1, \
                                last_executed_at = NOW() WHERE id = $1",
                    )
                    .bind(rid)
                    .execute(db)
                    .await;
                    report.sent += 1;
                }
                Err(e) => {
                    let _ = sqlx::query(
                        "UPDATE message_cap_held SET status = 'failed', reason = $2 WHERE id = $1",
                    )
                    .bind(row.id)
                    .bind(e.to_string())
                    .execute(db)
                    .await;
                    report.failed += 1;
                }
            }
        }
    }
    report
}

async fn expire_row(db: &PgPool, row: &OpenHeld, report: &mut ReleaseReport) {
    mark_resolved(
        db,
        row.id,
        "skipped",
        "waited 7 days for room in the message cap — skipped, the sequence moves on",
    )
    .await;
    timeline_note(
        db,
        row.tenant_id,
        row.contact_id,
        "Skipped by message cap",
        "message_cap_skipped",
        json!({
            "reason": "waited 7 days for room in the message cap",
            "held_id": row.id,
            "channel": row.channel,
            "priority": row.priority,
        }),
    )
    .await;
    if row.source == "campaign" {
        if let Some(enr) = row.enrolment_id {
            advance_campaign_past_skipped_step(db, row.tenant_id, enr, row.step_order).await;
        }
    }
    report.skipped += 1;
}

/// Move a campaign enrolment past the step the cap skipped, on the step's own delay (or complete the
/// enrolment when it was the last step). Mirrors the runner's advance.
pub async fn advance_campaign_past_skipped_step(
    db: &PgPool,
    tenant_id: Uuid,
    enrolment_id: Uuid,
    step_order: Option<i32>,
) {
    let step = step_order.unwrap_or(0);
    let row: Option<(Uuid, String, Uuid)> = sqlx::query_as(
        "SELECT campaign_id, phase, entity_id FROM email_campaign_enrollments \
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(enrolment_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let Some((campaign_id, phase, _entity)) = row else {
        return;
    };
    let next: Option<(i32, String)> = sqlx::query_as(
        "SELECT delay_days, delay_anchor FROM email_campaign_steps \
          WHERE campaign_id = $1 AND phase = $2 AND step_order > $3 \
          ORDER BY step_order LIMIT 1",
    )
    .bind(campaign_id)
    .bind(&phase)
    .bind(step)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    match next {
        Some((days, _anchor)) => {
            let when = Utc::now() + Duration::days(days.max(0) as i64);
            let _ = sqlx::query(
                "UPDATE email_campaign_enrollments SET current_step = $2, next_send_at = $3, \
                        branch_from_step = NULL WHERE id = $1",
            )
            .bind(enrolment_id)
            .bind(step)
            .bind(when)
            .execute(db)
            .await;
        }
        None => {
            let _ = sqlx::query(
                "UPDATE email_campaign_enrollments SET current_step = $2, status = 'completed', \
                        completed_at = now(), branch_from_step = NULL WHERE id = $1",
            )
            .bind(enrolment_id)
            .bind(step)
            .execute(db)
            .await;
        }
    }
}

// ── campaigns: the same cap, seen from the runner ──────────────────────────────────────────────

/// The open held row for one campaign step, when it has one.
#[derive(Debug, sqlx::FromRow)]
pub struct CampaignHold {
    pub id: Uuid,
    pub status: String,
    pub expires_at: chrono::DateTime<Utc>,
    pub released_at: Option<chrono::DateTime<Utc>>,
    pub reason: Option<String>,
}

pub async fn campaign_hold_for(
    db: &PgPool,
    enrolment_id: Uuid,
    step_order: i32,
) -> Option<CampaignHold> {
    sqlx::query_as::<_, CampaignHold>(
        "SELECT id, status, expires_at, released_at, reason FROM message_cap_held \
          WHERE enrolment_id = $1 AND step_order = $2 AND source = 'campaign' AND status = 'held' \
          LIMIT 1",
    )
    .bind(enrolment_id)
    .bind(step_order)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// A campaign step that found no room: park the enrolment far enough out that it does not spin, and
/// record the wait. One open held row per step (unique index), so a retry writes nothing twice.
pub async fn hold_campaign_step(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    campaign_id: Uuid,
    campaign_name: &str,
    enrolment_id: Uuid,
    step_order: i32,
    channel: &str,
    reason: &str,
) -> Option<Uuid> {
    let existing: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM message_cap_held \
          WHERE enrolment_id = $1 AND step_order = $2 AND source = 'campaign' AND status = 'held' \
          LIMIT 1",
    )
    .bind(enrolment_id)
    .bind(step_order)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if let Some((existing_id,)) = existing {
        // Still waiting (or the granted room was taken first): back to waiting, parked.
        let _ = sqlx::query(
            "UPDATE message_cap_held SET released_at = NULL WHERE id = $1 AND status = 'held'",
        )
        .bind(existing_id)
        .execute(db)
        .await;
        park_enrolment(db, enrolment_id).await;
        return None;
    }
    let msg = HeldMessage {
        tenant_id,
        contact_id,
        channel: channel.to_string(),
        source: "campaign".to_string(),
        rule_id: None,
        campaign_id: Some(campaign_id),
        enrolment_id: Some(enrolment_id),
        step_order: Some(step_order),
        automation_name: Some(campaign_name.to_string()),
        automation_type: Some("campaign".to_string()),
        priority: "normal".to_string(),
        action_type: None,
        action_config: json!({ "campaign_id": campaign_id, "step_order": step_order }),
        stop_seq: 0,
    };
    let id = hold(db, &msg, reason).await.ok()?;
    park_enrolment(db, enrolment_id).await;
    Some(id)
}

async fn park_enrolment(db: &PgPool, enrolment_id: Uuid) {
    let _ = sqlx::query(
        "UPDATE email_campaign_enrollments SET next_send_at = now() + interval '1 hour' \
          WHERE id = $1 AND status = 'active'",
    )
    .bind(enrolment_id)
    .execute(db)
    .await;
}

/// The runner found a campaign step still waiting for room: park it again (no spin, no new note).
pub async fn park_held_enrolment(db: &PgPool, enrolment_id: Uuid) {
    park_enrolment(db, enrolment_id).await;
}

/// The runner admitted a step that had been held: close the held row as sent.
pub async fn mark_campaign_hold_sent(db: &PgPool, enrolment_id: Uuid, step_order: i32) {
    let _ = sqlx::query(
        "UPDATE message_cap_held SET status = 'sent', resolved_at = now(), \
                reason = 'sent when room freed' \
          WHERE enrolment_id = $1 AND step_order = $2 AND source = 'campaign' AND status = 'held'",
    )
    .bind(enrolment_id)
    .bind(step_order)
    .execute(db)
    .await;
}

// ── MissedCall Respondr: a marketing text sent elsewhere still counts here ─────────────────────

/// Record a marketing text another fleet app (MissedCall Respondr) sent to this contact. It takes
/// the same per-contact count as any other counted text: after it, room for further texts is gone.
pub async fn report_marketing_text(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    channel: &str,
    source: &str,
    sent_at: Option<chrono::DateTime<Utc>>,
    detail: Value,
) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO contact_message_log \
            (id, tenant_id, contact_id, channel, source, priority, sent_at, detail) \
         VALUES ($1, $2, $3, $4, $5, 'normal', COALESCE($6, now()), $7)",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(contact_id)
    .bind(channel)
    .bind(source)
    .bind(sent_at)
    .bind(detail)
    .execute(db)
    .await?;
    Ok(id)
}

/// What the console's Message cap screen and the contact card show: the four numbers, what has been
/// counted, and the messages waiting (or resolved) for one contact or for the account.
pub async fn settings_json(db: &PgPool, tenant_id: Uuid) -> Value {
    let caps = caps_for(db, tenant_id).await;
    json!({
        "daily_max": caps.daily_max,
        "weekly_max": caps.weekly_max,
        "sms_daily_max": caps.sms_daily_max,
        "sms_weekly_max": caps.sms_weekly_max,
        "defaults": {
            "daily_max": DEFAULT_DAILY_MAX,
            "weekly_max": DEFAULT_WEEKLY_MAX,
            "sms_daily_max": DEFAULT_SMS_DAILY_MAX,
            "sms_weekly_max": DEFAULT_SMS_WEEKLY_MAX,
        },
        "explain": "Counted per person across all channels. Service messages (appointment reminders, receipts, renewal notices) and messages you write by hand never count and are never held. Texts have their own smaller cap, counted inside the overall one.",
        "review_note": "Review after 30 days: if opt-outs or complaints rise, lower the cap.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(d: i64, w: i64, sd: i64, sw: i64) -> Usage {
        Usage {
            last_24h: d,
            last_7d: w,
            sms_24h: sd,
            sms_7d: sw,
        }
    }

    #[test]
    fn starting_values_are_two_and_five_with_a_text_sub_cap_of_one_and_three() {
        let c = Caps::default();
        assert_eq!(
            (c.daily_max, c.weekly_max, c.sms_daily_max, c.sms_weekly_max),
            (2, 5, 1, 3)
        );
        assert!(validate(&c).is_ok());
    }

    #[test]
    fn the_daily_cap_holds_the_third_message_and_the_weekly_cap_the_sixth() {
        let c = Caps::default();
        assert!(over_cap(&c, "email", &usage(1, 1, 0, 0)).is_none());
        let reason =
            over_cap(&c, "email", &usage(2, 2, 0, 0)).expect("third message in a day is held");
        assert!(reason.contains("last 24 hours"), "{reason}");
        let reason =
            over_cap(&c, "email", &usage(0, 5, 0, 0)).expect("sixth message in 7 days is held");
        assert!(reason.contains("last 7 days"), "{reason}");
        assert!(over_cap(&c, "email", &usage(0, 4, 0, 0)).is_none());
    }

    #[test]
    fn the_text_sub_cap_holds_a_second_text_in_a_day_with_daily_room_left() {
        let c = Caps::default();
        // one text today, one email today: the daily cap of 2 has room, the text cap does not.
        let reason = over_cap(&c, "sms", &usage(1, 1, 1, 1)).expect("second text in a day is held");
        assert!(reason.contains("marketing text"), "{reason}");
        // and the same email is fine with the same counts.
        assert!(over_cap(&c, "email", &usage(1, 1, 1, 1)).is_none());
        // a third text inside the same 7 days is held even on a fresh day.
        let reason = over_cap(&c, "sms", &usage(0, 3, 0, 3)).expect("third text in 7 days is held");
        assert!(reason.contains("last 7 days"), "{reason}");
    }

    #[test]
    fn validation_refuses_numbers_that_cannot_work() {
        assert!(validate(&Caps {
            daily_max: 5,
            weekly_max: 2,
            ..Caps::default()
        })
        .is_err());
        assert!(validate(&Caps {
            sms_daily_max: 3,
            daily_max: 2,
            ..Caps::default()
        })
        .is_err());
        assert!(validate(&Caps {
            sms_weekly_max: 9,
            weekly_max: 5,
            ..Caps::default()
        })
        .is_err());
        assert!(validate(&Caps {
            daily_max: -1,
            ..Caps::default()
        })
        .is_err());
        assert!(validate(&Caps {
            daily_max: 0,
            weekly_max: 0,
            sms_daily_max: 0,
            sms_weekly_max: 0
        })
        .is_ok());
    }
}
