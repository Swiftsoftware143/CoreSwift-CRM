use super::actions;
use super::models::{rule_columns, AutomationRule};
use crate::errors::AppError;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// How long a rule waits before its action runs, in MINUTES, read from `trigger_config`.
///
/// Two spellings are accepted because the console writes the second and an API caller may write the
/// first: `{"delay_minutes": 90}`, or `{"delay": {"value": 3, "unit": "days"}}`. A bare number in
/// `delay` is minutes. Anything unreadable is 0 (fire on match) — never a default the caller did not
/// ask for, because a silent 5-minute wait on a "send instantly" rule is undebuggable.
pub fn delay_minutes(cfg: &Value) -> i64 {
    let raw = if let Some(m) = cfg.get("delay_minutes").and_then(|v| v.as_i64()) {
        m
    } else if let Some(o) = cfg.get("delay").and_then(|v| v.as_object()) {
        let value = o.get("value").and_then(|v| v.as_i64()).unwrap_or(0);
        match o.get("unit").and_then(|v| v.as_str()).unwrap_or("minutes") {
            "seconds" | "second" | "s" => (value + 59) / 60,
            "hours" | "hour" | "h" => value * 60,
            "days" | "day" | "d" => value * 1440,
            _ => value,
        }
    } else if let Some(m) = cfg.get("delay").and_then(|v| v.as_i64()) {
        m
    } else {
        0
    };
    // Cap at 10 years in minutes: make_interval takes an i32, and a nonsensical value must not wrap.
    raw.clamp(0, 5_256_000)
}

/// The rule's wait in SECONDS.
///
/// `trigger_config.delay_seconds` is the exact spelling a list welcome automation writes (60 means
/// 60), so a 60-second welcome is not rounded up to a minute and then delayed again by the sender's
/// tick. Every other rule keeps the historical `delay_minutes` spelling.
pub fn delay_seconds(cfg: &Value) -> i64 {
    if let Some(s) = cfg.get("delay_seconds").and_then(|v| v.as_i64()) {
        return s.clamp(0, 31_536_000);
    }
    delay_minutes(cfg).saturating_mul(60)
}

/// The rule's condition, read from `trigger_config.condition`.
///
/// `{"type":"no_reply"}` means "only act if THIS contact has not replied since the trigger". A
/// string shorthand (`"no_reply"`) is accepted. `no_event` may name `expected_event`. Absent = no
/// condition (act when the wait elapses).
pub fn condition_of(cfg: &Value) -> Option<(String, Value)> {
    match cfg.get("condition")? {
        Value::String(s) if !s.is_empty() => Some((s.clone(), json!({}))),
        Value::Object(o) => {
            let t = o.get("type").and_then(|v| v.as_str())?.to_string();
            let mut extra = o.clone();
            extra.remove("type");
            Some((t, Value::Object(extra)))
        }
        _ => None,
    }
}

/// What happened when a trigger matched a rule.
#[derive(Debug, PartialEq, Eq)]
pub enum FireOutcome {
    /// The action ran before this call returned.
    Executed,
    /// The action was queued in `delayed_actions` — the engine must NOT run it now.
    Scheduled,
}

async fn count_fire(db: &PgPool, rule_id: Uuid) {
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

/// Run a rule that matched: immediately, or through the delay queue.
///
/// THE ONE PLACE a matched rule turns into work (kanban t_990c386e). Before this, all four trigger
/// evaluators called `actions::execute_action` directly, so a rule could not wait — there was
/// nowhere to put the wait. Now:
///
///   * no delay and no condition  -> execute now, exactly as before (no behaviour change);
///   * a delay (`trigger_config.delay_minutes`) and/or a condition
///     (`trigger_config.condition`)  -> ONE `delayed_actions` row, due at now + delay, carrying the
///     rule id, the trigger's entity and the condition. The 60-second worker pass evaluates it, so
///     the engine never treats "wait 3 days" as "fire now".
///   * `force_schedule` is for the clock-driven triggers (`date.renewal`, `contact.inactive`): they
///     have no event to react to and their queue row is also the ledger that stops the same contact
///     being re-queued on every scan, so they always go through the queue even with a 0 delay.
pub async fn fire_rule(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    force_schedule: bool,
) -> Result<FireOutcome, AppError> {
    let delay = delay_seconds(&rule.trigger_config);
    let condition = condition_of(&rule.trigger_config);
    let is_welcome = crate::lists::welcome::is_welcome_rule(rule);

    // A PRESET AUTOMATION (kanban t_1f2acf89) carries its whole sequence in
    // `preset_snapshot.steps`: every step is queued at once — each with its own offset, its own
    // message and the stop-ledger high-water mark — so a later stop cancels/marks them all.
    let steps = crate::automation::presets::snapshot_steps(rule);
    if !steps.is_empty() {
        let queued =
            queue_preset_steps(db, rule, tenant_id, entity_type, entity_id, &steps, None).await?;
        if queued > 0 {
            count_fire(db, rule.id).await;
        }
        return Ok(FireOutcome::Scheduled);
    }

    // A WELCOME RULE IS ALWAYS QUEUED, even at a 0-second wait: its queue row is the ledger that
    // proves the contact was welcomed (a 0s welcome used to run inline, leave no row, and so could
    // not be blocked from firing again — not even on the SAME list).
    if force_schedule || delay > 0 || condition.is_some() || is_welcome {
        // A WELCOME AUTOMATION FIRES AT MOST ONCE PER CONTACT IN THIS ACCOUNT (David, 2026-12-26,
        // and 2026-12-28: "a person must not get multiple welcome emails"). The per-channel queue
        // check this replaces could not say no to a second CHANNEL; `contact_welcomes` can — the
        // INSERT below is the claim (PRIMARY KEY tenant_id, contact_id), so the first arrival owns
        // the one welcome and a second list join, a re-add or an import has nothing left to claim.
        // Every other rule keeps its existing semantics — the scan triggers deliberately re-queue
        // after their recheck window.
        if is_welcome
            && !crate::lists::welcome::claim(db, tenant_id, rule.id, &rule.action_type, entity_id)
                .await
        {
            tracing::info!(
                rule = %rule.id, contact = %entity_id,
                "welcome already handled for this contact in this account — not queued again"
            );
            return Ok(FireOutcome::Scheduled);
        }
        let (condition_type, mut condition_config) = match condition {
            Some((t, extra)) => (t, extra),
            None => ("timeout".to_string(), json!({})),
        };
        let cfg = condition_config
            .as_object_mut()
            .ok_or(AppError::Validation("condition must be an object".into()))?;
        // The subject is carried ON THE ROW (entity_type/entity_id) and repeated in the condition so
        // a reader of the queue can tell what it is about without joining anything.
        cfg.insert("entity_type".into(), json!(entity_type));
        cfg.insert("entity_id".into(), json!(entity_id));
        if entity_type == "contact" {
            cfg.insert("contact_id".into(), json!(entity_id));
        }
        // "since" is the trigger instant. It is what makes the no-reply check about THIS firing
        // rather than about the contact's whole history.
        cfg.insert("since".into(), json!(chrono::Utc::now()));
        if condition_type == "no_event" && !cfg.contains_key("expected_event") {
            cfg.insert("expected_event".into(), json!("email.reply"));
        }

        let queued_id = Uuid::new_v4();
        let queued = sqlx::query(
            "INSERT INTO delayed_actions \
                (id, tenant_id, source_rule_id, action_type, action_config, entity_type, entity_id, \
                 condition_type, condition_config, execute_at, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, \
                     now() + make_interval(secs => $10), now(), now())",
        )
        .bind(queued_id)
        .bind(tenant_id)
        .bind(rule.id)
        .bind(&rule.action_type)
        .bind(&rule.action_config)
        .bind(entity_type)
        .bind(entity_id)
        .bind(&condition_type)
        .bind(&condition_config)
        .bind(delay as i32)
        .execute(db)
        .await;
        if let Err(e) = queued {
            // A claimed welcome that could not be queued gives the claim back: the person was never
            // welcomed, and the next arrival may try again.
            if is_welcome {
                crate::lists::welcome::release(db, tenant_id, rule.id, entity_id).await;
            }
            return Err(e.into());
        }

        // WAKE AT THE DUE INSTANT. The 60-second worker pass is the backstop, but a 60-second
        // welcome read by that pass alone lands somewhere in 60–120s, and David's whole point is
        // that under a minute feels immediate. A short wait therefore gets its own timer; a long
        // one (days) is left to the pass so a restart cannot leave thousands of sleeping tasks.
        if delay <= 600 {
            let secs = delay.max(0) as u64;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
                crate::automation::wake::wake_due();
            });
        }

        tracing::info!(
            rule = %rule.id, delay_seconds = delay, condition = %condition_type,
            entity = %entity_id, "Automation queued (delay/condition), not executed now"
        );
        return Ok(FireOutcome::Scheduled);
    }

    actions::execute_action(db, rule, tenant_id, entity_type, entity_id).await?;
    count_fire(db, rule.id).await;
    Ok(FireOutcome::Executed)
}

