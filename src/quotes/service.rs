//! Quotes — the data rules (kanban t_6adfc57b, Card 4).
//!
//! * Money is whole cents. Every total is calculated HERE on the server; the client only sends
//!   items, a discount in cents and the tax rate the user typed (`tax_rate_percent` → basis
//!   points, e.g. 8.25% = 825). The rate is never guessed: no rate sent = 0%.
//! * A draft is editable. The moment a quote is SENT it is locked; an edit creates a NEW VERSION
//!   (same public code, same root) and the customer link always answers with the newest version
//!   that has been sent.
//! * Statuses: draft → sent → viewed → accepted | declined | expired.
//! * The customer link code is 64 random hex characters. A code resolves to ONE quote root; it
//!   never reveals another quote.
//! * An accepted quote updates the deal's value and moves the deal to the stage chosen on the
//!   quote, and stops the "Quote follow-up" automation (stop rule `quote_accepted`).
//! * Triggers: QuoteSent, QuoteViewed, QuoteAccepted, QuoteDeclined, QuoteExpired and
//!   QuoteNotAccepted (not accepted after the chosen number of days — default 3).
//! * SAME EVENT, ONE RESULT: every status event is inserted in `quote_events` behind a unique
//!   index, so a repeated read or a double press cannot fire a trigger or move a deal twice.

use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

