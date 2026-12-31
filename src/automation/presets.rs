//! Automation presets (kanban t_1f2acf89).
//!
//! The 12 user-facing automation types. A type is a MASTER PRESET owned by the SwiftSoftware admin
//! (`automation_presets`), seeded here on first use, and a rule keeps a SNAPSHOT of the preset it
//! was created from so a later master edit never moves an automation that already exists.
//!
//! The hidden GROUP (`sales` / `service` / `ongoing`) is what enforces the stop rules:
//!   * sales   — a reply, a booking or a purchase ends every running sales automation for the contact
//!   * service — never counted toward the message cap, stops only on its own event
//!   * ongoing — keeps running after a reply (a newsletter stops on unsubscribe, not on a reply)

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

pub const HOURS_START: u32 = 9;
pub const HOURS_END: u32 = 20;

pub fn default_hours() -> Value {
    json!({ "start": "09:00", "end": "20:00", "tz": "contact" })
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PresetRow {
    pub preset_key: String,
    pub name: String,
    pub grp: String,
    pub starts_when: Value,
    pub send_schedule_text: String,
    pub steps: Value,
    pub stop_rules: Value,
    pub counts_toward_cap: bool,
    pub sending_hours: Value,
    pub starter_messages: Value,
    pub legal_required: bool,
    pub is_custom: bool,
    pub sort_order: i32,
}

fn step(anchor: &str, offset_minutes: i64, subject: &str, body: &str) -> Value {
    json!({
        "anchor": anchor,
        "offset_minutes": offset_minutes,
        "subject": subject,
        "body": body
    })
}

/// The 12 original types, then the 7 milestone types (audit gap 12.8).
pub fn seed() -> Vec<PresetRow> {
    let mut all = first_twelve();
    all.extend(crate::milestones::service::preset_rows());
    all
}

fn first_twelve() -> Vec<PresetRow> {
    let hrs = default_hours();
    let starter = |steps: &Value| -> Value {
        steps
            .as_array()
            .map(|a| {
                Value::Array(
                    a.iter()
                        .filter_map(|s| {
                            Some(json!({
                                "subject": s.get("subject")?.as_str()?,
                                "body": s.get("body")?.as_str()?
                            }))
                        })
                        .collect(),
                )
            })
            .unwrap_or_else(|| json!([]))
    };

    let new_lead = json!([
        step("trigger", 0, "Thanks for reaching out, {{first_name}}", "Hi {{first_name}},\n\nThanks for getting in touch with {{account_name}}. I would love to hear what you need and help you get started.\n\nReply to this email or pick a time that suits you.\n\n{{account_name}}"),
        step("trigger", 1440, "A quick follow-up, {{first_name}}", "Hi {{first_name}},\n\nJust following up on my note yesterday. Is there anything I can answer for you?\n\n{{account_name}}"),
        step("trigger", 4320, "Still thinking it over?", "Hi {{first_name}},\n\nNo pressure at all — I wanted to check whether you had any questions about what we discussed.\n\n{{account_name}}"),
        step("trigger", 7200, "Can I help you decide?", "Hi {{first_name}},\n\nIf it would help, I can walk you through the options in a quick call or email.\n\n{{account_name}}"),
        step("trigger", 11520, "Checking in, {{first_name}}", "Hi {{first_name}},\n\nI will keep this short: if the timing is not right, tell me and I will stop following up.\n\n{{account_name}}"),
        step("trigger", 17280, "One last note", "Hi {{first_name}},\n\nI have not heard back, so I will leave this in your hands. Whenever you are ready, just reply.\n\n{{account_name}}")
    ]);
    let quote = json!([
        // kanban t_6adfc57b: starts 3 days after a quote is sent if it is still not accepted — the
        // steps land on days 3, 5 and 7 after the quote was sent.
        step("trigger", 0, "Following up on your quote", "Hi {{first_name}},\n\nI wanted to check that you received your quote and see if you had any questions.\n\n{{account_name}}"),
        step("trigger", 2880, "Any questions about the quote?", "Hi {{first_name}},\n\nHappy to adjust anything in the quote so it works for you — just let me know.\n\n{{account_name}}"),
        step("trigger", 5760, "Your quote is still open", "Hi {{first_name}},\n\nYour quote is still available whenever you are ready. Reply and I will take it from there.\n\n{{account_name}}")
    ]);
    let winback = json!([
        step("trigger", 0, "Good to see you again, {{first_name}}", "Hi {{first_name}},\n\nIt has been a while. We would love to help you again — here is what is new at {{account_name}}.\n\n{{account_name}}"),
        step("trigger", 5760, "A small reminder, {{first_name}}", "Hi {{first_name}},\n\nIf there is anything you need, we are one reply away.\n\n{{account_name}}"),
        step("trigger", 14400, "We are here when you are ready", "Hi {{first_name}},\n\nWhenever you are ready to pick things up again, just reply.\n\n{{account_name}}")
    ]);
    let appointment = json!([
        step("appointment", -1440, "Your appointment is tomorrow", "Hi {{first_name}},\n\nThis is a reminder of your appointment at {{account_name}} tomorrow. Reply if you need to change the time.\n\n{{account_name}}"),
        step("appointment", -120, "Your appointment is in 2 hours", "Hi {{first_name}},\n\nSee you in 2 hours for your appointment at {{account_name}}.\n\n{{account_name}}")
    ]);
    let payment = json!([
        step("due_date", -4320, "Your invoice is due in 3 days", "Hi {{first_name}},\n\nYour invoice from {{account_name}} is due in 3 days.\n\n{{account_name}}"),
        step("due_date", 0, "Your invoice is due today", "Hi {{first_name}},\n\nA friendly reminder that your invoice from {{account_name}} is due today.\n\n{{account_name}}"),
        step("due_date", 4320, "Your invoice is 3 days late", "Hi {{first_name}},\n\nYour invoice from {{account_name}} is now 3 days past due. Please let us know if anything is unclear.\n\n{{account_name}}"),
        step("due_date", 10080, "Your invoice is 7 days late", "Hi {{first_name}},\n\nYour invoice from {{account_name}} is now 7 days past due. Please reply so we can sort it out.\n\n{{account_name}}")
    ]);
    let renewal = json!([
        step("renewal", -43200, "Your renewal is coming up in 30 days", "Hi {{first_name}},\n\nYour plan with {{account_name}} renews in 30 days. Reply if you would like to change anything.\n\n{{account_name}}"),
        step("renewal", -10080, "Your renewal is in 7 days", "Hi {{first_name}},\n\nYour plan with {{account_name}} renews in 7 days.\n\n{{account_name}}")
    ]);
    let onboarding = json!([
        step("trigger", 0, "Welcome aboard, {{first_name}}", "Hi {{first_name}},\n\nWelcome to {{account_name}}. Here is what happens next, and what we need from you to get you set up.\n\n{{account_name}}"),
        step("trigger", 2880, "Getting you set up", "Hi {{first_name}},\n\nLet us know how you are getting on with the setup — reply any time with questions.\n\n{{account_name}}"),
        step("trigger", 7200, "A hand with setup?", "Hi {{first_name}},\n\nIs there anything holding up your setup? We are glad to help.\n\n{{account_name}}"),
        step("trigger", 14400, "Checking in", "Hi {{first_name}},\n\nJust checking you have everything you need to get started.\n\n{{account_name}}")
    ]);
    let after_sale = json!([
        step("trigger", 1440, "Thanks for your purchase, {{first_name}}", "Hi {{first_name}},\n\nThank you for your order with {{account_name}}. We hope everything is as you expected.\n\n{{account_name}}"),
        step("trigger", 10080, "How are things working out?", "Hi {{first_name}},\n\nOne week on — is everything working well for you? Reply if we can help.\n\n{{account_name}}"),
        step("trigger", 43200, "A month on", "Hi {{first_name}},\n\nA month since your order from {{account_name}} — thank you again. Let us know if there is anything you need.\n\n{{account_name}}")
    ]);
    let review = json!([
        step("trigger", 1440, "How did we do, {{first_name}}?", "Hi {{first_name}},\n\nThank you for choosing {{account_name}}. Would you mind leaving a quick review? It really helps us.\n\n{{account_name}}"),
        step("trigger", 5760, "A gentle reminder about your review", "Hi {{first_name}},\n\nJust a reminder — if you have a moment, a short review of {{account_name}} would mean a lot.\n\n{{account_name}}")
    ]);
    let referral = json!([
        step("trigger", 10080, "Know someone who could use us?", "Hi {{first_name}},\n\nThank you again for choosing {{account_name}}. If you know someone who would benefit from what we do, we would be grateful for the introduction.\n\n{{account_name}}")
    ]);
    let newsletter = json!([
        step("trigger", 0, "Hello from {{account_name}}", "Hi {{first_name}},\n\nThank you for joining our list. Here is the latest news from {{account_name}}.\n\n{{account_name}}")
    ]);
    let custom = json!([step(
        "trigger",
        0,
        "Your message",
        "Hi {{first_name}},\n\nWrite your message here.\n\n{{account_name}}"
    )]);

    vec![
        PresetRow {
            preset_key: "new-lead-follow-up".into(),
            name: "New lead follow-up".into(),
            grp: "sales".into(),
            starts_when: json!({"trigger_type":"contact.created","label":"New lead added"}),
            send_schedule_text: "Right away, then days 1, 3, 5, 8 and 12".into(),
            starter_messages: starter(&new_lead),
            steps: new_lead,
            stop_rules: json!(["reply", "booking", "purchase"]),
            counts_toward_cap: true,
            sending_hours: hrs.clone(),
            legal_required: false,
            is_custom: false,
            sort_order: 1,
        },
        PresetRow {
            preset_key: "quote-follow-up".into(),
            name: "Quote follow-up".into(),
            grp: "sales".into(),
            starts_when: json!({"trigger_type":"QuoteNotAccepted","label":"Quote not accepted after 3 days","trigger_config":{"days":3}}),
            send_schedule_text: "Starts 3 days after a quote is sent if it is still not accepted — then 3 more days later, then 5 after that".into(),
            starter_messages: starter(&quote),
            steps: quote,
            stop_rules: json!(["quote_accepted", "quote_declined", "reply"]),
            counts_toward_cap: true,
            sending_hours: hrs.clone(),
            legal_required: false,
            is_custom: false,
            sort_order: 2,
        },
        PresetRow {
            preset_key: "win-back".into(),
            name: "Win-back".into(),
            grp: "sales".into(),
            starts_when: json!({"trigger_type":"contact.inactive","label":"Quiet for 90 days","trigger_config":{"days":90}}),
            send_schedule_text: "Days 0, 4 and 10".into(),
            starter_messages: starter(&winback),
            steps: winback,
            stop_rules: json!(["reply", "booking", "purchase"]),
            counts_toward_cap: true,
            sending_hours: hrs.clone(),
            legal_required: false,
            is_custom: false,
            sort_order: 3,
        },
        PresetRow {
            preset_key: "appointment-reminder".into(),
            name: "Appointment reminder".into(),
            grp: "service".into(),
            starts_when: json!({"trigger_type":"AppointmentBooked","label":"Appointment booked"}),
            send_schedule_text: "24 hours and 2 hours before".into(),
            starter_messages: starter(&appointment),
            steps: appointment,
            stop_rules: json!(["appointment_canceled", "appointment_rescheduled"]),
            counts_toward_cap: false,
            sending_hours: hrs.clone(),
            legal_required: false,
            is_custom: false,
            sort_order: 4,
        },
        PresetRow {
            preset_key: "payment-reminder".into(),
            name: "Payment reminder".into(),
            grp: "service".into(),
            starts_when: json!({"trigger_type":"InvoiceSent","label":"Invoice sent"}),
            send_schedule_text: "3 days before, due date, then 3 and 7 days late".into(),
            starter_messages: starter(&payment),
            steps: payment,
            stop_rules: json!(["invoice_paid", "invoice_voided"]),
            counts_toward_cap: false,
            sending_hours: hrs.clone(),
            legal_required: true,
            is_custom: false,
            sort_order: 5,
        },
        PresetRow {
            preset_key: "renewal-reminder".into(),
            name: "Renewal reminder".into(),
            grp: "service".into(),
            starts_when: json!({"trigger_type":"date.renewal","label":"Subscription started"}),
            send_schedule_text: "30 and 7 days before (yearly)".into(),
            starter_messages: starter(&renewal),
            steps: renewal,
            stop_rules: json!(["subscription_canceled", "subscription_paused"]),
            counts_toward_cap: false,
            sending_hours: hrs.clone(),
            legal_required: true,
            is_custom: false,
            sort_order: 6,
        },
        PresetRow {
            preset_key: "new-customer-onboarding".into(),
            name: "New customer onboarding".into(),
            grp: "service".into(),
            starts_when: json!({"trigger_type":"ListAdded","label":"Customer added"}),
            send_schedule_text: "Right away, then days 2, 5 and 10".into(),
            starter_messages: starter(&onboarding),
            steps: onboarding,
            stop_rules: json!(["setup_finished"]),
            counts_toward_cap: false,
            sending_hours: hrs.clone(),
            legal_required: false,
            is_custom: false,
            sort_order: 7,
        },
        PresetRow {
            preset_key: "after-sale-follow-up".into(),
            name: "After-sale follow-up".into(),
            grp: "ongoing".into(),
            starts_when: json!({"trigger_type":"PurchaseMade","label":"Purchase made"}),
            send_schedule_text: "Days 1, 7 and 30".into(),
            starter_messages: starter(&after_sale),
            steps: after_sale,
            stop_rules: json!(["refund", "support_ticket_opened"]),
            counts_toward_cap: true,
            sending_hours: hrs.clone(),
            legal_required: false,
            is_custom: false,
            sort_order: 8,
        },
        PresetRow {
            preset_key: "review-request".into(),
            name: "Review request".into(),
            grp: "ongoing".into(),
            starts_when: json!({"trigger_type":"JobDone","label":"Job marked done"}),
            send_schedule_text: "Day 1, one reminder on day 4".into(),
            starter_messages: starter(&review),
            steps: review,
            stop_rules: json!(["review_link_clicked"]),
            counts_toward_cap: true,
            sending_hours: hrs.clone(),
            legal_required: false,
            is_custom: false,
            sort_order: 9,
        },
        PresetRow {
            preset_key: "referral-request".into(),
            name: "Referral request".into(),
            grp: "ongoing".into(),
            starts_when: json!({"trigger_type":"JobDone","label":"Job marked done"}),
            send_schedule_text: "Day 7".into(),
            starter_messages: starter(&referral),
            steps: referral,
            stop_rules: json!(["referral_link_shared"]),
            counts_toward_cap: true,
            sending_hours: hrs.clone(),
            legal_required: false,
            is_custom: false,
            sort_order: 10,
        },
        PresetRow {
            preset_key: "newsletter".into(),
            name: "Newsletter".into(),
            grp: "ongoing".into(),
            starts_when: json!({"trigger_type":"ListAdded","label":"Joins the list"}),
            send_schedule_text: "On the user's schedule".into(),
            starter_messages: starter(&newsletter),
            steps: newsletter,
            stop_rules: json!(["unsubscribe"]),
            counts_toward_cap: true,
            sending_hours: hrs.clone(),
            legal_required: false,
            is_custom: false,
            sort_order: 11,
        },
        PresetRow {
            preset_key: "custom".into(),
            name: "Custom".into(),
            grp: "sales".into(),
            starts_when: json!({"trigger_type":"","label":"User chooses"}),
            send_schedule_text: "User chooses".into(),
            starter_messages: starter(&custom),
            steps: custom,
            stop_rules: json!([]),
            counts_toward_cap: true,
            sending_hours: hrs.clone(),
            legal_required: false,
            is_custom: true,
            sort_order: 12,
        },
    ]
    .into_iter()
    .chain(
        // THE 7 MILESTONE AUTOMATION TYPES (coreswift-playbooks v1, David 31 Dec 2026): each is a
        // master preset whose rules start OFF (`sending_default = false`), because an alert by
        // email or text counts as sending.
        crate::playbook_library::milestone::automation_preset_steps()
            .into_iter()
            .map(|(key, name, grp, steps, sends, counts, order)| PresetRow {
                preset_key: key,
                name,
                grp: grp.to_string(),
                starts_when: json!({"trigger_type": "", "label": sends}),
                send_schedule_text: sends,
                starter_messages: starter(&steps),
                steps,
                stop_rules: json!([]),
                counts_toward_cap: counts,
                sending_hours: hrs.clone(),
                legal_required: false,
                is_custom: false,
                sort_order: order,
            }),
    )
    .collect()
}

/// Idempotent: inserts any missing master preset. An existing row (possibly edited by the admin) is
/// NEVER overwritten.
pub async fn ensure_master_presets(db: &PgPool) -> Result<(), sqlx::Error> {
    for p in seed() {
        sqlx::query(
            "INSERT INTO automation_presets
                (preset_key, name, grp, starts_when, send_schedule_text, steps, stop_rules,
                 counts_toward_cap, sending_hours, starter_messages, legal_required, is_custom, sort_order)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
             ON CONFLICT (preset_key) DO NOTHING",
        )
        .bind(&p.preset_key)
        .bind(&p.name)
        .bind(&p.grp)
        .bind(&p.starts_when)
        .bind(&p.send_schedule_text)
        .bind(&p.steps)
        .bind(&p.stop_rules)
        .bind(p.counts_toward_cap)
        .bind(&p.sending_hours)
        .bind(&p.starter_messages)
        .bind(p.legal_required)
        .bind(p.is_custom)
        .bind(p.sort_order)
        .execute(db)
        .await?;
    }
    // The 7 milestone types start with sending OFF (an alert by email or text counts as sending).
    let milestone_keys: Vec<&str> = crate::playbook_library::milestone::NEW_AUTOMATION_TYPE_KEYS
        .iter()
        .map(|(_, k)| *k)
        .collect();
    sqlx::query(
        "UPDATE automation_presets SET sending_default = false \
          WHERE preset_key = ANY($1) AND sending_default IS NOT false",
    )
    .bind(&milestone_keys)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn load_master_presets(db: &PgPool) -> Result<Vec<PresetRow>, sqlx::Error> {
    ensure_master_presets(db).await?;
    sqlx::query_as::<_, PresetRow>(
        "SELECT preset_key, name, grp, starts_when, send_schedule_text, steps, stop_rules, \
                counts_toward_cap, sending_hours, starter_messages, legal_required, is_custom, sort_order \
           FROM automation_presets ORDER BY sort_order, name",
    )
    .fetch_all(db)
    .await
}

/// Resolve a rule's automation_type to its preset: a master `preset_key`, or `own:<uuid>` for a
/// preset the account saved for itself (visible only to that account).
pub async fn resolve_preset(
    db: &PgPool,
    tenant_id: Uuid,
    automation_type: &str,
) -> Result<Option<PresetRow>, sqlx::Error> {
    if let Some(id_text) = automation_type.strip_prefix("own:") {
        let Ok(id) = Uuid::parse_str(id_text) else {
            return Ok(None);
        };
        let row: Option<(String, String, Value)> = sqlx::query_as(
            "SELECT name, based_on, settings FROM tenant_automation_presets WHERE id = $1 AND tenant_id = $2",
        )
        .bind(id)
        .bind(tenant_id)
        .fetch_optional(db)
        .await?;
        let Some((name, based_on, settings)) = row else {
            return Ok(None);
        };
        return Ok(Some(PresetRow {
            preset_key: automation_type.to_string(),
            name,
            grp: settings
                .get("group")
                .and_then(|v| v.as_str())
                .unwrap_or("sales")
                .to_string(),
            starts_when: settings
                .get("starts_when")
                .cloned()
                .unwrap_or_else(|| json!({})),
            send_schedule_text: settings
                .get("send_schedule_text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            steps: settings.get("steps").cloned().unwrap_or_else(|| json!([])),
            stop_rules: settings
                .get("stop_rules")
                .cloned()
                .unwrap_or_else(|| json!([])),
            counts_toward_cap: settings
                .get("counts_toward_cap")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            sending_hours: settings
                .get("sending_hours")
                .cloned()
                .unwrap_or_else(default_hours),
            starter_messages: settings
                .get("starter_messages")
                .cloned()
                .unwrap_or_else(|| json!([])),
            legal_required: settings
                .get("legal_required")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            is_custom: based_on == "custom",
            sort_order: 1000,
        }));
    }
    ensure_master_presets(db).await?;
    let row = sqlx::query_as::<_, PresetRow>(
        "SELECT preset_key, name, grp, starts_when, send_schedule_text, steps, stop_rules, \
                counts_toward_cap, sending_hours, starter_messages, legal_required, is_custom, sort_order \
           FROM automation_presets WHERE preset_key = $1",
    )
    .bind(automation_type)
    .fetch_optional(db)
    .await?;
    Ok(row)
}

/// The snapshot a rule stores at creation time — the master preset may change later and this rule
/// must not move with it.
pub fn snapshot(
    preset: &PresetRow,
    used_type: &str,
    group: &str,
    counts_toward_cap: bool,
    sending_hours: &Value,
    stop_rules: &Value,
    steps: &Value,
    legal_required: bool,
) -> Value {
    json!({
        "type": used_type,
        "name": preset.name,
        "group": group,
        "counts_toward_cap": counts_toward_cap,
        "sending_hours": sending_hours,
        "stop_rules": stop_rules,
        "steps": steps,
        "starts_when": preset.starts_when,
        "send_schedule_text": preset.send_schedule_text,
        "legal_required": legal_required,
        "snapshot_at": Utc::now(),
    })
}

/// The steps array a rule carries in its snapshot (empty = a plain single-action rule).
pub fn snapshot_steps(rule: &crate::automation::models::AutomationRule) -> Vec<Value> {
    rule.preset_snapshot
        .as_ref()
        .and_then(|s| s.get("steps"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

pub fn rule_legal_required(rule: &crate::automation::models::AutomationRule) -> bool {
    rule.preset_snapshot
        .as_ref()
        .and_then(|s| s.get("legal_required"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub fn parse_tz(name: &str) -> Tz {
    name.parse::<Tz>().unwrap_or(chrono_tz::America::New_York)
}

pub async fn contact_tz(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> String {
    let tz: Option<String> = sqlx::query_scalar(
        "SELECT NULLIF(trim(timezone), '') FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten();
    match tz {
        Some(t) => t,
        None => crate::lists::welcome::workspace_tz(db, tenant_id).await,
    }
}

fn at_local(tz: Tz, date: chrono::NaiveDate, time: NaiveTime) -> DateTime<Utc> {
    match tz.from_local_datetime(&date.and_time(time)) {
        chrono::LocalResult::Single(dt) => dt.with_timezone(&Utc),
        chrono::LocalResult::Ambiguous(a, b) => a.min(b).with_timezone(&Utc),
        chrono::LocalResult::None => (date.and_time(time).and_utc()) - Duration::hours(5),
    }
}

/// START/END hour read from a rule's sending_hours (`{"start":"09:00","end":"20:00"}`).
pub fn window_of(hours: &Value) -> (u32, u32) {
    fn parse(s: Option<&str>, d: u32) -> u32 {
        s.and_then(|v| v.split(':').next())
            .and_then(|h| h.parse::<u32>().ok())
            .filter(|h| *h <= 23)
            .unwrap_or(d)
    }
    let s = hours.get("start").and_then(|v| v.as_str());
    let e = hours.get("end").and_then(|v| v.as_str());
    (parse(s, HOURS_START), parse(e, HOURS_END))
}

fn window_bounds_for(start_h: u32, end_h: u32) -> (NaiveTime, NaiveTime) {
    (
        NaiveTime::from_hms_opt(start_h, 0, 0).unwrap_or_default(),
        NaiveTime::from_hms_opt(end_h, 0, 0).unwrap_or_default(),
    )
}

/// Inside the sending window (9 AM – 8 PM by default) in the contact's time zone?
pub fn within_window(due: DateTime<Utc>, tz: Tz, start_h: u32, end_h: u32) -> bool {
    let (start, end) = window_bounds_for(start_h, end_h);
    let t = due.with_timezone(&tz).time();
    t >= start && t < end
}

/// A reminder due outside sending hours GOES OUT EARLIER (never after the appointment): the latest
/// allowed instant at or before `due`. Inside the window it is unchanged.
pub fn clamp_earlier_window(due: DateTime<Utc>, tz: Tz, start_h: u32, end_h: u32) -> DateTime<Utc> {
    if within_window(due, tz, start_h, end_h) {
        return due;
    }
    let (start, end) = window_bounds_for(start_h, end_h);
    let local = due.with_timezone(&tz);
    let date = local.date_naive();
    let time = local.time();
    let target = if time >= end {
        at_local(tz, date, end)
    } else if time >= start {
        due
    } else {
        at_local(tz, date - Duration::days(1), end)
    };
    target.min(due)
}

/// A normal (not event-anchored) send due outside sending hours is DEFERRED to the next allowed
/// window — the same window the list-welcome rule already uses.
pub fn defer_window(due: DateTime<Utc>, tz: Tz, start_h: u32, end_h: u32) -> DateTime<Utc> {
    let (start, _end) = window_bounds_for(start_h, end_h);
    if within_window(due, tz, start_h, end_h) {
        return due;
    }
    let local = due.with_timezone(&tz);
    let target_date = if local.time() < start {
        local.date_naive()
    } else {
        local.date_naive() + Duration::days(1)
    };
    at_local(tz, target_date, start)
}

/// The message cap settings, read from the rule snapshot (never lived on the rule before 335).
pub fn snapshot_hours(rule: &crate::automation::models::AutomationRule) -> Value {
    rule.sending_hours
        .clone()
        .or_else(|| {
            rule.preset_snapshot
                .as_ref()
                .and_then(|s| s.get("sending_hours"))
                .cloned()
        })
        .unwrap_or_else(default_hours)
}