/// Fire a tenant's `TagAdded` / `TagRemoved` automations.
///
/// WHO CALLS THIS — the rule decided in kanban t_56dddec2. Read it before touching any
/// `tag_assignments` writer, and before "fixing" a site that deliberately does not call it:
///
/// * FIRE: a tag assignment **a caller asked this app to make**, and only when the row ACTUALLY
///   came into existence — gate on `rows_affected() > 0`, because every one of these statements is
///   `ON CONFLICT DO NOTHING` and a repeat must not re-fire:
///   `POST /api/tags/assign` and `DELETE /api/tags/assign/:id` (src/tags/handlers.rs), the webhook
///   `tags.assign` / `tags.unassign` actions (src/webhook/actions.rs), the hub lead intake
///   `POST /api/external/contacts` (src/external_api.rs), the satellite capture
///   `POST /inbound/.../contact-sync` (src/inbound/handlers.rs), the inbound tag sync
///   `POST /api/v1/webhooks/cross-app/tag-sync` (`tags` and `removed_tags`,
///   src/webhooks/cross_app_tag_sync.rs) and `POST /api/internal/tags/assign`
///   (src/tags/internal_handler.rs).
/// * NO-FIRE, on purpose — do NOT add a call at these three kinds of site:
///   1. a rule/scoring ACTION that writes a tag (`exec_add_tag` / `exec_remove_tag` in
///      src/automation/actions.rs, the `add_tag` arm in src/events/dispatcher.rs, the `assign_tag`
///      arm in src/scoring/engine.rs). They are executed BY this evaluator
///      (`evaluate_tag_triggers` -> `actions::execute_action`), so fanning out from them would
///      re-enter the engine that invoked them — a TagAdded rule whose action is AddTag would
///      chain forever.
///   2. tag LIFECYCLE (src/tags/internal_handler.rs `internal_delete_tag`): deleting the tag
///      object takes its assignment rows with it via `ON DELETE CASCADE`. The tenant asked to
///      delete a tag, not to remove a tag from N contacts.
///   3. tenant PROVISIONING (src/tag_provision_handler.rs): the tenant is created by the same
///      request, so the `Free` marker applied there is the new tenant's birth state, and it
///      provably has no rule to fire (measured: 0 `automation_rules` for that tenant).
pub async fn fire_tag_trigger(
    db: &PgPool,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    tag_id: Uuid,
    trigger_type: &str,
) {
    if let Err(e) =
        evaluate_tag_triggers(db, tenant_id, entity_type, entity_id, tag_id, trigger_type).await
    {
        tracing::error!("Tag trigger eval error: {e:?}");
    }
    // The canvas hears the same tag (Card 22, INSTALL.md step 5) — only for a contact, and only on
    // an ADD (a tag coming off is not the `tag_added` block).
    if entity_type == "contact" && trigger_type != "tag_removed" {
        crate::canvas_host::fire_tag_added(db, tenant_id, entity_id, tag_id).await;
    }

    // A TAG ASSIGNMENT ALSO STARTS THE CAMPAIGNS THAT NAME THE TAG (kanban t_e4e903cf).
    //
    // `email_campaign_triggers` used to be read by nothing, so "tag a lead and the sequence starts"
    // was false. This is the single fan-out point every caller-requested tag assignment already goes
    // through, so the campaigns are served here rather than in each writer. It is NOT the automation
    // evaluator: `campaigns::enrol` writes one enrolment row and never re-enters a rule, so it cannot
    // chain the way a TagAdded -> AddTag rule can, and the no-fire sites below may call it directly.
    if trigger_type == "TagAdded" {
        match crate::campaigns::enrol::enrol_for_tag(db, tenant_id, entity_type, entity_id, tag_id)
            .await
        {
            Ok(created) if created > 0 => tracing::info!(
                tenant = %tenant_id, entity = %entity_id, tag = %tag_id, enrolments = created,
                "tag assignment enrolled the contact into a campaign"
            ),
            Ok(_) => {}
            // A failed enrolment is LOUD. This feature shipped dead once because nothing read the
            // trigger rows; an error folded into `0` would be the same silence with better manners.
            Err(e) => tracing::error!(
                tenant = %tenant_id, entity = %entity_id, tag = %tag_id,
                error = %e, "tag assignment could not enrol the contact into its campaigns"
            ),
        }
    }
}

