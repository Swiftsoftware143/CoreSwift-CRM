use super::models::AutomationRule;
use crate::errors::AppError;
use sqlx::PgPool;
use uuid::Uuid;

pub async fn execute_action(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), AppError> {
    execute_action_inner(db, rule, tenant_id, entity_type, entity_id, false).await
}

/// The message-cap release path (kanban t_3381e438): the room was already reserved when the held
/// message was released, so the send must not count it a second time.
pub async fn execute_action_reserved(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), AppError> {
    execute_action_inner(db, rule, tenant_id, entity_type, entity_id, true).await
}

async fn execute_action_inner(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    cap_reserved: bool,
) -> Result<(), AppError> {
    match rule.action_type.as_str() {
        "AddTag" => exec_add_tag(db, rule, tenant_id, entity_type, entity_id).await,
        "RemoveTag" => exec_remove_tag(db, rule, entity_type, entity_id).await,
        "MovePipeline" | "pipeline.move" => {
            exec_move_pipeline(db, rule, tenant_id, entity_id).await
        }
        "AddToList" => exec_add_to_list(db, rule, tenant_id, entity_id).await,
        "RemoveFromList" => exec_remove_from_list(db, rule, entity_id).await,
        "Webhook" => exec_webhook(db, rule, tenant_id, entity_type, entity_id).await,
        "NotifyUser" => exec_notify(db, rule, tenant_id).await,
        "send_email" => {
            exec_send_email(db, rule, tenant_id, entity_type, entity_id, cap_reserved).await
        }
        "send_sms" => {
            exec_send_sms(db, rule, tenant_id, entity_type, entity_id, cap_reserved).await
        }
        // kanban t_1064fdee (Card 19): send the booking link for the calendar the rule names, by ID.
        // The calendar is read at SEND time, so a renamed calendar keeps working and a switched-off
        // or deleted one PARKS the automation with a reason instead of mailing a dead link.
        "SendCalendarLink" | "send_calendar_link" => {
            exec_send_calendar_link(db, rule, tenant_id, entity_type, entity_id, cap_reserved).await
        }
        // CARD 19 REMAINDER (kanban t_506b5608): put a contact on the waiting list of the calendar
        // the rule names (action_config.calendar_id), so the next freed time tells them.
        "AddToWaitingList" | "add_to_waiting_list" => {
            exec_add_to_waiting_list(db, rule, tenant_id, entity_type, entity_id).await
        }
        "scoring.update" => exec_scoring_update(db, rule, tenant_id, entity_id).await,
        // 1. LINK-TAGGING ENGINE (kanban t_30de16b1): a rule can enter or stop ANOTHER automation
        // for the same contact. The re-entry ledger in engine::start_automation prevents a
        // click -> automation -> tag -> automation cycle from spinning.
        "StartAutomation" | "start_automation" => {
            exec_start_automation(db, rule, tenant_id, entity_type, entity_id).await
        }
        "StopAutomation" | "stop_automation" => {
            exec_stop_automation(db, rule, tenant_id, entity_type, entity_id).await
        }
        // 1. HAND THE WORK TO A PERSON (kanban t_95b5125d). Before this, the only actions were
        // notifications and messages: a hot lead could be announced and still owe nobody anything.
        // This writes a real task through the ONE task writer, with an assignee and a due date.
        "CreateTask" | "create_task" => {
            exec_create_task(db, rule, tenant_id, entity_type, entity_id).await
        }
        // MILESTONE PLAYBOOKS (audit gap 12.8): the step decides at send time what it is and whether
        // it still applies, then comes back through `send_email` / `send_sms` above.
        "MilestoneStep" => {
            Box::pin(crate::milestones::service::run_step(db, rule, tenant_id)).await
        }
        _ => Ok(()),
    }
}

/// Action `SendCalendarLink` (kanban t_1064fdee, Card 19): the calendar is required; the message
/// goes out on the channel the rule chose (email unless `action_config.channel = "sms"`).
async fn exec_send_calendar_link(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    cap_reserved: bool,
) -> Result<(), AppError> {
    if super::calendar_link::named_calendar(rule).is_none() {
        return Err(AppError::Validation(
            "This automation sends a booking link but names no calendar. Pick one in the calendar \
             list."
                .into(),
        ));
    }
    let channel = rule
        .action_config
        .get("channel")
        .and_then(|v| v.as_str())
        .unwrap_or("email");
    if channel == "sms" {
        exec_send_sms(db, rule, tenant_id, entity_type, entity_id, cap_reserved).await
    } else {
        exec_send_email(db, rule, tenant_id, entity_type, entity_id, cap_reserved).await
    }
}

/// Action `AddToWaitingList` (kanban t_506b5608, Card 19): put this contact on the waiting list of
/// the calendar the rule names. One row per person: a second run is a no-op, never a duplicate.
async fn exec_add_to_waiting_list(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), AppError> {
    let Some(cid) = super::calendar_link::named_calendar(rule) else {
        return Err(AppError::Validation(
            "This automation adds to a waiting list but names no calendar. Pick one in the calendar \
             list."
                .into(),
        ));
    };
    match super::calendar_link::resolve(db, tenant_id, cid).await? {
        super::calendar_link::CalendarState::Usable(cal) => {
            if entity_type != "contact" {
                return Ok(());
            }
            let row: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
                "SELECT NULLIF(trim(concat_ws(' ', first_name, last_name)), ''), \
                        NULLIF(trim(email), ''), NULLIF(trim(phone), '') \
                   FROM contacts WHERE id = $1 AND tenant_id = $2",
            )
            .bind(entity_id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?;
            let Some((name, email, phone)) = row else {
                return Ok(());
            };
            let Some(email) = email else {
                return Ok(());
            };
            let name = name.unwrap_or_else(|| email.clone());
            sqlx::query(
                "INSERT INTO booking_waiting_list (tenant_id, calendar_id, name, email, phone) \
                 SELECT $1, $2, $3, $4, $5 \
                  WHERE NOT EXISTS (SELECT 1 FROM booking_waiting_list \
                                     WHERE tenant_id = $1 AND calendar_id = $2 \
                                       AND lower(email) = lower($4) AND status = 'waiting')",
            )
            .bind(tenant_id)
            .bind(cal.id)
            .bind(&name)
            .bind(&email)
            .bind(&phone)
            .execute(db)
            .await?;
            Ok(())
        }
        super::calendar_link::CalendarState::Off(cal) => {
            super::calendar_link::park_rule(
                db,
                rule,
                tenant_id,
                &format!(
                    "The calendar \"{}\" this automation adds to the waiting list for is switched \
                     off, so nobody was added.",
                    cal.name
                ),
            )
            .await;
            Ok(())
        }
        super::calendar_link::CalendarState::Gone => {
            super::calendar_link::park_rule(
                db,
                rule,
                tenant_id,
                "The calendar this automation adds to the waiting list for was deleted, so nobody \
                 was added.",
            )
            .await;
            Ok(())
        }
    }
}

