//! THE PLAYBOOK LIBRARY SERVICE (kanban t_0a9c4d69, Card 18 — the v5 library).
//!
//! ONE writer: [`install_playbook`] through [`install_conn`]. Everything else reads.
//!
//! What an install writes (all as DRAFTS, nothing sends):
//!   * the playbook's PIPELINE and its stages (when the pipeline is a stage list);
//!   * ONE draft campaign (`email_campaigns` + `email_campaign_steps`) for the Email and Text
//!     messages, rendered with the account's saved answers;
//!   * one open TASK per Task message (`tasks.source = 'template'`, keyed `library:<code>:<n>`);
//!   * one saved message template per Draft message (`message_templates`);
//!   * ONE `library_installs` row — the unique (tenant, playbook) index is what makes a second
//!     install add nothing.
//!
//! Turn-on is the only door that can make anything send, and it refuses in words when a gate is not
//! met: plan tier, missing answers, an unconfirmed Check-first note, a content-filter refusal, a
//! referral reward in a restricted industry, or a government-contracting playbook.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::errors::AppError;
use crate::templates::gate;

use super::catalog::{self, REVIEW_GATE};
use super::filter::{self, MsgText};

// ── the four answers + the account's industry ────────────────────────────────────────────────

/// The answers an account saves once and every installed message reuses.
pub const ANSWER_FIELDS: &[(&str, &str)] = &[
    ("business", "Business name"),
    ("service", "Main service"),
    ("link", "Booking link"),
    ("sender", "Who messages come from"),
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, sqlx::FromRow)]
pub struct Answers {
    #[serde(default)]
    pub business: String,
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub link: String,
    #[serde(default)]
    pub sender: String,
    #[serde(default)]
    pub industry: String,
}

fn trim_answers(mut a: Answers) -> Answers {
    a.business = a.business.trim().to_string();
    a.service = a.service.trim().to_string();
    a.link = a.link.trim().to_string();
    a.sender = a.sender.trim().to_string();
    a.industry = a.industry.trim().to_string();
    a
}

/// The answers not yet saved, as the labels a person reads ("Booking link").
pub fn missing_answer_labels(a: &Answers) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (key, label) in ANSWER_FIELDS {
        let v = match *key {
            "business" => &a.business,
            "service" => &a.service,
            "link" => &a.link,
            "sender" => &a.sender,
            _ => "",
        };
        if v.trim().is_empty() {
            out.push(*label);
        }
    }
    out
}

pub async fn load_answers(db: &PgPool, tenant: Uuid) -> Result<Answers, AppError> {
    let row: Option<Answers> = sqlx::query_as(
        "SELECT business, service, link, sender, industry FROM library_answers WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_optional(db)
    .await?;
    Ok(row.map(trim_answers).unwrap_or_default())
}

pub async fn save_answers(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    input: Answers,
) -> Result<Answers, AppError> {
    let a = trim_answers(input);
    let known: Vec<&str> = catalog::CATEGORIES
        .iter()
        .flat_map(|c| c.industries.iter().copied())
        .collect();
    if !a.industry.is_empty() && !known.contains(&a.industry.as_str()) {
        return Err(AppError::Validation(format!(
            "\"{}\" is not one of the industries the library covers — pick one from the list, or leave it blank.",
            a.industry
        )));
    }
    sqlx::query(
        "INSERT INTO library_answers (tenant_id, business, service, link, sender, industry, updated_by, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, now()) \
         ON CONFLICT (tenant_id) DO UPDATE SET business = EXCLUDED.business, service = EXCLUDED.service, \
             link = EXCLUDED.link, sender = EXCLUDED.sender, industry = EXCLUDED.industry, \
             updated_by = EXCLUDED.updated_by, updated_at = now()",
    )
    .bind(tenant)
    .bind(&a.business)
    .bind(&a.service)
    .bind(&a.link)
    .bind(&a.sender)
    .bind(&a.industry)
    .bind(actor)
    .execute(db)
    .await?;
    Ok(a)
}

// ── the shared catalogue rows ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LibMsg {
    pub kind: String,
    pub when: String,
    #[serde(default)]
    pub subject: String,
    pub body: String,
    #[serde(default)]
    pub delay_days: i32,
    // ── coreswift-playbooks v1 message fields (empty/None on every v5 message) ──────────────
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_minutes: Option<i64>,
}

impl LibMsg {
    pub fn text(&self) -> MsgText<'_> {
        MsgText {
            kind: &self.kind,
            subject: &self.subject,
            body: &self.body,
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PlaybookRow {
    pub code: String,
    pub name: String,
    pub industry: String,
    pub category: String,
    pub goal: String,
    pub about: String,
    pub pipeline: String,
    pub presets: String,
    pub stops: String,
    pub report: String,
    pub check_note: Option<String>,
    pub messages: Value,
    pub version: i32,
    pub min_plan_rank: i32,
    #[sqlx(default)]
    pub format: String,
    #[sqlx(default)]
    pub settings: Value,
    #[sqlx(default)]
    pub starts: String,
}

impl PlaybookRow {
    pub fn msgs(&self) -> Vec<LibMsg> {
        serde_json::from_value(self.messages.clone()).unwrap_or_default()
    }
    pub fn is_milestone(&self) -> bool {
        self.format == crate::playbook_library::milestone::FORMAT
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PackRow {
    pub code: String,
    pub name: String,
    pub industry: String,
    pub about: String,
    pub trade: bool,
    pub hidden_gate: Option<String>,
    pub min_plan_rank: i32,
    pub includes: Value,
    pub version: i32,
}

impl PackRow {
    pub fn includes(&self) -> Vec<String> {
        serde_json::from_value(self.includes.clone()).unwrap_or_default()
    }
}

pub async fn playbook_row(db: &PgPool, code: &str) -> Result<PlaybookRow, AppError> {
    sqlx::query_as::<_, PlaybookRow>(
        "SELECT code, name, industry, category, goal, about, pipeline, presets, stops, report, \
                check_note, messages, version, min_plan_rank, format, settings, starts \
           FROM library_playbooks WHERE code = $1",
    )
    .bind(code)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("no playbook named '{code}'")))
}

pub async fn pack_row(db: &PgPool, code: &str) -> Result<PackRow, AppError> {
    sqlx::query_as::<_, PackRow>(
        "SELECT code, name, industry, about, trade, hidden_gate, min_plan_rank, includes, version \
           FROM library_packs WHERE code = $1",
    )
    .bind(code)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("no pack named '{code}'")))
}

async fn all_playbook_rows(db: &PgPool) -> Result<Vec<PlaybookRow>, AppError> {
    Ok(sqlx::query_as::<_, PlaybookRow>(
        "SELECT code, name, industry, category, goal, about, pipeline, presets, stops, report, \
                check_note, messages, version, min_plan_rank, format, settings, starts \
           FROM library_playbooks ORDER BY code",
    )
    .fetch_all(db)
    .await?)
}

// ── the release gates (law / medical / pharmacy hidden until confirmed) ──────────────────────

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct GateRow {
    pub gate: String,
    pub description: String,
    pub confirmed_by: Option<String>,
    pub confirmed_at: Option<DateTime<Utc>>,
}

pub async fn gates(db: &PgPool) -> Result<Vec<GateRow>, AppError> {
    Ok(sqlx::query_as::<_, GateRow>(
        "SELECT gate, description, confirmed_by, confirmed_at FROM library_release_gates ORDER BY gate",
    )
    .fetch_all(db)
    .await?)
}

pub async fn gate_confirmed(db: &PgPool, gate: &str) -> Result<bool, AppError> {
    let row: Option<(Option<String>, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT confirmed_by, confirmed_at FROM library_release_gates WHERE gate = $1",
    )
    .bind(gate)
    .fetch_optional(db)
    .await?;
    Ok(matches!(row, Some((Some(_), Some(_)))))
}

/// The release gate an industry's playbooks wait behind (Law office, Dental and medical,
/// Pharmacy) — the same gate their packs carry. `None` for every other industry.
pub fn industry_gate(industry: &str) -> Option<&'static str> {
    match industry {
        "Law office" | "Dental and medical" | "Pharmacy" => Some(REVIEW_GATE),
        _ => None,
    }
}

pub async fn confirm_gate(db: &PgPool, gate: &str, by: &str) -> Result<GateRow, AppError> {
    let by = by.trim();
    if by.is_empty() {
        return Err(AppError::Validation(
            "Enter who confirmed this review, so the record shows who and when.".into(),
        ));
    }
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM library_release_gates WHERE gate = $1)")
            .bind(gate)
            .fetch_one(db)
            .await?;
    if !exists {
        return Err(AppError::NotFound(format!(
            "no release gate named '{gate}'"
        )));
    }
    sqlx::query(
        "UPDATE library_release_gates SET confirmed_by = $2, confirmed_at = now() WHERE gate = $1",
    )
    .bind(gate)
    .bind(by)
    .execute(db)
    .await?;
    let row: GateRow = sqlx::query_as(
        "SELECT gate, description, confirmed_by, confirmed_at FROM library_release_gates WHERE gate = $1",
    )
    .bind(gate)
    .fetch_one(db)
    .await?;
    Ok(row)
}

// ── what this account may do ──────────────────────────────────────────────────────────────────

pub struct Facts {
    pub plan_slug: String,
    pub plan_rank: i32,
    pub answers: Answers,
    pub legal_confirmed: bool,
}

impl Facts {
    pub fn industry(&self) -> &str {
        &self.answers.industry
    }
}

pub async fn facts(db: &PgPool, tenant: Uuid) -> Result<Facts, AppError> {
    let plan_slug = gate::tenant_plan_slug(db, tenant).await;
    let plan_rank = gate::rank_of_plan(&plan_slug);
    let answers = load_answers(db, tenant).await?;
    let legal_confirmed = gate_confirmed(db, REVIEW_GATE).await?;
    Ok(Facts {
        plan_slug,
        plan_rank,
        answers,
        legal_confirmed,
    })
}

/// The plan-tier refusal, in the app's own sentence shape.
fn tier_refusal(name: &str, needed_rank: i32, f: &Facts) -> AppError {
    AppError::UpgradeRequired(format!(
        "{name} is on {} and up — your account is on {}.",
        gate::plan_label(needed_rank),
        gate::plan_name(&f.plan_slug)
    ))
}

/// The account's industry gate for a playbook: the playbook's own industry OR the account's
/// declared industry can be a restricted one. Returns the refusal sentence when a referral reward
/// is not allowed there.
fn referral_refusal_for(row: &PlaybookRow, f: &Facts) -> Option<String> {
    let msgs = row.msgs();
    let texts: Vec<MsgText> = msgs
        .iter()
        .map(|m| MsgText {
            kind: &m.kind,
            subject: &m.subject,
            body: &m.body,
        })
        .collect();
    if !filter::carries_referral_reward(&row.name, &row.presets, &texts) {
        return None;
    }
    let by_playbook = filter::referral_blocked_industry(&row.industry);
    let acct = f.industry();
    let by_account = filter::referral_blocked_industry(acct);
    if by_playbook || by_account {
        let where_ = if by_playbook {
            row.industry.clone()
        } else {
            acct.to_string()
        };
        Some(filter::referral_refusal(&where_))
    } else {
        None
    }
}

/// The first content-filter refusal over a set of messages (rendered or raw text).
fn content_refusal(industry: &str, msgs: &[(String, String)]) -> Option<String> {
    for (subject, body) in msgs {
        if let Some(issue) = filter::content_issue(industry, subject, body) {
            return Some(issue);
        }
    }
    None
}

// ── rendering with the account's answers ──────────────────────────────────────────────────────

/// Fill the account's answers into a message. A missing answer becomes `[business missing]` so the
/// operator sees what is missing; `[First name]` becomes the contact merge token.
pub fn render(text: &str, a: &Answers) -> String {
    let pairs = [
        ("business", a.business.trim()),
        ("service", a.service.trim()),
        ("link", a.link.trim()),
        ("sender", a.sender.trim()),
    ];
    let mut out = text.to_string();
    for (key, val) in pairs {
        let rep = if val.is_empty() {
            format!("[{key} missing]")
        } else {
            val.to_string()
        };
        out = out.replace(&format!("{{{key}}}"), &rep);
    }
    out.replace("[First name]", "{{contact.first_name}}")
}

/// A remaining placeholder in an installed copy (`[business missing]`), as the label to fill in.
fn placeholder_label(text: &str) -> Option<&'static str> {
    for (key, label) in ANSWER_FIELDS {
        if text.contains(&format!("[{key} missing]")) {
            return Some(label);
        }
    }
    None
}

