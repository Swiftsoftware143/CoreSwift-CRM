//! THE ACCOUNT WELCOME — ONE per contact per account (kanban t_13b56431).
//!
//! David 2026-12-28: "a person must not get multiple welcome emails." Measured the same day: the
//! app minted ONE welcome automation per LIST — 480 across 9 accounts — so a person added to three
//! lists was queued three welcomes.
//!
//! WHAT THIS MODULE OWNS
//!
//!   * ONE `automation_rules` row per ACCOUNT (`trigger_config.account_welcome = true`, no list),
//!     held to one row per account by the `ux_automation_rules_account_welcome` unique index. Its
//!     `trigger_type` is `NewContact`, a label NO generic dispatcher matches: this module is the
//!     only caller, so the welcome cannot be fired twice by a list path and a creation path at once.
//!   * THE SETTING, per account and never hard-coded: on/off, channel (email or text), the wait,
//!     the audience (every new contact, or only people on chosen lists) and the copy. A brand-new
//!     account has NO welcome at all — nothing is sent until its owner saves the welcome screen and
//!     switches it on. The portfolio accounts were minted one DRAFT row each (migration 363) with
//!     bracketed draft copy; the account's own CEO writes the words and turns it on.
//!   * THE LEDGER (`contact_welcomes`, PRIMARY KEY (tenant_id, contact_id)): the engine CLAIMS the
//!     row with `INSERT .. ON CONFLICT DO NOTHING` before it queues a welcome (see `claim`), so a
//!     second list join, a re-add after removal or an import touching the same person has nothing
//!     left to claim. A draft body (marked `[Draft`) is never sent.
//!   * THE FIRST STEP MODEL: an automation is NOT a welcome. Building one starts with whatever
//!     would have been the SECOND message; a person may legitimately get the welcome AND a
//!     sequence's first email. Nothing here touches a customer's own automations.
//!
//! WHEN A PERSON IS WELCOMED: [`on_contact_arrived`] (every contact-creation door that reports
//! through `automation::scan::contact_created`), [`on_list_joined`] (every list-join door) and the
//! one-minute backstop [`run_welcome_scan`] for any writer that reports neither. All three ask the
//! same question and race for the same ledger row; exactly one of them queues the send.
//!
//! THE TEXT CHANNEL still needs a recorded SMS opt-in and counts toward the message cap: a number
//! alone is not consent, a text outside 09:00–20:00 local waits for the morning (visible on the
//! queue), and the rule carries `counts_toward_cap = true`.
//!
//! THIS FILE ALSO KEEPS the fleet SMS helpers the rest of the app uses (`sms_settings`,
//! `sms_sent_this_month`, `sms_subject`, `gateway_credential`, `record_consent_with_gateway`, the
//! quiet-hours calendar).

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// `trigger_config.welcome` — "this rule is a welcome", read by the engine's ledger claim.
pub const WELCOME_FLAG: &str = "welcome";
/// `trigger_config.account_welcome` — "this is the account's ONE welcome" (the unique index).
pub const ACCOUNT_WELCOME_FLAG: &str = "account_welcome";
/// The trigger label this module fires on. No generic dispatcher matches it (see the module docs).
pub const TRIGGER_LABEL: &str = "NewContact";

/// The channel spellings this module uses. `action_type` is what the engine dispatches on.
pub const CHANNEL_EMAIL: &str = "send_email";
pub const CHANNEL_SMS: &str = "send_sms";

/// The four waits the welcome screen offers, in seconds. 0 = as soon as the arrival is seen.
pub const WAITS: [(i64, &str); 4] = [(0, "0s"), (60, "60s"), (3_600, "1h"), (86_400, "1d")];

/// The fleet's quiet window for a text, in the CONTACT's local time: 09:00–20:00.
pub const QUIET_START_HOUR: u32 = 9;
pub const QUIET_END_HOUR: u32 = 20;

/// The workspace's timezone when neither the contact nor a calendar names one. The fleet lives here.
pub const DEFAULT_TZ: &str = "America/New_York";