async fn exec_add_tag(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), AppError> {
    let tid_str = rule
        .action_config
        .get("tag_id")
        .and_then(|v| v.as_str())
        .ok_or(AppError::Validation("Missing tag_id".into()))?;
    let tag_id =
        Uuid::parse_str(tid_str).map_err(|_| AppError::Validation("Invalid tag_id".into()))?;
    // `tag_assignments.entity_type` is varchar(50); the dropped `::entity_type` cast named a type
    // that does not exist (42704), and the caller swallows the error, so AddTag silently did nothing.
    // `EXISTS` returns a real BOOL. The previous shape (`SELECT COUNT(*) ... .unwrap_or(0) > 0`)
    // decoded INT8 into the binding's integer type, which sqlx refuses (`INT8` is not compatible
    // with `INT4`), so the decode error was swallowed by `unwrap_or` and the guard answered `false`
    // on EVERY call: the INSERT below then tripped tag_assignments' unique constraint and that
    // error was dropped by the caller (`let _ =` in engine.rs). Failures must not read as
    // "not assigned" either, hence `?` instead of a default.
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tag_assignments WHERE tag_id=$1 AND entity_type=$2 AND entity_id=$3 AND tenant_id=$4)").bind(tag_id).bind(entity_type).bind(entity_id).bind(tenant_id).fetch_one(db).await?;
    if exists {
        // Idempotent no-op, but not invisible: without this line a skipped AddTag and a failed one
        // leave identical rows and no trace. Enable with RUST_LOG=info,crm_swift::automation=debug.
        tracing::debug!(rule = %rule.id, tag = %tag_id, entity = %entity_id, "AddTag skipped: tag already assigned");
        return Ok(());
    }
    // DELIBERATELY NO TAG FAN-OUT (kanban t_56dddec2). This is the `AddTag` rule ACTION: it runs
    // INSIDE the tag/event evaluator, on a rule whose trigger has already fired. Calling
    // `fire_tag_trigger` here would re-enter that evaluator, so a `TagAdded` rule whose action is
    // AddTag would chain. The tag triggers are fired by the surfaces a CALLER asked for — the full
    // rule (fire/no-fire) is documented on `crate::automation::engine::fire_tag_trigger`.
    sqlx::query("INSERT INTO tag_assignments(id,tag_id,entity_type,entity_id,tenant_id) VALUES($1,$2,$3,$4,$5)").bind(Uuid::new_v4()).bind(tag_id).bind(entity_type).bind(entity_id).bind(tenant_id).execute(db).await?;
    // A CAMPAIGN ENROLMENT IS NOT THE AUTOMATION EVALUATOR (kanban t_e4e903cf). The no-fan-out rule
    // above exists so a TagAdded -> AddTag rule cannot chain; enrolling a contact writes one
    // `email_campaign_enrollments` row and re-enters nothing, so a tag applied by a rule still starts
    // the sequences that tag names.
    if let Err(e) =
        crate::campaigns::enrol::enrol_for_tag(db, tenant_id, entity_type, entity_id, tag_id).await
    {
        tracing::error!(tenant = %tenant_id, tag = %tag_id, error = %e,
            "a rule's AddTag could not enrol the contact into its campaigns");
    }
    // A tag can be the ONLY thing that decides list membership, so the dynamic lists are refreshed
    // here — otherwise a "self-maintaining" list waits for somebody to press Evaluate (2026-11-21).
    // Boxed because this is one edge of a real cycle: an action adds a tag -> the lists are re-evaluated ->
    // a membership change fires a list automation -> that action can add a tag again. The compiler cannot
    // size that future (E0733, measured 2026-11-25 once the evaluator began announcing its own changes).
    Box::pin(crate::lists::evaluator::refresh_dynamic_lists(
        db, tenant_id,
    ))
    .await;
    Ok(())
}