fn render_messages(msgs: &[LibMsg], a: &Answers) -> Vec<LibMsg> {
    msgs.iter()
        .map(|m| LibMsg {
            kind: m.kind.clone(),
            when: m.when.clone(),
            subject: render(&m.subject, a),
            body: render(&m.body, a),
            delay_days: m.delay_days,
            id: m.id.clone(),
            to: m.to.clone(),
            condition: m.condition.clone(),
            delay_minutes: m.delay_minutes,
        })
        .collect()
}

// ── seeding the shared catalogue on boot ──────────────────────────────────────────────────────

fn hash_parts(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0u8]);
    }
    hex::encode(h.finalize())
}

fn catalog_messages(p: &catalog::LibPlaybook) -> Vec<Value> {
    p.messages
        .iter()
        .map(|m| {
            json!({
                "kind": m.kind,
                "when": m.when,
                "subject": m.subject,
                "body": m.body,
                "delay_days": m.delay_days
            })
        })
        .collect()
}

/// Seed the shared catalogue from the built-in v5 definitions. Additive and idempotent: a row whose
/// definition did not change is left alone; a row whose definition CHANGED bumps its version (that
/// is the update an account previews and accepts). `min_plan_rank` is never overwritten — it is the
/// admin-editable tier map.
pub async fn seed_catalog(db: &PgPool) -> Result<usize, AppError> {
    let mut n = 0usize;
    for (i, c) in catalog::CATEGORIES.iter().enumerate() {
        sqlx::query(
            "INSERT INTO library_categories (name, position, industries, hide_general) VALUES ($1, $2, $3, $4) \
             ON CONFLICT (name) DO UPDATE SET position = EXCLUDED.position, industries = EXCLUDED.industries, \
                 hide_general = EXCLUDED.hide_general, updated_at = now()",
        )
        .bind(c.name)
        .bind(i as i32)
        .bind(json!(c.industries))
        .bind(json!(c.hide_general))
        .execute(db)
        .await?;
        n += 1;
    }
    for p in catalog::PLAYBOOKS {
        let msgs = catalog_messages(p);
        let msgs_text = serde_json::to_string(&msgs).unwrap_or_default();
        let hash = hash_parts(&[
            p.name,
            p.industry,
            p.category,
            p.goal,
            p.about,
            p.pipeline,
            p.types,
            p.stops,
            p.report,
            p.check.unwrap_or(""),
            &msgs_text,
        ]);
        sqlx::query(
            "INSERT INTO library_playbooks \
                (code, name, industry, category, goal, about, pipeline, presets, stops, report, \
                 check_note, messages, content_hash, version, min_plan_rank) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 1, $14) \
             ON CONFLICT (code) DO UPDATE SET \
                 name = EXCLUDED.name, industry = EXCLUDED.industry, category = EXCLUDED.category, \
                 goal = EXCLUDED.goal, about = EXCLUDED.about, pipeline = EXCLUDED.pipeline, \
                 presets = EXCLUDED.presets, stops = EXCLUDED.stops, report = EXCLUDED.report, \
                 check_note = EXCLUDED.check_note, messages = EXCLUDED.messages, \
                 version = library_playbooks.version + \
                     CASE WHEN library_playbooks.content_hash <> EXCLUDED.content_hash THEN 1 ELSE 0 END, \
                 updated_at = CASE WHEN library_playbooks.content_hash <> EXCLUDED.content_hash \
                     THEN now() ELSE library_playbooks.updated_at END, \
                 content_hash = EXCLUDED.content_hash",
        )
        .bind(p.code)
        .bind(p.name)
        .bind(p.industry)
        .bind(p.category)
        .bind(p.goal)
        .bind(p.about)
        .bind(p.pipeline)
        .bind(p.types)
        .bind(p.stops)
        .bind(p.report)
        .bind(p.check)
        .bind(json!(msgs))
        .bind(&hash)
        .bind(p.min_rank)
        .execute(db)
        .await?;
        n += 1;
    }
    for k in catalog::PACKS {
        let inc_text = serde_json::to_string(&k.includes).unwrap_or_default();
        let hash = hash_parts(&[k.name, k.industry, k.about, &inc_text]);
        sqlx::query(
            "INSERT INTO library_packs \
                (code, name, industry, about, trade, hidden_gate, min_plan_rank, includes, content_hash, version) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 1) \
             ON CONFLICT (code) DO UPDATE SET \
                 name = EXCLUDED.name, industry = EXCLUDED.industry, about = EXCLUDED.about, \
                 trade = EXCLUDED.trade, hidden_gate = EXCLUDED.hidden_gate, includes = EXCLUDED.includes, \
                 version = library_packs.version + \
                     CASE WHEN library_packs.content_hash <> EXCLUDED.content_hash THEN 1 ELSE 0 END, \
                 updated_at = CASE WHEN library_packs.content_hash <> EXCLUDED.content_hash \
                     THEN now() ELSE library_packs.updated_at END, \
                 content_hash = EXCLUDED.content_hash",
        )
        .bind(k.code)
        .bind(k.name)
        .bind(k.industry)
        .bind(k.about)
        .bind(k.trade)
        .bind(k.hidden_gate)
        .bind(k.min_rank)
        .bind(json!(k.includes))
        .bind(&hash)
        .execute(db)
        .await?;
        n += 1;
    }
    n += seed_milestone(db).await?;
    Ok(n)
}

/// Seed the 13 coreswift-playbooks v1 playbooks and their shared vocabulary (7 automation types,
/// 43 fields, 10 rules) beside the v5 catalogue. Same idempotent versioning as v5: an unchanged
/// definition is left alone; a changed one bumps its version so accounts can preview and accept.
pub async fn seed_milestone(db: &PgPool) -> Result<usize, AppError> {
    let f = crate::playbook_library::milestone::file();
    let mut n = crate::playbook_library::milestone::seed_shared(db).await?;
    for p in &f.playbooks {
        let msgs = crate::playbook_library::milestone::normalized_messages(p);
        let msgs_text = serde_json::to_string(&msgs).unwrap_or_default();
        let settings_text = serde_json::to_string(&p.settings).unwrap_or_default();
        let types_text = p.types.join(", ");
        let hash = hash_parts(&[
            &p.name,
            &p.industry,
            &p.category,
            &types_text,
            &p.about,
            &p.starts,
            &p.stops,
            &p.report,
            &p.check_first,
            &settings_text,
            &msgs_text,
        ]);
        sqlx::query(
            "INSERT INTO library_playbooks \
                (code, name, industry, category, goal, about, pipeline, presets, stops, report, \
                 check_note, messages, content_hash, version, min_plan_rank, format, settings, starts) \
             VALUES ($1, $2, $3, $4, $5, $6, '', $7, $8, $9, $10, $11, $12, $13, 0, $14, $15, $16) \
             ON CONFLICT (code) DO UPDATE SET \
                name = EXCLUDED.name, industry = EXCLUDED.industry, category = EXCLUDED.category, \
                goal = EXCLUDED.goal, about = EXCLUDED.about, pipeline = EXCLUDED.pipeline, \
                presets = EXCLUDED.presets, stops = EXCLUDED.stops, report = EXCLUDED.report, \
                check_note = EXCLUDED.check_note, messages = EXCLUDED.messages, \
                format = EXCLUDED.format, settings = EXCLUDED.settings, starts = EXCLUDED.starts, \
                version = library_playbooks.version + \
                    CASE WHEN library_playbooks.content_hash <> EXCLUDED.content_hash THEN 1 ELSE 0 END, \
                updated_at = CASE WHEN library_playbooks.content_hash <> EXCLUDED.content_hash \
                    THEN now() ELSE library_playbooks.updated_at END, \
                content_hash = EXCLUDED.content_hash",
        )
        .bind(&p.id)
        .bind(&p.name)
        .bind(&p.industry)
        .bind(&p.category)
        .bind(&types_text)
        .bind(&p.about)
        .bind(&types_text)
        .bind(&p.stops)
        .bind(&p.report)
        .bind(&p.check_first)
        .bind(json!(msgs))
        .bind(&hash)
        .bind(p.version)
        .bind(crate::playbook_library::milestone::FORMAT)
        .bind(&p.settings)
        .bind(&p.starts)
        .execute(db)
        .await?;
        n += 1;
    }
    Ok(n)
}

/// The admin-editable tier map: move one playbook between plans without a release.
pub async fn set_playbook_tier(
    db: &PgPool,
    code: &str,
    min_rank: i32,
    actor: Option<Uuid>,
) -> Result<PlaybookRow, AppError> {
    if !(0..=3).contains(&min_rank) {
        return Err(AppError::Validation(
            "The plan tier is 0 (every plan) to 3 (Enterprise and Agency).".into(),
        ));
    }
    let n = sqlx::query(
        "UPDATE library_playbooks SET min_plan_rank = $2, updated_at = now(), updated_by = $3 WHERE code = $1",
    )
    .bind(code)
    .bind(min_rank)
    .bind(actor)
    .execute(db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound(format!("no playbook named '{code}'")));
    }
    playbook_row(db, code).await
}

// ── install ───────────────────────────────────────────────────────────────────────────────────

/// Who is installing and where it came from.
pub struct InstallCtx<'a> {
    pub tenant: Uuid,
    pub actor: Option<Uuid>,
    pub source: &'a str,
    pub placed_by_admin: bool,
    pub pack_code: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub code: String,
    pub name: String,
    pub installed: bool,
    pub already: bool,
    pub pack_code: Option<String>,
    pub pipeline_id: Option<Uuid>,
    pub pipeline_created: bool,
    pub campaign_id: Option<Uuid>,
    pub steps: usize,
    pub tasks: usize,
    pub drafts: usize,
}

impl InstallOutcome {
    pub fn to_json(&self) -> Value {
        json!({
            "code": self.code,
            "name": self.name,
            "installed": self.installed,
            "already_installed": self.already,
            "pack_code": self.pack_code,
            "pipeline_id": self.pipeline_id,
            "pipeline_created": self.pipeline_created,
            "campaign_id": self.campaign_id,
            "steps": self.steps,
            "tasks": self.tasks,
            "drafts": self.drafts,
            "sent_anything": false,
        })
    }
}

/// Stages from a pipeline line: `None` when the line is not a stage list ("Uses the current
/// pipeline", "Starts when a job is marked done").
pub fn parse_stages(pipeline: &str) -> Option<Vec<String>> {
    let p = pipeline.trim();
    let low = p.to_ascii_lowercase();
    if low.starts_with("uses ") || low.starts_with("starts when") || !p.contains(',') {
        return None;
    }
    let stages: Vec<String> = p
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if stages.len() < 2 {
        None
    } else {
        Some(stages)
    }
}

fn stage_flags(name: &str) -> (bool, bool, i32) {
    let l = name.to_ascii_lowercase();
    let lost = [
        "lost",
        "canceled",
        "cancelled",
        "declined",
        "not a fit",
        "not now",
        "not selected",
        "expired",
        "no bid",
        "quiet",
    ]
    .iter()
    .any(|w| l.contains(w));
    let won = [
        "won",
        "closed",
        "delivered",
        "done",
        "moved",
        "published",
        "signed",
        "client",
        "regular",
        "hired",
        "bought",
    ]
    .iter()
    .any(|w| l.contains(w));
    if lost {
        (false, true, 0)
    } else if won {
        (true, false, 100)
    } else {
        (false, false, 50)
    }
}

async fn unique_campaign_name(
    conn: &mut PgConnection,
    tenant: Uuid,
    base: &str,
) -> Result<String, sqlx::Error> {
    let mut candidate = base.to_string();
    let mut n = 1u32;
    loop {
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM email_campaigns WHERE tenant_id = $1 AND lower(name) = lower($2))",
        )
        .bind(tenant)
        .bind(&candidate)
        .fetch_one(&mut *conn)
        .await?;
        if !taken {
            return Ok(candidate);
        }
        n += 1;
        candidate = format!("{base} ({n})");
        if n > 50 {
            return Ok(candidate);
        }
    }
}