/// Does this account's plan include automations at all?
///
/// ONE question, asked in ONE place, because the three trigger paths were answering it differently:
/// measured 2026-11-20, the tag path refused to fire for a workspace whose plan carries no automations,
/// while the list path and the score path did not — so the same workspace could run an automation
/// through a list that it could not run through a tag. A gate that only some doors check is not a gate.
///
/// `pub(crate)` since kanban t_990c386e: the event dispatcher and the clock scanner ask the same
/// question through this function rather than re-implementing it.
pub(crate) async fn automations_enabled(db: &PgPool, tenant_id: Uuid) -> bool {
    match crate::module_registry::resolve(db, tenant_id, "automation").await {
        Ok(m) => m.enabled,
        Err(e) => {
            tracing::warn!(tenant = %tenant_id, error = %e,
                "automation entitlement could not be resolved; refusing to fire (fail closed)");
            false
        }
    }
}

/// May THIS rule run, given whether the account's plan sells the automation builder?
///
/// The default behavioural cadence is ON for every workspace (David, 2026-12-04): a new account
/// must arrive with follow-up already running, and the `free` plan's `modules` row does not sell
/// the builder — measured on live 2026-12-04, `plan_modules.enabled` is false for `automation` on
/// `free`. Without this arm the seeded cadence would be decorative on exactly the accounts that
/// need it most, which is the "label with no emitter" defect one layer up.
///
/// Everything a CUSTOMER authored stays gated: the exemption reads the marker on the RULE, never
/// the tenant, so buying the builder is still what lets you write your own rules.
pub(crate) fn rule_allowed(automations: bool, rule: &AutomationRule) -> bool {
    automations || super::defaults::is_default_cadence(rule)
}

/// Whether this workspace can send a text at all, and where through.
///
/// The fleet has ONE SMS door — MissedCall Respondr's `POST /api/v1/sms/send` — and CoreSwift
/// reaches it with the workspace's own stored connection. The list screen shows this verbatim, so
/// "SMS is on but nothing went" always has a visible reason instead of looking like a bug.
pub async fn sms_gateway_ready(db: &PgPool, tenant_id: Uuid) -> Value {
    let row: Option<(String, Value, Option<String>)> = sqlx::query_as(
        "SELECT status, credentials, NULLIF(credentials->>'base_url', '') \
           FROM app_connections \
          WHERE tenant_id = $1 AND app_slug IN \
                ('missedcall-responder', 'missedcallrespondr', 'missedcall_responder') \
          ORDER BY (status = 'connected') DESC, updated_at DESC LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();

    match row {
        Some((status, credentials, base_url)) => {
            let has_key = crate::native_apps::credentials::has_secret(&credentials);
            let connected = status == "connected" && has_key && base_url.is_some();
            json!({
                "connected": connected,
                "base_url": base_url,
                "reason": if connected {
                    Value::Null
                } else if !has_key {
                    json!("the MissedCall Respondr connection has no stored API key")
                } else if base_url.is_none() {
                    json!("the MissedCall Respondr connection has no address")
                } else {
                    json!(format!("the MissedCall Respondr connection is {}", status))
                },
            })
        }
        None => json!({
            "connected": false,
            "base_url": Value::Null,
            "reason": "this account has not connected the fleet SMS gateway (MissedCall Respondr)",
        }),
    }
}

pub async fn evaluate_tag_triggers(
    db: &PgPool,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    tag_id: Uuid,
    trigger_type: &str,
) -> Result<(), AppError> {
    // PLAN GATE (migration 114, kanban t_9b2e0c3e) — the "Enterprise automations" half of the Tags
    // row in the plan table. This evaluator is reached from the TAG paths (src/tags/triggers.rs, the
    // `tags.assign` webhook actions, the satellite tag sync, the internal tag assign), NOT from the
    // /api/automation router's `automation` gate — so without this check a workspace whose plan does
    // not include automations would keep firing every rule it had. Refusing here is a NO-FIRE, not an
    // error: the callers are fire-and-forget (`fire_tag_trigger`), and a plan without automations
    // simply runs none. The `no_plan` arm still grants (module_registry, ARM (a)).
    //
    // ASKED PER RULE, NOT PER TENANT (2026-12-04): the answer decides between "the plan denies
    // customer-authored automation" and "the default cadence runs anyway" — see `rule_allowed`.
    // AN IMPORT ON HOLD ENROLS NOBODY (importer INSTALL.md "Keep automations quiet"; David
    // 2026-12-30): a tag an unreleased import added must not start a follow-up. The hold ends when
    // the user presses "Allow automations", and missed enrolments are NOT backfilled.
    if entity_type == "contact" {
        let held: bool = sqlx::query_scalar("SELECT import_on_hold($1, $2)")
            .bind(entity_id)
            .bind(tag_id)
            .fetch_one(db)
            .await
            .unwrap_or(false);
        if held {
            return Ok(());
        }
    }

    let automations = automations_enabled(db, tenant_id).await;

    // Try matching the legacy trigger_type first, then the new style
    let trigger_types = match trigger_type {
        "TagAdded" => vec!["TagAdded", "tag.assigned"],
        "TagRemoved" => vec!["TagRemoved", "tag.unassigned"],
        _ => vec![trigger_type],
    };

    for tt in &trigger_types {
        let rules = sqlx::query_as::<_, AutomationRule>(concat!(
            "SELECT ", rule_columns!(), " FROM automation_rules WHERE tenant_id=$1 AND trigger_type=$2 AND is_active IS NOT FALSE"
        ))
        .bind(tenant_id).bind(tt).fetch_all(db).await?;

        for rule in rules {
            if !rule_allowed(automations, &rule) {
                continue;
            }
            // Check trigger_config for tag_id match
            // Supports both: {"tag_id": "<uuid>"} and {"tag_ids": ["<uuid>", ...]}
            let matches =
                if let Some(tid_str) = rule.trigger_config.get("tag_id").and_then(|v| v.as_str()) {
                    if let Ok(conf_tid) = Uuid::parse_str(tid_str) {
                        conf_tid == tag_id || tid_str == "*"
                    } else {
                        false
                    }
                } else if let Some(tag_ids) = rule
                    .trigger_config
                    .get("tag_ids")
                    .and_then(|v| v.as_array())
                {
                    tag_ids
                        .iter()
                        .any(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()) == Some(tag_id))
                } else {
                    false
                };

            if matches {
                // A failing action used to be dropped here (`let _ =`), so an AddTag that tripped
                // tag_assignments' unique constraint was a silent no-op with no operator signal.
                // A RULE THAT RAN MUST SAY SO (measured 2026-11-21): the action executed and the
                // contact got the tag it was told to apply, while `execution_count` stayed 0 - so the
                // one number an owner uses to ask "is this automation working?" reported that it never
                // ran. Both counters are now written here, on success and on failure, because a rule
                // that fires and fails is not the same as a rule nobody triggered.
                //
                // Delay/condition (kanban t_990c386e): `fire_rule` either executes now (and counts)
                // or QUEUES the action and returns Scheduled — a queued action must not be counted
                // here, or "executed 1" would be reported for a mail that has not been sent yet. The
                // worker counts it when it actually runs.
                match fire_rule(db, &rule, tenant_id, entity_type, entity_id, false).await {
                    Ok(_) => {}
                    Err(e) => {
                        tracing::warn!(rule = %rule.id, action = %rule.action_type, error = %e, "Automation action failed");
                        count_fire(db, rule.id).await;
                    }
                }
            }
        }
    }
    Ok(())
}