/// The one name an account's welcome row carries until its owner renames it.
pub const DEFAULT_NAME: &str = "Account welcome — every new contact";

/// A welcome rule was minted by this module (never a customer-authored lookalike).
pub fn is_welcome_rule(rule: &super::super::automation::models::AutomationRule) -> bool {
    rule.trigger_config
        .get(WELCOME_FLAG)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Is this rule the account's ONE welcome (as opposed to a retired per-list rule)?
pub fn is_account_welcome(rule: &super::super::automation::models::AutomationRule) -> bool {
    rule.trigger_config
        .get(ACCOUNT_WELCOME_FLAG)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Claim the ONE welcome for this contact in this account.
///
/// `true` = this caller owns the send and the ledger row now reads "welcomed (queued)". `false` =
/// the contact already has a welcome in this account (or the claim could not be written — fail
/// closed, never a duplicate send). Called by `engine::fire_rule` for every welcome rule, so a
/// retired per-list rule that someone switches back on reads the SAME ledger and cannot send a
/// second welcome either.
pub async fn claim(
    db: &PgPool,
    tenant_id: Uuid,
    rule_id: Uuid,
    action_type: &str,
    contact_id: Uuid,
) -> bool {
    let channel = if action_type == CHANNEL_SMS {
        "sms"
    } else {
        "email"
    };
    let inserted: Result<Option<Uuid>, sqlx::Error> = sqlx::query_scalar(
        "INSERT INTO contact_welcomes (tenant_id, contact_id, rule_id, channel) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (tenant_id, contact_id) DO NOTHING \
         RETURNING contact_id",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(rule_id)
    .bind(channel)
    .fetch_optional(db)
    .await;
    match inserted {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(e) => {
            tracing::warn!(tenant = %tenant_id, contact = %contact_id, error = %e,
                "welcome ledger claim failed — the welcome was NOT queued (fail closed)");
            false
        }
    }
}

/// Give a claimed ledger row back: the welcome did NOT happen (rule paused, stopped, send failed).
/// Leaving the claim would mark the person welcomed for a message they never received.
pub async fn release(db: &PgPool, tenant_id: Uuid, rule_id: Uuid, contact_id: Uuid) {
    let _ = sqlx::query(
        "DELETE FROM contact_welcomes WHERE tenant_id = $1 AND contact_id = $2 AND rule_id = $3",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(rule_id)
    .execute(db)
    .await;
}

/// Stamp the ledger row: the welcome actually left the queue.
pub async fn mark_sent(db: &PgPool, tenant_id: Uuid, rule_id: Uuid, contact_id: Uuid) {
    let _ = sqlx::query(
        "UPDATE contact_welcomes SET sent_at = now() \
          WHERE tenant_id = $1 AND contact_id = $2 AND rule_id = $3",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(rule_id)
    .execute(db)
    .await;
}

/// The draft email body. Bracket-marked, so it can never be mistaken for the owner's words — and
/// the welcome never sends a body that still contains the marker.
pub fn draft_email_body() -> String {
    "Hi {{first_name}},\n\n[Draft — write the one welcome every new contact in this account \
     receives. Replace this line with your own words before this email can be sent.]\n\n\
     {{brand_name}}"
        .to_string()
}

/// The draft text body. The gateway adds the business name and the first-message STOP footer.
pub fn draft_sms_body() -> String {
    "[Draft] Welcome to {{brand_name}}. Replace this line with your own text.".to_string()
}

/// The draft email subject.
pub fn draft_email_subject() -> &'static str {
    "Welcome to {{brand_name}}"
}

/// A body still carrying the draft marker must never reach a contact.
pub fn is_draft_body(body: &str) -> bool {
    body.contains("[Draft")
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

/// The account's ONE welcome rule, or `None` when this account has never configured one.
pub async fn account_rule(
    db: &PgPool,
    tenant_id: Uuid,
) -> Result<Option<super::super::automation::models::AutomationRule>, sqlx::Error> {
    use crate::automation::models::rule_columns;
    sqlx::query_as::<_, super::super::automation::models::AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules \
          WHERE tenant_id = $1 AND trigger_config->>'account_welcome' = 'true' \
          ORDER BY created_at ASC LIMIT 1"
    ))
    .bind(tenant_id)
    .fetch_optional(db)
    .await
}

/// Mint the account's ONE welcome rule in DRAFT, with both channel templates. Idempotent: an
/// account that already has one gets it back and nothing is written.
pub async fn ensure_account_welcome(
    db: &PgPool,
    tenant_id: Uuid,
) -> Result<super::super::automation::models::AutomationRule, sqlx::Error> {
    if let Some(rule) = account_rule(db, tenant_id).await? {
        return Ok(rule);
    }
    let mut tx = db.begin().await?;
    let email_tpl: Uuid = sqlx::query_scalar(
        "INSERT INTO message_templates (tenant_id, name, channel, subject, body) \
         VALUES ($1, 'Account welcome email', 'email', $2, $3) RETURNING id",
    )
    .bind(tenant_id)
    .bind(draft_email_subject())
    .bind(draft_email_body())
    .fetch_one(&mut *tx)
    .await?;
    let sms_tpl: Uuid = sqlx::query_scalar(
        "INSERT INTO message_templates (tenant_id, name, channel, subject, body) \
         VALUES ($1, 'Account welcome text', 'sms', NULL, $2) RETURNING id",
    )
    .bind(tenant_id)
    .bind(draft_sms_body())
    .fetch_one(&mut *tx)
    .await?;
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO automation_rules \
            (id, tenant_id, name, description, trigger_type, trigger_config, action_type, \
             action_config, is_active) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, false) \
         ON CONFLICT DO NOTHING \
         RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(DEFAULT_NAME)
    .bind(
        "ONE welcome per contact in this account: whichever list they join first, or however they \
         arrive, they get this once. Off until you write the copy and switch it on.",
    )
    .bind(TRIGGER_LABEL)
    .bind(json!({
        "welcome": true,
        "account_welcome": true,
        "channel": "email",
        "delay_seconds": 0,
        "audience": "everyone",
        "list_ids": [],
    }))
    .bind(CHANNEL_EMAIL)
    .bind(json!({
        "template_id": email_tpl.to_string(),
        "email_template_id": email_tpl.to_string(),
        "sms_template_id": sms_tpl.to_string(),
    }))
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    if inserted.is_none() {
        // Another writer minted it between the read and the insert: use theirs, drop ours' copy.
        if let Some(rule) = account_rule(db, tenant_id).await? {
            return Ok(rule);
        }
        return Err(sqlx::Error::RowNotFound);
    }
    account_rule(db, tenant_id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)
}

/// The template row behind a channel of the account welcome: `(template_id, subject, body)`.
async fn channel_template(
    db: &PgPool,
    tenant_id: Uuid,
    action_config: &Value,
    action_type: &str,
) -> Result<(Option<Uuid>, Option<String>, Option<String>), sqlx::Error> {
    let key = if action_type == CHANNEL_SMS {
        "sms_template_id"
    } else {
        "email_template_id"
    };
    let id = action_config
        .get("template_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .or_else(|| {
            action_config
                .get(key)
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok())
        });
    let Some(id) = id else {
        return Ok((None, None, None));
    };
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT subject, body FROM message_templates WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    Ok(match row {
        Some((s, b)) => (Some(id), s, b),
        None => (None, None, None),
    })
}

