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
        "send_email" => exec_send_email(db, rule, tenant_id, entity_type, entity_id).await,
        "send_sms" => exec_send_sms(db, rule, tenant_id, entity_type, entity_id).await,
        "scoring.update" => exec_scoring_update(db, rule, tenant_id, entity_id).await,
        // 1. HAND THE WORK TO A PERSON (kanban t_95b5125d). Before this, the only actions were
        // notifications and messages: a hot lead could be announced and still owe nobody anything.
        // This writes a real task through the ONE task writer, with an assignee and a due date.
        "CreateTask" | "create_task" => {
            exec_create_task(db, rule, tenant_id, entity_type, entity_id).await
        }
        _ => Ok(()),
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

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_default();

    let headers: std::collections::HashMap<String, String> = rule
        .action_config
        .get("headers")
        .and_then(|h| serde_json::from_value(h.clone()).ok())
        .unwrap_or_default();

    let mut req = client.post(url).json(&payload);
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

/// Execute send_email action — sends an email via the comms provider
async fn exec_send_email(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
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

    let subject = rule
        .action_config
        .get("subject")
        .and_then(|v| v.as_str())
        .unwrap_or("Automated Message");
    let body = rule
        .action_config
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let body_text = if !body.is_empty() {
        body.to_string()
    } else if let Some(tid) = template_id {
        // Load template body
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT body FROM message_templates WHERE id=$1 AND tenant_id=$2",
        )
        .bind(Uuid::parse_str(tid).unwrap_or(Uuid::nil()))
        .bind(tenant_id)
        .fetch_optional(db)
        .await?
        .flatten()
        .unwrap_or_else(|| "No template body".to_string())
    } else {
        "Automated message".to_string()
    };

    // Insert into outbound_messages for delivery — marked as the AUTOMATION lane so it leaves from
    // the account's `mg.<domain>` subdomain, never the main domain a human's replies arrive on
    // (kanban t_044d5d62).
    let msg_id = Uuid::new_v4();
    let automation_domain = crate::communications::providers::account_main_domain(db, tenant_id)
        .await
        .map(|base| crate::communications::providers::automation_subdomain(&base));
    let _ = sqlx::query(
        "INSERT INTO outbound_messages(id, tenant_id, channel, to_address, subject, body, status, automation_domain)
         VALUES($1, $2, 'email', $3, $4, $5, 'queued', $6)",
    )
    .bind(msg_id)
    .bind(tenant_id)
    .bind(&to)
    .bind(subject)
    .bind(&body_text)
    .bind(automation_domain.as_deref())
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
                &body_text,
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
) -> Result<(), AppError> {
    let template_id = rule
        .action_config
        .get("template_id")
        .and_then(|v| v.as_str());

    // Get contact phone
    let contact_phone: Option<String> = if entity_type == "contact" {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT phone FROM contacts WHERE id=$1 AND tenant_id=$2",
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
        .or(contact_phone)
        .ok_or_else(|| AppError::Validation("No recipient phone available".into()))?;

    let body = rule
        .action_config
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let body_text = if !body.is_empty() {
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
        .unwrap_or_else(|| "No template body".to_string())
    } else {
        "Automated message".to_string()
    };

    let msg_id = Uuid::new_v4();
    let _ = sqlx::query(
        "INSERT INTO outbound_messages(id, tenant_id, channel, to_address, body, status)
         VALUES($1, $2, 'sms', $3, $4, 'queued')",
    )
    .bind(msg_id)
    .bind(tenant_id)
    .bind(&to)
    .bind(&body_text)
    .execute(db)
    .await;

    let cfg = crate::communications::providers::load_delivery_config(
        db, msg_id, tenant_id, "sms", &to, None, &body_text,
    )
    .await;
    // Deliver once, and let the shared policy record the result. Discarding the outcome used to
    // leave the row 'queued' after an inline send, so the worker poll sent the same message a
    // second time.
    let outcome =
        crate::communications::providers::deliver(db, &cfg, crate::mail_compliance::CLASS_BULK)
            .await;
    let _ = crate::communications::providers::record_attempt(db, msg_id, &outcome).await;

    let _ = sqlx::query(
        "UPDATE automation_rules SET execution_count = execution_count + 1, last_executed_at = NOW() WHERE id = $1"
    ).bind(rule.id).execute(db).await;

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
        let score_id = match sqlx::query_as::<_, (Uuid,)>(
            "SELECT id FROM scores WHERE tenant_id=$1 AND contact_id=$2",
        )
        .bind(tenant_id)
        .bind(entity_id)
        .fetch_optional(db)
        .await?
        {
            Some((sid,)) => sid,
            None => {
                let sid = Uuid::new_v4();
                sqlx::query(
                    "INSERT INTO scores(id,tenant_id,contact_id,total_score,category,updated_at) VALUES($1,$2,$3,0,'interested',NOW())"
                )
                .bind(sid)
                .bind(tenant_id)
                .bind(entity_id)
                .execute(db)
                .await?;
                sid
            }
        };

        let new_total: i32 = sqlx::query_scalar(
            "UPDATE scores SET total_score = GREATEST(0, total_score + $1), last_event_type = 'automation', last_event_at = NOW(), updated_at = NOW() WHERE id = $2 RETURNING total_score"
        )
        .bind(points)
        .bind(score_id)
        .fetch_one(db)
        .await?;

        // The automation arm is a SECOND door onto the same score (kanban t_97689541): a rule that
        // adds points can carry a contact across the hot-lead bar without any HTTP score event, and
        // the follow-up task must appear for that crossing too. Same writer, same idempotency key,
        // so a rule that fires twice for one crossing still writes one task.
        if let Err(e) = crate::tasks::writer::generate_hot_lead_task(
            db,
            tenant_id,
            entity_id,
            (new_total - points).max(0),
            new_total,
        )
        .await
        {
            tracing::warn!(rule = %rule.id, contact = %entity_id, error = %e,
                "the hot-lead follow-up task could not be created from a scoring automation");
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
