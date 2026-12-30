//! Order bumps and one-click upsells (kanban t_2cfbb71f, Card 6C) — the offer book, the money
//! step and the triggers.
//!
//! WHAT THIS MODULE OWNS
//!   * **The offer book** — `checkout_offers`: one row per offer on ONE payment link of ONE
//!     workspace, with its own copy (title, description, button label, decline label), its own
//!     price and an on/off switch. `kind = 'bump'` is a tick-box on the checkout's pay step ("Add
//!     the printed version, +$39") and its money goes into the SAME charge as the link's item.
//!     `kind = 'upsell'` is a follow-up offered AFTER the payment succeeded: one button that
//!     charges the card the buyer already used, through the processor's own handle.
//!   * **The money rules** — a bump is an invoice line of its own (`invoice_items.checkout_offer_id`),
//!     so the invoice total covers both items and ONE payment pays them together. An accepted
//!     upsell is its OWN invoice (`invoices.checkout_offer_id` + `parent_invoice_id`) with its own
//!     payment, receipt and refund path. Either way the revenue ledger gets its OWN purchase row
//!     (`purchases.checkout_offer_id`, `offer_kind`, `parent_purchase_id`), so the revenue report
//!     counts the original sale and each accepted offer exactly once.
//!   * **One charge per offer** — `checkout_offer_decisions` is unique per (offer, original
//!     invoice). The accept arm holds the original invoice's row lock across the whole decision,
//!     so a double tap waits, reads the first answer and charges nothing again.
//!   * **Declining never blocks anything** — an upsell is offered only after the original invoice
//!     is PAID; a decline writes one row, voids nothing that was paid, and the original purchase,
//!     receipt and delivery stand.
//!   * **No card data** — the only card-shaped thing here is `invoice_payments.vault_id`: the
//!     processor's own handle for the card the buyer already used (NMI Customer Vault), written
//!     from the processor's answer. A rail that cannot charge a stored card (EPI, or a card that
//!     was never kept) refuses cleanly and the offer is then paid on a normal payment page.
//!   * **The triggers** — `BumpAccepted`, `UpsellAccepted`, `UpsellDeclined`; each fires ONCE per
//!     contact per rule through the automation entry ledger, and a rule may name the offer it
//!     watches (`trigger_config.offer_id`).

use crate::errors::AppError;
use crate::invoices::service::{self, InvoiceRow, PaymentRow};
use crate::payment_processors::adapters;
use crate::payment_processors::slots::{self, Slot};
use crate::AppState;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

pub const KIND_BUMP: &str = "bump";
pub const KIND_UPSELL: &str = "upsell";
pub const DEFAULT_BUTTON_LABEL: &str = "Yes, add it";
pub const DEFAULT_DECLINE_LABEL: &str = "No thanks";
/// A checkout may tick this many bumps at most — a guard, not a business rule.
const MAX_BUMPS_PER_CHECKOUT: usize = 5;
const MAX_PRICE_CENTS: i64 = 10_000_000;

/// An offer exactly as stored (see migrations/353_checkout_offers.sql).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OfferRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    /// The link this offer hangs off; NULL when it hangs off a PRODUCT instead (Card 13).
    pub payment_link_id: Option<Uuid>,
    /// Card 13: the product this offer is offered WITH (every link selling it).
    pub host_product_id: Option<Uuid>,
    pub kind: String,
    pub product_id: Option<Uuid>,
    pub title: String,
    pub description: Option<String>,
    pub price_cents: i64,
    pub button_label: Option<String>,
    pub decline_label: Option<String>,
    pub position: i32,
    pub is_active: bool,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One offer's answer for one original invoice.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DecisionRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub offer_id: Uuid,
    pub offer_kind: String,
    pub original_invoice_id: Uuid,
    pub contact_id: Option<Uuid>,
    pub state: String,
    pub title: String,
    pub price_cents: i64,
    pub refunded_cents: i64,
    pub charge_invoice_id: Option<Uuid>,
    pub purchase_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// `None` = the field was not sent (keep what is stored); `Some(None)` = sent as null (clear it).
fn double_opt<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Ok(Some(Option::<T>::deserialize(d)?))
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct OfferInput {
    #[serde(default)]
    pub payment_link_id: Option<Uuid>,
    /// Card 13: the product this offer is offered with (instead of one link).
    #[serde(default)]
    pub host_product_id: Option<Uuid>,
    /// `bump` or `upsell`.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "double_opt")]
    pub product_id: Option<Option<Uuid>>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "double_opt")]
    pub description: Option<Option<String>>,
    #[serde(default)]
    pub price_cents: Option<i64>,
    #[serde(default, deserialize_with = "double_opt")]
    pub button_label: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_opt")]
    pub decline_label: Option<Option<String>>,
    #[serde(default)]
    pub position: Option<i32>,
    #[serde(default)]
    pub is_active: Option<bool>,
}

fn one_line(raw: &str, max: usize) -> String {
    let clean = crate::security::free_text::strip_nul(raw);
    let joined: String = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.chars().take(max).collect()
}

fn opt_text(v: &Option<String>, max: usize) -> Option<String> {
    v.as_deref()
        .map(|s| one_line(s, max))
        .filter(|s| !s.is_empty())
}

// ── the offer book ──────────────────────────────────────────────────────────────────────────────

pub fn offer_json(
    o: &OfferRow,
    currency: &str,
    link_label: Option<&str>,
    product_name: Option<&str>,
) -> Value {
    json!({
        "id": o.id,
        "payment_link_id": o.payment_link_id,
        "host_product_id": o.host_product_id,
        "link_label": link_label,
        "kind": o.kind,
        "kind_label": if o.kind == KIND_BUMP {
            "Order bump (tick-box on the checkout)"
        } else {
            "One-click upsell (after the payment)"
        },
        "product_id": o.product_id,
        "product_name": product_name,
        "title": o.title,
        "description": o.description,
        "price_cents": o.price_cents,
        "price_label": service::money(o.price_cents, currency),
        "button_label": o.button_label.clone().unwrap_or_else(|| DEFAULT_BUTTON_LABEL.to_string()),
        "decline_label": o.decline_label.clone().unwrap_or_else(|| DEFAULT_DECLINE_LABEL.to_string()),
        "position": o.position,
        "is_active": o.is_active,
        "created_at": o.created_at,
        "updated_at": o.updated_at,
    })
}

