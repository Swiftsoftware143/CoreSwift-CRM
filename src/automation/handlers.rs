use super::models::*;
use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;

/// Cancel every queue row this rule still has waiting — the LEDGER is kept, the SEND is not.
///
/// Kanban t_b54589a3: pausing a rule used to flip `is_active` and nothing else, so a step that was
/// already sitting in `delayed_actions` fired anyway when its wait elapsed. `cancelled = true` is
/// what the 60-second worker pass filters on (`executed = false AND cancelled = false`), so a
/// cancelled row can never run; `result.reason` is what the queue screen shows the operator
/// instead of silence. Called for a rule that is now (or was created) inactive, and before a rule
/// is deleted — a deleted rule's rows would otherwise have `source_rule_id` set to NULL by the FK
/// and be picked up by the legacy executor, i.e. fire with nobody able to see why.
pub(crate) async fn cancel_pending_for_rule<'e, E>(
    executor: E,
    tenant_id: Uuid,
    rule_id: Uuid,
) -> Result<u64, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    let res = sqlx::query(
        "UPDATE delayed_actions \
            SET cancelled = true, \
                status = 'cancelled', \
                result = jsonb_build_object( \
                    'condition', condition_type, \
                    'reason', 'rule paused - not sent', \
                    'executed', false), \
                updated_at = NOW() \
          WHERE source_rule_id = $1 AND tenant_id = $2 \
            AND executed = false AND cancelled = false",
    )
    .bind(rule_id)
    .bind(tenant_id)
    .execute(executor)
    .await?;
    Ok(res.rows_affected())
}

/// The rule as JSON with the number of steps this request cancelled beside it. Every existing
/// field is unchanged, so callers that read the rule body keep working.
fn rule_with_cancelled(
    rule: &AutomationRule,
    cancelled: u64,
) -> Result<serde_json::Value, AppError> {
    let mut body = serde_json::to_value(rule).map_err(|e| AppError::Internal(e.to_string()))?;
    if let Some(obj) = body.as_object_mut() {
        obj.insert("cancelled_pending".to_string(), json!(cancelled));
    }
    Ok(body)
}

/// POST /api/automation/rules/import-to-canvas — MOVE THE OLD RULES ONTO THE CANVAS (Card 22,
/// INSTALL.md step 6). Every rule of this account is offered to the canvas: one that converts
/// cleanly is published, switched on when it was on, and its old row is switched off straight
/// away; one the canvas cannot build yet answers "draft" with a plain sentence and the old rule
/// keeps running. Running it twice changes nothing. Only an account administrator may move rules.
pub async fn import_rules_to_canvas(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if !crate::auth::middleware::is_account_admin(&c.role) {
        return Err(AppError::ForbiddenReason(
            "Only an account administrator can move the rules onto the canvas.".into(),
        ));
    }
    let user = Uuid::parse_str(&c.sub).ok();
    let results = crate::canvas_host::import_legacy_rules(&s.db, t, user)
        .await
        .map_err(AppError::Internal)?;
    Ok(Json(json!({ "results": results })))
}

pub async fn list_rules(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(
        json!({"rules": sqlx::query_as::<_,AutomationRule>(concat!("SELECT ", rule_columns!(), " FROM automation_rules WHERE tenant_id=$1 ORDER BY name")).bind(t).fetch_all(&s.db).await?}),
    ))
}

/// GET /api/automation/calendar-options — THE DROPDOWN (kanban t_1064fdee, Card 19).
///
/// Every automation message step, every saved template and the calendar's own "Use it in
/// automations" panel read THIS list: the account's calendars by NAME, active first, each with the
/// ID a rule saves. Nothing else is needed — a calendar created a second ago is in it.
pub async fn calendar_options(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let cals = super::calendar_link::options(&s.db, t).await?;
    let rows: Vec<serde_json::Value> = cals
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "name": c.name,
                "kind": c.kind,
                "slug": c.slug,
                "is_active": c.is_active,
                "public_url": c.public_url(),
            })
        })
        .collect();
    Ok(Json(json!({ "calendars": rows })))
}

pub async fn create_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateRuleRequest>,
) -> ApiResult<impl IntoResponse> {
    let body = create_rule_inner(&s, &c, r).await?;
    Ok((StatusCode::CREATED, Json(body)))
}