async fn ensure_pipeline(
    conn: &mut PgConnection,
    tenant: Uuid,
    row: &PlaybookRow,
) -> Result<(Option<Uuid>, bool), sqlx::Error> {
    let Some(stages) = parse_stages(&row.pipeline) else {
        return Ok((None, false));
    };
    if let Some(id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM pipelines WHERE tenant_id = $1 AND lower(name) = lower($2)",
    )
    .bind(tenant)
    .bind(&row.name)
    .fetch_optional(&mut *conn)
    .await?
    {
        return Ok((Some(id), false));
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO pipelines (tenant_id, name, description) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(tenant)
    .bind(&row.name)
    .bind(format!(
        "{} — added by the playbook library (draft). Rename it or its stages freely.",
        row.about
    ))
    .fetch_one(&mut *conn)
    .await?;
    for (pos, stage) in stages.iter().enumerate() {
        let (won, lost, prob) = stage_flags(stage);
        sqlx::query(
            "INSERT INTO pipeline_stages (pipeline_id, tenant_id, name, position, probability, is_won, is_lost) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id)
        .bind(tenant)
        .bind(stage)
        .bind(pos as i32)
        .bind(prob)
        .bind(won)
        .bind(lost)
        .execute(&mut *conn)
        .await?;
    }
    Ok((Some(id), true))
}

fn truncated(s: &str, max: usize) -> String {
    let clean = s.replace('\n', " ");
    let t = clean.trim();
    if t.chars().count() <= max {
        t.to_string()
    } else {
        let cut: String = t.chars().take(max).collect();
        format!("{}…", cut.trim_end())
    }
}

/// Install ONE playbook into one account. Idempotent: a playbook already installed answers
/// `already_installed: true` and writes nothing.
pub async fn install_playbook(
    db: &PgPool,
    ctx: &InstallCtx<'_>,
    code: &str,
) -> Result<InstallOutcome, AppError> {
    let row = playbook_row(db, code).await?;
    let f = facts(db, ctx.tenant).await?;
    if row.is_milestone() {
        return install_milestone(db, ctx, &row, &f).await;
    }

    // Gate: the pack it comes from is hidden until its release gate is confirmed.
    if let Some(pack_code) = ctx.pack_code {
        let pack = pack_row(db, pack_code).await?;
        if let Some(gate_name) = pack.hidden_gate.as_deref() {
            if !gate_confirmed(db, gate_name).await? {
                return Err(AppError::ForbiddenReason(format!(
                    "{} stays hidden until the legal and privacy review is confirmed.",
                    pack.name
                )));
            }
        }
    }
    // Gate: the industry's own release gate (Law office, Dental and medical, Pharmacy) — its
    // playbooks are hidden with its pack until the legal and privacy review is confirmed.
    if let Some(gate_name) = industry_gate(&row.industry) {
        if !gate_confirmed(db, gate_name).await? {
            return Err(AppError::ForbiddenReason(format!(
                "{} stays hidden until the legal and privacy review is confirmed.",
                row.name
            )));
        }
    }
    // Gate: plan tier.
    if f.plan_rank < row.min_plan_rank {
        return Err(tier_refusal(&row.name, row.min_plan_rank, &f));
    }
    // Gate: no referral rewards in a restricted industry.
    if let Some(refusal) = referral_refusal_for(&row, &f) {
        return Err(AppError::Validation(refusal));
    }
    // Gate: government-contracting playbooks carry tasks and drafts only.
    let msgs = row.msgs();
    let texts: Vec<MsgText> = msgs
        .iter()
        .map(|m| MsgText {
            kind: &m.kind,
            subject: &m.subject,
            body: &m.body,
        })
        .collect();
    if filter::govcon_never_autosends(&row.industry)
        && !filter::govcon_messages_are_tasks_or_drafts(&texts)
    {
        return Err(AppError::Internal(format!(
            "the government-contracting playbook '{}' carries a sending message — it cannot be installed",
            row.name
        )));
    }
    // Gate: content filter over the library copy itself (before answers are filled in).
    if let Some(issue) = content_refusal(
        &row.industry,
        &msgs
            .iter()
            .map(|m| (m.subject.clone(), m.body.clone()))
            .collect::<Vec<_>>(),
    ) {
        return Err(AppError::Validation(issue));
    }

    let rendered = render_messages(&msgs, &f.answers);
    let mut conn = db.acquire().await?;

    // Already installed? (the unique index is the real guard; this is the early answer)
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM library_installs WHERE tenant_id = $1 AND playbook_code = $2",
    )
    .bind(ctx.tenant)
    .bind(&row.code)
    .fetch_optional(&mut *conn)
    .await?;
    if existing.is_some() {
        return Ok(InstallOutcome {
            code: row.code.clone(),
            name: row.name.clone(),
            installed: false,
            already: true,
            pack_code: ctx.pack_code.map(str::to_string),
            pipeline_id: None,
            pipeline_created: false,
            campaign_id: None,
            steps: 0,
            tasks: 0,
            drafts: 0,
        });
    }

    let (pipeline_id, pipeline_created) = ensure_pipeline(&mut conn, ctx.tenant, &row).await?;

    // Campaign + steps for Email and Text messages (never for government contracting).
    let sends_allowed = !filter::govcon_never_autosends(&row.industry);
    let mut campaign_id: Option<Uuid> = None;
    let mut steps = 0usize;
    if sends_allowed
        && rendered
            .iter()
            .any(|m| matches!(m.kind.as_str(), "Email" | "Text"))
    {
        let name = unique_campaign_name(&mut conn, ctx.tenant, &row.name).await?;
        let cid: Uuid = sqlx::query_scalar(
            "INSERT INTO email_campaigns (tenant_id, name, description, status, created_by, template_code) \
             VALUES ($1, $2, $3, 'draft', $4, $5) RETURNING id",
        )
        .bind(ctx.tenant)
        .bind(&name)
        .bind(format!("{} (Playbook: {})", row.about, row.goal))
        .bind(ctx.actor)
        .bind(format!("LIB-{}", row.code))
        .fetch_one(&mut *conn)
        .await?;
        campaign_id = Some(cid);
        let mut prev_day = 0i32;
        let mut order = 0i32;
        for m in rendered.iter() {
            let channel = match m.kind.as_str() {
                "Email" => "email",
                "Text" => "sms",
                _ => continue,
            };
            order += 1;
            let gap = (m.delay_days - prev_day).max(0);
            prev_day = m.delay_days.max(prev_day);
            sqlx::query(
                "INSERT INTO email_campaign_steps \
                    (campaign_id, tenant_id, step_order, template_name, subject, body, delay_days, \
                     purpose, channel, phase, delay_anchor) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'ladder', 'previous')",
            )
            .bind(cid)
            .bind(ctx.tenant)
            .bind(order)
            .bind(format!("{} · {}", m.kind, m.when))
            .bind(&m.subject)
            .bind(&m.body)
            .bind(gap)
            .bind(&m.kind)
            .bind(channel)
            .execute(&mut *conn)
            .await?;
            steps += 1;
        }
    }

    // Task messages become open tasks for the account's own team (keyed, so a retry adds nothing).
    let mut task_ids: Vec<Uuid> = Vec::new();
    let mut draft_ids: Vec<Uuid> = Vec::new();
    let mut item_ids: Vec<Value> = Vec::new();
    for (i, m) in rendered.iter().enumerate() {
        match m.kind.as_str() {
            "Task" => {
                let key = format!("library:{}:{}", row.code, i);
                let title = if m.subject.trim().is_empty() {
                    truncated(&m.body, 110)
                } else {
                    truncated(&m.subject, 110)
                };
                let id: Option<Uuid> = sqlx::query_scalar(
                    "INSERT INTO tasks (tenant_id, title, notes, status, priority, source, source_key, created_by) \
                     VALUES ($1, $2, $3, 'open', 'normal', 'template', $4, $5) \
                     ON CONFLICT (tenant_id, source_key) WHERE source_key IS NOT NULL DO NOTHING \
                     RETURNING id",
                )
                .bind(ctx.tenant)
                .bind(&title)
                .bind(format!("[{}] {}\n\n{}", row.name, m.when, m.body))
                .bind(&key)
                .bind(ctx.actor)
                .fetch_optional(&mut *conn)
                .await?;
                if let Some(id) = id {
                    task_ids.push(id);
                }
                item_ids.push(json!({"kind": "Task", "id": id, "when": m.when}));
            }
            "Draft" => {
                let name = truncated(&format!("{} — {}", row.name, m.when), 240);
                let id: Uuid = sqlx::query_scalar(
                    "INSERT INTO message_templates (tenant_id, name, channel, subject, body) \
                     VALUES ($1, $2, 'email', $3, $4) RETURNING id",
                )
                .bind(ctx.tenant)
                .bind(&name)
                .bind(&m.subject)
                .bind(&m.body)
                .fetch_one(&mut *conn)
                .await?;
                draft_ids.push(id);
                item_ids.push(json!({"kind": "Draft", "id": id, "when": m.when}));
            }
            _ => {}
        }
    }

    let origin_msgs: Vec<Value> = rendered
        .iter()
        .map(|m| serde_json::to_value(m).unwrap_or(Value::Null))
        .collect();
    let summary = json!({
        "pipeline": pipeline_created,
        "campaign": campaign_id.is_some(),
        "steps": steps,
        "tasks": task_ids.len(),
        "drafts": draft_ids.len(),
        "pipeline_id": pipeline_id,
        "campaign_id": campaign_id,
    });
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO library_installs \
            (tenant_id, playbook_code, playbook_version, pack_code, source, placed_by_admin, installed_by, \
             pipeline_id, campaign_id, item_ids, origin, summary) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
         ON CONFLICT (tenant_id, playbook_code) DO NOTHING RETURNING id",
    )
    .bind(ctx.tenant)
    .bind(&row.code)
    .bind(row.version)
    .bind(ctx.pack_code)
    .bind(ctx.source)
    .bind(ctx.placed_by_admin)
    .bind(ctx.actor)
    .bind(pipeline_id)
    .bind(campaign_id)
    .bind(json!({"items": item_ids, "task_ids": task_ids, "draft_ids": draft_ids, "campaign_id": campaign_id}))
    .bind(json!({"messages": origin_msgs}))
    .bind(&summary)
    .fetch_optional(&mut *conn)
    .await?;
    if inserted.is_none() {
        return Ok(InstallOutcome {
            code: row.code.clone(),
            name: row.name.clone(),
            installed: false,
            already: true,
            pack_code: ctx.pack_code.map(str::to_string),
            pipeline_id: None,
            pipeline_created: false,
            campaign_id: None,
            steps: 0,
            tasks: 0,
            drafts: 0,
        });
    }

    Ok(InstallOutcome {
        code: row.code.clone(),
        name: row.name.clone(),
        installed: true,
        already: false,
        pack_code: ctx.pack_code.map(str::to_string),
        pipeline_id,
        pipeline_created,
        campaign_id,
        steps,
        tasks: task_ids.len(),
        drafts: draft_ids.len(),
    })
}

