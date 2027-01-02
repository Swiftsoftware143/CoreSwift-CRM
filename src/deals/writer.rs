//! The ONE deal writer.
//!
//! Both doors into the deal record — the console (`/api/deals`) and an outside system
//! (`POST /api/external/deals`) — call [`upsert`]. One insert path is what makes
//! "one external reference = one deal" true rather than hoped for: the second door cannot
//! invent its own dedupe rule because it has no SQL of its own.
//!
//! ## The dedupe rule (David's acceptance, 2026-11-20)
//! `(tenant_id, external_ref)` is unique (partial index `uq_opportunities_tenant_external_ref`).
//! A push carrying an `external_ref` the workspace already holds UPDATES that deal and answers
//! `created: false`. A push with an unknown ref INSERTs and answers `created: true`. The index
//! makes the rule hold even for two pushes that race: the loser's insert is refused by Postgres,
//! never by application timing.
//!
//! ## What a push may not do
//! `tenant_id` in the body is ignored: the tenant comes from the credential (the API key's hash,
//! or the session's `aid`). Every referenced row (pipeline, stage, contact, company, owner) is
//! re-checked against the caller's tenant, and a foreign id answers 404 rather than 403 so the
//! refusal never confirms another workspace's row exists.

use chrono::{DateTime, Utc};
use serde_json::{json, Map, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::models::{DealUpsert, UpsertOutcome};
use crate::errors::AppError;
use crate::pipelines::opportunity::{opp_cols, OpportunityFull};
use crate::AppState;

/// Who made this write, for the timeline. `label` is what a human reads in the deal's activity
/// list ("xride-dispatch (API key q7f2)", "Ada (console)", "system").
pub struct Actor<'a> {
    pub user_id: Option<Uuid>,
    pub label: &'a str,
}

impl<'a> Actor<'a> {
    pub fn system(label: &'a str) -> Self {
        Self {
            user_id: None,
            label,
        }
    }
}

fn blank(s: &Option<String>) -> Option<String> {
    s.as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

// ── public helpers for the console handlers (they reuse ONE writer, not a second one) ────────

pub fn blank_pub(s: &Option<String>) -> Option<String> {
    blank(s)
}

pub fn status_flags_pub(status: Option<&str>) -> Result<Option<(bool, bool)>, AppError> {
    status_flags(status)
}

pub fn normalize_field_key_pub(raw: &str) -> String {
    normalize_field_key(raw)
}

pub async fn find_or_create_contact(
    state: &AppState,
    tenant: Uuid,
    email: &str,
    name: Option<&str>,
    phone: Option<&str>,
) -> Result<Option<Uuid>, AppError> {
    resolve_contact(state, tenant, None, Some(email), name, phone, None).await
}

pub async fn write_custom_fields_pub(
    state: &AppState,
    tenant: Uuid,
    deal_id: Uuid,
    fields: &Map<String, Value>,
) -> Result<Vec<String>, AppError> {
    write_custom_fields(state, tenant, deal_id, fields, "console").await
}

pub async fn set_collaborators_pub(
    state: &AppState,
    tenant: Uuid,
    deal_id: Uuid,
    ids: &[Uuid],
) -> Result<usize, AppError> {
    set_collaborators(state, tenant, deal_id, ids).await
}

/// The workspace's own currency (`tenants.settings.default_currency`), or the STANDING DEFAULT
/// (USD) when the workspace has never stated one.
///
/// David's ruling, 2026-11-20 (kanban t_4e220c20): the US dollar is the standing default currency
/// — a stated rule, not a guess — so a workspace that has not chosen one is not a workspace with
/// an unknown currency, it is a dollar workspace. Deals may still be priced in any ISO 4217
/// currency per deal; this only decides what an unstated amount means.
pub async fn workspace_default_currency(db: &PgPool, tenant_id: Uuid) -> Result<String, AppError> {
    Ok(super::fx::workspace_currencies(db, tenant_id).await?.0)
}

/// Resolve the deal's currency: what the caller said → what the deal already held → what the
/// workspace chose → the standing default (USD). A code that is not a real ISO 4217 currency is
/// refused here, not stored and discovered later as an unconvertible row.
fn normalize_currency(raw: Option<&str>) -> Result<Option<String>, AppError> {
    match raw.map(str::trim).filter(|c| !c.is_empty()) {
        None => Ok(None),
        Some(c) => super::fx::normalize_iso(c).map(Some),
    }
}

/// Append one line to the deal's activity timeline and stamp the deal as touched.
pub async fn touch(
    db: &PgPool,
    tenant_id: Uuid,
    deal_id: Uuid,
    kind: &str,
    body: Option<&str>,
    actor: &Actor<'_>,
    metadata: Value,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO deal_activities (tenant_id, opportunity_id, kind, body, actor_id, actor_label, metadata)
         VALUES ($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(tenant_id)
    .bind(deal_id)
    .bind(kind)
    .bind(body)
    .bind(actor.user_id)
    .bind(actor.label)
    .bind(metadata)
    .execute(db)
    .await?;
    sqlx::query(
        "UPDATE opportunities SET last_activity_at = NOW() WHERE id = $1 AND tenant_id = $2",
    )
    .bind(deal_id)
    .bind(tenant_id)
    .execute(db)
    .await?;
    Ok(())
}

/// Find (or create) the workspace's default pipeline and make sure it has stages.
///
/// `pub(crate)` so the SIGNUP door can call it: a workspace that has just been created should
/// open on a usable Deals board, not on an empty screen that asks the customer to invent a sales
/// process before they can record one deal (measured 2026-12-04: a 2026-10-13 signup held zero
/// pipelines, and the guide's own "every new tenant gets a Sales Pipeline" callout was false for
/// every workspace created after the 019 seed migration).
///
/// A brand-new workspace must be able to accept its first API push without a human pressing
/// "New Pipeline" first — otherwise the outside system's very first quote fails, which is the
/// worst possible moment to teach somebody about pipelines.
pub(crate) async fn ensure_pipeline(
    state: &AppState,
    tenant_id: Uuid,
    wanted_id: Option<Uuid>,
    wanted_name: Option<&str>,
) -> Result<(Uuid, bool), AppError> {
    if let Some(pid) = wanted_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pipelines WHERE id = $1 AND tenant_id = $2)",
        )
        .bind(pid)
        .bind(tenant_id)
        .fetch_one(&state.db)
        .await?;
        if !ok {
            return Err(AppError::NotFound(format!("Pipeline {pid} not found")));
        }
        ensure_default_stages(state, tenant_id, pid).await?;
        return Ok((pid, false));
    }

    if let Some(name) = wanted_name {
        let found: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM pipelines WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
        )
        .bind(tenant_id)
        .bind(name)
        .fetch_optional(&state.db)
        .await?;
        if let Some(pid) = found {
            ensure_default_stages(state, tenant_id, pid).await?;
            return Ok((pid, false));
        }
        let pid = create_pipeline(state, tenant_id, name).await?;
        return Ok((pid, true));
    }

    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM pipelines WHERE tenant_id = $1 AND is_active
          ORDER BY is_default DESC, created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?;
    match existing {
        Some(pid) => {
            ensure_default_stages(state, tenant_id, pid).await?;
            Ok((pid, false))
        }
        None => {
            let pid = create_pipeline(state, tenant_id, "Sales Pipeline").await?;
            Ok((pid, true))
        }
    }
}

async fn create_pipeline(state: &AppState, tenant_id: Uuid, name: &str) -> Result<Uuid, AppError> {
    let pid = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO pipelines (id, tenant_id, name, description, is_default, is_active, created_at, updated_at)
         VALUES ($1,$2,$3,'Created automatically so deals have somewhere to live.',true,true,NOW(),NOW())",
    )
    .bind(pid)
    .bind(tenant_id)
    .bind(name)
    .execute(&state.db)
    .await?;
    ensure_default_stages(state, tenant_id, pid).await?;
    Ok(pid)
}

/// Every pipeline in every industry needs the same four open stages plus a closed pair; the
/// workspace renames them afterwards. Inserted only when the pipeline has NONE, so a pipeline a
/// human already shaped is never touched.
///
/// `pub(crate)` so the console's own create door (`POST /api/pipelines`) seeds the SAME starter
/// stages the API-push and first-deal paths already seed — before 2026-12-04 a human-created
/// pipeline came back with no stages at all, so its board had no columns to drop a deal into
/// while the very same pipeline seeded them the moment any deal touched it.
pub(crate) async fn ensure_default_stages(
    state: &AppState,
    tenant_id: Uuid,
    pipeline_id: Uuid,
) -> Result<(), AppError> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pipeline_stages WHERE pipeline_id = $1")
        .bind(pipeline_id)
        .fetch_one(&state.db)
        .await?;
    if n > 0 {
        return Ok(());
    }
    for (name, position, probability, won, lost) in [
        ("Lead", 0, 10, false, false),
        ("Qualified", 1, 30, false, false),
        // kanban t_6adfc57b (Card 4 QUOTES): a new pipeline starts with a "Quoted" stage between
        // Qualified and Proposal. An existing pipeline is never reshaped here — the console's
        // "Add Quoted stage" button adds it to one of those on request.
        ("Quoted", 2, 50, false, false),
        ("Proposal", 3, 60, false, false),
        ("Negotiation", 4, 80, false, false),
        ("Won", 5, 100, true, false),
        ("Lost", 6, 0, false, true),
    ] {
        sqlx::query(
            "INSERT INTO pipeline_stages (id, pipeline_id, name, color, position, is_won, is_lost, probability, created_at, updated_at)
             VALUES ($1,$2,$3,'#6366f1',$4,$5,$6,$7,NOW(),NOW())",
        )
        .bind(Uuid::new_v4())
        .bind(pipeline_id)
        .bind(name)
        .bind(position)
        .bind(won)
        .bind(lost)
        .bind(probability)
        .execute(&state.db)
        .await?;
    }
    let _ = tenant_id;
    Ok(())
}

