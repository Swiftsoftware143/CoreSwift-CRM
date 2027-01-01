//! The Milestones screen: what is installed, what is on, what still needs filling in.

use axum::{
    extract::{Extension, Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::service::{self, Playbook, Step};
use crate::auth::models::Claims;
use crate::automation::models::{rule_columns, AutomationRule};
use crate::automation::presets;
use crate::errors::{ApiResult, AppError};
use crate::security::free_text::{single_line, strip_nul};
use crate::AppState;

/// The words only the account can supply. Everything else in a message is looked up.
pub const ACCOUNT_FIELDS: [&str; 10] = [
    "Setup step 1",
    "Setup step 2",
    "Setup step 3",
    "Next setup step",
    "Quick tip",
    "What's new",
    "Renewal terms",
    "What happens next",
    "Next goal tip",
    "Comeback offer",
];

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}
/// Changing what goes to customers is an administrator's act. An issued key with write access is one too.
fn may_change(c: &Claims) -> Result<Uuid, AppError> {
    if !crate::auth::middleware::is_account_admin(&c.role) && !c.role.starts_with("read_write") {
        return Err(AppError::ForbiddenReason(
            "Only an account administrator can change milestones.".into(),
        ));
    }
    tenant_of(c)
}
fn known(code: &str) -> Result<&'static Playbook, AppError> {
    service::playbook(code).ok_or_else(|| AppError::NotFound(format!("milestone playbook {code}")))
}

pub async fn installed(
    db: &PgPool,
    tenant: Uuid,
    code: &str,
) -> Result<Option<AutomationRule>, sqlx::Error> {
    sqlx::query_as(concat!(
        "SELECT ", rule_columns!(),
        " FROM automation_rules WHERE tenant_id = $1 AND trigger_type = 'Milestone' AND trigger_config->>'milestone' = $2 ORDER BY created_at LIMIT 1"
    ))
    .bind(tenant)
    .bind(code)
    .fetch_optional(db)
    .await
}
async fn need(db: &PgPool, tenant: Uuid, code: &str) -> Result<AutomationRule, AppError> {
    known(code)?;
    installed(db, tenant, code)
        .await?
        .ok_or_else(|| AppError::NotFound("this playbook is not installed yet".into()))
}

/// Add one playbook as a draft. Doing it twice changes nothing and never touches edited wording.
pub async fn install_one(
    db: &PgPool,
    tenant: Uuid,
    pb: &Playbook,
) -> Result<(AutomationRule, bool), AppError> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended('milestone-install:' || $1::text || $2, 0))",
    )
    .bind(tenant)
    .bind(&pb.code)
    .execute(&mut *tx)
    .await?;
    if let Some(r) = installed(db, tenant, &pb.code).await? {
        return Ok((r, false));
    }
    let preset = presets::resolve_preset(db, tenant, &pb.preset)
        .await?
        .ok_or_else(|| AppError::Internal(format!("automation type {} is missing", pb.preset)))?;
    let (stops, steps, hours) = (json!(pb.stops), json!(pb.steps), presets::default_hours());
    let snapshot = presets::snapshot(
        &preset,
        &pb.preset,
        &pb.group,
        pb.counts_toward_cap,
        &hours,
        &stops,
        &steps,
        false,
    );
    let rule: AutomationRule = sqlx::query_as(concat!(
        "INSERT INTO automation_rules (id, tenant_id, name, description, trigger_type, trigger_config, action_type, action_config, is_active,
             automation_type, automation_group, counts_toward_cap, sending_hours, preset_snapshot, stop_rules)
         VALUES (gen_random_uuid(), $1, $2, $3, 'Milestone', $4, 'MilestoneStep', '{}'::jsonb, false, $5, $6, $7, $8, $9, $10) RETURNING ",
        rule_columns!()
    ))
    .bind(tenant).bind(&pb.name).bind(&pb.about).bind(service::trigger_config(pb)).bind(&pb.preset).bind(&pb.group)
    .bind(pb.counts_toward_cap).bind(hours).bind(snapshot).bind(stops)
    .fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok((rule, true))
}

