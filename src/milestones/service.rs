//! The milestone engine: start a run for an event, decide at send time whether a step still applies,
//! fill in the wording, and hand it to the same senders every automation uses.

use chrono::{DateTime, Datelike, Duration, Utc, Weekday};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::OnceLock;
use uuid::Uuid;

use super::public;
use crate::automation::models::{rule_columns, AutomationRule};
use crate::automation::presets::{self, PresetRow};
use crate::errors::AppError;

/// `automation_rules.trigger_type` of every playbook, and the action type of its queued steps.
pub const TRIGGER: &str = "Milestone";
pub const ACTION: &str = "MilestoneStep";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    #[serde(default)]
    pub id: String,
    /// The event this step belongs to. Usually the playbook's own.
    #[serde(default)]
    pub on: String,
    #[serde(default)]
    pub offset_minutes: i64,
    /// email | text | task | close_deal | stop_marketing
    #[serde(default)]
    pub channel: String,
    /// contact | owner | manager
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub when: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_if: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub business_days: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    #[serde(default = "trigger_anchor")]
    pub anchor: String,
}
fn trigger_anchor() -> String {
    "trigger".into()
}
impl Step {
    pub fn to_contact(&self) -> bool {
        matches!(self.channel.as_str(), "email" | "text")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playbook {
    pub code: String,
    pub version: i32,
    pub name: String,
    pub category: String,
    pub about: String,
    pub event: String,
    pub preset: String,
    pub group: String,
    pub counts_toward_cap: bool,
    pub stops: Vec<String>,
    pub starts_text: String,
    pub stops_text: String,
    pub report: String,
    pub check: Option<String>,
    #[serde(default)]
    pub settings: Value,
    pub steps: Vec<Step>,
    #[serde(default)]
    pub cooldown_days: i32,
    #[serde(default)]
    pub pause_on_ticket: bool,
    /// Other automation types that do the same job for the same person.
    #[serde(default)]
    pub exclusive: Vec<String>,
}

pub fn playbooks() -> &'static [Playbook] {
    static P: OnceLock<Vec<Playbook>> = OnceLock::new();
    P.get_or_init(|| {
        serde_json::from_str(include_str!("playbooks.json")).expect("playbooks.json is valid")
    })
}
pub fn playbook(code: &str) -> Option<&'static Playbook> {
    playbooks().iter().find(|p| p.code == code)
}

/// The 7 new automation types, in the dropdown beside the first 12.
pub const NEW_TYPES: &[(&str, &str, &str)] = &[
    ("reorder-reminder", "Reorder reminder", "time-to-reorder"),
    ("usage-drop-check-in", "Usage drop check-in", "usage-drop"),
    ("stalled-deal-alert", "Stalled deal alert", "stalled-deal"),
    ("hot-lead-routing", "Hot lead routing", "hot-lead"),
    ("ticket-rating", "Ticket rating", "ticket-rating"),
    ("customer-milestone", "Customer milestone", "setup-finished"),
    (
        "message-preferences",
        "Message preferences",
        "message-preferences",
    ),
];

/// The playbook a type stands for when it is picked straight from the dropdown.
pub fn playbook_for_type(preset_key: &str) -> Option<&'static Playbook> {
    NEW_TYPES
        .iter()
        .find(|t| t.0 == preset_key)
        .and_then(|t| playbook(t.2))
}

pub fn preset_rows() -> Vec<PresetRow> {
    NEW_TYPES
        .iter()
        .enumerate()
        .filter_map(|(i, (key, name, code))| {
            let p = playbook(code)?;
            let steps = json!(p.steps);
            let starters: Vec<Value> = p
                .steps
                .iter()
                .map(|s| json!({ "subject": s.subject, "body": s.body }))
                .collect();
            Some(PresetRow {
                preset_key: (*key).into(),
                name: (*name).into(),
                grp: p.group.clone(),
                starts_when: json!({ "trigger_type": TRIGGER, "label": p.starts_text, "trigger_config": trigger_config(p) }),
                send_schedule_text: p.steps.iter().map(|s| s.when.clone()).collect::<Vec<_>>().join(", then "),
                steps,
                stop_rules: json!(p.stops),
                counts_toward_cap: p.counts_toward_cap,
                sending_hours: presets::default_hours(),
                starter_messages: json!(starters),
                legal_required: false,
                is_custom: false,
                sort_order: 13 + i as i32,
            })
        })
        .collect()
}

pub fn trigger_config(p: &Playbook) -> Value {
    let mut c = p.settings.as_object().cloned().unwrap_or_default();
    c.insert("milestone".into(), json!(p.code));
    Value::Object(c)
}

/// Steps as an editor sent them back. Only the wording and the timing are the user's; what a step IS
/// (channel, who it goes to, what it waits for) always comes from the playbook.
pub fn merge_steps(p: &Playbook, edited: &Value) -> Vec<Step> {
    let Some(list) = edited.as_array().filter(|l| !l.is_empty()) else {
        return p.steps.clone();
    };
    p.steps
        .iter()
        .enumerate()
        .map(|(i, base)| {
            let mut s = base.clone();
            let e = list
                .iter()
                .find(|e| e["id"].as_str() == Some(base.id.as_str()))
                .or_else(|| {
                    list.get(i)
                        .filter(|e| e["id"].as_str().unwrap_or("").is_empty())
                });
            if let Some(e) = e {
                if let Some(v) = e["subject"].as_str().filter(|v| !v.trim().is_empty()) {
                    s.subject = v.into();
                }
                if let Some(v) = e["body"].as_str().filter(|v| !v.trim().is_empty()) {
                    s.body = v.into();
                }
                if let Some(v) = e["offset_minutes"].as_i64() {
                    s.offset_minutes = v.clamp(-525_600, 525_600);
                }
            }
            s
        })
        .collect()
}

// ── settings ─────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Settings {
    pub sending_enabled: bool,
    pub auto_close_enabled: bool,
    pub daily_enroll_limit: i32,
    pub fields: Value,
    pub topics: Vec<String>,
}

pub async fn settings(db: &PgPool, tenant: Uuid) -> Result<Settings, sqlx::Error> {
    Ok(sqlx::query_as(
        "SELECT sending_enabled, auto_close_enabled, daily_enroll_limit, fields, topics
           FROM milestone_settings WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_optional(db)
    .await?
    .unwrap_or(Settings {
        sending_enabled: false,
        auto_close_enabled: false,
        daily_enroll_limit: 25,
        fields: json!({}),
        topics: vec![],
    }))
}

// ── starting a run ───────────────────────────────────────────────────────────────────────────

/// Something that happened. `key` names THIS occurrence, so a second report of it does nothing.
#[derive(Debug, Clone, Default)]
pub struct Event {
    pub name: &'static str,
    pub key: String,
    pub contact: Option<Uuid>,
    pub deal: Option<Uuid>,
    pub ticket: Option<Uuid>,
    /// What step times count from. `None` = now.
    pub at: Option<DateTime<Utc>>,
    pub context: Value,
    /// Found by the clock rather than caused by somebody just now, so the daily limit applies.
    pub by_clock: bool,
}

pub fn steps_of(rule: &AutomationRule) -> Vec<Step> {
    rule.preset_snapshot
        .as_ref()
        .and_then(|s| serde_json::from_value(s["steps"].clone()).ok())
        .unwrap_or_default()
}
pub fn playbook_of(rule: &AutomationRule) -> Option<&'static Playbook> {
    playbook(rule.trigger_config["milestone"].as_str()?)
}