async fn resolve_stage(
    state: &AppState,
    pipeline_id: Uuid,
    stage_id: Option<Uuid>,
    stage_name: Option<&str>,
) -> Result<Option<Uuid>, AppError> {
    if let Some(sid) = stage_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pipeline_stages WHERE id = $1 AND pipeline_id = $2)",
        )
        .bind(sid)
        .bind(pipeline_id)
        .fetch_one(&state.db)
        .await?;
        if !ok {
            return Err(AppError::Validation(format!(
                "stage_id {sid} does not belong to pipeline {pipeline_id}"
            )));
        }
        return Ok(Some(sid));
    }
    if let Some(name) = stage_name {
        let found: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM pipeline_stages WHERE pipeline_id = $1 AND lower(name) = lower($2)
              ORDER BY position LIMIT 1",
        )
        .bind(pipeline_id)
        .bind(name)
        .fetch_optional(&state.db)
        .await?;
        return match found {
            Some(sid) => Ok(Some(sid)),
            None => Err(AppError::Validation(format!(
                "stage \"{name}\" does not exist on this pipeline"
            ))),
        };
    }
    Ok(None)
}

async fn first_stage(db: &PgPool, pipeline_id: Uuid) -> Result<Uuid, AppError> {
    sqlx::query_scalar(
        "SELECT id FROM pipeline_stages WHERE pipeline_id = $1 ORDER BY position, name LIMIT 1",
    )
    .bind(pipeline_id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::BadRequest("this pipeline has no stages".to_string()))
}

/// The employer a contact ALREADY belongs to, tenant-scoped. `None` when the person names no
/// company (or the id is another workspace's), so a deal is never invented a company it cannot see.
pub async fn company_of_contact(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<Option<Uuid>, AppError> {
    Ok(sqlx::query_scalar::<_, Uuid>(
        "SELECT company_id FROM contacts
          WHERE id = $1 AND tenant_id = $2 AND company_id IS NOT NULL",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?)
}

/// Find-or-create a contact by email. Email is the only field on `contacts` with a uniqueness
/// guard (`(tenant_id, email)` where email is not null), so it is the only safe dedupe key —
/// matching on a name would mint a duplicate per deal.
async fn resolve_contact(
    state: &AppState,
    tenant_id: Uuid,
    contact_id: Option<Uuid>,
    email: Option<&str>,
    name: Option<&str>,
    phone: Option<&str>,
    company_id: Option<Uuid>,
) -> Result<Option<Uuid>, AppError> {
    // THE DEAL'S COMPANY IS THE PERSON'S EMPLOYER (measured live 2026-12-08): this door used to
    // insert the contact with no employer at all, so a person first known through a deal was
    // missing from that company's own page (the pane lists `contacts.company_id`). Resolve the
    // couple through the tenant-scoped reader the other write doors use, so a foreign uuid simply
    // does not match and nothing is stored.
    let deal_company: Option<(Uuid, String)> = match company_id {
        Some(cid) => crate::contacts::company_name_of_tenant(&state.db, cid, tenant_id)
            .await?
            .map(|n| (cid, n)),
        None => None,
    };
    if let Some(id) = contact_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM contacts WHERE id = $1 AND tenant_id = $2)",
        )
        .bind(id)
        .bind(tenant_id)
        .fetch_one(&state.db)
        .await?;
        if !ok {
            return Err(AppError::NotFound(format!("Contact {id} not found")));
        }
        return Ok(Some(id));
    }
    let Some(email) = email.map(str::trim).filter(|e| !e.is_empty()) else {
        return Ok(None);
    };
    if let Some(id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(email)
    .fetch_optional(&state.db)
    .await?
    {
        // An existing person the deal just named: fill ONLY what is empty, so a link the workspace
        // already had is never re-pointed by a deal.
        if let Some((cid, cname)) = deal_company.as_ref() {
            sqlx::query(
                "UPDATE contacts SET
                    company_id = COALESCE(company_id, $3),
                    company    = COALESCE(NULLIF(btrim(company), ''), $4),
                    updated_at = NOW()
                  WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tenant_id)
            .bind(*cid)
            .bind(cname)
            .execute(&state.db)
            .await?;
        }
        return Ok(Some(id));
    }
    let (first, last) = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => match n.split_once(' ') {
            Some((f, l)) => (f.to_string(), l.to_string()),
            None => (n.to_string(), String::new()),
        },
        None => (email.to_string(), String::new()),
    };
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO contacts (id, tenant_id, first_name, last_name, email, phone, company, company_id, source, created_at, updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,NULL,NOW(),NOW())
         ON CONFLICT (tenant_id, email) WHERE email IS NOT NULL DO NOTHING",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(&first)
    .bind(&last)
    .bind(email)
    .bind(phone)
    .bind(deal_company.as_ref().map(|(_, n)| n))
    .bind(deal_company.as_ref().map(|(c, _)| *c))
    .execute(&state.db)
    .await?;
    let contact_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(email)
    .fetch_one(&state.db)
    .await?;
    // The source vocabulary has ONE spelling (kanban t_7da77ddf): the column used to hold the
    // free-text `deal`. A contact a deal brought into existence came from wherever the deal did,
    // and with no channel named it is `Manual`.
    crate::contacts::source::record(&state.db, tenant_id, contact_id, "Manual").await?;
    Ok(Some(contact_id))
}

async fn resolve_company(
    state: &AppState,
    tenant_id: Uuid,
    company_id: Option<Uuid>,
    company_name: Option<&str>,
) -> Result<Option<Uuid>, AppError> {
    if let Some(id) = company_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM companies WHERE id = $1 AND tenant_id = $2)",
        )
        .bind(id)
        .bind(tenant_id)
        .fetch_one(&state.db)
        .await?;
        if !ok {
            return Err(AppError::NotFound(format!("Company {id} not found")));
        }
        return Ok(Some(id));
    }
    let Some(name) = company_name.map(str::trim).filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    if let Some(id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM companies WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(name)
    .fetch_optional(&state.db)
    .await?
    {
        return Ok(Some(id));
    }
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO companies (id, tenant_id, name, created_at, updated_at) VALUES ($1,$2,$3,NOW(),NOW())",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(name)
    .execute(&state.db)
    .await?;
    Ok(Some(id))
}

async fn resolve_owner(
    state: &AppState,
    tenant_id: Uuid,
    owner_id: Option<Uuid>,
    owner_email: Option<&str>,
) -> Result<Option<Uuid>, AppError> {
    if let Some(id) = owner_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM users WHERE id = $1 AND tenant_id = $2)",
        )
        .bind(id)
        .bind(tenant_id)
        .fetch_one(&state.db)
        .await?;
        if !ok {
            return Err(AppError::NotFound(format!("User {id} not found")));
        }
        return Ok(Some(id));
    }
    if let Some(email) = owner_email.map(str::trim).filter(|e| !e.is_empty()) {
        let id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM users WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
        )
        .bind(tenant_id)
        .bind(email)
        .fetch_optional(&state.db)
        .await?;
        return match id {
            Some(id) => Ok(Some(id)),
            None => Err(AppError::Validation(format!(
                "owner_email \"{email}\" is not a user in this account"
            ))),
        };
    }
    Ok(None)
}

fn normalize_field_key(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == ' ' || ch == '-' || ch == '_') && !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "field".to_string()
    } else {
        trimmed
    }
}

fn infer_type(v: &Value) -> &'static str {
    match v {
        // A money custom field is an AMOUNT PLUS A CURRENCY CODE (David, 2026-11-20), so an object
        // that carries `amount` is typed `money` and gets the same stored-rate treatment as the
        // deal's own value. A bare number on a field that is already `money` stays money.
        Value::Object(o) if o.get("amount").is_some() => "money",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::String(s) => {
            if s.len() == 10
                && s.as_bytes().get(4) == Some(&b'-')
                && s.as_bytes().get(7) == Some(&b'-')
            {
                "date"
            } else if s.starts_with("http://") || s.starts_with("https://") {
                "url"
            } else {
                "text"
            }
        }
        _ => "text",
    }
}