pub const DEFAULT_EXPIRY_DAYS: i64 = 14;
pub const PUBLIC_BASE_URL: &str = "https://app.coreswiftcrm.com";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct QuoteRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub contact_id: Uuid,
    pub deal_id: Option<Uuid>,
    pub root_id: Uuid,
    pub version: i32,
    pub parent_quote_id: Option<Uuid>,
    pub quote_number: String,
    pub status: String,
    pub currency: String,
    pub discount_cents: i64,
    pub tax_rate_bp: i32,
    pub subtotal_cents: i64,
    pub tax_cents: i64,
    pub total_cents: i64,
    pub notes: Option<String>,
    pub terms: Option<String>,
    pub public_code: String,
    pub accepted_stage_id: Option<Uuid>,
    pub expires_at: DateTime<Utc>,
    pub sent_at: Option<DateTime<Utc>>,
    pub viewed_at: Option<DateTime<Utc>>,
    pub accepted_at: Option<DateTime<Utc>>,
    pub declined_at: Option<DateTime<Utc>>,
    pub decline_reason: Option<String>,
    pub accepted_name: Option<String>,
    /// "Require signature" on this quote (Card 5): the customer signs on /sign/:code and the
    /// plain Accept button is refused.
    pub require_signature: bool,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ItemRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub quote_id: Uuid,
    pub position: i32,
    pub product_id: Option<Uuid>,
    pub name: String,
    pub description: Option<String>,
    pub quantity_milli: i64,
    pub unit_price_cents: i64,
    pub line_total_cents: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ItemInput {
    pub product_id: Option<Uuid>,
    pub name: Option<String>,
    pub description: Option<String>,
    /// A number or a string like "1.5" — stored ×1000 so a fraction of an hour is exact.
    pub quantity: Option<Value>,
    pub unit_price_cents: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct QuoteInput {
    pub contact_id: Option<Uuid>,
    pub deal_id: Option<Uuid>,
    pub notes: Option<String>,
    pub terms: Option<String>,
    /// Default 14 days from now when neither `expires_in_days` nor `expires_at` is sent.
    pub expires_in_days: Option<i64>,
    pub expires_at: Option<DateTime<Utc>>,
    pub currency: Option<String>,
    pub discount_cents: Option<i64>,
    /// The percent the user typed, e.g. 8.25. Never guessed — absent = the stored rate (0 on new).
    pub tax_rate_percent: Option<Value>,
    pub accepted_stage_id: Option<Uuid>,
    /// "Require signature" on this quote: accepting needs an electronic signature.
    pub require_signature: Option<bool>,
    pub items: Option<Vec<ItemInput>>,
}

#[derive(Debug, Clone)]
pub struct ResolvedItem {
    pub product_id: Option<Uuid>,
    pub name: String,
    pub description: Option<String>,
    pub quantity_milli: i64,
    pub unit_price_cents: i64,
    pub line_total_cents: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct Totals {
    pub subtotal_cents: i64,
    pub discount_cents: i64,
    pub tax_rate_bp: i32,
    pub tax_cents: i64,
    pub total_cents: i64,
}

fn clean_text(s: &str) -> String {
    crate::security::free_text::strip_nul(s)
}

/// A quantity as thousandths: "2" → 2000, 1.5 → 1500. Refuses zero, negatives and nonsense.
pub fn parse_quantity_milli(v: Option<&Value>) -> Result<i64, AppError> {
    let Some(v) = v else { return Ok(1000) };
    let n: f64 = match v {
        Value::Number(n) => n
            .as_f64()
            .ok_or_else(|| AppError::Validation("The quantity must be a number.".into()))?,
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .map_err(|_| AppError::Validation("The quantity must be a number.".into()))?,
        Value::Null => return Ok(1000),
        _ => {
            return Err(AppError::Validation(
                "The quantity must be a number.".into(),
            ))
        }
    };
    if !n.is_finite() || n <= 0.0 {
        return Err(AppError::Validation(
            "The quantity must be more than zero.".into(),
        ));
    }
    if n > 1_000_000.0 {
        return Err(AppError::Validation("The quantity is too large.".into()));
    }
    Ok((n * 1000.0).round() as i64)
}

/// The tax rate the user typed, in basis points: 8.25 → 825, 0 → 0. Never guessed.
pub fn parse_tax_rate_bp(v: Option<&Value>) -> Result<i32, AppError> {
    let Some(v) = v else { return Ok(0) };
    let n: f64 = match v {
        Value::Number(n) => n
            .as_f64()
            .ok_or_else(|| AppError::Validation("The tax rate must be a number.".into()))?,
        Value::String(s) => {
            let s = s.trim().trim_end_matches('%').trim();
            if s.is_empty() {
                return Err(AppError::Validation(
                    "The tax rate must be a number.".into(),
                ));
            }
            s.parse::<f64>()
                .map_err(|_| AppError::Validation("The tax rate must be a number.".into()))?
        }
        Value::Null => return Ok(0),
        _ => {
            return Err(AppError::Validation(
                "The tax rate must be a number.".into(),
            ))
        }
    };
    if !n.is_finite() || n < 0.0 {
        return Err(AppError::Validation(
            "The tax rate cannot be negative.".into(),
        ));
    }
    if n > 100.0 {
        return Err(AppError::Validation(
            "The tax rate cannot be more than 100%.".into(),
        ));
    }
    Ok((n * 100.0).round() as i32)
}

pub fn line_total_cents(unit_price_cents: i64, quantity_milli: i64) -> i64 {
    // Round half up to the nearest cent.
    let raw = (unit_price_cents.max(0) as i128) * (quantity_milli.max(0) as i128);
    ((raw + 500) / 1000) as i64
}

/// The ONE calculation: subtotal = Σ lines; taxable = subtotal − discount; tax = taxable × rate
/// (basis points, rounded half up to the cent); total = taxable + tax.
pub fn compute_totals(
    items: &[(i64, i64)],
    discount_cents: i64,
    tax_rate_bp: i32,
) -> Result<Totals, AppError> {
    let mut subtotal: i64 = 0;
    for (unit, qty_milli) in items {
        subtotal = subtotal.saturating_add(line_total_cents(*unit, *qty_milli));
    }
    if discount_cents < 0 {
        return Err(AppError::Validation(
            "The discount cannot be negative.".into(),
        ));
    }
    if discount_cents > subtotal {
        return Err(AppError::Validation(
            "The discount cannot be more than the subtotal.".into(),
        ));
    }
    let taxable = subtotal - discount_cents;
    let tax = ((taxable as i128) * (tax_rate_bp.max(0) as i128) + 5000) / 10000;
    let tax_cents = tax as i64;
    Ok(Totals {
        subtotal_cents: subtotal,
        discount_cents,
        tax_rate_bp: tax_rate_bp.max(0),
        tax_cents,
        total_cents: taxable + tax_cents,
    })
}

/// "$1,234.50" for USD; "EUR 1,234.50" for other currencies. The console, the customer page and
/// the PDF all call this, so the same cents always read the same.
pub fn money(cents: i64, currency: &str) -> String {
    let neg = cents < 0;
    let abs = cents.abs();
    let whole = abs / 100;
    let frac = abs % 100;
    let digits = whole.to_string();
    let mut grouped = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let cur = currency.trim().to_uppercase();
    let body = format!("{}{}.{:02}", if neg { "-" } else { "" }, grouped, frac);
    if cur.is_empty() || cur == "USD" {
        format!("${}", body)
    } else {
        format!("{} {}", cur, body)
    }
}

pub fn tax_rate_label(bp: i32) -> String {
    if bp % 100 == 0 {
        format!("{}%", bp / 100)
    } else {
        format!("{:.2}%", (bp as f64) / 100.0)
    }
}

pub fn quantity_display(milli: i64) -> String {
    if milli % 1000 == 0 {
        (milli / 1000).to_string()
    } else if milli % 100 == 0 {
        format!("{:.1}", (milli as f64) / 1000.0)
    } else if milli % 10 == 0 {
        format!("{:.2}", (milli as f64) / 1000.0)
    } else {
        format!("{:.3}", (milli as f64) / 1000.0)
    }
}

fn random_code() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

async fn resolve_items(
    db: &PgPool,
    tenant: Uuid,
    inputs: &[ItemInput],
) -> Result<Vec<ResolvedItem>, AppError> {
    let mut out = Vec::with_capacity(inputs.len());
    for it in inputs {
        let mut name = it.name.as_deref().map(str::trim).unwrap_or("").to_string();
        let mut description = it
            .description
            .as_deref()
            .map(|s| clean_text(s.trim()))
            .filter(|s| !s.is_empty());
        let mut unit_price = it.unit_price_cents;
        let mut product_id = it.product_id;
        if let Some(pid) = product_id {
            let row: Option<(String, Option<String>, i64)> = sqlx::query_as(
                "SELECT name, note, price_cents FROM products WHERE id = $1 AND tenant_id = $2",
            )
            .bind(pid)
            .bind(tenant)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
            let Some((pname, pnote, pprice)) = row else {
                return Err(AppError::Validation(
                    "One of the line items names a product this account does not have.".into(),
                ));
            };
            if name.is_empty() {
                name = pname;
            }
            if description.is_none() {
                description = pnote.filter(|s| !s.trim().is_empty());
            }
            if unit_price.is_none() {
                unit_price = Some(pprice);
            }
        }
        if name.is_empty() {
            return Err(AppError::Validation(
                "Every line needs a name — or pick a product.".into(),
            ));
        }
        let unit = unit_price.unwrap_or(0);
        if unit < 0 {
            return Err(AppError::Validation(
                "A line price cannot be negative.".into(),
            ));
        }
        let qty = parse_quantity_milli(it.quantity.as_ref())?;
        let line = line_total_cents(unit, qty);
        out.push(ResolvedItem {
            product_id,
            name,
            description,
            quantity_milli: qty,
            unit_price_cents: unit,
            line_total_cents: line,
        });
        let _ = &mut product_id;
    }
    Ok(out)
}

async fn insert_items(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    quote_id: Uuid,
    items: &[ResolvedItem],
) -> Result<(), sqlx::Error> {
    for (i, it) in items.iter().enumerate() {
        sqlx::query(
            "INSERT INTO quote_items
                (tenant_id, quote_id, position, product_id, name, description, quantity_milli,
                 unit_price_cents, line_total_cents)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
        )
        .bind(tenant)
        .bind(quote_id)
        .bind(i as i32)
        .bind(it.product_id)
        .bind(&it.name)
        .bind(&it.description)
        .bind(it.quantity_milli)
        .bind(it.unit_price_cents)
        .bind(it.line_total_cents)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

async fn next_quote_number(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
) -> Result<String, sqlx::Error> {
    // Serialize numbering per account inside the transaction.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("quote-number:{}", tenant))
        .execute(&mut **tx)
        .await?;
    let max: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(NULLIF(regexp_replace(quote_number, '\\D', '', 'g'), '')::bigint), 1000)
           FROM quotes WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_one(&mut **tx)
    .await?;
    Ok(format!("Q-{}", max + 1))
}

async fn contact_exists(db: &PgPool, tenant: Uuid, contact_id: Uuid) -> Result<(), AppError> {
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM contacts WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(contact_id)
    .bind(tenant)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    if !ok {
        return Err(AppError::Validation(
            "That contact does not exist in this account.".into(),
        ));
    }
    Ok(())
}

async fn check_deal_and_stage(
    db: &PgPool,
    tenant: Uuid,
    deal_id: Option<Uuid>,
    stage_id: Option<Uuid>,
) -> Result<(), AppError> {
    if let Some(did) = deal_id {
        let pipeline: Option<Uuid> = sqlx::query_scalar(
            "SELECT pipeline_id FROM opportunities WHERE id = $1 AND tenant_id = $2",
        )
        .bind(did)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?;
        let Some(pipeline) = pipeline else {
            return Err(AppError::Validation(
                "That deal does not exist in this account.".into(),
            ));
        };
        if let Some(sid) = stage_id {
            let ok: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pipeline_stages WHERE id = $1 AND pipeline_id = $2 AND tenant_id = $3)",
            )
            .bind(sid)
            .bind(pipeline)
            .bind(tenant)
            .fetch_one(db)
            .await
            .map_err(AppError::Database)?;
            if !ok {
                return Err(AppError::Validation(
                    "The chosen stage is not on the deal's pipeline.".into(),
                ));
            }
        }
    } else if stage_id.is_some() {
        return Err(AppError::Validation(
            "Pick a deal first — the stage an accepted quote moves to belongs to that deal's pipeline.".into(),
        ));
    }
    Ok(())
}

async fn add_event(
    db: &PgPool,
    q: &QuoteRow,
    kind: &str,
    message: Option<&str>,
    actor_name: Option<&str>,
    detail: Value,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO quote_events (tenant_id, quote_id, root_id, version, kind, message, actor_name, detail)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
         ON CONFLICT DO NOTHING
         RETURNING id",
    )
    .bind(q.tenant_id)
    .bind(q.id)
    .bind(q.root_id)
    .bind(q.version)
    .bind(kind)
    .bind(message)
    .bind(actor_name)
    .bind(detail)
    .fetch_optional(db)
    .await?;
    Ok(res.is_some())
}