/// Every active playbook, everywhere or in one account, that reacts to `event`.
pub async fn rules_for(
    db: &PgPool,
    tenant: Option<Uuid>,
    event: &str,
) -> Result<Vec<(AutomationRule, DateTime<Utc>)>, sqlx::Error> {
    let rules: Vec<AutomationRule> = sqlx::query_as(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE trigger_type = 'Milestone' AND is_active IS NOT FALSE \
            AND ($1::uuid IS NULL OR tenant_id = $1) \
            AND EXISTS (SELECT 1 FROM jsonb_array_elements(COALESCE(preset_snapshot->'steps', '[]'::jsonb)) s WHERE s->>'on' = $2) \
          ORDER BY tenant_id, id"
    ))
    .bind(tenant)
    .bind(event)
    .fetch_all(db)
    .await?;
    let mut out = vec![];
    for r in rules {
        if !crate::automation::engine::rule_allowed(
            crate::automation::engine::automations_enabled(db, r.tenant_id).await,
            &r,
        ) {
            continue;
        }
        let since: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT activated_at FROM automation_rules WHERE id = $1")
                .bind(r.id)
                .fetch_one(db)
                .await?;
        if let Some(since) = since {
            out.push((r, since));
        }
    }
    Ok(out)
}

/// React to something that just happened in one account. Never fails its caller.
pub async fn fire(db: &PgPool, tenant: Uuid, ev: Event) -> usize {
    let rules = match rules_for(db, Some(tenant), ev.name).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(%tenant, event = ev.name, error = %e, "milestones: rules could not be read");
            return 0;
        }
    };
    let mut n = 0;
    for (rule, _) in rules {
        match start(db, &rule, &ev).await {
            Ok(true) => n += 1,
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(rule = %rule.id, event = ev.name, error = %e, "milestone could not start")
            }
        }
    }
    n
}

fn next_business_day(mut t: DateTime<Utc>, tz: chrono_tz::Tz) -> DateTime<Utc> {
    while matches!(t.with_timezone(&tz).weekday(), Weekday::Sat | Weekday::Sun) {
        t += Duration::days(1);
    }
    t
}

/// Start one playbook for one event. `false` = it did not apply (already done, on hold, over today's
/// limit, too soon after the last one).
pub async fn start(db: &PgPool, rule: &AutomationRule, ev: &Event) -> Result<bool, AppError> {
    let tenant = rule.tenant_id;
    let (entity_type, entity_id) = match (ev.contact, ev.deal) {
        (Some(c), _) => ("contact", c),
        (None, Some(d)) => ("opportunity", d),
        _ => return Ok(false),
    };
    let steps: Vec<Step> = steps_of(rule)
        .into_iter()
        .filter(|s| s.on == ev.name)
        .collect();
    if steps.is_empty() {
        return Ok(false);
    }
    let pb = playbook_of(rule);
    if let Some(contact) = ev.contact {
        let usable: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM contacts WHERE id = $1 AND tenant_id = $2 AND COALESCE(is_active, true)) AND NOT import_on_hold($1)",
        )
        .bind(contact)
        .bind(tenant)
        .fetch_one(db)
        .await?;
        if !usable {
            return Ok(false);
        }
    }
    let tz = match ev.contact {
        Some(c) => presets::contact_tz(db, tenant, c).await,
        None => crate::lists::welcome::workspace_tz(db, tenant).await,
    };
    let tz = presets::parse_tz(&tz);
    let hours = presets::snapshot_hours(rule);
    let (open, close) = presets::window_of(&hours);
    let limit = settings(db, tenant).await?.daily_enroll_limit;
    let now = Utc::now();
    let anchor = ev.at.unwrap_or(now);

    let mut tx = db.begin().await?;
    if ev.by_clock {
        // One account at a time, so two servers cannot each spend the same last place.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('milestones:' || $1::text, 0))")
            .bind(tenant)
            .execute(&mut *tx)
            .await?;
        let today: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM milestone_runs WHERE tenant_id = $1 AND started_at > now() - interval '24 hours'
                AND context->>'by_clock' = 'true'",
        )
        .bind(tenant)
        .fetch_one(&mut *tx)
        .await?;
        if today >= i64::from(limit) {
            return Ok(false);
        }
    }
    let cooldown = pb.map_or(0, |p| p.cooldown_days);
    if cooldown > 0 && pb.is_some_and(|p| p.event == ev.name) {
        let recent: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM milestone_runs WHERE rule_id = $1 AND event = $2 AND contact_id IS NOT DISTINCT FROM $3
                AND event_key <> $4 AND started_at > now() - make_interval(days => $5))",
        )
        .bind(rule.id)
        .bind(ev.name)
        .bind(ev.contact)
        .bind(&ev.key)
        .bind(cooldown)
        .fetch_one(&mut *tx)
        .await?;
        if recent {
            return Ok(false);
        }
    }
    let mut context = ev.context.as_object().cloned().unwrap_or_default();
    context.insert("by_clock".into(), json!(ev.by_clock));
    context.insert("at".into(), json!(anchor));
    let run: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO milestone_runs (tenant_id, rule_id, contact_id, opportunity_id, ticket_id, event, event_key, context)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT (rule_id, event_key) DO NOTHING RETURNING id",
    )
    .bind(tenant)
    .bind(rule.id)
    .bind(ev.contact)
    .bind(ev.deal)
    .bind(ev.ticket)
    .bind(ev.name)
    .bind(&ev.key)
    .bind(Value::Object(context))
    .fetch_optional(&mut *tx)
    .await?;
    let Some(run) = run else { return Ok(false) };
    let stop_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(max(seq), 0) FROM automation_stops WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(tenant)
    .bind(ev.contact)
    .fetch_one(&mut *tx)
    .await?;
    let mut queued = 0;
    for s in &steps {
        let mut due = anchor + Duration::minutes(s.offset_minutes);
        // "30 days before" is no use once it has passed: found late, only what is still ahead goes out.
        if s.offset_minutes < 0 && due < now - Duration::days(2) {
            continue;
        }
        due = due.max(now);
        if s.business_days {
            due = next_business_day(due, tz);
        }
        if s.to_contact() {
            due = presets::defer_window(due, tz, open, close);
        }
        sqlx::query(
            "INSERT INTO delayed_actions (id, tenant_id, source_rule_id, action_type, action_config, entity_type, entity_id,
                                          condition_type, condition_config, execute_at, created_at, updated_at)
             VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, 'timeout', $7, $8, now(), now())",
        )
        .bind(tenant)
        .bind(rule.id)
        .bind(ACTION)
        .bind(json!({ "run_id": run, "step_id": s.id }))
        .bind(entity_type)
        .bind(entity_id)
        .bind(json!({ "entity_type": entity_type, "entity_id": entity_id, "contact_id": ev.contact, "since": now, "stop_seq": stop_seq }))
        .bind(due)
        .execute(&mut *tx)
        .await?;
        queued += 1;
    }
    if queued == 0 {
        sqlx::query("UPDATE milestone_runs SET status = 'finished', ended_at = now(), stop_reason = 'every step was already in the past' WHERE id = $1")
            .bind(run)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    crate::automation::wake::wake_due();
    Ok(queued > 0)
}