/// Install a coreswift-playbooks v1 playbook as DRAFTS. Nothing here sends: the campaign is created
/// `draft`, team tasks are open tasks for the account's own people, a Draft message becomes a message
/// template, and an Action becomes an INACTIVE automation rule for the owner to turn on. Every
/// condition is checked against the 14-key vocabulary and stored on its step (`condition_key`) with
/// the trigger-relative `delay_minutes`, so the runner holds a conditional step until it is proven.
async fn install_milestone(
    db: &PgPool,
    ctx: &InstallCtx<'_>,
    row: &PlaybookRow,
    f: &Facts,
) -> Result<InstallOutcome, AppError> {
    let msgs = row.msgs();
    for m in &msgs {
        if !crate::playbook_library::milestone::CHANNELS.contains(&m.kind.as_str()) {
            return Err(AppError::Validation(format!(
                "{} carries the channel \"{}\" which this app does not know — nothing was installed.",
                row.name, m.kind
            )));
        }
        if let Some(c) = m.condition.as_deref() {
            if !crate::playbook_library::conditions::known(c) {
                return Err(AppError::Validation(format!(
                    "{} carries the condition \"{}\" which this app does not know — nothing was installed.",
                    row.name, c
                )));
            }
        }
    }
    // Gate: plan tier + referral refusal (same rules as v5).
    if f.plan_rank < row.min_plan_rank {
        return Err(tier_refusal(&row.name, row.min_plan_rank, f));
    }
    if let Some(refusal) = referral_refusal_for(row, f) {
        return Err(AppError::Validation(refusal));
    }

    let rendered = render_messages(&msgs, &f.answers);
    let mut conn = db.acquire().await?;
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM library_installs WHERE tenant_id = $1 AND playbook_code = $2",
    )
    .bind(ctx.tenant)
    .bind(&row.code)
    .fetch_optional(&mut *conn)
    .await?;
    if existing.is_some() {
        return Ok(InstallOutcome {
            code: row.code.clone(),
            name: row.name.clone(),
            installed: false,
            already: true,
            pack_code: ctx.pack_code.map(str::to_string),
            pipeline_id: None,
            pipeline_created: false,
            campaign_id: None,
            steps: 0,
            tasks: 0,
            drafts: 0,
        });
    }

    // Campaign + steps — always DRAFT. Only contact-facing Email/Text becomes a campaign step.
    let mut campaign_id: Option<Uuid> = None;
    let mut steps = 0usize;
    if rendered.iter().any(|m| {
        matches!(m.kind.as_str(), "Email" | "Text") && (m.to.is_empty() || m.to == "contact")
    }) {
        let name = unique_campaign_name(&mut conn, ctx.tenant, &row.name).await?;
        let cid: Uuid = sqlx::query_scalar(
            "INSERT INTO email_campaigns (tenant_id, name, description, status, created_by, template_code) \
             VALUES ($1, $2, $3, 'draft', $4, $5) RETURNING id",
        )
        .bind(ctx.tenant)
        .bind(&name)
        .bind(format!("{} (Milestone playbook: {})", row.about, row.goal))
        .bind(ctx.actor)
        .bind(format!("LIB-{}", row.code))
        .fetch_one(&mut *conn)
        .await?;
        campaign_id = Some(cid);
        let mut prev_day = 0i32;
        let mut order = 0i32;
        for m in rendered.iter() {
            if !matches!(m.kind.as_str(), "Email" | "Text") {
                continue;
            }
            if !(m.to.is_empty() || m.to == "contact") {
                continue;
            }
            let channel = if m.kind == "Text" { "sms" } else { "email" };
            order += 1;
            let mins = m.delay_minutes.unwrap_or((m.delay_days as i64) * 1440);
            let abs_day = ((mins.max(0) as f64) / 1440.0).ceil() as i32;
            let gap = (abs_day - prev_day).max(0);
            prev_day = abs_day.max(prev_day);
            sqlx::query(
                "INSERT INTO email_campaign_steps \
                    (campaign_id, tenant_id, step_order, template_name, subject, body, delay_days, \
                     purpose, channel, phase, delay_anchor, condition_key, delay_minutes, audience, step_key) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'ladder', 'previous', $10, $11, $12, $13)",
            )
            .bind(cid)
            .bind(ctx.tenant)
            .bind(order)
            .bind(format!("{} · {}", m.kind, m.when))
            .bind(&m.subject)
            .bind(&m.body)
            .bind(gap)
            .bind(&m.kind)
            .bind(channel)
            .bind(&m.condition)
            .bind(mins as i32)
            .bind(if m.to.is_empty() { "contact" } else { m.to.as_str() })
            .bind(&m.id)
            .execute(&mut *conn)
            .await?;
            steps += 1;
        }
    }

    let mut task_ids: Vec<Uuid> = Vec::new();
    let mut draft_ids: Vec<Uuid> = Vec::new();
    let mut action_ids: Vec<Uuid> = Vec::new();
    let mut item_ids: Vec<Value> = Vec::new();
    for (i, m) in rendered.iter().enumerate() {
        let key_part = if m.id.is_empty() {
            i.to_string()
        } else {
            m.id.clone()
        };
        match m.kind.as_str() {
            "Task" => {
                let key = format!("library:{}:{key_part}", row.code);
                let title = if m.subject.trim().is_empty() {
                    truncated(&m.body, 110)
                } else {
                    truncated(&m.subject, 110)
                };
                let audience = if m.to == "manager" {
                    "Manager task"
                } else {
                    "Owner task"
                };
                let id: Option<Uuid> = sqlx::query_scalar(
                    "INSERT INTO tasks (tenant_id, title, notes, status, priority, source, source_key, created_by) \
                     VALUES ($1, $2, $3, 'open', 'normal', 'template', $4, $5) \
                     ON CONFLICT (tenant_id, source_key) WHERE source_key IS NOT NULL DO NOTHING \
                     RETURNING id",
                )
                .bind(ctx.tenant)
                .bind(&title)
                .bind(format!(
                    "[{}] {} · {} ({})\n\n{}",
                    row.name, audience, m.when, m.id, m.body
                ))
                .bind(&key)
                .bind(ctx.actor)
                .fetch_optional(&mut *conn)
                .await?;
                if let Some(id) = id {
                    task_ids.push(id);
                }
                item_ids.push(json!({"kind": "Task", "to": m.to, "id": id, "when": m.when, "message_id": m.id}));
            }
            "Draft" => {
                let name = truncated(&format!("{} — {}", row.name, m.when), 240);
                let id: Uuid = sqlx::query_scalar(
                    "INSERT INTO message_templates (tenant_id, name, channel, subject, body) \
                     VALUES ($1, $2, 'email', $3, $4) RETURNING id",
                )
                .bind(ctx.tenant)
                .bind(&name)
                .bind(&m.subject)
                .bind(&m.body)
                .fetch_one(&mut *conn)
                .await?;
                draft_ids.push(id);
                item_ids.push(json!({"kind": "Draft", "to": m.to, "id": id, "when": m.when, "message_id": m.id}));
            }
            "Action" => {
                // An Action becomes an INACTIVE automation rule: a draft for the owner to review and
                // turn on. It can do nothing while inactive.
                let id: Uuid = sqlx::query_scalar(
                    "INSERT INTO automation_rules \
                        (id, tenant_id, name, description, trigger_type, trigger_config, action_type, \
                         action_config, is_active, automation_type, automation_group, counts_toward_cap, \
                         sending_hours, preset_snapshot, stop_rules, priority) \
                     VALUES ($1, $2, $3, $4, 'PlaybookAction', '{}', 'PlaybookAction', $5, false, \
                             'milestone-action', $6, false, '{}', $7, '[]', 'normal') RETURNING id",
                )
                .bind(Uuid::new_v4())
                .bind(ctx.tenant)
                .bind(truncated(&format!("{} — {}", row.name, m.when), 200))
                .bind(&m.body)
                .bind(json!({
                    "playbook_code": row.code,
                    "playbook_name": row.name,
                    "message_id": m.id,
                    "when": m.when,
                    "condition": m.condition,
                    "delay_minutes": m.delay_minutes,
                    "to": m.to,
                    "instruction": m.body,
                }))
                .bind(if row.category.contains("Service") { "service" } else { "ongoing" })
                .bind(json!({"playbook_code": row.code, "message_id": m.id, "condition": m.condition}))
                .fetch_one(&mut *conn)
                .await?;
                action_ids.push(id);
                item_ids.push(json!({"kind": "Action", "to": m.to, "id": id, "when": m.when, "message_id": m.id}));
            }
            _ => {}
        }
    }

    let origin_msgs: Vec<Value> = rendered
        .iter()
        .map(|m| serde_json::to_value(m).unwrap_or(Value::Null))
        .collect();
    let conditions: Vec<Value> = rendered
        .iter()
        .filter_map(|m| {
            m.condition
                .as_ref()
                .map(|c| json!({"message_id": m.id, "condition": c}))
        })
        .collect();
    let summary = json!({
        "format": crate::playbook_library::milestone::FORMAT,
        "version": crate::playbook_library::milestone::VERSION,
        "campaign": campaign_id.is_some(),
        "campaign_status": "draft",
        "sending": false,
        "steps": steps,
        "tasks": task_ids.len(),
        "drafts": draft_ids.len(),
        "action_drafts": action_ids.len(),
        "conditions": conditions,
        "settings": row.settings,
        "campaign_id": campaign_id,
    });
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO library_installs \
            (tenant_id, playbook_code, playbook_version, pack_code, source, placed_by_admin, installed_by, \
             pipeline_id, campaign_id, item_ids, origin, summary) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, NULL, $8, $9, $10, $11) \
         ON CONFLICT (tenant_id, playbook_code) DO NOTHING RETURNING id",
    )
    .bind(ctx.tenant)
    .bind(&row.code)
    .bind(row.version)
    .bind(ctx.pack_code)
    .bind(ctx.source)
    .bind(ctx.placed_by_admin)
    .bind(ctx.actor)
    .bind(campaign_id)
    .bind(json!({
        "items": item_ids,
        "task_ids": task_ids,
        "draft_ids": draft_ids,
        "action_ids": action_ids,
        "campaign_id": campaign_id,
    }))
    .bind(json!({"messages": origin_msgs, "settings": row.settings, "starts": row.starts}))
    .bind(&summary)
    .fetch_optional(&mut *conn)
    .await?;
    if inserted.is_none() {
        return Ok(InstallOutcome {
            code: row.code.clone(),
            name: row.name.clone(),
            installed: false,
            already: true,
            pack_code: ctx.pack_code.map(str::to_string),
            pipeline_id: None,
            pipeline_created: false,
            campaign_id: None,
            steps: 0,
            tasks: 0,
            drafts: 0,
        });
    }

    Ok(InstallOutcome {
        code: row.code.clone(),
        name: row.name.clone(),
        installed: true,
        already: false,
        pack_code: ctx.pack_code.map(str::to_string),
        pipeline_id: None,
        pipeline_created: false,
        campaign_id,
        steps,
        tasks: task_ids.len(),
        drafts: draft_ids.len(),
    })
}

/// Install a whole pack: every playbook it names, once. A pack already installed adds nothing.
pub async fn install_pack(
    db: &PgPool,
    ctx: &InstallCtx<'_>,
    code: &str,
) -> Result<Value, AppError> {
    let pack = pack_row(db, code).await?;
    let f = facts(db, ctx.tenant).await?;
    if let Some(gate_name) = pack.hidden_gate.as_deref() {
        if !gate_confirmed(db, gate_name).await? {
            return Err(AppError::ForbiddenReason(format!(
                "{} stays hidden until the legal and privacy review is confirmed.",
                pack.name
            )));
        }
    }
    if f.plan_rank < pack.min_plan_rank {
        return Err(tier_refusal(&pack.name, pack.min_plan_rank, &f));
    }

    let already: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM library_pack_installs WHERE tenant_id = $1 AND pack_code = $2)",
    )
    .bind(ctx.tenant)
    .bind(&pack.code)
    .fetch_one(db)
    .await?;

    let mut installed: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut refusals: Vec<Value> = Vec::new();
    let mut pack_ctx = InstallCtx {
        tenant: ctx.tenant,
        actor: ctx.actor,
        source: ctx.source,
        placed_by_admin: ctx.placed_by_admin,
        pack_code: Some(pack.code.as_str()),
    };
    for name in pack.includes() {
        let Some(pb) = all_playbook_rows(db)
            .await?
            .into_iter()
            .find(|r| r.name == name)
        else {
            refusals.push(json!({"name": name, "reason": "this playbook is not in the library"}));
            continue;
        };
        // A single playbook the account's own industry refuses is skipped with its reason — the
        // rest of the pack still installs (referral rewards in a restricted industry).
        let pf = facts(db, ctx.tenant).await?;
        if let Some(reason) = referral_refusal_for(&pb, &pf) {
            refusals.push(json!({"name": name, "reason": reason}));
            skipped.push(name);
            continue;
        }
        match install_playbook(db, &pack_ctx, &pb.code).await {
            Ok(o) if o.installed => installed.push(o.name),
            Ok(_) => skipped.push(name),
            Err(AppError::Validation(reason)) | Err(AppError::ForbiddenReason(reason)) => {
                refusals.push(json!({"name": name, "reason": reason}));
                skipped.push(name);
            }
            Err(e) => return Err(e),
        }
    }
    let _ = &mut pack_ctx;

    if !already {
        sqlx::query(
            "INSERT INTO library_pack_installs \
                (tenant_id, pack_code, pack_version, source, placed_by_admin, installed_by, summary) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (tenant_id, pack_code) DO NOTHING",
        )
        .bind(ctx.tenant)
        .bind(&pack.code)
        .bind(pack.version)
        .bind(ctx.source)
        .bind(ctx.placed_by_admin)
        .bind(ctx.actor)
        .bind(json!({"installed": installed, "skipped": skipped, "refusals": refusals}))
        .execute(db)
        .await?;
    }

    Ok(json!({
        "pack_code": pack.code,
        "pack_name": pack.name,
        "already_installed": already,
        "installed": installed,
        "installed_count": installed.len(),
        "skipped": skipped,
        "skipped_count": skipped.len(),
        "refusals": refusals,
        "sent_anything": false,
    }))
}

// ── turn on / turn off ────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct InstallRow {
    pub id: Uuid,
    pub playbook_code: String,
    pub playbook_version: i32,
    pub pack_code: Option<String>,
    pub source: String,
    pub placed_by_admin: bool,
    pub pipeline_id: Option<Uuid>,
    pub campaign_id: Option<Uuid>,
    pub item_ids: Value,
    pub origin: Value,
    pub activated_at: Option<DateTime<Utc>>,
}

pub async fn install_row(
    db: &PgPool,
    tenant: Uuid,
    code: &str,
) -> Result<Option<InstallRow>, AppError> {
    Ok(sqlx::query_as::<_, InstallRow>(
        "SELECT id, playbook_code, playbook_version, pack_code, source, placed_by_admin, pipeline_id, \
                campaign_id, item_ids, origin, activated_at \
           FROM library_installs WHERE tenant_id = $1 AND playbook_code = $2",
    )
    .bind(tenant)
    .bind(code)
    .fetch_optional(db)
    .await?)
}