async fn contact_event(
    db: &PgPool,
    tenant: Uuid,
    contact_id: Uuid,
    title: &str,
    event_type: &str,
    payload: Value,
) {
    let _ = sqlx::query(
        "INSERT INTO events (id, tenant_id, title, source, event_type, entity_type, entity_id, payload, created_at)
         VALUES (gen_random_uuid(), $1, $2, 'quote', $3, 'contact', $4, $5, NOW())",
    )
    .bind(tenant)
    .bind(title)
    .bind(event_type)
    .bind(contact_id)
    .bind(payload)
    .execute(db)
    .await;
}

async fn fire_trigger(db: &PgPool, tenant: Uuid, contact_id: Uuid, event: &str) {
    crate::events::dispatcher::dispatch_rule_event(
        db,
        tenant,
        event,
        Some("contact"),
        Some(contact_id),
    )
    .await;
}

/// Create a draft quote. The server calculates every total.
pub async fn create_quote(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    input: QuoteInput,
) -> Result<QuoteRow, AppError> {
    let contact_id = input
        .contact_id
        .ok_or_else(|| AppError::Validation("Choose the contact this quote is for.".into()))?;
    contact_exists(db, tenant, contact_id).await?;
    check_deal_and_stage(db, tenant, input.deal_id, input.accepted_stage_id).await?;
    let items = resolve_items(db, tenant, input.items.as_deref().unwrap_or(&[])).await?;
    let pairs: Vec<(i64, i64)> = items
        .iter()
        .map(|i| (i.unit_price_cents, i.quantity_milli))
        .collect();
    let tax_rate_bp = parse_tax_rate_bp(input.tax_rate_percent.as_ref())?;
    let discount_cents = input.discount_cents.unwrap_or(0);
    let totals = compute_totals(&pairs, discount_cents, tax_rate_bp)?;
    let currency = input
        .currency
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_uppercase())
        .unwrap_or_else(|| "USD".to_string());
    if currency.len() != 3 || !currency.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err(AppError::Validation(
            "The currency must be a 3-letter code such as USD.".into(),
        ));
    }
    let days = input.expires_in_days.unwrap_or(DEFAULT_EXPIRY_DAYS);
    if !(1..=3650).contains(&days) {
        return Err(AppError::Validation(
            "The expiry must be between 1 and 3650 days.".into(),
        ));
    }
    let expires_at = match input.expires_at {
        Some(t) => t,
        None => Utc::now() + Duration::days(days),
    };
    if expires_at <= Utc::now() {
        return Err(AppError::Validation(
            "The expiry date is in the past.".into(),
        ));
    }
    let notes = input
        .notes
        .as_deref()
        .map(|s| clean_text(s))
        .filter(|s| !s.trim().is_empty());
    let terms = input
        .terms
        .as_deref()
        .map(|s| clean_text(s))
        .filter(|s| !s.trim().is_empty());

    let id = Uuid::new_v4();
    let root_id = Uuid::new_v4();
    let code = random_code();
    let require_signature = input.require_signature.unwrap_or(false);
    let mut tx = db.begin().await.map_err(AppError::Database)?;
    let quote_number = next_quote_number(&mut tx, tenant)
        .await
        .map_err(AppError::Database)?;
    let row: QuoteRow = sqlx::query_as(
        "INSERT INTO quotes
            (id, tenant_id, contact_id, deal_id, root_id, version, quote_number, status, currency,
             discount_cents, tax_rate_bp, subtotal_cents, tax_cents, total_cents, notes, terms,
             public_code, accepted_stage_id, expires_at, created_by, require_signature)
         VALUES ($1,$2,$3,$4,$5,1,$6,'draft',$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(contact_id)
    .bind(input.deal_id)
    .bind(root_id)
    .bind(&quote_number)
    .bind(&currency)
    .bind(totals.discount_cents)
    .bind(totals.tax_rate_bp)
    .bind(totals.subtotal_cents)
    .bind(totals.tax_cents)
    .bind(totals.total_cents)
    .bind(&notes)
    .bind(&terms)
    .bind(&code)
    .bind(input.accepted_stage_id)
    .bind(expires_at)
    .bind(actor)
    .bind(require_signature)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    insert_items(&mut tx, tenant, id, &items)
        .await
        .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;
    let _ = add_event(db, &row, "created", None, None, json!({})).await;
    Ok(row)
}

pub async fn get_quote(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<QuoteRow, AppError> {
    sqlx::query_as::<_, QuoteRow>("SELECT * FROM quotes WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::NotFound("Quote not found".into()))
}

pub async fn get_items(
    db: &PgPool,
    tenant: Uuid,
    quote_id: Uuid,
) -> Result<Vec<ItemRow>, AppError> {
    sqlx::query_as::<_, ItemRow>(
        "SELECT * FROM quote_items WHERE quote_id = $1 AND tenant_id = $2 ORDER BY position, id",
    )
    .bind(quote_id)
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)
}

/// Clone a quote version into the next DRAFT version (same root, same public code, same number).
/// The new version carries the source's items, discount, tax rate, notes, terms, deal and stage;
/// the expiry is fresh (14 days from now unless the input sets one).
async fn clone_to_next_version(
    db: &PgPool,
    tenant: Uuid,
    source: &QuoteRow,
    input: &QuoteInput,
    actor: Option<Uuid>,
) -> Result<QuoteRow, AppError> {
    let existing_items = get_items(db, tenant, source.id).await?;
    let resolved: Vec<ResolvedItem> = if let Some(ref new_items) = input.items {
        resolve_items(db, tenant, new_items).await?
    } else {
        existing_items
            .iter()
            .map(|i| ResolvedItem {
                product_id: i.product_id,
                name: i.name.clone(),
                description: i.description.clone(),
                quantity_milli: i.quantity_milli,
                unit_price_cents: i.unit_price_cents,
                line_total_cents: i.line_total_cents,
            })
            .collect()
    };
    let pairs: Vec<(i64, i64)> = resolved
        .iter()
        .map(|i| (i.unit_price_cents, i.quantity_milli))
        .collect();
    let discount_cents = input.discount_cents.unwrap_or(source.discount_cents);
    let tax_rate_bp = match input.tax_rate_percent.as_ref() {
        Some(v) => parse_tax_rate_bp(Some(v))?,
        None => source.tax_rate_bp,
    };
    let totals = compute_totals(&pairs, discount_cents, tax_rate_bp)?;
    let contact_id = input.contact_id.unwrap_or(source.contact_id);
    contact_exists(db, tenant, contact_id).await?;
    let deal_id = input.deal_id.or(source.deal_id);
    let stage_id = input.accepted_stage_id.or(source.accepted_stage_id);
    check_deal_and_stage(db, tenant, deal_id, stage_id).await?;
    let notes = match &input.notes {
        Some(s) => {
            let c = clean_text(s);
            if c.trim().is_empty() {
                None
            } else {
                Some(c)
            }
        }
        None => source.notes.clone(),
    };
    let terms = match &input.terms {
        Some(s) => {
            let c = clean_text(s);
            if c.trim().is_empty() {
                None
            } else {
                Some(c)
            }
        }
        None => source.terms.clone(),
    };
    let currency = input
        .currency
        .as_deref()
        .map(|s| s.trim().to_uppercase())
        .filter(|s| s.len() == 3)
        .unwrap_or_else(|| source.currency.clone());
    let days = input.expires_in_days.unwrap_or(DEFAULT_EXPIRY_DAYS);
    if !(1..=3650).contains(&days) {
        return Err(AppError::Validation(
            "The expiry must be between 1 and 3650 days.".into(),
        ));
    }
    let expires_at = input
        .expires_at
        .unwrap_or_else(|| Utc::now() + Duration::days(days));
    if expires_at <= Utc::now() {
        return Err(AppError::Validation(
            "The expiry date is in the past.".into(),
        ));
    }

    let require_signature = input.require_signature.unwrap_or(source.require_signature);
    let new_id = Uuid::new_v4();
    let mut tx = db.begin().await.map_err(AppError::Database)?;
    let max_version: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(version), 0) FROM quotes WHERE root_id = $1 AND tenant_id = $2",
    )
    .bind(source.root_id)
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let version = max_version + 1;
    let row: QuoteRow = sqlx::query_as(
        "INSERT INTO quotes
            (id, tenant_id, contact_id, deal_id, root_id, version, parent_quote_id, quote_number,
             status, currency, discount_cents, tax_rate_bp, subtotal_cents, tax_cents, total_cents,
             notes, terms, public_code, accepted_stage_id, expires_at, created_by, require_signature)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'draft',$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21)
         RETURNING *",
    )
    .bind(new_id)
    .bind(tenant)
    .bind(contact_id)
    .bind(deal_id)
    .bind(source.root_id)
    .bind(version)
    .bind(source.id)
    .bind(&source.quote_number)
    .bind(&currency)
    .bind(totals.discount_cents)
    .bind(totals.tax_rate_bp)
    .bind(totals.subtotal_cents)
    .bind(totals.tax_cents)
    .bind(totals.total_cents)
    .bind(&notes)
    .bind(&terms)
    .bind(&source.public_code)
    .bind(stage_id)
    .bind(expires_at)
    .bind(actor)
    .bind(require_signature)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    insert_items(&mut tx, tenant, new_id, &resolved)
        .await
        .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;
    let _ = add_event(
        db,
        &row,
        "version",
        None,
        None,
        json!({ "from_quote_id": source.id, "from_version": source.version }),
    )
    .await;
    Ok(row)
}