/// The ONE creation path, shared by the console/API handler above and the win-back builder
/// (kanban t_8b82d1c2), which creates a NORMAL automation in draft through this same validation,
/// preset resolution and snapshot — never a second rule writer.
pub async fn create_rule_inner(
    s: &AppState,
    c: &Claims,
    r: CreateRuleRequest,
) -> Result<serde_json::Value, AppError> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if r.name.is_empty() {
        return Err(AppError::Validation("Name required".into()));
    }
    // TYPE IS REQUIRED (kanban t_1f2acf89): nobody can save an automation without choosing one of
    // the 12 presets (or one of the account's own saved presets, or Custom).
    let Some(automation_type) = r
        .automation_type
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return Err(AppError::Validation(
            "Choose what kind of automation this is".into(),
        ));
    };
    let preset = super::presets::resolve_preset(&s.db, t, automation_type)
        .await?
        .ok_or_else(|| AppError::Validation("Unknown automation type".into()))?;
    let valid_t = [
        "TagAdded",
        "TagRemoved",
        "StageChanged",
        "ScoreChanged",
        "ListAdded",
        "ListRemoved",
        "tag.assigned",
        "tag.unassigned",
        "stage.changed",
        "contact.created",
        "ContactCreated",
        "date.renewal",
        "contact.inactive",
        "email.opened",
        "LinkClicked",
        "link.clicked",
        // kanban t_1f2acf89: the two reply triggers
        "EmailReplied",
        "TextReplied",
        // the preset triggers the engine/booking door emits
        "AppointmentBooked",
        "QuoteSent",
        // kanban t_6adfc57b: the quote triggers — viewed, accepted, declined, expired, and
        // "not accepted after the chosen number of days" (trigger_config.days).
        "QuoteViewed",
        "QuoteAccepted",
        "QuoteDeclined",
        "QuoteExpired",
        "QuoteNotAccepted",
        // kanban t_f606caf8 (Card 5): the e-signature triggers — sent, signed, declined, and
        // "not signed after the number of days chosen on the document" (due_days).
        "EsignSent",
        "EsignSigned",
        "EsignDeclined",
        "EsignNotSigned",
        "InvoiceSent",
        // kanban t_80381fca (Card 15): the subscription triggers — started, renewing soon, renewed,
        // payment failed, past due, canceled.
        "SubscriptionStarted",
        "SubscriptionRenewingSoon",
        "SubscriptionRenewed",
        "SubscriptionPaymentFailed",
        "SubscriptionPastDue",
        "SubscriptionCanceled",
        // kanban t_a3ccbad0 (Card 16): the sponsorship triggers — the last booked day arrived
        // without a rebooking, and the same sponsor booked the same city with a later end date.
        "SponsorshipEnding",
        "SponsorshipRebooked",
        // kanban t_b921e0e6 (Card 6): the invoice triggers — paid, partly paid, and overdue after
        // the chosen number of days past the due date (trigger_config.days).
        "InvoicePaid",
        "InvoicePartlyPaid",
        "InvoiceOverdue",
        // kanban t_c90937c7 (Card 6B): discount codes — applied on a checkout or an invoice, and
        // redeemed when the invoice holding the code is paid in full (once per contact per code).
        "CouponApplied",
        "CouponRedeemed",
        // kanban t_2cfbb71f (Card 6C): order bumps and one-click upsells — a bump paid with the
        // checkout, an upsell charged on the card already used, an upsell the buyer said no to.
        "BumpAccepted",
        "UpsellAccepted",
        "UpsellDeclined",
        // kanban t_7ed58583 (Card 6E): the affiliate program — a sale just earned a commission,
        // and a payout was marked paid.
        "AffiliateCommissionEarned",
        "AffiliatePayoutPaid",
        // kanban t_134285b1 (Card 6F): digital delivery — a paid purchase just got its download
        // access, and the buyer opened one of their files.
        "DigitalProductDelivered",
        "DownloadClicked",
        "PurchaseMade",
        "JobDone",
        // kanban t_1064fdee (Card 19): the booking calendar's own events. Each may be limited to ONE
        // calendar with trigger_config.calendar_id; absent = any calendar on this account.
        "BookingRescheduled",
        "BookingCanceled",
        "BookingNoShow",
        "BookingCompleted",
        // audit gap 12.8: which event is in trigger_config.milestone (see src/milestones)
        "Milestone",
    ];
    let preset_trigger = preset
        .starts_when
        .get("trigger_type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let trigger_type = r
        .trigger_type
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or(preset_trigger);
    if trigger_type.is_empty() {
        return Err(AppError::Validation(
            "Choose when this automation starts".into(),
        ));
    }
    if !valid_t.contains(&trigger_type.as_str()) {
        return Err(AppError::Validation("Invalid trigger_type".into()));
    }
    let valid_a = [
        "AddTag",
        "RemoveTag",
        "MovePipeline",
        "AddToList",
        "RemoveFromList",
        "Webhook",
        "NotifyUser",
        "send_email",
        "send_sms",
        "pipeline.move",
        "scoring.update",
        "CreateTask",
        "create_task",
        "StartAutomation",
        "start_automation",
        "StopAutomation",
        "stop_automation",
        // kanban t_1064fdee (Card 19): send a booking link for the calendar named by
        // action_config.calendar_id (chosen by NAME in the dropdown; the ID is what is saved).
        "SendCalendarLink",
        "send_calendar_link",
        "MilestoneStep",
    ];
    let action_type = r
        .action_type
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "send_email".to_string());
    if !valid_a.contains(&action_type.as_str()) {
        return Err(AppError::Validation("Invalid action_type".into()));
    }
    // A MILESTONE TYPE FROM THE DROPDOWN is the matching playbook, one per account: install it, apply
    // the caller's wording, and answer with the rule. The same row the Milestones screen shows.
    if trigger_type == crate::milestones::service::TRIGGER {
        let code = preset.starts_when["trigger_config"]["milestone"].as_str();
        return create_milestone_rule(s, t, automation_type, code, &r).await;
    }
    if action_type == crate::milestones::service::ACTION {
        return Err(AppError::Validation("Invalid action_type".into()));
    }
    if r.is_active != Some(false) {
        crate::milestones::handlers::conflict_for_type(&s.db, t, automation_type).await?;
    }
    let name = crate::security::free_text::single_line(&r.name, "Rule name", 200)?;
    let description = crate::security::free_text::nul_free(r.description);
    let mut trigger_config = crate::security::free_text::strip_nul_json(
        &r.trigger_config.clone().unwrap_or_else(|| {
            preset
                .starts_when
                .get("trigger_config")
                .cloned()
                .unwrap_or_else(|| json!({}))
        }),
    );
    if let Some(obj) = trigger_config.as_object_mut() {
        // the preset's first delay rides on the trigger config, exactly like a hand-made rule
        if let Some(first) = preset
            .steps
            .as_array()
            .and_then(|a| a.first())
            .and_then(|s| s.get("offset_minutes"))
            .and_then(|v| v.as_i64())
        {
            if first > 0 && !obj.contains_key("delay_minutes") {
                obj.insert("delay_minutes".into(), json!(first));
            }
        }
    }
    let action_config = crate::security::free_text::strip_nul_json(
        &r.action_config.clone().unwrap_or_else(|| json!({})),
    );
    crate::security::ssrf::check_action_config_url(&action_type, &action_config)?;

    // THE CALENDAR DROPDOWN'S TWO CHECKS (kanban t_1064fdee, Card 19). A rule saves a calendar ID;
    // an ID that names no calendar of THIS account is refused in words, so a link can never point
    // at another account's calendar or at nothing.
    let send_calendar_link = matches!(
        action_type.as_str(),
        "SendCalendarLink" | "send_calendar_link"
    );
    let action_calendar = action_config
        .get("calendar_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if send_calendar_link && action_calendar.is_none() {
        return Err(AppError::Validation(
            "Choose the calendar this automation sends a link to".into(),
        ));
    }
    for (field, raw) in [
        ("calendar_id", action_calendar.as_deref()),
        (
            "trigger_config.calendar_id",
            trigger_config
                .get("calendar_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ),
    ] {
        let Some(raw) = raw else { continue };
        let Ok(cid) = Uuid::parse_str(raw) else {
            return Err(AppError::Validation(format!(
                "{field} must be the calendar's ID from the calendar list"
            )));
        };
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM booking_calendars WHERE id = $1 AND tenant_id = $2)",
        )
        .bind(cid)
        .bind(t)
        .fetch_one(&s.db)
        .await?;
        if !exists {
            return Err(AppError::Validation(format!(
                "{field} does not name one of this account's calendars. Pick one from the calendar list."
            )));
        }
    }

    // the sequence: the preset's own steps (starter messages) unless the caller edited them
    let mut steps_value = r.steps.clone().unwrap_or_else(|| preset.steps.clone());
    if r.steps.is_none() {
        // a caller that only filled action_config (the classic single-message form) edits step 1
        if let Some(arr) = steps_value.as_array_mut() {
            if let Some(first) = arr.first_mut() {
                if let Some(obj) = first.as_object_mut() {
                    for key in ["subject", "body"] {
                        if let Some(v) = action_config.get(key).and_then(|v| v.as_str()) {
                            if !v.is_empty() {
                                obj.insert(key.into(), json!(v));
                            }
                        }
                    }
                }
            }
        }
    }
    let steps_value = crate::security::free_text::strip_nul_json(&steps_value);
    let sending_hours = crate::security::free_text::strip_nul_json(
        &r.sending_hours
            .clone()
            .unwrap_or_else(|| preset.sending_hours.clone()),
    );
    let counts_toward_cap = r.counts_toward_cap.unwrap_or(preset.counts_toward_cap);
    let priority = crate::message_cap::service::parse_priority(r.priority.as_deref())
        .map_err(AppError::Validation)?;
    let stop_rules = crate::security::free_text::strip_nul_json(
        &r.stop_rules
            .clone()
            .unwrap_or_else(|| preset.stop_rules.clone()),
    );
    let group = preset.grp.clone();
    let snapshot = super::presets::snapshot(
        &preset,
        automation_type,
        &group,
        counts_toward_cap,
        &sending_hours,
        &stop_rules,
        &steps_value,
        preset.legal_required,
    );

    // MISMATCH WARNING: a type that skips the message cap whose messages carry a sales offer
    // suggests a Sales type (otherwise reminders become a way round the cap).
    let warnings = sales_offer_warning(&steps_value, &group, counts_toward_cap);

    let is_active_input = match r.is_active {
        Some(v) => Some(v),
        // A milestone automation type starts with sending OFF (an alert by email or text counts as
        // sending), so a rule made from it is created inactive until the owner turns it on.
        None if crate::playbook_library::milestone::NEW_AUTOMATION_TYPE_KEYS
            .iter()
            .any(|(_, k)| *k == preset.preset_key) =>
        {
            Some(false)
        }
        None => None,
    };

    let rule = sqlx::query_as::<_, AutomationRule>(concat!(
        "INSERT INTO automation_rules
            (id, tenant_id, name, description, trigger_type, trigger_config, action_type, action_config,
             is_active, automation_type, automation_group, counts_toward_cap, sending_hours,
             preset_snapshot, stop_rules, priority)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,COALESCE($9,true),$10,$11,$12,$13,$14,$15,$16)
         RETURNING ",
        rule_columns!()
    ))
    .bind(Uuid::new_v4())
    .bind(t)
    .bind(&name)
    .bind(&description)
    .bind(&trigger_type)
    .bind(&trigger_config)
    .bind(&action_type)
    .bind(&action_config)
    .bind(is_active_input)
    .bind(automation_type)
    .bind(&group)
    .bind(counts_toward_cap)
    .bind(&sending_hours)
    .bind(&snapshot)
    .bind(&stop_rules)
    .bind(&priority)
    .fetch_one(&s.db)
    .await?;
    let cancelled = if rule.is_active {
        0
    } else {
        cancel_pending_for_rule(&s.db, t, rule.id).await?
    };
    let mut body = rule_with_cancelled(&rule, cancelled)?;
    if let Some(obj) = body.as_object_mut() {
        obj.insert("warnings".to_string(), json!(warnings));
        obj.insert("automation_group".to_string(), json!(group));
    }
    Ok(body)
}