async fn check_confirmed(
    db: &PgPool,
    tenant: Uuid,
    code: &str,
) -> Result<Option<(String, DateTime<Utc>)>, AppError> {
    Ok(sqlx::query_as(
        "SELECT confirmed_by_name, confirmed_at FROM library_check_confirmations \
          WHERE tenant_id = $1 AND playbook_code = $2",
    )
    .bind(tenant)
    .bind(code)
    .fetch_optional(db)
    .await?)
}

pub async fn confirm_check(
    db: &PgPool,
    tenant: Uuid,
    code: &str,
    who: &str,
) -> Result<Value, AppError> {
    let row = playbook_row(db, code).await?;
    let Some(note) = row.check_note.clone() else {
        return Err(AppError::Validation(format!(
            "{} has no Check-first note to confirm.",
            row.name
        )));
    };
    let who = who.trim();
    if who.is_empty() {
        return Err(AppError::Validation(
            "Enter who checked this, so the record shows who and when.".into(),
        ));
    }
    sqlx::query(
        "INSERT INTO library_check_confirmations (tenant_id, playbook_code, confirmed_by_name, confirmed_at) \
         VALUES ($1, $2, $3, now()) \
         ON CONFLICT (tenant_id, playbook_code) DO UPDATE SET confirmed_by_name = EXCLUDED.confirmed_by_name, \
             confirmed_at = now()",
    )
    .bind(tenant)
    .bind(&row.code)
    .bind(who)
    .execute(db)
    .await?;
    Ok(
        json!({"playbook_code": row.code, "confirmed": true, "confirmed_by": who, "check_first": note}),
    )
}

/// Every gate a turn-on must pass, in the order a person would read them.
async fn turn_on_blockers(
    db: &PgPool,
    tenant: Uuid,
    row: &PlaybookRow,
    install: &InstallRow,
    f: &Facts,
) -> Result<(), AppError> {
    if filter::govcon_never_autosends(&row.industry) {
        return Err(AppError::ForbiddenReason(format!(
            "{} is a government-contracting playbook: it never sends a message automatically. \
             Its tasks and drafts are for you to work by hand; a government contact is never messaged by CoreSwift.",
            row.name
        )));
    }
    if f.plan_rank < row.min_plan_rank {
        return Err(tier_refusal(&row.name, row.min_plan_rank, f));
    }
    if let Some(refusal) = referral_refusal_for(row, f) {
        return Err(AppError::Validation(refusal));
    }
    let missing = missing_answer_labels(&f.answers);
    if let Some(first) = missing.first() {
        return Err(AppError::Validation(format!(
            "Fill in \"{}\" under Your details first (answers are filled into every message).",
            first
        )));
    }
    if let Some(note) = row.check_note.as_deref() {
        if check_confirmed(db, tenant, &row.code).await?.is_none() {
            return Err(AppError::Validation(format!(
                "Check first: {} — confirm who checked it and when before turning this on.",
                note
            )));
        }
    }
    // The content filters read the CURRENT copy: a step the account edited is what would send.
    let msgs: Vec<(String, String)> = if let Some(cid) = install.campaign_id {
        let steps: Vec<(Option<String>, String)> = sqlx::query_as(
            "SELECT subject, body FROM email_campaign_steps WHERE campaign_id = $1 AND tenant_id = $2 \
              ORDER BY step_order",
        )
        .bind(cid)
        .bind(tenant)
        .fetch_all(db)
        .await?;
        steps
            .into_iter()
            .map(|(s, b)| (s.unwrap_or_default(), b))
            .collect()
    } else {
        row.msgs()
            .into_iter()
            .map(|m| (m.subject, m.body))
            .collect()
    };
    for (subject, body) in &msgs {
        if let Some(label) = placeholder_label(body).or_else(|| placeholder_label(subject)) {
            return Err(AppError::Validation(format!(
                "Fill in \"{label}\" under Your details first — a message still shows the placeholder."
            )));
        }
        if let Some(issue) = filter::content_issue(&row.industry, subject, body) {
            return Err(AppError::Validation(issue));
        }
    }
    Ok(())
}

/// Turn on a v1 playbook. Its TASKS become visible work for the team at once; its customer messages
/// and its Action drafts stay DRAFTS until the account turns sending on (`set_sending`). Rule 1/2 of
/// the v1 format: "Installing a playbook creates drafts. Nothing goes to a customer until the account
/// turns sending on. Tasks and in-app alerts for the team can run as soon as a playbook is turned on."
async fn turn_on_milestone(
    db: &PgPool,
    tenant: Uuid,
    row: &PlaybookRow,
    install: &InstallRow,
    f: &Facts,
) -> Result<Value, AppError> {
    if f.plan_rank < row.min_plan_rank {
        return Err(tier_refusal(&row.name, row.min_plan_rank, f));
    }
    if let Some(refusal) = referral_refusal_for(row, f) {
        return Err(AppError::Validation(refusal));
    }
    if let Some(note) = row.check_note.as_deref() {
        if check_confirmed(db, tenant, &row.code).await?.is_none() {
            return Err(AppError::Validation(format!(
                "Check first: {} — confirm who checked it and when before turning this on.",
                note
            )));
        }
    }
    let sending = sending_setting(db, tenant).await?;
    if sending.sending_on {
        if let Some(cid) = install.campaign_id {
            sqlx::query(
                "UPDATE email_campaigns SET status = 'active', updated_at = now() \
                  WHERE id = $1 AND tenant_id = $2 AND status IN ('draft', 'paused')",
            )
            .bind(cid)
            .bind(tenant)
            .execute(db)
            .await?;
        }
        activate_milestone_actions(db, tenant, &row.code, true).await?;
    }
    sqlx::query(
        "UPDATE library_installs SET activated_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(install.id)
    .execute(db)
    .await?;
    let sends = sending.sending_on && install.campaign_id.is_some();
    Ok(json!({
        "playbook_code": row.code,
        "turned_on": true,
        "format": crate::playbook_library::milestone::FORMAT,
        "campaign_id": install.campaign_id,
        "sending_on": sending.sending_on,
        "sends_until_turned_off": sends,
        "drafts_until_sending_on": !sending.sending_on,
        "note": if sending.sending_on {
            "The playbook is on and sending is ON for this account: its messages send when their trigger enrols a contact, inside your caps and sending hours. A message with a condition is held until the condition is proven."
        } else {
            "The playbook is on as DRAFTS: its tasks are live for your team, and nothing goes to a customer until you turn sending on under Message sending."
        },
    }))
}

/// The per-account sending switch + daily enrolment cap for v1 time-based triggers.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SendingSetting {
    pub sending_on: bool,
    pub daily_enroll_cap: i32,
    pub updated_at: Option<DateTime<Utc>>,
}

pub async fn sending_setting(db: &PgPool, tenant: Uuid) -> Result<SendingSetting, AppError> {
    let row: Option<(bool, i32, DateTime<Utc>)> = sqlx::query_as(
        "SELECT sending_on, daily_enroll_cap, updated_at FROM library_sending WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_optional(db)
    .await?;
    Ok(match row {
        Some((sending_on, daily_enroll_cap, updated_at)) => SendingSetting {
            sending_on,
            daily_enroll_cap,
            updated_at: Some(updated_at),
        },
        None => SendingSetting {
            sending_on: false,
            daily_enroll_cap: 25,
            updated_at: None,
        },
    })
}

async fn activate_milestone_actions(
    db: &PgPool,
    tenant: Uuid,
    code: &str,
    on: bool,
) -> Result<u64, AppError> {
    let n = sqlx::query(
        "UPDATE automation_rules SET is_active = $3, updated_at = now() \
          WHERE tenant_id = $1 AND action_type = 'PlaybookAction' \
            AND action_config->>'playbook_code' = $2 AND is_active <> $3",
    )
    .bind(tenant)
    .bind(code)
    .bind(on)
    .execute(db)
    .await?
    .rows_affected();
    Ok(n)
}

/// Turn this account's sending ON or OFF (default OFF). Turning it ON activates the customer-facing
/// campaigns and Action drafts of every v1 playbook the account has installed AND turned on; turning
/// it OFF puts them straight back to draft. It also stores the editable daily enrolment cap for the
/// time-based triggers (default 25).
pub async fn set_sending(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    on: bool,
    daily_cap: Option<i32>,
) -> Result<Value, AppError> {
    let current = sending_setting(db, tenant).await?;
    let cap = daily_cap.unwrap_or(current.daily_enroll_cap);
    if !(1..=5000).contains(&cap) {
        return Err(AppError::Validation(
            "The daily enrolment cap is between 1 and 5000 contacts a day.".into(),
        ));
    }
    sqlx::query(
        "INSERT INTO library_sending (tenant_id, sending_on, daily_enroll_cap, updated_by, updated_at) \
         VALUES ($1, $2, $3, $4, now()) \
         ON CONFLICT (tenant_id) DO UPDATE SET sending_on = EXCLUDED.sending_on, \
            daily_enroll_cap = EXCLUDED.daily_enroll_cap, updated_by = EXCLUDED.updated_by, \
            updated_at = now()",
    )
    .bind(tenant)
    .bind(on)
    .bind(cap)
    .bind(actor)
    .execute(db)
    .await?;

    let installed: Vec<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT i.playbook_code, i.campaign_id \
           FROM library_installs i JOIN library_playbooks p ON p.code = i.playbook_code \
          WHERE i.tenant_id = $1 AND p.format = $2 AND i.activated_at IS NOT NULL",
    )
    .bind(tenant)
    .bind(crate::playbook_library::milestone::FORMAT)
    .fetch_all(db)
    .await?;
    let mut campaigns = 0u64;
    let mut actions = 0u64;
    for (code, cid) in &installed {
        if let Some(cid) = cid {
            let moved = if on {
                sqlx::query(
                    "UPDATE email_campaigns SET status = 'active', updated_at = now() \
                      WHERE id = $1 AND tenant_id = $2 AND status IN ('draft', 'paused')",
                )
            } else {
                sqlx::query(
                    "UPDATE email_campaigns SET status = 'draft', updated_at = now() \
                      WHERE id = $1 AND tenant_id = $2 AND status = 'active'",
                )
            }
            .bind(cid)
            .bind(tenant)
            .execute(db)
            .await?
            .rows_affected();
            campaigns += moved;
        }
        actions += activate_milestone_actions(db, tenant, code, on).await?;
    }
    Ok(json!({
        "sending_on": on,
        "daily_enroll_cap": cap,
        "campaigns_switched": campaigns,
        "action_rules_switched": actions,
        "note": if on {
            "Sending is ON. Messages from playbooks you have turned on can now go out, inside your caps (2 a day, 5 a week) and sending hours."
        } else {
            "Sending is OFF. Every customer-facing campaign is back to draft; nothing sends."
        },
    }))
}