/// The amount and currency a money custom field carries. Accepts
/// `{"amount": 1200, "currency": "EUR"}`, a bare number (currency = the deal's own), or the
/// display shape `{"value": "1200.00 EUR"}` a form round-trips.
fn parse_money(val: &Value) -> Result<Option<(f64, Option<String>)>, AppError> {
    match val {
        Value::Number(n) => n
            .as_f64()
            .filter(|f| f.is_finite())
            .map(|f| Some((f, None)))
            .ok_or_else(|| AppError::Validation("money amount is not a finite number".to_string())),
        Value::Object(o) => {
            let amount = match o.get("amount") {
                Some(Value::Number(n)) => n.as_f64(),
                Some(Value::String(s)) => s.trim().replace(',', "").parse::<f64>().ok(),
                _ => None,
            };
            let Some(amount) = amount.filter(|a| a.is_finite()) else {
                return Err(AppError::Validation(
                    "a money custom field needs a numeric `amount`".to_string(),
                ));
            };
            let currency = o
                .get("currency")
                .and_then(|c| c.as_str())
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(|c| super::fx::normalize_iso(c))
                .transpose()?;
            Ok(Some((amount, currency)))
        }
        Value::String(s) => {
            let raw = s.trim();
            if raw.is_empty() {
                return Ok(None);
            }
            // "1200.00 EUR" — the display text the form shows.
            let mut parts = raw.split_whitespace();
            let amount = parts.next().unwrap_or("").replace(',', "").parse::<f64>();
            let code = parts
                .next()
                .map(|c| super::fx::normalize_iso(c))
                .transpose()?;
            match amount {
                Ok(a) if a.is_finite() => Ok(Some((a, code))),
                _ => Err(AppError::Validation(format!(
                    "\"{raw}\" is not a money value — send amount and currency"
                ))),
            }
        }
        _ => Ok(None),
    }
}

/// Resolve a money amount into the three stored facts a report needs: the amount, its currency,
/// and the rate+date that convert it into the workspace's reporting currency. Same contract as the
/// deal's own value — the same order (caller → the deal's own currency → the workspace default →
/// the standing default, USD), no guessed RATE.
async fn price_money(
    state: &AppState,
    tenant_id: Uuid,
    deal_id: Uuid,
    amount: f64,
    currency: Option<String>,
) -> Result<(f64, String, f64, chrono::DateTime<Utc>, String), AppError> {
    let (deal_currency, reporting_currency) = {
        let deal_cur: Option<String> = sqlx::query_scalar(
            "SELECT currency FROM opportunities WHERE id = $1 AND tenant_id = $2",
        )
        .bind(deal_id)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await?
        .flatten();
        let (default_cur, rep) = super::fx::workspace_currencies(&state.db, tenant_id).await?;
        (
            deal_cur
                .filter(|c| !c.trim().is_empty())
                .unwrap_or(default_cur),
            rep,
        )
    };
    let currency = currency.unwrap_or(deal_currency);
    let (rate, day) = super::fx::rate_between(&state.db, &currency, &reporting_currency, None)
        .await?
        .ok_or_else(|| {
            AppError::Validation(format!(
                "no exchange rate for {currency} into {reporting_currency}: refresh the rate table under \
                 Deals → Settings"
            ))
        })?;
    let when = day.and_hms_opt(0, 0, 0).unwrap_or_default().and_utc();
    Ok((amount, currency, rate, when, reporting_currency))
}

fn scalar_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

/// Write the caller's custom data points, auto-provisioning a definition the first time a key is
/// seen. This is how the industry layer arrives: Xride Dispatch sends `service_level`,
/// `pickup_city`, … and the workspace gets those fields without anyone opening an admin screen.
///
/// A field typed `money` is stored as an amount + its own currency + the same stored rate/date the
/// deal itself carries, so it obeys "every money value is an amount plus a currency code".
async fn write_custom_fields(
    state: &AppState,
    tenant_id: Uuid,
    deal_id: Uuid,
    fields: &Map<String, Value>,
    source_app: &str,
) -> Result<Vec<String>, AppError> {
    let mut written = Vec::new();
    for (raw_key, val) in fields.iter() {
        let key = normalize_field_key(raw_key);
        let label = raw_key.trim().to_string();
        let field_type = infer_type(val);
        let (field_id, stored_type): (Uuid, String) = sqlx::query_as(
            "INSERT INTO deal_custom_fields (tenant_id, key, label, field_type, source_app)
             VALUES ($1,$2,$3,$4,$5)
             ON CONFLICT (tenant_id, key) DO UPDATE SET updated_at = NOW()
             RETURNING id, field_type",
        )
        .bind(tenant_id)
        .bind(&key)
        .bind(&label)
        .bind(field_type)
        .bind(source_app)
        .fetch_one(&state.db)
        .await?;

        // The definition wins over the inferred type: a field the workspace already typed `money`
        // stays money even when this push sent a bare number.
        if stored_type == "money" {
            match parse_money(val)? {
                Some((amount, currency)) => {
                    let (amount, currency, rate, when, reporting) =
                        price_money(state, tenant_id, deal_id, amount, currency).await?;
                    let text = format!("{amount:.2} {currency}");
                    sqlx::query(
                        "INSERT INTO deal_field_values
                             (opportunity_id, field_id, value, money_amount, money_currency,
                              money_exchange_rate, money_rate_date, money_reporting_currency)
                         VALUES ($1,$2,$3,$4::numeric,$5,$6::numeric,$7,$8)
                         ON CONFLICT (opportunity_id, field_id) DO UPDATE
                            SET value = EXCLUDED.value,
                                money_amount = EXCLUDED.money_amount,
                                money_currency = EXCLUDED.money_currency,
                                money_exchange_rate = EXCLUDED.money_exchange_rate,
                                money_rate_date = EXCLUDED.money_rate_date,
                                money_reporting_currency = EXCLUDED.money_reporting_currency,
                                updated_at = NOW()",
                    )
                    .bind(deal_id)
                    .bind(field_id)
                    .bind(&text)
                    .bind(amount)
                    .bind(&currency)
                    .bind(rate)
                    .bind(when)
                    .bind(&reporting)
                    .execute(&state.db)
                    .await?;
                    written.push(format!("{key}={text}"));
                }
                None => {
                    sqlx::query(
                        "DELETE FROM deal_field_values WHERE opportunity_id = $1 AND field_id = $2",
                    )
                    .bind(deal_id)
                    .bind(field_id)
                    .execute(&state.db)
                    .await?;
                    written.push(format!("{key} cleared"));
                }
            }
            continue;
        }

        let Some(text) = scalar_to_string(val) else {
            sqlx::query(
                "DELETE FROM deal_field_values WHERE opportunity_id = $1 AND field_id = $2",
            )
            .bind(deal_id)
            .bind(field_id)
            .execute(&state.db)
            .await?;
            written.push(format!("{key} cleared"));
            continue;
        };
        sqlx::query(
            "INSERT INTO deal_field_values (opportunity_id, field_id, value)
             VALUES ($1,$2,$3)
             ON CONFLICT (opportunity_id, field_id)
             DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
        )
        .bind(deal_id)
        .bind(field_id)
        .bind(&text)
        .execute(&state.db)
        .await?;
        written.push(format!("{key}={text}"));
    }
    Ok(written)
}

async fn set_collaborators(
    state: &AppState,
    tenant_id: Uuid,
    deal_id: Uuid,
    user_ids: &[Uuid],
) -> Result<usize, AppError> {
    for uid in user_ids {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM users WHERE id = $1 AND tenant_id = $2)",
        )
        .bind(uid)
        .bind(tenant_id)
        .fetch_one(&state.db)
        .await?;
        if !ok {
            return Err(AppError::NotFound(format!("User {uid} not found")));
        }
    }
    let keep: Vec<Uuid> = user_ids.to_vec();
    sqlx::query(
        "DELETE FROM deal_collaborators WHERE opportunity_id = $1 AND tenant_id = $2
           AND NOT (user_id = ANY($3))",
    )
    .bind(deal_id)
    .bind(tenant_id)
    .bind(&keep)
    .execute(&state.db)
    .await?;
    for uid in &keep {
        sqlx::query(
            "INSERT INTO deal_collaborators (tenant_id, opportunity_id, user_id)
             VALUES ($1,$2,$3) ON CONFLICT (opportunity_id, user_id) DO NOTHING",
        )
        .bind(tenant_id)
        .bind(deal_id)
        .bind(uid)
        .execute(&state.db)
        .await?;
    }
    Ok(keep.len())
}