async fn create_milestone_rule(
    s: &AppState,
    t: Uuid,
    automation_type: &str,
    preset_code: Option<&str>,
    r: &CreateRuleRequest,
) -> Result<serde_json::Value, AppError> {
    use crate::milestones::{handlers as ms, service as mss};
    let pb = r
        .trigger_config
        .as_ref()
        .and_then(|c| c["milestone"].as_str())
        .or(preset_code)
        .and_then(mss::playbook)
        .or_else(|| mss::playbook_for_type(automation_type))
        .ok_or_else(|| AppError::Validation("Choose a milestone".into()))?;
    let turn_on = r.is_active != Some(false);
    if turn_on {
        if let Some(n) = ms::conflict_for(&s.db, t, pb).await? {
            return Err(AppError::Conflict(format!(
                "\"{n}\" is already on and does the same job. Turn it off first."
            )));
        }
    }
    let (rule, new) = ms::install_one(&s.db, t, pb).await?;
    if !new {
        return Err(AppError::Conflict(format!(
            "\"{}\" is already on your Milestones screen. Edit it there.",
            rule.name
        )));
    }
    let name = crate::security::free_text::single_line(&r.name, "Rule name", 200)?;
    let steps = mss::merge_steps(
        pb,
        &crate::security::free_text::strip_nul_json(&r.steps.clone().unwrap_or_default()),
    );
    let mut snap = rule.preset_snapshot.clone().unwrap_or_else(|| json!({}));
    snap["steps"] = json!(steps);
    let hours = r
        .sending_hours
        .clone()
        .unwrap_or_else(|| snap["sending_hours"].clone());
    snap["sending_hours"] = hours.clone();
    let counts = r.counts_toward_cap.unwrap_or(rule.counts_toward_cap);
    snap["counts_toward_cap"] = json!(counts);
    let rule = sqlx::query_as::<_, AutomationRule>(concat!(
        "UPDATE automation_rules SET name = $3, preset_snapshot = $4, is_active = $5, sending_hours = $6, counts_toward_cap = $7, updated_at = now() \
          WHERE id = $1 AND tenant_id = $2 RETURNING ",
        rule_columns!()
    ))
    .bind(rule.id)
    .bind(t)
    .bind(&name)
    .bind(snap)
    .bind(turn_on)
    .bind(hours)
    .bind(counts)
    .fetch_one(&s.db)
    .await?;
    let mut body = rule_with_cancelled(&rule, 0)?;
    body["warnings"] = json!(pb.check.iter().collect::<Vec<_>>());
    body["automation_group"] = json!(pb.group);
    Ok(body)
}