/// Two automations doing one job send a customer the same thing twice. Names the one already on.
pub async fn conflict_for(
    db: &PgPool,
    tenant: Uuid,
    pb: &Playbook,
) -> Result<Option<String>, sqlx::Error> {
    if pb.exclusive.is_empty() {
        return Ok(None);
    }
    sqlx::query_scalar(
        "SELECT name FROM (
            SELECT name::text FROM automation_rules WHERE tenant_id = $1 AND is_active IS NOT FALSE AND trigger_type <> 'Milestone' AND automation_type = ANY($2)
            UNION ALL
            SELECT p.name::text FROM library_installs i JOIN library_playbooks p ON p.code = i.playbook_code
             WHERE i.tenant_id = $1 AND i.activated_at IS NOT NULL
               AND EXISTS (SELECT 1 FROM automation_presets a WHERE a.preset_key = ANY($2) AND position(lower(a.name) IN lower(p.presets)) > 0)) x LIMIT 1",
    )
    .bind(tenant).bind(&pb.exclusive).fetch_optional(db).await
}

/// The same rule from the other side: an ordinary automation of `kind` is being turned on.
pub async fn conflict_for_type(db: &PgPool, tenant: Uuid, kind: &str) -> Result<(), AppError> {
    let codes: Vec<&str> = service::playbooks()
        .iter()
        .filter(|p| p.exclusive.iter().any(|e| e == kind))
        .map(|p| p.code.as_str())
        .collect();
    if codes.is_empty() {
        return Ok(());
    }
    let name: Option<String> = sqlx::query_scalar(
        "SELECT name::text FROM automation_rules WHERE tenant_id = $1 AND trigger_type = 'Milestone' AND is_active IS NOT FALSE AND trigger_config->>'milestone' = ANY($2) LIMIT 1",
    )
    .bind(tenant).bind(&codes).fetch_optional(db).await?;
    match name {
        Some(n) => Err(both(&n)),
        None => Ok(()),
    }
}
/// And for a library playbook, whose types are written as names.
pub async fn conflict_for_library(db: &PgPool, tenant: Uuid, code: &str) -> Result<(), AppError> {
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT a.preset_key FROM automation_presets a JOIN library_playbooks p ON p.code = $1 AND position(lower(a.name) IN lower(p.presets)) > 0",
    )
    .bind(code).fetch_all(db).await?;
    for k in kinds {
        conflict_for_type(db, tenant, &k).await?;
    }
    Ok(())
}
fn both(name: &str) -> AppError {
    AppError::Conflict(format!("\"{name}\" is already on and does the same job, so customers would hear from you twice. Turn it off first."))
}

/// Account wording a playbook uses that is still blank.
fn missing(
    steps: &[Step],
    fields: &Value,
    answers: &crate::playbook_library::service::Answers,
    has_review_link: bool,
) -> Vec<String> {
    let text: String = steps
        .iter()
        .filter(|s| s.to_contact())
        .map(|s| format!("{}\n{}\n", s.subject, s.body))
        .collect();
    let mut out: Vec<String> = ACCOUNT_FIELDS
        .iter()
        .filter(|f| {
            **f != "Comeback offer"
                && text.contains(&format!("[{f}]"))
                && fields[**f].as_str().unwrap_or("").trim().is_empty()
        })
        .map(|f| f.to_string())
        .collect();
    if text.contains("{service}") && answers.service.is_empty() {
        out.push("What you sell (service)".into());
    }
    if text.contains("{link}") && answers.link.is_empty() {
        out.push("Your booking or website link".into());
    }
    if text.contains("[Review link]") && !has_review_link {
        out.push("Your review link (Business profile)".into());
    }
    out
}

