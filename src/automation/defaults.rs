//! The DEFAULT BEHAVIOURAL CADENCE every workspace gets (David, 2026-12-04).
//!
//! THE PRODUCT POINT, in his words: a CRM should not make a customer BUILD a workflow to get
//! ordinary sales behaviour. "Say I need to check whether a customer has a certain tag. Why burn AI
//! credits on that? A simple if/else rule can handle it." So a brand-new workspace arrives with a
//! follow-up cadence already ACTIVE, driven by events CoreSwift already emits, and every step of it
//! is a rule — no model call, no credit spent, nothing to author.
//!
//! WHAT MAKES A RULE "THE DEFAULT CADENCE": `trigger_config.default_cadence = true` plus a
//! `cadence_step` slug. That marker is what [`is_default_cadence`] reads, and it is the ONLY thing
//! that lets a rule run on a plan whose `modules` table does not sell the automation builder (see
//! `engine::rule_allowed`). Authoring your own rules is a paid capability; being looked after is
//! not.
//!
//! IDEMPOTENT BY NAME PER TENANT (`WHERE NOT EXISTS`): the mint runs this inside its own
//! transaction, and a re-run (or an adoption arm re-running it) must never duplicate a step. A
//! customer who PAUSED a step keeps it paused — the seed only inserts the steps that are absent, it
//! never rewrites an existing row.
//!
//! THE STEPS, and why each is a rule rather than a model call:
//!   new_lead      contact.created  -> a task for a person, today. A new lead is a fact, not a
//!                                     judgement: an if/else on the event label decides it.
//!   no_reply_3d   contact.created, wait 3 days, only if no reply -> a nudge task. Timing plus a
//!                                     reply check: both are comparisons, not reading.
//!   email_opened  email.opened     -> a follow-up task. The OPEN is the fact; whether it is worth
//!                                     a call is the rule's standing assumption, which the customer
//!                                     can pause.
//!   quiet_30d     contact.inactive -> a win-back task after 30 quiet days (the clock scanner asks
//!                                     the question; the answer is a date comparison).
//!
//! NONE of them sends mail. Sending needs a template and the customer's own wording, so the cadence
//! hands work to a PERSON (`CreateTask`, the action that already has an owner and a due date) and
//! leaves the message to them.

use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

/// `trigger_config.default_cadence` — the marker that says "this rule came with the workspace".
pub const DEFAULT_CADENCE_FLAG: &str = "default_cadence";