// ── running a step ───────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Run {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub rule_id: Uuid,
    pub contact_id: Option<Uuid>,
    pub opportunity_id: Option<Uuid>,
    pub ticket_id: Option<Uuid>,
    pub event: String,
    pub context: Value,
    pub status: String,
    pub started_at: DateTime<Utc>,
}

pub async fn load_run(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<Option<Run>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, tenant_id, rule_id, contact_id, opportunity_id, ticket_id, event, context, status, started_at
           FROM milestone_runs WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(db)
    .await
}

/// What happened to each step, kept on the run so the screen can answer "why did nothing go out?".
async fn note(db: &PgPool, run: Uuid, step: &str, outcome: &str) {
    if let Err(e) = sqlx::query(
        "UPDATE milestone_runs SET context = jsonb_set(context, '{log}', COALESCE(context->'log', '[]'::jsonb)
            || jsonb_build_array(jsonb_build_object('step', $2::text, 'outcome', $3::text, 'at', now()))) WHERE id = $1",
    )
    .bind(run)
    .bind(step)
    .bind(outcome)
    .execute(db)
    .await
    {
        tracing::warn!(%run, error = %e, "milestone log not written");
    }
}

pub async fn stop(db: &PgPool, tenant: Uuid, run: Uuid, reason: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE milestone_runs SET status = 'stopped', stop_reason = $3, ended_at = now()
          WHERE id = $1 AND tenant_id = $2 AND status = 'running'",
    )
    .bind(run)
    .bind(tenant)
    .bind(reason)
    .execute(db)
    .await?;
    sqlx::query(
        "UPDATE delayed_actions SET cancelled = true, status = 'cancelled', updated_at = now(),
                result = jsonb_build_object('reason', $3::text, 'executed', false)
          WHERE tenant_id = $2 AND action_type = 'MilestoneStep' AND action_config->>'run_id' = $1::text
            AND executed = false AND cancelled = false",
    )
    .bind(run)
    .bind(tenant)
    .bind(reason)
    .execute(db)
    .await?;
    Ok(())
}

/// Has the reason for this run gone away? Asked before EVERY step.
async fn stopped_by(
    db: &PgPool,
    run: &Run,
    stop: &str,
) -> Result<Option<&'static str>, sqlx::Error> {
    let (t, c, d, k, since) = (
        run.tenant_id,
        run.contact_id,
        run.opportunity_id,
        run.ticket_id,
        run.started_at,
    );
    let signal = |kind: &'static str| {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM contact_signals WHERE tenant_id = $1 AND contact_id = $2 AND kind = $3 AND occurred_at > $4)",
        )
        .bind(t)
        .bind(c)
        .bind(kind)
        .bind(since)
    };
    let replied = async {
        match c {
            Some(c) => crate::events::dispatcher::contact_replied_since(db, t, c, since).await,
            None => Ok(false),
        }
    };
    let bought = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM purchases WHERE tenant_id = $1 AND contact_id = $2 AND lower(status) = 'paid' AND COALESCE(paid_at, created_at) > $3)",
    )
    .bind(t)
    .bind(c)
    .bind(since);
    let booked = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM booking_orders WHERE tenant_id = $1 AND contact_id = $2 AND created_at > $3)",
    )
    .bind(t)
    .bind(c)
    .bind(since);
    Ok(match stop {
        "reply" => replied.await?.then_some("they replied"),
        "setup_finished" => signal("setup_finished").fetch_one(db).await?.then_some("setup is finished"),
        "refund" => (signal("refund").fetch_one(db).await?
            || sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM invoices WHERE tenant_id = $1 AND contact_id = $2 AND refunded_cents > 0 AND updated_at > $3)",
            )
            .bind(t)
            .bind(c)
            .bind(since)
            .fetch_one(db)
            .await?)
        .then_some("the purchase was refunded"),
        "cancelled" => signal("cancelled").fetch_one(db).await?.then_some("they cancelled"),
        "ordered" => (signal("order").fetch_one(db).await? || bought.fetch_one(db).await?).then_some("they ordered again"),
        "booked" => booked.fetch_one(db).await?.then_some("they booked"),
        "active" => (signal("login").fetch_one(db).await?
            || signal("order").fetch_one(db).await?
            || bought.fetch_one(db).await?
            || booked.fetch_one(db).await?)
        .then_some("they are active again"),
        "renewed" => sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM contact_signals WHERE tenant_id = $1 AND contact_id = $2 AND kind = 'contract'
                AND name = $3 AND data->>'end_date' > $4)",
        )
        .bind(t)
        .bind(c)
        .bind(run.context["name"].as_str().unwrap_or(""))
        .bind(run.context["end_date"].as_str().unwrap_or("9999"))
        .fetch_one(db)
        .await?
        .then_some("they renewed"),
        "usage_recovered" => sqlx::query_scalar::<_, bool>(
            "SELECT COALESCE(avg(value), 0) >= $4 * 0.9 FROM contact_signals
              WHERE tenant_id = $1 AND contact_id = $2 AND kind = 'usage' AND name = $3 AND occurred_at > $5",
        )
        .bind(t)
        .bind(c)
        .bind(run.context["name"].as_str().unwrap_or(""))
        .bind(run.context["before"].as_f64().unwrap_or(f64::MAX))
        .bind(since)
        .fetch_one(db)
        .await?
        .then_some("usage recovered"),
        "deal_moved" => sqlx::query_scalar::<_, bool>(
            "SELECT NOT EXISTS (SELECT 1 FROM opportunities o WHERE o.id = $1 AND o.tenant_id = $2 AND NOT o.is_won AND NOT o.is_lost
                AND GREATEST(o.last_activity_at, o.stage_entered_at) <= $3)
                OR EXISTS (SELECT 1 FROM tasks WHERE tenant_id = $2 AND opportunity_id = $1 AND status = 'open' AND source <> 'automation'
                           AND due_date >= current_date)",
        )
        .bind(d)
        .bind(t)
        .bind(since)
        .fetch_one(db)
        .await?
        .then_some("the deal moved"),
        "contacted" => (sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM contacts WHERE id = $2 AND tenant_id = $1 AND last_contacted_at > $3)
                OR EXISTS (SELECT 1 FROM call_results WHERE tenant_id = $1 AND contact_id = $2 AND created_at > $3)
                OR EXISTS (SELECT 1 FROM private_email_messages m JOIN contacts c ON c.id = $2 AND c.tenant_id = $1
                            WHERE m.tenant_id = $1 AND m.direction = 'outbound' AND m.received_at > $3
                              AND position(lower(c.email) IN lower(m.to_address)) > 0)",
        )
        .bind(t)
        .bind(c)
        .bind(since)
        .fetch_one(db)
        .await?)
        .then_some("someone contacted them"),
        "quote_decided" => sqlx::query_scalar::<_, bool>(
            "SELECT NOT EXISTS (SELECT 1 FROM quotes WHERE id = $1::uuid AND tenant_id = $2 AND status IN ('sent', 'viewed', 'expired'))
                OR EXISTS (SELECT 1 FROM opportunities WHERE id = $3 AND tenant_id = $2 AND (is_won OR is_lost))
                OR EXISTS (SELECT 1 FROM quotes n JOIN quotes q ON q.id = $1::uuid AND q.root_id = n.root_id
                            WHERE n.tenant_id = $2 AND n.version > q.version AND n.status <> 'draft')",
        )
        .bind(run.context["quote_id"].as_str())
        .bind(t)
        .bind(d)
        .fetch_one(db)
        .await?
        .then_some("the quote was decided"),
        "rated" => ticket_is(db, t, k, "csat_rated_at IS NOT NULL").await?.then_some("they rated it"),
        "reopened" => ticket_is(db, t, k, "status NOT IN ('solved', 'closed')").await?.then_some("the ticket was reopened"),
        "ticket_opened" => sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM tickets WHERE tenant_id = $1 AND contact_id = $2 AND status IN ('new', 'open', 'pending', 'on_hold')
                AND source <> 'plan_request')",
        )
        .bind(t)
        .bind(c)
        .fetch_one(db)
        .await?
        .then_some("they have an open ticket"),
        "review_clicked" => run.context["review_clicked"].as_bool().unwrap_or(false).then_some("they opened the review page"),
        "chose" => sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM contact_message_preferences WHERE tenant_id = $1 AND contact_id = $2 AND changed_at > $3)",
        )
        .bind(t)
        .bind(c)
        .bind(since)
        .fetch_one(db)
        .await?
        .then_some("they made a choice"),
        _ => None,
    })
}