/// Fire the workspace's ScoreChanged automations for a contact that just landed in a new band.
///
/// BOXED on purpose: a ScoreChanged automation can itself adjust points (`scoring.update`), which
/// runs back through `scoring::engine::add_manual_points` and lands here again. Awaiting the
/// `scoring.update` path statically makes the async call graph a cycle (E0733 / the Send check
/// cannot close), so the future is type-erased behind a Box. The runtime depth is still bounded
/// by the rule's own trigger (a band change) — a rule that never changes the band never re-enters.
pub fn fire_score_trigger<'a>(
    db: &'a PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    total_score: i32,
    category: &'a str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    let category = category.to_string();
    Box::pin(async move {
        let category = category.as_str();
        let automations = automations_enabled(db, tenant_id).await;
        let Ok(rules) = sqlx::query_as::<_, AutomationRule>(concat!("SELECT ", rule_columns!(), " FROM automation_rules WHERE tenant_id=$1 AND trigger_type='ScoreChanged' AND is_active IS NOT FALSE"))
        .bind(tenant_id).fetch_all(db).await else { return };
        for rule in rules {
            // Per-rule (2026-12-04): the default cadence is on for every plan; a customer's own
            // ScoreChanged rule still needs the automation module.
            if !rule_allowed(automations, &rule) {
                continue;
            }
            let should = match rule.trigger_config.get("category").and_then(|v| v.as_str()) {
                Some(cat) => cat == category,
                None => {
                    let min = rule
                        .trigger_config
                        .get("min_score")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(i64::MIN);
                    let max = rule
                        .trigger_config
                        .get("max_score")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(i64::MAX);
                    (total_score as i64) >= min && (total_score as i64) <= max
                }
            };
            if should {
                // Same as the tag path: a dropped action error left no trace anywhere, and a delay or a
                // condition must queue instead of firing (kanban t_990c386e).
                if let Err(e) = fire_rule(db, &rule, tenant_id, "contact", contact_id, false).await
                {
                    tracing::warn!(rule = %rule.id, action = %rule.action_type, error = %e, "Automation action failed");
                }
            }
        }
    })
}

