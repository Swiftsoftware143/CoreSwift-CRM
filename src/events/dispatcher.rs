//! Event Dispatcher — routes incoming events to automation, delayed evaluation, and webhooks.
//!
//! This is the core of the Flawless Follow-up system:
//! 1. Incoming webhook arrives → stored in events table
//! 2. dispatcher checks automation rules for matching triggers
//! 3. If a delay is required, delayed_actions table tracks it
//! 4. After timeout, evaluate_delayed_action checks condition and fires

use crate::automation::models::{rule_columns, AutomationRule};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

/// What a `PurchaseMade` event was FOR (kanban t_aa197a08) — the product identifiers a rule's
/// `trigger_config` can be limited to. Built by the door that saw the money (an invoice's first
/// non-offer line item); a purchase that names no product (a won deal) carries none.
#[derive(Debug, Clone, Default)]
pub struct PurchaseSubject {
    /// The catalogue product on the purchase, when the line item names one.
    pub product_id: Option<Uuid>,
    /// Every name the bought thing goes by: product slug, SKU, product name, the line's own name.
    pub labels: Vec<String>,
}

impl PurchaseSubject {
    pub fn from_parts(product_id: Option<Uuid>, labels: &[&str]) -> Self {
        Self {
            product_id,
            labels: labels
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }

    fn tokens(&self) -> Vec<String> {
        self.labels
            .iter()
            .map(|l| product_token(l))
            .filter(|t| !t.is_empty())
            .collect()
    }
}

/// One comparison token for a product name, slug or SKU: lowercase, every run of anything that is
/// not a letter or digit collapsed to `-`, edges trimmed. "Missed Call Respondr" and
/// "missed-call-respondr" both become `missed-call-respondr`, so a rule written as
/// `{"service":"missed-call-respondr"}` matches the product the account named normally.
pub fn product_token(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut dash = false;
    for ch in s.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            out.push(ch);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Does a rule's purchase filter accept this purchase?
///
///   * `trigger_config.product_id` — the catalogue product's id (a non-UUID value is compared to
///     the purchase's names instead, so a SKU pasted there still matches);
///   * `trigger_config.service` and/or `trigger_config.product_slug` — compared to every name the
///     purchase goes by (product slug, SKU, product name, the invoice line's own name), normalised
///     with [`product_token`];
///   * a rule that names none of them fires on EVERY purchase (unchanged behaviour);
///   * a rule that names a product does NOT fire on a purchase that carries no product at all —
///     a product-specific follow-up must never land on an unidentified sale.
pub fn purchase_filter_matches(cfg: &serde_json::Value, subject: Option<&PurchaseSubject>) -> bool {
    let Some(obj) = cfg.as_object() else {
        return true;
    };
    let id_want = obj
        .get("product_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let name_wants: Vec<String> = ["service", "product_slug"]
        .iter()
        .filter_map(|k| obj.get(*k).and_then(|v| v.as_str()))
        .map(product_token)
        .filter(|t| !t.is_empty())
        .collect();
    if id_want.is_none() && name_wants.is_empty() {
        return true;
    }
    let Some(subject) = subject else {
        return false;
    };
    let tokens = subject.tokens();
    if let Some(want) = id_want {
        match Uuid::parse_str(want) {
            Ok(id) => {
                if subject.product_id != Some(id) {
                    return false;
                }
            }
            Err(_) => {
                let t = product_token(want);
                if !tokens.iter().any(|x| x == &t) {
                    return false;
                }
            }
        }
    }
    for w in &name_wants {
        if !tokens.iter().any(|t| t == w) {
            return false;
        }
    }
    true
}

/// Fire the tenant's ACTIVE rules for one event label — the rules half of `dispatch_automation`,
/// split out so a door that emits a NEW event can run automations without also starting onboarding
/// checklists and health signals the event was never about (kanban t_990c386e: `contact.created`
/// is dispatched from the contact writers with exactly this call).
///
/// Every match goes through `automation::engine::fire_rule`, the ONE executor, so a rule fired by an
/// ingested event honours its delay, its no-reply condition and its `template_id` — the same way a
/// tag/list/score/stage match does. Before this the event path had its own naive executor that read
/// `action_config.to/subject/body` and ignored templates and conditions entirely.
pub async fn dispatch_rule_event(
    db: &PgPool,
    tenant_id: Uuid,
    event_type: &str,
    entity_type: Option<&str>,
    entity_id: Option<Uuid>,
) {
    dispatch_rule_event_scoped(db, tenant_id, event_type, entity_type, entity_id, None).await;
}

/// A `PurchaseMade` event WITH what was bought (kanban t_aa197a08). The product travels with the
/// event so a rule limited to one product (`trigger_config.service` / `product_slug` /
/// `product_id`) fires only for its own product, while a rule with no product filter fires on
/// every purchase, exactly as before.
pub async fn dispatch_purchase_event(
    db: &PgPool,
    tenant_id: Uuid,
    entity_type: Option<&str>,
    entity_id: Option<Uuid>,
    purchase: Option<&PurchaseSubject>,
) {
    dispatch_rule_event_scoped(
        db,
        tenant_id,
        "PurchaseMade",
        entity_type,
        entity_id,
        purchase,
    )
    .await;
}

async fn dispatch_rule_event_scoped(
    db: &PgPool,
    tenant_id: Uuid,
    event_type: &str,
    entity_type: Option<&str>,
    entity_id: Option<Uuid>,
    purchase: Option<&PurchaseSubject>,
) {
    // A REPLY EVENT IS A REPLY (kanban t_1f2acf89): stop every running SALES follow-up for this
    // contact, and give the owner a Reply-needed task, BEFORE the reply's own triggers are read —
    // "stop first, then start". Every door that records EmailReplied / TextReplied comes through
    // here (the inbox receiver calls stop_rules::on_email_reply, the events ingest endpoint lands
    // here directly), so the rule holds whichever door saw the reply.
    if entity_type == Some("contact") {
        if let Some(cid) = entity_id {
            let channel = match event_type {
                "EmailReplied" | "email.replied" | "email.reply" => Some("email"),
                "TextReplied" | "sms.replied" | "sms.reply" => Some("sms"),
                _ => None,
            };
            if let Some(ch) = channel {
                crate::automation::stop_rules::on_reply_event(db, tenant_id, cid, ch, "").await;
            }
        }
    }

    // The entitlement answer, asked ONCE and applied PER RULE (2026-12-04): a plan without the
    // automation builder still receives the default behavioural cadence, because that is what "on
    // by default" means. The exemption rides on the rule's own marker — `rule_allowed`.
    let automations = crate::automation::engine::automations_enabled(db, tenant_id).await;
    let rules = match sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE tenant_id = $1 AND trigger_type = $2 \
         AND is_active IS NOT FALSE ORDER BY execution_count ASC"
    ))
    .bind(tenant_id)
    .bind(event_type)
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, tenant = %tenant_id, event = %event_type, "Failed to fetch automation rules");
            return;
        }
    };

    for rule in rules {
        if !crate::automation::engine::rule_allowed(automations, &rule) {
            continue;
        }
        // A purchase rule limited to one product fires only for that product (kanban t_aa197a08).
        if event_type == "PurchaseMade" && !purchase_filter_matches(&rule.trigger_config, purchase)
        {
            continue;
        }
        // Optional entity-type filter, unchanged from the original loop.
        if let Some(conditions) = rule.trigger_config.as_object() {
            if let Some(entity_match) = conditions.get("entity_type") {
                if let Some(et) = entity_type {
                    if entity_match.as_str() != Some(et) {
                        continue;
                    }
                }
            }
        }

        match (entity_type, entity_id) {
            (Some(et), Some(eid)) => {
                if let Err(e) =
                    crate::automation::engine::fire_rule(db, &rule, tenant_id, et, eid, false).await
                {
                    tracing::warn!(rule = %rule.id, action = %rule.action_type, error = %e, "Automation action failed");
                }
            }
            // No subject: the action cannot be queued per-entity, so keep the legacy path.
            _ => {
                execute_action(
                    db,
                    tenant_id,
                    rule.id,
                    &rule.action_type,
                    &rule.action_config,
                    None,
                    &serde_json::Value::Null,
                )
                .await;
                let _ = sqlx::query("UPDATE automation_rules SET execution_count = COALESCE(execution_count,0) + 1, last_executed_at = NOW() WHERE id = $1")
                    .bind(rule.id)
                    .execute(db)
                    .await;
            }
        }
    }
}