/// `check` is one of the two constants above, never input.
async fn ticket_is(
    db: &PgPool,
    tenant: Uuid,
    ticket: Option<Uuid>,
    check: &'static str,
) -> Result<bool, sqlx::Error> {
    let (rated, open): (bool, bool) = sqlx::query_as(
        "SELECT csat_rated_at IS NOT NULL, status NOT IN ('solved', 'closed') FROM tickets WHERE id = $1 AND tenant_id = $2",
    )
    .bind(ticket)
    .bind(tenant)
    .fetch_optional(db)
    .await?
    .unwrap_or((true, true));
    Ok(if check.starts_with("csat") {
        rated
    } else {
        open
    })
}

/// The fields a message may leave blank: the whole line goes with them. Any other missing field holds
/// the message, because half a sentence to a customer is worse than none.
const OPTIONAL: [&str; 3] = [
    "Thank-you gift",
    "Comeback offer",
    "Referral reward details",
];

/// Fill `{account answers}` and `[fields]`. Returns the text and the names that had no value.
pub fn fill(text: &str, vals: &HashMap<String, String>) -> (String, Vec<String>) {
    let mut missing: Vec<String> = vec![];
    let mut lines: Vec<String> = vec![];
    for line in text.split('\n') {
        let mut out = String::new();
        let mut rest = line;
        let mut drop = false;
        while let Some(i) = rest.find(['[', '{']) {
            let (open, close) = if rest[i..].starts_with('[') {
                ('[', ']')
            } else {
                ('{', '}')
            };
            // `{{contact.first_name}}` belongs to the sender's own vocabulary and passes through.
            if rest[i..].starts_with("{{") {
                let end = rest[i..].find("}}").map_or(rest.len(), |e| i + e + 2);
                out.push_str(&rest[..end]);
                rest = &rest[end..];
                continue;
            }
            let Some(e) = rest[i..].find(close) else {
                break;
            };
            let name = &rest[i + open.len_utf8()..i + e];
            out.push_str(&rest[..i]);
            match vals.get(name).map(|v| v.trim()).filter(|v| !v.is_empty()) {
                Some(v) => out.push_str(v),
                None if OPTIONAL.contains(&name) => drop = true,
                None => {
                    if !missing.iter().any(|m| m == name) {
                        missing.push(name.to_string());
                    }
                }
            }
            rest = &rest[i + e + close.len_utf8()..];
        }
        out.push_str(rest);
        if !drop {
            lines.push(out);
        }
    }
    // A dropped line leaves two blank ones behind it.
    let mut body = lines.join("\n");
    while body.contains("\n\n\n") {
        body = body.replace("\n\n\n", "\n\n");
    }
    (body, missing)
}

fn day(d: DateTime<Utc>) -> String {
    d.format("%B %-d, %Y").to_string()
}