/// What the welcome screen reads. `exists: false` = this account has no welcome at all yet (the
/// state a brand-new account starts in): the machinery exists, nothing is sent.
pub async fn account_state(db: &PgPool, tenant_id: Uuid) -> Result<Value, sqlx::Error> {
    let gateway = super::super::automation::engine::sms_gateway_ready(db, tenant_id).await;
    let settings = sms_settings(db, tenant_id).await?;
    let sent_this_month = sms_sent_this_month(db, tenant_id).await.unwrap_or(0);
    let base = json!({
        "sms_gateway": gateway,
        "sms_price_cents_per_message": settings.0,
        "sms_monthly_cap_cents": settings.1,
        "sms_sent_this_month": sent_this_month,
        "waits": WAITS.iter().map(|(s, label)| json!({"seconds": s, "label": label})).collect::<Vec<_>>(),
        "quiet_hours": {"start": QUIET_START_HOUR, "end": QUIET_END_HOUR, "tz_default": DEFAULT_TZ},
    });
    let Some(rule) = account_rule(db, tenant_id).await? else {
        let mut out = base;
        let obj = out.as_object_mut().expect("object");
        obj.insert("exists".into(), json!(false));
        obj.insert("rule_id".into(), Value::Null);
        obj.insert("name".into(), json!(DEFAULT_NAME));
        obj.insert("on".into(), json!(false));
        obj.insert("channel".into(), json!("email"));
        obj.insert("delay_seconds".into(), json!(0));
        obj.insert("audience".into(), json!("everyone"));
        obj.insert("list_ids".into(), json!([]));
        obj.insert("subject".into(), json!(draft_email_subject()));
        obj.insert("body".into(), json!(draft_email_body()));
        obj.insert("draft".into(), json!(true));
        return Ok(out);
    };
    let channel = rule
        .trigger_config
        .get("channel")
        .and_then(|v| v.as_str())
        .unwrap_or("email")
        .to_string();
    let action_type = if rule.action_type == CHANNEL_SMS {
        CHANNEL_SMS
    } else {
        CHANNEL_EMAIL
    };
    let (template_id, subject, body) =
        channel_template(db, tenant_id, &rule.action_config, action_type).await?;
    let audience = rule
        .trigger_config
        .get("audience")
        .and_then(|v| v.as_str())
        .unwrap_or("everyone")
        .to_string();
    let list_ids = rule
        .trigger_config
        .get("list_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.to_vec())
        .unwrap_or_default();
    let mut out = base;
    let obj = out.as_object_mut().expect("object");
    obj.insert("exists".into(), json!(true));
    obj.insert("rule_id".into(), json!(rule.id));
    obj.insert("name".into(), json!(rule.name));
    obj.insert("on".into(), json!(rule.is_active));
    obj.insert("channel".into(), json!(channel));
    obj.insert(
        "delay_seconds".into(),
        json!(wait_seconds(&rule.trigger_config)),
    );
    obj.insert("audience".into(), json!(audience));
    obj.insert("list_ids".into(), json!(list_ids));
    let draft = body.as_deref().map(is_draft_body).unwrap_or(true);
    obj.insert("template_id".into(), json!(template_id));
    obj.insert("subject".into(), json!(subject.unwrap_or_default()));
    obj.insert("body".into(), json!(body.unwrap_or_default()));
    obj.insert("draft".into(), json!(draft));
    Ok(out)
}

/// Save the account's ONE welcome. Mints the row (in draft) on first save; every field is optional
/// so the screen sends what it changed.
///
/// Body: `{"on": bool, "channel": "email"|"sms", "delay_seconds": n, "audience": "everyone"|"lists",
/// "list_ids": ["uuid"], "name": "...", "subject": "...", "body": "..."}`.
pub async fn save_account_welcome(
    db: &PgPool,
    tenant_id: Uuid,
    body: &Value,
) -> Result<Value, crate::errors::AppError> {
    use crate::errors::AppError;

    let mut rule = ensure_account_welcome(db, tenant_id).await?;
    let mut cfg = rule.trigger_config.clone();

    let was_on = rule.is_active;
    let mut on = was_on;
    if let Some(v) = body.get("on").and_then(|v| v.as_bool()) {
        on = v;
    }

    // Channel: email or text. Switching keeps BOTH templates, so switching back restores the copy.
    let mut channel = cfg
        .get("channel")
        .and_then(|v| v.as_str())
        .unwrap_or("email")
        .to_string();
    if let Some(v) = body.get("channel").and_then(|v| v.as_str()) {
        if v != "email" && v != "sms" {
            return Err(AppError::Validation("channel must be email or sms".into()));
        }
        channel = v.to_string();
    }
    let action_type = if channel == "sms" {
        CHANNEL_SMS
    } else {
        CHANNEL_EMAIL
    };

    let mut wait = wait_seconds(&cfg);
    if let Some(v) = body.get("delay_seconds").and_then(|v| v.as_i64()) {
        wait = v.clamp(0, 31_536_000);
    }

    let mut audience = cfg
        .get("audience")
        .and_then(|v| v.as_str())
        .unwrap_or("everyone")
        .to_string();
    if let Some(v) = body.get("audience").and_then(|v| v.as_str()) {
        if v != "everyone" && v != "lists" {
            return Err(AppError::Validation(
                "audience must be everyone or lists".into(),
            ));
        }
        audience = v.to_string();
    }
    let mut list_ids: Vec<Uuid> = cfg
        .get("list_ids")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
                .collect()
        })
        .unwrap_or_default();
    if let Some(arr) = body.get("list_ids").and_then(|v| v.as_array()) {
        let mut want = Vec::new();
        for v in arr {
            let id = v
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| AppError::Validation("list_ids must be list ids".into()))?;
            want.push(id);
        }
        if !want.is_empty() {
            // ANOTHER ACCOUNT'S LIST IS NOT A CHOICE (kanban t_*): every id must be this tenant's.
            let owned: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM lists WHERE tenant_id = $1 AND id = ANY($2)",
            )
            .bind(tenant_id)
            .bind(&want)
            .fetch_one(db)
            .await?;
            if owned as usize != want.len() {
                return Err(AppError::Validation(
                    "one of the chosen lists does not exist in this account".into(),
                ));
            }
        }
        list_ids = want;
    }

    let subject_edit = body.get("subject").and_then(|v| v.as_str());
    let body_edit = body.get("body").and_then(|v| v.as_str());
    let name_edit = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut action_config = rule.action_config.clone();
    let template_id = action_config
        .get("template_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    // The wording lands on the template of the channel being saved.
    if subject_edit.is_some() || body_edit.is_some() {
        let (tid, _, _) = channel_template(db, tenant_id, &action_config, action_type).await?;
        let Some(tid) = tid else {
            return Err(AppError::Validation(
                "this account's welcome has no template for that channel".into(),
            ));
        };
        let clean_subject = crate::security::free_text::nul_free(subject_edit.map(str::to_string));
        let clean_body = crate::security::free_text::nul_free(body_edit.map(str::to_string));
        sqlx::query(
            "UPDATE message_templates SET \
                subject = COALESCE($1, subject), \
                body = COALESCE($2, body), \
                updated_at = NOW() \
              WHERE id = $3 AND tenant_id = $4",
        )
        .bind(clean_subject)
        .bind(clean_body)
        .bind(tid)
        .bind(tenant_id)
        .execute(db)
        .await?;
    }
    // `action_config.template_id` follows the chosen channel.
    let active_tpl = channel_template(db, tenant_id, &action_config, action_type)
        .await?
        .0
        .or_else(|| template_id.and_then(|s| Uuid::parse_str(&s).ok()));
    if let Some(id) = active_tpl {
        if let Some(obj) = action_config.as_object_mut() {
            obj.insert("template_id".into(), json!(id));
        }
    }

    // ACTIVATION INSTANT: switching the welcome ON stamps "now", so the backstop scan never
    // welcomes people who arrived while the account had no welcome. Switching it OFF clears it.
    if on && !was_on {
        cfg["activated_at"] = json!(Utc::now().to_rfc3339());
    } else if !on {
        if let Some(obj) = cfg.as_object_mut() {
            obj.remove("activated_at");
        }
    }
    let cfg_obj = cfg.as_object_mut().ok_or_else(|| {
        AppError::Validation("the welcome rule's trigger_config is not an object".into())
    })?;
    cfg_obj.insert(WELCOME_FLAG.into(), json!(true));
    cfg_obj.insert(ACCOUNT_WELCOME_FLAG.into(), json!(true));
    cfg_obj.insert("channel".into(), json!(channel));
    cfg_obj.insert("delay_seconds".into(), json!(wait));
    cfg_obj.insert("audience".into(), json!(audience));
    cfg_obj.insert(
        "list_ids".into(),
        json!(list_ids.iter().map(|id| id.to_string()).collect::<Vec<_>>()),
    );
    cfg_obj.remove("delay_minutes");

    let name = name_edit
        .map(|n| crate::security::free_text::single_line(n, "Name", 255))
        .transpose()?
        .unwrap_or_else(|| rule.name.clone());

    sqlx::query(
        "UPDATE automation_rules SET \
            name = $1, is_active = $2, action_type = $3, \
            trigger_config = $4, action_config = $5, updated_at = NOW() \
          WHERE id = $6 AND tenant_id = $7",
    )
    .bind(&name)
    .bind(on)
    .bind(action_type)
    .bind(&cfg)
    .bind(&action_config)
    .bind(rule.id)
    .bind(tenant_id)
    .execute(db)
    .await?;
    rule.name = name;
    rule.is_active = on;
    rule.action_type = action_type.to_string();
    rule.trigger_config = cfg;
    rule.action_config = action_config;

    account_state(db, tenant_id)
        .await
        .map_err(AppError::Database)
}