/// Dispatch an event to all matching automation rules for a tenant.
/// Fire-and-forget — logs failures but never blocks.
/// Also triggers onboarding checklists and records health signals for matching events.
pub async fn dispatch_automation(
    db: &PgPool,
    tenant_id: Uuid,
    event_type: &str,
    entity_type: Option<&str>,
    entity_id: Option<Uuid>,
    _payload: &serde_json::Value,
) {
    dispatch_rule_event(db, tenant_id, event_type, entity_type, entity_id).await;

    // THE CANVAS HEARS THE SAME EVENT (Card 22, INSTALL.md step 5): one choke point, so a flow
    // starts wherever a rule would have and no contact writer can be left out.
    crate::canvas_host::fire_from_rule_event(tenant_id, event_type, entity_type, entity_id).await;

    // Also trigger onboarding checklists for matching events
    match event_type {
        "contact.created" | "signup" | "trial.started" | "payment.received" => {
            if let (Some(et), Some(eid)) = (entity_type, entity_id) {
                crate::checklists::engine::trigger_checklist(db, tenant_id, event_type, et, eid)
                    .await;
            }
        }
        _ => {}
    }

    // Record health signal for positive interactions
    match event_type {
        "login" | "feature_used" | "api_call" => {
            if let Some(eid) = entity_id {
                crate::monitoring::engine::record_signal(
                    db,
                    tenant_id,
                    entity_type.unwrap_or("contact"),
                    eid,
                    event_type,
                    1,
                )
                .await;
            }
        }
        _ => {}
    }
}