pub async fn list_offers(db: &PgPool, tenant: Uuid) -> Result<Vec<Value>, AppError> {
    let rows: Vec<OfferRow> = sqlx::query_as(
        "SELECT * FROM checkout_offers WHERE tenant_id = $1
          ORDER BY payment_link_id, kind, position ASC, created_at ASC",
    )
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let mut out = Vec::with_capacity(rows.len());
    for o in &rows {
        out.push(offer_json_detail(db, o).await?);
    }
    Ok(out)
}

/// One offer with the link's label/currency and the product name painted beside it.
pub async fn offer_json_detail(db: &PgPool, o: &OfferRow) -> Result<Value, AppError> {
    let link: Option<(String, String)> = match o.payment_link_id {
        Some(lid) => sqlx::query_as(
            "SELECT label, currency FROM payment_links WHERE id = $1 AND tenant_id = $2",
        )
        .bind(lid)
        .bind(o.tenant_id)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?,
        None => None,
    };
    let pname: Option<String> = match o.product_id {
        Some(pid) => sqlx::query_scalar::<_, String>(
            "SELECT name FROM products WHERE id = $1 AND tenant_id = $2",
        )
        .bind(pid)
        .bind(o.tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten(),
        None => None,
    };
    let host_label: Option<(String, String)> = match (link.is_none(), o.host_product_id) {
        (true, Some(hid)) => sqlx::query_as(
            "SELECT 'Item: ' || name, currency FROM products WHERE id = $1 AND tenant_id = $2",
        )
        .bind(hid)
        .bind(o.tenant_id)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?,
        _ => None,
    };
    let (label, currency) = link
        .or(host_label)
        .unwrap_or_else(|| (String::new(), "USD".to_string()));
    Ok(offer_json(
        o,
        &currency,
        if label.trim().is_empty() {
            None
        } else {
            Some(label.as_str())
        },
        pname.as_deref(),
    ))
}

pub async fn get_offer(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<OfferRow, AppError> {
    sqlx::query_as::<_, OfferRow>("SELECT * FROM checkout_offers WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::NotFound("That offer was not found.".into()))
}

/// Active offers of one link, in display order (the buyer-facing read).
pub async fn active_offers_for_link(
    db: &PgPool,
    tenant: Uuid,
    link_id: Uuid,
    kind: &str,
) -> Result<Vec<OfferRow>, AppError> {
    sqlx::query_as::<_, OfferRow>(
        "SELECT * FROM checkout_offers
          WHERE tenant_id = $1 AND kind = $3 AND is_active IS TRUE
            AND (payment_link_id = $2
                 OR (payment_link_id IS NULL AND host_product_id =
                     (SELECT product_id FROM payment_links WHERE id = $2 AND tenant_id = $1)))
          ORDER BY position ASC, created_at ASC",
    )
    .bind(tenant)
    .bind(link_id)
    .bind(kind)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)
}

fn valid_kind(raw: &str) -> Result<String, AppError> {
    let k = raw.trim().to_lowercase();
    if k == KIND_BUMP || k == KIND_UPSELL {
        Ok(k)
    } else {
        Err(AppError::Validation(
            "Choose an order bump (a tick-box on the checkout) or a one-click upsell (after the \
             payment)."
                .into(),
        ))
    }
}

fn valid_price(cents: i64) -> Result<i64, AppError> {
    if cents <= 0 {
        return Err(AppError::Validation(
            "Give the offer a price of at least $0.01.".into(),
        ));
    }
    if cents > MAX_PRICE_CENTS {
        return Err(AppError::Validation(
            "That price is too large for one offer.".into(),
        ));
    }
    Ok(cents)
}

async fn product_ok(
    db: &PgPool,
    tenant: Uuid,
    pid: Option<Uuid>,
) -> Result<Option<Uuid>, AppError> {
    let Some(pid) = pid else { return Ok(None) };
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM products WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(pid)
    .bind(tenant)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    if !exists {
        return Err(AppError::Validation(
            "That product is not on this account.".into(),
        ));
    }
    Ok(Some(pid))
}

pub async fn create_offer(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    input: OfferInput,
) -> Result<OfferRow, AppError> {
    let host_product_id = input.host_product_id;
    let link_id = match (input.payment_link_id, host_product_id) {
        (Some(l), _) => Some(l),
        (None, Some(_)) => None,
        (None, None) => {
            return Err(AppError::Validation(
                "Choose the payment link or the product this offer appears on.".into(),
            ))
        }
    };
    if let Some(lid) = link_id {
        let link: Option<(String, Uuid)> = sqlx::query_as(
            "SELECT label, tenant_id FROM payment_links WHERE id = $1 AND tenant_id = $2",
        )
        .bind(lid)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?;
        let Some((_, _)) = link else {
            return Err(AppError::Validation(
                "That payment link is not on this account.".into(),
            ));
        };
    }
    if let Some(hid) = host_product_id {
        let ok: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM products WHERE id = $1 AND tenant_id = $2")
                .bind(hid)
                .bind(tenant)
                .fetch_optional(db)
                .await
                .map_err(AppError::Database)?;
        if ok.is_none() {
            return Err(AppError::Validation(
                "That product is not on this account.".into(),
            ));
        }
    }
    let kind = valid_kind(input.kind.as_deref().unwrap_or(""))?;
    let title = opt_text(&input.title, 120).ok_or_else(|| {
        AppError::Validation("Give the offer a name, like 'Add the printed version'.".into())
    })?;
    let price_cents = valid_price(input.price_cents.unwrap_or(0))?;
    let product_id = product_ok(db, tenant, input.product_id.flatten()).await?;
    let description = opt_text(&input.description.clone().unwrap_or(None), 600);
    let button_label = input.button_label.and_then(|v| opt_text(&v, 60));
    let decline_label = input.decline_label.and_then(|v| opt_text(&v, 60));
    let row: OfferRow = sqlx::query_as(
        "INSERT INTO checkout_offers
            (tenant_id, payment_link_id, host_product_id, kind, product_id, title, description,
             price_cents, button_label, decline_label, position, is_active, created_by)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,COALESCE($11,0),COALESCE($12,true),$13)
         RETURNING *",
    )
    .bind(tenant)
    .bind(link_id)
    .bind(host_product_id)
    .bind(&kind)
    .bind(product_id)
    .bind(&title)
    .bind(&description)
    .bind(price_cents)
    .bind(&button_label)
    .bind(&decline_label)
    .bind(input.position)
    .bind(input.is_active)
    .bind(actor)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    Ok(row)
}

pub async fn update_offer(
    db: &PgPool,
    tenant: Uuid,
    id: Uuid,
    input: OfferInput,
) -> Result<OfferRow, AppError> {
    let existing = get_offer(db, tenant, id).await?;
    let title = match input.title.as_deref() {
        Some(raw) if !raw.trim().is_empty() => one_line(raw, 120),
        _ => existing.title.clone(),
    };
    let price_cents = match input.price_cents {
        Some(c) => valid_price(c)?,
        None => existing.price_cents,
    };
    let product_id = match input.product_id {
        Some(v) => product_ok(db, tenant, v).await?,
        None => existing.product_id,
    };
    let description = match input.description {
        Some(v) => opt_text(&v, 600),
        None => existing.description.clone(),
    };
    let button_label = match input.button_label {
        Some(v) => opt_text(&v, 60),
        None => existing.button_label.clone(),
    };
    let decline_label = match input.decline_label {
        Some(v) => opt_text(&v, 60),
        None => existing.decline_label.clone(),
    };
    let position = input.position.unwrap_or(existing.position);
    let is_active = input.is_active.unwrap_or(existing.is_active);
    let kind = match input.kind.as_deref() {
        Some(raw) if !raw.trim().is_empty() => valid_kind(raw)?,
        _ => existing.kind.clone(),
    };
    if kind != existing.kind {
        return Err(AppError::Validation(
            "An offer cannot change between a bump and an upsell — create a new offer instead."
                .into(),
        ));
    }
    let row: OfferRow = sqlx::query_as(
        "UPDATE checkout_offers
            SET title = $3, description = $4, price_cents = $5, product_id = $6,
                button_label = $7, decline_label = $8, position = $9, is_active = $10,
                updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(&title)
    .bind(&description)
    .bind(price_cents)
    .bind(product_id)
    .bind(&button_label)
    .bind(&decline_label)
    .bind(position)
    .bind(is_active)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    Ok(row)
}

/// Delete an offer that was never offered to a buyer. An offer with a decision or a purchase is
/// switched off instead — the ledger names it.
pub async fn delete_offer(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<(), AppError> {
    let _ = get_offer(db, tenant, id).await?;
    let used: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM checkout_offer_decisions WHERE tenant_id = $1 AND offer_id = $2)
              + (SELECT count(*) FROM purchases WHERE tenant_id = $1 AND checkout_offer_id = $2)",
    )
    .bind(tenant)
    .bind(id)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    if used > 0 {
        return Err(AppError::Conflict(
            "This offer has already been offered on a checkout — switch it off instead of deleting \
             it."
                .to_string(),
        ));
    }
    sqlx::query("DELETE FROM checkout_offers WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
    Ok(())
}

// ── the bump: ticked on the checkout, one invoice, one charge ───────────────────────────────────

/// The ticked bumps for one checkout, validated against THIS link: each must be an active bump
/// offer of the link. Returns the offers in display order. One plain sentence per refusal.
pub async fn resolve_bumps(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    link_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<OfferRow>, AppError> {
    let mut want: Vec<Uuid> = Vec::new();
    for id in ids {
        if !want.contains(id) {
            want.push(*id);
        }
    }
    if want.is_empty() {
        return Ok(Vec::new());
    }
    if want.len() > MAX_BUMPS_PER_CHECKOUT {
        return Err(AppError::Validation(
            "A checkout can add five offers at most.".into(),
        ));
    }
    let rows: Vec<OfferRow> = sqlx::query_as(
        "SELECT * FROM checkout_offers
          WHERE tenant_id = $1 AND kind = 'bump' AND is_active IS TRUE
            AND (payment_link_id = $2
                 OR (payment_link_id IS NULL AND host_product_id =
                     (SELECT product_id FROM payment_links WHERE id = $2 AND tenant_id = $1)))
            AND id = ANY($3)
          ORDER BY position ASC, created_at ASC",
    )
    .bind(tenant)
    .bind(link_id)
    .bind(&want)
    .fetch_all(&mut **tx)
    .await
    .map_err(AppError::Database)?;
    if rows.len() != want.len() {
        return Err(AppError::Validation(
            "One of the items added on this checkout is not available here. Nothing was charged."
                .into(),
        ));
    }
    Ok(rows)
}

/// Put the ticked bumps on the invoice as their own lines (after the link's own line). Their
/// money is in the same invoice and therefore in the same one charge.
pub async fn add_bump_items(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    invoice_id: Uuid,
    bumps: &[OfferRow],
) -> Result<(), AppError> {
    for (i, o) in bumps.iter().enumerate() {
        sqlx::query(
            "INSERT INTO invoice_items
                (tenant_id, invoice_id, position, product_id, name, description, quantity_milli,
                 unit_price_cents, line_total_cents, checkout_offer_id)
             VALUES ($1,$2,$3,$4,$5,$6,1000,$7,$7,$8)",
        )
        .bind(tenant)
        .bind(invoice_id)
        .bind(1 + i as i32)
        .bind(o.product_id)
        .bind(&o.title)
        .bind(&o.description)
        .bind(o.price_cents)
        .bind(o.id)
        .execute(&mut **tx)
        .await
        .map_err(AppError::Database)?;
    }
    Ok(())
}

// ── the upsell: after the payment, on the card the buyer already used ───────────────────────────

/// What the buyer's invoice page may offer after the payment: one entry per undecided upsell,
/// with the mode the processor can actually do (`one_click` or `pay_page`).
#[derive(Debug, Clone)]
pub struct UpsellView {
    pub offer: OfferRow,
    pub mode: &'static str,
    pub pay_url: Option<String>,
}

/// The stored card handle of the invoice's payment, when the processor kept one: (provider, vault).
pub async fn stored_card(db: &PgPool, tenant: Uuid, invoice_id: Uuid) -> Option<(String, String)> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT COALESCE(provider, ''), vault_id FROM invoice_payments
          WHERE invoice_id = $1 AND tenant_id = $2 AND kind = 'processor' AND status = 'succeeded'
            AND vault_id IS NOT NULL
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(invoice_id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    row
}

/// Does this offer belong to this invoice's checkout? Either it hangs off the invoice's own link,
/// or it hangs off the PRODUCT that link sells (Card 13: an offer offered with a product).
async fn offer_applies_to_invoice(db: &PgPool, inv: &InvoiceRow, offer: &OfferRow) -> bool {
    if offer.kind != KIND_UPSELL {
        return false;
    }
    if offer.payment_link_id.is_some() && offer.payment_link_id == inv.payment_link_id {
        return true;
    }
    if offer.payment_link_id.is_none() {
        if let (Some(host), Some(lid)) = (offer.host_product_id, inv.payment_link_id) {
            let prod: Option<Option<Uuid>> = sqlx::query_scalar(
                "SELECT product_id FROM payment_links WHERE id = $1 AND tenant_id = $2",
            )
            .bind(lid)
            .bind(inv.tenant_id)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
            return prod.flatten() == Some(host);
        }
    }
    false
}

/// The upsells the invoice page should show now (empty for anything but a paid link invoice).
pub async fn upsells_for_invoice(db: &PgPool, inv: &InvoiceRow) -> Vec<UpsellView> {
    if inv.status != "paid" {
        return Vec::new();
    }
    let Some(link_id) = inv.payment_link_id else {
        return Vec::new();
    };
    let offers = active_offers_for_link(db, inv.tenant_id, link_id, KIND_UPSELL)
        .await
        .unwrap_or_default();
    if offers.is_empty() {
        return Vec::new();
    }
    let decisions: Vec<DecisionRow> = sqlx::query_as(
        "SELECT * FROM checkout_offer_decisions
          WHERE tenant_id = $1 AND original_invoice_id = $2 AND offer_kind = 'upsell'",
    )
    .bind(inv.tenant_id)
    .bind(inv.id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let can_click = stored_card(db, inv.tenant_id, inv.id)
        .await
        .map(|(p, _)| adapters::supports_stored_charge(&p))
        .unwrap_or(false);
    let mut out = Vec::new();
    for o in offers {
        let d = decisions.iter().find(|d| d.offer_id == o.id);
        if let Some(d) = d {
            match d.state.as_str() {
                "accepted" | "declined" => continue,
                _ => {}
            }
        }
        // A pending decision is a pay page already made for this offer: show it again.
        if let Some(d) = d {
            if let Some(ci) = d.charge_invoice_id {
                let code: Option<String> = sqlx::query_scalar(
                    "SELECT public_code FROM invoices WHERE id = $1 AND tenant_id = $2",
                )
                .bind(ci)
                .bind(inv.tenant_id)
                .fetch_optional(db)
                .await
                .ok()
                .flatten();
                if let Some(code) = code {
                    out.push(UpsellView {
                        offer: o,
                        mode: "pay_page",
                        pay_url: Some(format!("/i/{code}")),
                    });
                    continue;
                }
            }
        }
        out.push(UpsellView {
            offer: o,
            mode: if can_click { "one_click" } else { "pay_page" },
            pay_url: None,
        });
    }
    out
}

fn still_paid(inv: &InvoiceRow) -> Result<(), AppError> {
    if inv.status != "paid" {
        return Err(AppError::Conflict(
            "This offer is shown once the payment for the order has gone through.".into(),
        ));
    }
    Ok(())
}

/// The buyer ACCEPTS a one-click upsell. One charge, on the card already used; a double tap
/// answers the first result and charges nothing again.
pub async fn accept_upsell(
    state: &AppState,
    code: &str,
    offer_id: Uuid,
) -> Result<Value, AppError> {
    let db = &state.db;
    let inv = service::find_by_code(db, code)
        .await?
        .ok_or_else(|| AppError::NotFound("That invoice was not found.".into()))?;
    let offer = get_offer(db, inv.tenant_id, offer_id).await?;
    if !offer_applies_to_invoice(db, &inv, &offer).await {
        return Err(AppError::NotFound(
            "That offer is not part of this order.".into(),
        ));
    }
    if !offer.is_active {
        return Err(AppError::Conflict(
            "That offer is no longer available.".into(),
        ));
    }
    still_paid(&inv)?;
    let vault = stored_card(db, inv.tenant_id, inv.id).await;

    let mut tx = db.begin().await.map_err(AppError::Database)?;
    // Serialize on the original invoice: a second press waits HERE, then reads the first answer.
    sqlx::query("SELECT id FROM invoices WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
        .bind(inv.id)
        .bind(inv.tenant_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;
    let existing: Option<DecisionRow> = sqlx::query_as(
        "SELECT * FROM checkout_offer_decisions
          WHERE tenant_id = $1 AND offer_id = $2 AND original_invoice_id = $3 FOR UPDATE",
    )
    .bind(inv.tenant_id)
    .bind(offer.id)
    .bind(inv.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    if let Some(d) = &existing {
        match d.state.as_str() {
            "accepted" => {
                tx.commit().await.map_err(AppError::Database)?;
                return accepted_answer(db, inv.tenant_id, offer.id, inv.id, true).await;
            }
            "declined" => {
                tx.rollback().await.ok();
                return Err(AppError::Conflict(
                    "You already said no to this offer for this order.".into(),
                ));
            }
            _ => {
                // A pay page for this offer is already open: hand back the same page.
                let url = match d.charge_invoice_id {
                    Some(ci) => pay_url_of(&mut tx, inv.tenant_id, ci).await?,
                    None => None,
                };
                tx.commit().await.map_err(AppError::Database)?;
                return Ok(json!({
                    "offer": d.title,
                    "state": "pending",
                    "mode": "pay_page",
                    "already": true,
                    "price_cents": d.price_cents,
                    "pay_url": url,
                }));
            }
        }
    }

    // The offer's OWN invoice (its own number, payment, receipt and refund path).
    let number = service::next_invoice_number(&mut tx, inv.tenant_id)
        .await
        .map_err(AppError::Database)?;
    let charge_code = service::random_code();
    let offer_inv: InvoiceRow = sqlx::query_as(
        "INSERT INTO invoices
            (id, tenant_id, contact_id, payment_link_id, invoice_number, status, source, currency,
             discount_cents, subtotal_cents, tax_cents, total_cents, deposit_cents, public_code,
             due_date, sent_at, checkout_offer_id, parent_invoice_id)
         VALUES ($1,$2,$3,NULL,$4,'sent','payment_link',$5,0,$6,0,$6,0,$7,CURRENT_DATE,NOW(),$8,$9)
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(inv.tenant_id)
    .bind(inv.contact_id)
    .bind(&number)
    .bind(&inv.currency)
    .bind(offer.price_cents)
    .bind(&charge_code)
    .bind(offer.id)
    .bind(inv.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    // The offer invoice's own line carries NO checkout_offer_id: the INVOICE names the offer
    // (invoices.checkout_offer_id), and only a bump's line is marked as one.
    sqlx::query(
        "INSERT INTO invoice_items
            (tenant_id, invoice_id, position, product_id, name, description, quantity_milli,
             unit_price_cents, line_total_cents)
         VALUES ($1,$2,0,$3,$4,$5,1000,$6,$6)",
    )
    .bind(inv.tenant_id)
    .bind(offer_inv.id)
    .bind(offer.product_id)
    .bind(&offer.title)
    .bind(&offer.description)
    .bind(offer.price_cents)
    .execute(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let decision: DecisionRow = sqlx::query_as(
        "INSERT INTO checkout_offer_decisions
            (tenant_id, offer_id, offer_kind, original_invoice_id, contact_id, state, title,
             price_cents, charge_invoice_id)
         VALUES ($1,$2,'upsell',$3,$4,'pending',$5,$6,$7) RETURNING *",
    )
    .bind(inv.tenant_id)
    .bind(offer.id)
    .bind(inv.id)
    .bind(inv.contact_id)
    .bind(&offer.title)
    .bind(offer.price_cents)
    .bind(offer_inv.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;

    // No stored card on a rail that can charge one → the offer is paid on its own normal page.
    let one_click = vault
        .as_ref()
        .map(|(p, _)| adapters::supports_stored_charge(p))
        .unwrap_or(false);
    if !one_click {
        tx.commit().await.map_err(AppError::Database)?;
        return Ok(json!({
            "offer": offer.title,
            "state": "pending",
            "mode": "pay_page",
            "already": false,
            "price_cents": offer.price_cents,
            "pay_url": format!("/i/{}", charge_code),
        }));
    }
    let (provider, vault_id) = vault.unwrap_or_else(|| (String::new(), String::new()));
    let slot: Slot = match slots::load(db, inv.tenant_id, &provider)
        .await
        .map_err(AppError::Database)?
        .filter(Slot::configured)
    {
        Some(s) => s,
        None => {
            tx.rollback().await.ok();
            return Err(AppError::ServiceUnavailable(format!(
                "{} is not connected on this workspace, so this offer cannot be charged here. \
                 Nothing was charged for the offer.",
                slots::provider_name(&provider)
            )));
        }
    };
    let payment: PaymentRow = sqlx::query_as(
        "INSERT INTO invoice_payments
            (tenant_id, invoice_id, amount_cents, currency, kind, provider, status)
         VALUES ($1,$2,$3,$4,'processor',$5,'pending') RETURNING *",
    )
    .bind(inv.tenant_id)
    .bind(offer_inv.id)
    .bind(offer.price_cents)
    .bind(&inv.currency)
    .bind(&provider)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;

    // THE charge: processor-side, on the handle it kept. Nothing was charged if this fails, so the
    // whole attempt (offer invoice, decision, pending payment) rolls back and the buyer may retry.
    let txn = match adapters::charge_stored(
        &slot,
        &vault_id,
        offer.price_cents,
        &inv.currency,
        &format!("Offer: {}", offer.title),
        &payment.id.to_string(),
    )
    .await
    {
        Ok(t) => t,
        Err(e) => {
            tx.rollback().await.ok();
            return Err(e);
        }
    };
    let paid: PaymentRow = sqlx::query_as(
        "UPDATE invoice_payments
            SET status = 'succeeded', provider_txn_id = $2, paid_at = COALESCE(paid_at, NOW()),
                updated_at = NOW()
          WHERE id = $1 RETURNING *",
    )
    .bind(payment.id)
    .bind(&txn)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let (offer_inv, outcome) =
        crate::invoices::payments::apply_succeeded_in_tx(&mut tx, &paid).await?;
    let purchase_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM purchases WHERE tenant_id = $1 AND source = 'invoice' AND external_ref = $2",
    )
    .bind(inv.tenant_id)
    .bind(offer_inv.id.to_string())
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    sqlx::query(
        "UPDATE checkout_offer_decisions
            SET state = 'accepted', purchase_id = $2, updated_at = NOW()
          WHERE id = $1",
    )
    .bind(decision.id)
    .bind(purchase_id)
    .execute(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;

    crate::invoices::payments::after_payment_committed(state, &offer_inv, &paid, &outcome, None)
        .await;
    accepted_answer(db, inv.tenant_id, offer.id, inv.id, false).await
}

async fn pay_url_of(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    charge_invoice_id: Uuid,
) -> Result<Option<String>, AppError> {
    let code: Option<String> =
        sqlx::query_scalar("SELECT public_code FROM invoices WHERE id = $1 AND tenant_id = $2")
            .bind(charge_invoice_id)
            .bind(tenant)
            .fetch_optional(&mut **tx)
            .await
            .map_err(AppError::Database)?;
    Ok(code.map(|c| format!("/i/{c}")))
}

async fn accepted_answer(
    db: &PgPool,
    tenant: Uuid,
    offer_id: Uuid,
    original_invoice_id: Uuid,
    already: bool,
) -> Result<Value, AppError> {
    let d: DecisionRow = sqlx::query_as(
        "SELECT * FROM checkout_offer_decisions
          WHERE tenant_id = $1 AND offer_id = $2 AND original_invoice_id = $3",
    )
    .bind(tenant)
    .bind(offer_id)
    .bind(original_invoice_id)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    let charge_code: Option<String> = match d.charge_invoice_id {
        Some(ci) => {
            sqlx::query_scalar("SELECT public_code FROM invoices WHERE id = $1 AND tenant_id = $2")
                .bind(ci)
                .bind(tenant)
                .fetch_optional(db)
                .await
                .ok()
                .flatten()
        }
        None => None,
    };
    Ok(json!({
        "offer": d.title,
        "state": d.state,
        "mode": "one_click",
        "already": already,
        "price_cents": d.price_cents,
        "purchase_id": d.purchase_id,
        "charge_invoice_id": d.charge_invoice_id,
        "charge_invoice_code": charge_code,
    }))
}

/// The buyer DECLINES the upsell. Nothing about the paid order changes; a pay page opened for
/// the offer (never paid) is voided so no bill is left behind.
pub async fn decline_upsell(
    state: &AppState,
    code: &str,
    offer_id: Uuid,
) -> Result<Value, AppError> {
    let db = &state.db;
    let inv = service::find_by_code(db, code)
        .await?
        .ok_or_else(|| AppError::NotFound("That invoice was not found.".into()))?;
    let offer = get_offer(db, inv.tenant_id, offer_id).await?;
    if !offer_applies_to_invoice(db, &inv, &offer).await {
        return Err(AppError::NotFound(
            "That offer is not part of this order.".into(),
        ));
    }
    still_paid(&inv)?;

    let mut tx = db.begin().await.map_err(AppError::Database)?;
    sqlx::query("SELECT id FROM invoices WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
        .bind(inv.id)
        .bind(inv.tenant_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;
    let existing: Option<DecisionRow> = sqlx::query_as(
        "SELECT * FROM checkout_offer_decisions
          WHERE tenant_id = $1 AND offer_id = $2 AND original_invoice_id = $3 FOR UPDATE",
    )
    .bind(inv.tenant_id)
    .bind(offer.id)
    .bind(inv.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let decision: DecisionRow = match existing {
        Some(d) if d.state == "accepted" => {
            tx.rollback().await.ok();
            return Err(AppError::Conflict(
                "That offer was already accepted for this order.".into(),
            ));
        }
        Some(d) if d.state == "declined" => {
            tx.commit().await.map_err(AppError::Database)?;
            return Ok(json!({
                "offer": d.title,
                "state": "declined",
                "already": true,
                "price_cents": d.price_cents,
            }));
        }
        Some(d) => {
            if let Some(ci) = d.charge_invoice_id {
                let _ = sqlx::query(
                    "UPDATE invoices
                        SET status = 'void', voided_at = NOW(),
                            void_reason = 'The buyer declined this offer', updated_at = NOW()
                      WHERE id = $1 AND tenant_id = $2 AND status IN ('sent', 'viewed')",
                )
                .bind(ci)
                .bind(inv.tenant_id)
                .execute(&mut *tx)
                .await;
            }
            sqlx::query_as::<_, DecisionRow>(
                "UPDATE checkout_offer_decisions SET state = 'declined', updated_at = NOW()
                  WHERE id = $1 RETURNING *",
            )
            .bind(d.id)
            .fetch_one(&mut *tx)
            .await
            .map_err(AppError::Database)?
        }
        None => sqlx::query_as::<_, DecisionRow>(
            "INSERT INTO checkout_offer_decisions
                (tenant_id, offer_id, offer_kind, original_invoice_id, contact_id, state, title,
                 price_cents)
             VALUES ($1,$2,'upsell',$3,$4,'declined',$5,$6) RETURNING *",
        )
        .bind(inv.tenant_id)
        .bind(offer.id)
        .bind(inv.id)
        .bind(inv.contact_id)
        .bind(&offer.title)
        .bind(offer.price_cents)
        .fetch_one(&mut *tx)
        .await
        .map_err(AppError::Database)?,
    };
    tx.commit().await.map_err(AppError::Database)?;

    fire_offer_trigger(
        db,
        inv.tenant_id,
        inv.contact_id,
        &decision,
        "UpsellDeclined",
        "upsell.declined",
    )
    .await;
    Ok(json!({
        "offer": decision.title,
        "state": "declined",
        "already": false,
        "price_cents": decision.price_cents,
    }))
}

// ── what the money step asks of this module ─────────────────────────────────────────────────────

/// Does this invoice's payment want the card KEPT by the processor (so a one-click upsell can
/// charge it)? Only for a payment-link invoice whose link carries an active upsell — and only
/// when the processor can hold a card. Everything else keeps the old charge exactly.
pub async fn link_wants_vault(db: &PgPool, inv: &InvoiceRow) -> bool {
    let link_id: Option<Uuid> = match inv.payment_link_id {
        Some(l) => Some(l),
        None => sqlx::query_scalar(
            "SELECT parent.payment_link_id FROM invoices me
               JOIN invoices parent ON parent.id = me.parent_invoice_id
                                    AND parent.tenant_id = me.tenant_id
              WHERE me.id = $1 AND me.tenant_id = $2 AND me.checkout_offer_id IS NOT NULL",
        )
        .bind(inv.id)
        .bind(inv.tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .flatten(),
    };
    let Some(link_id) = link_id else {
        return false;
    };
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM checkout_offers
                        WHERE tenant_id = $1 AND kind = 'upsell' AND is_active IS TRUE
                          AND (payment_link_id = $2
                               OR (payment_link_id IS NULL AND host_product_id =
                                   (SELECT product_id FROM payment_links WHERE id = $2 AND tenant_id = $1))))",
    )
    .bind(inv.tenant_id)
    .bind(link_id)
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

/// How much of this invoice's money is still held by ACCEPTED bumps (their purchase rows stand on
/// their own). A plain refund may not take the offer money — each offer has its own refund.
pub async fn accepted_offer_cents_kept_db(
    db: &PgPool,
    tenant: Uuid,
    original_invoice_id: Uuid,
) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(SUM(GREATEST(price_cents - refunded_cents, 0)), 0)::bigint
           FROM checkout_offer_decisions
          WHERE tenant_id = $1 AND original_invoice_id = $2 AND offer_kind = 'bump'
            AND state = 'accepted'",
    )
    .bind(tenant)
    .bind(original_invoice_id)
    .fetch_one(db)
    .await
    .unwrap_or(0)
}

/// After a payment committed and the invoice is PAID: fire the offer triggers this invoice earned.
///   * the invoice is an upsell's own invoice → the decision is accepted (a pay-page fallback that
///     was just paid) and `UpsellAccepted` fires;
///   * the invoice is an original purchase → `BumpAccepted` fires once per bump it carried.
pub async fn on_invoice_paid(db: &PgPool, inv: &InvoiceRow) {
    let tenant = inv.tenant_id;
    // 1) an upsell's own invoice?
    let charge_dec: Option<DecisionRow> = sqlx::query_as(
        "SELECT * FROM checkout_offer_decisions
          WHERE tenant_id = $1 AND charge_invoice_id = $2 AND offer_kind = 'upsell'
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(tenant)
    .bind(inv.id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if let Some(d) = charge_dec {
        if d.state == "pending" {
            let purchase_id: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM purchases WHERE tenant_id = $1 AND source = 'invoice'
                    AND external_ref = $2",
            )
            .bind(tenant)
            .bind(inv.id.to_string())
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
            let again: Option<DecisionRow> = sqlx::query_as(
                "UPDATE checkout_offer_decisions
                    SET state = 'accepted', purchase_id = COALESCE(purchase_id, $3),
                        updated_at = NOW()
                  WHERE id = $1 AND tenant_id = $2 AND state = 'pending' RETURNING *",
            )
            .bind(d.id)
            .bind(tenant)
            .bind(purchase_id)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
            if let Some(fresh) = again {
                fire_offer_trigger(
                    db,
                    tenant,
                    inv.contact_id,
                    &fresh,
                    "UpsellAccepted",
                    "upsell.accepted",
                )
                .await;
            }
            return;
        }
        if d.state == "accepted" {
            fire_offer_trigger(
                db,
                tenant,
                inv.contact_id,
                &d,
                "UpsellAccepted",
                "upsell.accepted",
            )
            .await;
        }
        return;
    }
    // 2) bumps paid on this invoice
    let decisions: Vec<DecisionRow> = sqlx::query_as(
        "SELECT * FROM checkout_offer_decisions
          WHERE tenant_id = $1 AND original_invoice_id = $2 AND offer_kind = 'bump'
            AND state = 'accepted'
          ORDER BY created_at ASC",
    )
    .bind(tenant)
    .bind(inv.id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for d in &decisions {
        fire_offer_trigger(
            db,
            tenant,
            inv.contact_id,
            d,
            "BumpAccepted",
            "bump.accepted",
        )
        .await;
    }
}

// ── refunds: each accepted offer on its own ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Deserialize)]
pub struct OfferRefundInput {
    pub amount_cents: Option<i64>,
    pub reason: Option<String>,
}

/// Refund an accepted BUMP on its own: the money goes back through the same payment's processor
/// refund, the bump's own purchase row drops, and the original purchase is untouched. An upsell
/// is refunded through its own invoice (`POST /api/invoices/:id/refund` on that invoice).
pub async fn refund_offer(
    state: &AppState,
    tenant: Uuid,
    actor_name: Option<&str>,
    invoice_id: Uuid,
    decision_id: Uuid,
    input: OfferRefundInput,
) -> Result<Value, AppError> {
    let db = &state.db;
    let inv = service::get_invoice(db, tenant, invoice_id).await?;
    let d: Option<DecisionRow> = sqlx::query_as(
        "SELECT * FROM checkout_offer_decisions
          WHERE id = $1 AND tenant_id = $2 AND original_invoice_id = $3",
    )
    .bind(decision_id)
    .bind(tenant)
    .bind(inv.id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some(d) = d else {
        return Err(AppError::NotFound(
            "That offer is not on this invoice.".into(),
        ));
    };
    if d.offer_kind != KIND_BUMP {
        return Err(AppError::Conflict(
            "This offer was charged on its own invoice — refund that invoice instead.".into(),
        ));
    }
    if d.state != "accepted" {
        return Err(AppError::Conflict(
            "Only an accepted offer can be refunded.".into(),
        ));
    }
    let remaining = (d.price_cents - d.refunded_cents).max(0);
    if remaining <= 0 {
        return Err(AppError::Conflict(
            "This offer has already been fully refunded.".into(),
        ));
    }
    let amount = input.amount_cents.unwrap_or(remaining);
    if amount <= 0 || amount > remaining {
        return Err(AppError::Validation(format!(
            "The refund must be between 1 cent and the {} still refundable on this offer.",
            service::money(remaining, &inv.currency)
        )));
    }
    let payment: PaymentRow = sqlx::query_as(
        "SELECT * FROM invoice_payments
          WHERE invoice_id = $1 AND tenant_id = $2 AND status = 'succeeded'
            AND amount_cents - refunded_cents >= $3
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(inv.id)
    .bind(tenant)
    .bind(amount)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| {
        AppError::Conflict(
            "There is no payment left on this invoice to refund the offer against.".to_string(),
        )
    })?;
    let reason = input
        .reason
        .as_deref()
        .map(|s| crate::security::free_text::strip_nul(s.trim()))
        .filter(|s| !s.is_empty());

    // A card refund goes through the processor BEFORE any row changes (same rule as a payment).
    let mut refund_ref: Option<String> = None;
    if payment.kind == "processor" {
        let provider = payment.provider.clone().unwrap_or_default();
        if !crate::invoices::payments::INVOICE_PROVIDERS.contains(&provider.as_str()) {
            return Err(AppError::ServiceUnavailable(format!(
                "This payment was taken through {} — only NMI and Electronic Payments refunds are \
                 connected here. Nothing was refunded.",
                slots::provider_name(&provider)
            )));
        }
        let slot = slots::load(db, tenant, &provider)
            .await
            .map_err(AppError::Database)?
            .filter(Slot::configured)
            .ok_or_else(|| {
                AppError::ServiceUnavailable(format!(
                    "{} is not connected on this workspace, so the card refund could not be sent. \
                     Nothing was refunded.",
                    slots::provider_name(&provider)
                ))
            })?;
        let txn = payment.provider_txn_id.clone().ok_or_else(|| {
            AppError::Conflict(
                "That payment carries no processor transaction id, so it cannot be refunded \
                 through the processor."
                    .to_string(),
            )
        })?;
        let id = adapters::refund(&slot, &txn, amount, &payment.currency).await?;
        refund_ref = Some(id);
    }

    let mut tx = db.begin().await.map_err(AppError::Database)?;
    sqlx::query(
        "UPDATE invoice_payments
            SET refunded_cents = refunded_cents + $2,
                status = CASE WHEN refunded_cents + $2 >= amount_cents THEN 'refunded' ELSE status END,
                updated_at = NOW()
          WHERE id = $1",
    )
    .bind(payment.id)
    .bind(amount)
    .execute(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let inv_row: InvoiceRow = sqlx::query_as(
        "UPDATE invoices SET refunded_cents = refunded_cents + $3, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 RETURNING *",
    )
    .bind(inv.id)
    .bind(tenant)
    .bind(amount)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let net = service::net_paid_cents(&inv_row);
    let new_status = if net <= 0 {
        "refunded"
    } else if net >= inv_row.total_cents {
        "paid"
    } else {
        "partly_paid"
    };
    let inv_row: InvoiceRow = sqlx::query_as(
        "UPDATE invoices SET status = $3,
                paid_at = CASE WHEN $3 = 'refunded' THEN NULL ELSE paid_at END,
                updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 RETURNING *",
    )
    .bind(inv.id)
    .bind(tenant)
    .bind(new_status)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    sqlx::query(
        "UPDATE checkout_offer_decisions
            SET refunded_cents = refunded_cents + $2, updated_at = NOW()
          WHERE id = $1",
    )
    .bind(d.id)
    .bind(amount)
    .execute(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    // The ledger follows: the base purchase keeps its money, the bump's own row drops by the refund.
    crate::invoices::payments::write_purchase_row(&mut tx, &inv_row, None).await?;
    let _ = sqlx::query(
        "INSERT INTO invoice_events (tenant_id, invoice_id, kind, message, actor_name, detail)
         VALUES ($1,$2,'refund',$3,$4,$5) ON CONFLICT DO NOTHING",
    )
    .bind(tenant)
    .bind(inv.id)
    .bind(format!(
        "Refunded offer {} — {}{}",
        d.title,
        service::money(amount, &inv_row.currency),
        reason
            .as_deref()
            .map(|r| format!(" ({r})"))
            .unwrap_or_default()
    ))
    .bind(actor_name)
    .bind(json!({
        "offer_id": d.offer_id,
        "decision_id": d.id,
        "payment_id": payment.id,
        "amount_cents": amount,
        "refund_ref": refund_ref
    }))
    .execute(&mut *tx)
    .await;
    tx.commit().await.map_err(AppError::Database)?;

    service::contact_event(
        db,
        tenant,
        inv_row.contact_id,
        &format!(
            "Offer {} refunded {} — invoice {}",
            d.title,
            service::money(amount, &inv_row.currency),
            inv_row.invoice_number
        ),
        "offer_refunded",
        json!({ "invoice_id": inv_row.id, "decision_id": d.id, "amount_cents": amount }),
    )
    .await;
    // The refund lowered the invoice's money kept: the affiliate's earning follows it
    // (kanban t_7ed58583, Card 6E).
    if let Err(e) = crate::invoices::affiliates::sync_invoice(db, tenant, inv_row.id).await {
        tracing::warn!(error = %e, invoice = %inv_row.id, "affiliate commission sync after offer refund failed");
    }
    Ok(json!({
        "refunded_cents": amount,
        "offer": d.title,
        "decision_id": d.id,
        "invoice": {
            "id": inv_row.id,
            "invoice_number": inv_row.invoice_number,
            "status": inv_row.status,
            "total_cents": inv_row.total_cents,
            "paid_cents": inv_row.paid_cents,
            "refunded_cents": inv_row.refunded_cents,
        },
    }))
}

// ── triggers: BumpAccepted, UpsellAccepted, UpsellDeclined ──────────────────────────────────────

/// Fire a workspace's offer automations for one contact. A rule may name the offer it watches
/// (`trigger_config.offer_id`, or `offer_kind`); empty, `*` or missing watches every offer. The
/// entry ledger makes each rule fire ONCE per contact per offer.
pub async fn fire_offer_trigger(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    d: &DecisionRow,
    named: &str,
    dotted: &str,
) {
    use crate::automation::models::{rule_columns, AutomationRule};
    let rules: Vec<AutomationRule> = match sqlx::query_as(concat!(
        "SELECT ",
        rule_columns!(),
        " FROM automation_rules
          WHERE tenant_id = $1 AND trigger_type IN ($2, $3)
            AND is_active IS NOT FALSE ORDER BY created_at"
    ))
    .bind(tenant_id)
    .bind(named)
    .bind(dotted)
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(tenant = %tenant_id, error = %e, "offer trigger: could not load rules");
            return;
        }
    };
    if rules.is_empty() {
        return;
    }
    let automations = crate::automation::engine::automations_enabled(db, tenant_id).await;
    for rule in rules {
        if !crate::automation::engine::rule_allowed(automations, &rule) {
            continue;
        }
        let cfg = &rule.trigger_config;
        if let Some(want) = cfg
            .get("offer_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "*")
        {
            if let Ok(id) = want.parse::<Uuid>() {
                if id != d.offer_id {
                    continue;
                }
            }
        }
        if let Some(want_kind) = cfg
            .get("offer_kind")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty() && s != "*")
        {
            if want_kind != d.offer_kind {
                continue;
            }
        }
        let entered = if crate::automation::engine::allows_reentry(&rule) {
            true
        } else {
            match crate::automation::engine::enter_once(
                db,
                tenant_id,
                rule.id,
                contact_id,
                "checkout_offer",
                None,
            )
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(rule = %rule.id, error = %e, "offer trigger: entry ledger write failed");
                    continue;
                }
            }
        };
        if !entered {
            continue;
        }
        if let Err(e) =
            crate::automation::engine::fire_rule(db, &rule, tenant_id, "contact", contact_id, false)
                .await
        {
            tracing::warn!(rule = %rule.id, action = %rule.action_type, error = %e,
                "offer automation action failed");
        } else {
            let _ = sqlx::query(
                "UPDATE automation_rules SET execution_count = COALESCE(execution_count,0) + 1,
                        last_executed_at = NOW() WHERE id = $1",
            )
            .bind(rule.id)
            .execute(db)
            .await;
        }
    }
}
