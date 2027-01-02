//! Automation stop rules (kanban t_1f2acf89).
//!
//! One place where a stop happens and one place where it is re-checked:
//!
//!   * `automation_stops` is the ledger (seq bigserial). A queued send records the ledger's high
//!     water mark when it is queued (`condition_config.stop_seq`); a later stop row with a higher
//!     seq blocks it. A new automation started BY the same event is queued AFTER the stop row and
//!     so carries the new mark — "stop first, then start" is what makes that deterministic.
//!   * `pre_send_block_reason` is asked immediately before every queued send.
//!
//! Group semantics:
//!   * sales   — a reply, a booking or a purchase ends EVERY running sales automation for the contact
//!   * service — untouched by those events (an appointment reminder still sends after a booking)
//!   * ongoing — untouched by those events (a newsletter continues after a reply)
//!   * opt-out — stops every type on that channel, except notices the law requires
//!   * stage   — "Stop an automation" ends the chosen rule; "Stop all sales follow-up" ends sales

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::automation::models::AutomationRule;
use crate::automation::presets;

/// Write one ledger row and return its seq.
#[allow(clippy::too_many_arguments)]
pub async fn record_stop(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    scope: &str,
    reason: &str,
    source: &str,
    channel: Option<&str>,
    rule_id: Option<Uuid>,
    detail: Value,
) -> i64 {
    let seq = sqlx::query_scalar::<_, i64>(
        "INSERT INTO automation_stops (tenant_id, contact_id, scope, reason, source, channel, rule_id, detail)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING seq",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(scope)
    .bind(reason)
    .bind(source)
    .bind(channel)
    .bind(rule_id)
    .bind(detail)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    // MESSAGE CAP (kanban t_3381e438): a message WAITING for this contact whose stop now applies is
    // dropped at once — "a held message is dropped if the contact replies". Every door that records
    // a stop comes through here, so every door gets this.
    crate::message_cap::service::drop_blocked_held(db, tenant_id, contact_id).await;
    seq
}

async fn contact_label(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> (String, Option<String>) {
    let row: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT first_name, last_name, email FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    match row {
        Some((f, l, e)) => {
            let name = format!("{} {}", f.unwrap_or_default(), l.unwrap_or_default())
                .trim()
                .to_string();
            let name = if name.is_empty() {
                e.clone().unwrap_or_else(|| "the contact".to_string())
            } else {
                name
            };
            (name, e)
        }
        None => ("the contact".to_string(), None),
    }
}

async fn timeline_note(db: &PgPool, tenant_id: Uuid, contact_id: Uuid, reason: &str, source: &str) {
    let title = format!("Follow-up stopped: {}", reason);
    let payload = json!({ "reason": reason, "source": source });
    let _ = sqlx::query(
        "INSERT INTO events (id, tenant_id, title, source, event_type, entity_type, entity_id, payload, created_at)
         VALUES (gen_random_uuid(), $1, $2, 'automation', 'automation_stopped', 'contact', $3, $4, NOW())",
    )
    .bind(tenant_id)
    .bind(&title)
    .bind(contact_id)
    .bind(&payload)
    .execute(db)
    .await;
}

async fn owner_of_workspace(db: &PgPool, tenant_id: Uuid) -> Option<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM users
          WHERE tenant_id = $1 AND is_active
          ORDER BY (role = 'owner') DESC, created_at ASC
          LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

async fn reply_needed_task(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    from_addr: &str,
    seq: i64,
) {
    let (name, _email) = contact_label(db, tenant_id, contact_id).await;
    let owner = owner_of_workspace(db, tenant_id).await;
    let task = crate::tasks::models::NewTask {
        title: format!("Reply needed — {}", name),
        notes: Some(format!(
            "{} replied ({}). Their sales follow-up was stopped. Nobody has answered them yet.",
            name, from_addr
        )),
        due_date: Some(Utc::now().date_naive()),
        priority: "high".to_string(),
        contact_id: Some(contact_id),
        opportunity_id: None,
        assigned_to: owner,
        created_by: None,
        source: "automation".to_string(),
        source_key: Some(format!("reply-needed:{}:{}", contact_id, seq)),
        trigger_score: None,
        trigger_category: None,
    };
    if let Err(e) = crate::tasks::writer::insert(db, tenant_id, &task).await {
        tracing::warn!(error = %e, "a reply-needed task could not be written");
    }
}

async fn cancel_waiting(
    db: &PgPool,
    tenant_id: Uuid,
    rule_id: Uuid,
    contact_id: Uuid,
    reason: &str,
) -> u64 {
    sqlx::query(
        "UPDATE delayed_actions
            SET cancelled = true, updated_at = NOW(),
                result = jsonb_build_object('condition', condition_type, 'reason', $4,
                                            'executed', false, 'cancelled', true)
          WHERE tenant_id = $1 AND source_rule_id = $2 AND entity_id = $3
            AND executed = false AND cancelled = false",
    )
    .bind(tenant_id)
    .bind(rule_id)
    .bind(contact_id)
    .bind(format!("automation stopped: {}", reason))
    .execute(db)
    .await
    .map(|r| r.rows_affected())
    .unwrap_or(0)
}

async fn close_entries(
    db: &PgPool,
    tenant_id: Uuid,
    rule_id: Uuid,
    contact_id: Uuid,
    reason: &str,
) {
    let _ = sqlx::query(
        "UPDATE automation_entries SET exited_at = NOW(), exit_reason = $4
          WHERE tenant_id = $1 AND rule_id = $2 AND contact_id = $3 AND exited_at IS NULL",
    )
    .bind(tenant_id)
    .bind(rule_id)
    .bind(contact_id)
    .bind(reason)
    .execute(db)
    .await;
}

/// A reply, a booking or a purchase ends EVERY sales automation this contact is in, in this
/// account. Returns how many automations actually had something running for the contact.
pub async fn stop_sales_for_contact(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    reason: &str,
    source: &str,
) -> usize {
    let seq = record_stop(
        db,
        tenant_id,
        contact_id,
        "sales",
        reason,
        source,
        None,
        None,
        json!({}),
    )
    .await;
    let rules: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM automation_rules
          WHERE tenant_id = $1 AND automation_group = 'sales' AND is_active IS NOT FALSE",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();

    let mut stopped = 0usize;
    for (rule_id,) in &rules {
        let cancelled = cancel_waiting(db, tenant_id, *rule_id, contact_id, reason).await;
        let open: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM automation_entries
              WHERE tenant_id = $1 AND rule_id = $2 AND contact_id = $3 AND exited_at IS NULL",
        )
        .bind(tenant_id)
        .bind(*rule_id)
        .bind(contact_id)
        .fetch_one(db)
        .await
        .unwrap_or(0);
        if cancelled > 0 || open > 0 {
            stopped += 1;
        }
        close_entries(db, tenant_id, *rule_id, contact_id, reason).await;
    }
    if stopped > 0 {
        timeline_note(db, tenant_id, contact_id, reason, source).await;
    }
    let _ = seq;
    stopped
}

/// "Stop an automation" — one chosen rule for this contact (a pipeline stage action).
pub async fn stop_rule_for_contact(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    rule_id: Uuid,
    reason: &str,
    source: &str,
) -> usize {
    record_stop(
        db,
        tenant_id,
        contact_id,
        "rule",
        reason,
        source,
        None,
        Some(rule_id),
        json!({}),
    )
    .await;
    let cancelled = cancel_waiting(db, tenant_id, rule_id, contact_id, reason).await;
    close_entries(db, tenant_id, rule_id, contact_id, reason).await;
    let stopped = if cancelled > 0 { 1 } else { 0 };
    if stopped > 0 {
        timeline_note(db, tenant_id, contact_id, reason, source).await;
    }
    stopped
}

/// An opt-out stops every type on that channel, except notices the law requires.
pub async fn stop_channel_for_contact(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    channel: &str,
    reason: &str,
    source: &str,
) -> usize {
    let action_type = if channel == "sms" {
        "send_sms"
    } else {
        "send_email"
    };
    record_stop(
        db,
        tenant_id,
        contact_id,
        "channel",
        reason,
        source,
        Some(channel),
        None,
        json!({}),
    )
    .await;
    let rules: Vec<(Uuid, Option<Value>)> = sqlx::query_as(
        "SELECT id, preset_snapshot FROM automation_rules
          WHERE tenant_id = $1 AND action_type = $2 AND is_active IS NOT FALSE",
    )
    .bind(tenant_id)
    .bind(action_type)
    .fetch_all(db)
    .await
    .unwrap_or_default();

    let mut stopped = 0usize;
    for (rule_id, snapshot) in &rules {
        let legal = snapshot
            .as_ref()
            .and_then(|s| s.get("legal_required"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if legal {
            continue;
        }
        let cancelled = cancel_waiting(db, tenant_id, *rule_id, contact_id, reason).await;
        if cancelled > 0 {
            stopped += 1;
        }
        close_entries(db, tenant_id, *rule_id, contact_id, reason).await;
    }
    if stopped > 0 {
        timeline_note(db, tenant_id, contact_id, reason, source).await;
    }
    stopped
}

/// A reply EVENT arrived (any door: the inbox receiver, the events ingest endpoint, an integration).
/// Stop the sales follow-ups FIRST, tell the owner, and let the engine then start whatever the
/// reply triggers — so the event cannot stop the automation it just started.
pub async fn on_reply_event(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    channel: &str,
    from_addr: &str,
) {
    let stopped = stop_sales_for_contact(db, tenant_id, contact_id, "they replied", "reply").await;
    crate::milestones::service::on_reply(db, tenant_id, contact_id).await;
    if stopped > 0 {
        let seq: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(seq), 0) FROM automation_stops WHERE tenant_id = $1 AND contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await
        .unwrap_or(0);
        let who = if from_addr.is_empty() {
            channel
        } else {
            from_addr
        };
        reply_needed_task(db, tenant_id, contact_id, who, seq).await;
    }
}

/// A human replied by email. The stop + the Reply-needed task run at the dispatch hook below, so
/// every door that records an EmailReplied event (inbox receiver, events ingest, an integration)
/// applies the same rule.
pub async fn on_email_reply(db: &PgPool, tenant_id: Uuid, contact_id: Uuid, _from_addr: &str) {
    crate::events::dispatcher::dispatch_rule_event(
        db,
        tenant_id,
        "EmailReplied",
        Some("contact"),
        Some(contact_id),
    )
    .await;
}

/// A text reply: same stop, via the text channel.
pub async fn on_text_reply(db: &PgPool, tenant_id: Uuid, contact_id: Uuid, _from_addr: &str) {
    crate::events::dispatcher::dispatch_rule_event(
        db,
        tenant_id,
        "TextReplied",
        Some("contact"),
        Some(contact_id),
    )
    .await;
}

/// An appointment was booked: stop sales follow-ups, then start the appointment reminders.
pub async fn on_booking(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    starts_at: DateTime<Utc>,
    calendar_id: Option<Uuid>,
) {
    let _ = stop_sales_for_contact(
        db,
        tenant_id,
        contact_id,
        "booked an appointment",
        "booking",
    )
    .await;
    crate::automation::engine::fire_appointment_booked(
        db,
        tenant_id,
        contact_id,
        starts_at,
        calendar_id,
    )
    .await;
}

/// A booking event that is not "booked" (kanban t_1064fdee, Card 19): the booking calendar's
/// rescheduled / cancelled / no-show / completed triggers, limited to one calendar when the rule
/// names one. Best effort — a rule failure never undoes the booking change that emitted it.
pub async fn on_booking_event(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    calendar_id: Uuid,
    trigger_type: &str,
    evidence: &str,
) {
    crate::automation::engine::fire_booking_trigger(
        db,
        tenant_id,
        contact_id,
        calendar_id,
        trigger_type,
        evidence,
    )
    .await;
}

/// The appointment moved: old reminders are cancelled and new ones are created for the new time.
pub async fn on_reschedule(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    new_starts_at: DateTime<Utc>,
) {
    crate::automation::engine::reschedule_appointment_reminders(
        db,
        tenant_id,
        contact_id,
        new_starts_at,
    )
    .await;
}

/// The appointment was cancelled: its reminders go with it.
pub async fn on_booking_cancelled(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) {
    let _ = sqlx::query(
        "UPDATE delayed_actions d
            SET cancelled = true, updated_at = NOW(),
                result = jsonb_build_object('reason', 'appointment cancelled', 'cancelled', true)
           FROM automation_rules r
          WHERE d.source_rule_id = r.id AND d.tenant_id = $1 AND d.entity_id = $2
            AND r.automation_type = 'appointment-reminder'
            AND d.executed = false AND d.cancelled = false",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .execute(db)
    .await;
    timeline_note(
        db,
        tenant_id,
        contact_id,
        "appointment was cancelled",
        "booking",
    )
    .await;
}

/// "Purchase means a deal is won or an invoice is paid": stop sales follow-ups, then start the
/// after-sale flows. `product` is what the money bought, when the door knows it (an invoice's
/// first line item) — a rule limited to one product in `trigger_config` matches only its own.
pub async fn on_purchase(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    detail: &str,
    product: Option<&crate::events::dispatcher::PurchaseSubject>,
) {
    let _ = stop_sales_for_contact(db, tenant_id, contact_id, "they bought", "purchase").await;
    let _ = detail;
    crate::milestones::service::on_purchase(db, tenant_id, contact_id).await;
    crate::events::dispatcher::dispatch_purchase_event(
        db,
        tenant_id,
        Some("contact"),
        Some(contact_id),
        product,
    )
    .await;
}

/// An unsubscribe on a channel: every type on that channel stops, except legally required notices.
pub async fn on_unsubscribe(db: &PgPool, tenant_id: Uuid, email: &str) {
    let contact: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(trim(email)) = lower(trim($2))
          AND COALESCE(is_active, true) = true LIMIT 1",
    )
    .bind(tenant_id)
    .bind(email)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if let Some(contact_id) = contact {
        let _ = stop_channel_for_contact(
            db,
            tenant_id,
            contact_id,
            "email",
            "they unsubscribed",
            "unsubscribe",
        )
        .await;
    }
}

/// Asked IMMEDIATELY BEFORE each queued send. Returns the stop sentence when a stop has landed
/// since this row was queued.
pub async fn pre_send_block_reason(
    db: &PgPool,
    tenant_id: Uuid,
    rule: &AutomationRule,
    entity_type: &str,
    entity_id: Uuid,
    condition_config: &Value,
) -> Option<String> {
    if entity_type != "contact" {
        return None;
    }
    let baseline = condition_config
        .get("stop_seq")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let channel = match rule.action_type.as_str() {
        "send_email" => "email",
        "send_sms" => "sms",
        _ => "",
    };
    let is_sales = rule.automation_group.as_deref() == Some("sales");
    let legal = presets::rule_legal_required(rule);

    sqlx::query_scalar::<_, String>(
        "SELECT reason FROM automation_stops
          WHERE tenant_id = $1 AND contact_id = $2 AND seq > $3
            AND (
                 (scope = 'rule' AND rule_id = $6)
              OR (NOT $7 AND (
                     scope = 'all'
                  OR (scope = 'sales' AND $4)
                  OR (scope = 'channel' AND channel = $5)
                 ))
            )
          ORDER BY seq DESC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(entity_id)
    .bind(baseline)
    .bind(is_sales)
    .bind(channel)
    .bind(rule.id)
    .bind(legal)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .map(|r| format!("follow-up stopped: {}", r))
}

/// A QUOTE EVENT stops the automations whose stop rules name it (kanban t_6adfc57b): accepting a
/// quote records stop rule `quote_accepted`, declining records `quote_declined`. Every active rule
/// in this account that carries the named stop rule — on its snapshot or on the rule itself — has
/// its waiting steps cancelled and its entries closed, and the stop is written on the ledger so a
/// pre-send re-check still refuses anything that slips through. Returns how many rules stopped.
pub async fn on_quote_event(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    stop_key: &str,
    reason: &str,
    source: &str,
) -> usize {
    let rules: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM automation_rules
          WHERE tenant_id = $1 AND is_active IS NOT FALSE
            AND (COALESCE(preset_snapshot->'stop_rules', '[]'::jsonb) ? $2
                 OR COALESCE(stop_rules, '[]'::jsonb) ? $2)",
    )
    .bind(tenant_id)
    .bind(stop_key)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let mut stopped = 0usize;
    for (rule_id,) in &rules {
        let cancelled = cancel_waiting(db, tenant_id, *rule_id, contact_id, reason).await;
        record_stop(
            db,
            tenant_id,
            contact_id,
            "rule",
            reason,
            source,
            None,
            Some(*rule_id),
            json!({ "stop_rule": stop_key }),
        )
        .await;
        close_entries(db, tenant_id, *rule_id, contact_id, reason).await;
        if cancelled > 0 {
            stopped += 1;
        }
    }
    if stopped > 0 {
        timeline_note(db, tenant_id, contact_id, reason, source).await;
    }
    stopped
}