async fn exec_remove_tag(
    db: &PgPool,
    rule: &AutomationRule,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), AppError> {
    let tid_str = rule
        .action_config
        .get("tag_id")
        .and_then(|v| v.as_str())
        .ok_or(AppError::Validation("Missing tag_id".into()))?;
    let tag_id =
        Uuid::parse_str(tid_str).map_err(|_| AppError::Validation("Invalid tag_id".into()))?;
    // DELIBERATELY NO TAG FAN-OUT — same rule as `exec_add_tag` above: this is the `RemoveTag`
    // rule ACTION and firing `TagRemoved` from inside the evaluator would re-enter it
    // (kanban t_56dddec2).
    sqlx::query("DELETE FROM tag_assignments WHERE tag_id=$1 AND entity_type=$2 AND entity_id=$3")
        .bind(tag_id)
        .bind(entity_type)
        .bind(entity_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Action `StartAutomation` / `start_automation`: enter the rule named by
/// `action_config.rule_id` (alias `automation_id`) for this contact. Re-entry is governed by the
/// TARGET rule's own allow_reentry flag and the automation_entries ledger.
async fn exec_start_automation(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), AppError> {
    if entity_type != "contact" {
        tracing::info!(rule = %rule.id, entity_type, "StartAutomation needs a contact subject");
        return Ok(());
    }
    let rid = rule
        .action_config
        .get("rule_id")
        .or_else(|| rule.action_config.get("automation_id"))
        .and_then(|v| v.as_str())
        .ok_or(AppError::Validation("Missing rule_id".into()))?;
    let target =
        Uuid::parse_str(rid).map_err(|_| AppError::Validation("Invalid rule_id".into()))?;
    if target == rule.id {
        tracing::info!(rule = %rule.id, "StartAutomation refused to enter itself");
        return Ok(());
    }
    super::engine::start_automation(db, tenant_id, target, entity_id, None, "action").await?;
    Ok(())
}

/// Action `StopAutomation` / `stop_automation`: cancel waiting steps and close the entry for the
/// rule named by `action_config.rule_id` (alias `automation_id`).
async fn exec_stop_automation(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), AppError> {
    if entity_type != "contact" {
        return Ok(());
    }
    let rid = rule
        .action_config
        .get("rule_id")
        .or_else(|| rule.action_config.get("automation_id"))
        .and_then(|v| v.as_str())
        .ok_or(AppError::Validation("Missing rule_id".into()))?;
    let target =
        Uuid::parse_str(rid).map_err(|_| AppError::Validation("Invalid rule_id".into()))?;
    super::engine::stop_automation(db, tenant_id, target, entity_id).await?;
    Ok(())
}

async fn exec_move_pipeline(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_id: Uuid,
) -> Result<(), AppError> {
    let sid_str = rule
        .action_config
        .get("stage_id")
        .and_then(|v| v.as_str())
        .ok_or(AppError::Validation("Missing stage_id".into()))?;
    let stage_id =
        Uuid::parse_str(sid_str).map_err(|_| AppError::Validation("Invalid stage_id".into()))?;
    let r = sqlx::query(
        "UPDATE opportunities SET stage_id=$1, updated_at=NOW() WHERE id=$2 AND tenant_id=$3",
    )
    .bind(stage_id)
    .bind(entity_id)
    .bind(tenant_id)
    .execute(db)
    .await?;
    if r.rows_affected() > 0 {
        sqlx::query(
            "INSERT INTO opportunity_stage_history(id,opportunity_id,to_stage_id) VALUES($1,$2,$3)",
        )
        .bind(Uuid::new_v4())
        .bind(entity_id)
        .bind(stage_id)
        .execute(db)
        .await?;
    }
    Ok(())
}

async fn exec_add_to_list(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_id: Uuid,
) -> Result<(), AppError> {
    let lid_str = rule
        .action_config
        .get("list_id")
        .and_then(|v| v.as_str())
        .ok_or(AppError::Validation("Missing list_id".into()))?;
    let list_id =
        Uuid::parse_str(lid_str).map_err(|_| AppError::Validation("Invalid list_id".into()))?;
    sqlx::query("INSERT INTO list_members(id,list_id,contact_id,tenant_id,added_manually) VALUES($1,$2,$3,$4,false) ON CONFLICT DO NOTHING")
        .bind(Uuid::new_v4()).bind(list_id).bind(entity_id).bind(tenant_id).execute(db).await?;
    Ok(())
}

async fn exec_remove_from_list(
    db: &PgPool,
    rule: &AutomationRule,
    entity_id: Uuid,
) -> Result<(), AppError> {
    let lid_str = rule
        .action_config
        .get("list_id")
        .and_then(|v| v.as_str())
        .ok_or(AppError::Validation("Missing list_id".into()))?;
    let list_id =
        Uuid::parse_str(lid_str).map_err(|_| AppError::Validation("Invalid list_id".into()))?;
    sqlx::query("DELETE FROM list_members WHERE list_id=$1 AND contact_id=$2")
        .bind(list_id)
        .bind(entity_id)
        .execute(db)
        .await?;
    Ok(())
}

async fn exec_webhook(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), AppError> {
    let url = rule
        .action_config
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or(AppError::Validation("Missing webhook url".into()))?;

    // Look up contact info for the payload
    let contact_info: Option<(String, Option<String>, Option<String>)> = sqlx::query_as::<_, (String, Option<String>, Option<String>)>(
        "SELECT CONCAT(first_name, ' ', last_name), email, phone FROM contacts WHERE id=$1 AND tenant_id=$2"
    )
    .bind(entity_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .unwrap_or(None);

    let (contact_name, contact_email, contact_phone) =
        contact_info.unwrap_or_else(|| ("Unknown".into(), None, None));

    let payload = serde_json::json!({
        "event": rule.trigger_type,
        "tenant_id": tenant_id,
        "entity_type": entity_type,
        "entity_id": entity_id,
        "contact_name": contact_name,
        "contact_email": contact_email,
        "contact_phone": contact_phone,
        "rule_id": rule.id,
        "rule_name": rule.name,
        "timestamp": chrono::Utc::now(),
    });

    // S7: this URL is TENANT-SUPPLIED (`automation_rules.action_config->>url`). It goes through the
    // one SSRF-safe client — https only, every resolved address checked and pinned, redirects off —
    // so a rule cannot turn the app into a probe of the loopback network or the cloud metadata
    // service. A refusal is logged and the fire is skipped, exactly as a failed delivery was before:
    // an automation must never fail the customer request that triggered it.
    let (url, client) =
        match crate::security::ssrf::pinned_client(url, std::time::Duration::from_secs(10)).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(
                    rule = %rule.id, url = %url, error = %e,
                    "Webhook refused by the outbound guard; nothing was dialled"
                );
                return Ok(());
            }
        };

    let headers: std::collections::HashMap<String, String> = rule
        .action_config
        .get("headers")
        .and_then(|h| serde_json::from_value(h.clone()).ok())
        .unwrap_or_default();

    let mut req = client.post(url.clone()).json(&payload);
    for (k, v) in &headers {
        req = req.header(k.as_str(), v.as_str());
    }

    match req.send().await {
        Ok(resp) => {
            tracing::info!(rule = %rule.id, url = %url, status = %resp.status(), "Webhook delivered");
        }
        Err(e) => {
            tracing::warn!(rule = %rule.id, url = %url, error = %e, "Webhook delivery failed");
        }
    }

    // Update execution tracking
    let _ = sqlx::query(
        "UPDATE automation_rules SET execution_count = execution_count + 1, last_executed_at = NOW() WHERE id = $1"
    ).bind(rule.id).execute(db).await;

    Ok(())
}

async fn exec_notify(db: &PgPool, rule: &AutomationRule, tenant_id: Uuid) -> Result<(), AppError> {
    let user_id_str = rule.action_config.get("user_id").and_then(|v| v.as_str());
    let message = rule
        .action_config
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("Automation triggered");

    if let Some(uid_str) = user_id_str {
        if let Ok(user_id) = Uuid::parse_str(uid_str) {
            // notifications.title is NOT NULL with no default: the rule's own label if it carries
            // one, else the first 255 characters of its own message (t_ed3c2591).
            let title = crate::notifications::title::resolve(
                rule.action_config.get("title").and_then(|v| v.as_str()),
                rule.action_config.get("subject").and_then(|v| v.as_str()),
                message,
            );
            if let Err(e) = sqlx::query(
                "INSERT INTO notifications(id, tenant_id, user_id, title, message) \
                 VALUES($1, $2, $3, $4, $5)",
            )
            .bind(Uuid::new_v4())
            .bind(tenant_id)
            .bind(user_id)
            .bind(title)
            .bind(message)
            .execute(db)
            .await
            {
                tracing::error!(tenant = %tenant_id, user = %user_id, rule = %rule.id, error = %e, "NotifyUser notification not written");
            }
        }
    }

    Ok(())
}

/// The merge fields an AUTOMATION email can fill from the record it fired for.
///
/// The template editor advertises the server's own list (`GET /api/email-templates/merge-fields`),
/// so this must fill that same vocabulary or the screen would promise tokens that arrive as literal
/// braces. What an automation knows is the CONTACT it fired for plus the workspace's brand — there is
/// no plan, token or password in an automation, and those stay unresolved on purpose (a credential
/// placeholder that cannot be filled refuses the send in `exec_send_email`).
async fn merge_vars(
    db: &PgPool,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    to: &str,
) -> serde_json::Value {
    let contact: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = if entity_type == "contact" {
        sqlx::query_as(
            "SELECT first_name, last_name, email, company FROM contacts \
                  WHERE id=$1 AND tenant_id=$2",
        )
        .bind(entity_id)
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
    } else {
        None
    };
    let (first, last, email, company) = contact.unwrap_or((None, None, None, None));
    let first = first.unwrap_or_default();
    let last = last.unwrap_or_default();
    let name = format!("{} {}", first, last).trim().to_string();
    let email = email
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| to.to_string());
    let account_name: Option<String> = sqlx::query_scalar("SELECT name FROM tenants WHERE id=$1")
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
    let brand = crate::branding::load(db, tenant_id).await;
    let logo_url = brand
        .as_ref()
        .and_then(|b| b.resolve_logo_url(crate::email::APP_URL))
        .unwrap_or_default();
    serde_json::json!({
        "name": name,
        "first_name": first,
        "last_name": last,
        "email": email,
        "company": company.unwrap_or_default(),
        "account_name": account_name.unwrap_or_default(),
        "app_name": "CoreSwift CRM",
        "app_url": crate::email::APP_URL,
        "brand_name": brand.as_ref().map(|b| b.brand_name.clone()).unwrap_or_default(),
        "logo_url": logo_url,
    })
}