pub async fn fire_list_trigger(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    list_id: Uuid,
    trigger_type: &str,
) {
    // THE ACCOUNT WELCOME (kanban t_13b56431): a list join may be the moment a person ARRIVES in
    // the account — the one welcome goes here when the account has one switched on (and only if
    // its audience includes this person). The ledger row decides; a second list never re-welcomes.
    if trigger_type == "ListAdded" {
        crate::lists::welcome::on_list_joined(db, tenant_id, contact_id).await;
    }
    // The entitlement question, asked here too (see `automations_enabled`): without it this path was
    // the way around the gate the tag path honours. Per-rule since 2026-12-04 (the default cadence
    // runs on every plan).
    let automations = automations_enabled(db, tenant_id).await;
    // `trigger_type` is a plain varchar(50) column — the dropped `::trigger_type` cast named an
    // enum type that does not exist in this database (42704), which silently turned every
    // list-triggered rule into a no-op (the `let Ok(...) else { return }` below swallowed it).
    let Ok(rules) = sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        // EMAIL BEFORE TEXT ON THE SAME JOIN, so which channel carries a person's one welcome is
        // the same answer every time: both channels of a list are welcome rules, only the first
        // one evaluated can queue (see `fire_rule`), and without an order that pick was whatever
        // the heap returned — a rule row that gets edited moves, so it could flip channel.
        " FROM automation_rules WHERE tenant_id=$1 AND trigger_type=$2 AND is_active IS NOT FALSE \
          ORDER BY (action_type = 'send_email') DESC, created_at ASC"
    ))
    .bind(tenant_id)
    .bind(trigger_type)
    .fetch_all(db)
    .await
    else {
        return;
    };
    for rule in rules {
        if !rule_allowed(automations, &rule) {
            continue;
        }
        if let Some(lid_str) = rule.trigger_config.get("list_id").and_then(|v| v.as_str()) {
            if let Ok(conf_lid) = Uuid::parse_str(lid_str) {
                if conf_lid == list_id {
                    // PER-LIST NEWSLETTER OPT-OUT (kanban t_a332b4b2): an address that left THIS
                    // newsletter list is not queued onto its automations again — a dynamic refresh
                    // or a re-add must not re-mail them. Subscribing through the public door clears
                    // the opt-out first, so a genuine re-subscribe still gets its welcome.
                    if trigger_type == "ListAdded" {
                        let address = sqlx::query_scalar::<_, Option<String>>(
                            "SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2",
                        )
                        .bind(contact_id)
                        .bind(tenant_id)
                        .fetch_optional(db)
                        .await
                        .ok()
                        .flatten()
                        .flatten();
                        if let Some(address) = address {
                            if crate::newsletter_public::list_opted_out(
                                db, tenant_id, list_id, &address,
                            )
                            .await
                            {
                                tracing::info!(
                                    rule = %rule.id, contact = %contact_id,
                                    "list automation skipped: address opted out of this newsletter list"
                                );
                                continue;
                            }
                        }
                    }
                    // A WELCOME TEXT'S TWO GATES, BEFORE ANYTHING IS QUEUED (David, 2026-12-11).
                    // A phone number alone is not consent (TCPA), and a 60-second welcome that
                    // lands at 23:40 must wait for the contact's morning — visible on the schedule,
                    // never silently dropped.
                    let mut rule = rule.clone();
                    if crate::lists::welcome::is_welcome_rule(&rule)
                        && rule.action_type == crate::lists::welcome::CHANNEL_SMS
                    {
                        let subject =
                            crate::lists::welcome::sms_subject(db, tenant_id, contact_id).await;
                        let Ok(Some(subject)) = subject else { continue };
                        if subject.phone.is_none() || !subject.sms_opt_in {
                            tracing::info!(
                                rule = %rule.id, contact = %contact_id,
                                "welcome text not queued: no number or no recorded SMS opt-in"
                            );
                            continue;
                        }
                        let now = chrono::Utc::now();
                        let tz = match subject.timezone.as_deref() {
                            Some(t) => t.to_string(),
                            None => crate::lists::welcome::workspace_tz(db, tenant_id).await,
                        };
                        let allowed = crate::lists::welcome::next_allowed_instant(now, &tz);
                        let wait =
                            crate::lists::welcome::wait_seconds(&rule.trigger_config.clone());
                        let due = now + chrono::Duration::seconds(wait);
                        if let Value::Object(cfg) = &mut rule.trigger_config {
                            if due < allowed {
                                // ROUND THE WAIT UP, never down (kanban t_ea3474c1). The queue row's
                                // due time is `now + delay_seconds`, so truncating the sub-second
                                // part of the wait scheduled a 09:00 text at 08:59:59 — one second
                                // before the window the deferral exists to respect. Measured
                                // 2026-12-12: an evening join deferred to 08:59:59 local.
                                let remaining = allowed - now;
                                let whole = remaining.num_seconds();
                                let deferred = if remaining > chrono::Duration::seconds(whole) {
                                    whole + 1
                                } else {
                                    whole
                                }
                                .max(0);
                                cfg.insert("delay_seconds".into(), json!(deferred));
                                cfg.insert("deferred_for_quiet_hours".into(), json!(true));
                                cfg.insert("deferred_until".into(), json!(allowed.to_rfc3339()));
                                // The queue row keeps the reason: `condition.timeout` with the deferral
                                // beside it, so the console can say "text queued for 09:00" instead of
                                // the row looking late for no reason.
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
                    if let Err(e) =
                        fire_rule(db, &rule, tenant_id, "contact", contact_id, false).await
                    {
                        tracing::warn!(rule = %rule.id, action = %rule.action_type, error = %e, "Automation action failed");
                    }
                }
            }
        }
    }
}

/// Fire a tenant's `StageChanged` automations when a DEAL enters a stage.
///
/// The label has been accepted by `POST /api/automation/rules` since the engine shipped, but
/// nothing emitted it: measured 2026-11-20, `grep -rn StageChanged src/` found the rule-creation
/// validation and no caller, so every StageChanged rule a customer wrote was decorative. This is
/// the emitter, reached from the ONE deal writer (`crate::deals::writer::fire_stage_hooks`) — a
/// stage move, a status transition that lands on a closed stage, and an API push onto a stage all
/// pass through it.
///
/// WHO CALLS THIS: only `fire_stage_hooks`, and only when the stage carries an active
/// `deal_stage_automations` row with `action_kind = 'workflow'`. That opt-in is deliberate: a
/// stage with no hook must not run a rule somebody wrote months ago for a different stage.
pub async fn fire_stage_trigger(
    db: &PgPool,
    tenant_id: Uuid,
    opportunity_id: Uuid,
    stage_id: Uuid,
    moved_by: Option<Uuid>,
) {
    if !automations_enabled(db, tenant_id).await {
        return;
    }
    // Legacy label first, then the dotted spelling, so a rule written either way fires.
    for trigger_type in ["StageChanged", "stage.changed"] {
        let Ok(rules) = sqlx::query_as::<_, AutomationRule>(concat!(
            "SELECT ",
            rule_columns!(),
            " FROM automation_rules WHERE tenant_id=$1 AND trigger_type=$2 AND is_active IS NOT FALSE"
        ))
        .bind(tenant_id)
        .bind(trigger_type)
        .fetch_all(db)
        .await
        else {
            return;
        };

        for rule in rules {
            let matches =
                if let Some(sid) = rule.trigger_config.get("stage_id").and_then(|v| v.as_str()) {
                    if sid == "*" {
                        true
                    } else {
                        Uuid::parse_str(sid)
                            .map(|id| id == stage_id)
                            .unwrap_or(false)
                    }
                } else if let Some(ids) = rule
                    .trigger_config
                    .get("stage_ids")
                    .and_then(|v| v.as_array())
                {
                    ids.iter()
                        .any(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()) == Some(stage_id))
                } else {
                    // A rule with no stage filter means "any stage" — that is the only sensible
                    // reading, and it makes the label usable without editing the rule first.
                    true
                };

            if matches {
                // A DEAL IS ABOUT A PERSON (measured 2026-11-21): the stage trigger passed the
                // opportunity itself, so an "AddTag" action tagged the DEAL and the customer never got
                // the tag — "won deal -> customer gets the Customer tag" was impossible to express.
                // The opportunity's contact is the subject when it has one; the deal stays the subject
                // only when the deal carries no contact.
                let contact: Option<Uuid> = sqlx::query_scalar(
                    "SELECT contact_id FROM opportunities WHERE id = $1 AND tenant_id = $2",
                )
                .bind(opportunity_id)
                .bind(tenant_id)
                .fetch_optional(db)
                .await
                .ok()
                .flatten()
                .flatten();
                let (entity_type, entity_id) = match contact {
                    Some(c) => ("contact", c),
                    None => ("opportunity", opportunity_id),
                };
                if let Err(e) = fire_rule(db, &rule, tenant_id, entity_type, entity_id, false).await
                {
                    tracing::warn!(
                        rule = %rule.id,
                        action = %rule.action_type,
                        moved_by = ?moved_by,
                        error = %e,
                        "Automation action failed"
                    );
                }
            }
        }
    }
}

// ── LINK-CLICKED TRIGGER, START/STOP AUTOMATION AND THE RE-ENTRY LEDGER (kanban t_30de16b1) ──────
//
// The Dec 26 link-tagging spec adds two trigger/action families:
//   * trigger "LinkClicked" / "link.clicked" — a REAL (non-bot) click on a tracked link fires the
//     rule. trigger_config may pin `link_id` (or `link_ids: [..]`) and/or `category`; absent = any
//     link click fires it.
//   * actions "StartAutomation" / "StopAutomation" — a rule can enter or stop another rule for the
//     same contact. `action_config.rule_id` names the target rule.
//
// LOOP PREVENTION: `automation_entries` is UNIQUE (rule_id, contact_id). An automation is entered
// ONCE per contact. A rule opts in to re-entry explicitly with `allow_reentry: true` in its
// trigger_config or action_config. Because tag-ACTION writes never fan a TagAdded trigger back out
// (existing rule, actions.rs), and every rule-to-rule hand-off goes through this ledger, a click ->
// automation -> tag -> automation cycle terminates.

/// Does this rule allow being entered more than once per contact?
pub(crate) fn allows_reentry(rule: &AutomationRule) -> bool {
    rule.trigger_config
        .get("allow_reentry")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || rule
            .action_config
            .get("allow_reentry")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
}

/// Insert the per-contact entry row. `Ok(false)` means the contact had already been entered.
pub(crate) async fn enter_once(
    db: &PgPool,
    tenant_id: Uuid,
    rule_id: Uuid,
    contact_id: Uuid,
    via: &str,
    source_link: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO automation_entries (id, tenant_id, rule_id, contact_id, entered_via, source_tracked_link_id) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (rule_id, contact_id) DO NOTHING \
         RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(rule_id)
    .bind(contact_id)
    .bind(via)
    .bind(source_link)
    .fetch_optional(db)
    .await?;
    Ok(id.is_some())
}

/// Enter one automation rule for a contact (the StartAutomation action and a link's own automation).
/// Returns `true` when the rule was entered and fired; `false` when it was already entered, inactive
/// or not permitted by the plan (all silent no-ops, logged).
pub async fn start_automation(
    db: &PgPool,
    tenant_id: Uuid,
    rule_id: Uuid,
    contact_id: Uuid,
    source_link: Option<Uuid>,
    via: &str,
) -> Result<bool, AppError> {
    let rule = sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE id = $1 AND tenant_id = $2 AND is_active IS NOT FALSE"
    ))
    .bind(rule_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let Some(rule) = rule else {
        tracing::info!(tenant = %tenant_id, rule = %rule_id, "start automation: rule missing, inactive, or another workspace's");
        return Ok(false);
    };
    let automations = automations_enabled(db, tenant_id).await;
    if !rule_allowed(automations, &rule) {
        return Ok(false);
    }
    if allows_reentry(&rule) {
        let _ = enter_once(db, tenant_id, rule.id, contact_id, via, source_link).await;
    } else if !enter_once(db, tenant_id, rule.id, contact_id, via, source_link).await? {
        tracing::info!(tenant = %tenant_id, rule = %rule.id, contact = %contact_id,
            "automation already entered for this contact — re-entry blocked");
        return Ok(false);
    }
    // Boxed: fire_rule -> action StartAutomation -> start_automation -> fire_rule is a real
    // async cycle; the compiler cannot size it (E0733), the same shape as the lists refresh box
    // in automation/actions.rs.
    match Box::pin(fire_rule(
        db, &rule, tenant_id, "contact", contact_id, false,
    ))
    .await
    {
        Ok(_) => Ok(true),
        Err(e) => {
            tracing::warn!(rule = %rule.id, error = %e, "start automation: action failed");
            Err(e)
        }
    }
}