pub async fn turn_on(db: &PgPool, tenant: Uuid, code: &str) -> Result<Value, AppError> {
    let row = playbook_row(db, code).await?;
    let f = facts(db, tenant).await?;
    let Some(install) = install_row(db, tenant, code).await? else {
        return Err(AppError::Validation(format!(
            "Install \"{}\" into this account first.",
            row.name
        )));
    };
    turn_on_blockers(db, tenant, &row, &install, &f).await?;
    // A milestone playbook already doing this job (audit gap 12.8): one or the other, never both.
    crate::milestones::handlers::conflict_for_library(db, tenant, code).await?;
    if row.is_milestone() {
        return turn_on_milestone(db, tenant, &row, &install, &f).await;
    }
    let campaign_id = install.campaign_id;
    if let Some(cid) = install.campaign_id {
        sqlx::query(
            "UPDATE email_campaigns SET status = 'active', updated_at = now() \
              WHERE id = $1 AND tenant_id = $2 AND status IN ('draft', 'paused')",
        )
        .bind(cid)
        .bind(tenant)
        .execute(db)
        .await?;
    }
    sqlx::query(
        "UPDATE library_installs SET activated_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(install.id)
    .execute(db)
    .await?;
    Ok(json!({
        "playbook_code": row.code,
        "turned_on": true,
        "campaign_id": campaign_id,
        "sends_until_turned_off": campaign_id.is_some(),
        "note": "The playbook's campaign is now active; its first message goes to a contact when the campaign's trigger enrols them, inside your sending hours and message cap.",
    }))
}

pub async fn turn_off(db: &PgPool, tenant: Uuid, code: &str) -> Result<Value, AppError> {
    let Some(install) = install_row(db, tenant, code).await? else {
        return Err(AppError::NotFound(format!(
            "'{code}' is not installed in this account"
        )));
    };
    if let Some(cid) = install.campaign_id {
        sqlx::query(
            "UPDATE email_campaigns SET status = 'draft', updated_at = now() \
              WHERE id = $1 AND tenant_id = $2 AND status <> 'archived'",
        )
        .bind(cid)
        .bind(tenant)
        .execute(db)
        .await?;
    }
    sqlx::query(
        "UPDATE library_installs SET activated_at = NULL, updated_at = now() WHERE id = $1",
    )
    .bind(install.id)
    .execute(db)
    .await?;
    Ok(json!({"playbook_code": code, "turned_on": false}))
}

// ── updates: preview then accept, keeping the account's edits ────────────────────────────────

fn origin_messages(install: &InstallRow) -> Vec<LibMsg> {
    install
        .origin
        .get("messages")
        .cloned()
        .and_then(|v| serde_json::from_value::<Vec<LibMsg>>(v).ok())
        .unwrap_or_default()
}

/// Installed playbooks whose shared definition is newer than the copy this account installed.
pub async fn updates(db: &PgPool, tenant: Uuid) -> Result<Value, AppError> {
    let rows: Vec<(String, i32, i32, String, Value)> = sqlx::query_as(
        "SELECT i.playbook_code, i.playbook_version, p.version, p.name, p.messages \
           FROM library_installs i JOIN library_playbooks p ON p.code = i.playbook_code \
          WHERE i.tenant_id = $1 AND p.version > i.playbook_version ORDER BY p.name",
    )
    .bind(tenant)
    .fetch_all(db)
    .await?;
    let f = facts(db, tenant).await?;
    let mut out = Vec::new();
    for (code, installed_version, current_version, name, messages) in rows {
        let new_msgs: Vec<LibMsg> = serde_json::from_value(messages).unwrap_or_default();
        let install = install_row(db, tenant, &code).await?;
        let old = install.as_ref().map(origin_messages).unwrap_or_default();
        let changes: Vec<Value> = new_msgs
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                let o = old.get(i);
                let changed = o
                    .map(|o| o.body != n.body || o.subject != n.subject)
                    .unwrap_or(true);
                if changed {
                    json!({
                        "index": i,
                        "kind": n.kind,
                        "when": n.when,
                        "old_subject": o.map(|o| o.subject.clone()).unwrap_or_default(),
                        "new_subject": n.subject,
                        "old_body": o.map(|o| o.body.clone()).unwrap_or_default(),
                        "new_body": n.body,
                    })
                    .into()
                } else {
                    None
                }
            })
            .collect();
        out.push(json!({
            "playbook_code": code,
            "name": name,
            "installed_version": installed_version,
            "current_version": current_version,
            "changes": changes,
            "changes_count": changes.len(),
            "tier_locked": f.plan_rank < playbook_row(db, &code).await?.min_plan_rank,
        }));
    }
    Ok(json!({"updates": out, "count": out.len()}))
}