/// Which role a queued step plays in a preset sequence (kanban t_7b2f3629): `review`,
/// `review_reminder` or `referral`. `None` for a plain single-action rule.
///
/// The review-request / referral-request master presets carry no `role` on their steps, so their
/// automation_type answers for them.
fn step_role(rule: &AutomationRule) -> Option<String> {
    if let Some(t) = rule.automation_type.as_deref() {
        if t == "review-request" {
            return Some("review".to_string());
        }
        if t == "referral-request" {
            return Some("referral".to_string());
        }
    }
    let idx = rule
        .action_config
        .get("step_index")
        .and_then(|v| v.as_u64())? as usize;
    rule.preset_snapshot
        .as_ref()?
        .get("steps")?
        .as_array()?
        .get(idx)?
        .get("role")?
        .as_str()
        .map(str::to_string)
}

/// The referral tokens for ONE contact at send time (kanban t_7b2f3629).
///
/// * `contact.referral_link` / `referral_link` — the customer's own personal link.
/// * `referral_reward` — ONLY in the referral step of an automation (never in a review message):
///   the plain-English sentence naming the IncentiveSwift campaign the workspace chose as the
///   reward. With no connected IncentiveSwift account or no campaign chosen the key is absent, the
///   message still sends, and the referral request works without a reward.
async fn referral_vars(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> serde_json::Map<String, serde_json::Value> {
    let mut extra = serde_json::Map::new();
    if entity_type != "contact" {
        return extra;
    }
    if let Some(url) = crate::referrals::service::link_url_for_soft(db, tenant_id, entity_id).await
    {
        extra.insert(
            "contact.referral_link".to_string(),
            serde_json::json!(url.clone()),
        );
        extra.insert("referral_link".to_string(), serde_json::json!(url));
    }
    if step_role(rule).as_deref() == Some("referral") {
        if let Ok(s) = crate::referrals::service::settings(db, tenant_id).await {
            if s.has_reward() {
                let name = s
                    .campaign_name
                    .clone()
                    .unwrap_or_else(|| "an IncentiveSwift reward".to_string());
                let when = if s.reward_trigger == "books" {
                    "books"
                } else {
                    "buys"
                };
                let mut line =
                    format!("As a thank you, when the person you refer {when} you earn: {name}.");
                if let Some(u) = s.campaign_url.as_deref().filter(|u| !u.trim().is_empty()) {
                    line.push_str(&format!(" {u}"));
                }
                extra.insert("referral_reward".to_string(), serde_json::json!(line));
            }
        }
    }
    extra
}

/// Execute send_email action — sends an email via the comms provider
async fn exec_send_email(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    cap_reserved: bool,
) -> Result<(), AppError> {
    let template_id = rule
        .action_config
        .get("template_id")
        .and_then(|v| v.as_str());

    // Get contact email
    let contact_email: Option<String> = if entity_type == "contact" {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT email FROM contacts WHERE id=$1 AND tenant_id=$2",
        )
        .bind(entity_id)
        .bind(tenant_id)
        .fetch_optional(db)
        .await?
        .flatten()
    } else {
        None
    };

    let to = rule
        .action_config
        .get("to")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or(contact_email)
        .ok_or_else(|| AppError::Validation("No recipient email available".into()))?;

    // ── THE TEMPLATE'S OWN SUBJECT AND BODY, RENDERED FOR THIS CONTACT (measured 2026-12-05) ──────
    // Two defects lived here, both visible to a customer:
    //   * only the template's BODY was loaded, so a rule that named a template mailed the rule's
    //     placeholder subject `Automated Message` and threw the template's subject away;
    //   * nothing substituted merge fields, so an operator's `Hi {{name}}` reached the recipient as
    //     the literal text `Hi {{name}}` — the registry lane (`email::send_template_email`) renders,
    //     warns on unresolved fields and refuses a literal credential placeholder, and this lane
    //     did none of it.
    // The fields an automation can know are the contact it fired for plus the workspace's brand, so
    // the same `{{name}}` / `{{first_name}}` / `{{brand_name}}` vocabulary the template editor
    // advertises is what gets filled here.
    let configured_subject = rule
        .action_config
        .get("subject")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let body = rule
        .action_config
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let (template_subject, template_body) = if body.is_empty() {
        match template_id {
            Some(tid) => {
                let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
                    "SELECT subject, body FROM message_templates WHERE id=$1 AND tenant_id=$2",
                )
                .bind(Uuid::parse_str(tid).unwrap_or(Uuid::nil()))
                .bind(tenant_id)
                .fetch_optional(db)
                .await?;
                match row {
                    Some((subj, b)) => (
                        subj.filter(|s| !s.trim().is_empty()),
                        b.filter(|b| !b.trim().is_empty()),
                    ),
                    None => (None, None),
                }
            }
            None => (None, None),
        }
    } else {
        (None, None)
    };

    let raw_subject = if !configured_subject.trim().is_empty() {
        configured_subject.to_string()
    } else {
        template_subject.unwrap_or_else(|| "Automated Message".to_string())
    };
    let raw_body = if !body.is_empty() {
        body.to_string()
    } else {
        template_body.unwrap_or_else(|| "Automated message".to_string())
    };

    let vars = merge_vars(db, tenant_id, entity_type, entity_id, &to).await;
    let subject_legacy = crate::email::render_template(&raw_subject, &vars);
    let body_legacy = crate::email::render_template(&raw_body, &vars);

    // THE REVIEW GATE (kanban t_7b2f3629): a review message may never offer a reward. Rewards are
    // for referrals only, in the separate referral message — a review step that mentions one is
    // refused here, before anything leaves.
    if let Some(role) = step_role(rule) {
        if role == "review" || role == "review_reminder" {
            if let Some(refusal) =
                crate::referrals::service::review_reward_refusal(&raw_subject, &raw_body)
            {
                return Err(AppError::Validation(refusal));
            }
        }
    }

    // ── THE ONE TOKEN VOCABULARY (kanban t_f88afff0) ────────────────────────────────────────────
    // The legacy pass above fills `{{name}}` / `{{brand_name}}`; the dotted catalogue
    // (`{{business.phone}}`, `{{contact.first_name}}`, `{{sender.name}}` …) is filled here from the
    // ONE Business Profile record, so an automation prints the stored company phone and never a copy
    // typed into its template. Changing the phone there changes THIS message with no second edit.
    let contact_vars = if entity_type == "contact" {
        crate::merge_tokens::ContactVars::load(db, tenant_id, entity_id).await
    } else {
        None
    };
    let referral_extra = referral_vars(db, rule, tenant_id, entity_type, entity_id).await;
    let token_vars = crate::merge_tokens::build_vars(
        db,
        tenant_id,
        contact_vars.as_ref(),
        &serde_json::Value::Object(referral_extra),
    )
    .await;
    let mut token_value = token_vars.to_value();
    // THE CALENDAR THIS MESSAGE LINKS TO (kanban t_1064fdee, Card 19): the rule saves the calendar
    // ID; the address is resolved NOW, so a renamed calendar or a new address still sends right. A
    // calendar that is off or gone PARKS the rule and NOTHING is sent — never a dead link.
    if let Some(cid) = super::calendar_link::named_calendar(rule) {
        match super::calendar_link::resolve(db, tenant_id, cid).await? {
            super::calendar_link::CalendarState::Usable(cal) => {
                super::calendar_link::apply_tokens(&mut token_value, &cal);
            }
            super::calendar_link::CalendarState::Off(cal) => {
                super::calendar_link::park_rule(
                    db,
                    rule,
                    tenant_id,
                    &format!(
                        "The calendar \"{}\" this automation links to is switched off, so nothing \
                         was sent. Turn the calendar back on, or pick another calendar on this \
                         automation.",
                        cal.name
                    ),
                )
                .await;
                return Ok(());
            }
            super::calendar_link::CalendarState::Gone => {
                super::calendar_link::park_rule(
                    db,
                    rule,
                    tenant_id,
                    "The calendar this automation links to was deleted, so nothing was sent. Pick \
                     another calendar on this automation.",
                )
                .await;
                return Ok(());
            }
        }
    }
    let (subject, _) = crate::merge_tokens::render(&subject_legacy, &token_value);
    let (body_text, _) = crate::merge_tokens::render(&body_legacy, &token_value);

    // ── THE SIGNATURE THIS AUTOMATION NAMES (kanban t_f88afff0) ─────────────────────────────────
    // Resolution order is automation -> workspace default -> none, i.e. `action_config.signature_id`
    // when the rule names one, else the workspace default. Appended at SEND time, so editing the
    // signature later never rewrites a message that already left.
    let mut rendered_sig = None;
    if rule.action_config.get("signature_id").is_some() {
        let sig_id = rule
            .action_config
            .get("signature_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok());
        if let Some(row) = crate::signatures::resolve_chain(db, tenant_id, sig_id, None).await? {
            let logo = if row.show_logo {
                crate::signatures::url_logo(db, tenant_id).await
            } else {
                None
            };
            rendered_sig = Some(
                crate::signatures::render_one_with_vars(db, tenant_id, &row, &token_value, logo)
                    .await,
            );
        }
    } else if let Some(row) = crate::signatures::resolve_chain(db, tenant_id, None, None).await? {
        let logo = if row.show_logo {
            crate::signatures::url_logo(db, tenant_id).await
        } else {
            None
        };
        rendered_sig = Some(
            crate::signatures::render_one_with_vars(db, tenant_id, &row, &token_value, logo).await,
        );
    }
    let (final_body, is_html) = match rendered_sig.as_ref() {
        Some(sig) if !sig.is_empty() => {
            let escaped = body_text
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            (
                format!(
                    "<div style=\"font:14px/1.6 -apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#111827;white-space:pre-wrap\">{escaped}</div>{}",
                    sig.html
                ),
                true,
            )
        }
        _ => (body_text.clone(), false),
    };

    let mut known = crate::email::get_merge_fields("default");
    for t in crate::merge_tokens::CATALOG {
        known.push(t.token);
    }
    for (field, text) in [("subject", subject.as_str()), ("body", final_body.as_str())] {
        let leftover = crate::email::leftover_placeholders(text, &known);
        if leftover.is_empty() {
            continue;
        }
        // A literal `{{password}}`/`{{token}}` is a broken message, not a cosmetic defect — the
        // registry lane refuses it and so does this one (never mail a credential placeholder).
        if leftover
            .iter()
            .any(|k| k.as_str() == "password" || k.as_str() == "token")
        {
            tracing::error!(
                tenant = %tenant_id, rule = %rule.id, field, placeholders = ?leftover,
                "automation email REFUSED — a credential placeholder could not be filled"
            );
            return Err(AppError::Validation(format!(
                "This automation's template carries {{{{{}}}}} in its {field}, which this message \
                 cannot fill. Nothing was sent.",
                leftover[0]
            )));
        }
        tracing::warn!(
            tenant = %tenant_id, rule = %rule.id, field, placeholders = ?leftover,
            "automation email placeholder is UNRESOLVED and will be sent literally — templates use \
             {{key}} double braces and only contact/brand fields can be filled"
        );
    }

    // ── THE MESSAGE CAP (kanban t_3381e438) ────────────────────────────────────────────────────
    // Counted per contact across all channels: 2 in 24 hours, 5 in 7 days. A Service message
    // (counts_toward_cap = false) never counts and is never held; a message that was released from
    // the waiting list already holds its reserved slot (cap_reserved). Over the cap = HELD, with
    // the "Held by message cap" note on the contact's timeline — nothing is sent now.
    if !cap_reserved && entity_type == "contact" {
        if !crate::message_cap::service::admit_for_rule(db, rule, tenant_id, entity_id, "email")
            .await?
        {
            return Ok(());
        }
    }

    // Insert into outbound_messages for delivery — marked as the AUTOMATION lane so it leaves from
    // the account's `mg.<domain>` subdomain, never the main domain a human's replies arrive on
    // (kanban t_044d5d62).
    let msg_id = Uuid::new_v4();
    // The account's chosen automation host when it has one, else `mg.<its main domain>`
    // (kanban t_a2ab1697).
    let automation_domain =
        crate::communications::providers::account_automation_domain(db, tenant_id).await;
    let contact_id = if entity_type == "contact" {
        Some(entity_id)
    } else {
        None
    };
    let _ = sqlx::query(
        "INSERT INTO outbound_messages(id, tenant_id, contact_id, channel, to_address, subject, body, status, is_html, automation_domain, template_data)
         VALUES($1, $2, $3, 'email', $4, $5, $6, 'queued', $7, $8, $9)",
    )
    .bind(msg_id)
    .bind(tenant_id)
    .bind(contact_id)
    .bind(&to)
    .bind(&subject)
    .bind(&final_body)
    .bind(is_html)
    .bind(automation_domain.as_deref())
    // Which automation sent it (kanban t_5595cd40): a click on a link in this message becomes a
    // TOUCH that names the automation and the step, so a sale can be credited to both.
    .bind(serde_json::json!({
        "automation_rule_id": rule.id,
        "automation_name": rule.name,
        "step_index": rule.action_config.get("step_index").and_then(|v| v.as_i64()),
        "channel": "email",
    }))
    .execute(db)
    .await;

    // Fire transport via the automation lane. With no verified sending domain the account has no
    // automation identity, which is a PERMANENT failure — recorded, never a silent fallback onto
    // the main-domain (or platform) transport.
    let outcome = match automation_domain.as_deref() {
        Some(dom) => {
            let cfg = crate::communications::providers::load_automation_delivery_config(
                db,
                msg_id,
                tenant_id,
                dom,
                &to,
                Some(subject.to_string()),
                &final_body,
            )
            .await;
            crate::communications::providers::deliver(db, &cfg, crate::mail_compliance::CLASS_BULK)
                .await
        }
        None => crate::communications::providers::DeliveryOutcome::permanent(
            "this account has no verified sending domain, so its automation lane (mg.<domain>) \
             has no identity to send from",
        ),
    };
    // Deliver once, and let the shared policy record the result. Discarding the outcome used to
    // leave the row 'queued' after an inline send, so the worker poll sent the same message a
    // second time.
    let _ = crate::communications::providers::record_attempt(db, msg_id, &outcome).await;

    let _ = sqlx::query(
        "UPDATE automation_rules SET execution_count = execution_count + 1, last_executed_at = NOW() WHERE id = $1"
    ).bind(rule.id).execute(db).await;

    Ok(())
}