/// Move a deal to a stage, keeping the flags, the probability default, the stage clock, the
/// history row, the timeline line and the stage hooks in agreement.
pub async fn move_stage(
    state: &AppState,
    tenant_id: Uuid,
    deal_id: Uuid,
    stage_id: Uuid,
    actor: &Actor<'_>,
) -> Result<(OpportunityFull, bool), AppError> {
    let deal: OpportunityFull = sqlx::query_as(&*concat!(
        "SELECT ",
        opp_cols!(),
        " FROM opportunities WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(deal_id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound(format!("Deal {deal_id} not found")))?;

    let stage: crate::pipelines::models::PipelineStage =
        sqlx::query_as("SELECT * FROM pipeline_stages WHERE id = $1 AND pipeline_id = $2")
            .bind(stage_id)
            .bind(deal.pipeline_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or(AppError::NotFound(format!(
                "Stage {stage_id} not found on this deal's pipeline"
            )))?;

    if stage.id == deal.stage_id {
        return Ok((deal, false));
    }

    // ── A WON DEAL MUST NAME A PERSON (kanban t_939b2e68) ────────────────────────────────────────
    // Second door, same rule: the API/agent writer can move a deal to a won stage too, and a win with
    // nobody on it records money that no lifetime figure can count. One sentence, written once
    // (`sales_linkage::deal_refusal`), so every door refuses in the same words.
    if stage.is_won && deal.contact_id.is_none() {
        return Err(AppError::Validation(crate::sales_linkage::deal_refusal(
            &deal.name,
        )));
    }

    let probability = stage.probability.unwrap_or(deal.probability.unwrap_or(0));
    let moved: OpportunityFull = sqlx::query_as(&*concat!(
        "UPDATE opportunities
            SET stage_id = $3, is_won = $4, is_lost = $5, probability = $6,
                stage_entered_at = NOW(), updated_at = NOW(), last_activity_at = NOW()
          WHERE id = $1 AND tenant_id = $2 RETURNING ",
        opp_cols!()
    ))
    .bind(deal_id)
    .bind(tenant_id)
    .bind(stage.id)
    .bind(stage.is_won)
    .bind(stage.is_lost)
    .bind(probability)
    .fetch_one(&state.db)
    .await?;

    // ── A WON DEAL FEEDS THE LEDGER ON EVERY DOOR (kanban t_939b2e68) ────────────────────────────
    // The pipeline board called the ledger writer; this API/agent writer did not, so a deal won
    // through it counted toward nobody's lifetime value. Idempotent on (tenant, source, external_ref),
    // so a deal won twice still counts once.
    if stage.is_won {
        crate::products::record_deal_purchase_logged(&state.db, tenant_id, deal_id).await;
    }

    // FIRST PAID DEAL → HOT (kanban t_6eb0d9fc): when a contact's FIRST deal reaches the paid/won
    // state (a stage flagged `is_won`), apply `hot` and drop `warm` in that write. Gated on
    // the not-won → won transition so re-saving a closed deal changes nothing; the helper counts
    // the contact's won deals, so a SECOND won deal leaves the contact as it is.
    if stage.is_won && !deal.is_won {
        if let Err(e) =
            crate::tags::temperature::promote_on_first_won_deal(&state.db, tenant_id, deal_id).await
        {
            tracing::warn!(deal = %deal_id, error = %e,
                "the contact's first won deal could not promote it to hot");
        }
    }

    sqlx::query(
        "INSERT INTO opportunity_stage_history (id, opportunity_id, from_stage_id, to_stage_id, moved_by)
         VALUES ($1,$2,$3,$4,$5)",
    )
    .bind(Uuid::new_v4())
    .bind(deal_id)
    .bind(deal.stage_id)
    .bind(stage.id)
    .bind(actor.user_id)
    .execute(&state.db)
    .await?;

    let move_body = format!("Moved to {}", stage.name);
    touch(
        &state.db,
        tenant_id,
        deal_id,
        "stage",
        Some(move_body.as_str()),
        actor,
        json!({"from_stage_id": deal.stage_id, "to_stage_id": stage.id}),
    )
    .await?;

    fire_stage_hooks(state, tenant_id, deal_id, stage.id, actor).await;
    Ok((moved, true))
}

/// Run whatever the workspace configured for entering this stage, then the automation rules.
///
/// Two mechanisms, one trigger point:
///   * `deal_stage_automations` — the explicit per-stage hook a human sets in the deal tab
///     ('tag' applies a tag to the deal, 'workflow' opts the stage into the automation engine);
///   * the automation rules engine — `StageChanged` rules. The label has existed since the
///     engine shipped but NOTHING emitted it (measured 2026-11-20), so the rules were decorative.
///     They now fire when the stage carries a 'workflow' hook — the opt-in that keeps a stage
///     with no hooks from running somebody's old rules by surprise.
async fn fire_stage_hooks(
    state: &AppState,
    tenant_id: Uuid,
    deal_id: Uuid,
    stage_id: Uuid,
    actor: &Actor<'_>,
) {
    // ── A WON STAGE ASKS FOR A REVIEW (kanban t_a43781bc) ──────────────────────────────────────
    // Every stage move in this module funnels through here (console edit, status change, outside
    // push), so the deal-won trigger lives here instead of at three doors. It reads the STAGE's own
    // is_won flag — the fact the board shows — and the enrolment writer refuses a second row, so a
    // replayed win or a hook that runs twice selects nobody new.
    let stage_is_won: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pipeline_stages WHERE id = $1 AND is_won)",
    )
    .bind(stage_id)
    .fetch_one(&state.db)
    .await
    .unwrap_or(false);
    if stage_is_won {
        // PURCHASE = deal won (kanban t_1f2acf89): stop the contact's sales follow-ups FIRST, then
        // fire the win hooks / after-sale flows the stage move starts.
        let won_contact: Option<Uuid> = sqlx::query_scalar(
            "SELECT contact_id FROM opportunities WHERE id = $1 AND tenant_id = $2",
        )
        .bind(deal_id)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten();
        if let Some(cid) = won_contact {
            crate::automation::stop_rules::on_purchase(&state.db, tenant_id, cid, "deal won", None)
                .await;
        }
        crate::campaigns::enrol::fire_deal_won(&state.db, tenant_id, deal_id).await;
    }

    let hook_contact: Option<Uuid> =
        sqlx::query_scalar("SELECT contact_id FROM opportunities WHERE id = $1 AND tenant_id = $2")
            .bind(deal_id)
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let stage_name: String =
        sqlx::query_scalar("SELECT name FROM pipeline_stages WHERE id = $1 AND pipeline_id = (SELECT pipeline_id FROM pipeline_stages WHERE id = $1)")
            .bind(stage_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "the new stage".to_string());

    let hooks: Result<
        Vec<(Uuid, String, Option<Uuid>, Option<String>, Option<Uuid>)>,
        sqlx::Error,
    > = sqlx::query_as(
        "SELECT a.id, a.action_kind, a.tag_id, t.name, a.automation_rule_id
           FROM deal_stage_automations a
           LEFT JOIN tags t ON t.id = a.tag_id
          WHERE a.tenant_id = $1 AND a.stage_id = $2 AND a.is_active",
    )
    .bind(tenant_id)
    .bind(stage_id)
    .fetch_all(&state.db)
    .await;

    let Ok(hooks) = hooks else {
        tracing::warn!(deal = %deal_id, "stage automation lookup failed");
        return;
    };

    let mut wants_workflow = false;
    for (_id, kind, tag_id, tag_name, automation_rule_id) in hooks {
        match kind.as_str() {
            // "Stop all sales follow-up" (kanban t_1f2acf89)
            "stop_sales_followup" => {
                if let Some(cid) = hook_contact {
                    let _ = crate::automation::stop_rules::stop_sales_for_contact(
                        &state.db,
                        tenant_id,
                        cid,
                        &format!("moved to stage {}", stage_name),
                        "stage",
                    )
                    .await;
                }
            }
            // "Stop an automation" — the chosen automation (kanban t_1f2acf89)
            "stop_automation" => {
                if let (Some(cid), Some(rule_id)) = (hook_contact, automation_rule_id) {
                    let _ = crate::automation::stop_rules::stop_rule_for_contact(
                        &state.db,
                        tenant_id,
                        cid,
                        rule_id,
                        &format!("moved to stage {}", stage_name),
                        "stage",
                    )
                    .await;
                }
            }
            "tag" => {
                let Some(tag_id) = tag_id else { continue };
                match sqlx::query(
                    "INSERT INTO tag_assignments (tag_id, entity_type, entity_id, tenant_id)
                     VALUES ($1,'opportunity',$2,$3)
                     ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING",
                )
                .bind(tag_id)
                .bind(deal_id)
                .bind(tenant_id)
                .execute(&state.db)
                .await
                {
                    Ok(r) if r.rows_affected() > 0 => {
                        crate::automation::engine::fire_tag_trigger(
                            &state.db,
                            tenant_id,
                            "opportunity",
                            deal_id,
                            tag_id,
                            "TagAdded",
                        )
                        .await;
                        let _ = touch(
                            &state.db,
                            tenant_id,
                            deal_id,
                            "automation",
                            Some(&format!(
                                "Stage hook applied tag {}",
                                tag_name.unwrap_or_default()
                            )),
                            &Actor::system("stage hook"),
                            json!({ "action": "tag", "tag_id": tag_id }),
                        )
                        .await;
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!(tag = %tag_id, error = %e, "stage hook tag failed"),
                }
            }
            "workflow" => wants_workflow = true,
            _ => {}
        }
    }

    // A rule that NAMES this stage is its own opt-in (2026-11-21). Until now `StageChanged` only
    // fired when the stage carried a manual "workflow" hook, so an owner who simply wrote a rule —
    // "Paid -> Customer tag" — got nothing, and the rule looked decorative. The truth is read from
    // the rules table: if an active StageChanged rule targets this stage (or every stage), it runs.
    // A stage with neither a hook nor a matching rule still runs nothing, so nobody's old rules fire
    // by surprise.
    if !wants_workflow {
        wants_workflow = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM automation_rules \
                WHERE tenant_id = $1 AND is_active \
                  AND trigger_type = 'StageChanged' \
                  AND (trigger_config->>'stage_id' = $2::text \
                       OR trigger_config->>'stage_id' IS NULL \
                       OR trigger_config->>'stage_id' = ''))",
        )
        .bind(tenant_id)
        .bind(stage_id)
        .fetch_one(&state.db)
        .await
        .unwrap_or(false);
    }

    if wants_workflow {
        let _ = touch(
            &state.db,
            tenant_id,
            deal_id,
            "automation",
            Some("Stage hook ran the account's StageChanged workflow"),
            &Actor::system("stage hook"),
            json!({ "action": "workflow" }),
        )
        .await;
        crate::automation::engine::fire_stage_trigger(
            &state.db,
            tenant_id,
            deal_id,
            stage_id,
            actor.user_id,
        )
        .await;
    }

    // A deal's source, stage and dates decide membership of the Dispatch lists, so every write
    // refreshes them — including one that came from an API caller rather than the board, which is
    // exactly how the dispatch app posts its quotes and stage moves (2026-11-21).
    crate::lists::evaluator::refresh_dynamic_lists(&state.db, tenant_id).await;
}