/// Execute a single automation action
async fn execute_action(
    db: &PgPool,
    tenant_id: Uuid,
    rule_id: Uuid,
    action_type: &str,
    action_config: &serde_json::Value,
    entity_id: Option<Uuid>,
    _payload: &serde_json::Value,
) {
    tracing::debug!(rule = %rule_id, action = %action_type, "Executing automation action");

    match action_type {
        "tag_contact" | "add_tag" => {
            // DELIBERATELY NO TAG FAN-OUT (kanban t_56dddec2). This arm is an automation rule
            // ACTION (`dispatch_automation` -> here), i.e. it runs inside the evaluator for a rule
            // whose trigger already fired; firing `TagAdded` from here would re-enter the engine.
            // See the rule on `crate::automation::engine::fire_tag_trigger`.
            if let (Some(eid), Some(tag_name)) = (
                entity_id,
                action_config.get("tag_name").and_then(|v| v.as_str()),
            ) {
                let _ = sqlx::query(
                    r#"INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id)
                       SELECT uuid_generate_v4(), t.id, 'contact', $1
                       FROM tags t WHERE t.tenant_id = $2 AND t.name = $3
                       ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING"#,
                )
                .bind(eid)
                .bind(tenant_id)
                .bind(tag_name)
                .execute(db)
                .await;
                // A campaign enrolment is not this evaluator (kanban t_e4e903cf): it writes one
                // enrolment row and re-enters nothing, so the tag this action adds still starts the
                // sequences that name it.
                let tag_id: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM tags WHERE tenant_id = $1 AND name = $2 LIMIT 1",
                )
                .bind(tenant_id)
                .bind(tag_name)
                .fetch_optional(db)
                .await
                .ok()
                .flatten();
                if let Some(tag_id) = tag_id {
                    if let Err(e) = crate::campaigns::enrol::enrol_for_tag(
                        db, tenant_id, "contact", eid, tag_id,
                    )
                    .await
                    {
                        tracing::error!(tenant = %tenant_id, tag = %tag_id, error = %e,
                            "a rule's tag action could not enrol the contact into its campaigns");
                    }
                }
            }
        }
        "send_email" => {
            if let (Some(to), Some(subject), Some(body)) = (
                action_config.get("to").and_then(|v| v.as_str()),
                action_config.get("subject").and_then(|v| v.as_str()),
                action_config.get("body").and_then(|v| v.as_str()),
            ) {
                // Queue via the AUTOMATION lane: the worker delivers it from the account's
                // `mg.<domain>` subdomain, never the main domain (kanban t_044d5d62). The lane is
                // derived at queue time, so the worker needs no second resolution.
                let automation_domain =
                    crate::communications::providers::account_automation_domain(db, tenant_id)
                        .await;
                let _ = sqlx::query(
                    r#"INSERT INTO outbound_messages (id, tenant_id, channel, to_address, subject, body, status, automation_domain)
                       VALUES ($1, $2, 'email', $3, $4, $5, 'queued', $6)"#,
                )
                .bind(Uuid::new_v4())
                .bind(tenant_id)
                .bind(to)
                .bind(subject)
                .bind(body)
                .bind(automation_domain.as_deref())
                .execute(db)
                .await;
            }
        }
        "send_sms" => {
            if let (Some(to), Some(body)) = (
                action_config.get("to").and_then(|v| v.as_str()),
                action_config.get("body").and_then(|v| v.as_str()),
            ) {
                // THE SMS CONSENT GATE AT QUEUE TIME (kanban t_d9573c38): the local do-not-text
                // list and the shared consent layer's shadow answer, asked before the row exists.
                // The worker's delivery asks again right before the provider is called.
                if let Some(reason) =
                    crate::sms_compliance::gate(db, tenant_id, to, "marketing").await
                {
                    tracing::info!(tenant = %tenant_id, "event send_sms not queued: {reason}");
                } else {
                    let _ = sqlx::query(
                        r#"INSERT INTO outbound_messages (id, tenant_id, channel, to_address, body, status)
                           VALUES ($1, $2, 'sms', $3, $4, 'queued')"#
                    )
                    .bind(Uuid::new_v4()).bind(tenant_id).bind(to).bind(body)
                    .execute(db).await;
                }
            }
        }
        "webhook" => {
            if let Some(url) = action_config.get("url").and_then(|v| v.as_str()) {
                // Fire-and-forget webhook call
                let payload = json!({
                    "event": "automation_triggered",
                    "rule_id": rule_id,
                    "tenant_id": tenant_id,
                    "action": action_type,
                    "config": action_config,
                });
                let url_owned = url.to_string();
                crate::tenant_context::spawn_scoped(async move {
                    // S7: this URL is TENANT-SUPPLIED (`automation_rules.action_config->>url`). The
                    // one SSRF-safe client validates it, resolves it, refuses internal/metadata
                    // addresses and pins the inspected address with redirects off. A refusal is
                    // logged and skipped — never dialled.
                    let (url, client) = match crate::security::ssrf::pinned_client(
                        &url_owned,
                        std::time::Duration::from_secs(10),
                    )
                    .await
                    {
                        Ok(v) => v,
                        Err(e) => {
                            tracing::warn!(
                                url = %url_owned, error = %e,
                                "Automation webhook refused by the outbound guard; nothing was dialled"
                            );
                            return;
                        }
                    };
                    let _ = client.post(url).json(&payload).send().await;
                });
            }
        }
        "notify_user" => {
            if let (Some(user_id), Some(message)) = (
                action_config
                    .get("user_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok()),
                action_config.get("message").and_then(|v| v.as_str()),
            ) {
                // notifications.title is NOT NULL with no default: the action's own label if it has
                // one, else the first 255 characters of its own message (t_ed3c2591).
                let title = crate::notifications::title::resolve(
                    action_config.get("title").and_then(|v| v.as_str()),
                    action_config.get("subject").and_then(|v| v.as_str()),
                    message,
                );
                if let Err(e) = sqlx::query(
                    r#"INSERT INTO notifications (id, tenant_id, user_id, title, message)
                       VALUES ($1, $2, $3, $4, $5)"#,
                )
                .bind(Uuid::new_v4())
                .bind(tenant_id)
                .bind(user_id)
                .bind(title)
                .bind(message)
                .execute(db)
                .await
                {
                    tracing::error!(tenant = %tenant_id, user = %user_id, rule = %rule_id, error = %e, "notify_user notification not written");
                }
            }
        }
        _ => {
            tracing::warn!(action = %action_type, "Unknown automation action type");
        }
    }
}