/// Execute send_sms action
async fn exec_send_sms(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    cap_reserved: bool,
) -> Result<(), AppError> {
    let template_id = rule
        .action_config
        .get("template_id")
        .and_then(|v| v.as_str());

    // ── THE FLEET'S ONE SMS DOOR, NOT A CARRIER ────────────────────────────────────────────────
    // David, 2026-12-11: the welcome text goes through MissedCall Respondr, never a carrier SDK and
    // never a second vendor. The gateway owns 10DLC, consent, STOP/HELP/START, the SHAFT copy
    // filter, the business-name + first-message footer and quiet hours. This function owns the two
    // questions the gateway cannot answer for us: is there a recorded opt-in for THIS contact, and
    // has this workspace spent its monthly ceiling.
    let (contact_phone, sms_opt_in) = if entity_type == "contact" {
        sqlx::query_as::<_, (Option<String>, bool)>(
            "SELECT NULLIF(trim(phone), ''), sms_opt_in FROM contacts \
              WHERE id=$1 AND tenant_id=$2",
        )
        .bind(entity_id)
        .bind(tenant_id)
        .fetch_optional(db)
        .await?
        .unwrap_or((None, false))
    } else {
        (None, false)
    };

    let to = rule
        .action_config
        .get("to")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or(contact_phone)
        .ok_or_else(|| AppError::Validation("No recipient phone available".into()))?;

    // A NUMBER IS NOT CONSENT (TCPA). Nothing is queued or sent without a recorded opt-in.
    if !sms_opt_in {
        return Err(AppError::Validation(
            "SMS: no consent — this contact has no recorded SMS opt-in, so nothing was sent."
                .into(),
        ));
    }

    // THE SMS CONSENT GATE AT QUEUE TIME (kanban t_d9573c38): the local do-not-text list a STOP
    // wrote, then the shared consent layer's shadow answer for the phone. An automation text is
    // promotional unless a later purpose says otherwise, so it asks the `marketing` question.
    if let Some(reason) = crate::sms_compliance::gate(db, tenant_id, &to, "marketing").await {
        return Err(AppError::Validation(reason));
    }

    // THE MONTHLY CEILING: a text costs money per send; stop at the cap with a visible reason.
    let (price_cents, cap_cents) = crate::lists::welcome::sms_settings(db, tenant_id).await?;
    let sent_this_month = crate::lists::welcome::sms_sent_this_month(db, tenant_id).await?;
    let allowed = if price_cents > 0 {
        (cap_cents as i64) / (price_cents as i64)
    } else {
        i64::MAX
    };
    if sent_this_month >= allowed {
        return Err(AppError::Validation(format!(
            "SMS stopped at this workspace's monthly cap: {} texts sent, the ceiling is ${:.2} \
             ({} texts at {}¢ each). Nothing was sent; raise the cap to continue.",
            sent_this_month,
            cap_cents as f64 / 100.0,
            allowed,
            price_cents
        )));
    }

    let gateway = crate::automation::engine::sms_gateway_ready(db, tenant_id).await;
    if gateway.get("connected").and_then(|v| v.as_bool()) != Some(true) {
        let reason = gateway
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("the fleet SMS gateway is not connected");
        return Err(AppError::Validation(format!(
            "SMS: {reason}. Nothing was sent."
        )));
    }
    let base_url = gateway
        .get("base_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    let (api_key, base_url) = match crate::lists::welcome::gateway_credential(db, tenant_id).await {
        Some((k, b)) => (k, b.trim_end_matches('/').to_string()),
        None => (
            String::new(),
            if base_url.is_empty() {
                String::new()
            } else {
                base_url
            },
        ),
    };
    if api_key.is_empty() || base_url.is_empty() {
        return Err(AppError::Validation(
            "SMS: the MissedCall Respondr connection's key or address could not be read, so nothing \
             was sent. Reconnect the app."
                .into(),
        ));
    }

    let body = rule
        .action_config
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let raw_body = if !body.is_empty() {
        body.to_string()
    } else if let Some(tid) = template_id {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT body FROM message_templates WHERE id=$1 AND tenant_id=$2",
        )
        .bind(Uuid::parse_str(tid).unwrap_or(Uuid::nil()))
        .bind(tenant_id)
        .fetch_optional(db)
        .await?
        .flatten()
        .unwrap_or_default()
    } else {
        String::new()
    };
    if raw_body.trim().is_empty() {
        return Err(AppError::Validation(
            "SMS: this text's template is empty, so nothing was sent. Write the message first."
                .into(),
        ));
    }
    let vars = merge_vars(db, tenant_id, entity_type, entity_id, &to).await;
    // The same review gate as the email lane (kanban t_7b2f3629): a review text may not offer a
    // reward.
    if let Some(role) = step_role(rule) {
        if role == "review" || role == "review_reminder" {
            if let Some(refusal) = crate::referrals::service::review_reward_refusal("", &raw_body) {
                return Err(AppError::Validation(refusal));
            }
        }
    }
    let contact_vars = if entity_type == "contact" {
        crate::merge_tokens::ContactVars::load(db, tenant_id, entity_id).await
    } else {
        None
    };
    let referral_extra = referral_vars(db, rule, tenant_id, entity_type, entity_id).await;
    let token_vars = crate::merge_tokens::build_vars(
        db,
        tenant_id,
        contact_vars.as_ref(),
        &serde_json::Value::Object(referral_extra),
    )
    .await;
    let mut token_value = token_vars.to_value();
    // The calendar link in a text (kanban t_1064fdee): the same calendar ID, resolved at send time.
    // A parked rule (calendar off or gone) sends nothing.
    if let Some(cid) = super::calendar_link::named_calendar(rule) {
        match super::calendar_link::resolve(db, tenant_id, cid).await? {
            super::calendar_link::CalendarState::Usable(cal) => {
                super::calendar_link::apply_tokens(&mut token_value, &cal);
            }
            super::calendar_link::CalendarState::Off(cal) => {
                super::calendar_link::park_rule(
                    db,
                    rule,
                    tenant_id,
                    &format!(
                        "The calendar \"{}\" this automation links to is switched off, so nothing \
                         was sent.",
                        cal.name
                    ),
                )
                .await;
                return Ok(());
            }
            super::calendar_link::CalendarState::Gone => {
                super::calendar_link::park_rule(
                    db,
                    rule,
                    tenant_id,
                    "The calendar this automation links to was deleted, so nothing was sent.",
                )
                .await;
                return Ok(());
            }
        }
    }
    let (mut body_text, _) = crate::merge_tokens::render(
        &crate::email::render_template(&raw_body, &vars),
        &token_value,
    );
    // THE SMS LEGAL LINE SURFACE: the fleet SMS gateway path carries the resolved line too.
    let mut legal_line = String::new();
    if let Ok(doc) =
        crate::legal_library::resolve_surface(db, tenant_id, "sms_legal_line", None, true).await
    {
        let line = doc.body.trim();
        legal_line = line.to_string();
        if !line.is_empty() && !body_text.contains(line) {
            if !body_text.trim().is_empty() {
                body_text.push_str("\n\n");
            }
            body_text.push_str(line);
        }
    }

    // ── THE MESSAGE CAP (kanban t_3381e438): texts count inside the 2/5 total AND against the
    // smaller text sub-cap (1 marketing text a day, 3 in 7 days). Service texts never count.
    if !cap_reserved && entity_type == "contact" {
        if !crate::message_cap::service::admit_for_rule(db, rule, tenant_id, entity_id, "sms")
            .await?
        {
            return Ok(());
        }
    }

    // The outbound row is written BEFORE the call, so a text that the gateway refuses is still a
    // visible row with the gateway's own sentence — not a message that vanished.
    let msg_id = Uuid::new_v4();
    let _ = sqlx::query(
        "INSERT INTO outbound_messages(id, tenant_id, contact_id, channel, to_address, body, status, template_data) \
         VALUES($1, $2, $3, 'sms', $4, $5, 'queued', $6)",
    )
    .bind(msg_id)
    .bind(tenant_id)
    .bind(if entity_type == "contact" {
        Some(entity_id)
    } else {
        None
    })
    .bind(&to)
    .bind(&body_text)
    .bind(serde_json::json!({
        "automation_rule_id": rule.id,
        "automation_name": rule.name,
        "step_index": rule.action_config.get("step_index").and_then(|v| v.as_i64()),
        "channel": "sms",
    }))
    .execute(db)
    .await;

    // CARD 19 REMAINDER — A TEXT CARRIES THE CALENDAR NAME FOLLOWED BY A SHORT TRACKED LINK
    // (kanban t_506b5608). Same shape the campaign runner already uses for texts: the per-recipient
    // link is minted now that the outbound row exists, typed "booking", so the page it opens can
    // prefill the person's name and email.
    if let Some(cid) = super::calendar_link::named_calendar(rule) {
        let cal: Option<(String, String)> = sqlx::query_as(
            "SELECT name, slug FROM booking_calendars WHERE id = $1 AND tenant_id = $2",
        )
        .bind(cid)
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .unwrap_or(None);
        if let Some((cal_name, slug)) = cal {
            let url = super::calendar_link::calendar_public_url(&slug);
            let mut short = None;
            if entity_type == "contact" {
                if let Ok(secret) = std::env::var("JWT_SECRET") {
                    short = crate::tracked_links::rewrite::mint_for_recipient(
                        db, &secret, tenant_id, entity_id, msg_id, &url,
                    )
                    .await;
                }
            }
            let link = short.unwrap_or(url);
            let mut text = format!("{cal_name} {link}");
            if !legal_line.is_empty() {
                text.push_str("\n\n");
                text.push_str(&legal_line);
            }
            if sqlx::query("UPDATE outbound_messages SET body = $2 WHERE id = $1")
                .bind(msg_id)
                .bind(&text)
                .execute(db)
                .await
                .is_ok()
            {
                body_text = text;
            }
        }
    }

    let client = reqwest::Client::new();
    let payload = serde_json::json!({
        "to_number": to,
        "body": body_text,
        "source_app": "coreswift",
        "sequence_id": rule.id.to_string(),
        "node_id": "list_welcome",
    });
    let sent = client
        .post(format!("{base_url}/api/v1/sms/send"))
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Content-Type", "application/json")
        .json(&payload)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await;

    let (status, provider, note) = match sent {
        Ok(resp) => {
            let code = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            let parsed: serde_json::Value =
                serde_json::from_str(&text).unwrap_or(serde_json::json!({}));
            let verdict = parsed
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let reason = parsed
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let hold_until = parsed
                .get("hold_until")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            match (code, verdict.as_str()) {
                (200, "sent") | (200, "queued") => ("sent", "missedcallrespondr", String::new()),
                (200, "held") => (
                    "held",
                    "missedcallrespondr",
                    format!("held by the SMS gateway until {hold_until} (quiet hours)"),
                ),
                (200, "skipped") => (
                    "refused",
                    "missedcallrespondr",
                    format!("the gateway skipped this text: {reason}"),
                ),
                (409, _) | (422, _) => (
                    "refused",
                    "missedcallrespondr",
                    parsed
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("the SMS gateway refused this text")
                        .to_string(),
                ),
                _ => (
                    "failed",
                    "missedcallrespondr",
                    format!(
                        "the SMS gateway answered {code}: {}",
                        parsed
                            .get("error")
                            .and_then(|v| v.as_str())
                            .unwrap_or(text.trim())
                    ),
                ),
            }
        }
        Err(e) => (
            "failed",
            "missedcallrespondr",
            format!("the SMS gateway could not be reached: {e}"),
        ),
    };

    let _ = sqlx::query(
        "UPDATE outbound_messages SET status = $2, provider = $3, \
            error_message = NULLIF($4, ''), sent_at = CASE WHEN $2 = 'sent' THEN NOW() END \
          WHERE id = $1",
    )
    .bind(msg_id)
    .bind(status)
    .bind(provider)
    .bind(&note)
    .execute(db)
    .await;

    let _ = sqlx::query(
        "UPDATE automation_rules SET execution_count = execution_count + 1, last_executed_at = NOW() WHERE id = $1"
    ).bind(rule.id).execute(db).await;

    if status == "failed" {
        return Err(AppError::Validation(note));
    }
    Ok(())
}