fn status_flags(status: Option<&str>) -> Result<Option<(bool, bool)>, AppError> {
    match status
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        None | Some("") => Ok(None),
        Some("open") => Ok(Some((false, false))),
        Some("won") => Ok(Some((true, false))),
        Some("lost") => Ok(Some((false, true))),
        Some(other) => Err(AppError::Validation(format!(
            "status must be one of open/won/lost — got \"{other}\""
        ))),
    }
}

/// The writer. Create-or-update by `external_ref`; plain create when no ref was sent.
pub async fn upsert(
    state: &AppState,
    tenant_id: Uuid,
    mut req: DealUpsert,
    actor: &Actor<'_>,
) -> Result<UpsertOutcome, AppError> {
    // FREE-TEXT HYGIENE BEFORE THE WRITE (`security::free_text`). Measured live 2026-11-26:
    // `POST /api/deals {"title":"D\u0000eal"}` answered 500 "Database error" because the NUL byte
    // reached the INSERT (Postgres cannot store one in a text column). This is the ONE funnel every
    // deal door calls (console, machine writers, internal sync), so cleaning here covers them all.
    if let Some(raw) = req.name.as_deref() {
        req.name = Some(crate::security::free_text::single_line(
            raw,
            "Deal name",
            255,
        )?);
    }
    for field in [
        &mut req.contact_name,
        &mut req.company_name,
        &mut req.notes,
        &mut req.source,
        &mut req.lost_reason,
    ] {
        if let Some(value) = field.as_mut() {
            *value = crate::security::free_text::strip_nul(value);
        }
    }
    let external_ref = blank(&req.external_ref);
    if req.external_ref.is_some() && external_ref.is_none() {
        return Err(AppError::Validation(
            "external_ref must not be blank when sent".to_string(),
        ));
    }

    let existing: Option<OpportunityFull> = match &external_ref {
        Some(r) => {
            sqlx::query_as(&*concat!(
                "SELECT ",
                opp_cols!(),
                " FROM opportunities WHERE tenant_id = $1 AND external_ref = $2"
            ))
            .bind(tenant_id)
            .bind(r)
            .fetch_optional(&state.db)
            .await?
        }
        None => None,
    };

    let mut flags = status_flags(req.status.as_deref())?;

    // ── pipeline ────────────────────────────────────────────────────────────────────────────
    let wanted_pipeline_id = req.pipeline_id.or(existing.as_ref().map(|d| d.pipeline_id));
    let (pipeline_id, pipeline_created) = match (req.pipeline_id, req.pipeline.as_deref()) {
        (Some(pid), _) => ensure_pipeline(state, tenant_id, Some(pid), None).await?,
        (None, Some(name)) => ensure_pipeline(state, tenant_id, None, Some(name)).await?,
        (None, None) => ensure_pipeline(state, tenant_id, wanted_pipeline_id, None).await?,
    };

    // ── stage ───────────────────────────────────────────────────────────────────────────────
    let explicit_stage =
        resolve_stage(state, pipeline_id, req.stage_id, req.stage.as_deref()).await?;
    let stage_id = match explicit_stage {
        Some(sid) => sid,
        None => match &existing {
            Some(d) if d.pipeline_id == pipeline_id => d.stage_id,
            _ => first_stage(&state.db, pipeline_id).await?,
        },
    };
    let stage: crate::pipelines::models::PipelineStage =
        sqlx::query_as("SELECT * FROM pipeline_stages WHERE id = $1 AND pipeline_id = $2")
            .bind(stage_id)
            .bind(pipeline_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| AppError::BadRequest("this pipeline has no stages".to_string()))?;

    // ── linked rows ─────────────────────────────────────────────────────────────────────────
    // COMPANY FIRST, THEN THE PERSON (measured live 2026-12-08): the person's employer was read
    // from `req.company_id` only, so a console deal whose company was typed as a NAME created the
    // contact with `company_id NULL` — the deal carried the company, the person did not, and the
    // company's own People list never showed them. Resolving the company first (id OR name) and
    // passing the RESOLVED id into the contact resolution makes the pair agree in one write.
    let company_id = resolve_company(
        state,
        tenant_id,
        req.company_id
            .or_else(|| existing.as_ref().and_then(|d| d.company_id)),
        req.company_name.as_deref(),
    )
    .await?;
    let contact_id = resolve_contact(
        state,
        tenant_id,
        req.contact_id
            .or_else(|| existing.as_ref().and_then(|d| d.contact_id)),
        req.contact_email.as_deref(),
        req.contact_name.as_deref(),
        req.contact_phone.as_deref(),
        company_id,
    )
    .await?;

    // THE PERSON'S EMPLOYER IS THE DEAL'S COMPANY — the mirror of the rule above (measured live
    // 2026-12-08): a deal created from a contact whose company the workspace already knew was
    // written with `company_id NULL`, so the company's own page ("what is being sold to them") and
    // every company-level money figure missed it — the console's New Deal form sends a contact and
    // leaves the company field blank, which is the commonest way a deal is created. This only FILLS
    // A BLANK from the person the deal already names: an explicit company id or name still wins
    // (it was resolved first), and a person with no employer leaves the deal with none.
    let company_id = match (company_id, contact_id) {
        (None, Some(cid)) => company_of_contact(&state.db, tenant_id, cid).await?,
        _ => company_id,
    };

    let owner_id = resolve_owner(
        state,
        tenant_id,
        req.owner_id
            .or_else(|| existing.as_ref().and_then(|d| d.owner_id)),
        req.owner_email.as_deref(),
    )
    .await?;

    // Probability: explicit -> the stage's own default -> 0. A manual override survives an update
    // because on an update `probability` is COALESCEd and NULL means "not sent".
    let probability = req
        .probability
        .or(existing.as_ref().and_then(|d| d.probability))
        .or(stage.probability)
        .unwrap_or(0);

    let source_app = blank(&req.source).unwrap_or_else(|| "console".to_string());

    // ── currency (CORE, software-wide) ──────────────────────────────────────────────────────
    // Order: what the caller said → what the deal already held → the workspace's stated default →
    // the STANDING DEFAULT, USD.
    //
    // David's ruling, 2026-11-20 (kanban t_4e220c20): the US dollar is the standing default
    // currency — a stated rule, not a guess — so a workspace that has not chosen one is a dollar
    // workspace, and nobody's FIRST deal is refused for the want of a default. A per-deal currency
    // still wins whenever the caller names one: this only decides what an unstated amount means.
    let (workspace_currency, workspace_reporting) =
        super::fx::workspace_currencies(&state.db, tenant_id).await?;
    let effective_currency = normalize_currency(req.currency.as_deref())?
        .or_else(|| {
            existing
                .as_ref()
                .and_then(|d| d.currency.clone())
                .map(|c| c.trim().to_uppercase())
                .filter(|c| !c.is_empty())
        })
        .unwrap_or(workspace_currency);
    let currency_bind: Option<String> = if blank(&req.currency).is_some() {
        Some(effective_currency.clone())
    } else {
        // An update keeps the deal's own currency when the caller did not name one, even if the
        // workspace default has since changed.
        None
    };

    // ── the rate (the stored fact a past report reads) ─────────────────────────────────────
    // `exchange_rate` converts 1 unit of the deal's currency INTO the reporting currency, and
    // `rate_date` is the day it was true. Order:
    //   1. what the caller sent (a manual rate is a legitimate fallback);
    //   2. the rate the deal ALREADY carries, when this push is not changing its currency — so
    //      editing a note never re-prices a won deal;
    //   3. the rate table for today, from the daily refresh.
    // A cross-currency deal that cannot be quoted is REFUSED with both remedies named; it is never
    // given a guessed rate and never left with a rate-less amount.
    let reporting_currency = workspace_reporting;
    let kept_rate = if currency_bind.is_none() {
        existing.as_ref().and_then(|d| {
            d.exchange_rate.map(|r| {
                (
                    r,
                    d.rate_date,
                    d.reporting_currency.clone().unwrap_or_default(),
                )
            })
        })
    } else {
        None
    };
    let (exchange_rate, rate_date, rate_reporting) = match (req.exchange_rate, kept_rate) {
        (Some(r), _) => {
            if !(r.is_finite()) || r <= 0.0 {
                return Err(AppError::Validation(
                    "exchange_rate must be a number greater than zero".to_string(),
                ));
            }
            (Some(r), Some(Utc::now()), reporting_currency.clone())
        }
        (None, Some((r, when, rc))) if rc.eq_ignore_ascii_case(&reporting_currency) => {
            (Some(r), when, reporting_currency.clone())
        }
        _ => match super::fx::rate_between(&state.db, &effective_currency, &reporting_currency, None)
            .await?
        {
            Some((rate, day)) => (
                Some(rate),
                Some(day.and_hms_opt(0, 0, 0).unwrap_or_default().and_utc()),
                reporting_currency.clone(),
            ),
            None => {
                return Err(AppError::Validation(format!(
                    "no exchange rate for {effective_currency} into {reporting_currency}: send \
                     `exchange_rate` with the deal, or refresh the rate table under Deals → Settings"
                )))
            }
        },
    };

    // A 'won'/'lost' push with no stage named should land on the pipeline's closed stage, so the
    // board and the flags cannot disagree; if the pipeline has no such stage the flags alone move.
    let (target_stage_id, closed_stage) = match flags {
        Some((true, false)) => match sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM pipeline_stages WHERE pipeline_id = $1 AND is_won ORDER BY position LIMIT 1",
        )
        .bind(pipeline_id)
        .fetch_optional(&state.db)
        .await?
        {
            Some(sid) => (sid, true),
            None => (stage_id, false),
        },
        Some((false, true)) => match sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM pipeline_stages WHERE pipeline_id = $1 AND is_lost ORDER BY position LIMIT 1",
        )
        .bind(pipeline_id)
        .fetch_optional(&state.db)
        .await?
        {
            Some(sid) => (sid, true),
            None => (stage_id, false),
        },
        // "won AND lost" is not a state this app produces; a caller that sends both gets the
        // won reading, because a won deal is the stronger claim and the lost flag would need a
        // reason the caller did not supply.
        Some((true, true)) => match sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM pipeline_stages WHERE pipeline_id = $1 AND is_won ORDER BY position LIMIT 1",
        )
        .bind(pipeline_id)
        .fetch_optional(&state.db)
        .await?
        {
            Some(sid) => (sid, true),
            None => (stage_id, false),
        },
        Some((false, false)) => (stage_id, false),
        None => (stage_id, false),
    };
    // ── THE STAGE IS THE SOURCE OF TRUTH FOR "CLOSED" (measured live 2026-12-08) ─────────────────
    // The console's New Deal form sends a STAGE and no `status`, so picking "Won" minted a deal that
    // sat in the won stage with `is_won = false`: the dashboard's Won Deal Value read $0.00, the
    // pipeline report counted it as open (measured on a fresh workspace: three deals worth $850.50,
    // one of them in Won, reported `open_count 3 / open_value 850.5`) and the deal's own badge said
    // open. An explicit `status` still wins — it also picks the closed stage above — and when none
    // is sent the TARGET STAGE's own flags are written, so the badge, the board and every report
    // read the same fact.
    // ONLY a closed stage is derived: a stage carrying neither flag leaves the stored flags alone,
    // so a push that repeats a deal's own open stage can never silently reopen a win.
    let closed_by_stage = if closed_stage {
        false
    } else {
        let stage_flags: Option<(bool, bool)> = if target_stage_id == stage.id {
            Some((stage.is_won, stage.is_lost))
        } else {
            sqlx::query_as::<_, (bool, bool)>(
                "SELECT is_won, is_lost FROM pipeline_stages WHERE id = $1 AND pipeline_id = $2",
            )
            .bind(target_stage_id)
            .bind(pipeline_id)
            .fetch_optional(&state.db)
            .await?
        };
        match stage_flags {
            Some((w, l)) if w || l => {
                flags = Some((w, l));
                true
            }
            _ => false,
        }
    };

    // ── A WON DEAL MUST NAME A PERSON — THE PUSH/CREATE DOOR (2026-12-04) ───────────────────────
    // The stage door and the status door both refuse a win with nobody attached; this writer — the
    // one behind POST /api/deals (a new deal created already-won) and POST /api/external/deals (the
    // other apps' push) — did not: measured live, POST /api/deals {"status":"won"} with no contact
    // answered 201 and minted a won deal for money that no lifetime figure can count, while the same
    // close was 422 on POST /deals/:id/status. Checked before any INSERT/UPDATE so a refused win
    // writes nothing, and in the same one sentence every door uses (`sales_linkage::deal_refusal`).
    if matches!(flags, Some((true, _))) && contact_id.is_none() {
        let name = blank(&req.name)
            .or_else(|| existing.as_ref().map(|d| d.name.clone()))
            .unwrap_or_default();
        return Err(AppError::Validation(crate::sales_linkage::deal_refusal(
            &name,
        )));
    }

    let stage_changed = existing
        .as_ref()
        .map(|d| d.stage_id != target_stage_id)
        .unwrap_or(false);
    let stage_entered_at: Option<DateTime<Utc>> = if stage_changed {
        Some(Utc::now())
    } else {
        None
    };

    // On an update, probability is written only when the caller overrode it OR the stage moved
    // (a moved deal takes the new stage's default). Otherwise it keeps whatever a human set.
    let update_probability: Option<i32> = match (req.probability, &existing) {
        (Some(p), _) => Some(p),
        (None, Some(d)) if d.stage_id != target_stage_id => Some(stage.probability.unwrap_or(0)),
        _ => None,
    };

    let name = blank(&req.name)
        .or_else(|| existing.as_ref().map(|d| d.name.clone()))
        .ok_or_else(|| {
            AppError::Validation(
                "title (or name) is required on the first push of a deal".to_string(),
            )
        })?;

    let (deal, created) = match &existing {
        None => {
            let id = Uuid::new_v4();
            let row: OpportunityFull = sqlx::query_as(&*concat!(
                "INSERT INTO opportunities
                   (id, tenant_id, pipeline_id, stage_id, contact_id, company_id, name, notes, value,
                    currency, probability, expected_close_date, source, metadata, is_won, is_lost,
                    lost_reason, external_ref, owner_id, exchange_rate, rate_date, reporting_currency,
                    last_activity_at, stage_entered_at)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9::float8,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20::float8,$21,$22,NOW(),NOW())
                 RETURNING ",
                opp_cols!()
            ))
            .bind(id)
            .bind(tenant_id)
            .bind(pipeline_id)
            .bind(target_stage_id)
            .bind(contact_id)
            .bind(company_id)
            .bind(&name)
            .bind(blank(&req.notes))
            .bind(req.value)
            .bind(&effective_currency)
            .bind(probability)
            .bind(req.expected_close_date)
            .bind(blank(&req.source))
            .bind(req.metadata.clone())
            // `is_won` / `is_lost` are NOT NULL with a DEFAULT false. Binding a NULL explicitly
            // OVERRIDES the default and the insert is refused (measured live 2026-11-20: a push
            // without a `status` answered 500 "null value in column is_won"), so the create arm
            // always states the flag.
            .bind(flags.map(|f| f.0).unwrap_or(false))
            .bind(flags.map(|f| f.1).unwrap_or(false))
            .bind(blank(&req.lost_reason))
            .bind(&external_ref)
            .bind(owner_id)
            .bind(exchange_rate)
            .bind(rate_date)
            .bind(&rate_reporting)
            .fetch_one(&state.db)
            .await?;

            sqlx::query(
                "INSERT INTO opportunity_stage_history (id, opportunity_id, to_stage_id, moved_by)
                 VALUES ($1,$2,$3,$4)",
            )
            .bind(Uuid::new_v4())
            .bind(id)
            .bind(target_stage_id)
            .bind(actor.user_id)
            .execute(&state.db)
            .await?;

            let created_body = match &external_ref {
                Some(r) => format!("Deal created from external reference {r}"),
                None => "Deal created".to_string(),
            };
            touch(
                &state.db,
                tenant_id,
                id,
                "created",
                Some(created_body.as_str()),
                actor,
                json!({ "pipeline_id": pipeline_id, "stage_id": target_stage_id }),
            )
            .await?;

            (row, true)
        }
        Some(existing) => {
            let row: OpportunityFull = sqlx::query_as(&*concat!(
                "UPDATE opportunities SET
                    name = COALESCE($3, name),
                    pipeline_id = $4,
                    stage_id = $5,
                    contact_id = COALESCE($6, contact_id),
                    company_id = COALESCE($7, company_id),
                    value = COALESCE($8::float8, value),
                    currency = COALESCE($9, currency),
                    probability = COALESCE($10, probability),
                    expected_close_date = COALESCE($11, expected_close_date),
                    source = COALESCE($12, source),
                    notes = COALESCE($13, notes),
                    metadata = COALESCE($14, metadata),
                    is_won = COALESCE($15, is_won),
                    is_lost = COALESCE($16, is_lost),
                    lost_reason = COALESCE($17, lost_reason),
                    owner_id = COALESCE($18, owner_id),
                    external_ref = COALESCE($19, external_ref),
                    stage_entered_at = COALESCE($20, stage_entered_at),
                    exchange_rate = COALESCE($21::float8, exchange_rate),
                    rate_date = COALESCE($22, rate_date),
                    reporting_currency = COALESCE($23, reporting_currency),
                    updated_at = NOW(), last_activity_at = NOW()
                  WHERE id = $1 AND tenant_id = $2 RETURNING ",
                opp_cols!()
            ))
            .bind(existing.id)
            .bind(tenant_id)
            .bind(blank(&req.name))
            .bind(pipeline_id)
            .bind(target_stage_id)
            .bind(contact_id)
            .bind(company_id)
            .bind(req.value)
            .bind(currency_bind)
            .bind(update_probability)
            .bind(req.expected_close_date)
            .bind(blank(&req.source))
            .bind(blank(&req.notes))
            .bind(req.metadata.clone())
            .bind(flags.map(|f| f.0))
            .bind(flags.map(|f| f.1))
            .bind(blank(&req.lost_reason))
            .bind(owner_id)
            .bind(&external_ref)
            .bind(stage_entered_at)
            .bind(exchange_rate)
            .bind(rate_date)
            .bind(&rate_reporting)
            .fetch_one(&state.db)
            .await?;

            if existing.stage_id != target_stage_id {
                sqlx::query(
                    "INSERT INTO opportunity_stage_history (id, opportunity_id, from_stage_id, to_stage_id, moved_by)
                     VALUES ($1,$2,$3,$4,$5)",
                )
                .bind(Uuid::new_v4())
                .bind(existing.id)
                .bind(existing.stage_id)
                .bind(target_stage_id)
                .bind(actor.user_id)
                .execute(&state.db)
                .await?;
            }

            let mut changed: Vec<&str> = Vec::new();
            if blank(&req.name).is_some() {
                changed.push("title");
            }
            if req.value.is_some() {
                changed.push("value");
            }
            if req.expected_close_date.is_some() {
                changed.push("expected close date");
            }
            if blank(&req.notes).is_some() {
                changed.push("notes");
            }
            if req.contact_email.is_some() || req.contact_id.is_some() {
                changed.push("contact");
            }
            if req.owner_id.is_some() || req.owner_email.is_some() {
                changed.push("owner");
            }
            if existing.stage_id != target_stage_id {
                changed.push("stage");
            }
            if flags.is_some() {
                changed.push("status");
            }
            let body = if changed.is_empty() {
                "Pushed again with no field changes".to_string()
            } else {
                format!("Updated {}", changed.join(", "))
            };
            touch(
                &state.db,
                tenant_id,
                existing.id,
                "updated",
                Some(&body),
                actor,
                json!({ "external_ref": external_ref, "fields": changed }),
            )
            .await?;

            (row, false)
        }
    };

    if let Some(fields) = req.custom_fields.as_ref() {
        let written = write_custom_fields(state, tenant_id, deal.id, fields, &source_app).await?;
        if !written.is_empty() {
            touch(
                &state.db,
                tenant_id,
                deal.id,
                "updated",
                Some(&format!("Custom fields: {}", written.join(", "))),
                actor,
                json!({ "custom_fields": written }),
            )
            .await?;
        }
    }

    if let Some(ids) = req.collaborator_ids.as_ref() {
        let n = set_collaborators(state, tenant_id, deal.id, ids).await?;
        touch(
            &state.db,
            tenant_id,
            deal.id,
            "updated",
            Some(&format!("Collaborators set to {n}")),
            actor,
            json!({ "collaborators": n }),
        )
        .await?;
    }

    if created && (closed_stage || closed_by_stage) {
        // A push that lands straight on a closed stage still runs that stage's hooks/clock.
        fire_stage_hooks(state, tenant_id, deal.id, target_stage_id, actor).await;
    } else if stage_changed {
        fire_stage_hooks(state, tenant_id, deal.id, target_stage_id, actor).await;
    }

    // FIRST PAID DEAL → HOT (kanban t_6eb0d9fc): the upsert door (outside push, a deal born won or
    // closed through it). Same transition gate and same helper; the helper counts the contact's
    // won deals, so a second deal on the same contact changes nothing.
    let won_now = matches!(flags, Some((true, _)));
    let was_won = existing.as_ref().map(|d| d.is_won).unwrap_or(false);
    if won_now && !was_won {
        if let Err(e) =
            crate::tags::temperature::promote_on_first_won_deal(&state.db, tenant_id, deal.id).await
        {
            tracing::warn!(deal = %deal.id, error = %e,
                "the contact's first won deal could not promote it to hot");
        }
    }

    if created && closed_by_stage {
        // A DEAL BORN ON A CLOSED STAGE RUNS THE SAME CLOSE PATH (2026-12-08): the stage move and
        // "Mark won" both feed the product purchase ledger, the won-deal campaign and the contact's
        // "deal closed" score. A deal created already closed skipped all three, so a sale could sit
        // in Won counted by nobody. Every writer here is idempotent, and this runs once per birth.
        if matches!(flags, Some((true, _))) {
            crate::products::record_deal_purchase_logged(&state.db, tenant_id, deal.id).await;
            crate::campaigns::enrol::fire_deal_won(&state.db, tenant_id, deal.id).await;
        }
        if let Some(contact_id) = deal.contact_id {
            let db = state.db.clone();
            crate::tenant_context::spawn_scoped(async move {
                if let Err(e) = crate::scoring::engine::calculate_score(
                    &db,
                    tenant_id,
                    contact_id,
                    "deal_closed",
                )
                .await
                {
                    tracing::warn!(
                        error = %e,
                        "a deal born on a closed stage could not update the contact's score"
                    );
                }
            });
        }
    }

    // ── CONSENT RECORDED IN THE DISPATCH APP (B218, 2026-11-21) ───────────────────────────────────
    // The dispatch app stores `delivery_text_opt_in` on the order and posts it as a deal field. The
    // contact is tagged ONLY when that stored value is truthy — consent is read from the flag, never
    // assumed from the fact that an order exists. The tag then drives the list through its own rule,
    // so the Delivery Text Opt-Ins list and the SMS Opt-In list stay separate on purpose: a regulator
    // asking "where did this consent come from" gets a different answer for each.
    if let Some(contact_id) = deal.contact_id {
        let opted_in: Option<String> = sqlx::query_scalar(
            "SELECT d.value FROM deal_field_values d \
               JOIN deal_custom_fields f ON f.id = d.field_id \
              WHERE d.opportunity_id = $1 AND f.tenant_id = $2 AND f.key = 'delivery_text_opt_in' \
              LIMIT 1",
        )
        .bind(deal.id)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten();
        let truthy = opted_in
            .as_deref()
            .map(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "true" | "1" | "yes" | "on"
                )
            })
            .unwrap_or(false);
        if truthy {
            let tag_id: Option<uuid::Uuid> = sqlx::query_scalar(
                "SELECT id FROM tags WHERE tenant_id = $1 AND lower(name) = 'delivery text opt-in' LIMIT 1",
            )
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
            if let Some(tag_id) = tag_id {
                let inserted = sqlx::query(
                    "INSERT INTO tag_assignments(id, tag_id, entity_type, entity_id, tenant_id) \
                     VALUES($1,$2,'contact',$3,$4) ON CONFLICT DO NOTHING",
                )
                .bind(uuid::Uuid::new_v4())
                .bind(tag_id)
                .bind(contact_id)
                .bind(tenant_id)
                .execute(&state.db)
                .await
                .map(|r| r.rows_affected() > 0)
                .unwrap_or(false);
                if inserted {
                    crate::automation::engine::fire_tag_trigger(
                        &state.db, tenant_id, "contact", contact_id, tag_id, "TagAdded",
                    )
                    .await;
                }
            }
        }
    }

    // ── A DEAL FROM A CONNECTED APP IS STILL A QUOTE TO FOLLOW UP (2026-11-21) ────────────────────
    // Deals posted by the dispatch app (source `Dispatch App` or its older token `xride-dispatch`)
    // arrived with no tag, so the contact never reached Quotes to Follow Up and nobody chased it.
    // The tag is applied here, on the write path, so the EXISTING `Quote Request -> Quotes to Follow
    // Up` rule does the list work: one rule, every door, and a hand-added quote behaves identically.
    if created {
        if let Some(src) = deal.source.as_deref() {
            let normalised = src.trim().to_ascii_lowercase();
            if matches!(normalised.as_str(), "dispatch app" | "xride-dispatch") {
                if let Some(contact_id) = deal.contact_id {
                    // By NAME, tenant-scoped: a tag the owner renamed or has not created yet must not
                    // silently drop the quote. The assignment is idempotent, and the tag's OWN
                    // trigger is fired afterwards so the existing `Quote Request -> Quotes to Follow
                    // Up` rule does the list work — one rule, every door.
                    let tag_id: Option<uuid::Uuid> = sqlx::query_scalar(
                        "SELECT id FROM tags WHERE tenant_id = $1 AND lower(name) = 'quote request' LIMIT 1",
                    )
                    .bind(tenant_id)
                    .fetch_optional(&state.db)
                    .await
                    .ok()
                    .flatten();
                    if let Some(tag_id) = tag_id {
                        let inserted = sqlx::query(
                            "INSERT INTO tag_assignments(id, tag_id, entity_type, entity_id, tenant_id) \
                             VALUES($1,$2,'contact',$3,$4) ON CONFLICT DO NOTHING",
                        )
                        .bind(uuid::Uuid::new_v4())
                        .bind(tag_id)
                        .bind(contact_id)
                        .bind(tenant_id)
                        .execute(&state.db)
                        .await
                        .map(|r| r.rows_affected() > 0)
                        .unwrap_or(false);
                        if inserted {
                            crate::automation::engine::fire_tag_trigger(
                                &state.db, tenant_id, "contact", contact_id, tag_id, "TagAdded",
                            )
                            .await;
                        }
                    }
                }
            }
        }
    }

    // Every write refreshes the account's DYNAMIC lists, on the upsert path itself: a deal's source,
    // stage and dates decide membership, and a list that only refreshes when somebody presses
    // Evaluate is not self-maintaining (2026-11-21). Bounded: only lists with rules are evaluated.
    crate::lists::evaluator::refresh_dynamic_lists(&state.db, tenant_id).await;

    // A brand-new deal announces itself to the workspace's active seats (kanban t_645cef1c);
    // an update does not (no notice noise on every edit).
    if created {
        crate::notifications::fanout::deal_created(
            state.db.clone(),
            tenant_id,
            deal.id,
            actor.user_id,
        );
    }

    Ok(UpsertOutcome {
        deal,
        created,
        matched_by: if external_ref.is_some() {
            "external_ref"
        } else {
            "insert"
        },
        stage_moved: stage_changed,
        pipeline_created,
    })
}