/// The audience question: does this contact qualify for the account's welcome?
async fn in_audience(
    db: &PgPool,
    rule: &super::super::automation::models::AutomationRule,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> bool {
    let mode = rule
        .trigger_config
        .get("audience")
        .and_then(|v| v.as_str())
        .unwrap_or("everyone");
    if mode != "lists" {
        return true;
    }
    let ids: Vec<Uuid> = rule
        .trigger_config
        .get("list_ids")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        // "Only certain lists" with none chosen: nobody qualifies.
        return false;
    }
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM list_members \
                        WHERE tenant_id = $1 AND contact_id = $2 AND list_id = ANY($3))",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(&ids)
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

/// THE ONE WELCOME SEND. Gates first, then `fire_rule` (which claims the ledger and queues).
///
/// Returns `true` when a welcome was queued (or was already claimed by a racing caller).
async fn try_welcome(
    db: &PgPool,
    rule: &super::super::automation::models::AutomationRule,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> bool {
    if !rule.is_active || !is_account_welcome(rule) {
        return false;
    }
    // THE CONTACT MUST HAVE ARRIVED AFTER THE WELCOME WAS TURNED ON. A welcome switched on today
    // is for people who arrive from now on — never a blast at the address book.
    let contact: Option<(DateTime<Utc>, Option<String>, Option<String>, bool)> = sqlx::query_as(
        "SELECT created_at, NULLIF(trim(email), ''), NULLIF(trim(phone), ''), sms_opt_in \
           FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let Some((created_at, email, phone, sms_opt_in)) = contact else {
        return false;
    };
    if let Some(activated) = rule
        .trigger_config
        .get("activated_at")
        .and_then(|v| v.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc))
    {
        if created_at < activated {
            return false;
        }
    }
    if !in_audience(db, rule, tenant_id, contact_id).await {
        return false;
    }
    // A DRAFT IS NEVER SENT. The template's own body decides, not a flag.
    let mut rule = rule.clone();
    let (_, subject, body) =
        channel_template(db, tenant_id, &rule.action_config, &rule.action_type)
            .await
            .unwrap_or((None, None, None));
    let body_text = body.unwrap_or_default();
    if body_text.trim().is_empty() || is_draft_body(&body_text) {
        tracing::info!(contact = %contact_id, "account welcome not sent: the copy is still a draft");
        return false;
    }
    if rule.action_type == CHANNEL_EMAIL {
        if email.is_none() {
            return false;
        }
        if subject.unwrap_or_default().trim().is_empty() {
            return false;
        }
    } else {
        // THE TEXT WELCOME'S TWO GATES: a recorded opt-in, and the contact's morning. No opt-in =
        // nothing queued and NO ledger claim, so a later join after they opt in can still text them.
        if phone.is_none() || !sms_opt_in {
            tracing::info!(contact = %contact_id, "welcome text not queued: no number or no recorded SMS opt-in");
            return false;
        }
        let now = Utc::now();
        let timezone = sqlx::query_scalar::<_, Option<String>>(
            "SELECT NULLIF(trim(timezone), '') FROM contacts WHERE id = $1 AND tenant_id = $2",
        )
        .bind(contact_id)
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .flatten();
        let tz = match timezone.as_deref() {
            Some(t) => t.to_string(),
            None => workspace_tz(db, tenant_id).await,
        };
        let allowed = next_allowed_instant(now, &tz);
        let due = now + Duration::seconds(wait_seconds(&rule.trigger_config));
        if due < allowed {
            let remaining = allowed - now;
            let whole = remaining.num_seconds();
            let deferred = if remaining > Duration::seconds(whole) {
                whole + 1
            } else {
                whole
            }
            .max(0);
            if let Value::Object(cfg) = &mut rule.trigger_config {
                cfg.insert("delay_seconds".into(), json!(deferred));
                cfg.insert("deferred_for_quiet_hours".into(), json!(true));
                cfg.insert("deferred_until".into(), json!(allowed.to_rfc3339()));
                cfg.insert(
                    "condition".into(),
                    json!({
                        "type": "timeout",
                        "deferred_for_quiet_hours": true,
                        "deferred_until": allowed.to_rfc3339(),
                    }),
                );
            }
        }
    }
    match crate::automation::engine::fire_rule(db, &rule, tenant_id, "contact", contact_id, false)
        .await
    {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!(rule = %rule.id, contact = %contact_id, error = %e,
                "account welcome could not be queued");
            false
        }
    }
}