/// Did THIS contact send/reply since `since`?
///
/// Two real signals, because a reply can arrive through either door and neither covers both:
///   * `private_email_messages` — inbound mail filed by the private-email receiver, matched on the
///     contact's own email address (case-insensitive). `direction='inbound'` only: our own outgoing
///     mail must never count as a reply.
///   * `events` — an ingested reply-ish event whose subject is that contact. The vocabulary is
///     matched case-insensitively so `email.reply` and `Email.Reply` cannot disagree.
///
/// This is the honest boundary of "replied": a reply typed into some surface that writes neither of
/// these is invisible here, so the condition would fire. That is why the console labels the checkbox
/// "they have not replied" and the guide says what counts (see www-app/coreswift/guide.html).
pub(crate) async fn contact_replied_since(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    since: chrono::DateTime<chrono::Utc>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(
               SELECT 1 FROM private_email_messages m
                 JOIN contacts c ON c.id = $2 AND c.tenant_id = m.tenant_id
                WHERE m.tenant_id = $1 AND m.direction = 'inbound'
                  AND m.received_at > $3
                  AND c.email IS NOT NULL AND lower(m.from_address) = lower(c.email)
           ) OR EXISTS(
               SELECT 1 FROM events e
                WHERE e.tenant_id = $1 AND e.created_at > $3
                  AND e.entity_type = 'contact' AND e.entity_id = $2
                  AND lower(e.event_type) IN ('email.reply','emailed.reply','reply','inbound.email','email_received')
           )"#,
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(since)
    .fetch_one(db)
    .await
}