/// Stop one automation for a contact: cancel every waiting step for that rule+contact and close the
/// entry (exited_at). Tag-triggered work that already ran stays recorded.
pub async fn stop_automation(
    db: &PgPool,
    tenant_id: Uuid,
    rule_id: Uuid,
    contact_id: Uuid,
) -> Result<u64, AppError> {
    let cancelled = sqlx::query(
        "UPDATE delayed_actions \
            SET cancelled = true, \
                status = 'cancelled', \
                result = jsonb_build_object('condition', condition_type, 'reason', 'automation stopped', 'executed', false), \
                updated_at = NOW() \
          WHERE source_rule_id = $1 AND tenant_id = $2 AND entity_id = $3 \
            AND executed = false AND cancelled = false",
    )
    .bind(rule_id)
    .bind(tenant_id)
    .bind(contact_id)
    .execute(db)
    .await?
    .rows_affected();
    sqlx::query(
        "UPDATE automation_entries SET exited_at = NOW() \
          WHERE tenant_id = $1 AND rule_id = $2 AND contact_id = $3 AND exited_at IS NULL",
    )
    .bind(tenant_id)
    .bind(rule_id)
    .bind(contact_id)
    .execute(db)
    .await?;
    Ok(cancelled)
}

/// Fire a tenant's LinkClicked automations for one REAL (non-bot) link click.
///
/// Runs inside the click's background task (tenant scope). Errors are logged, never returned to a
/// visitor who has already been redirected.
pub async fn fire_link_clicked_trigger(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    tracked_link_id: Uuid,
    category: &str,
) {
    let rules = match sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules \
          WHERE tenant_id = $1 AND trigger_type IN ('LinkClicked', 'link.clicked') \
            AND is_active IS NOT FALSE ORDER BY created_at"
    ))
    .bind(tenant_id)
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(tenant = %tenant_id, error = %e, "LinkClicked: could not load rules");
            return;
        }
    };
    if rules.is_empty() {
        return;
    }
    let automations = automations_enabled(db, tenant_id).await;
    for rule in rules {
        if !rule_allowed(automations, &rule) {
            continue;
        }
        let cfg = &rule.trigger_config;
        let matches = match cfg.get("link_id").and_then(|v| v.as_str()) {
            Some(s) if !s.trim().is_empty() && s != "*" => s
                .parse::<Uuid>()
                .map(|id| id == tracked_link_id)
                .unwrap_or(false),
            _ => match cfg.get("link_ids").and_then(|v| v.as_array()) {
                Some(arr) if !arr.is_empty() => arr.iter().filter_map(|v| v.as_str()).any(|s| {
                    s.parse::<Uuid>()
                        .map(|id| id == tracked_link_id)
                        .unwrap_or(false)
                }),
                _ => true,
            },
        };
        if !matches {
            continue;
        }
        if let Some(cat) = cfg.get("category").and_then(|v| v.as_str()) {
            if !cat.trim().is_empty() && !cat.eq_ignore_ascii_case(category) {
                continue;
            }
        }
        if allows_reentry(&rule) {
            let _ = enter_once(
                db,
                tenant_id,
                rule.id,
                contact_id,
                "link",
                Some(tracked_link_id),
            )
            .await;
        } else {
            match enter_once(
                db,
                tenant_id,
                rule.id,
                contact_id,
                "link",
                Some(tracked_link_id),
            )
            .await
            {
                Ok(true) => {}
                Ok(false) => {
                    tracing::debug!(rule = %rule.id, contact = %contact_id,
                        "LinkClicked: automation already entered — re-entry blocked");
                    continue;
                }
                Err(e) => {
                    tracing::warn!(rule = %rule.id, error = %e, "LinkClicked: entry ledger write failed");
                    continue;
                }
            }
        }
        if let Err(e) = fire_rule(db, &rule, tenant_id, "contact", contact_id, false).await {
            count_fire(db, rule.id).await;
            tracing::warn!(rule = %rule.id, action = %rule.action_type, error = %e,
                "LinkClicked automation action failed");
        }
    }
}