/// Everything a message can say about this run. Values come from the database at SEND time.
pub async fn values(
    db: &PgPool,
    rule: &AutomationRule,
    run: &Run,
) -> Result<HashMap<String, String>, AppError> {
    let t = run.tenant_id;
    let mut v: HashMap<String, String> = HashMap::new();
    let set = settings(db, t).await?;
    for (k, x) in set.fields.as_object().into_iter().flatten() {
        if let Some(x) = x.as_str() {
            v.insert(k.clone(), x.into());
        }
    }
    let account: String = sqlx::query_scalar("SELECT name::text FROM tenants WHERE id = $1")
        .bind(t)
        .fetch_one(db)
        .await?;
    let a = crate::playbook_library::service::load_answers(db, t).await?;
    let or = |x: &str, d: &str| {
        if x.trim().is_empty() {
            d.to_string()
        } else {
            x.to_string()
        }
    };
    v.insert("business".into(), or(&a.business, &account));
    v.insert("sender".into(), or(&a.sender, &or(&a.business, &account)));
    v.insert("service".into(), a.service.clone());
    v.insert("link".into(), a.link.clone());

    // What the event itself carried.
    for (from, to) in [
        ("product", "Product name"),
        ("last_order", "Last order date"),
        ("reorder_link", "Reorder link"),
        ("end_text", "End date"),
        ("renewal_link", "Renewal link"),
        ("change", "Usage change"),
        ("last_active", "Last active month"),
        ("reasons", "Score reasons"),
        ("milestone_name", "Milestone name"),
        ("choices", "Chosen topics"),
        ("channels", "Chosen channels"),
    ] {
        if let Some(x) = run.context[from].as_str() {
            v.insert(to.into(), x.into());
        }
    }
    if let Some(s) = run.context["score"].as_i64() {
        v.insert("Lead score".into(), s.to_string());
    }
    if let Some(c) = run.contact_id {
        let (first, last, company): (Option<String>, Option<String>, Option<String>) =
            sqlx::query_as("SELECT first_name, last_name, company FROM contacts WHERE id = $1 AND tenant_id = $2").bind(c).bind(t).fetch_one(db).await?;
        let first = first.unwrap_or_default();
        v.insert(
            "First name".into(),
            if first.trim().is_empty() {
                "there".into()
            } else {
                first
            },
        );
        v.insert(
            "Last name".into(),
            or(&last.unwrap_or_default(), "\u{200b}"),
        );
        v.insert(
            "Company name".into(),
            or(&company.unwrap_or_default(), "This customer"),
        );
        v.insert("Preferences link".into(), public::url("preferences", t, c));
        v.insert("Keep me link".into(), public::url("keep", t, c));
        if let Some(l) = crate::referrals::service::link_url_for_soft(db, t, c).await {
            v.insert("Referral link".into(), l);
        }
    } else {
        v.insert("First name".into(), "the contact".into());
        v.insert("Last name".into(), "\u{200b}".into());
    }
    let review: Option<String> =
        sqlx::query_scalar("SELECT review_link FROM tenant_business_profile WHERE tenant_id = $1 AND NULLIF(btrim(review_link), '') IS NOT NULL LIMIT 1")
            .bind(t)
            .fetch_optional(db)
            .await?
            .flatten();
    if review.is_some() {
        v.insert("Review link".into(), public::url("go", t, run.id));
    }
    let r = crate::referrals::service::settings(db, t).await?;
    if r.has_reward() {
        if let Some(n) = &r.campaign_name {
            let when = if r.reward_trigger == "books" {
                "books"
            } else {
                "buys"
            };
            v.insert(
                "Referral reward details".into(),
                format!("As a thank you, when the person you refer {when} you earn: {n}."),
            );
        }
    }
    let gift = &rule.trigger_config["gift"];
    if let (Some(n), Some(u)) = (gift["name"].as_str(), gift["url"].as_str()) {
        v.insert(
            "Thank-you gift".into(),
            format!("As a thank you, here's a gift from us: {n}\n{u}"),
        );
    }
    let owner = owner(db, run).await?;
    if let Some(o) = owner {
        let n: String = sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(btrim(name), ''), email)::text FROM users WHERE id = $1",
        )
        .bind(o)
        .fetch_one(db)
        .await?;
        v.insert("Owner name".into(), n);
    }
    if let Some(d) = run.opportunity_id {
        let deal: Option<(String, String, String, DateTime<Utc>)> = sqlx::query_as(
            "SELECT o.name::text, trim(to_char(COALESCE(o.value, 0), 'FM999,999,999,990.00')) || ' ' || COALESCE(o.currency, 'USD'), s.name::text, o.stage_entered_at
               FROM opportunities o JOIN pipeline_stages s ON s.id = o.stage_id WHERE o.id = $1 AND o.tenant_id = $2",
        )
        .bind(d)
        .bind(t)
        .fetch_optional(db)
        .await?;
        if let Some((n, val, st, entered)) = deal {
            v.insert("Deal name".into(), n);
            v.insert("Deal value".into(), val);
            v.insert("Stage name".into(), st);
            v.insert(
                "Days in stage".into(),
                (Utc::now() - entered).num_days().max(1).to_string(),
            );
        }
    }
    if let Some(code) = run.context["quote_code"].as_str() {
        v.insert(
            "Quote link".into(),
            format!("{}/q/{code}", crate::quotes::service::PUBLIC_BASE_URL),
        );
        let sent = run.context["at"]
            .as_str()
            .and_then(|s| s.parse::<DateTime<Utc>>().ok())
            .unwrap_or(run.started_at);
        let days = rule.trigger_config["close_after_days"]
            .as_i64()
            .unwrap_or(21);
        v.insert("Close date".into(), day(sent + Duration::days(days)));
        v.entry("Deal name".into()).or_insert_with(|| {
            "Quote ".to_string() + run.context["quote_number"].as_str().unwrap_or("")
        });
        v.entry("Deal value".into()).or_insert_with(|| {
            run.context["quote_total"]
                .as_str()
                .unwrap_or("no amount")
                .to_string()
        });
    }
    if let Some(k) = run.ticket_id {
        let row: Option<(Option<i32>, String, Option<i16>, Option<String>)> =
            sqlx::query_as("SELECT number, subject, csat_score, csat_comment FROM tickets WHERE id = $1 AND tenant_id = $2").bind(k).bind(t).fetch_optional(db).await?;
        if let Some((n, s, score, comment)) = row {
            v.insert("Ticket number".into(), format!("CS-{}", n.unwrap_or(0)));
            v.insert("Ticket subject".into(), s);
            v.insert(
                "Rating".into(),
                score.map(|s| s.to_string()).unwrap_or_default(),
            );
            v.insert(
                "Rating comment".into(),
                or(&comment.unwrap_or_default(), "none"),
            );
            let u = public::url("rate", t, k);
            v.insert(
                "Rating buttons 1 to 5".into(),
                [
                    (5, "Great"),
                    (4, "Good"),
                    (3, "Okay"),
                    (2, "Poor"),
                    (1, "Bad"),
                ]
                .iter()
                .map(|(n, w)| format!("{n} {w}: {u}?score={n}"))
                .collect::<Vec<_>>()
                .join("\n"),
            );
        }
    }
    // Nothing a customer typed may turn into a merge field of the sender that runs after this.
    for x in v.values_mut() {
        *x = x.replace("{{", "{").replace("}}", "}").replace('\0', "");
    }
    Ok(v)
}

/// Whose job is this: the deal's owner, the ticket's, else the account's owner.
async fn owner(db: &PgPool, run: &Run) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT u.id FROM users u WHERE u.tenant_id = $1 AND u.is_active AND u.closed_at IS NULL
          ORDER BY (u.id = COALESCE((SELECT owner_id FROM opportunities WHERE id = $2 AND tenant_id = $1),
                                    (SELECT assigned_to FROM tickets WHERE id = $3 AND tenant_id = $1),
                                    (SELECT owner_id FROM opportunities WHERE contact_id = $4 AND tenant_id = $1 AND owner_id IS NOT NULL
                                      ORDER BY (is_won OR is_lost), updated_at DESC LIMIT 1),
                                    $5::uuid)) IS TRUE DESC,
                   (u.role = 'owner') DESC, u.created_at LIMIT 1",
    )
    .bind(run.tenant_id)
    .bind(run.opportunity_id)
    .bind(run.ticket_id)
    .bind(run.contact_id)
    .bind(run.context["assigned_to"].as_str().and_then(|s| Uuid::parse_str(s).ok()))
    .fetch_optional(db)
    .await
}
async fn manager(db: &PgPool, tenant: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM users WHERE tenant_id = $1 AND is_active AND closed_at IS NULL
          ORDER BY (role IN ('owner', 'account_owner')) DESC, (role::text LIKE '%admin') DESC, created_at LIMIT 1",
    )
    .bind(tenant)
    .fetch_optional(db)
    .await
}