/// A type that does NOT count toward the message cap must not carry a sales offer. Returns the
/// warning sentences the console shows before saving.
fn sales_offer_warning(
    steps: &serde_json::Value,
    group: &str,
    counts_toward_cap: bool,
) -> Vec<String> {
    if counts_toward_cap || group == "sales" {
        return vec![];
    }
    let text = steps
        .as_array()
        .map(|a| {
            a.iter()
                .map(|s| {
                    format!(
                        "{} {}",
                        s.get("subject").and_then(|v| v.as_str()).unwrap_or(""),
                        s.get("body").and_then(|v| v.as_str()).unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
        .to_lowercase();
    let signals = [
        "% off",
        "discount",
        "special offer",
        "offer ends",
        "buy now",
        "order now",
        "sale price",
        "coupon",
        "limited time",
        "deal",
    ];
    if signals.iter().any(|s| text.contains(s)) {
        vec!["This kind of automation does not count toward the message cap, and these messages look like a sales offer. Use a Sales type (for example New lead follow-up) so the message cap applies.".to_string()]
    } else {
        vec![]
    }
}

pub async fn get_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(json!(sqlx::query_as::<_, AutomationRule>(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules WHERE id=$1 AND tenant_id=$2"
    ))
    .bind(id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound(format!("Rule {id} not found")))?)))
}

pub async fn update_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateRuleRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // `is_active` is the real column (nullable). COALESCE keeps the card's semantics:
    // a NULL request value means "leave as is"; the read path reports NULL as enabled.
    //
    // PAUSE (kanban t_b54589a3): when the rule ends up inactive, every step it still has waiting is
    // cancelled in the SAME transaction as the flip — the console's "it will not fire" sentence is
    // only true if the queue agrees. Rows are kept as the ledger (`result.reason` says why).
    // Same free-text hygiene as the create door, including both JSON configs.
    let name = crate::security::free_text::optional_line(r.name.as_deref(), "Rule name", 200)?;
    let description = crate::security::free_text::nul_free(r.description);
    let trigger_config = r
        .trigger_config
        .as_ref()
        .map(crate::security::free_text::strip_nul_json);
    let action_config = r
        .action_config
        .as_ref()
        .map(crate::security::free_text::strip_nul_json);
    // Turning a renewal reminder OFF warns first (some locations require it): the caller must
    // repeat the request with confirm_renewal_off = true.
    let mut automation_type_for_update = r.automation_type.clone();
    // A MILESTONE RULE keeps what makes it one (its event, its action, its type); its wording and
    // numbers are edited on the Milestones screen. Turning either kind on checks for its twin.
    let current: Option<(String, serde_json::Value, Option<String>)> = sqlx::query_as(
        "SELECT trigger_type::text, trigger_config, automation_type FROM automation_rules WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?;
    if let Some((trigger, config, kind)) = &current {
        let milestone = trigger == crate::milestones::service::TRIGGER;
        let changes = |v: &Option<String>, now: &str| v.as_deref().is_some_and(|v| v != now);
        if milestone
            && (changes(&r.trigger_type, trigger)
                || changes(&r.action_type, crate::milestones::service::ACTION)
                || changes(&r.automation_type, kind.as_deref().unwrap_or(""))
                || r.trigger_config.as_ref().is_some_and(|c| c != config)
                || r.counts_toward_cap.is_some()
                || r.stop_rules.is_some())
        {
            return Err(AppError::Validation(
                "Edit this one on the Milestones screen.".into(),
            ));
        }
        if !milestone
            && (r.trigger_type.as_deref() == Some(crate::milestones::service::TRIGGER)
                || r.action_type.as_deref() == Some(crate::milestones::service::ACTION))
        {
            return Err(AppError::Validation(
                "Add a milestone from the Milestones screen.".into(),
            ));
        }
        if r.is_active == Some(true) {
            match config["milestone"]
                .as_str()
                .and_then(crate::milestones::service::playbook)
            {
                Some(pb) if milestone => {
                    if let Some(n) = crate::milestones::handlers::conflict_for(&s.db, t, pb).await?
                    {
                        return Err(AppError::Conflict(format!(
                            "\"{n}\" is already on and does the same job. Turn it off first."
                        )));
                    }
                }
                _ => {
                    crate::milestones::handlers::conflict_for_type(
                        &s.db,
                        t,
                        r.automation_type
                            .as_deref()
                            .or(kind.as_deref())
                            .unwrap_or(""),
                    )
                    .await?
                }
            }
        }
    }
    if r.is_active == Some(false) && r.confirm_renewal_off != Some(true) {
        let existing: Option<(Option<String>, Option<bool>)> = sqlx::query_as(
            "SELECT automation_type, is_active FROM automation_rules WHERE id = $1 AND tenant_id = $2",
        )
        .bind(id)
        .bind(t)
        .fetch_optional(&s.db)
        .await?;
        if let Some((Some(at), active)) = existing {
            if at == "renewal-reminder" && active.unwrap_or(true) {
                return Err(AppError::Validation(
                    "Some locations require renewal reminders. Confirm to turn it off.".into(),
                ));
            }
        }
    }
    let automation_group = match automation_type_for_update.as_deref() {
        Some(at) if !at.trim().is_empty() => {
            match super::presets::resolve_preset(&s.db, t, at.trim()).await? {
                Some(p) => {
                    automation_type_for_update = Some(at.trim().to_string());
                    Some(p.grp)
                }
                None => {
                    return Err(AppError::Validation("Unknown automation type".into()));
                }
            }
        }
        _ => {
            automation_type_for_update = None;
            None
        }
    };
    let priority_update: Option<String> = match r.priority.as_deref() {
        None => None,
        Some(raw) => Some(
            crate::message_cap::service::parse_priority(Some(raw)).map_err(AppError::Validation)?,
        ),
    };
    let mut tx = s.db.begin().await?;
    let rule = sqlx::query_as::<_,AutomationRule>(concat!("UPDATE automation_rules SET name=COALESCE($1,name), description=COALESCE($2,description), trigger_type=COALESCE($3,trigger_type), trigger_config=COALESCE($4,trigger_config), action_type=COALESCE($5,action_type), action_config=COALESCE($6,action_config), is_active=COALESCE($7,is_active), automation_type=COALESCE($10,automation_type), automation_group=COALESCE($11,automation_group), counts_toward_cap=COALESCE($12,counts_toward_cap), sending_hours=COALESCE($13,sending_hours), stop_rules=COALESCE($14,stop_rules), priority=COALESCE($15,priority), updated_at=NOW() WHERE id=$8 AND tenant_id=$9 RETURNING ", rule_columns!()))
        .bind(&name).bind(&description).bind(&r.trigger_type).bind(&trigger_config).bind(&r.action_type).bind(&action_config).bind(r.is_active).bind(id).bind(t)
        .bind(&automation_type_for_update).bind(&automation_group).bind(r.counts_toward_cap).bind(&r.sending_hours).bind(&r.stop_rules).bind(&priority_update)
        .fetch_optional(&mut *tx).await?.ok_or(AppError::NotFound(format!("Rule {id} not found")))?;
    // S7: the rule as it will now STAND must pass the outbound guard — an edit can otherwise
    // repoint a stored Webhook action at a loopback/metadata address. The transaction is dropped
    // (rolled back) on the error, so the stored rule is unchanged.
    crate::security::ssrf::check_action_config_url(&rule.action_type, &rule.action_config)?;
    let cancelled = if rule.is_active {
        0
    } else {
        cancel_pending_for_rule(&mut *tx, t, id).await?
    };
    tx.commit().await?;
    Ok(Json(rule_with_cancelled(&rule, cancelled)?))
}

pub async fn delete_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // Cancel before the DELETE: `delayed_actions.source_rule_id` is `ON DELETE SET NULL`, so a row
    // left waiting when its rule is removed would come back as a LEGACY row and fire its stored
    // action with no rule behind it (kanban t_b54589a3). Removing a rule must stop its waits too.
    let mut tx = s.db.begin().await?;
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM automation_rules WHERE id=$1 AND tenant_id=$2")
            .bind(id)
            .bind(t)
            .fetch_optional(&mut *tx)
            .await?;
    if found.is_none() {
        return Err(AppError::NotFound(format!("Rule {id} not found")));
    }
    let cancelled = cancel_pending_for_rule(&mut *tx, t, id).await?;
    sqlx::query("DELETE FROM automation_rules WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(t)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(
        json!({"message":"Deleted","cancelled_pending":cancelled}),
    ))
}

