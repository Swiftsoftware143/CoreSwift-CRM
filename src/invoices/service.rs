//! Invoice records: create (from scratch or an accepted quote), totals, statuses, send, void, the
//! overdue scan and the JSON the console reads. Money is whole cents everywhere; the one arithmetic
//! is `quotes::service::compute_totals` so a quote and its invoice always agree to the cent.

use crate::errors::AppError;
pub use crate::quotes::service::{
    compute_totals, line_total_cents, money, parse_quantity_milli, parse_tax_rate_bp,
    quantity_display, tax_rate_label,
};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// The buyer-facing console domain — the base of every pay link.
pub const PUBLIC_BASE_URL: &str = "https://app.coreswiftcrm.com";
/// How far ahead an invoice is due unless the user picks a date.
pub const DEFAULT_DUE_DAYS: i64 = 14;
/// The statuses, in lifecycle order.
pub const STATUSES: [&str; 8] = [
    "draft",
    "sent",
    "viewed",
    "partly_paid",
    "paid",
    "overdue",
    "void",
    "refunded",
];
/// One open hosted charge per invoice is reused inside this window (a double press of Pay).
pub const PENDING_REUSE_MINUTES: i64 = 60;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct InvoiceRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub contact_id: Uuid,
    pub deal_id: Option<Uuid>,
    pub quote_id: Option<Uuid>,
    pub payment_link_id: Option<Uuid>,
    pub invoice_number: String,
    pub status: String,
    pub source: String,
    pub currency: String,
    pub discount_cents: i64,
    pub tax_rate_bp: i32,
    pub subtotal_cents: i64,
    pub tax_cents: i64,
    pub total_cents: i64,
    pub deposit_cents: i64,
    pub paid_cents: i64,
    pub refunded_cents: i64,
    pub coupon_id: Option<Uuid>,
    pub coupon_code: Option<String>,
    /// The affiliate the checkout carried (kanban t_7ed58583, Card 6E): the credit is decided
    /// from the invoice, so a later touch by another affiliate never rewrites a credited sale.
    pub affiliate_id: Option<Uuid>,
    pub affiliate_code: Option<String>,
    pub notes: Option<String>,
    pub terms: Option<String>,
    pub public_code: String,
    pub due_date: NaiveDate,
    pub sent_at: Option<DateTime<Utc>>,
    pub viewed_at: Option<DateTime<Utc>>,
    pub paid_at: Option<DateTime<Utc>>,
    pub voided_at: Option<DateTime<Utc>>,
    pub void_reason: Option<String>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct InvItemRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub invoice_id: Uuid,
    pub position: i32,
    pub product_id: Option<Uuid>,
    pub name: String,
    pub description: Option<String>,
    pub quantity_milli: i64,
    pub unit_price_cents: i64,
    pub line_total_cents: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PaymentRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub invoice_id: Uuid,
    pub amount_cents: i64,
    pub currency: String,
    pub kind: String,
    pub provider: Option<String>,
    pub provider_session_id: Option<String>,
    pub provider_txn_id: Option<String>,
    pub status: String,
    pub refunded_cents: i64,
    pub paid_at: Option<DateTime<Utc>>,
    pub note: Option<String>,
    pub recorded_by: Option<Uuid>,
    pub hosted_url: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct EventRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub invoice_id: Uuid,
    pub kind: String,
    pub message: Option<String>,
    pub actor_name: Option<String>,
    pub detail: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ItemInput {
    pub product_id: Option<Uuid>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub quantity: Option<Value>,
    pub unit_price_cents: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InvoiceInput {
    pub contact_id: Option<Uuid>,
    pub deal_id: Option<Uuid>,
    pub notes: Option<String>,
    pub terms: Option<String>,
    pub currency: Option<String>,
    pub discount_cents: Option<i64>,
    pub tax_rate_percent: Option<Value>,
    /// Either a whole amount in cents or a percent of the total — never both.
    pub deposit_cents: Option<i64>,
    pub deposit_percent: Option<Value>,
    pub due_date: Option<NaiveDate>,
    pub due_in_days: Option<i64>,
    pub items: Option<Vec<ItemInput>>,
    /// A discount code from this account's code book. The code picks the discount: the server
    /// prices it, and it never stacks with a typed discount_cents. An empty string removes the
    /// code already on a draft; leaving the field out keeps it.
    pub coupon_code: Option<String>,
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

fn clean_text(s: &str) -> String {
    crate::security::free_text::strip_nul(s)
}

pub fn random_code() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

pub fn status_label(s: &str) -> &'static str {
    match s {
        "draft" => "Draft",
        "sent" => "Sent",
        "viewed" => "Viewed",
        "partly_paid" => "Partly paid",
        "paid" => "Paid",
        "overdue" => "Overdue",
        "void" => "Void",
        "refunded" => "Refunded",
        _ => "Unknown",
    }
}

/// What is still owed: total − the money kept (paid − refunded), never below zero.
pub fn balance_cents(inv: &InvoiceRow) -> i64 {
    (inv.total_cents - inv.paid_cents + inv.refunded_cents).max(0)
}

/// The money actually kept on this invoice.
pub fn net_paid_cents(inv: &InvoiceRow) -> i64 {
    (inv.paid_cents - inv.refunded_cents).max(0)
}

/// The amount the customer page offers to charge now: the deposit while nothing has been paid and a
/// deposit is requested, otherwise whatever is left.
pub fn amount_due_now(inv: &InvoiceRow) -> i64 {
    let bal = balance_cents(inv);
    if inv.paid_cents == 0 && inv.deposit_cents > 0 && inv.deposit_cents <= bal {
        inv.deposit_cents
    } else {
        bal
    }
}

pub fn public_url(inv: &InvoiceRow) -> String {
    format!("{}/i/{}", PUBLIC_BASE_URL, inv.public_code)
}

pub fn invoice_json(inv: &InvoiceRow) -> Value {
    let balance = balance_cents(inv);
    json!({
        "id": inv.id,
        "contact_id": inv.contact_id,
        "deal_id": inv.deal_id,
        "quote_id": inv.quote_id,
        "payment_link_id": inv.payment_link_id,
        "invoice_number": inv.invoice_number,
        "status": inv.status,
        "status_label": status_label(&inv.status),
        "source": inv.source,
        "currency": inv.currency,
        "discount_cents": inv.discount_cents,
        "coupon_id": inv.coupon_id,
        "coupon_code": inv.coupon_code,
        "tax_rate_bp": inv.tax_rate_bp,
        "subtotal_cents": inv.subtotal_cents,
        "tax_cents": inv.tax_cents,
        "total_cents": inv.total_cents,
        "deposit_cents": inv.deposit_cents,
        "paid_cents": inv.paid_cents,
        "refunded_cents": inv.refunded_cents,
        "balance_cents": balance,
        "amount_due_now_cents": amount_due_now(inv),
        "notes": inv.notes,
        "terms": inv.terms,
        "public_code": inv.public_code,
        "public_url": public_url(inv),
        "due_date": inv.due_date,
        "sent_at": inv.sent_at,
        "viewed_at": inv.viewed_at,
        "paid_at": inv.paid_at,
        "voided_at": inv.voided_at,
        "void_reason": inv.void_reason,
        "created_at": inv.created_at,
        "updated_at": inv.updated_at,
    })
}

pub fn payment_json(p: &PaymentRow) -> Value {
    json!({
        "id": p.id,
        "invoice_id": p.invoice_id,
        "amount_cents": p.amount_cents,
        "currency": p.currency,
        "kind": p.kind,
        "provider": p.provider,
        "provider_session_id": p.provider_session_id,
        "provider_txn_id": p.provider_txn_id,
        "status": p.status,
        "refunded_cents": p.refunded_cents,
        "refundable_cents": (p.amount_cents - p.refunded_cents).max(0),
        "paid_at": p.paid_at,
        "note": p.note,
        "created_at": p.created_at,
    })
}

pub fn item_json(it: &InvItemRow) -> Value {
    json!({
        "id": it.id,
        "position": it.position,
        "product_id": it.product_id,
        "name": it.name,
        "description": it.description,
        "quantity_milli": it.quantity_milli,
        "quantity": quantity_display(it.quantity_milli),
        "unit_price_cents": it.unit_price_cents,
        "line_total_cents": it.line_total_cents,
    })
}

fn random_code_pub() -> String {
    random_code()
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
        let product_id = it.product_id;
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
        out.push(ResolvedItem {
            product_id,
            name,
            description,
            quantity_milli: qty,
            unit_price_cents: unit,
            line_total_cents: line_total_cents(unit, qty),
        });
    }
    Ok(out)
}