async fn task(
    db: &PgPool,
    run: &Run,
    step: &str,
    title: String,
    notes: String,
    to: Option<Uuid>,
) -> Result<(), AppError> {
    let new = crate::tasks::models::NewTask {
        title,
        notes: Some(notes),
        due_date: Some(Utc::now().date_naive()),
        priority: "high".into(),
        contact_id: run.contact_id,
        opportunity_id: run.opportunity_id,
        assigned_to: to,
        created_by: None,
        source: "automation".into(),
        source_key: Some(format!("milestone:{}:{step}", run.id)),
        trigger_score: None,
        trigger_category: None,
    };
    crate::tasks::writer::insert(db, run.tenant_id, &new)
        .await
        .map(|_| ())
}

/// Does the person accept marketing on this channel? Asked for every message that counts toward the cap.
pub async fn marketing_refused(
    db: &PgPool,
    tenant: Uuid,
    contact: Uuid,
    channel: &str,
) -> Result<bool, sqlx::Error> {
    let p: Option<(bool, bool)> = sqlx::query_as(
        "SELECT marketing_email, marketing_text FROM contact_message_preferences WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(tenant)
    .bind(contact)
    .fetch_optional(db)
    .await?;
    Ok(p.is_some_and(|(e, s)| if channel == "sms" { !s } else { !e }))
}

pub async fn email_marketing_refused_for(
    db: &PgPool,
    tenant: Uuid,
    email: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM contact_message_preferences p JOIN contacts c ON c.id = p.contact_id
          WHERE p.tenant_id = $1 AND NOT p.marketing_email AND lower(btrim(c.email)) = lower(btrim($2)))",
    )
    .bind(tenant)
    .bind(email)
    .fetch_one(db)
    .await
}

/// `MilestoneStep`: the queue says it is time. The rule is active and no stop has landed (the
/// dispatcher checked both); everything else is decided here.
pub async fn run_step(db: &PgPool, rule: &AutomationRule, tenant: Uuid) -> Result<(), AppError> {
    let cfg = &rule.action_config;
    let id = cfg["run_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .unwrap_or_default();
    let step_id = cfg["step_id"].as_str().unwrap_or_default().to_string();
    let Some(run) = load_run(db, tenant, id).await? else {
        return Ok(());
    };
    if run.status != "running" {
        return Ok(());
    }
    let steps = steps_of(rule);
    let Some(step) = steps.iter().find(|s| s.id == step_id) else {
        return Ok(());
    };
    let pb = playbook_of(rule);
    let out = run_step_inner(db, rule, &run, step, pb).await;
    match &out {
        Ok(what) => note(db, run.id, &step.id, what).await,
        Err(e) => note(db, run.id, &step.id, &format!("failed: {e}")).await,
    }
    let left: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM delayed_actions WHERE tenant_id = $1 AND action_type = 'MilestoneStep'
            AND action_config->>'run_id' = $2::text AND executed = false AND cancelled = false)",
    )
    .bind(tenant)
    .bind(run.id)
    .fetch_one(db)
    .await?;
    if !left {
        sqlx::query("UPDATE milestone_runs SET status = 'finished', ended_at = now() WHERE id = $1 AND status = 'running'").bind(run.id).execute(db).await?;
    }
    out.map(|_| ())
}

async fn run_step_inner(
    db: &PgPool,
    rule: &AutomationRule,
    run: &Run,
    step: &Step,
    pb: Option<&Playbook>,
) -> Result<String, AppError> {
    let tenant = run.tenant_id;
    // A side branch (a low rating, a changed preference) answers something the person just did, so the
    // playbook's own stop list does not end it.
    let main = pb.is_none_or(|p| p.event == run.event) || run.event == "quiet_180";
    if main {
        for s in pb.map(|p| p.stops.as_slice()).unwrap_or_default() {
            if let Some(why) = stopped_by(db, run, s).await? {
                stop(db, tenant, run.id, why).await?;
                return Ok(format!("stopped: {why}"));
            }
        }
    }
    if pb.is_some_and(|p| p.pause_on_ticket)
        && step.to_contact()
        && stopped_by(db, run, "ticket_opened").await?.is_some()
    {
        sqlx::query(
            "INSERT INTO delayed_actions (id, tenant_id, source_rule_id, action_type, action_config, entity_type, entity_id, condition_type, condition_config, execute_at, created_at, updated_at)
             VALUES (gen_random_uuid(), $1, $2, 'MilestoneStep', $3, 'contact', $4, 'timeout', $5, now() + interval '1 day', now(), now())",
        )
        .bind(tenant)
        .bind(rule.id)
        .bind(&rule.action_config)
        .bind(run.contact_id)
        .bind(json!({ "contact_id": run.contact_id, "since": run.started_at,
                      "stop_seq": crate::message_cap::service::latest_stop_seq(db, tenant, run.contact_id.unwrap_or_default()).await }))
        .execute(db)
        .await?;
        return Ok("waiting a day: they have an open ticket".into());
    }
    if step.only_if.as_deref() == Some("no_open_deal") {
        let busy: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM opportunities WHERE tenant_id = $1 AND contact_id = $2 AND NOT is_won AND NOT is_lost)",
        )
        .bind(tenant)
        .bind(run.contact_id)
        .fetch_one(db)
        .await?;
        if busy {
            return Ok("skipped: they already have an open deal".into());
        }
    }
    match step.channel.as_str() {
        "task" => {
            let v = values(db, rule, run).await?;
            let (text, _) = fill(&step.body, &v);
            let to = if step.to == "manager" {
                manager(db, tenant).await?
            } else {
                owner(db, run).await?
            };
            // A teammate can read around a gap; a task is never held back for one.
            let who = v
                .get("Deal name")
                .or(v.get("Ticket number"))
                .cloned()
                .unwrap_or_else(|| {
                    format!("{} {}", v["First name"], v["Last name"])
                        .replace('\u{200b}', "")
                        .trim()
                        .to_string()
                });
            let name = pb.map_or("Milestone", |p| p.name.as_str());
            let title = if step.draft {
                format!("Draft ready: {who}")
            } else {
                format!("{name}: {who}")
            };
            task(db, run, &step.id, title, text.replace('\u{200b}', ""), to).await?;
            Ok("task created".into())
        }
        "email" | "text" => {
            if !settings(db, tenant).await?.sending_enabled {
                return Ok("not sent: sending is off".into());
            }
            let Some(contact) = run.contact_id else {
                return Ok("skipped: no contact".into());
            };
            let channel = if step.channel == "text" {
                "sms"
            } else {
                "email"
            };
            if rule.counts_toward_cap
                && run.event != "preferences_changed"
                && marketing_refused(db, tenant, contact, channel).await?
            {
                return Ok("not sent: they turned this off in their preferences".into());
            }
            let v = values(db, rule, run).await?;
            let (subject, mut missing) = fill(&step.subject, &v);
            let (body, more) = fill(&step.body, &v);
            missing.extend(
                more.into_iter()
                    .filter(|m| !missing.contains(m))
                    .collect::<Vec<_>>(),
            );
            if !missing.is_empty() {
                let list = missing.join(", ");
                task(
                    db,
                    run,
                    &format!("{}:missing", step.id),
                    format!("Message held: fill in {list}"),
                    format!("\"{}\" was not sent to {} because these had no value: {list}. Fill them in on the Milestones screen.", step.subject, v["First name"]),
                    manager(db, tenant).await?,
                )
                .await?;
                return Ok(format!("held: no value for {list}"));
            }
            let mut send = rule.clone();
            send.action_type = if channel == "sms" {
                "send_sms".into()
            } else {
                "send_email".into()
            };
            send.action_config = json!({ "subject": subject.replace('\n', " ").replace('\u{200b}', ""), "body": body.replace('\u{200b}', ""),
                "step_index": steps_of(rule).iter().position(|s| s.id == step.id), "milestone_run": run.id });
            // The dispatcher's stop check could not know the channel; this one does.
            let mark = json!({ "stop_seq": stop_mark(db, run, step).await? });
            if let Some(why) = crate::automation::stop_rules::pre_send_block_reason(
                db, tenant, &send, "contact", contact, &mark,
            )
            .await
            {
                return Ok(format!("not sent: {why}"));
            }
            Box::pin(crate::automation::actions::execute_action(
                db, &send, tenant, "contact", contact,
            ))
            .await?;
            Ok("handed to the sender".into())
        }
        "close_deal" => close_deal(db, rule, run).await,
        "stop_marketing" => {
            let Some(c) = run.contact_id else {
                return Ok("skipped: no contact".into());
            };
            // Silence only means "no" if we actually asked.
            let asked = run.context["log"]
                .as_array()
                .is_some_and(|l| l.iter().any(|x| x["outcome"] == "handed to the sender"));
            if !asked {
                return Ok("skipped: they were never asked".into());
            }
            sqlx::query(
                "INSERT INTO contact_message_preferences (tenant_id, contact_id, marketing_email, stopped_reason) VALUES ($1, $2, false, 'No answer to stay-in-touch email')
                 ON CONFLICT (tenant_id, contact_id) DO UPDATE SET marketing_email = false, stopped_reason = EXCLUDED.stopped_reason, changed_at = now()",
            )
            .bind(tenant)
            .bind(c)
            .execute(db)
            .await?;
            Ok("marketing email stopped".into())
        }
        other => Ok(format!("skipped: unknown step type {other}")),
    }
}