/// Status transition (won/lost/open) through the same writer, so the flags, the stage, the
/// history, the timeline and the hooks stay in one place.
pub async fn set_status(
    state: &AppState,
    tenant_id: Uuid,
    deal_id: Uuid,
    status: &str,
    lost_reason: Option<&str>,
    actor: &Actor<'_>,
) -> Result<OpportunityFull, AppError> {
    let deal: OpportunityFull = sqlx::query_as(&*concat!(
        "SELECT ",
        opp_cols!(),
        " FROM opportunities WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(deal_id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound(format!("Deal {deal_id} not found")))?;

    let (is_won, is_lost) = status_flags(Some(status))?
        .ok_or_else(|| AppError::Validation("status must be one of open/won/lost".to_string()))?;

    // ── A WON DEAL MUST NAME A PERSON (kanban t_939b2e68) ────────────────────────────────────────
    // Third door: the status writer ("Mark won" from the deals screen and the outside push). Same one
    // sentence, so a caller cannot find a door where a sale with nobody on it is still allowed.
    if is_won && deal.contact_id.is_none() {
        return Err(AppError::Validation(crate::sales_linkage::deal_refusal(
            &deal.name,
        )));
    }

    let closed_stage: Option<Uuid> = if is_won {
        sqlx::query_scalar(
            "SELECT id FROM pipeline_stages WHERE pipeline_id = $1 AND is_won ORDER BY position LIMIT 1",
        )
        .bind(deal.pipeline_id)
        .fetch_optional(&state.db)
        .await?
    } else if is_lost {
        sqlx::query_scalar(
            "SELECT id FROM pipeline_stages WHERE pipeline_id = $1 AND is_lost ORDER BY position LIMIT 1",
        )
        .bind(deal.pipeline_id)
        .fetch_optional(&state.db)
        .await?
    } else {
        None
    };

    let updated: OpportunityFull = sqlx::query_as(&*concat!(
        "UPDATE opportunities SET is_won = $3, is_lost = $4,
                lost_reason = CASE WHEN $4 THEN COALESCE($5, lost_reason) ELSE NULL END,
                updated_at = NOW(), last_activity_at = NOW()
          WHERE id = $1 AND tenant_id = $2 RETURNING ",
        opp_cols!()
    ))
    .bind(deal_id)
    .bind(tenant_id)
    .bind(is_won)
    .bind(is_lost)
    .bind(lost_reason)
    .fetch_one(&state.db)
    .await?;

    // ── "MARK WON" FEEDS THE LEDGER HERE TOO (kanban t_939b2e68) ─────────────────────────────────
    // Same rule, third door: the status writer is what the deals screen's "Mark won" and an outside
    // push use. Only a TRANSITION counts are needed here — the insert is idempotent, so re-saving an
    // already-won deal cannot double-count it.
    if is_won {
        // PURCHASE = deal won (kanban t_1f2acf89): stop the contact's sales follow-ups, then the
        // after-sale flows this event starts. Only on the not-won → won transition.
        if !deal.is_won {
            if let Some(cid) = updated.contact_id {
                crate::automation::stop_rules::on_purchase(
                    &state.db, tenant_id, cid, "deal won", None,
                )
                .await;
            }
        }
        crate::products::record_deal_purchase_logged(&state.db, tenant_id, deal_id).await;
    }

    // FIRST PAID DEAL → HOT (kanban t_6eb0d9fc): "Mark won" (console, API, outside push) is the
    // third door a deal reaches the paid/won state by. Only the not-won → won transition promotes,
    // so re-saving a won deal changes nothing; the helper applies hot + drops warm together.
    if is_won && !deal.is_won {
        if let Err(e) =
            crate::tags::temperature::promote_on_first_won_deal(&state.db, tenant_id, deal_id).await
        {
            tracing::warn!(deal = %deal_id, error = %e,
                "the contact's first won deal could not promote it to hot");
        }
    }

    touch(
        &state.db,
        tenant_id,
        deal_id,
        "status",
        Some(&match (is_won, is_lost) {
            (true, _) => "Marked won".to_string(),
            (_, true) => match lost_reason {
                Some(r) if !r.trim().is_empty() => format!("Marked lost — {r}"),
                _ => "Marked lost".to_string(),
            },
            _ => "Reopened".to_string(),
        }),
        actor,
        json!({"is_won": is_won, "is_lost": is_lost, "lost_reason": lost_reason}),
    )
    .await?;

    // A DEAL THAT CLOSES NOW MOVES ITS CONTACT'S SCORE (2026-12-01). "Deal closed" is offered on the
    // Lead Scoring screen and nothing ever fired it, so a rule written for it could not run. This is
    // the ONE funnel every status door calls (console, API, outside push), so a win counts whichever
    // door marked it. Only a TRANSITION counts: re-saving an already closed deal must not score twice.
    // Fire-and-forget — the status write is already durable and must not fail because of scoring.
    if (is_won || is_lost) && !(deal.is_won || deal.is_lost) {
        if let Some(contact_id) = updated.contact_id {
            let db = state.db.clone();
            crate::tenant_context::spawn_scoped(async move {
                if let Err(e) = crate::scoring::engine::calculate_score(
                    &db,
                    tenant_id,
                    contact_id,
                    "deal_closed",
                )
                .await
                {
                    tracing::warn!(error = %e, "a closed deal could not update the contact's score");
                }
            });
        }
    }

    if let Some(sid) = closed_stage {
        let (row, moved) = move_stage(state, tenant_id, deal_id, sid, actor).await?;
        return Ok(if moved { row } else { updated });
    }
    // A pipeline with NO won stage still records the win on the flags (above), and the review
    // trigger must follow the same door (kanban t_a43781bc): without this arm a workspace that
    // never built a closed stage would win deals and ask nobody. `move_stage` does it for the
    // stage door; the enrolment writer refuses a duplicate row either way.
    if is_won {
        crate::campaigns::enrol::fire_deal_won(&state.db, tenant_id, deal_id).await;
    }
    Ok(updated)
}