/// Execute scoring.update action — adjust contact score
async fn exec_scoring_update(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_id: Uuid,
) -> Result<(), AppError> {
    let points = rule
        .action_config
        .get("points")
        .and_then(|v| v.as_i64())
        .unwrap_or(0) as i32;

    if points != 0 {
        // ONE WRITER (lead-scoring spec, 2026-12-28): a manual point adjustment goes through the
        // engine, so it writes a score_history row with its reason and the 0-100 decayed total
        // agrees with every other scoring door. Before this the action bumped scores.total_score
        // directly, skipping history and the band, and the next event recomputed over it.
        if let Err(e) = crate::scoring::engine::add_manual_points(
            db,
            tenant_id,
            entity_id,
            points,
            "Automation",
        )
        .await
        {
            tracing::warn!(rule = %rule.id, contact = %entity_id, error = %e,
                "a scoring automation could not adjust the contact's score");
        }
    }

    let _ = sqlx::query(
        "UPDATE automation_rules SET execution_count = execution_count + 1, last_executed_at = NOW() WHERE id = $1"
    ).bind(rule.id).execute(db).await;

    Ok(())
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    const OLD_GUARD_SQL: &str = "SELECT COUNT(*) FROM tag_assignments WHERE tag_id=$1 AND entity_type=$2 AND entity_id=$3 AND tenant_id=$4";
    const EXISTS_GUARD_SQL: &str = "SELECT EXISTS(SELECT 1 FROM tag_assignments WHERE tag_id=$1 AND entity_type=$2 AND entity_id=$3 AND tenant_id=$4)";

    /// kanban t_42017533: the "already assigned" guard must not read a lookup FAILURE as
    /// "not assigned" — that is what made the pre-fix shape INSERT on every call and swallow the
    /// unique-constraint violation it then produced. The pool below points at a port nothing
    /// listens on, so the failure is real; the control leg shows the old shape answering `false`.
    #[test]
    fn add_tag_guard_reports_a_failed_lookup_instead_of_assuming_not_assigned() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (old_exists, new_exists) = rt.block_on(async {
            let db = sqlx::postgres::PgPoolOptions::new()
                .acquire_timeout(std::time::Duration::from_millis(500))
                .connect_lazy("postgres://probe:probe@127.0.0.1:1/none")
                .unwrap();
            let (tag_id, entity_id, tenant_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
            let old: bool = sqlx::query_scalar(OLD_GUARD_SQL)
                .bind(tag_id)
                .bind("contact")
                .bind(entity_id)
                .bind(tenant_id)
                .fetch_one(&db)
                .await
                .unwrap_or(0)
                > 0;
            let new: Result<bool, sqlx::Error> = sqlx::query_scalar(EXISTS_GUARD_SQL)
                .bind(tag_id)
                .bind("contact")
                .bind(entity_id)
                .bind(tenant_id)
                .fetch_one(&db)
                .await;
            (old, new)
        });
        assert!(
            !old_exists,
            "control leg: the pre-fix shape hides the failed lookup as 'not assigned'"
        );
        assert!(
            new_exists.is_err(),
            "the shipped guard must propagate the lookup failure, got {new_exists:?}"
        );
    }
}