/// Edit a quote. A DRAFT is changed in place. A SENT (or later) quote is locked: the edit creates
/// the next version as a draft, sharing the same customer link code.
pub async fn update_quote(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    id: Uuid,
    input: QuoteInput,
) -> Result<(QuoteRow, bool), AppError> {
    let current = get_quote(db, tenant, id).await?;
    if current.status != "draft" {
        let next = clone_to_next_version(db, tenant, &current, &input, actor).await?;
        return Ok((next, true));
    }
    let items = match input.items.as_ref() {
        Some(new_items) => resolve_items(db, tenant, new_items).await?,
        None => get_items(db, tenant, id)
            .await?
            .iter()
            .map(|i| ResolvedItem {
                product_id: i.product_id,
                name: i.name.clone(),
                description: i.description.clone(),
                quantity_milli: i.quantity_milli,
                unit_price_cents: i.unit_price_cents,
                line_total_cents: i.line_total_cents,
            })
            .collect(),
    };
    let pairs: Vec<(i64, i64)> = items
        .iter()
        .map(|i| (i.unit_price_cents, i.quantity_milli))
        .collect();
    let discount_cents = input.discount_cents.unwrap_or(current.discount_cents);
    let tax_rate_bp = match input.tax_rate_percent.as_ref() {
        Some(v) => parse_tax_rate_bp(Some(v))?,
        None => current.tax_rate_bp,
    };
    let totals = compute_totals(&pairs, discount_cents, tax_rate_bp)?;
    let contact_id = input.contact_id.unwrap_or(current.contact_id);
    contact_exists(db, tenant, contact_id).await?;
    let deal_id = input.deal_id.or(current.deal_id);
    let stage_id = input.accepted_stage_id.or(current.accepted_stage_id);
    check_deal_and_stage(db, tenant, deal_id, stage_id).await?;
    let notes = match &input.notes {
        Some(s) => {
            let c = clean_text(s);
            if c.trim().is_empty() {
                None
            } else {
                Some(c)
            }
        }
        None => current.notes.clone(),
    };
    let terms = match &input.terms {
        Some(s) => {
            let c = clean_text(s);
            if c.trim().is_empty() {
                None
            } else {
                Some(c)
            }
        }
        None => current.terms.clone(),
    };
    let currency = input
        .currency
        .as_deref()
        .map(|s| s.trim().to_uppercase())
        .filter(|s| s.len() == 3)
        .unwrap_or_else(|| current.currency.clone());
    let expires_at = if let Some(t) = input.expires_at {
        t
    } else if let Some(d) = input.expires_in_days {
        if !(1..=3650).contains(&d) {
            return Err(AppError::Validation(
                "The expiry must be between 1 and 3650 days.".into(),
            ));
        }
        Utc::now() + Duration::days(d)
    } else {
        current.expires_at
    };
    if expires_at <= Utc::now() {
        return Err(AppError::Validation(
            "The expiry date is in the past.".into(),
        ));
    }
    let mut tx = db.begin().await.map_err(AppError::Database)?;
    let row: QuoteRow = sqlx::query_as(
        "UPDATE quotes SET contact_id=$3, deal_id=$4, currency=$5, discount_cents=$6,
                tax_rate_bp=$7, subtotal_cents=$8, tax_cents=$9, total_cents=$10, notes=$11,
                terms=$12, accepted_stage_id=$13, expires_at=$14,
                require_signature=$15, updated_at=now()
          WHERE id=$1 AND tenant_id=$2 AND status='draft'
          RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(contact_id)
    .bind(deal_id)
    .bind(&currency)
    .bind(totals.discount_cents)
    .bind(totals.tax_rate_bp)
    .bind(totals.subtotal_cents)
    .bind(totals.tax_cents)
    .bind(totals.total_cents)
    .bind(&notes)
    .bind(&terms)
    .bind(stage_id)
    .bind(expires_at)
    .bind(input.require_signature.unwrap_or(current.require_signature))
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| {
        AppError::Conflict(
            "This quote was sent while you were editing it — save again to create a new version."
                .into(),
        )
    })?;
    sqlx::query("DELETE FROM quote_items WHERE quote_id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;
    insert_items(&mut tx, tenant, id, &items)
        .await
        .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;
    Ok((row, false))
}

/// Start the next draft version of a quote (no other change).
pub async fn revise_quote(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    id: Uuid,
) -> Result<QuoteRow, AppError> {
    let current = get_quote(db, tenant, id).await?;
    let empty = QuoteInput {
        contact_id: None,
        deal_id: None,
        notes: None,
        terms: None,
        expires_in_days: None,
        expires_at: None,
        currency: None,
        discount_cents: None,
        tax_rate_percent: None,
        accepted_stage_id: None,
        require_signature: None,
        items: None,
    };
    clone_to_next_version(db, tenant, &current, &empty, actor).await
}

/// Send a draft quote: locks it and returns the customer link. Sending the same quote twice is a
/// no-op that returns the same link (one `sent` event, one trigger).
pub async fn send_quote(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<QuoteRow, AppError> {
    let q = get_quote(db, tenant, id).await?;
    match q.status.as_str() {
        "draft" => {}
        "sent" | "viewed" => return Ok(q),
        other => {
            return Err(AppError::Conflict(format!(
            "This quote is {} — a sent quote cannot be sent again. Start a new version instead.",
            other
        )))
        }
    }
    if q.expires_at <= Utc::now() {
        return Err(AppError::Validation(
            "This quote's expiry date has passed — edit the expiry before sending.".into(),
        ));
    }
    if q.total_cents < 0 {
        return Err(AppError::Validation(
            "The quote total cannot be negative.".into(),
        ));
    }
    let updated: Option<QuoteRow> = sqlx::query_as(
        "UPDATE quotes SET status='sent', sent_at=now(), updated_at=now()
          WHERE id=$1 AND tenant_id=$2 AND status='draft' RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let row = match updated {
        Some(r) => r,
        None => get_quote(db, tenant, id).await?,
    };
    if let Ok(true) = add_event(db, &row, "sent", None, None, json!({})).await {
        let title = format!(
            "Quote {} sent — {}",
            row.quote_number,
            money(row.total_cents, &row.currency)
        );
        contact_event(
            db,
            tenant,
            row.contact_id,
            &title,
            "quote_sent",
            json!({ "quote_id": row.id, "version": row.version, "total_cents": row.total_cents }),
        )
        .await;
        fire_trigger(db, tenant, row.contact_id, "QuoteSent").await;
    }
    Ok(row)
}

/// The newest SENT version behind a customer code.
pub async fn find_by_code(db: &PgPool, code: &str) -> Result<Option<QuoteRow>, AppError> {
    let code = code.trim();
    if code.len() < 16 {
        return Ok(None);
    }
    let row: Option<QuoteRow> = sqlx::query_as(
        "SELECT * FROM quotes WHERE public_code = $1 AND status <> 'draft'
          ORDER BY version DESC LIMIT 1",
    )
    .bind(code)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    match row {
        Some(r) => Ok(Some(expire_if_due(db, r).await?)),
        None => Ok(None),
    }
}

/// Mark one quote expired if its date has passed (idempotent; fires QuoteExpired once).
pub async fn expire_if_due(db: &PgPool, q: QuoteRow) -> Result<QuoteRow, AppError> {
    if !matches!(q.status.as_str(), "sent" | "viewed") || q.expires_at > Utc::now() {
        return Ok(q);
    }
    let updated: Option<QuoteRow> = sqlx::query_as(
        "UPDATE quotes SET status='expired', updated_at=now()
          WHERE id=$1 AND tenant_id=$2 AND status IN ('sent','viewed') RETURNING *",
    )
    .bind(q.id)
    .bind(q.tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    match updated {
        Some(row) => {
            if let Ok(true) = add_event(db, &row, "expired", None, None, json!({})).await {
                let title = format!("Quote {} expired", row.quote_number);
                contact_event(
                    db,
                    row.tenant_id,
                    row.contact_id,
                    &title,
                    "quote_expired",
                    json!({ "quote_id": row.id, "total_cents": row.total_cents }),
                )
                .await;
                fire_trigger(db, row.tenant_id, row.contact_id, "QuoteExpired").await;
            }
            Ok(row)
        }
        None => Ok(q),
    }
}

/// A customer opened the quote page: sent → viewed, once per version.
pub async fn record_view(db: &PgPool, q: QuoteRow) -> Result<QuoteRow, AppError> {
    if q.status != "sent" {
        return Ok(q);
    }
    let updated: Option<QuoteRow> = sqlx::query_as(
        "UPDATE quotes SET status='viewed', viewed_at=now(), updated_at=now()
          WHERE id=$1 AND tenant_id=$2 AND status='sent' RETURNING *",
    )
    .bind(q.id)
    .bind(q.tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some(row) = updated else {
        return Ok(q);
    };
    if let Ok(true) = add_event(db, &row, "viewed", None, None, json!({})).await {
        let title = format!("Quote {} opened by the customer", row.quote_number);
        contact_event(
            db,
            row.tenant_id,
            row.contact_id,
            &title,
            "quote_viewed",
            json!({ "quote_id": row.id }),
        )
        .await;
        fire_trigger(db, row.tenant_id, row.contact_id, "QuoteViewed").await;
    }
    Ok(row)
}

pub enum AcceptOutcome {
    Accepted(QuoteRow),
    AlreadyAccepted(QuoteRow),
}

/// Accept a quote from the customer page. Refuses an expired or declined quote. Updates the deal's
/// value and moves it to the chosen stage; stops the quote follow-up; fires QuoteAccepted once.
pub async fn accept_by_code(
    state: &crate::AppState,
    code: &str,
    name: Option<&str>,
) -> Result<(AcceptOutcome, QuoteRow, Vec<ItemRow>), AppError> {
    // "Require signature" (Card 5): the plain Accept button is refused — the quote is accepted
    // when the signer signs on /sign/:code (which calls `accept_signed_by_code`).
    if let Some(d) = find_by_code_any(&state.db, code).await? {
        if d.require_signature && d.status != "accepted" {
            return Err(AppError::Conflict(
                "This quote needs a signature before it can be accepted. Open the signing link \
                 that was emailed to you, sign, and it will be accepted for you."
                    .into(),
            ));
        }
    }
    accept_inner(state, code, name).await
}

/// The signature door accepts a quote whose row says "Require signature".
pub async fn accept_signed_by_code(
    state: &crate::AppState,
    code: &str,
    name: Option<&str>,
) -> Result<(AcceptOutcome, QuoteRow, Vec<ItemRow>), AppError> {
    accept_inner(state, code, name).await
}

/// The newest version behind a code INCLUDING a draft (the signature gate reads the row before
/// the customer-door lookup, which hides drafts).
async fn find_by_code_any(db: &PgPool, code: &str) -> Result<Option<QuoteRow>, AppError> {
    let code = code.trim();
    if code.len() < 16 {
        return Ok(None);
    }
    sqlx::query_as::<_, QuoteRow>(
        "SELECT * FROM quotes WHERE public_code = $1 ORDER BY version DESC LIMIT 1",
    )
    .bind(code)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)
}

async fn accept_inner(
    state: &crate::AppState,
    code: &str,
    name: Option<&str>,
) -> Result<(AcceptOutcome, QuoteRow, Vec<ItemRow>), AppError> {
    let db = &state.db;
    let Some(q) = find_by_code(db, code).await? else {
        return Err(AppError::NotFound("Quote not found".into()));
    };
    let items = get_items(db, q.tenant_id, q.id).await?;
    match q.status.as_str() {
        "accepted" => return Ok((AcceptOutcome::AlreadyAccepted(q.clone()), q, items)),
        "declined" => {
            return Err(AppError::Conflict(
                "This quote was declined, so it can no longer be accepted.".into(),
            ))
        }
        "expired" => {
            return Err(AppError::Conflict(format!(
                "This quote expired on {} and can no longer be accepted.",
                q.expires_at.format("%B %-d, %Y")
            )))
        }
        "draft" => return Err(AppError::NotFound("Quote not found".into())),
        _ => {}
    }
    if q.expires_at <= Utc::now() {
        let _ = expire_if_due(db, q.clone()).await?;
        return Err(AppError::Conflict(format!(
            "This quote expired on {} and can no longer be accepted.",
            q.expires_at.format("%B %-d, %Y")
        )));
    }
    let name_clean = name
        .map(|s| crate::security::free_text::single_line(s, "Your name", 120))
        .transpose()?;
    let updated: Option<QuoteRow> = sqlx::query_as(
        "UPDATE quotes SET status='accepted', accepted_at=now(), accepted_name=$3, updated_at=now()
          WHERE id=$1 AND tenant_id=$2 AND status IN ('sent','viewed') AND expires_at > now()
          RETURNING *",
    )
    .bind(q.id)
    .bind(q.tenant_id)
    .bind(name_clean.as_deref())
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some(row) = updated else {
        // Someone else (or a double press) got there first.
        let fresh = get_quote(db, q.tenant_id, q.id).await?;
        if fresh.status == "accepted" {
            return Ok((AcceptOutcome::AlreadyAccepted(fresh.clone()), fresh, items));
        }
        return Err(AppError::Conflict(
            "This quote can no longer be accepted.".into(),
        ));
    };
    let first = matches!(
        add_event(db, &row, "accepted", None, name_clean.as_deref(), json!({})).await,
        Ok(true)
    );
    if first {
        let title = format!(
            "Quote {} accepted — {}",
            row.quote_number,
            money(row.total_cents, &row.currency)
        );
        contact_event(
            db,
            row.tenant_id,
            row.contact_id,
            &title,
            "quote_accepted",
            json!({
                "quote_id": row.id, "version": row.version, "total_cents": row.total_cents,
                "accepted_name": name_clean
            }),
        )
        .await;
        // STOP FIRST, THEN START: acceptance ends the quote follow-up before triggers are read.
        let _ = crate::automation::stop_rules::on_quote_event(
            db,
            row.tenant_id,
            row.contact_id,
            "quote_accepted",
            "they accepted the quote",
            "quote",
        )
        .await;
        if let Some(deal_id) = row.deal_id {
            if let Err(e) = apply_acceptance_to_deal(state, &row, deal_id).await {
                tracing::warn!(quote = %row.id, deal = %deal_id, error = %e,
                    "the accepted quote could not update its deal");
            }
        }
        fire_trigger(db, row.tenant_id, row.contact_id, "QuoteAccepted").await;
    }
    Ok((AcceptOutcome::Accepted(row.clone()), row, items))
}

async fn apply_acceptance_to_deal(
    state: &crate::AppState,
    q: &QuoteRow,
    deal_id: Uuid,
) -> Result<(), AppError> {
    let db = &state.db;
    let deal: Option<(Uuid, Option<Uuid>, Option<chrono::NaiveDate>)> = sqlx::query_as(
        "SELECT pipeline_id, stage_id, expected_close_date FROM opportunities
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(deal_id)
    .bind(q.tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some((pipeline_id, current_stage, _)) = deal else {
        return Ok(());
    };
    // The deal value follows the accepted quote total (cents → the deal's decimal value).
    sqlx::query(
        "UPDATE opportunities SET value = ($3::numeric / 100), currency = $4,
                updated_at = now(), last_activity_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(deal_id)
    .bind(q.tenant_id)
    .bind(q.total_cents)
    .bind(&q.currency)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    if let Some(stage_id) = q.accepted_stage_id {
        if Some(stage_id) != current_stage {
            let belongs: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pipeline_stages WHERE id=$1 AND pipeline_id=$2 AND tenant_id=$3)",
            )
            .bind(stage_id)
            .bind(pipeline_id)
            .bind(q.tenant_id)
            .fetch_one(db)
            .await
            .map_err(AppError::Database)?;
            if belongs {
                let actor = crate::deals::writer::Actor::system("accepted quote");
                let _ =
                    crate::deals::writer::move_stage(state, q.tenant_id, deal_id, stage_id, &actor)
                        .await?;
            }
        }
    }
    Ok(())
}

/// Decline a quote from the customer page (idempotent, refuses an accepted/expired quote).
pub async fn decline_by_code(
    db: &PgPool,
    code: &str,
    reason: Option<&str>,
) -> Result<QuoteRow, AppError> {
    let Some(q) = find_by_code(db, code).await? else {
        return Err(AppError::NotFound("Quote not found".into()));
    };
    match q.status.as_str() {
        "declined" => return Ok(q),
        "accepted" => {
            return Err(AppError::Conflict(
                "This quote was already accepted, so it cannot be declined.".into(),
            ))
        }
        "expired" => {
            return Err(AppError::Conflict(
                "This quote has expired, so it cannot be declined.".into(),
            ))
        }
        "draft" => return Err(AppError::NotFound("Quote not found".into())),
        _ => {}
    }
    if q.expires_at <= Utc::now() {
        let _ = expire_if_due(db, q.clone()).await?;
        return Err(AppError::Conflict(
            "This quote has expired, so it cannot be declined.".into(),
        ));
    }
    let reason_clean = reason
        .map(|s| crate::security::free_text::single_line(s, "Reason", 500))
        .transpose()?
        .filter(|s| !s.trim().is_empty());
    let updated: Option<QuoteRow> = sqlx::query_as(
        "UPDATE quotes SET status='declined', declined_at=now(), decline_reason=$3, updated_at=now()
          WHERE id=$1 AND tenant_id=$2 AND status IN ('sent','viewed') AND expires_at > now()
          RETURNING *",
    )
    .bind(q.id)
    .bind(q.tenant_id)
    .bind(reason_clean.as_deref())
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some(row) = updated else {
        let fresh = get_quote(db, q.tenant_id, q.id).await?;
        if fresh.status == "declined" {
            return Ok(fresh);
        }
        return Err(AppError::Conflict(
            "This quote can no longer be declined.".into(),
        ));
    };
    if let Ok(true) = add_event(
        db,
        &row,
        "declined",
        reason_clean.as_deref(),
        None,
        json!({}),
    )
    .await
    {
        let title = format!("Quote {} declined", row.quote_number);
        contact_event(
            db,
            row.tenant_id,
            row.contact_id,
            &title,
            "quote_declined",
            json!({ "quote_id": row.id, "reason": reason_clean }),
        )
        .await;
        let _ = crate::automation::stop_rules::on_quote_event(
            db,
            row.tenant_id,
            row.contact_id,
            "quote_declined",
            "they declined the quote",
            "quote",
        )
        .await;
        fire_trigger(db, row.tenant_id, row.contact_id, "QuoteDeclined").await;
    }
    Ok(row)
}

/// The customer asked a question on the quote page. Stored on the quote and the contact timeline.
pub async fn ask_question(
    db: &PgPool,
    code: &str,
    message: &str,
    name: Option<&str>,
) -> Result<(), AppError> {
    let Some(q) = find_by_code(db, code).await? else {
        return Err(AppError::NotFound("Quote not found".into()));
    };
    let msg = crate::security::free_text::single_line(message, "Question", 2000)?;
    if msg.trim().len() < 2 {
        return Err(AppError::Validation(
            "Write a question for us and we will get back to you.".into(),
        ));
    }
    let who = name
        .map(|s| crate::security::free_text::single_line(s, "Your name", 120))
        .transpose()?
        .filter(|s| !s.trim().is_empty());
    let _ = add_event(db, &q, "question", Some(&msg), who.as_deref(), json!({}))
        .await
        .map_err(AppError::Database)?;
    let title = format!("Question about quote {}", q.quote_number);
    contact_event(
        db,
        q.tenant_id,
        q.contact_id,
        &title,
        "quote_question",
        json!({ "quote_id": q.id, "message": msg, "from_name": who }),
    )
    .await;
    Ok(())
}

/// Expire every open quote whose date has passed (worker pass).
pub async fn expire_due(db: &PgPool) -> usize {
    let rows: Vec<QuoteRow> = match sqlx::query_as(
        "SELECT * FROM quotes WHERE status IN ('sent','viewed') AND expires_at <= now()
          ORDER BY expires_at LIMIT 500",
    )
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "quote expiry scan could not read quotes");
            return 0;
        }
    };
    let mut n = 0usize;
    for q in rows {
        if let Ok(_) = expire_if_due(db, q).await {
            n += 1;
        }
    }
    n
}

/// "Not accepted after the chosen number of days": start every active QuoteNotAccepted rule for
/// each open quote older than its days. One event per quote per rule (unique index), so a repeated
/// pass never starts the same follow-up twice.
pub async fn scan_not_accepted(db: &PgPool) -> usize {
    use crate::automation::models::{rule_columns, AutomationRule};
    let rules: Vec<AutomationRule> = match sqlx::query_as(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules
          WHERE trigger_type IN ('QuoteNotAccepted', 'quote.not_accepted')
            AND is_active IS NOT FALSE ORDER BY execution_count ASC"
    ))
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "quote not-accepted rules lookup failed");
            return 0;
        }
    };
    let mut fired = 0usize;
    for rule in &rules {
        let automations = crate::automation::engine::automations_enabled(db, rule.tenant_id).await;
        if !crate::automation::engine::rule_allowed(automations, rule) {
            continue;
        }
        let days = rule
            .trigger_config
            .get("days")
            .and_then(|v| v.as_i64())
            .unwrap_or(3)
            .clamp(1, 3650);
        let quotes: Vec<QuoteRow> = match sqlx::query_as(
            "SELECT * FROM quotes
              WHERE tenant_id = $1 AND status IN ('sent','viewed') AND sent_at IS NOT NULL
                AND sent_at <= now() - make_interval(days => $2::int)
                AND expires_at > now()
              ORDER BY sent_at ASC LIMIT 200",
        )
        .bind(rule.tenant_id)
        .bind(days as i32)
        .fetch_all(db)
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(rule = %rule.id, error = %e, "quote not-accepted candidate read failed");
                continue;
            }
        };
        for q in quotes {
            let inserted = match add_event(
                db,
                &q,
                "not_accepted",
                None,
                None,
                json!({ "rule_id": rule.id, "days": days }),
            )
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(quote = %q.id, error = %e, "quote not-accepted event failed");
                    false
                }
            };
            if !inserted {
                continue;
            }
            // Record the entry so the stop rules can close it when the quote is accepted.
            let _ = sqlx::query(
                "INSERT INTO automation_entries (id, tenant_id, rule_id, contact_id, entered_via)
                 VALUES ($1, $2, $3, $4, 'quote_not_accepted')
                 ON CONFLICT (rule_id, contact_id) DO NOTHING",
            )
            .bind(Uuid::new_v4())
            .bind(rule.tenant_id)
            .bind(rule.id)
            .bind(q.contact_id)
            .execute(db)
            .await;
            let title = format!(
                "Quote {} not accepted after {} day{} — follow-up started",
                q.quote_number,
                days,
                if days == 1 { "" } else { "s" }
            );
            contact_event(
                db,
                q.tenant_id,
                q.contact_id,
                &title,
                "quote_not_accepted",
                json!({ "quote_id": q.id, "rule_id": rule.id, "days": days }),
            )
            .await;
            match crate::automation::engine::fire_rule(
                db,
                rule,
                rule.tenant_id,
                "contact",
                q.contact_id,
                false,
            )
            .await
            {
                Ok(_) => fired += 1,
                Err(e) => {
                    tracing::warn!(rule = %rule.id, quote = %q.id, error = %e,
                        "quote not-accepted follow-up could not start");
                }
            }
        }
    }
    fired
}