// ── preset sequence queueing (kanban t_1f2acf89) ───────────────────────────────────────────────

/// Queue every step of a preset sequence for one contact. Each row carries:
///   * its own `action_config` (the step's message or the rule's own action config),
///   * `condition_config.stop_seq` — the stop-ledger high-water mark at the moment it was queued,
///     so a stop that lands LATER blocks this row immediately before it would send, while an
///     automation started BY the stopping event (queued after the stop) keeps running.
/// Trigger-anchored steps outside sending hours wait for the next window; event-anchored steps
/// (an appointment, a due date, a renewal date) go out EARLIER, never after the event.
pub async fn queue_preset_steps(
    db: &PgPool,
    rule: &AutomationRule,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    steps: &[Value],
    anchor_start: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<usize, AppError> {
    use chrono::{Duration, Utc};
    let now = Utc::now();
    let baseline: i64 = if entity_type == "contact" {
        sqlx::query_scalar(
            "SELECT COALESCE(MAX(seq), 0) FROM automation_stops WHERE tenant_id = $1 AND contact_id = $2",
        )
        .bind(tenant_id)
        .bind(entity_id)
        .fetch_one(db)
        .await
        .unwrap_or(0)
    } else {
        0
    };
    let hours = crate::automation::presets::snapshot_hours(rule);
    let (start_h, end_h) = crate::automation::presets::window_of(&hours);
    let tz = if entity_type == "contact" {
        let name = crate::automation::presets::contact_tz(db, tenant_id, entity_id).await;
        crate::automation::presets::parse_tz(&name)
    } else {
        crate::automation::presets::parse_tz("America/New_York")
    };

    let total = steps.len();
    let mut queued = 0usize;
    for (i, st) in steps.iter().enumerate() {
        let anchor = st
            .get("anchor")
            .and_then(|v| v.as_str())
            .unwrap_or("trigger");
        let offset = st
            .get("offset_minutes")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let event_anchor = anchor != "trigger";
        let a_start = anchor_start.filter(|a| *a > now);
        if event_anchor && a_start.is_none() {
            // the event it is anchored to is already past — nothing useful to send
            continue;
        }
        let mut due = if event_anchor {
            a_start.unwrap_or(now) + Duration::minutes(offset)
        } else {
            now + Duration::minutes(offset)
        };
        due = if event_anchor {
            crate::automation::presets::clamp_earlier_window(due, tz, start_h, end_h)
        } else {
            crate::automation::presets::defer_window(due, tz, start_h, end_h)
        };
        if event_anchor {
            if let Some(a_start) = a_start {
                if due >= a_start {
                    due = a_start - Duration::minutes(1);
                }
            }
            if due <= now {
                due = now;
            }
        }

        let mut action_config = rule.action_config.clone();
        if let Some(obj) = action_config.as_object_mut() {
            for key in ["subject", "body"] {
                if let Some(v) = st.get(key).and_then(|v| v.as_str()) {
                    obj.insert(key.to_string(), json!(v));
                }
            }
            obj.insert("step_index".into(), json!(i));
            obj.insert("step_total".into(), json!(total));
        } else {
            action_config = json!({
                "subject": st.get("subject").cloned().unwrap_or_else(|| json!("")),
                "body": st.get("body").cloned().unwrap_or_else(|| json!("")),
                "step_index": i,
                "step_total": total
            });
        }
        let condition_config = json!({
            "entity_type": entity_type,
            "entity_id": entity_id,
            "contact_id": if entity_type == "contact" { json!(entity_id) } else { Value::Null },
            "since": now,
            "stop_seq": baseline,
            "preset_step": i,
            "anchor": anchor
        });
        sqlx::query(
            "INSERT INTO delayed_actions
                (id, tenant_id, source_rule_id, action_type, action_config, entity_type, entity_id,
                 condition_type, condition_config, execute_at, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'timeout', $8, $9, now(), now())",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(rule.id)
        .bind(&rule.action_type)
        .bind(&action_config)
        .bind(entity_type)
        .bind(entity_id)
        .bind(&condition_config)
        .bind(due)
        .execute(db)
        .await?;
        if entity_type == "contact" {
            let _ = sqlx::query(
                "INSERT INTO automation_entries (tenant_id, rule_id, contact_id, entered_via)
                 VALUES ($1, $2, $3, 'preset_trigger')
                 ON CONFLICT (rule_id, contact_id) DO NOTHING",
            )
            .bind(tenant_id)
            .bind(rule.id)
            .bind(entity_id)
            .execute(db)
            .await;
        }
        queued += 1;
    }
    Ok(queued)
}

/// A job was marked done (kanban t_7b2f3629): start every ACTIVE `JobDone` automation for this
/// contact — ONCE per contact per rule.
///
/// "Mark job done" pressed twice starts ONE automation: the mark itself is stamped once (the
/// caller only calls this on the first press) AND the entry ledger `automation_entries` has a
/// unique (rule_id, contact_id), so a second job for the same person cannot queue the same rule
/// twice. A DRAFT (`is_active = false`) ready-made automation is never matched — nothing is sent
/// until the operator turns it on. Returns the number of rules entered.
pub async fn fire_job_done(db: &PgPool, tenant_id: Uuid, contact_id: Uuid, via: &str) -> usize {
    let automations = automations_enabled(db, tenant_id).await;
    let rules = match sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE tenant_id = $1 AND trigger_type = 'JobDone' \
         AND is_active IS NOT FALSE ORDER BY execution_count ASC"
    ))
    .bind(tenant_id)
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "JobDone rules lookup failed");
            return 0;
        }
    };
    let mut started = 0usize;
    for rule in &rules {
        if !rule_allowed(automations, rule) {
            continue;
        }
        match enter_once(db, tenant_id, rule.id, contact_id, via, None).await {
            Ok(false) => continue, // this contact already entered this rule
            Ok(true) => {}
            Err(e) => {
                tracing::warn!(rule = %rule.id, error = %e, "JobDone entry could not be recorded");
                continue;
            }
        }
        match fire_rule(db, rule, tenant_id, "contact", contact_id, false).await {
            Ok(_) => started += 1,
            Err(e) => tracing::warn!(rule = %rule.id, error = %e, "JobDone rule failed"),
        }
    }
    started
}