/// CreateTask — the automation hands work to a person.
///
/// Config: `title` (required), `notes`, `due_in_days`, `priority`, `assignee_id`. When the trigger's
/// entity is a contact it is linked to the task, so the task list shows who it is about. The row is
/// written by `tasks::writer::insert`, the same writer the console and the score engine use.
async fn exec_create_task(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), AppError> {
    let title = rule
        .action_config
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| AppError::Validation("Missing title".into()))?;
    let notes = rule
        .action_config
        .get("notes")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let due_in_days = rule
        .action_config
        .get("due_in_days")
        .and_then(|v| v.as_i64())
        .unwrap_or(1)
        .clamp(0, 365);
    let priority = match rule
        .action_config
        .get("priority")
        .and_then(|v| v.as_str())
        .unwrap_or("normal")
    {
        "low" => "low",
        "high" => "high",
        _ => "normal",
    };
    let assignee = rule
        .action_config
        .get("assignee_id")
        .and_then(|v| v.as_str())
        .and_then(|v| Uuid::parse_str(v).ok());
    let due = chrono::Utc::now().date_naive() + chrono::Days::new(due_in_days as u64);
    let new = crate::tasks::models::NewTask {
        title: title.to_string(),
        notes,
        due_date: Some(due),
        priority: priority.to_string(),
        contact_id: if entity_type == "contact" {
            Some(entity_id)
        } else {
            None
        },
        opportunity_id: if entity_type == "opportunity" {
            Some(entity_id)
        } else {
            None
        },
        assigned_to: assignee,
        created_by: None,
        source: "automation".to_string(),
        source_key: None,
        trigger_score: None,
        trigger_category: None,
    };
    if crate::tasks::writer::insert(db, tenant_id, &new)
        .await?
        .is_none()
    {
        tracing::debug!(rule = %rule.id, "CreateTask was already written");
    }
    Ok(())
}