async fn stop_mark(db: &PgPool, run: &Run, step: &Step) -> Result<i64, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<i64>>(
        "SELECT (condition_config->>'stop_seq')::bigint FROM delayed_actions WHERE tenant_id = $1 AND action_type = 'MilestoneStep'
            AND action_config->>'run_id' = $2::text AND action_config->>'step_id' = $3 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(run.tenant_id)
    .bind(run.id)
    .bind(&step.id)
    .fetch_optional(db)
    .await?
    .flatten()
    .unwrap_or(0))
}

// ── dead deals ───────────────────────────────────────────────────────────────────────────────

async fn close_deal(db: &PgPool, _rule: &AutomationRule, run: &Run) -> Result<String, AppError> {
    let tenant = run.tenant_id;
    if !settings(db, tenant).await?.auto_close_enabled {
        return Ok("not closed: automatic closing is off".into());
    }
    let Some(deal) = run.opportunity_id else {
        return Ok("skipped: this quote has no deal".into());
    };
    let mut tx = db.begin().await?;
    let was: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT stage_id, pipeline_id FROM opportunities WHERE id = $1 AND tenant_id = $2 AND NOT is_won AND NOT is_lost FOR UPDATE",
    )
    .bind(deal)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((stage, pipeline)) = was else {
        return Ok("skipped: the deal is already closed".into());
    };
    sqlx::query(
        "UPDATE opportunities SET is_lost = true, lost_reason = 'Lost, no response', updated_at = now(),
                stage_id = COALESCE((SELECT id FROM pipeline_stages WHERE pipeline_id = $3 AND is_lost ORDER BY position LIMIT 1), stage_id),
                metadata = COALESCE(metadata, '{}'::jsonb) || jsonb_build_object('auto_closed', jsonb_build_object('from_stage', $4::uuid, 'at', now()))
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(deal)
    .bind(tenant)
    .bind(pipeline)
    .bind(stage)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    crate::deals::writer::touch(
        db,
        tenant,
        deal,
        "status",
        Some("Closed as \"Lost, no response\": no answer to the quote."),
        &crate::deals::writer::Actor::system("Quote follow-up"),
        json!({}),
    )
    .await?;
    Ok("deal closed as lost, no response".into())
}

/// They answered after all: a deal closed for silence comes back where it was, and its owner is told.
pub async fn on_reply(db: &PgPool, tenant: Uuid, contact: Uuid) {
    let back: Result<Vec<(Uuid, String, Option<Uuid>)>, sqlx::Error> = sqlx::query_as(
        "UPDATE opportunities o SET is_lost = false, lost_reason = NULL, updated_at = now(), stage_entered_at = now(), last_activity_at = now(),
                stage_id = COALESCE((SELECT s.id FROM pipeline_stages s WHERE s.id = (o.metadata->'auto_closed'->>'from_stage')::uuid), o.stage_id),
                metadata = o.metadata - 'auto_closed'
          WHERE o.tenant_id = $1 AND o.contact_id = $2 AND o.is_lost AND o.lost_reason = 'Lost, no response'
            AND (o.metadata->'auto_closed'->>'at')::timestamptz > now() - interval '180 days'
          RETURNING o.id, o.name::text, o.owner_id",
    )
    .bind(tenant)
    .bind(contact)
    .fetch_all(db)
    .await;
    let back = back.unwrap_or_else(|e| {
        tracing::warn!(%contact, error = %e, "milestones: closed deals could not be checked after a reply");
        vec![]
    });
    for (deal, name, owner) in back {
        let _ = crate::deals::writer::touch(
            db,
            tenant,
            deal,
            "status",
            Some("Reopened: the customer replied."),
            &crate::deals::writer::Actor::system("Quote follow-up"),
            json!({}),
        )
        .await;
        let to = match owner {
            Some(o) => Some(o),
            None => manager(db, tenant).await.ok().flatten(),
        };
        let new = crate::tasks::models::NewTask {
            title: format!("{name} is open again: they replied"),
            notes: Some(
                "This deal was closed for no response. The customer has now answered.".into(),
            ),
            due_date: Some(Utc::now().date_naive()),
            priority: "high".into(),
            contact_id: Some(contact),
            opportunity_id: Some(deal),
            assigned_to: to,
            created_by: None,
            source: "automation".into(),
            source_key: Some(format!(
                "milestone-reopen:{deal}:{}",
                Utc::now().date_naive()
            )),
            trigger_score: None,
            trigger_category: None,
        };
        if let Err(e) = crate::tasks::writer::insert(db, tenant, &new).await {
            tracing::warn!(%deal, error = %e, "reopened deal: the task was not written");
        }
    }
}

// ── hooks other modules call ─────────────────────────────────────────────────────────────────