// ── automation presets (kanban t_1f2acf89) ───────────────────────────────────────────────────────

fn preset_json(p: &super::presets::PresetRow, own_id: Option<Uuid>) -> serde_json::Value {
    let at = own_id
        .map(|id| format!("own:{}", id))
        .unwrap_or_else(|| p.preset_key.clone());
    json!({
        "type": at,
        "preset_key": p.preset_key,
        "name": p.name,
        "group": p.grp,
        "starts_when": p.starts_when,
        "send_schedule_text": p.send_schedule_text,
        "steps": p.steps,
        "stop_rules": p.stop_rules,
        "counts_toward_cap": p.counts_toward_cap,
        "sending_hours": p.sending_hours,
        "starter_messages": p.starter_messages,
        "legal_required": p.legal_required,
        "is_custom": p.is_custom,
        "sort_order": p.sort_order,
        "is_own": own_id.is_some(),
    })
}

/// GET /api/automation/presets — the 12 master presets plus this account's own saved presets.
/// The group is returned so the screen can show the right summary; it is NOT user-editable.
pub async fn list_presets(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let master = super::presets::load_master_presets(&s.db).await?;
    let presets: Vec<serde_json::Value> = master.iter().map(|p| preset_json(p, None)).collect();
    let own_rows: Vec<(Uuid, String, String, serde_json::Value)> = sqlx::query_as(
        "SELECT id, name, based_on, settings FROM tenant_automation_presets
          WHERE tenant_id = $1 ORDER BY name",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let mut own = Vec::new();
    for (id, name, based_on, settings) in own_rows {
        let mut p = super::presets::PresetRow {
            preset_key: format!("own:{}", id),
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
                .unwrap_or_else(super::presets::default_hours),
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
        };
        p.preset_key = based_on;
        own.push(preset_json(&p, Some(id)));
    }
    let can_edit_master = crate::auth::platform_admin::is_platform_admin(&s.db, &c.sub)
        .await
        .unwrap_or(false);
    Ok(Json(json!({
        "presets": presets,
        "own": own,
        "can_edit_master": can_edit_master,
        "sending_hours": super::presets::default_hours(),
        "group_meaning": {
            "sales": "A reply, a booking or a purchase ends every running Sales follow-up for the contact.",
            "service": "Does not count toward the message cap; stops only on its own event.",
            "ongoing": "Keeps running after a reply; stops on its own stop event (a newsletter stops on unsubscribe)."
        }
    })))
}

#[derive(serde::Deserialize)]
pub struct SavePresetRequest {
    pub name: String,
    pub based_on: String,
    pub settings: Option<serde_json::Value>,
}

/// POST /api/automation/presets — "Save as my preset". Visible only to this account.
pub async fn save_own_preset(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<SavePresetRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let name = crate::security::free_text::single_line(&r.name, "Preset name", 120)?;
    if name.is_empty() {
        return Err(AppError::Validation("Preset name required".into()));
    }
    let base = super::presets::resolve_preset(&s.db, t, r.based_on.trim())
        .await?
        .ok_or_else(|| AppError::Validation("Unknown automation type".into()))?;
    let settings =
        crate::security::free_text::strip_nul_json(&r.settings.clone().unwrap_or_else(|| {
            json!({
                "group": base.grp,
                "starts_when": base.starts_when,
                "send_schedule_text": base.send_schedule_text,
                "steps": base.steps,
                "stop_rules": base.stop_rules,
                "counts_toward_cap": base.counts_toward_cap,
                "sending_hours": base.sending_hours,
                "starter_messages": base.starter_messages,
                "legal_required": base.legal_required,
            })
        }));
    let created_by = Uuid::parse_str(&c.sub).ok();
    let row: (Uuid, String, String, serde_json::Value) = sqlx::query_as(
        "INSERT INTO tenant_automation_presets (tenant_id, name, based_on, settings, created_by)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tenant_id, name)
         DO UPDATE SET based_on = EXCLUDED.based_on, settings = EXCLUDED.settings, updated_at = now()
         RETURNING id, name, based_on, settings",
    )
    .bind(t)
    .bind(&name)
    .bind(r.based_on.trim())
    .bind(&settings)
    .bind(created_by)
    .fetch_one(&s.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": row.0,
            "type": format!("own:{}", row.0),
            "name": row.1,
            "based_on": row.2,
            "settings": row.3,
        })),
    ))
}