async fn insert_items(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    invoice_id: Uuid,
    items: &[ResolvedItem],
) -> Result<(), sqlx::Error> {
    for (i, it) in items.iter().enumerate() {
        sqlx::query(
            "INSERT INTO invoice_items
                (tenant_id, invoice_id, position, product_id, name, description, quantity_milli,
                 unit_price_cents, line_total_cents)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
        )
        .bind(tenant)
        .bind(invoice_id)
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

/// INV-1001, INV-1002 … serialized per account inside the transaction.
pub async fn next_invoice_number(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
) -> Result<String, sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("invoice-number:{}", tenant))
        .execute(&mut **tx)
        .await?;
    let max: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(NULLIF(regexp_replace(invoice_number, '\\D', '', 'g'), '')::bigint), 1000)
           FROM invoices WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_one(&mut **tx)
    .await?;
    Ok(format!("INV-{}", max + 1))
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

/// The contact's email, lower-cased — the buyer identity a per-buyer limit counts against.
async fn contact_email(db: &PgPool, tenant: Uuid, contact_id: Uuid) -> Option<String> {
    let got: Option<Option<String>> =
        sqlx::query_scalar("SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(tenant)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
    got.flatten()
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty())
}

async fn deal_exists(db: &PgPool, tenant: Uuid, deal_id: Uuid) -> Result<(), AppError> {
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM opportunities WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(deal_id)
    .bind(tenant)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    if !ok {
        return Err(AppError::Validation(
            "That deal does not exist in this account.".into(),
        ));
    }
    Ok(())
}

/// How a deposit was asked for: a whole amount in cents, or a percent of the total (rounded to the
/// nearest cent). Never both. Capped at the total.
pub fn resolve_deposit(
    total_cents: i64,
    deposit_cents: Option<i64>,
    deposit_percent: Option<&Value>,
) -> Result<i64, AppError> {
    if deposit_cents.is_some() && deposit_percent.is_some() {
        return Err(AppError::Validation(
            "Set the deposit as an amount OR a percent, not both.".into(),
        ));
    }
    let value = if let Some(c) = deposit_cents {
        if c < 0 {
            return Err(AppError::Validation(
                "The deposit cannot be negative.".into(),
            ));
        }
        c
    } else if let Some(v) = deposit_percent {
        let n: f64 = match v {
            Value::Number(n) => n.as_f64().ok_or_else(|| {
                AppError::Validation("The deposit percent must be a number.".into())
            })?,
            Value::String(s) => s
                .trim()
                .trim_end_matches('%')
                .trim()
                .parse::<f64>()
                .map_err(|_| {
                    AppError::Validation("The deposit percent must be a number.".into())
                })?,
            Value::Null => 0.0,
            _ => {
                return Err(AppError::Validation(
                    "The deposit percent must be a number.".into(),
                ))
            }
        };
        if !n.is_finite() || n < 0.0 || n > 100.0 {
            return Err(AppError::Validation(
                "The deposit percent must be between 0 and 100.".into(),
            ));
        }
        ((total_cents as i128) * (n * 100.0).round() as i128 + 5000) as i64 / 10000
    } else {
        0
    };
    if value > total_cents {
        return Err(AppError::Validation(
            "The deposit cannot be more than the invoice total.".into(),
        ));
    }
    Ok(value)
}