/// The account's welcome rule, if active — shared by the three arrival paths.
async fn active_account_rule(
    db: &PgPool,
    tenant_id: Uuid,
) -> Option<super::super::automation::models::AutomationRule> {
    account_rule(db, tenant_id)
        .await
        .ok()
        .flatten()
        .filter(|r| r.is_active && is_account_welcome(r))
}

/// A contact ARRIVED in this account (any door that reports `contact_created`). Fire the one
/// welcome if the account has one switched on.
pub async fn on_contact_arrived(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) {
    if let Some(rule) = active_account_rule(db, tenant_id).await {
        try_welcome(db, &rule, tenant_id, contact_id).await;
    }
}

/// A contact JOINED a list. Does not matter which list, or how many: the ledger decides.
pub async fn on_list_joined(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) {
    if let Some(rule) = active_account_rule(db, tenant_id).await {
        try_welcome(db, &rule, tenant_id, contact_id).await;
    }
}

const SCAN_EMAIL_EVERYONE: &str = "SELECT c.id FROM contacts c \
     WHERE c.tenant_id = $1 AND c.created_at >= $2 \
       AND NULLIF(trim(c.email), '') IS NOT NULL \
       AND NOT EXISTS (SELECT 1 FROM contact_welcomes w \
                        WHERE w.tenant_id = c.tenant_id AND w.contact_id = c.id) \
     ORDER BY c.created_at ASC LIMIT 200";