/// Is this rule one of the default behavioural-cadence steps?
///
/// Reads the marker, never the name: a customer may rename a step, and a rule they wrote themselves
/// must never inherit the exemption from the automation plan gate.
pub fn is_default_cadence(rule: &super::models::AutomationRule) -> bool {
    rule.trigger_config
        .get(DEFAULT_CADENCE_FLAG)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// The cadence step slug a rule carries (`new_lead`, `no_reply_3d`, …), when it is a cadence rule.
pub fn cadence_step(rule: &super::models::AutomationRule) -> Option<String> {
    rule.trigger_config
        .get("cadence_step")
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

/// One seeded step: everything the INSERT needs, kept as data so the console copy and the seed can
/// never drift apart by a paragraph.
struct SeedStep {
    step: &'static str,
    name: &'static str,
    description: &'static str,
    trigger_type: &'static str,
    trigger_config: fn() -> serde_json::Value,
    action_config: fn() -> serde_json::Value,
}

/// The four steps, in the order a lead meets them.
fn steps() -> Vec<SeedStep> {
    vec![
        SeedStep {
            step: "new_lead",
            name: "New lead — call them today",
            description: "When a contact is created, a task appears for a person to call them the \
                          same day. A rule on the creation event; it does not read anything.",
            trigger_type: "contact.created",
            trigger_config: || {
                json!({
                    "default_cadence": true,
                    "cadence_step": "new_lead"
                })
            },
            action_config: || {
                json!({
                    "title": "Call the new lead — first contact",
                    "notes": "They just arrived in CoreSwift. A same-day call is the biggest \
                              single lever on whether they convert.",
                    "due_in_days": 0,
                    "priority": "high"
                })
            },
        },
        SeedStep {
            step: "no_reply_3d",
            name: "No reply in 3 days — nudge",
            description: "Three days after a contact is created, if they have not replied, a task \
                          appears to send a nudge. A wait and a yes/no check on whether they \
                          answered — no reading of the message.",
            trigger_type: "contact.created",
            trigger_config: || {
                json!({
                    "default_cadence": true,
                    "cadence_step": "no_reply_3d",
                    "delay_minutes": 4320,
                    "condition": { "type": "no_reply" }
                })
            },
            action_config: || {
                json!({
                    "title": "Nudge — no reply after 3 days",
                    "notes": "They have not answered since they arrived. Send a short nudge from \
                              your own mailbox.",
                    "due_in_days": 0,
                    "priority": "normal"
                })
            },
        },
        SeedStep {
            step: "email_opened",
            name: "Email opened — follow up while it is fresh",
            description: "When your email tool reports that a contact opened your email, a task \
                          appears to follow up. The open is the fact; the rule decides — no model \
                          reads the message.",
            trigger_type: "email.opened",
            trigger_config: || {
                json!({
                    "default_cadence": true,
                    "cadence_step": "email_opened"
                })
            },
            action_config: || {
                json!({
                    "title": "They opened your email — follow up today",
                    "notes": "An open is the cheapest signal of interest you will get. Call or \
                              reply while it is fresh.",
                    "due_in_days": 0,
                    "priority": "normal"
                })
            },
        },
        SeedStep {
            step: "quiet_30d",
            name: "Quiet for 30 days — win-back",
            description: "When a contact has had no activity for 30 days, a task appears to try a \
                          win-back. A date comparison against their last contact — nothing is \
                          read or interpreted.",
            trigger_type: "contact.inactive",
            trigger_config: || {
                json!({
                    "default_cadence": true,
                    "cadence_step": "quiet_30d",
                    "days": 30,
                    "recheck_days": 30
                })
            },
            action_config: || {
                json!({
                    "title": "Win-back — quiet for 30 days",
                    "notes": "Nothing has happened with this contact in a month. Worth one \
                              personal note before they go cold for good.",
                    "due_in_days": 0,
                    "priority": "low"
                })
            },
        },
    ]
}

/// The cadence step slugs, for the console and for tests.
pub fn step_slugs() -> Vec<&'static str> {
    vec!["new_lead", "no_reply_3d", "email_opened", "quiet_30d"]
}

/// Seed the default cadence for one workspace, inside the caller's transaction.
///
/// Called by the ONE account writer (`auth::signup::create_account`), so every door that mints an
/// account — the public signup and the machine provisioning endpoint — arrives with it. Returns the
/// number of steps inserted (0 on a re-run of a workspace that already has them).
pub async fn seed_default_cadence(
    conn: &mut PgConnection,
    tenant_id: Uuid,
) -> Result<usize, sqlx::Error> {
    let mut inserted = 0usize;
    for step in steps() {
        // The slug is written HERE from the struct, not trusted to the config literal, so the four
        // step names have exactly one source and a typo cannot seed a step the screen cannot name.
        let mut trigger_config = (step.trigger_config)();
        if let Some(obj) = trigger_config.as_object_mut() {
            obj.insert("cadence_step".into(), json!(step.step));
        }
        // `WHERE NOT EXISTS` on (tenant, name): the whole seed is re-runnable, and a step the
        // customer paused (or renamed, which keeps the name they chose out of the way) is never
        // touched. `ON CONFLICT` cannot express this because there is no unique index on the pair.
        let res = sqlx::query(
            "INSERT INTO automation_rules \
                (id, tenant_id, name, description, trigger_type, trigger_config, action_type, \
                 action_config, is_active) \
             SELECT $1::uuid, $2::uuid, $3::varchar, $4::text, $5::varchar, $6::jsonb, \
                    'CreateTask'::varchar, $7::jsonb, true \
              WHERE NOT EXISTS ( \
                    SELECT 1 FROM automation_rules \
                     WHERE tenant_id = $2::uuid AND name = $3::varchar)",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(step.name)
        .bind(step.description)
        .bind(step.trigger_type)
        .bind(trigger_config.clone())
        .bind((step.action_config)())
        .execute(&mut *conn)
        .await?;
        inserted += res.rows_affected() as usize;
    }
    Ok(inserted)
}

/// The same seed on a pool, for a workspace that already exists (used by the cadence endpoint's
/// "restore the default steps" arm — a customer can pause a step, never lose the set).
pub async fn seed_default_cadence_pool(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
) -> Result<usize, sqlx::Error> {
    let mut conn = db.acquire().await?;
    seed_default_cadence(&mut conn, tenant_id).await
}