/// Accept the newer shared version for one installed playbook. A message the account EDITED is
/// kept as it is; only unedited messages take the new wording.
pub async fn accept_update(db: &PgPool, tenant: Uuid, code: &str) -> Result<Value, AppError> {
    let row = playbook_row(db, code).await?;
    let f = facts(db, tenant).await?;
    let Some(install) = install_row(db, tenant, code).await? else {
        return Err(AppError::Validation(format!(
            "{} is not installed in this account.",
            row.name
        )));
    };
    if f.plan_rank < row.min_plan_rank {
        return Err(tier_refusal(&row.name, row.min_plan_rank, &f));
    }
    if row.version <= install.playbook_version {
        return Ok(json!({
            "playbook_code": row.code,
            "applied": 0,
            "kept_edits": 0,
            "note": format!("{} is already at version {}.", row.name, install.playbook_version),
        }));
    }
    let old = origin_messages(&install);
    let new_rendered = render_messages(&row.msgs(), &f.answers);
    let mut applied = 0usize;
    let mut kept: Vec<Value> = Vec::new();
    let mut new_items: Vec<Value> = Vec::new();
    let mut new_origin: Vec<Value> = Vec::new();

    // Pair each new message with the old message of the same kind, in order.
    let kind_counter = |msgs: &[LibMsg], upto: usize, kind: &str| -> usize {
        msgs[..upto].iter().filter(|m| m.kind == kind).count()
    };
    // The campaign's steps split by KIND, each list in install order: a Text message is paired
    // with the Text step, an Email with the Email step — never by the mixed step number.
    let (email_step_ids, text_step_ids): (Vec<Uuid>, Vec<Uuid>) =
        if let Some(cid) = install.campaign_id {
            let rows: Vec<(Uuid, Option<String>)> = sqlx::query_as(
                "SELECT id, purpose FROM email_campaign_steps \
                  WHERE campaign_id = $1 AND tenant_id = $2 ORDER BY step_order",
            )
            .bind(cid)
            .bind(tenant)
            .fetch_all(db)
            .await?;
            let mut email = Vec::new();
            let mut text = Vec::new();
            for (id, purpose) in rows {
                if purpose.as_deref() == Some("Text") {
                    text.push(id);
                } else {
                    email.push(id);
                }
            }
            (email, text)
        } else {
            (Vec::new(), Vec::new())
        };
    let task_ids: Vec<Uuid> = install
        .item_ids
        .get("task_ids")
        .and_then(|v| serde_json::from_value::<Vec<Uuid>>(v.clone()).ok())
        .unwrap_or_default();
    let draft_ids: Vec<Uuid> = install
        .item_ids
        .get("draft_ids")
        .and_then(|v| serde_json::from_value::<Vec<Uuid>>(v.clone()).ok())
        .unwrap_or_default();

    for (i, n) in new_rendered.iter().enumerate() {
        let old_same_kind_idx = kind_counter(&new_rendered, i, &n.kind);
        let o = old
            .iter()
            .enumerate()
            .filter(|(_, m)| m.kind == n.kind)
            .nth(old_same_kind_idx)
            .map(|(_, m)| m.clone());
        new_origin.push(json!({
            "kind": n.kind, "when": n.when, "subject": n.subject, "body": n.body, "delay_days": n.delay_days
        }));
        let Some(o) = o else {
            // A message the account does not have yet: append it to its own item list.
            match n.kind.as_str() {
                "Task" => {
                    let key = format!("library:{}:new{}", row.code, i);
                    let id: Option<Uuid> = sqlx::query_scalar(
                        "INSERT INTO tasks (tenant_id, title, notes, status, priority, source, source_key) \
                         VALUES ($1, $2, $3, 'open', 'normal', 'template', $4) \
                         ON CONFLICT (tenant_id, source_key) WHERE source_key IS NOT NULL DO NOTHING RETURNING id",
                    )
                    .bind(tenant)
                    .bind(truncated(&n.body, 110))
                    .bind(format!("[{}] {}\n\n{}", row.name, n.when, n.body))
                    .bind(&key)
                    .fetch_optional(db)
                    .await?;
                    new_items.push(json!({"kind": "Task", "id": id, "when": n.when}));
                }
                "Draft" => {
                    let id: Uuid = sqlx::query_scalar(
                        "INSERT INTO message_templates (tenant_id, name, channel, subject, body) \
                         VALUES ($1, $2, 'email', $3, $4) RETURNING id",
                    )
                    .bind(tenant)
                    .bind(truncated(&format!("{} — {}", row.name, n.when), 240))
                    .bind(&n.subject)
                    .bind(&n.body)
                    .fetch_one(db)
                    .await?;
                    new_items.push(json!({"kind": "Draft", "id": id, "when": n.when}));
                }
                "Email" | "Text" if !filter::govcon_never_autosends(&row.industry) => {
                    if let Some(cid) = install.campaign_id {
                        let channel = if n.kind == "Text" { "sms" } else { "email" };
                        let order: i32 = sqlx::query_scalar(
                            "SELECT COALESCE(MAX(step_order), 0) + 1 FROM email_campaign_steps \
                              WHERE campaign_id = $1 AND tenant_id = $2",
                        )
                        .bind(cid)
                        .bind(tenant)
                        .fetch_one(db)
                        .await?;
                        let id: Uuid = sqlx::query_scalar(
                            "INSERT INTO email_campaign_steps \
                                (campaign_id, tenant_id, step_order, template_name, subject, body, delay_days, \
                                 purpose, channel, phase, delay_anchor) \
                             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'ladder', 'previous') RETURNING id",
                        )
                        .bind(cid)
                        .bind(tenant)
                        .bind(order)
                        .bind(format!("{} · {}", n.kind, n.when))
                        .bind(&n.subject)
                        .bind(&n.body)
                        .bind(n.delay_days)
                        .bind(&n.kind)
                        .bind(channel)
                        .fetch_one(db)
                        .await?;
                        new_items.push(json!({"kind": n.kind, "id": id, "when": n.when}));
                    }
                }
                _ => {}
            }
            applied += 1;
            continue;
        };
        match n.kind.as_str() {
            "Email" | "Text" => {
                let step_list = if n.kind == "Text" {
                    &text_step_ids
                } else {
                    &email_step_ids
                };
                if let Some(step_id) = step_list.get(old_same_kind_idx) {
                    let current: Option<(Option<String>, String)> = sqlx::query_as(
                        "SELECT subject, body FROM email_campaign_steps WHERE id = $1 AND tenant_id = $2",
                    )
                    .bind(step_id)
                    .bind(tenant)
                    .fetch_optional(db)
                    .await?;
                    if let Some((cur_subject, cur_body)) = current {
                        let unedited = cur_body == o.body
                            && cur_subject.clone().unwrap_or_default() == o.subject;
                        if unedited {
                            sqlx::query(
                                "UPDATE email_campaign_steps SET subject = $2, body = $3 \
                                  WHERE id = $1 AND tenant_id = $4",
                            )
                            .bind(step_id)
                            .bind(&n.subject)
                            .bind(&n.body)
                            .bind(tenant)
                            .execute(db)
                            .await?;
                            applied += 1;
                        } else {
                            kept.push(json!({"kind": n.kind, "when": o.when, "why": "you edited this message"}));
                        }
                    }
                }
            }
            "Task" => {
                if let Some(tid) = task_ids.get(old_same_kind_idx) {
                    let current: Option<String> = sqlx::query_scalar(
                        "SELECT notes FROM tasks WHERE id = $1 AND tenant_id = $2",
                    )
                    .bind(tid)
                    .bind(tenant)
                    .fetch_optional(db)
                    .await?;
                    if let Some(notes) = current {
                        if notes == format!("[{}] {}\n\n{}", row.name, o.when, o.body) {
                            sqlx::query(
                                "UPDATE tasks SET title = $2, notes = $3 WHERE id = $1 AND tenant_id = $4",
                            )
                            .bind(tid)
                            .bind(truncated(&n.body, 110))
                            .bind(format!("[{}] {}\n\n{}", row.name, n.when, n.body))
                            .bind(tenant)
                            .execute(db)
                            .await?;
                            applied += 1;
                        } else {
                            kept.push(json!({"kind": "Task", "when": o.when, "why": "you edited this task"}));
                        }
                    }
                }
            }
            "Draft" => {
                if let Some(did) = draft_ids.get(old_same_kind_idx) {
                    let current: Option<(Option<String>, Option<String>)> = sqlx::query_as(
                        "SELECT subject, body FROM message_templates WHERE id = $1 AND tenant_id = $2",
                    )
                    .bind(did)
                    .bind(tenant)
                    .fetch_optional(db)
                    .await?;
                    if let Some((cur_subject, cur_body)) = current {
                        let unedited = cur_body.unwrap_or_default() == o.body
                            && cur_subject.unwrap_or_default() == o.subject;
                        if unedited {
                            sqlx::query(
                                "UPDATE message_templates SET subject = $2, body = $3, updated_at = now() \
                                  WHERE id = $1 AND tenant_id = $4",
                            )
                            .bind(did)
                            .bind(&n.subject)
                            .bind(&n.body)
                            .bind(tenant)
                            .execute(db)
                            .await?;
                            applied += 1;
                        } else {
                            kept.push(json!({"kind": "Draft", "when": o.when, "why": "you edited this draft"}));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let mut merged_items: Vec<Value> = install
        .item_ids
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    merged_items.extend(new_items.iter().cloned());
    let merged_task_ids: Vec<Uuid> = task_ids
        .iter()
        .copied()
        .chain(
            new_items
                .iter()
                .filter(|it| it.get("kind").and_then(|k| k.as_str()) == Some("Task"))
                .filter_map(|it| {
                    it.get("id")
                        .and_then(|i| i.as_str())
                        .and_then(|s| Uuid::parse_str(s).ok())
                }),
        )
        .collect();
    let merged_draft_ids: Vec<Uuid> = draft_ids
        .iter()
        .copied()
        .chain(
            new_items
                .iter()
                .filter(|it| it.get("kind").and_then(|k| k.as_str()) == Some("Draft"))
                .filter_map(|it| {
                    it.get("id")
                        .and_then(|i| i.as_str())
                        .and_then(|s| Uuid::parse_str(s).ok())
                }),
        )
        .collect();

    sqlx::query(
        "UPDATE library_installs SET playbook_version = $2, origin = $3, item_ids = $4, updated_at = now() \
          WHERE id = $1",
    )
    .bind(install.id)
    .bind(row.version)
    .bind(json!({"messages": new_origin}))
    .bind(json!({"items": merged_items, "task_ids": merged_task_ids, "draft_ids": merged_draft_ids, "campaign_id": install.campaign_id}))
    .execute(db)
    .await?;

    Ok(json!({
        "playbook_code": row.code,
        "version": row.version,
        "applied": applied,
        "kept_edits": kept.len(),
        "kept": kept,
    }))
}

// ── the catalogue as one account sees it ──────────────────────────────────────────────────────

pub struct CatalogFilter {
    pub category: Option<String>,
    pub industry: Option<String>,
    pub goal: Option<String>,
    pub q: Option<String>,
}

#[derive(sqlx::FromRow)]
struct InstallLite {
    playbook_code: String,
    playbook_version: i32,
    activated_at: Option<DateTime<Utc>>,
    placed_by_admin: bool,
}

/// `GET /api/playbook-library/catalog` — every playbook with its category count, lock state and
/// install state, every pack, and this account's own answers.
pub async fn catalog_view(
    db: &PgPool,
    tenant: Uuid,
    filter_in: &CatalogFilter,
) -> Result<Value, AppError> {
    let f = facts(db, tenant).await?;
    let rows = all_playbook_rows(db).await?;
    let installs: Vec<InstallLite> = sqlx::query_as(
        "SELECT playbook_code, playbook_version, activated_at, placed_by_admin \
           FROM library_installs WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_all(db)
    .await?;
    let pack_installs: Vec<String> =
        sqlx::query_scalar("SELECT pack_code FROM library_pack_installs WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_all(db)
            .await?;
    let gate_rows = gates(db).await?;

    // Category counts: the owner category of every playbook, always the full 80.
    let cats: Vec<(String, i32, Value, Value)> = sqlx::query_as(
        "SELECT name, position, industries, hide_general FROM library_categories ORDER BY position, name",
    )
    .fetch_all(db)
    .await?;
    let category_counts: Vec<Value> = cats
        .iter()
        .map(|(name, _, industries, hide_general)| {
            let count = rows.iter().filter(|r| &r.category == name).count();
            let hidden: Vec<String> =
                serde_json::from_value(hide_general.clone()).unwrap_or_default();
            json!({
                "name": name,
                "count": count,
                "industries": industries,
                "hide_general": hidden,
                "no_general": catalog::NO_GENERAL.contains(&name.as_str()),
            })
        })
        .collect();

    // Which categories hide a general playbook (the HIDE_GENERAL map, read from the catalogue rows).
    let mut hidden_general_in: Vec<(String, String)> = cats
        .iter()
        .flat_map(|(name, _, _, hide_general)| {
            let hidden: Vec<String> =
                serde_json::from_value(hide_general.clone()).unwrap_or_default();
            hidden.into_iter().map(move |p| (p, name.clone()))
        })
        .collect();
    // A category that NEVER shows a general playbook (Government contracting — a government contact
    // is never messaged) hides every Any business playbook, not only the named ones.
    for p in &rows {
        if p.category == catalog::GENERAL_CATEGORY {
            for cat in catalog::NO_GENERAL {
                hidden_general_in.push((p.name.clone(), cat.to_string()));
            }
        }
    }

    let ql = filter_in
        .q
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let mut playbooks: Vec<Value> = Vec::new();
    for r in &rows {
        let msgs = r.msgs();
        let texts: Vec<MsgText> = msgs
            .iter()
            .map(|m| MsgText {
                kind: &m.kind,
                subject: &m.subject,
                body: &m.body,
            })
            .collect();
        let hidden_reason: Option<String> = match industry_gate(&r.industry) {
            Some(g) if !gate_confirmed(db, g).await? => Some(format!(
                "{} stays hidden until the legal and privacy review is confirmed.",
                r.name
            )),
            _ => None,
        };
        let locked_reason: Option<String> = if hidden_reason.is_some() {
            hidden_reason.clone()
        } else if f.plan_rank < r.min_plan_rank {
            Some(format!(
                "{} is on {} and up.",
                r.name,
                gate::plan_label(r.min_plan_rank)
            ))
        } else {
            referral_refusal_for(r, &f)
        };
        let inst = installs.iter().find(|i| i.playbook_code == r.code);
        let hidden_in: Vec<&String> = hidden_general_in
            .iter()
            .filter(|(pb_name, _)| pb_name == &r.name)
            .map(|(_, c)| c)
            .collect();
        playbooks.push(json!({
            "code": r.code,
            "name": r.name,
            "industry": r.industry,
            "category": r.category,
            "goal": r.goal,
            "about": r.about,
            "pipeline": r.pipeline,
            "automations": r.presets,
            "stops": r.stops,
            "report": r.report,
            "check_first": r.check_note,
            "format": if r.format.is_empty() { "v5" } else { r.format.as_str() },
            "starts": r.starts,
            "settings": r.settings,
            "messages": msgs.len(),
            "min_plan_rank": r.min_plan_rank,
            "min_plan": gate::plan_label(r.min_plan_rank),
            "locked": locked_reason.is_some(),
            "locked_reason": locked_reason,
            "hidden": hidden_reason.is_some(),
            "hidden_reason": hidden_reason,
            "installed": inst.is_some(),
            "installed_version": inst.map(|i| i.playbook_version),
            "activated": inst.map(|i| i.activated_at.is_some()).unwrap_or(false),
            "placed_by_admin": inst.map(|i| i.placed_by_admin).unwrap_or(false),
            "has_update": inst.map(|i| r.version > i.playbook_version).unwrap_or(false),
            "hidden_general_in": hidden_in,
            "carries_referral_reward": filter::carries_referral_reward(&r.name, &r.presets, &texts),
        }));
    }
    if let Some(c) = filter_in.category.as_deref().filter(|s| !s.is_empty()) {
        playbooks.retain(|p| p["category"] == c);
    }
    if let Some(i) = filter_in.industry.as_deref().filter(|s| !s.is_empty()) {
        playbooks.retain(|p| p["industry"] == i);
    }
    if let Some(g) = filter_in.goal.as_deref().filter(|s| !s.is_empty()) {
        playbooks.retain(|p| p["goal"] == g);
    }
    if !ql.is_empty() {
        playbooks.retain(|p| {
            let hay = format!(
                "{} {} {} {}",
                p["name"].as_str().unwrap_or(""),
                p["about"].as_str().unwrap_or(""),
                p["industry"].as_str().unwrap_or(""),
                p["category"].as_str().unwrap_or("")
            )
            .to_ascii_lowercase();
            hay.contains(&ql)
        });
    }

    let pack_rows: Vec<PackRow> = sqlx::query_as(
        "SELECT code, name, industry, about, trade, hidden_gate, min_plan_rank, includes, version \
           FROM library_packs ORDER BY name",
    )
    .fetch_all(db)
    .await?;
    let packs: Vec<Value> = pack_rows
        .iter()
        .map(|p| {
            let hidden = match p.hidden_gate.as_deref() {
                Some(g) => !gate_rows
                    .iter()
                    .any(|r| r.gate == g && r.confirmed_at.is_some()),
                None => false,
            };
            let locked_reason = if f.plan_rank < p.min_plan_rank {
                Some(format!("{} is on {} and up.", p.name, gate::plan_label(p.min_plan_rank)))
            } else {
                None
            };
            json!({
                "code": p.code,
                "name": p.name,
                "industry": p.industry,
                "about": p.about,
                "trade": p.trade,
                "count": p.includes().len(),
                "includes": p.includes(),
                "hidden": hidden,
                "hidden_reason": if hidden {
                    Some(format!("{} stays hidden until the legal and privacy review is confirmed.", p.name))
                } else { None },
                "locked": locked_reason.is_some(),
                "locked_reason": locked_reason,
                "installed": pack_installs.contains(&p.code),
                "min_plan": gate::plan_label(p.min_plan_rank),
            })
        })
        // A pack behind an unconfirmed release gate is not offered at all (its playbooks are
        // flagged hidden as well); `totals.packs_hidden` says how many are being held back.
        .filter(|p| !p["hidden"].as_bool().unwrap_or(false))
        .collect();
    let packs_hidden = pack_rows
        .iter()
        .filter(|p| {
            p.hidden_gate
                .as_deref()
                .map(|g| {
                    !gate_rows
                        .iter()
                        .any(|r| r.gate == g && r.confirmed_at.is_some())
                })
                .unwrap_or(false)
        })
        .count();

    let missing = missing_answer_labels(&f.answers);
    // The v1 vocabulary beside the v5 catalogue: 7 automation types, 43 fields, 10 rules.
    let automation_types: Vec<Value> = sqlx::query_as::<
        _,
        (
            String,
            String,
            bool,
            String,
            String,
            String,
            String,
            bool,
            String,
            bool,
        ),
    >(
        "SELECT preset_key, name, is_new, starts, sends, stops, cap, counts_toward_cap, \
                automation_group, sending FROM library_automation_types ORDER BY position",
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(
        |(key, name, is_new, starts, sends, stops, cap, counts, grp, sending)| {
            json!({
                "key": key,
                "name": name,
                "new": is_new,
                "starts": starts,
                "sends": sends,
                "stops": stops,
                "cap": cap,
                "counts_toward_cap": counts,
                "group": grp,
                "sending": sending,
            })
        },
    )
    .collect();
    let milestone_fields: Vec<String> =
        sqlx::query_scalar("SELECT name FROM library_fields ORDER BY position")
            .fetch_all(db)
            .await?;
    let milestone_rules: Vec<String> =
        sqlx::query_scalar("SELECT body FROM library_rules ORDER BY position")
            .fetch_all(db)
            .await?;
    let sending = sending_setting(db, tenant).await?;
    Ok(json!({
        "account": {
            "plan_slug": f.plan_slug,
            "plan_name": gate::plan_name(&f.plan_slug),
            "plan_rank": f.plan_rank,
            "industry": f.industry(),
            "answers_complete": missing.is_empty(),
            "missing_answers": missing,
        },
        "answers": f.answers,
        "categories": category_counts,
        "playbooks": playbooks,
        "playbooks_shown": playbooks.len(),
        "packs": packs,
        "gates": gate_rows,
        "automation_types": automation_types,
        "fields": milestone_fields,
        "rules": milestone_rules,
        "sending": {
            "on": sending.sending_on,
            "daily_enroll_cap": sending.daily_enroll_cap,
        },
        "totals": {
            "playbooks": rows.len(),
            "categories": cats.len(),
            "packs": pack_rows.len(),
            "packs_hidden": packs_hidden,
            "automation_types": automation_types.len(),
            "fields": milestone_fields.len(),
            "rules": milestone_rules.len(),
        },
    }))
}

/// `GET .../playbooks/:code` — one playbook: its facts, its messages rendered with THIS account's
/// answers, its install state and every gate that would stop it.
pub async fn playbook_detail(db: &PgPool, tenant: Uuid, code: &str) -> Result<Value, AppError> {
    let row = playbook_row(db, code).await?;
    let f = facts(db, tenant).await?;
    let install = install_row(db, tenant, code).await?;
    let msgs = row.msgs();
    let texts: Vec<MsgText> = msgs
        .iter()
        .map(|m| MsgText {
            kind: &m.kind,
            subject: &m.subject,
            body: &m.body,
        })
        .collect();
    let check = check_confirmed(db, tenant, code).await?;
    let rendered: Vec<Value> = msgs
        .iter()
        .map(|m| {
            json!({
                "id": m.id,
                "kind": m.kind,
                "channel": m.kind,
                "to": m.to,
                "when": m.when,
                "condition": m.condition,
                "delay_minutes": m.delay_minutes,
                "subject": render(&m.subject, &f.answers),
                "body": render(&m.body, &f.answers),
            })
        })
        .collect();
    let hidden_reason: Option<String> = match industry_gate(&row.industry) {
        Some(g) if !gate_confirmed(db, g).await? => Some(format!(
            "{} stays hidden until the legal and privacy review is confirmed.",
            row.name
        )),
        _ => None,
    };
    let locked_reason: Option<String> = if hidden_reason.is_some() {
        hidden_reason.clone()
    } else if f.plan_rank < row.min_plan_rank {
        Some(format!(
            "{} is on {} and up.",
            row.name,
            gate::plan_label(row.min_plan_rank)
        ))
    } else {
        referral_refusal_for(&row, &f)
    };
    // Would it turn on right now? The same blocker function the turn-on door uses.
    let mut blocker: Option<String> = None;
    if let Some(inst) = install.as_ref() {
        if inst.activated_at.is_none() {
            if let Err(e) = turn_on_blockers(db, tenant, &row, inst, &f).await {
                blocker = Some(app_error_sentence(e));
            }
        }
    }
    Ok(json!({
        "code": row.code,
        "name": row.name,
        "industry": row.industry,
        "category": row.category,
        "goal": row.goal,
        "about": row.about,
        "pipeline": row.pipeline,
        "stages": parse_stages(&row.pipeline),
        "automations": row.presets,
        "stops": row.stops,
        "report": row.report,
        "check_first": row.check_note,
        "check_confirmed": check.as_ref().map(|(who, at)| json!({"confirmed_by": who, "confirmed_at": at})),
        "format": if row.format.is_empty() { "v5" } else { row.format.as_str() },
        "starts": row.starts,
        "settings": row.settings,
        "messages": rendered,
        "messages_count": rendered.len(),
        "min_plan": gate::plan_label(row.min_plan_rank),
        "min_plan_rank": row.min_plan_rank,
        "version": row.version,
        "locked": locked_reason.is_some(),
        "locked_reason": locked_reason,
        "hidden": hidden_reason.is_some(),
        "hidden_reason": hidden_reason,
        "carries_referral_reward": filter::carries_referral_reward(&row.name, &row.presets, &texts),
        "installed": install.is_some(),
        "installed_version": install.as_ref().map(|i| i.playbook_version),
        "activated": install.as_ref().map(|i| i.activated_at.is_some()).unwrap_or(false),
        "campaign_id": install.as_ref().and_then(|i| i.campaign_id),
        "placed_by_admin": install.as_ref().map(|i| i.placed_by_admin).unwrap_or(false),
        "turned_on_blocker": blocker,
        "missing_answers": missing_answer_labels(&f.answers),
    }))
}

/// The caller-facing sentence inside an AppError (the same words the HTTP door answers with).
pub fn app_error_sentence(e: AppError) -> String {
    match e {
        AppError::Validation(s)
        | AppError::ForbiddenReason(s)
        | AppError::UpgradeRequired(s)
        | AppError::NotFound(s)
        | AppError::Conflict(s)
        | AppError::Duplicate(s) => s,
        other => other.to_string(),
    }
}

/// `GET .../packs/:code` — the pack and exactly what installing it would add.
pub async fn pack_detail(db: &PgPool, tenant: Uuid, code: &str) -> Result<Value, AppError> {
    let pack = pack_row(db, code).await?;
    let f = facts(db, tenant).await?;
    let confirmed = match pack.hidden_gate.as_deref() {
        Some(g) => gate_confirmed(db, g).await?,
        None => true,
    };
    let hidden = !confirmed;
    let rows = all_playbook_rows(db).await?;
    let mut includes = Vec::new();
    for name in pack.includes() {
        if let Some(r) = rows.iter().find(|r| r.name == name) {
            let inst = install_row(db, tenant, &r.code).await?;
            includes.push(json!({
                "code": r.code,
                "name": r.name,
                "about": r.about,
                "category": r.category,
                "installed": inst.is_some(),
                "messages": r.msgs().len(),
            }));
        }
    }
    Ok(json!({
        "code": pack.code,
        "name": pack.name,
        "industry": pack.industry,
        "about": pack.about,
        "trade": pack.trade,
        "version": pack.version,
        "hidden": hidden,
        "hidden_reason": if hidden {
            Some(format!("{} stays hidden until the legal and privacy review is confirmed.", pack.name))
        } else { None },
        "locked": f.plan_rank < pack.min_plan_rank,
        "locked_reason": if f.plan_rank < pack.min_plan_rank {
            Some(format!("{} is on {} and up.", pack.name, gate::plan_label(pack.min_plan_rank)))
        } else { None },
        "already_installed": sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM library_pack_installs WHERE tenant_id = $1 AND pack_code = $2)",
        ).bind(tenant).bind(&pack.code).fetch_one(db).await?,
        "includes": includes,
        "count": includes.len(),
    }))
}

/// `GET .../report` — this account's own results for its installed playbooks. The RESULTS report is
/// the paid layer: Professional and up.
pub async fn report(db: &PgPool, tenant: Uuid) -> Result<Value, AppError> {
    let f = facts(db, tenant).await?;
    if f.plan_rank < 2 {
        return Err(AppError::UpgradeRequired(format!(
            "The playbook results report is on Professional and up — your account is on {}.",
            gate::plan_name(&f.plan_slug)
        )));
    }
    let rows: Vec<(String, Option<Uuid>, Option<DateTime<Utc>>, String)> = sqlx::query_as(
        "SELECT i.playbook_code, i.campaign_id, i.activated_at, p.name \
           FROM library_installs i JOIN library_playbooks p ON p.code = i.playbook_code \
          WHERE i.tenant_id = $1 ORDER BY p.name",
    )
    .bind(tenant)
    .fetch_all(db)
    .await?;
    let mut out = Vec::new();
    for (code, campaign_id, activated_at, name) in rows {
        let (enrolled, completed, stopped): (i64, i64, i64) = if let Some(cid) = campaign_id {
            sqlx::query_as(
                "SELECT COUNT(*) FILTER (WHERE status = 'active'), \
                        COUNT(*) FILTER (WHERE status = 'completed'), \
                        COUNT(*) FILTER (WHERE status = 'stopped') \
                   FROM email_campaign_enrollments WHERE campaign_id = $1 AND tenant_id = $2",
            )
            .bind(cid)
            .bind(tenant)
            .fetch_one(db)
            .await?
        } else {
            (0, 0, 0)
        };
        out.push(json!({
            "playbook_code": code,
            "name": name,
            "activated": activated_at.is_some(),
            "activated_at": activated_at,
            "running": enrolled,
            "finished": completed,
            "stopped": stopped,
        }));
    }
    Ok(json!({"account": {"plan_name": gate::plan_name(&f.plan_slug)}, "playbooks": out}))
}

/// The accounts a platform admin can install into ("Install into").
pub async fn account_options(db: &PgPool) -> Result<Value, AppError> {
    let rows: Vec<(Uuid, String, String, bool, Option<String>)> = sqlx::query_as(
        "SELECT t.id, t.name, t.slug, COALESCE(t.is_portfolio, false), a.industry \
           FROM tenants t LEFT JOIN library_answers a ON a.tenant_id = t.id \
          WHERE t.is_active IS NOT FALSE ORDER BY COALESCE(t.is_portfolio, false) DESC, t.name",
    )
    .fetch_all(db)
    .await?;
    let out: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, slug, is_portfolio, industry)| {
            json!({
                "account_id": id,
                "name": name,
                "slug": slug,
                "is_portfolio": is_portfolio,
                "industry": industry.unwrap_or_default(),
            })
        })
        .collect();
    Ok(json!({"accounts": out, "count": out.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_v5_catalogue_has_80_playbooks_9_categories_16_packs() {
        assert_eq!(catalog::PLAYBOOKS.len(), 80);
        assert_eq!(catalog::CATEGORIES.len(), 9);
        assert_eq!(catalog::PACKS.len(), 16);
        let mut cats = std::collections::HashSet::new();
        for p in catalog::PLAYBOOKS {
            assert!(
                cats.insert((p.name, p.category)),
                "{} is not in a category",
                p.name
            );
            assert!(
                catalog::category_of(p.category).is_some(),
                "{} names no category",
                p.category
            );
        }
        // Each playbook sits in exactly one category.
        let total: usize = catalog::CATEGORIES
            .iter()
            .map(|c| {
                catalog::PLAYBOOKS
                    .iter()
                    .filter(|p| p.category == c.name)
                    .count()
            })
            .sum();
        assert_eq!(
            total, 80,
            "every playbook is counted in exactly one category"
        );
    }

    #[test]
    fn the_pack_counts_are_the_v5_counts() {
        let want = [
            ("courier", 10),
            ("government-contracting", 7),
            ("home-services", 14),
            ("real-estate", 10),
            ("law-office", 8),
            ("dental-and-medical", 8),
            ("pharmacy", 6),
            ("restaurant", 8),
        ];
        for (code, n) in want {
            let k = catalog::pack(code).unwrap_or_else(|| panic!("pack {code} missing"));
            assert_eq!(k.includes.len(), n, "pack {code}");
        }
        // Every pack include names a real playbook.
        for k in catalog::PACKS {
            for name in k.includes {
                assert!(
                    catalog::playbook_by_name(name).is_some(),
                    "{} names '{name}'",
                    k.name
                );
            }
        }
    }

    #[test]
    fn government_contracting_playbooks_are_tasks_and_drafts_only() {
        for p in catalog::PLAYBOOKS
            .iter()
            .filter(|p| p.industry == "Government contracting")
        {
            let msgs: Vec<MsgText> = p
                .messages
                .iter()
                .map(|m| MsgText {
                    kind: m.kind,
                    subject: m.subject,
                    body: m.body,
                })
                .collect();
            assert!(
                filter::govcon_messages_are_tasks_or_drafts(&msgs),
                "{} sends",
                p.name
            );
        }
    }

    #[test]
    fn the_library_copy_passes_its_own_content_filters() {
        for p in catalog::PLAYBOOKS {
            for m in p.messages {
                assert!(
                    filter::content_issue(p.industry, m.subject, m.body).is_none(),
                    "{} [{}/{}] is refused by its own filter",
                    p.name,
                    m.kind,
                    m.when
                );
            }
        }
    }

    #[test]
    fn health_law_and_pharmacy_packs_wait_behind_the_review_gate() {
        for code in ["law-office", "dental-and-medical", "pharmacy"] {
            assert_eq!(
                catalog::pack(code).and_then(|k| k.hidden_gate),
                Some(catalog::REVIEW_GATE)
            );
        }
        assert_eq!(catalog::pack("courier").and_then(|k| k.hidden_gate), None);
    }

    #[test]
    fn no_restricted_industry_carries_a_referral_reward() {
        for p in catalog::PLAYBOOKS {
            if !filter::referral_blocked_industry(p.industry) {
                continue;
            }
            let msgs: Vec<MsgText> = p
                .messages
                .iter()
                .map(|m| MsgText {
                    kind: m.kind,
                    subject: m.subject,
                    body: m.body,
                })
                .collect();
            assert!(
                !filter::carries_referral_reward(p.name, p.types, &msgs),
                "{} in {} carries a referral reward",
                p.name,
                p.industry
            );
        }
    }

    #[test]
    fn answers_are_filled_into_every_message_with_no_field_names_left() {
        let a = Answers {
            business: "Acme Courier".into(),
            service: "same-day delivery".into(),
            link: "https://acme.test/book".into(),
            sender: "Dana".into(),
            industry: "Courier".into(),
        };
        for p in catalog::PLAYBOOKS {
            for m in p.messages {
                let s = render(m.subject, &a);
                let b = render(m.body, &a);
                for field in ["business", "service", "link", "sender"] {
                    assert!(
                        !s.contains(&format!("{{{field}}}")),
                        "{} subject keeps {{{field}}}",
                        p.name
                    );
                    assert!(
                        !b.contains(&format!("{{{field}}}")),
                        "{} body keeps {{{field}}}",
                        p.name
                    );
                }
                assert!(
                    !b.contains("[First name]"),
                    "{} keeps the raw [First name]",
                    p.name
                );
            }
        }
        // A missing answer is visible and blocks: the placeholder names the field.
        let empty = Answers::default();
        let b = render("Hi, this is {sender} at {business}", &empty);
        assert!(b.contains("[business missing]") && b.contains("[sender missing]"));
        assert_eq!(placeholder_label(&b), Some("Business name"));
        assert_eq!(missing_answer_labels(&empty).len(), 4);
        assert!(missing_answer_labels(&a).is_empty());
    }

    #[test]
    fn a_stage_list_parses_and_a_sentence_does_not() {
        assert_eq!(
            parse_stages("New, Contacted, Booked, Lost").unwrap().len(),
            4
        );
        assert!(parse_stages("Uses the current pipeline").is_none());
        assert!(parse_stages("Starts when a job is marked done").is_none());
    }

    #[test]
    fn general_playbooks_are_hidden_where_the_map_says() {
        let health = catalog::category_of("Health").unwrap();
        assert!(health.hide_general.contains(&"Reviews and referrals"));
        let prof = catalog::category_of("Professional services").unwrap();
        assert!(prof.hide_general.contains(&"Reviews and referrals"));
        let rest = catalog::category_of("Restaurants").unwrap();
        assert!(rest.hide_general.contains(&"New lead to booked"));
        assert!(catalog::NO_GENERAL.contains(&"Government contracting"));
    }
}