pub async fn overview(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant_of(&c)?;
    let set = service::settings(&s.db, t).await?;
    let answers = crate::playbook_library::service::load_answers(&s.db, t).await?;
    let review: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM tenant_business_profile WHERE tenant_id = $1 AND NULLIF(btrim(review_link), '') IS NOT NULL)")
        .bind(t).fetch_one(&s.db).await?;
    let rules: Vec<AutomationRule> = sqlx::query_as(concat!("SELECT ", rule_columns!(), " FROM automation_rules WHERE tenant_id = $1 AND trigger_type = 'Milestone' ORDER BY created_at"))
        .bind(t).fetch_all(&s.db).await?;
    let runs: Vec<(Uuid, i64, i64)> = sqlx::query_as(
        "SELECT rule_id, count(*) FILTER (WHERE status = 'running'), count(*) FILTER (WHERE started_at > now() - interval '30 days') FROM milestone_runs WHERE tenant_id = $1 GROUP BY rule_id")
        .bind(t).fetch_all(&s.db).await?;
    let list: Vec<Value> = service::playbooks().iter().map(|p| {
        let rule = rules.iter().find(|r| r.trigger_config["milestone"] == json!(p.code));
        let steps = rule.map(service::steps_of).unwrap_or_else(|| p.steps.clone());
        let n = rule.and_then(|r| runs.iter().find(|x| x.0 == r.id));
        json!({
            "code": p.code, "name": rule.map_or(p.name.as_str(), |r| r.name.as_str()), "category": p.category, "about": p.about, "automation_type": p.preset,
            "starts": p.starts_text, "stops": p.stops_text, "report": p.report, "check": p.check, "counts_toward_cap": p.counts_toward_cap,
            "installed": rule.is_some(), "rule_id": rule.map(|r| r.id), "on": rule.is_some_and(|r| r.is_active),
            "settings": rule.map(|r| r.trigger_config.clone()).unwrap_or_else(|| service::trigger_config(p)),
            "missing": missing(&steps, &set.fields, &answers, review), "steps": steps,
            "running": n.map_or(0, |x| x.1), "started_30_days": n.map_or(0, |x| x.2),
        })
    }).collect();
    let recent: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', r.id, 'playbook', a.name, 'status', r.status, 'reason', r.stop_reason, 'started_at', r.started_at,
                'who', NULLIF(btrim(COALESCE(c.first_name, '') || ' ' || COALESCE(c.last_name, '')), ''), 'log', COALESCE(r.context->'log', '[]'::jsonb))
           FROM milestone_runs r JOIN automation_rules a ON a.id = r.rule_id LEFT JOIN contacts c ON c.id = r.contact_id
          WHERE r.tenant_id = $1 ORDER BY r.started_at DESC LIMIT 25")
        .bind(t).fetch_all(&s.db).await?;
    let gifts = match crate::incentiveswift::client::connection(&s.db, t).await {
        Ok(Some(_)) => crate::incentiveswift::client::live_or_saved(&s.db, t)
            .await
            .map(|l| {
                l.campaigns
                    .iter()
                    .filter(|c| c.url.is_some())
                    .map(|c| json!({ "id": c.id, "name": c.name }))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
        _ => vec![],
    };
    Ok(Json(
        json!({ "playbooks": list, "settings": set, "account_fields": ACCOUNT_FIELDS, "recent": recent, "gifts": gifts }),
    ))
}

#[derive(Deserialize)]
pub struct SettingsBody {
    pub sending_enabled: Option<bool>,
    pub auto_close_enabled: Option<bool>,
    pub daily_enroll_limit: Option<i32>,
    pub fields: Option<Map<String, Value>>,
    pub topics: Option<Vec<String>>,
}

pub async fn save_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<SettingsBody>,
) -> ApiResult<impl IntoResponse> {
    let t = may_change(&c)?;
    if b.daily_enroll_limit
        .is_some_and(|n| !(1..=1000).contains(&n))
    {
        return Err(AppError::Validation(
            "The daily limit is a number from 1 to 1000.".into(),
        ));
    }
    let fields = match b.fields {
        None => None,
        Some(f) => {
            let mut out = Map::new();
            for (k, v) in f {
                if !ACCOUNT_FIELDS.contains(&k.as_str()) {
                    return Err(AppError::Validation(format!(
                        "[{k}] is not a field you fill in here."
                    )));
                }
                let v = strip_nul(v.as_str().unwrap_or("").trim());
                if v.chars().count() > 1000 {
                    return Err(AppError::Validation(format!(
                        "[{k}] is longer than 1000 characters."
                    )));
                }
                out.insert(k, json!(v));
            }
            Some(Value::Object(out))
        }
    };
    let topics = match b.topics {
        None => None,
        Some(list) => {
            let mut out: Vec<String> = vec![];
            for x in list.iter().filter(|x| !x.trim().is_empty()) {
                let x = single_line(x, "Topic", 60)?;
                if !out.iter().any(|o| o.eq_ignore_ascii_case(&x)) {
                    out.push(x);
                }
            }
            if out.len() > 12 {
                return Err(AppError::Validation("Choose at most 12 topics.".into()));
            }
            Some(out)
        }
    };
    sqlx::query("INSERT INTO milestone_settings (tenant_id) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(t)
        .execute(&s.db)
        .await?;
    sqlx::query(
        "UPDATE milestone_settings SET sending_enabled = COALESCE($2, sending_enabled), auto_close_enabled = COALESCE($3, auto_close_enabled),
                daily_enroll_limit = COALESCE($4, daily_enroll_limit), fields = fields || COALESCE($5, '{}'::jsonb), topics = COALESCE($6, topics),
                updated_at = now(), updated_by = $7 WHERE tenant_id = $1")
        .bind(t).bind(b.sending_enabled).bind(b.auto_close_enabled).bind(b.daily_enroll_limit).bind(fields).bind(topics).bind(Uuid::parse_str(&c.sub).ok())
        .execute(&s.db).await?;
    Ok(Json(service::settings(&s.db, t).await?))
}

/// `:code` or `all`.
pub async fn install(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let t = may_change(&c)?;
    let which: Vec<&Playbook> = if code == "all" {
        service::playbooks().iter().collect()
    } else {
        vec![known(&code)?]
    };
    let (mut added, mut already) = (vec![], vec![]);
    for p in which {
        let (_, new) = install_one(&s.db, t, p).await?;
        if new {
            added.push(&p.code)
        } else {
            already.push(&p.code)
        }
    }
    Ok((
        StatusCode::OK,
        Json(json!({ "added": added, "already_there": already })),
    ))
}

#[derive(Deserialize, Default)]
pub struct TurnOn {
    /// "I have read the note" for a playbook that has one.
    #[serde(default)]
    pub confirm: bool,
}
pub async fn turn_on(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
    body: Option<Json<TurnOn>>,
) -> ApiResult<impl IntoResponse> {
    let t = may_change(&c)?;
    let pb = known(&code)?;
    let rule = need(&s.db, t, &code).await?;
    if let Some(n) = conflict_for(&s.db, t, pb).await? {
        return Err(both(&n));
    }
    if let (Some(note), false) = (&pb.check, body.is_some_and(|b| b.confirm)) {
        return Err(AppError::Validation(format!(
            "Read this first, then send confirm: true. {note}"
        )));
    }
    sqlx::query("UPDATE automation_rules SET is_active = true, updated_at = now() WHERE id = $1 AND tenant_id = $2").bind(rule.id).bind(t).execute(&s.db).await?;
    let sending = service::settings(&s.db, t).await?.sending_enabled;
    Ok(Json(json!({ "on": true, "sending_enabled": sending,
        "note": if sending { "On. It reacts to what happens from now on." } else { "On. Team tasks work now. Messages to customers wait until you turn on sending." } })))
}

pub async fn turn_off(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let t = may_change(&c)?;
    let rule = need(&s.db, t, &code).await?;
    let mut tx = s.db.begin().await?;
    sqlx::query("UPDATE automation_rules SET is_active = false, updated_at = now() WHERE id = $1 AND tenant_id = $2").bind(rule.id).bind(t).execute(&mut *tx).await?;
    let n = crate::automation::handlers::cancel_pending_for_rule(&mut *tx, t, rule.id).await?;
    sqlx::query("UPDATE milestone_runs SET status = 'stopped', stop_reason = 'turned off', ended_at = now() WHERE rule_id = $1 AND status = 'running'").bind(rule.id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({ "on": false, "cancelled": n })))
}

#[derive(Deserialize)]
pub struct EditBody {
    pub name: Option<String>,
    pub steps: Option<Value>,
    pub settings: Option<Map<String, Value>>,
    /// An IncentiveSwift campaign id, or "" for no gift.
    pub gift_campaign_id: Option<String>,
}

/// Change the wording, the timing or the numbers. Waiting messages use the new wording.
pub async fn edit(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
    Json(b): Json<EditBody>,
) -> ApiResult<impl IntoResponse> {
    let t = may_change(&c)?;
    let pb = known(&code)?;
    let rule = need(&s.db, t, &code).await?;
    let name = match &b.name {
        Some(n) => Some(single_line(n, "Name", 200)?),
        None => None,
    };
    let mut cfg = rule.trigger_config.as_object().cloned().unwrap_or_default();
    for (k, v) in b.settings.unwrap_or_default() {
        let ok = match k.as_str() {
            "lead_days"
            | "quiet_days"
            | "default_stage_limit_days"
            | "min_orders_for_average"
            | "drop_percent"
            | "compare_days"
            | "threshold"
            | "close_after_days" => v
                .as_i64()
                .is_some_and(|n| (1..=3650).contains(&n) && (k != "drop_percent" || n <= 100)),
            "stage_limits" => v.as_object().is_some_and(|o| {
                o.values()
                    .all(|n| n.as_i64().is_some_and(|n| (0..=3650).contains(&n)))
            }),
            "goals" => v.as_array().is_some_and(|a| {
                a.len() <= 20
                    && a.iter().all(|g| {
                        !service::text_of(g.as_object().unwrap_or(&Map::new()), "metric").is_empty()
                            && g["value"].as_f64().is_some_and(|n| n > 0.0)
                    })
            }),
            "territories" => v.is_object(),
            "team" => v.as_array().is_some_and(|a| {
                a.iter()
                    .all(|u| u.as_str().is_some_and(|u| Uuid::parse_str(u).is_ok()))
            }),
            _ => {
                return Err(AppError::Validation(format!(
                    "{k} is not a setting of this playbook."
                )))
            }
        };
        if !ok {
            return Err(AppError::Validation(format!(
                "The value for {} isn't valid.",
                k.replace('_', " ")
            )));
        }
        // States are matched in lower case.
        let v = if k == "territories" {
            serde_json::from_str(&v.to_string().to_lowercase()).unwrap_or(v)
        } else {
            v
        };
        cfg.insert(k, crate::security::free_text::strip_nul_json(&v));
    }
    if let Some(id) = b.gift_campaign_id.as_deref().map(str::trim) {
        if id.is_empty() {
            cfg.remove("gift");
        } else {
            if !pb.steps.iter().any(|s| s.body.contains("[Thank-you gift]")) {
                return Err(AppError::Validation(
                    "This playbook has no thank-you gift in it.".into(),
                ));
            }
            let listed = crate::incentiveswift::client::live_or_saved(&s.db, t).await?;
            let g = listed
                .campaigns
                .iter()
                .find(|c| c.id.to_string() == id && c.url.is_some())
                .ok_or_else(|| {
                    AppError::Validation(
                        "That gift is not on this account's IncentiveSwift list.".into(),
                    )
                })?;
            cfg.insert(
                "gift".into(),
                json!({ "id": g.id, "name": g.name, "url": g.url }),
            );
        }
    }
    let mut snap = rule.preset_snapshot.clone().unwrap_or_else(|| json!({}));
    if let Some(e) = &b.steps {
        // Start from what the account has now, so an edit of one step keeps the edits to the others.
        let mut now = pb.clone();
        now.steps = service::steps_of(&rule);
        let steps = service::merge_steps(&now, &crate::security::free_text::strip_nul_json(e));
        for x in &steps {
            if x.body.chars().count() > 10_000 {
                return Err(AppError::Validation(
                    "A message is longer than 10,000 characters.".into(),
                ));
            }
            if x.channel == "text" && !x.body.contains("STOP") {
                return Err(AppError::Validation(
                    "A text message must tell people they can reply STOP.".into(),
                ));
            }
            // The law and the review sites agree: never pay for a review.
            if x.body.contains("[Review link]") {
                if x.body.contains("[Thank-you gift]")
                    || x.body.contains("[Referral reward details]")
                {
                    return Err(AppError::Validation(
                        "A review request can't carry a gift or reward.".into(),
                    ));
                }
                let low = format!("{} {}", x.subject, x.body).to_lowercase();
                if [
                    "gift", "discount", "coupon", "voucher", "% off", "credit", "cash",
                ]
                .iter()
                .any(|w| low.contains(w))
                {
                    return Err(AppError::Validation("A review request can't offer anything in return, such as a gift or a discount.".into()));
                }
                if let Some(why) =
                    crate::referrals::service::review_reward_refusal(&x.subject, &x.body)
                {
                    return Err(AppError::Validation(why.to_string()));
                }
            }
        }
        snap["steps"] = json!(steps);
    }
    sqlx::query("UPDATE automation_rules SET name = COALESCE($3, name), trigger_config = $4, preset_snapshot = $5, updated_at = now() WHERE id = $1 AND tenant_id = $2")
        .bind(rule.id).bind(t).bind(name).bind(Value::Object(cfg)).bind(snap).execute(&s.db).await?;
    Ok(Json(json!({ "saved": true })))
}

#[derive(Deserialize)]
pub struct Signal {
    pub contact_id: Option<Uuid>,
    pub email: Option<String>,
    pub kind: String,
    #[serde(default)]
    pub name: String,
    pub value: Option<f64>,
    #[serde(default)]
    pub data: Option<Map<String, Value>>,
    pub occurred_at: Option<DateTime<Utc>>,
    /// Your own id for this event, so sending it twice records it once.
    pub external_ref: Option<String>,
}
#[derive(Deserialize)]
pub struct Signals {
    pub signals: Vec<Signal>,
}

/// What CoreSwift cannot see for itself, posted by the app that can. Records facts only: it never
/// creates a contact and never sends anything.
pub async fn add_signals(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<Signals>,
) -> ApiResult<impl IntoResponse> {
    let t = may_change(&c)?;
    if b.signals.len() > 500 {
        return Err(AppError::Validation(
            "Send at most 500 signals at a time.".into(),
        ));
    }
    let (mut added, mut repeated, mut refused) = (0, 0, vec![]);
    let mut tx = s.db.begin().await?;
    for (i, x) in b.signals.iter().enumerate() {
        let at = x.occurred_at.unwrap_or_else(Utc::now);
        let date_ok = x
            .data
            .as_ref()
            .and_then(|d| d.get("end_date"))
            .and_then(Value::as_str)
            .is_some_and(|d| d.len() == 10 && d.parse::<chrono::NaiveDate>().is_ok());
        let why = if ![
            "order",
            "usage",
            "login",
            "contract",
            "setup_finished",
            "refund",
            "cancelled",
        ]
        .contains(&x.kind.as_str())
        {
            Some("kind must be order, usage, login, contract, setup_finished, refund or cancelled")
        } else if x.kind == "order" && x.name.trim().is_empty() {
            Some("an order needs the product name")
        } else if x.kind == "usage" && !x.value.is_some_and(f64::is_finite) {
            Some("usage needs a number in value")
        } else if x.kind == "contract" && !date_ok {
            Some("a contract needs data.end_date as YYYY-MM-DD")
        } else if at > Utc::now() + Duration::minutes(10) {
            Some("occurred_at is in the future")
        } else {
            None
        };
        if let Some(why) = why {
            refused.push(json!({ "index": i, "reason": why }));
            continue;
        }
        let contact: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM contacts WHERE tenant_id = $1 AND COALESCE(is_active, true) AND (id = $2 OR ($2 IS NULL AND lower(btrim(email)) = lower(btrim($3)))) ORDER BY created_at LIMIT 1")
            .bind(t).bind(x.contact_id).bind(&x.email).fetch_optional(&mut *tx).await?;
        let Some(contact) = contact else {
            refused.push(json!({ "index": i, "reason": "no contact here has that id or email" }));
            continue;
        };
        let n = sqlx::query(
            "INSERT INTO contact_signals (tenant_id, contact_id, kind, name, value, data, occurred_at, external_ref) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (tenant_id, kind, external_ref) WHERE external_ref IS NOT NULL DO NOTHING")
            .bind(t).bind(contact).bind(&x.kind).bind(strip_nul(x.name.trim())).bind(x.value)
            .bind(crate::security::free_text::strip_nul_json(&Value::Object(x.data.clone().unwrap_or_default())))
            .bind(at).bind(x.external_ref.as_deref().map(str::trim).filter(|r| !r.is_empty()).map(strip_nul)).execute(&mut *tx).await?.rows_affected();
        if n == 1 {
            added += 1
        } else {
            repeated += 1
        }
    }
    tx.commit().await?;
    Ok(Json(
        json!({ "added": added, "already_had": repeated, "refused": refused }),
    ))
}

/// Quotes whose deal will close by itself in the next 3 days, so a person can press "Keep open".
pub async fn closing_soon(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant_of(&c)?;
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('run_id', r.id, 'deal_id', o.id, 'deal', o.name, 'closes_at', d.execute_at)
           FROM delayed_actions d JOIN milestone_runs r ON r.id::text = d.action_config->>'run_id' AND r.tenant_id = $1 AND r.status = 'running'
           JOIN opportunities o ON o.id = r.opportunity_id AND NOT o.is_won AND NOT o.is_lost
           JOIN automation_rules a ON a.id = r.rule_id
           CROSS JOIN LATERAL jsonb_array_elements(a.preset_snapshot->'steps') s
          WHERE d.tenant_id = $1 AND d.action_type = 'MilestoneStep' AND NOT d.executed AND NOT d.cancelled AND d.execute_at < now() + interval '3 days'
            AND s->>'id' = d.action_config->>'step_id' AND s->>'channel' = 'close_deal' ORDER BY d.execute_at LIMIT 100")
        .bind(t).fetch_all(&s.db).await?;
    Ok(Json(
        json!({ "auto_close_enabled": service::settings(&s.db, t).await?.auto_close_enabled, "deals": rows }),
    ))
}

/// "Keep open" on a deal, or "stop this one" on any run.
pub async fn stop_run(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant_of(&c)?;
    if c.role.starts_with("read_only") {
        return Err(AppError::Forbidden);
    }
    service::load_run(&s.db, t, id)
        .await?
        .ok_or_else(|| AppError::NotFound("that run".into()))?;
    service::stop(&s.db, t, id, "stopped by a teammate").await?;
    Ok(Json(json!({ "stopped": true })))
}