/// An appointment was booked: start every active AppointmentBooked automation, its reminders
/// anchored on the appointment's start time.
pub async fn fire_appointment_booked(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    starts_at: chrono::DateTime<chrono::Utc>,
    calendar_id: Option<Uuid>,
) -> usize {
    let automations = automations_enabled(db, tenant_id).await;
    let rules = match sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE tenant_id = $1 AND trigger_type = 'AppointmentBooked' \
         AND is_active IS NOT FALSE ORDER BY execution_count ASC"
    ))
    .bind(tenant_id)
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "AppointmentBooked rules lookup failed");
            return 0;
        }
    };
    let mut n = 0usize;
    for rule in &rules {
        if !rule_allowed(automations, rule) {
            continue;
        }
        // "Starts when: appointment booked — on THIS calendar" (kanban t_1064fdee). A rule that
        // names a calendar only fires for that calendar; one that names none fires for any.
        if !calendar_matches(rule, calendar_id) {
            continue;
        }
        let steps = crate::automation::presets::snapshot_steps(rule);
        if steps.is_empty() {
            if let Err(e) = fire_rule(db, rule, tenant_id, "contact", contact_id, false).await {
                tracing::warn!(rule = %rule.id, error = %e, "AppointmentBooked rule failed");
            }
            continue;
        }
        match queue_preset_steps(
            db,
            rule,
            tenant_id,
            "contact",
            contact_id,
            &steps,
            Some(starts_at),
        )
        .await
        {
            Ok(q) if q > 0 => {
                count_fire(db, rule.id).await;
                n += q;
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(rule = %rule.id, error = %e, "appointment reminders could not be queued")
            }
        }
    }
    n
}

/// The appointment moved: the old reminders are CANCELLED and new ones are created for the new
/// time (a rescheduled appointment, a changed due date and a changed renewal date all do this).
pub async fn reschedule_appointment_reminders(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    new_starts_at: chrono::DateTime<chrono::Utc>,
) -> usize {
    let rules = match sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE tenant_id = $1 AND trigger_type = 'AppointmentBooked' \
         AND is_active IS NOT FALSE"
    ))
    .bind(tenant_id)
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "reschedule: appointment rules lookup failed");
            return 0;
        }
    };
    let mut moved = 0usize;
    for rule in &rules {
        let _ = sqlx::query(
            "UPDATE delayed_actions
                SET cancelled = true, updated_at = NOW(),
                    result = jsonb_build_object('reason', 'appointment rescheduled — reminder moved',
                                                'executed', false, 'cancelled', true)
              WHERE tenant_id = $1 AND source_rule_id = $2 AND entity_id = $3
                AND executed = false AND cancelled = false",
        )
        .bind(tenant_id)
        .bind(rule.id)
        .bind(contact_id)
        .execute(db)
        .await;
        let steps = crate::automation::presets::snapshot_steps(rule);
        if steps.is_empty() {
            continue;
        }
        match queue_preset_steps(
            db,
            rule,
            tenant_id,
            "contact",
            contact_id,
            &steps,
            Some(new_starts_at),
        )
        .await
        {
            Ok(q) => moved += q,
            Err(e) => {
                tracing::warn!(rule = %rule.id, error = %e, "moved reminders could not be queued")
            }
        }
    }
    if moved > 0 {
        let _ = sqlx::query(
            "INSERT INTO events (id, tenant_id, title, source, event_type, entity_type, entity_id, payload, created_at)
             VALUES (gen_random_uuid(), $1, 'Appointment moved — reminders moved with it', 'automation',
                     'automation_rescheduled', 'contact', $2, $3, NOW())",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .bind(json!({ "new_starts_at": new_starts_at }))
        .execute(db)
        .await;
    }
    moved
}

/// Does this rule's `trigger_config.calendar_id` accept this calendar?
///
/// Absent (or empty) = any calendar on the account. Present = ONLY that calendar. A rule that
/// names a calendar it no longer matches never fires, which is the honest reading of "on this one".
pub fn calendar_matches(rule: &AutomationRule, calendar_id: Option<Uuid>) -> bool {
    match rule
        .trigger_config
        .get("calendar_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => true,
        Some(want) => match (Uuid::parse_str(want), calendar_id) {
            (Ok(w), Some(actual)) => w == actual,
            _ => false,
        },
    }
}

/// A booking event that is NOT "booked" (kanban t_1064fdee, Card 19): the appointment was
/// rescheduled, cancelled, missed (no-show) or completed.
///
/// Each active rule of that trigger fires ONCE per booking event — the entry ledger
/// (`automation_entries`, unique per rule + contact) keeps a repeated event from queueing the same
/// automation twice — and a rule limited to one calendar (`trigger_config.calendar_id`) only fires
/// for that calendar.
pub async fn fire_booking_trigger(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    calendar_id: Uuid,
    trigger_type: &str,
    evidence: &str,
) -> usize {
    let automations = automations_enabled(db, tenant_id).await;
    let rules = match sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE tenant_id = $1 AND trigger_type = $2 \
         AND is_active IS NOT FALSE ORDER BY execution_count ASC"
    ))
    .bind(tenant_id)
    .bind(trigger_type)
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, trigger = trigger_type, "booking trigger rules lookup failed");
            return 0;
        }
    };
    let mut started = 0usize;
    for rule in &rules {
        if !rule_allowed(automations, rule) || !calendar_matches(rule, Some(calendar_id)) {
            continue;
        }
        let steps = crate::automation::presets::snapshot_steps(rule);
        if steps.is_empty() {
            match enter_once(db, tenant_id, rule.id, contact_id, evidence, None).await {
                Ok(false) => continue,
                Ok(true) => {}
                Err(e) => {
                    tracing::warn!(rule = %rule.id, error = %e, "booking trigger entry failed");
                    continue;
                }
            }
            match fire_rule(db, rule, tenant_id, "contact", contact_id, false).await {
                Ok(_) => started += 1,
                Err(e) => {
                    tracing::warn!(rule = %rule.id, error = %e, trigger = trigger_type, "booking trigger rule failed")
                }
            }
        } else {
            match queue_preset_steps(db, rule, tenant_id, "contact", contact_id, &steps, None).await
            {
                Ok(q) if q > 0 => {
                    count_fire(db, rule.id).await;
                    started += q;
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(rule = %rule.id, error = %e, trigger = trigger_type, "booking trigger steps failed")
                }
            }
        }
    }
    started
}