pub async fn on_purchase(db: &PgPool, tenant: Uuid, contact: Uuid) {
    // A won deal and its paid invoice are one purchase, so the day is the occurrence.
    let ev = Event {
        name: "purchase",
        key: format!("purchase:{contact}:{}", Utc::now().date_naive()),
        contact: Some(contact),
        ..Default::default()
    };
    fire(db, tenant, ev).await;
}

/// The lead's score moved. Hot = it crossed the rule's own bar with this change.
pub async fn on_score(db: &PgPool, tenant: Uuid, contact: Uuid, before: i32, after: i32) {
    if after <= before {
        return;
    }
    let rules = rules_for(db, Some(tenant), "lead_hot")
        .await
        .unwrap_or_default();
    for (rule, _) in rules {
        let bar = rule.trigger_config["threshold"].as_i64().unwrap_or(50) as i32;
        if before >= bar || after < bar {
            continue;
        }
        if let Err(e) = hot_lead(db, &rule, contact, after).await {
            tracing::warn!(rule = %rule.id, %contact, error = %e, "hot lead was not routed");
        }
    }
}

async fn hot_lead(
    db: &PgPool,
    rule: &AutomationRule,
    contact: Uuid,
    score: i32,
) -> Result<(), AppError> {
    let tenant = rule.tenant_id;
    let reasons: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT COALESCE(NULLIF(btrim(reason), ''), event_type::text) FROM (SELECT reason, event_type FROM score_history
          WHERE tenant_id = $1 AND contact_id = $2 AND points > 0 ORDER BY created_at DESC LIMIT 5) r WHERE COALESCE(reason, event_type) IS NOT NULL",
    )
    .bind(tenant)
    .bind(contact)
    .fetch_all(db)
    .await?;
    // Existing owner, then territory (the teammate whose state list names theirs), then round robin.
    let who: Option<Uuid> = sqlx::query_scalar(
        "WITH team AS (SELECT u.id FROM users u WHERE u.tenant_id = $1 AND u.is_active AND u.closed_at IS NULL)
         SELECT id FROM (
            SELECT o.owner_id AS id, 0 AS rank, 0::bigint AS load FROM opportunities o JOIN team ON team.id = o.owner_id
             WHERE o.tenant_id = $1 AND o.contact_id = $2
            UNION ALL
            SELECT team.id, 1, 0 FROM team JOIN contacts c ON c.id = $2 AND c.tenant_id = $1
             WHERE lower(btrim(COALESCE(c.state, ''))) <> '' AND $3::jsonb -> team.id::text ? lower(btrim(c.state))
            UNION ALL
            SELECT team.id, 2, (SELECT count(*) FROM milestone_runs r WHERE r.rule_id = $4 AND r.context->>'assigned_to' = team.id::text) FROM team
             WHERE jsonb_array_length($5::jsonb) = 0 OR $5::jsonb ? team.id::text) x
          ORDER BY rank, load, id LIMIT 1",
    )
    .bind(tenant)
    .bind(contact)
    .bind(match &rule.trigger_config["territories"] { Value::Object(o) => Value::Object(o.clone()), _ => json!({}) })
    .bind(rule.id)
    .bind(match &rule.trigger_config["team"] { Value::Array(a) => json!(a), _ => json!([]) })
    .fetch_optional(db)
    .await?;
    let deal: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM opportunities WHERE tenant_id = $1 AND contact_id = $2 AND NOT is_won AND NOT is_lost ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(tenant)
    .bind(contact)
    .fetch_optional(db)
    .await?;
    let ev = Event {
        name: "lead_hot",
        key: format!("hot:{contact}:{}", Utc::now().timestamp()),
        contact: Some(contact),
        deal,
        context: json!({ "score": score, "assigned_to": who, "reasons": if reasons.is_empty() { "their recent activity".to_string() } else { reasons.join(", ") } }),
        ..Default::default()
    };
    start(db, rule, &ev).await?;
    Ok(())
}

pub async fn on_rating(db: &PgPool, tenant: Uuid, ticket: Uuid, contact: Option<Uuid>, score: i16) {
    if score <= 2 {
        let ev = Event {
            name: "rating_low",
            key: format!("low:{ticket}"),
            contact,
            ticket: Some(ticket),
            ..Default::default()
        };
        fire(db, tenant, ev).await;
    }
}

pub fn text_of(m: &Map<String, Value>, k: &str) -> String {
    m.get(k)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_is_complete_and_consistent() {
        assert_eq!(playbooks().len(), 13);
        assert_eq!(preset_rows().len(), 7);
        let mut ids: Vec<&str> = playbooks()
            .iter()
            .flat_map(|p| p.steps.iter().map(|s| s.id.as_str()))
            .collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n, "a step id is used twice");
        for p in playbooks() {
            assert!(["sales", "service", "ongoing"].contains(&p.group.as_str()));
            for s in &p.steps {
                assert!(
                    ["email", "text", "task", "close_deal", "stop_marketing"]
                        .contains(&s.channel.as_str()),
                    "{}",
                    s.id
                );
                if s.channel == "text" {
                    assert!(s.body.contains("STOP"), "{}", s.id);
                }
                assert!(!format!("{} {}", s.subject, s.body)
                    .to_lowercase()
                    .contains("birthday"));
                if p.code == "setup-finished" {
                    assert!(
                        crate::referrals::service::review_reward_refusal(&s.subject, &s.body)
                            .is_none(),
                        "a review never carries a reward"
                    );
                }
            }
        }
    }

    #[test]
    fn a_blank_optional_field_takes_its_line_and_anything_else_is_reported() {
        let v: HashMap<String, String> = [("First name", "Ana"), ("business", "Xride")]
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .into();
        let (t, m) = fill(
            "Hi [First name],\n\nThanks from {business}.\n\n[Thank-you gift]\n\nBye",
            &v,
        );
        assert_eq!(t, "Hi Ana,\n\nThanks from Xride.\n\nBye");
        assert!(m.is_empty());
        let (_, m) = fill("[Quote link] {link} [Quote link]", &v);
        assert_eq!(m, ["Quote link", "link"]);
        let (t, m) = fill("Keep {{contact.first_name}} and 5 [ or { alone", &v);
        assert_eq!(t, "Keep {{contact.first_name}} and 5 [ or { alone");
        assert!(m.is_empty());
    }

    #[test]
    fn an_editor_can_change_words_but_not_what_a_step_is() {
        let p = playbook("stalled-deal").unwrap();
        let s = merge_steps(
            p,
            &json!([{ "body": "Call them", "channel": "email", "to": "contact" }]),
        );
        assert_eq!(s.len(), p.steps.len());
        assert_eq!(
            (s[0].body.as_str(), s[0].channel.as_str(), s[0].to.as_str()),
            ("Call them", "task", "owner")
        );
        assert_eq!(s[1].body, p.steps[1].body);
    }

    #[test]
    fn a_weekend_moves_to_monday() {
        let sat: DateTime<Utc> = "2027-01-02T15:00:00Z".parse().unwrap();
        assert_eq!(
            next_business_day(sat, chrono_tz::America::New_York).weekday(),
            Weekday::Mon
        );
    }
}