async fn due_date_of(input: &InvoiceInput) -> Result<NaiveDate, AppError> {
    if let Some(d) = input.due_date {
        return Ok(d);
    }
    let days = input.due_in_days.unwrap_or(DEFAULT_DUE_DAYS);
    if !(0..=3650).contains(&days) {
        return Err(AppError::Validation(
            "The due date must be between 0 and 3650 days from today.".into(),
        ));
    }
    Ok(Utc::now().date_naive() + Duration::days(days))
}

/// Create a draft invoice. Every total is calculated here from the stored lines.
pub async fn create_invoice(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    input: InvoiceInput,
) -> Result<InvoiceRow, AppError> {
    let contact_id = input
        .contact_id
        .ok_or_else(|| AppError::Validation("Choose the contact this invoice is for.".into()))?;
    contact_exists(db, tenant, contact_id).await?;
    if let Some(did) = input.deal_id {
        deal_exists(db, tenant, did).await?;
    }
    let items = resolve_items(db, tenant, input.items.as_deref().unwrap_or(&[])).await?;
    if items.is_empty() {
        return Err(AppError::Validation(
            "Add at least one line item before saving the invoice.".into(),
        ));
    }
    let pairs: Vec<(i64, i64)> = items
        .iter()
        .map(|i| (i.unit_price_cents, i.quantity_milli))
        .collect();
    let tax_rate_bp = parse_tax_rate_bp(input.tax_rate_percent.as_ref())?;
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
    let want_coupon: Option<String> = input
        .coupon_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    if want_coupon.is_some() && input.discount_cents.unwrap_or(0) > 0 {
        return Err(AppError::Validation(
            "A discount code sets the discount — clear the Discount amount, or leave the code \
             empty to give your own discount."
                .into(),
        ));
    }
    let buyer_email = contact_email(db, tenant, contact_id).await;
    let due_date = due_date_of(&input).await?;
    let notes = input
        .notes
        .as_deref()
        .map(clean_text)
        .filter(|s| !s.trim().is_empty());
    let terms = input
        .terms
        .as_deref()
        .map(clean_text)
        .filter(|s| !s.trim().is_empty());

    let id = Uuid::new_v4();
    let code = random_code_pub();
    let mut tx = db.begin().await.map_err(AppError::Database)?;
    // The code is locked, checked and priced INSIDE this transaction: two invoices racing the
    // last use of a code cannot both get it.
    let coupon_use: Option<crate::invoices::coupons::LockedCoupon> = match want_coupon.as_deref() {
        Some(raw) => {
            let scope = crate::invoices::coupons::PriceScope::Items {
                items: &items,
                currency: &currency,
            };
            Some(
                crate::invoices::coupons::lock_and_price(
                    &mut tx,
                    tenant,
                    raw,
                    scope,
                    buyer_email.as_deref(),
                    None,
                )
                .await?,
            )
        }
        None => None,
    };
    let discount_cents = match &coupon_use {
        Some(u) => u.discount_cents,
        None => input.discount_cents.unwrap_or(0),
    };
    let totals = compute_totals(&pairs, discount_cents, tax_rate_bp)?;
    if coupon_use.is_some() && totals.total_cents <= 0 {
        return Err(AppError::Validation(
            "That code covers the whole invoice, so there would be nothing to pay. \
             Use a smaller discount."
                .into(),
        ));
    }
    let deposit_cents = resolve_deposit(
        totals.total_cents,
        input.deposit_cents,
        input.deposit_percent.as_ref(),
    )?;
    let number = next_invoice_number(&mut tx, tenant)
        .await
        .map_err(AppError::Database)?;
    let row: InvoiceRow = sqlx::query_as(
        "INSERT INTO invoices
            (id, tenant_id, contact_id, deal_id, invoice_number, status, source, currency,
             discount_cents, tax_rate_bp, subtotal_cents, tax_cents, total_cents, deposit_cents,
             notes, terms, public_code, due_date, created_by, coupon_id, coupon_code)
         VALUES ($1,$2,$3,$4,$5,'draft','manual',$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(contact_id)
    .bind(input.deal_id)
    .bind(&number)
    .bind(&currency)
    .bind(totals.discount_cents)
    .bind(totals.tax_rate_bp)
    .bind(totals.subtotal_cents)
    .bind(totals.tax_cents)
    .bind(totals.total_cents)
    .bind(deposit_cents)
    .bind(&notes)
    .bind(&terms)
    .bind(&code)
    .bind(due_date)
    .bind(actor)
    .bind(coupon_use.as_ref().map(|u| u.coupon.id))
    .bind(coupon_use.as_ref().map(|u| u.coupon.code.clone()))
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    insert_items(&mut tx, tenant, id, &items)
        .await
        .map_err(AppError::Database)?;
    if let Some(locked) = &coupon_use {
        crate::invoices::coupons::spend(
            &mut tx,
            tenant,
            locked,
            id,
            Some(contact_id),
            buyer_email.as_deref().unwrap_or(""),
            totals.total_cents,
        )
        .await?;
    }
    tx.commit().await.map_err(AppError::Database)?;
    let _ = add_event(
        db,
        &row,
        "created",
        Some("Invoice created"),
        None,
        json!({}),
    )
    .await;
    if let Some(locked) = &coupon_use {
        let _ = add_event(
            db,
            &row,
            "note",
            Some(&format!(
                "Discount code {} applied — {} off ({} before, {} to pay)",
                locked.coupon.code,
                money(locked.discount_cents, &row.currency),
                money(row.subtotal_cents, &row.currency),
                money(row.total_cents, &row.currency)
            )),
            None,
            json!({
                "coupon_id": locked.coupon.id,
                "code": locked.coupon.code,
                "discount_cents": locked.discount_cents,
                "pre_discount_cents": row.subtotal_cents,
                "total_cents": row.total_cents
            }),
        )
        .await;
        crate::invoices::coupons::fire_coupon_applied(db, tenant, contact_id, &locked.coupon).await;
    }
    Ok(row)
}

/// Create a draft invoice from an ACCEPTED quote: same contact, deal, lines, discount, tax and
/// totals. The quote keeps its link and stays accepted; one quote gets one live invoice.
pub async fn create_invoice_from_quote(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    quote_id: Uuid,
) -> Result<InvoiceRow, AppError> {
    let q: crate::quotes::service::QuoteRow =
        sqlx::query_as("SELECT * FROM quotes WHERE id = $1 AND tenant_id = $2")
            .bind(quote_id)
            .bind(tenant)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?
            .ok_or_else(|| AppError::NotFound("Quote not found".into()))?;
    if q.status != "accepted" {
        return Err(AppError::Conflict(format!(
            "Quote {} is {} — only an accepted quote can become an invoice.",
            q.quote_number,
            status_label(&q.status)
        )));
    }
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT invoice_number FROM invoices
          WHERE tenant_id = $1 AND quote_id = $2 AND status <> 'void'
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(tenant)
    .bind(quote_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    if let Some(num) = existing {
        return Err(AppError::Conflict(format!(
            "Quote {} already has invoice {}.",
            q.quote_number, num
        )));
    }
    let qitems: Vec<crate::quotes::service::ItemRow> =
        crate::quotes::service::get_items(db, tenant, quote_id).await?;
    let items: Vec<ResolvedItem> = qitems
        .iter()
        .map(|i| ResolvedItem {
            product_id: i.product_id,
            name: i.name.clone(),
            description: i.description.clone(),
            quantity_milli: i.quantity_milli,
            unit_price_cents: i.unit_price_cents,
            line_total_cents: i.line_total_cents,
        })
        .collect();
    if items.is_empty() {
        return Err(AppError::Validation(
            "That quote has no line items, so there is nothing to invoice.".into(),
        ));
    }
    let id = Uuid::new_v4();
    let code = random_code_pub();
    let due = Utc::now().date_naive() + Duration::days(DEFAULT_DUE_DAYS);
    let mut tx = db.begin().await.map_err(AppError::Database)?;
    let number = next_invoice_number(&mut tx, tenant)
        .await
        .map_err(AppError::Database)?;
    let row: InvoiceRow = sqlx::query_as(
        "INSERT INTO invoices
            (id, tenant_id, contact_id, deal_id, quote_id, invoice_number, status, source, currency,
             discount_cents, tax_rate_bp, subtotal_cents, tax_cents, total_cents, deposit_cents,
             notes, terms, public_code, due_date, created_by)
         VALUES ($1,$2,$3,$4,$5,$6,'draft','quote',$7,$8,$9,$10,$11,$12,0,$13,$14,$15,$16,$17)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(q.contact_id)
    .bind(q.deal_id)
    .bind(quote_id)
    .bind(&number)
    .bind(&q.currency)
    .bind(q.discount_cents)
    .bind(q.tax_rate_bp)
    .bind(q.subtotal_cents)
    .bind(q.tax_cents)
    .bind(q.total_cents)
    .bind(&q.notes)
    .bind(&q.terms)
    .bind(&code)
    .bind(due)
    .bind(actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    insert_items(&mut tx, tenant, id, &items)
        .await
        .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;
    let _ = add_event(
        db,
        &row,
        "created",
        Some(&format!("Created from accepted quote {}", q.quote_number)),
        None,
        json!({ "quote_id": quote_id, "quote_number": q.quote_number }),
    )
    .await;
    Ok(row)
}

pub async fn get_invoice(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<InvoiceRow, AppError> {
    sqlx::query_as::<_, InvoiceRow>("SELECT * FROM invoices WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::NotFound("Invoice not found".into()))
}

pub async fn find_by_code(db: &PgPool, code: &str) -> Result<Option<InvoiceRow>, AppError> {
    sqlx::query_as::<_, InvoiceRow>("SELECT * FROM invoices WHERE public_code = $1")
        .bind(code)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)
}

pub async fn get_items(
    db: &PgPool,
    tenant: Uuid,
    invoice_id: Uuid,
) -> Result<Vec<InvItemRow>, AppError> {
    sqlx::query_as::<_, InvItemRow>(
        "SELECT * FROM invoice_items WHERE invoice_id = $1 AND tenant_id = $2 ORDER BY position, id",
    )
    .bind(invoice_id)
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)
}

pub async fn list_invoices(
    db: &PgPool,
    tenant: Uuid,
    status: Option<&str>,
    contact_id: Option<Uuid>,
) -> Result<Vec<InvoiceRow>, AppError> {
    let status = status
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    if let Some(ref s) = status {
        if !STATUSES.contains(&s.as_str()) {
            return Err(AppError::Validation(format!(
                "status must be one of {}",
                STATUSES.join(", ")
            )));
        }
    }
    sqlx::query_as::<_, InvoiceRow>(
        "SELECT * FROM invoices
          WHERE tenant_id = $1
            AND ($2::text IS NULL OR status = $2)
            AND ($3::uuid IS NULL OR contact_id = $3)
          ORDER BY created_at DESC LIMIT 500",
    )
    .bind(tenant)
    .bind(status.as_deref())
    .bind(contact_id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)
}

/// Update a DRAFT invoice. A sent invoice is locked: void it and raise a new one (a paid customer
/// must never see the amount change under them).
pub async fn update_invoice(
    db: &PgPool,
    tenant: Uuid,
    _actor: Option<Uuid>,
    id: Uuid,
    input: InvoiceInput,
) -> Result<InvoiceRow, AppError> {
    let existing = get_invoice(db, tenant, id).await?;
    if existing.status != "draft" {
        return Err(AppError::Conflict(format!(
            "Invoice {} is {} — a sent invoice is locked. Void it and create a new one instead.",
            existing.invoice_number,
            status_label(&existing.status)
        )));
    }
    let contact_id = input.contact_id.unwrap_or(existing.contact_id);
    contact_exists(db, tenant, contact_id).await?;
    let deal_id = input.deal_id.or(existing.deal_id);
    if let Some(did) = deal_id {
        deal_exists(db, tenant, did).await?;
    }
    let items = match input.items.as_deref() {
        Some(list) => resolve_items(db, tenant, list).await?,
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
    if items.is_empty() {
        return Err(AppError::Validation(
            "Add at least one line item before saving the invoice.".into(),
        ));
    }
    let pairs: Vec<(i64, i64)> = items
        .iter()
        .map(|i| (i.unit_price_cents, i.quantity_milli))
        .collect();
    let tax_rate_bp = match input.tax_rate_percent.as_ref() {
        Some(v) => parse_tax_rate_bp(Some(v))?,
        None => existing.tax_rate_bp,
    };
    let currency = match input
        .currency
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(c) => {
            let up = c.to_uppercase();
            if up.len() != 3 || !up.chars().all(|ch| ch.is_ascii_alphabetic()) {
                return Err(AppError::Validation(
                    "The currency must be a 3-letter code such as USD.".into(),
                ));
            }
            up
        }
        None => existing.currency.clone(),
    };
    let due_date = match (input.due_date, input.due_in_days) {
        (Some(d), _) => d,
        (None, Some(days)) => {
            if !(0..=3650).contains(&days) {
                return Err(AppError::Validation(
                    "The due date must be between 0 and 3650 days from today.".into(),
                ));
            }
            Utc::now().date_naive() + Duration::days(days)
        }
        (None, None) => existing.due_date,
    };
    let notes = match &input.notes {
        Some(s) => {
            let c = clean_text(s);
            if c.trim().is_empty() {
                None
            } else {
                Some(c)
            }
        }
        None => existing.notes.clone(),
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
        None => existing.terms.clone(),
    };

    // ── the discount code ───────────────────────────────────────────────────────────────────────
    // Not sent = keep what the draft carries (re-priced on the new lines). "" = remove the code.
    // A code = price it; the same code keeps its one reserved use, a different code spends a new
    // use and gives the old one back.
    let requested: Option<Option<String>> = match input.coupon_code.as_deref() {
        None => None,
        Some(s) if s.trim().is_empty() => Some(None),
        Some(s) => Some(Some(crate::invoices::coupons::normalize_code(s)?)),
    };
    if matches!(&requested, Some(Some(_))) && input.discount_cents.unwrap_or(0) > 0 {
        return Err(AppError::Validation(
            "A discount code sets the discount — clear the Discount amount, or remove the code \
             to give your own discount."
                .into(),
        ));
    }
    let buyer_email = contact_email(db, tenant, contact_id).await;
    let mut coupon_id: Option<Uuid> = existing.coupon_id;
    let mut coupon_code: Option<String> = existing.coupon_code.clone();
    let mut discount_cents: i64 = input.discount_cents.unwrap_or(existing.discount_cents);
    let mut eligible_override: Option<i64> = None;
    let mut release_first = false;
    let mut new_coupon: Option<crate::invoices::coupons::LockedCoupon> = None;

    let mut tx = db.begin().await.map_err(AppError::Database)?;
    match &requested {
        Some(Some(code)) => {
            let same = existing.coupon_id.is_some()
                && existing
                    .coupon_code
                    .as_deref()
                    .map(|c| c.eq_ignore_ascii_case(code))
                    .unwrap_or(false);
            if same {
                let cid = existing.coupon_id.unwrap_or_default();
                match crate::invoices::coupons::reprice_invoice(db, tenant, cid, &items, &currency)
                    .await?
                {
                    Some((d, elig)) if elig > 0 => {
                        discount_cents = d;
                        eligible_override = Some(elig);
                        coupon_id = Some(cid);
                        coupon_code = Some(code.clone());
                    }
                    Some(_) => {
                        return Err(AppError::Validation(format!(
                            "The code {code} no longer applies to any line on this invoice — \
                             remove the code or add its product back."
                        )));
                    }
                    None => {
                        coupon_id = None;
                        coupon_code = None;
                        discount_cents = input.discount_cents.unwrap_or(0);
                        release_first = true;
                    }
                }
            } else {
                if existing.coupon_id.is_some() {
                    release_first = true;
                }
                let scope = crate::invoices::coupons::PriceScope::Items {
                    items: &items,
                    currency: &currency,
                };
                let locked = crate::invoices::coupons::lock_and_price(
                    &mut tx,
                    tenant,
                    code,
                    scope,
                    buyer_email.as_deref(),
                    Some(id),
                )
                .await?;
                discount_cents = locked.discount_cents;
                eligible_override = Some(locked.eligible_cents);
                coupon_id = Some(locked.coupon.id);
                coupon_code = Some(locked.coupon.code.clone());
                new_coupon = Some(locked);
            }
        }
        Some(None) => {
            coupon_id = None;
            coupon_code = None;
            discount_cents = input.discount_cents.unwrap_or(0);
            release_first = true;
        }
        None => {
            if let Some(cid) = existing.coupon_id {
                match crate::invoices::coupons::reprice_invoice(db, tenant, cid, &items, &currency)
                    .await?
                {
                    Some((d, elig)) if elig > 0 => {
                        discount_cents = d;
                        eligible_override = Some(elig);
                    }
                    Some(_) => {
                        return Err(AppError::Validation(format!(
                            "The code {} no longer applies to any line on this invoice — remove \
                             the code or add its product back.",
                            existing.coupon_code.clone().unwrap_or_default()
                        )));
                    }
                    None => {
                        coupon_id = None;
                        coupon_code = None;
                        discount_cents = input.discount_cents.unwrap_or(existing.discount_cents);
                        release_first = true;
                    }
                }
            }
        }
    }
    if release_first {
        crate::invoices::coupons::release_for_invoice(&mut tx, tenant, id).await;
    }
    let totals = compute_totals(&pairs, discount_cents, tax_rate_bp)?;
    if new_coupon.is_some() && totals.total_cents <= 0 {
        return Err(AppError::Validation(
            "That code covers the whole invoice, so there would be nothing to pay. \
             Use a smaller discount."
                .into(),
        ));
    }
    let deposit_cents = if input.deposit_cents.is_some() || input.deposit_percent.is_some() {
        resolve_deposit(
            totals.total_cents,
            input.deposit_cents,
            input.deposit_percent.as_ref(),
        )?
    } else {
        existing.deposit_cents.min(totals.total_cents)
    };
    let row: InvoiceRow = sqlx::query_as(
        "UPDATE invoices
            SET contact_id = $3, deal_id = $4, currency = $5, discount_cents = $6,
                tax_rate_bp = $7, subtotal_cents = $8, tax_cents = $9, total_cents = $10,
                deposit_cents = $11, notes = $12, terms = $13, due_date = $14,
                coupon_id = $15, coupon_code = $16, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 AND status = 'draft'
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
    .bind(deposit_cents)
    .bind(&notes)
    .bind(&terms)
    .bind(due_date)
    .bind(coupon_id)
    .bind(&coupon_code)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| {
        AppError::Conflict("That invoice is no longer a draft. Nothing was changed.".into())
    })?;
    sqlx::query("DELETE FROM invoice_items WHERE invoice_id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;
    insert_items(&mut tx, tenant, id, &items)
        .await
        .map_err(AppError::Database)?;
    if let Some(locked) = &new_coupon {
        crate::invoices::coupons::spend(
            &mut tx,
            tenant,
            locked,
            id,
            Some(contact_id),
            buyer_email.as_deref().unwrap_or(""),
            totals.total_cents,
        )
        .await?;
    } else if coupon_id.is_some() {
        crate::invoices::coupons::amend_redemption(
            &mut tx,
            tenant,
            id,
            totals.discount_cents,
            eligible_override.unwrap_or(totals.subtotal_cents),
            totals.total_cents,
        )
        .await;
    }
    tx.commit().await.map_err(AppError::Database)?;
    if let Some(locked) = &new_coupon {
        let _ = add_event(
            db,
            &row,
            "note",
            Some(&format!(
                "Discount code {} applied — {} off ({} before, {} to pay)",
                locked.coupon.code,
                money(locked.discount_cents, &row.currency),
                money(row.subtotal_cents, &row.currency),
                money(row.total_cents, &row.currency)
            )),
            None,
            json!({
                "coupon_id": locked.coupon.id,
                "code": locked.coupon.code,
                "discount_cents": locked.discount_cents,
                "pre_discount_cents": row.subtotal_cents,
                "total_cents": row.total_cents
            }),
        )
        .await;
        crate::invoices::coupons::fire_coupon_applied(db, tenant, contact_id, &locked.coupon).await;
    }
    Ok(row)
}

/// Delete a DRAFT invoice. A sent invoice is voided instead, never deleted.
pub async fn delete_invoice(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<(), AppError> {
    let inv = get_invoice(db, tenant, id).await?;
    if inv.status != "draft" {
        return Err(AppError::Conflict(format!(
            "Invoice {} is {} — a sent invoice cannot be deleted. Void it instead.",
            inv.invoice_number,
            status_label(&inv.status)
        )));
    }
    let mut tx = db.begin().await.map_err(AppError::Database)?;
    // The use the draft was holding goes back to the code before the row (and its redemption
    // row, which cascades) disappears.
    crate::invoices::coupons::release_for_invoice(&mut tx, tenant, id).await;
    sqlx::query("DELETE FROM invoices WHERE id = $1 AND tenant_id = $2 AND status = 'draft'")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;
    Ok(())
}

/// Send an invoice: lock it, open the customer page, start the InvoiceSent trigger and email the
/// customer the page link. Sending an already-sent invoice answers the same row (no second email,
/// no second trigger — the once-index is the guard).
pub async fn send_invoice(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<InvoiceRow, AppError> {
    let inv = get_invoice(db, tenant, id).await?;
    match inv.status.as_str() {
        "draft" => {}
        "sent" | "viewed" | "partly_paid" | "overdue" => return Ok(inv),
        "paid" => {
            return Err(AppError::Conflict(format!(
                "Invoice {} is already paid.",
                inv.invoice_number
            )))
        }
        "void" => {
            return Err(AppError::Conflict(format!(
                "Invoice {} was voided and cannot be sent.",
                inv.invoice_number
            )))
        }
        "refunded" => {
            return Err(AppError::Conflict(format!(
                "Invoice {} was refunded and cannot be sent again.",
                inv.invoice_number
            )))
        }
        _ => {}
    }
    let row: InvoiceRow = sqlx::query_as(
        "UPDATE invoices SET status = 'sent', sent_at = NOW(), updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 AND status = 'draft' RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::Conflict("That invoice is no longer a draft.".into()))?;
    let first = add_event(
        db,
        &row,
        "sent",
        Some(&format!("Sent — customer page {}", public_url(&row))),
        None,
        json!({}),
    )
    .await
    .unwrap_or(false);
    if first {
        fire_trigger(db, tenant, row.contact_id, "InvoiceSent").await;
        crate::invoices::payments::email_customer_invoice(db, &row).await;
        contact_event(
            db,
            tenant,
            row.contact_id,
            &format!(
                "Invoice {} sent — {} due {}",
                row.invoice_number,
                money(row.total_cents, &row.currency),
                row.due_date
            ),
            "invoice_sent",
            json!({ "invoice_id": row.id, "invoice_number": row.invoice_number }),
        )
        .await;
    }
    Ok(row)
}

/// Void a sent invoice instead of deleting it. Any open hosted charge is expired so nothing can be
/// paid on a voided invoice.
pub async fn void_invoice(
    db: &PgPool,
    tenant: Uuid,
    actor_name: Option<&str>,
    id: Uuid,
    reason: Option<&str>,
) -> Result<InvoiceRow, AppError> {
    let inv = get_invoice(db, tenant, id).await?;
    if inv.status == "void" {
        return Ok(inv);
    }
    if inv.status == "paid" || inv.status == "refunded" || inv.paid_cents > inv.refunded_cents {
        return Err(AppError::Conflict(format!(
            "Invoice {} has money against it ({} paid) and cannot be voided — record a refund instead.",
            inv.invoice_number,
            money(inv.paid_cents, &inv.currency)
        )));
    }
    let reason = reason
        .map(clean_text)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Voided".to_string());
    let row: InvoiceRow = sqlx::query_as(
        "UPDATE invoices
            SET status = 'void', voided_at = NOW(), void_reason = $3, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 AND status NOT IN ('paid','refunded','void')
          RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(&reason)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::Conflict("That invoice cannot be voided now.".into()))?;
    let _ = sqlx::query(
        "UPDATE invoice_payments SET status = 'expired', updated_at = NOW()
          WHERE invoice_id = $1 AND tenant_id = $2 AND status = 'pending'",
    )
    .bind(id)
    .bind(tenant)
    .execute(db)
    .await;
    // STOCK (kanban t_c794675f, Card 14): a checkout on a stock-tracked item reserved one unit when
    // it started. Voiding the invoice gives it back — the invoice will never be paid. A free-form
    // link, or an item whose stock is not tracked (NULL), changes nothing.
    if let Some(link_id) = row.payment_link_id {
        let _ = sqlx::query(
            "UPDATE products p
                SET stock_remaining = p.stock_remaining + 1
               FROM payment_links l
              WHERE l.id = $1 AND l.tenant_id = $2 AND l.product_id = p.id
                AND p.tenant_id = $2 AND p.stock_remaining IS NOT NULL",
        )
        .bind(link_id)
        .bind(tenant)
        .execute(db)
        .await;
    }
    // A code applied to this invoice gives its use back: the invoice will never be paid.
    if let Ok(mut ctx) = db.begin().await {
        if crate::invoices::coupons::release_for_invoice(&mut ctx, tenant, id).await {
            let _ = ctx.commit().await;
        }
    }
    let _ = add_event(
        db,
        &row,
        "void",
        Some(&format!("Voided — {}", reason)),
        actor_name,
        json!({ "reason": reason }),
    )
    .await;
    contact_event(
        db,
        tenant,
        row.contact_id,
        &format!("Invoice {} voided — {}", row.invoice_number, reason),
        "invoice_void",
        json!({ "invoice_id": row.id }),
    )
    .await;
    Ok(row)
}

/// Record a view from the customer page: sent → viewed, once.
pub async fn record_view(db: &PgPool, inv: InvoiceRow) -> Result<InvoiceRow, AppError> {
    if inv.status != "sent" {
        return Ok(inv);
    }
    let row: InvoiceRow = sqlx::query_as(
        "UPDATE invoices SET status = 'viewed', viewed_at = NOW(), updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 AND status = 'sent' RETURNING *",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    .unwrap_or(inv);
    let _ = add_event(
        db,
        &row,
        "viewed",
        Some("Customer opened the invoice page"),
        None,
        json!({}),
    )
    .await;
    Ok(row)
}

pub async fn add_event(
    db: &PgPool,
    inv: &InvoiceRow,
    kind: &str,
    message: Option<&str>,
    actor_name: Option<&str>,
    detail: Value,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO invoice_events (tenant_id, invoice_id, kind, message, actor_name, detail)
         VALUES ($1,$2,$3,$4,$5,$6)
         ON CONFLICT DO NOTHING
         RETURNING id",
    )
    .bind(inv.tenant_id)
    .bind(inv.id)
    .bind(kind)
    .bind(message)
    .bind(actor_name)
    .bind(detail)
    .fetch_optional(db)
    .await?;
    Ok(res.is_some())
}

pub async fn events_of(
    db: &PgPool,
    tenant: Uuid,
    invoice_id: Uuid,
) -> Result<Vec<EventRow>, AppError> {
    sqlx::query_as::<_, EventRow>(
        "SELECT * FROM invoice_events WHERE invoice_id = $1 AND tenant_id = $2
          ORDER BY created_at DESC, id LIMIT 200",
    )
    .bind(invoice_id)
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)
}

pub async fn payments_of(
    db: &PgPool,
    tenant: Uuid,
    invoice_id: Uuid,
) -> Result<Vec<PaymentRow>, AppError> {
    sqlx::query_as::<_, PaymentRow>(
        "SELECT * FROM invoice_payments WHERE invoice_id = $1 AND tenant_id = $2
          ORDER BY created_at DESC, id LIMIT 200",
    )
    .bind(invoice_id)
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)
}

pub async fn fire_trigger(db: &PgPool, tenant: Uuid, contact_id: Uuid, event: &str) {
    crate::events::dispatcher::dispatch_rule_event(
        db,
        tenant,
        event,
        Some("contact"),
        Some(contact_id),
    )
    .await;
}

/// Fire a workspace's automations for an event about something other than a contact (kanban
/// t_7ed58583: an affiliate payout has no contact — the subject is the affiliate). The entry
/// ledger keeps each rule to one run per subject.
pub async fn fire_trigger_entity(
    db: &PgPool,
    tenant: Uuid,
    event: &str,
    entity_type: &str,
    entity_id: Uuid,
) {
    crate::events::dispatcher::dispatch_rule_event(
        db,
        tenant,
        event,
        Some(entity_type),
        Some(entity_id),
    )
    .await;
}

pub async fn contact_event(
    db: &PgPool,
    tenant: Uuid,
    contact_id: Uuid,
    title: &str,
    event_type: &str,
    payload: Value,
) {
    let _ = sqlx::query(
        "INSERT INTO events (id, tenant_id, title, source, event_type, entity_type, entity_id, payload, created_at)
         VALUES (gen_random_uuid(), $1, $2, 'invoice', $3, 'contact', $4, $5, NOW())",
    )
    .bind(tenant)
    .bind(title)
    .bind(event_type)
    .bind(contact_id)
    .bind(payload)
    .execute(db)
    .await;
}

/// The overdue scan (worker, every minute): for every active InvoiceOverdue rule, an invoice past
/// its due date by the rule's chosen days (default 0) becomes Overdue, writes ONE overdue event for
/// that rule and starts the rule. A paid, void or refunded invoice is never picked — which is what
/// makes a paid invoice stop its overdue reminders.
pub async fn scan_overdue(db: &PgPool) -> usize {
    use crate::automation::models::{rule_columns, AutomationRule};
    let rules: Vec<AutomationRule> = match sqlx::query_as(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules
          WHERE trigger_type IN ('InvoiceOverdue', 'invoice.overdue')
            AND is_active IS NOT FALSE ORDER BY execution_count ASC"
    ))
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "invoice overdue rules lookup failed");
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
            .unwrap_or(0)
            .clamp(0, 3650);
        let invoices: Vec<InvoiceRow> = match sqlx::query_as(
            "SELECT * FROM invoices
              WHERE tenant_id = $1
                AND status IN ('sent','viewed','partly_paid','overdue')
                AND due_date <= (CURRENT_DATE - $2::int)
                AND (total_cents - paid_cents + refunded_cents) > 0
              ORDER BY due_date ASC LIMIT 200",
        )
        .bind(rule.tenant_id)
        .bind(days as i32)
        .fetch_all(db)
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(rule = %rule.id, error = %e, "invoice overdue candidate read failed");
                continue;
            }
        };
        for inv in invoices {
            let inserted = match add_event(
                db,
                &inv,
                "overdue",
                Some(&format!(
                    "Overdue — due {} ({} day{} past){}",
                    inv.due_date,
                    days.max(1),
                    if days == 1 { "" } else { "s" },
                    if days > 0 { "" } else { "" }
                )),
                None,
                json!({ "rule_id": rule.id, "days": days }),
            )
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(invoice = %inv.id, error = %e, "invoice overdue event failed");
                    false
                }
            };
            let _ = sqlx::query(
                "UPDATE invoices SET status = 'overdue', updated_at = NOW()
                  WHERE id = $1 AND tenant_id = $2 AND status IN ('sent','viewed','partly_paid')",
            )
            .bind(inv.id)
            .bind(inv.tenant_id)
            .execute(db)
            .await;
            if !inserted {
                continue;
            }
            let _ = sqlx::query(
                "INSERT INTO automation_entries (id, tenant_id, rule_id, contact_id, entered_via)
                 VALUES ($1, $2, $3, $4, 'invoice_overdue')
                 ON CONFLICT (rule_id, contact_id) DO NOTHING",
            )
            .bind(Uuid::new_v4())
            .bind(rule.tenant_id)
            .bind(rule.id)
            .bind(inv.contact_id)
            .execute(db)
            .await;
            contact_event(
                db,
                inv.tenant_id,
                inv.contact_id,
                &format!(
                    "Invoice {} is overdue — {} still owed",
                    inv.invoice_number,
                    money(balance_cents(&inv), &inv.currency)
                ),
                "invoice_overdue",
                json!({ "invoice_id": inv.id, "rule_id": rule.id, "days": days }),
            )
            .await;
            match crate::automation::engine::fire_rule(
                db,
                rule,
                rule.tenant_id,
                "contact",
                inv.contact_id,
                false,
            )
            .await
            {
                Ok(_) => fired += 1,
                Err(e) => {
                    tracing::warn!(rule = %rule.id, invoice = %inv.id, error = %e,
                        "invoice overdue follow-up could not start");
                }
            }
        }
    }
    fired
}

/// The worker pass.
pub async fn run_scans(db: &PgPool) {
    let overdue = scan_overdue(db).await;
    if overdue > 0 {
        tracing::info!(overdue, "invoices: scan pass");
    }
}

/// The label a receipt or a purchase row carries for this invoice: the first line's name, or the
/// invoice number.
pub async fn label_of(db: &PgPool, inv: &InvoiceRow) -> String {
    let first: Option<String> = sqlx::query_scalar(
        "SELECT name FROM invoice_items WHERE invoice_id = $1 AND tenant_id = $2
          ORDER BY position ASC, id ASC LIMIT 1",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    first
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| format!("Invoice {}", inv.invoice_number))
}

/// Human label for a status in a sentence.
pub fn status_sentence(status: &str) -> String {
    status_label(status).to_lowercase()
}

/// Format a date for a sentence.
pub fn date_label(d: NaiveDate) -> String {
    d.format("%b %-d, %Y").to_string()
}

/// Tax label helper for the page/handlers.
pub fn tax_label(bp: i32) -> String {
    tax_rate_label(bp)
}