/// DELETE /api/automation/presets/:id — an account's own saved preset only.
pub async fn delete_own_preset(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let r = sqlx::query("DELETE FROM tenant_automation_presets WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(t)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound("Preset not found".into()));
    }
    Ok(Json(json!({"message": "Preset deleted"})))
}

#[derive(serde::Deserialize)]
pub struct UpdateMasterPresetRequest {
    pub name: Option<String>,
    pub send_schedule_text: Option<String>,
    pub steps: Option<serde_json::Value>,
    pub stop_rules: Option<serde_json::Value>,
    pub counts_toward_cap: Option<bool>,
    pub sending_hours: Option<serde_json::Value>,
    pub starts_when: Option<serde_json::Value>,
    pub starter_messages: Option<serde_json::Value>,
    pub legal_required: Option<bool>,
}

/// PATCH /api/automation/presets/master/:key — SwiftSoftware admin only. Changes apply ONLY to new
/// automations: every existing rule keeps its own snapshot.
pub async fn update_master_preset(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(key): Path<String>,
    Json(r): Json<UpdateMasterPresetRequest>,
) -> ApiResult<impl IntoResponse> {
    let admin = crate::auth::platform_admin::is_platform_admin(&s.db, &c.sub).await?;
    if !admin {
        return Err(AppError::ForbiddenReason(
            "only the SwiftSoftware admin can edit master presets".into(),
        ));
    }
    super::presets::ensure_master_presets(&s.db).await?;
    let name = crate::security::free_text::optional_line(r.name.as_deref(), "Preset name", 120)?;
    let row = sqlx::query_as::<_, super::presets::PresetRow>(
        "UPDATE automation_presets SET
            name = COALESCE($2, name),
            send_schedule_text = COALESCE($3, send_schedule_text),
            steps = COALESCE($4, steps),
            stop_rules = COALESCE($5, stop_rules),
            counts_toward_cap = COALESCE($6, counts_toward_cap),
            sending_hours = COALESCE($7, sending_hours),
            starts_when = COALESCE($8, starts_when),
            starter_messages = COALESCE($9, starter_messages),
            legal_required = COALESCE($10, legal_required),
            updated_at = now(),
            updated_by = NULLIF($11, '')::uuid
         WHERE preset_key = $1
         RETURNING preset_key, name, grp, starts_when, send_schedule_text, steps, stop_rules,
                   counts_toward_cap, sending_hours, starter_messages, legal_required, is_custom, sort_order",
    )
    .bind(&key)
    .bind(&name)
    .bind(&r.send_schedule_text)
    .bind(&r.steps)
    .bind(&r.stop_rules)
    .bind(r.counts_toward_cap)
    .bind(&r.sending_hours)
    .bind(&r.starts_when)
    .bind(&r.starter_messages)
    .bind(r.legal_required)
    .bind(&c.sub)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Preset not found".into()))?;
    Ok(Json(json!({
        "preset": preset_json(&row, None),
        "note": "Changes apply to NEW automations only. Existing automations keep their own copy."
    })))
}