fn is_reply_event(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "email.reply" | "emailed.reply" | "reply" | "inbound.email" | "email_received"
    )
}

/// Evaluate a delayed "If-Not-Then" action after its wait period.
/// Checks if the expected event occurred. If not, fires the action.
///
/// CONTACT-SCOPED (kanban t_990c386e). The `no_event` arm used to count `events` rows for the whole
/// TENANT (`WHERE tenant_id=$1 AND event_type=$2 AND created_at>$3`), so "wait 3 days and follow up
/// if they have not replied" fired only if NOBODY in the tenant had replied to anything in 3 days —
/// on any account with traffic, a no-reply sequence could never run. The condition is now about one
/// contact when the row names one (`condition_config.contact_id`, or `entity_type='contact'`), and
/// `no_reply` is the explicit spelling the console writes.
///
/// A row queued by a RULE (`source_rule_id`) is executed through `automation::actions`, the same
/// executor every other trigger path uses, so a template, a contact-addressed email and every other
/// action behaviour are identical whether the wait was zero or three days. Legacy rows (monitoring,
/// checklists, the public API) keep their old executor.
///
/// PAUSE IS RE-CHECKED HERE (kanban t_b54589a3). Pausing a rule cancels what it has waiting
/// (`automation::handlers::update_rule`), and this is the second belt: the rule is loaded again
/// when the row comes due, and an inactive rule sends nothing even if a row somehow survived the
/// sweep (queued in the microseconds around the pause, or still pending from before the fix). The
/// row is kept, marked executed with `result.executed = false` and
/// `result.reason = "rule paused - not sent"`, so the queue stays a ledger. Resuming affects
/// FUTURE triggers only: this row is already past its due time and must not resurrect.
pub async fn evaluate_delayed_action(db: &PgPool, action_id: Uuid) {
    // CLAIM THE ROW FIRST (2026-12-12). A due row used to be read, evaluated and then marked, with
    // nothing stopping two evaluators — the 60-second pass and the wake-at-due instant a 60-second
    // welcome arms — from running the same row and sending twice. This conditional UPDATE is the
    // claim: exactly one caller can move `executed` false->true, and the other returns at once.
    let claimed = sqlx::query_scalar::<_, Uuid>(
        "UPDATE delayed_actions SET executed = true, updated_at = NOW() \
          WHERE id = $1 AND executed = false AND cancelled = false RETURNING id",
    )
    .bind(action_id)
    .fetch_optional(db)
    .await;
    match claimed {
        Ok(Some(_)) => {}
        Ok(None) => return, // another evaluator already owns it, or it was cancelled
        Err(e) => {
            tracing::warn!(error = %e, "Failed to claim delayed action");
            return;
        }
    }

    let action = match sqlx::query_as::<_, crate::events::models::DelayedAction>(
        "SELECT * FROM delayed_actions WHERE id = $1",
    )
    .bind(action_id)
    .fetch_optional(db)
    .await
    {
        Ok(Some(a)) => a,
        Ok(None) => return, // already executed or cancelled
        Err(e) => {
            tracing::warn!(error = %e, "Failed to fetch delayed action");
            return;
        }
    };

    // Who this row is about, and from when. `since` is the trigger instant written by the engine;
    // rows from older writers fall back to the row's own created_at, which is the same meaning.
    let contact_id: Option<Uuid> = action
        .condition_config
        .get("contact_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .or_else(|| {
            if action.entity_type.as_deref() == Some("contact") {
                action.entity_id
            } else {
                None
            }
        });
    let since: chrono::DateTime<chrono::Utc> = action
        .condition_config
        .get("since")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or(action.created_at);
    let expected_event = action
        .condition_config
        .get("expected_event")
        .and_then(|v| v.as_str())
        .unwrap_or("email.reply")
        .to_string();

    // `condition_type` is Option: src/private_email/auto_reply_handler.rs:250 queues its delayed
    // action without one (migration 073 made the column nullable for that writer), so a NULL is
    // real data — "no condition recorded" — and never fires. Before this it was a decode error,
    // which returned early and left the row pending forever (re-fetched every tick).
    let (should_execute, mut reason) = match action.condition_type.as_deref() {
        Some("timeout") => (true, "timeout elapsed".to_string()),
        Some("no_reply") => match contact_id {
            Some(cid) => match contact_replied_since(db, action.tenant_id, cid, since).await {
                Ok(true) => (
                    false,
                    "contact replied since the trigger — not sent".to_string(),
                ),
                Ok(false) => (
                    true,
                    "no reply from this contact since the trigger".to_string(),
                ),
                Err(e) => (
                    false,
                    format!("reply check failed ({e}) — refused rather than sent blind"),
                ),
            },
            // Fail CLOSED: a no-reply condition with no subject cannot be evaluated, and guessing
            // "probably no reply" would send mail nobody can justify.
            None => (
                false,
                "no_reply condition carries no contact — refused".to_string(),
            ),
        },
        Some("no_event") => {
            // Contact-scoped when we know the subject; the reply vocabulary also consults inbound
            // mail, which `events` alone would miss.
            if let Some(cid) = contact_id {
                let seen = if is_reply_event(&expected_event) {
                    contact_replied_since(db, action.tenant_id, cid, since).await
                } else {
                    sqlx::query_scalar::<_, bool>(
                        r#"SELECT EXISTS(
                               SELECT 1 FROM events e
                                WHERE e.tenant_id = $1 AND e.event_type = $2 AND e.created_at > $3
                                  AND e.entity_type = 'contact' AND e.entity_id = $4
                           )"#,
                    )
                    .bind(action.tenant_id)
                    .bind(&expected_event)
                    .bind(since)
                    .bind(cid)
                    .fetch_one(db)
                    .await
                };
                match seen {
                    Ok(true) => (false, format!("{expected_event} seen for this contact")),
                    Ok(false) => (true, format!("no {expected_event} for this contact")),
                    Err(e) => (false, format!("event check failed ({e}) — refused")),
                }
            } else {
                // Legacy tenant-wide arm, unchanged for the writers that queued no subject.
                let count: i64 = sqlx::query_scalar::<_, Option<i64>>(
                    "SELECT COUNT(*) FROM events WHERE tenant_id = $1 AND event_type = $2 AND created_at > $3"
                )
                .bind(action.tenant_id)
                .bind(&expected_event)
                .bind(since)
                .fetch_one(db)
                .await.unwrap_or(None).unwrap_or(0);
                (
                    count == 0,
                    format!("{count} tenant-wide {expected_event} rows"),
                )
            }
        }
        Some("no_action") => match action.trigger_event_id {
            // trigger_event_id is nullable by design (067: REFERENCES events(id) ON DELETE SET
            // NULL — and ScheduleDelayedRequest accepts an omitted id). A NULL can never equal a
            // row's value, so no follow-up can be counted and the action fires, which is the
            // intent of the "fire if no follow-up action taken" comment below.
            None => (true, "no trigger event — fires".to_string()),
            Some(trigger_event_id) => {
                let count: i64 = sqlx::query_scalar::<_, Option<i64>>(
                    "SELECT COUNT(*) FROM delayed_actions WHERE tenant_id = $1 AND trigger_event_id = $2 AND executed = true"
                )
                .bind(action.tenant_id)
                .bind(trigger_event_id)
                .fetch_one(db)
                .await.unwrap_or(None).unwrap_or(0);
                (count == 0, format!("{count} follow-up actions executed"))
            }
        },
        _ => (false, "no condition type recorded".to_string()),
    };

    let mut executed = false;
    // Set only when the ACTION ran and failed. `executed` alone means "the condition was evaluated",
    // which is why a failure must travel beside it rather than being folded into it.
    let mut failure: Option<String> = None;
    if should_execute {
        tracing::info!(action = %action_id, %reason, "Condition met — executing delayed action");
        match (action.source_rule_id, action.entity_id) {
            // A row queued by a RULE runs the RULE's action, through the one executor.
            (Some(rule_id), Some(entity_id)) => {
                match sqlx::query_as::<_, AutomationRule>(concat!(
                    "SELECT ",
                    rule_columns!(),
                    " FROM automation_rules WHERE id = $1 AND tenant_id = $2"
                ))
                .bind(rule_id)
                .bind(action.tenant_id)
                .fetch_optional(db)
                .await
                {
                    // PAUSED while this row waited: the rule is re-read here, AFTER the queue row
                    // was fetched, so a pause that committed in between wins. Nothing is sent; the
                    // tail UPDATE marks the row executed with `executed: false` and this reason.
                    Ok(Some(rule)) if !rule.is_active => {
                        reason = "rule paused - not sent".to_string();
                        tracing::info!(
                            rule = %rule_id, action = %action_id,
                            "Delayed action's rule is paused — not sent"
                        );
                    }
                    Ok(Some(mut rule)) => {
                        // The QUEUED copy wins: a rule edited between queueing and firing must not
                        // silently change what the customer was promised at trigger time.
                        rule.action_type = action.action_type.clone();
                        rule.action_config = action.action_config.clone();
                        let entity_type = action
                            .entity_type
                            .clone()
                            .unwrap_or_else(|| "contact".to_string());
                        // STOP RE-CHECK IMMEDIATELY BEFORE THE SEND (kanban t_1f2acf89): a reply,
                        // booking, purchase, opt-out or stage stop that landed after this row was
                        // queued blocks it here, not only at scheduling time.
                        let block = crate::automation::stop_rules::pre_send_block_reason(
                            db,
                            action.tenant_id,
                            &rule,
                            &entity_type,
                            entity_id,
                            &action.condition_config,
                        )
                        .await;
                        if let Some(stop_reason) = block {
                            reason = stop_reason;
                            tracing::info!(
                                rule = %rule_id, action = %action_id,
                                "Stop rule blocked a queued send — not sent"
                            );
                        } else {
                            match crate::automation::actions::execute_action(
                                db,
                                &rule,
                                action.tenant_id,
                                &entity_type,
                                entity_id,
                            )
                            .await
                            {
                                Ok(()) => {
                                    executed = true;
                                    let _ = sqlx::query(
                                        "UPDATE automation_rules \
                                        SET execution_count = COALESCE(execution_count, 0) + 1, \
                                            last_executed_at = now() \
                                      WHERE id = $1",
                                    )
                                    .bind(rule_id)
                                    .execute(db)
                                    .await;
                                }
                                Err(e) => {
                                    tracing::warn!(rule = %rule_id, action = %rule.action_type, error = %e, "Delayed automation action failed");
                                    // THE FAILURE IS KEPT, not just logged (measured 2026-12-11): the row
                                    // was marked executed with the CONDITION's reason and no error, so a
                                    // follow-up task that was never written read as "executed" in the
                                    // console and the only trace of the failure was a log line that
                                    // rotated away. `result.error` is what makes it visible and countable.
                                    failure = Some(e.to_string());
                                    let _ = sqlx::query(
                                        "UPDATE automation_rules \
                                        SET execution_count = COALESCE(execution_count, 0) + 1, \
                                            last_executed_at = now() \
                                      WHERE id = $1",
                                    )
                                    .bind(rule_id)
                                    .execute(db)
                                    .await;
                                }
                            }
                        }
                    }
                    // The rule was deleted while the action waited: run nothing, record why.
                    Ok(None) => {
                        tracing::info!(rule = %rule_id, "Delayed action's rule was deleted — skipped");
                    }
                    Err(e) => {
                        tracing::warn!(rule = %rule_id, error = %e, "Could not load delayed action's rule")
                    }
                }
            }
            // Legacy rows (monitoring, checklists, the public API) keep their own executor.
            _ => {
                execute_action(
                    db,
                    action.tenant_id,
                    action.id,
                    &action.action_type,
                    &action.action_config,
                    action.entity_id,
                    &serde_json::Value::Null,
                )
                .await;
                executed = true;
            }
        }
    }

    // THE WELCOME LEDGER (kanban t_13b56431): a claimed welcome that actually left the queue is
    // stamped; one that did not (rule paused, stop rule, send failed, rule deleted) gives its claim
    // back, so nobody is marked welcomed for a message they never received.
    if let (Some(rule_id), Some(entity_id)) = (action.source_rule_id, action.entity_id) {
        if executed {
            crate::lists::welcome::mark_sent(db, action.tenant_id, rule_id, entity_id).await;
        } else {
            crate::lists::welcome::release(db, action.tenant_id, rule_id, entity_id).await;
        }
    }

    // Mark as executed regardless — condition already evaluated. `result` records WHY, so the
    // evidence for "this follow-up was suppressed because the contact replied" is a row, not a log
    // line that rotated away.
    let _ = sqlx::query(
        "UPDATE delayed_actions SET executed = true, result = $2, updated_at = NOW() WHERE id = $1",
    )
    .bind(action_id)
    .bind(json!({
        "condition": action.condition_type,
        "reason": reason,
        "executed": executed,
        "contact_id": contact_id,
        // Present ONLY when the action ran and failed, so the console can say "this follow-up did
        // not happen" instead of rendering a silent success.
        "error": failure,
    }))
    .execute(db)
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_token_collapses_names_the_same_way() {
        assert_eq!(
            product_token("Missed Call Respondr"),
            "missed-call-respondr"
        );
        assert_eq!(
            product_token("  missed-call-respondr  "),
            "missed-call-respondr"
        );
        assert_eq!(product_token("AI Communities"), "ai-communities");
        assert_eq!(product_token("Blog to Audio!"), "blog-to-audio");
        assert_eq!(product_token("---"), "");
    }

    #[test]
    fn purchase_filter_matches_service_slug_and_any_product() {
        let ada = PurchaseSubject::from_parts(
            None,
            &["Missed Call Respondr", "missed-call-respondr", "MCR-1"],
        );
        // A rule with no product filter fires on every purchase (also with no product known).
        assert!(purchase_filter_matches(&json!({}), Some(&ada)));
        assert!(purchase_filter_matches(&json!({}), None));
        // "service" written as a slug matches the product's name / slug / SKU.
        assert!(purchase_filter_matches(
            &json!({"service": "missed-call-respondr"}),
            Some(&ada)
        ));
        assert!(purchase_filter_matches(
            &json!({"service": "Missed Call Respondr"}),
            Some(&ada)
        ));
        assert!(purchase_filter_matches(
            &json!({"product_slug": "mcr-1"}),
            Some(&ada)
        ));
        // Another service does not match, and a product rule never fires on an unknown product.
        assert!(!purchase_filter_matches(
            &json!({"service": "brandix"}),
            Some(&ada)
        ));
        assert!(!purchase_filter_matches(
            &json!({"service": "missed-call-respondr"}),
            None
        ));
    }

    #[test]
    fn purchase_filter_matches_product_id() {
        let id = Uuid::new_v4();
        let subject = PurchaseSubject::from_parts(Some(id), &["Brandix"]);
        assert!(purchase_filter_matches(
            &json!({"product_id": id.to_string()}),
            Some(&subject)
        ));
        assert!(!purchase_filter_matches(
            &json!({"product_id": Uuid::new_v4().to_string()}),
            Some(&subject)
        ));
        // A non-UUID value written as product_id is compared to the names instead.
        assert!(purchase_filter_matches(
            &json!({"product_id": "brandix"}),
            Some(&subject)
        ));
        assert!(!purchase_filter_matches(
            &json!({"product_id": "ada"}),
            Some(&subject)
        ));
    }
}