/// The worker pass: expire due quotes, then start not-accepted follow-ups.
pub async fn run_scans(db: &PgPool) {
    let expired = expire_due(db).await;
    let started = scan_not_accepted(db).await;
    if expired + started > 0 {
        tracing::info!(expired, started, "quotes: scan pass");
    }
}

/// Every version number of a quote root (for the detail screen).
pub async fn versions_of(
    db: &PgPool,
    tenant: Uuid,
    root_id: Uuid,
) -> Result<
    Vec<(
        Uuid,
        i32,
        String,
        i64,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
    )>,
    AppError,
> {
    sqlx::query_as(
        "SELECT id, version, status, total_cents, sent_at, accepted_at
           FROM quotes WHERE tenant_id = $1 AND root_id = $2 ORDER BY version DESC",
    )
    .bind(tenant)
    .bind(root_id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)
}

/// Quote events (newest first) for the detail screen.
pub async fn events_of(
    db: &PgPool,
    tenant: Uuid,
    root_id: Uuid,
) -> Result<Vec<(String, Option<String>, Option<String>, i32, DateTime<Utc>)>, AppError> {
    sqlx::query_as(
        "SELECT kind, message, actor_name, version, created_at
           FROM quote_events WHERE tenant_id = $1 AND root_id = $2
          ORDER BY created_at DESC LIMIT 100",
    )
    .bind(tenant)
    .bind(root_id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)
}