const SCAN_EMAIL_LISTS: &str = "SELECT c.id FROM contacts c \
     WHERE c.tenant_id = $1 AND c.created_at >= $2 \
       AND NULLIF(trim(c.email), '') IS NOT NULL \
       AND NOT EXISTS (SELECT 1 FROM contact_welcomes w \
                        WHERE w.tenant_id = c.tenant_id AND w.contact_id = c.id) \
       AND EXISTS (SELECT 1 FROM list_members lm \
                    WHERE lm.tenant_id = c.tenant_id AND lm.contact_id = c.id \
                      AND lm.list_id = ANY($3)) \
     ORDER BY c.created_at ASC LIMIT 200";
const SCAN_SMS_EVERYONE: &str = "SELECT c.id FROM contacts c \
     WHERE c.tenant_id = $1 AND c.created_at >= $2 \
       AND NULLIF(trim(c.phone), '') IS NOT NULL AND c.sms_opt_in \
       AND NOT EXISTS (SELECT 1 FROM contact_welcomes w \
                        WHERE w.tenant_id = c.tenant_id AND w.contact_id = c.id) \
     ORDER BY c.created_at ASC LIMIT 200";
const SCAN_SMS_LISTS: &str = "SELECT c.id FROM contacts c \
     WHERE c.tenant_id = $1 AND c.created_at >= $2 \
       AND NULLIF(trim(c.phone), '') IS NOT NULL AND c.sms_opt_in \
       AND NOT EXISTS (SELECT 1 FROM contact_welcomes w \
                        WHERE w.tenant_id = c.tenant_id AND w.contact_id = c.id) \
       AND EXISTS (SELECT 1 FROM list_members lm \
                    WHERE lm.tenant_id = c.tenant_id AND lm.contact_id = c.id \
                      AND lm.list_id = ANY($3)) \
     ORDER BY c.created_at ASC LIMIT 200";

/// The one-minute backstop: a contact that arrived through a writer which reports neither
/// `contact_created` nor a list join still gets the account's one welcome. Bounded per pass.
pub async fn run_welcome_scan(db: &PgPool) {
    use crate::automation::models::rule_columns;
    let rules: Vec<super::super::automation::models::AutomationRule> =
        match sqlx::query_as(concat!(
            "SELECT ",
            rule_columns!(),
            " FROM automation_rules \
              WHERE trigger_config->>'account_welcome' = 'true' AND is_active IS NOT FALSE"
        ))
        .fetch_all(db)
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "welcome scan: could not load account welcome rules");
                return;
            }
        };
    for rule in rules {
        let activated: DateTime<Utc> = rule
            .trigger_config
            .get("activated_at")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or(rule.updated_at);
        let mode = rule
            .trigger_config
            .get("audience")
            .and_then(|v| v.as_str())
            .unwrap_or("everyone")
            .to_string();
        let ids: Vec<Uuid> = rule
            .trigger_config
            .get("list_ids")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
                    .collect()
            })
            .unwrap_or_default();
        // Four LITERAL statements (gate rule 5d: a query is never built at run time). Only contacts
        // that can actually RECEIVE are candidates, so a contact with no address is not re-selected
        // every minute forever.
        let sms = rule.action_type == CHANNEL_SMS;
        let lists = mode == "lists";
        let candidates: Vec<(Uuid,)> = match (sms, lists) {
            (false, false) => {
                sqlx::query_as(SCAN_EMAIL_EVERYONE)
                    .bind(rule.tenant_id)
                    .bind(activated)
                    .fetch_all(db)
                    .await
            }
            (false, true) => {
                sqlx::query_as(SCAN_EMAIL_LISTS)
                    .bind(rule.tenant_id)
                    .bind(activated)
                    .bind(&ids)
                    .fetch_all(db)
                    .await
            }
            (true, false) => {
                sqlx::query_as(SCAN_SMS_EVERYONE)
                    .bind(rule.tenant_id)
                    .bind(activated)
                    .fetch_all(db)
                    .await
            }
            (true, true) => {
                sqlx::query_as(SCAN_SMS_LISTS)
                    .bind(rule.tenant_id)
                    .bind(activated)
                    .bind(&ids)
                    .fetch_all(db)
                    .await
            }
        }
        .unwrap_or_else(|e| {
            tracing::warn!(rule = %rule.id, error = %e, "welcome scan: candidate query failed");
            Vec::new()
        });
        for (contact_id,) in candidates {
            try_welcome(db, &rule, rule.tenant_id, contact_id).await;
        }
    }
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

    #[test]
    fn draft_bodies_are_recognised() {
        assert!(is_draft_body(&draft_email_body()));
        assert!(is_draft_body(&draft_sms_body()));
        assert!(!is_draft_body("Hi {{first_name}}, welcome aboard."));
    }
}
