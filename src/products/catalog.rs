//! PRODUCT CATALOGUE (kanban t_f7f2e9da, Card 13): the seller-facing gallery the payment cards
//! hang off.
//!
//! WHAT THIS MODULE OWNS
//!   * **Groups** (`product_groups`) — one per newsletter / brand / company line. Every product
//!     belongs to exactly one group; a product NAME is unique inside a group, never across groups.
//!     A product moves between groups only while it has no purchases or subscriptions.
//!   * **Prices** (`product_prices`) — one or more per product: one-time or recurring (week / month
//!     / quarter / year), an optional compare-at price, a SKU. A payment link is minted FROM a
//!     price row and stores the amount the server computed; the browser never supplies an amount.
//!   * **Variants** (`product_variants`) — optional size/seat/tier options, each with its own SKU
//!     and optional own price.
//!   * **Images** (`product_images`) — cover + gallery images, the stable `/api/public/media/<id>`
//!     address of a published media-library asset (the bytes stay in R2, never in Postgres).
//!   * **Item settings** — description (rich text), SKU, category, item type (product / service /
//!     software / package), visibility (public / private / internal), tax note, the price display
//!     choice (amount / from / start free / request a quote), the button label, the interest tag,
//!     the after-purchase automation name, add-ons, the "suggest next" item, and the examples flag.
//!   * **Payment links per price** — `POST /api/products/:id/payment-links` charges the stored
//!     price (or its variant override) and refuses an archived or internal item.
//!   * **Item report and group revenue** — views, quotes, sales, revenue and refunds per item; a
//!     revenue report by group read straight from the purchases ledger (the money rows), with the
//!     group stored on each purchase.
//!   * **Public pages** — `/shop/<account slug>` (the account's public gallery) and `/p/<slug>`
//!     (one item: price shown by the chosen display, options, add-ons, button). An internal item is
//!     404 publicly; a private item is reachable by its unguessable slug only.
//!   * **Examples** — a brand-new account opens the gallery and SEES the four example items, each
//!     labelled Example, editable, never public and never counted in revenue. Creating/editing an
//!     example clears the flag; "remove examples" deletes only example rows.
//!   * **Copy tracked link** — a product's tracked link tags the contact with the item's interest
//!     tag when the link is clicked (the existing tracked-link machinery), and points at `/p/<slug>`.

use axum::extract::{Extension, Path, Query, State};
use axum::http::{header, HeaderMap};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use std::collections::HashMap;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::invoices::{links, service};
use crate::AppState;

pub const ITEM_TYPES: [&str; 4] = ["product", "service", "software", "package"];
pub const VISIBILITIES: [&str; 3] = ["public", "private", "internal"];
pub const PRICE_DISPLAYS: [&str; 4] = ["amount", "from", "start_free", "quote"];
pub const INTERVALS: [&str; 5] = ["one_off", "weekly", "monthly", "quarterly", "yearly"];

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn clean(raw: &str) -> String {
    crate::security::free_text::strip_nul(raw.trim())
}

fn opt_text(v: &Option<String>) -> Option<String> {
    v.as_deref().map(clean).filter(|s| !s.is_empty())
}

/// A field that may be omitted (keep), null (clear) or a string — the stored value to write.
fn opt2(v: &Option<Option<String>>) -> Option<String> {
    v.as_ref()
        .and_then(|inner| inner.as_deref())
        .map(clean)
        .filter(|s| !s.is_empty())
}

fn byte_opt(v: &Option<Option<String>>) -> Option<Option<String>> {
    v.as_ref().map(|inner| opt_text(inner))
}

/// Deserialise a present `stock_remaining` field as-is, keeping JSON `null` visible to `stock_or`
/// (serde's `Option` turns `null` into `None`, the same value as an absent field).
fn stock_field<'de, D>(d: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Value::deserialize(d)?))
}

/// Read the owner's stock field. `None` (field absent) keeps what the row held; JSON `null` stops
/// tracking (unlimited); a whole number is how many are left (0 = sold out). Negative or fractional
/// is refused in words rather than stored.
fn stock_or(v: &Option<Value>, old: Option<i32>) -> Result<Option<i32>, AppError> {
    match v {
        None => Ok(old),
        Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => {
            let n = n.as_i64().ok_or_else(|| {
                AppError::Validation(
                    "The stock must be a whole number of items (leave it blank for unlimited)."
                        .into(),
                )
            })?;
            if !(0..=1_000_000).contains(&n) {
                return Err(AppError::Validation(
                    "The stock must be a whole number between 0 and 1,000,000 items (leave it \
                     blank for unlimited)."
                        .into(),
                ));
            }
            Ok(Some(n as i32))
        }
        Some(_) => Err(AppError::Validation(
            "The stock must be a whole number of items (leave it blank for unlimited).".into(),
        )),
    }
}

fn interval_label(iv: &str) -> &'static str {
    match iv {
        "weekly" => "Weekly",
        "monthly" => "Monthly",
        "quarterly" => "Quarterly",
        "yearly" => "Yearly",
        _ => "One-time",
    }
}

fn check_interval(v: &str) -> Result<String, AppError> {
    let s = v.trim().to_ascii_lowercase();
    if INTERVALS.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(AppError::Validation(format!(
            "The billing interval must be one of {}.",
            INTERVALS.join(", ")
        )))
    }
}

fn check_item_type(v: &str) -> Result<String, AppError> {
    let s = v.trim().to_ascii_lowercase();
    if ITEM_TYPES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(AppError::Validation(format!(
            "The item type must be one of {}.",
            ITEM_TYPES.join(", ")
        )))
    }
}

fn check_visibility(v: &str) -> Result<String, AppError> {
    let s = v.trim().to_ascii_lowercase();
    if VISIBILITIES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(AppError::Validation(
            "Visibility must be public (shown on the public gallery), private (reachable by its \
             link only) or internal (never public)."
                .into(),
        ))
    }
}

fn check_price_display(v: &str) -> Result<String, AppError> {
    let s = v.trim().to_ascii_lowercase();
    if PRICE_DISPLAYS.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(AppError::Validation(
            "The price shown must be one of amount (the price), from (From $X), start_free \
             (Start free) or quote (Request a quote)."
                .into(),
        ))
    }
}

fn slug_for(name: &str, id: Uuid) -> String {
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let mut squeezed = String::new();
    for ch in base.chars() {
        if ch == '-' && squeezed.ends_with('-') {
            continue;
        }
        squeezed.push(ch);
    }
    let trimmed = squeezed.trim_matches('-').to_string();
    let head: String = trimmed.chars().take(60).collect();
    let head = if head.is_empty() {
        "item".to_string()
    } else {
        head
    };
    format!("{head}-{}", id.simple().to_string()[..8].to_string())
}

/// Money without the trailing `.00` noise on whole dollars (`$99`, `$29.50`).
pub fn money_short(cents: i64, currency: &str) -> String {
    let sym = match currency.to_ascii_uppercase().as_str() {
        "USD" => "$",
        "EUR" => "€",
        "GBP" => "£",
        _ => "",
    };
    let whole = cents / 100;
    let frac = (cents % 100).abs();
    let body = if frac == 0 {
        format!("{whole}")
    } else {
        format!("{whole}.{frac:02}")
    };
    if sym.is_empty() {
        format!("{} {}", body, currency.to_ascii_uppercase())
    } else {
        format!("{sym}{}", body.replace('-', ""))
    }
}

fn interval_suffix(iv: &str) -> &'static str {
    match iv {
        "weekly" => " weekly",
        "monthly" => " monthly",
        "quarterly" => " quarterly",
        "yearly" => " yearly",
        _ => "",
    }
}

/// The card's price line, driven by the item's price-display choice.
pub fn price_summary(p: &Value) -> String {
    let display = p
        .get("price_display")
        .and_then(Value::as_str)
        .unwrap_or("amount");
    let currency = p.get("currency").and_then(Value::as_str).unwrap_or("USD");
    let prices = p
        .get("prices")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let active: Vec<&Value> = prices
        .iter()
        .filter(|x| x.get("is_active").and_then(Value::as_bool).unwrap_or(true))
        .collect();
    match display {
        "start_free" => "Start free".to_string(),
        "quote" => "Request a quote".to_string(),
        "from" => {
            let min = active
                .iter()
                .filter_map(|x| x.get("amount_cents").and_then(Value::as_i64))
                .min()
                .unwrap_or(0);
            if active.is_empty() {
                "Request a quote".to_string()
            } else {
                format!("From {}", money_short(min, currency))
            }
        }
        _ => {
            if let Some(first) = active.first() {
                let cents = first
                    .get("amount_cents")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let iv = first
                    .get("interval")
                    .and_then(Value::as_str)
                    .unwrap_or("one_off");
                format!("{}{}", money_short(cents, currency), interval_suffix(iv))
            } else if p.get("price_set").and_then(Value::as_bool) == Some(false) {
                "Request a quote".to_string()
            } else {
                money_short(
                    p.get("price_cents").and_then(Value::as_i64).unwrap_or(0),
                    currency,
                )
            }
        }
    }
}

/// The default group of this account: the one marked default; created (named after the account)
/// the first time a product needs a home.
pub async fn ensure_default_group(db: &PgPool, tenant_id: Uuid) -> Result<Uuid, AppError> {
    if let Some(id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM product_groups WHERE tenant_id = $1 AND is_default LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    {
        return Ok(id);
    }
    let name: String =
        sqlx::query_scalar::<_, Option<String>>("SELECT name FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?
            .flatten()
            .map(|n| clean(&n))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "General".to_string());
    let name: String = name.chars().take(80).collect();
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO product_groups (tenant_id, name, is_default, position)
         VALUES ($1, $2, true, 0)
         ON CONFLICT (tenant_id, lower(name)) DO UPDATE SET is_default = true, updated_at = now()
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(&name)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    Ok(id)
}

/// A duplicate-key answer as a plain sentence about the name inside a group.
fn map_unique(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db) = &err {
        if db.code().as_deref() == Some("23505") {
            return AppError::Conflict(
                "This group already has an item with that name (or SKU). Rename it — a same-name \
                 item in a DIFFERENT group is fine."
                    .into(),
            );
        }
    }
    AppError::Database(err)
}

pub async fn owned_product(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<(), AppError> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM products WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
    found
        .map(|_| ())
        .ok_or_else(|| AppError::NotFound("no such product on this account".into()))
}

fn product_filter_sql() -> &'static str {
    "SELECT p.id, p.name, p.description, p.sku, p.category, p.item_type, p.visibility, p.tax_note,
            p.price_display, p.button_label, p.interest_tag, p.after_purchase_flow, p.addons,
            p.suggest_next_product_id, sn.name AS suggest_next_name,
            p.is_example, p.is_active, p.group_id, g.name AS group_name,
            p.interval, p.price_cents, p.currency, p.price_set, p.note, p.slug,
            p.affiliate_commission_bp, p.stock_remaining, p.created_at, p.updated_at
       FROM products p
       JOIN product_groups g ON g.id = p.group_id AND g.tenant_id = p.tenant_id
       LEFT JOIN products sn ON sn.id = p.suggest_next_product_id AND sn.tenant_id = p.tenant_id
      WHERE p.tenant_id = $1
        AND ($2::uuid IS NULL OR p.group_id = $2)
        AND ($3::text IS NULL OR p.name ILIKE $3 OR COALESCE(p.description, '') ILIKE $3
             OR COALESCE(p.sku, '') ILIKE $3 OR COALESCE(p.category, '') ILIKE $3)
        AND ($4::text IS NULL OR p.item_type = $4)
        AND ($5::bool IS NULL OR p.is_active = $5)
        AND ($6::bool OR p.is_example = false)
        AND ($7::text IS NULL OR COALESCE(p.category, '') = $7)
      ORDER BY p.is_active DESC, g.position, g.name, p.name"
}

#[derive(Debug, Default, Deserialize)]
pub struct ProductFilter {
    pub group_id: Option<Uuid>,
    pub q: Option<String>,
    pub item_type: Option<String>,
    pub is_active: Option<bool>,
    pub include_examples: Option<bool>,
    pub category: Option<String>,
}

/// Load one product's shape: prices, variants, images attached.
async fn attach_children(db: &PgPool, tenant: Uuid, rows: &mut [Value]) -> Result<(), AppError> {
    if rows.is_empty() {
        return Ok(());
    }
    let price_rows = sqlx::query(
        "SELECT id, product_id, label, interval, amount_cents, compare_at_cents, currency, sku,
                position, is_active
           FROM product_prices WHERE tenant_id = $1
          ORDER BY product_id, position, created_at",
    )
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let mut prices: HashMap<Uuid, Vec<Value>> = HashMap::new();
    for r in price_rows {
        let pid: Uuid = r.try_get("product_id").map_err(AppError::Database)?;
        prices.entry(pid).or_default().push(json!({
            "id": r.try_get::<Uuid, _>("id").ok(),
            "label": r.try_get::<String, _>("label").ok(),
            "interval": r.try_get::<String, _>("interval").ok(),
            "amount_cents": r.try_get::<i64, _>("amount_cents").ok(),
            "compare_at_cents": r.try_get::<Option<i64>, _>("compare_at_cents").ok().flatten(),
            "currency": r.try_get::<String, _>("currency").ok(),
            "sku": r.try_get::<Option<String>, _>("sku").ok().flatten(),
            "position": r.try_get::<i32, _>("position").ok().unwrap_or(0),
            "is_active": r.try_get::<bool, _>("is_active").unwrap_or(true),
        }));
    }
    let var_rows = sqlx::query(
        "SELECT id, product_id, price_id, option_name, label, sku, amount_cents, position, is_active
           FROM product_variants WHERE tenant_id = $1
          ORDER BY product_id, position, created_at",
    )
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let mut variants: HashMap<Uuid, Vec<Value>> = HashMap::new();
    for r in var_rows {
        let pid: Uuid = r.try_get("product_id").map_err(AppError::Database)?;
        variants.entry(pid).or_default().push(json!({
            "id": r.try_get::<Uuid, _>("id").ok(),
            "price_id": r.try_get::<Option<Uuid>, _>("price_id").ok().flatten(),
            "option_name": r.try_get::<String, _>("option_name").ok(),
            "label": r.try_get::<String, _>("label").ok(),
            "sku": r.try_get::<Option<String>, _>("sku").ok().flatten(),
            "amount_cents": r.try_get::<Option<i64>, _>("amount_cents").ok().flatten(),
            "position": r.try_get::<i32, _>("position").ok().unwrap_or(0),
            "is_active": r.try_get::<bool, _>("is_active").unwrap_or(true),
        }));
    }
    let img_rows = sqlx::query(
        "SELECT id, product_id, url, alt, position, is_cover
           FROM product_images WHERE tenant_id = $1
          ORDER BY product_id, is_cover DESC, position, created_at",
    )
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let mut images: HashMap<Uuid, Vec<Value>> = HashMap::new();
    for r in img_rows {
        let pid: Uuid = r.try_get("product_id").map_err(AppError::Database)?;
        images.entry(pid).or_default().push(json!({
            "id": r.try_get::<Uuid, _>("id").ok(),
            "url": r.try_get::<String, _>("url").ok(),
            "alt": r.try_get::<Option<String>, _>("alt").ok().flatten(),
            "position": r.try_get::<i32, _>("position").ok().unwrap_or(0),
            "is_cover": r.try_get::<bool, _>("is_cover").unwrap_or(false),
        }));
    }
    for p in rows.iter_mut() {
        let Some(obj) = p.as_object_mut() else {
            continue;
        };
        let Some(pid) = obj
            .get("id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
        else {
            continue;
        };
        let ps = prices.remove(&pid).unwrap_or_default();
        let vs = variants.remove(&pid).unwrap_or_default();
        let ims = images.remove(&pid).unwrap_or_default();
        let cover = ims
            .iter()
            .find(|i| i.get("is_cover").and_then(Value::as_bool) == Some(true))
            .or_else(|| ims.first())
            .and_then(|i| i.get("url").cloned());
        obj.insert("prices".into(), Value::Array(ps.clone()));
        obj.insert("variants".into(), Value::Array(vs));
        obj.insert("images".into(), Value::Array(ims));
        obj.insert("cover_image".into(), cover.unwrap_or(Value::Null));
        let mut tmp = p.clone();
        // price_summary reads only the fields already present on the product object.
        if let Some(o) = tmp.as_object_mut() {
            o.insert("prices".into(), Value::Array(ps));
        }
        let summary = price_summary(&tmp);
        if let Some(o) = p.as_object_mut() {
            o.insert("price_summary".into(), Value::String(summary));
        }
    }
    Ok(())
}

fn row_to_product(r: &sqlx::postgres::PgRow) -> Value {
    let get = |k: &str| r.try_get::<Option<String>, _>(k).ok().flatten();
    json!({
        "id": r.try_get::<Uuid, _>("id").ok(),
        "name": r.try_get::<String, _>("name").ok(),
        "description": get("description"),
        "sku": get("sku"),
        "category": get("category"),
        "item_type": get("item_type").unwrap_or_else(|| "product".into()),
        "visibility": get("visibility").unwrap_or_else(|| "private".into()),
        "tax_note": get("tax_note"),
        "price_display": get("price_display").unwrap_or_else(|| "amount".into()),
        "button_label": get("button_label"),
        "interest_tag": get("interest_tag"),
        "after_purchase_flow": get("after_purchase_flow"),
        "addons": get("addons"),
        "suggest_next_product_id": r.try_get::<Option<Uuid>, _>("suggest_next_product_id").ok().flatten(),
        "suggest_next_name": get("suggest_next_name"),
        "is_example": r.try_get::<bool, _>("is_example").unwrap_or(false),
        "is_active": r.try_get::<bool, _>("is_active").unwrap_or(true),
        "group_id": r.try_get::<Option<Uuid>, _>("group_id").ok().flatten(),
        "group_name": get("group_name"),
        "interval": get("interval").unwrap_or_else(|| "one_off".into()),
        "price_cents": r.try_get::<i64, _>("price_cents").unwrap_or(0),
        "currency": get("currency").unwrap_or_else(|| "USD".into()),
        "price_set": r.try_get::<bool, _>("price_set").unwrap_or(true),
        "note": get("note"),
        "slug": get("slug"),
        "affiliate_commission_bp": r.try_get::<Option<i32>, _>("affiliate_commission_bp").ok().flatten(),
        "stock_remaining": r.try_get::<Option<i32>, _>("stock_remaining").ok().flatten(),
        "created_at": r.try_get::<chrono::DateTime<chrono::Utc>, _>("created_at").ok(),
        "updated_at": r.try_get::<chrono::DateTime<chrono::Utc>, _>("updated_at").ok(),
    })
}

/// The product book (with the account's groups) as one JSON answer.
pub async fn list_products(
    state: &AppState,
    tenant: Uuid,
    f: &ProductFilter,
) -> Result<Value, AppError> {
    let search = match f.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(q) => Some(format!("%{}%", q.replace('%', "").replace('_', ""))),
        None => None,
    };
    let item_type = f
        .item_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let category = f
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let rows = sqlx::query(product_filter_sql())
        .bind(tenant)
        .bind(f.group_id)
        .bind(search)
        .bind(item_type)
        .bind(f.is_active)
        .bind(f.include_examples.unwrap_or(true))
        .bind(category)
        .fetch_all(&state.db)
        .await
        .map_err(AppError::Database)?;
    let mut products: Vec<Value> = rows.iter().map(row_to_product).collect();
    attach_children(&state.db, tenant, &mut products).await?;
    let groups = list_groups(&state.db, tenant).await?;
    let count = products.len();
    Ok(json!({ "products": products, "groups": groups, "count": count }))
}

pub async fn get_product(state: &AppState, tenant: Uuid, id: Uuid) -> Result<Value, AppError> {
    owned_product(&state.db, tenant, id).await?;
    let rows = sqlx::query(product_filter_sql())
        .bind(tenant)
        .bind(None::<Uuid>)
        .bind(None::<Option<String>>)
        .bind(None::<Option<String>>)
        .bind(None::<Option<bool>>)
        .bind(true)
        .bind(None::<Option<String>>)
        .fetch_all(&state.db)
        .await
        .map_err(AppError::Database)?;
    let mut products: Vec<Value> = rows
        .iter()
        .filter(|r| r.try_get::<Uuid, _>("id").ok() == Some(id))
        .map(row_to_product)
        .collect();
    attach_children(&state.db, tenant, &mut products).await?;
    let mut product = products
        .pop()
        .ok_or_else(|| AppError::NotFound("no such product on this account".into()))?;

    // Deliverables (Card 6F): files and links attached to this product.
    let files = sqlx::query(
        "SELECT f.id, f.position, f.title, f.kind, f.file_name, f.content_type, f.byte_size,
                f.url, f.created_at
           FROM product_delivery_files f
           JOIN product_deliveries d ON d.id = f.delivery_id AND d.tenant_id = f.tenant_id
          WHERE f.tenant_id = $1 AND d.product_id = $2
          ORDER BY f.position, f.created_at",
    )
    .bind(tenant)
    .bind(id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;
    let deliverables: Vec<Value> = files
        .iter()
        .map(|r| {
            json!({
                "id": r.try_get::<Uuid, _>("id").ok(),
                "title": r.try_get::<String, _>("title").ok(),
                "kind": r.try_get::<String, _>("kind").ok(),
                "file_name": r.try_get::<Option<String>, _>("file_name").ok().flatten(),
                "content_type": r.try_get::<Option<String>, _>("content_type").ok().flatten(),
                "byte_size": r.try_get::<Option<i64>, _>("byte_size").ok().flatten(),
                "url": r.try_get::<Option<String>, _>("url").ok().flatten(),
            })
        })
        .collect();

    // The offers offered with this product: host_product_id = this product, or on one of its links.
    let offer_rows = sqlx::query(
        "SELECT o.id, o.kind, o.title, o.description, o.price_cents, o.is_active, o.payment_link_id,
                o.host_product_id, o.position
           FROM checkout_offers o
          WHERE o.tenant_id = $1
            AND (o.host_product_id = $2
                 OR o.payment_link_id IN (SELECT id FROM payment_links WHERE tenant_id = $1 AND product_id = $2))
          ORDER BY o.kind, o.position, o.created_at",
    )
    .bind(tenant)
    .bind(id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;
    let offers: Vec<Value> = offer_rows
        .iter()
        .map(|r| {
            json!({
                "id": r.try_get::<Uuid, _>("id").ok(),
                "kind": r.try_get::<String, _>("kind").ok(),
                "title": r.try_get::<String, _>("title").ok(),
                "description": r.try_get::<Option<String>, _>("description").ok().flatten(),
                "price_cents": r.try_get::<i64, _>("price_cents").ok(),
                "is_active": r.try_get::<bool, _>("is_active").unwrap_or(true),
                "payment_link_id": r.try_get::<Option<Uuid>, _>("payment_link_id").ok().flatten(),
                "host_product_id": r.try_get::<Option<Uuid>, _>("host_product_id").ok().flatten(),
            })
        })
        .collect();

    // The coupons restricted to this product.
    let coupon_rows = sqlx::query(
        "SELECT id, code, kind, percent_bp, amount_cents, is_active FROM coupons
          WHERE tenant_id = $1 AND product_id = $2 ORDER BY created_at DESC",
    )
    .bind(tenant)
    .bind(id)
    .fetch_all(&state.db)
    .await;
    let coupons: Vec<Value> = match coupon_rows {
        Ok(rows) => rows
            .iter()
            .map(|r| {
                json!({
                    "id": r.try_get::<Uuid, _>("id").ok(),
                    "code": r.try_get::<String, _>("code").ok(),
                    "kind": r.try_get::<String, _>("kind").ok(),
                    "percent_bp": r.try_get::<Option<i32>, _>("percent_bp").ok().flatten(),
                    "amount_cents": r.try_get::<Option<i64>, _>("amount_cents").ok().flatten(),
                    "is_active": r.try_get::<bool, _>("is_active").unwrap_or(true),
                })
            })
            .collect(),
        Err(_) => Vec::new(),
    };

    // The payment links selling this product.
    let link_rows = sqlx::query_as::<_, links::LinkRow>(
        "SELECT * FROM payment_links WHERE tenant_id = $1 AND product_id = $2
          ORDER BY created_at DESC LIMIT 50",
    )
    .bind(tenant)
    .bind(id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;
    let payment_links: Vec<Value> = link_rows
        .iter()
        .map(|l| {
            let mut j = links::link_json(l);
            if let Some(o) = j.as_object_mut() {
                o.insert("price_id".into(), json!(l.price_id));
                o.insert("variant_id".into(), json!(l.variant_id));
            }
            j
        })
        .collect();

    if let Some(o) = product.as_object_mut() {
        o.insert("deliverables".into(), Value::Array(deliverables));
        o.insert("offers".into(), Value::Array(offers.clone()));
        o.insert(
            "bumps".into(),
            Value::Array(
                offers
                    .iter()
                    .filter(|x| x["kind"] == "bump")
                    .cloned()
                    .collect(),
            ),
        );
        o.insert(
            "upsells".into(),
            Value::Array(
                offers
                    .iter()
                    .filter(|x| x["kind"] == "upsell")
                    .cloned()
                    .collect(),
            ),
        );
        o.insert("coupons".into(), Value::Array(coupons));
        o.insert("payment_links".into(), Value::Array(payment_links));
    }
    Ok(json!({ "product": product }))
}

// ── GROUPS ───────────────────────────────────────────────────────────────────────────────────

pub async fn list_groups(db: &PgPool, tenant: Uuid) -> Result<Vec<Value>, AppError> {
    let rows = sqlx::query(
        "SELECT g.id, g.name, g.description, g.colour, g.position, g.is_active, g.is_default,
                (SELECT count(*) FROM products p WHERE p.tenant_id = g.tenant_id AND p.group_id = g.id) AS product_count,
                (SELECT count(*) FROM products p WHERE p.tenant_id = g.tenant_id AND p.group_id = g.id AND p.is_active) AS active_count
           FROM product_groups g
          WHERE g.tenant_id = $1
          ORDER BY g.position, g.name",
    )
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    Ok(rows
        .iter()
        .map(|r| {
            json!({
                "id": r.try_get::<Uuid, _>("id").ok(),
                "name": r.try_get::<String, _>("name").ok(),
                "description": r.try_get::<Option<String>, _>("description").ok().flatten(),
                "colour": r.try_get::<Option<String>, _>("colour").ok().flatten(),
                "position": r.try_get::<i32, _>("position").ok().unwrap_or(0),
                "is_active": r.try_get::<bool, _>("is_active").unwrap_or(true),
                "is_default": r.try_get::<bool, _>("is_default").unwrap_or(false),
                "product_count": r.try_get::<i64, _>("product_count").unwrap_or(0),
                "active_count": r.try_get::<i64, _>("active_count").unwrap_or(0),
            })
        })
        .collect())
}

#[derive(Debug, Deserialize)]
pub struct GroupBody {
    pub name: Option<String>,
    pub description: Option<String>,
    pub colour: Option<String>,
    pub position: Option<i32>,
    pub is_active: Option<bool>,
}

pub async fn create_group(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<GroupBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let name: String = clean(b.name.as_deref().unwrap_or(""))
        .chars()
        .take(80)
        .collect();
    if name.is_empty() {
        return Err(AppError::Validation(
            "A group needs a name — the newsletter, brand or company line it holds.".into(),
        ));
    }
    let position: i32 = match b.position {
        Some(p) => p,
        None => sqlx::query_scalar::<_, i32>(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM product_groups WHERE tenant_id = $1",
        )
        .bind(tenant)
        .fetch_one(&state.db)
        .await
        .map_err(AppError::Database)?,
    };
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO product_groups (tenant_id, name, description, colour, position, is_active)
         VALUES ($1,$2,$3,$4,$5,$6) RETURNING id",
    )
    .bind(tenant)
    .bind(&name)
    .bind(opt_text(&b.description))
    .bind(opt_text(&b.colour))
    .bind(position)
    .bind(b.is_active.unwrap_or(true))
    .fetch_one(&state.db)
    .await
    .map_err(|e| map_group_unique(e))?;
    Ok(Json(json!({ "id": id, "name": name })))
}

fn map_group_unique(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db) = &err {
        if db.code().as_deref() == Some("23505") {
            return AppError::Conflict(
                "This account already has a group with that name — pick another name or open the \
                 existing group."
                    .into(),
            );
        }
    }
    AppError::Database(err)
}

pub async fn update_group(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<GroupBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let cur: Option<(String, Option<String>, Option<String>, i32, bool, bool)> = sqlx::query_as(
        "SELECT name, description, colour, position, is_active, is_default
           FROM product_groups WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some((name0, d0, c0, p0, a0, is_default)) = cur else {
        return Err(AppError::NotFound(
            "no such product group on this account".into(),
        ));
    };
    let name = b
        .name
        .as_deref()
        .map(clean)
        .filter(|s| !s.is_empty())
        .unwrap_or(name0);
    if is_default && b.is_active == Some(false) {
        return Err(AppError::Conflict(
            "The default group is where new items land, so it always stays active. Rename it or \
             make another group the default instead."
                .into(),
        ));
    }
    sqlx::query(
        "UPDATE product_groups SET name = $3, description = $4, colour = $5, position = $6,
                is_active = $7, updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .bind(&name)
    .bind(opt_text(&b.description).or(d0))
    .bind(opt_text(&b.colour).or(c0))
    .bind(b.position.unwrap_or(p0))
    .bind(b.is_active.unwrap_or(a0))
    .execute(&state.db)
    .await
    .map_err(map_group_unique)?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

pub async fn delete_group(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let cur: Option<(String, bool)> = sqlx::query_as(
        "SELECT name, is_default FROM product_groups WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some((name, is_default)) = cur else {
        return Err(AppError::NotFound(
            "no such product group on this account".into(),
        ));
    };
    if is_default {
        return Err(AppError::Conflict(format!(
            "\"{name}\" is the default group, so it cannot be removed — rename it or make another \
             group the default first."
        )));
    }
    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM products WHERE tenant_id = $1 AND group_id = $2")
            .bind(tenant)
            .bind(id)
            .fetch_one(&state.db)
            .await
            .map_err(AppError::Database)?;
    if n > 0 {
        return Err(AppError::Conflict(format!(
            "\"{name}\" still holds {n} item(s). Move them to another group first, then remove it."
        )));
    }
    sqlx::query("DELETE FROM product_groups WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
    Ok(Json(json!({ "ok": true, "deleted": true })))
}

// ── CREATE / UPDATE / ARCHIVE / DELETE A PRODUCT ────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ProductBody {
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<Option<String>>,
    #[serde(default)]
    pub sku: Option<Option<String>>,
    #[serde(default)]
    pub category: Option<Option<String>>,
    #[serde(default)]
    pub item_type: Option<String>,
    #[serde(default)]
    pub visibility: Option<String>,
    #[serde(default)]
    pub tax_note: Option<Option<String>>,
    #[serde(default)]
    pub price_display: Option<String>,
    #[serde(default)]
    pub button_label: Option<Option<String>>,
    #[serde(default)]
    pub interest_tag: Option<Option<String>>,
    #[serde(default)]
    pub after_purchase_flow: Option<Option<String>>,
    #[serde(default)]
    pub addons: Option<Option<String>>,
    #[serde(default)]
    pub suggest_next_product_id: Option<Option<Uuid>>,
    #[serde(default)]
    pub group_id: Option<Uuid>,
    #[serde(default)]
    pub is_active: Option<bool>,
    #[serde(default)]
    pub note: Option<Option<String>>,
    #[serde(default)]
    pub price_cents: Option<i64>,
    #[serde(default)]
    pub interval: Option<String>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub price_set: Option<bool>,
    #[serde(default)]
    pub affiliate_commission_bp: Option<Option<i32>>,
    /// How many are left (Card 14). Absent = unchanged; `null` = stop tracking (unlimited); a
    /// number = units left (0 = sold out). Read by `stock_or` — never trusted from the browser
    /// checkout, this is the OWNER's field. Deserialised through `stock_field` because serde's
    /// `Option` swallows a JSON `null` as "absent", which would make clearing the limit impossible.
    #[serde(default, deserialize_with = "stock_field")]
    pub stock_remaining: Option<serde_json::Value>,
    /// Convenience on create: one image address saved as the cover.
    #[serde(default)]
    pub image_url: Option<String>,
}

pub async fn create_product(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<ProductBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let name: String = clean(b.name.as_deref().unwrap_or(""))
        .chars()
        .take(160)
        .collect();
    if name.is_empty() {
        return Err(AppError::Validation("A product needs a name.".into()));
    }
    if let Some(pid) = b.suggest_next_product_id.flatten() {
        if pid == Uuid::nil() {
            return Err(AppError::Validation(
                "Pick a real item to suggest next.".into(),
            ));
        }
        owned_product(&state.db, tenant, pid).await?;
    }
    let interval = check_interval(b.interval.as_deref().unwrap_or("one_off"))?;
    let item_type = match b.item_type.as_deref() {
        Some(v) => check_item_type(v)?,
        None => "product".to_string(),
    };
    let visibility = match b.visibility.as_deref() {
        Some(v) => check_visibility(v)?,
        None => "private".to_string(),
    };
    // SUBSCRIPTIONS (kanban t_80381fca, Card 15): a recurring item goes on sale only after its
    // reminder messages and timing are approved (and, for customers, after the renewal terms are
    // on record — Decision 4).
    if visibility == "public" && interval != "one_off" {
        crate::subscriptions::service::publish_reminder_gate(&state.db, tenant, None, &name)
            .await?;
    }
    let price_display = match b.price_display.as_deref() {
        Some(v) => check_price_display(v)?,
        None => {
            if b.price_cents.is_none() && b.price_set == Some(false) {
                "quote".to_string()
            } else {
                "amount".to_string()
            }
        }
    };
    let price: i64 = b.price_cents.unwrap_or(0).max(0);
    let currency = b
        .currency
        .as_deref()
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| s.len() == 3 && s.chars().all(|c| c.is_ascii_alphabetic()))
        .unwrap_or_else(|| "USD".to_string());
    let price_set = b.price_set.unwrap_or(true);
    let group_id = match b.group_id {
        Some(g) => {
            let ok: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM product_groups WHERE id = $1 AND tenant_id = $2",
            )
            .bind(g)
            .bind(tenant)
            .fetch_optional(&state.db)
            .await
            .map_err(AppError::Database)?;
            ok.ok_or_else(|| AppError::NotFound("no such product group on this account".into()))?
        }
        None => ensure_default_group(&state.db, tenant).await?,
    };
    let id = Uuid::new_v4();
    let slug = slug_for(&name, id);
    let stock = stock_or(&b.stock_remaining, None)?;
    let bp = b.affiliate_commission_bp.flatten();
    if let Some(v) = bp {
        if !(1..=9000).contains(&v) {
            return Err(AppError::Validation(
                "The affiliate commission for this item must be between 1 and 9000 basis points \
                 (0.01% to 90%)."
                    .into(),
            ));
        }
    }
    sqlx::query(
        "INSERT INTO products
            (id, tenant_id, group_id, name, description, sku, category, item_type, visibility,
             tax_note, price_display, button_label, interest_tag, after_purchase_flow, addons,
             suggest_next_product_id, interval, price_cents, currency, price_set, note, slug,
             affiliate_commission_bp, stock_remaining)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24)",
    )
    .bind(id)
    .bind(tenant)
    .bind(group_id)
    .bind(&name)
    .bind(opt2(&b.description))
    .bind(opt2(&b.sku))
    .bind(opt2(&b.category))
    .bind(&item_type)
    .bind(&visibility)
    .bind(opt2(&b.tax_note))
    .bind(&price_display)
    .bind(opt2(&b.button_label))
    .bind(opt2(&b.interest_tag))
    .bind(opt2(&b.after_purchase_flow))
    .bind(opt2(&b.addons))
    .bind(b.suggest_next_product_id.flatten())
    .bind(&interval)
    .bind(price)
    .bind(&currency)
    .bind(price_set)
    .bind(opt2(&b.note))
    .bind(&slug)
    .bind(bp)
    .bind(stock)
    .execute(&state.db)
    .await
    .map_err(map_unique)?;
    if price_set {
        sqlx::query(
            "INSERT INTO product_prices (tenant_id, product_id, label, interval, amount_cents, currency, sku, position)
             VALUES ($1,$2,$3,$4,$5,$6,$7,0)",
        )
        .bind(tenant)
        .bind(id)
        .bind(interval_label(&interval))
        .bind(&interval)
        .bind(price)
        .bind(&currency)
        .bind(opt2(&b.sku))
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
    }
    if let Some(url) = b
        .image_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        let url = check_image_url(&state.db, tenant, url).await?;
        sqlx::query(
            "INSERT INTO product_images (tenant_id, product_id, url, position, is_cover)
             VALUES ($1,$2,$3,0,true)",
        )
        .bind(tenant)
        .bind(id)
        .bind(&url)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
    }
    Ok(Json(
        json!({ "id": id, "name": name, "group_id": group_id, "slug": slug }),
    ))
}

pub async fn update_product(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<ProductBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let cur = sqlx::query(
        "SELECT p.name, p.group_id, p.interval, p.currency, p.price_cents, p.price_set,
                p.item_type, p.visibility, p.price_display, p.is_active, p.affiliate_commission_bp,
                p.description, p.sku, p.category, p.tax_note, p.button_label, p.interest_tag,
                p.after_purchase_flow, p.addons, p.suggest_next_product_id, p.note,
                p.stock_remaining
           FROM products p WHERE p.id = $1 AND p.tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some(cur) = cur else {
        return Err(AppError::NotFound("no such product on this account".into()));
    };
    let cur_name: String = cur.try_get("name").map_err(AppError::Database)?;
    let cur_group: Uuid = cur.try_get("group_id").map_err(AppError::Database)?;
    let cur_interval: String = cur.try_get("interval").map_err(AppError::Database)?;
    let cur_currency: String = cur.try_get("currency").map_err(AppError::Database)?;
    let cur_price: i64 = cur.try_get("price_cents").map_err(AppError::Database)?;
    let cur_price_set: bool = cur.try_get("price_set").map_err(AppError::Database)?;
    let cur_type: String = cur.try_get("item_type").map_err(AppError::Database)?;
    let cur_visibility: String = cur.try_get("visibility").map_err(AppError::Database)?;
    let cur_display: String = cur.try_get("price_display").map_err(AppError::Database)?;
    let cur_active: bool = cur.try_get("is_active").map_err(AppError::Database)?;
    let cur_bp: Option<i32> = cur
        .try_get("affiliate_commission_bp")
        .map_err(AppError::Database)?;
    let cur_stock: Option<i32> = cur.try_get("stock_remaining").map_err(AppError::Database)?;

    // Moving groups is allowed only while the product has no purchases or subscriptions.
    if let Some(new_group) = b.group_id {
        if new_group != cur_group {
            let owned: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM product_groups WHERE id = $1 AND tenant_id = $2",
            )
            .bind(new_group)
            .bind(tenant)
            .fetch_optional(&state.db)
            .await
            .map_err(AppError::Database)?;
            if owned.is_none() {
                return Err(AppError::NotFound(
                    "no such product group on this account".into(),
                ));
            }
            let used: i64 = sqlx::query_scalar(
                "SELECT (SELECT count(*) FROM purchases WHERE tenant_id = $1 AND product_id = $2)
                      + (SELECT count(*) FROM subscriptions WHERE tenant_id = $1 AND product_id = $2)",
            )
            .bind(tenant)
            .bind(id)
            .fetch_one(&state.db)
            .await
            .map_err(AppError::Database)?;
            if used > 0 {
                return Err(AppError::Conflict(
                    "This item has purchases or subscriptions, so it cannot move to another group \
                     (its history belongs to this one). Clone it into the other group instead."
                        .into(),
                ));
            }
        }
    }
    if let Some(pid) = b.suggest_next_product_id.flatten() {
        if pid == id {
            return Err(AppError::Validation(
                "An item cannot suggest itself as the next purchase.".into(),
            ));
        }
        owned_product(&state.db, tenant, pid).await?;
    }
    let name = b
        .name
        .as_deref()
        .map(clean)
        .filter(|s| !s.is_empty())
        .unwrap_or(cur_name);
    let interval = match b.interval.as_deref() {
        Some(v) => check_interval(v)?,
        None => cur_interval,
    };
    let item_type = match b.item_type.as_deref() {
        Some(v) => check_item_type(v)?,
        None => cur_type,
    };
    let visibility = match b.visibility.as_deref() {
        Some(v) => check_visibility(v)?,
        None => cur_visibility,
    };
    // SUBSCRIPTIONS (kanban t_80381fca, Card 15): a recurring item goes on sale only after its
    // reminder messages and timing are approved (and, for customers, after the renewal terms are
    // on record — Decision 4). Checked on the effective values, so editing a public recurring item
    // keeps requiring the approval.
    if visibility == "public" && interval != "one_off" {
        crate::subscriptions::service::publish_reminder_gate(&state.db, tenant, Some(id), &name)
            .await?;
    }
    let price_display = match b.price_display.as_deref() {
        Some(v) => check_price_display(v)?,
        None => cur_display,
    };
    let currency = b
        .currency
        .as_deref()
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| s.len() == 3 && s.chars().all(|c| c.is_ascii_alphabetic()))
        .unwrap_or(cur_currency);
    let bp = match b.affiliate_commission_bp {
        Some(v) => v,
        None => cur_bp,
    };
    let stock = stock_or(&b.stock_remaining, cur_stock)?;
    if let Some(v) = bp {
        if !(1..=9000).contains(&v) {
            return Err(AppError::Validation(
                "The affiliate commission for this item must be between 1 and 9000 basis points \
                 (0.01% to 90%)."
                    .into(),
            ));
        }
    }
    let text_or =
        |new: &Option<Option<String>>, old: Option<String>| -> Result<Option<String>, AppError> {
            match byte_opt(new) {
                Some(v) => Ok(v),
                None => Ok(old),
            }
        };
    let old_text = |k: &str| cur.try_get::<Option<String>, _>(k).ok().flatten();
    let description = text_or(&b.description, old_text("description"))?;
    let sku = text_or(&b.sku, old_text("sku"))?;
    let category = text_or(&b.category, old_text("category"))?;
    let tax_note = text_or(&b.tax_note, old_text("tax_note"))?;
    let button_label = text_or(&b.button_label, old_text("button_label"))?;
    let interest_tag = text_or(&b.interest_tag, old_text("interest_tag"))?;
    let after_purchase_flow = text_or(&b.after_purchase_flow, old_text("after_purchase_flow"))?;
    let addons = text_or(&b.addons, old_text("addons"))?;
    let note = text_or(&b.note, old_text("note"))?;
    let suggest_next = match b.suggest_next_product_id {
        Some(v) => v,
        None => cur
            .try_get::<Option<Uuid>, _>("suggest_next_product_id")
            .ok()
            .flatten(),
    };
    let group_id = b.group_id.unwrap_or(cur_group);
    let is_active = b.is_active.unwrap_or(cur_active);
    let new_price = b.price_cents.unwrap_or(cur_price).max(0);
    let price_set = b.price_set.unwrap_or(cur_price_set);

    sqlx::query(
        "UPDATE products SET name = $3, description = $4, sku = $5, category = $6, item_type = $7,
                visibility = $8, tax_note = $9, price_display = $10, button_label = $11,
                interest_tag = $12, after_purchase_flow = $13, addons = $14,
                suggest_next_product_id = $15, group_id = $16, is_active = $17,
                interval = $18, price_cents = $19, currency = $20, price_set = $21, note = $22,
                affiliate_commission_bp = $23, stock_remaining = $24, updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .bind(&name)
    .bind(&description)
    .bind(&sku)
    .bind(&category)
    .bind(&item_type)
    .bind(&visibility)
    .bind(&tax_note)
    .bind(&price_display)
    .bind(&button_label)
    .bind(&interest_tag)
    .bind(&after_purchase_flow)
    .bind(&addons)
    .bind(suggest_next)
    .bind(group_id)
    .bind(is_active)
    .bind(&interval)
    .bind(new_price)
    .bind(&currency)
    .bind(price_set)
    .bind(&note)
    .bind(bp)
    .bind(stock)
    .execute(&state.db)
    .await
    .map_err(map_unique)?;

    // Editing an example makes it a real item: the flag drops.
    sqlx::query(
        "UPDATE products SET is_example = false WHERE id = $1 AND tenant_id = $2 AND is_example",
    )
    .bind(id)
    .bind(tenant)
    .execute(&state.db)
    .await
    .map_err(AppError::Database)?;

    // A price edit on the product form edits the FIRST price row (the prices section owns the rest).
    if b.price_cents.is_some() || b.interval.is_some() || b.currency.is_some() {
        let first: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM product_prices WHERE tenant_id = $1 AND product_id = $2
              ORDER BY position, created_at LIMIT 1",
        )
        .bind(tenant)
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?;
        match first {
            Some(pid) => {
                sqlx::query(
                    "UPDATE product_prices SET amount_cents = $3, interval = $4, currency = $5,
                            updated_at = now()
                      WHERE id = $1 AND tenant_id = $2",
                )
                .bind(pid)
                .bind(tenant)
                .bind(new_price)
                .bind(&interval)
                .bind(&currency)
                .execute(&state.db)
                .await
                .map_err(AppError::Database)?;
            }
            None if price_set => {
                sqlx::query(
                    "INSERT INTO product_prices (tenant_id, product_id, label, interval, amount_cents, currency, sku, position)
                     VALUES ($1,$2,$3,$4,$5,$6,$7,0)",
                )
                .bind(tenant)
                .bind(id)
                .bind(interval_label(&interval))
                .bind(&interval)
                .bind(new_price)
                .bind(&currency)
                .bind(sku.as_deref())
                .execute(&state.db)
                .await
                .map_err(AppError::Database)?;
            }
            None => {}
        }
    }
    Ok(Json(json!({ "ok": true, "id": id, "is_example": false })))
}

/// `DELETE /api/products/:id` — refused once the product has a purchase or subscription.
pub async fn delete_product(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    owned_product(&state.db, tenant, id).await?;
    let purchases: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM purchases WHERE tenant_id = $1 AND product_id = $2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;
    let subs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM subscriptions WHERE tenant_id = $1 AND product_id = $2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;
    if purchases > 0 || subs > 0 {
        return Err(AppError::Conflict(
            "This product has purchases or subscriptions, so it cannot be deleted. Archive it \
             instead — its history stays and new checkouts stop."
                .into(),
        ));
    }
    // Remove the product's stored deliverable objects through the app's own delete arm.
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT f.r2_key FROM product_delivery_files f
           JOIN product_deliveries d ON d.id = f.delivery_id AND d.tenant_id = f.tenant_id
          WHERE f.tenant_id = $1 AND d.product_id = $2 AND f.r2_key IS NOT NULL",
    )
    .bind(tenant)
    .bind(id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    if let Some(r2) = crate::media_library::store() {
        for key in keys {
            let _ = r2.delete(&key).await;
        }
    }
    sqlx::query("DELETE FROM products WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
    Ok(Json(json!({ "ok": true, "deleted": true })))
}

// ── PRICES ───────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct PriceBody {
    pub label: Option<String>,
    pub interval: Option<String>,
    pub amount_cents: Option<i64>,
    #[serde(default)]
    pub compare_at_cents: Option<Option<i64>>,
    #[serde(default)]
    pub sku: Option<Option<String>>,
    pub currency: Option<String>,
    pub position: Option<i32>,
    pub is_active: Option<bool>,
}

fn sync_legacy_price_row(
    tenant: Uuid,
    product_id: Uuid,
    db: &PgPool,
) -> impl std::future::Future<Output = Result<(), AppError>> + '_ {
    async move {
        sqlx::query(
            "UPDATE products p
                SET price_cents = x.amount_cents, interval = x.interval, currency = x.currency,
                    updated_at = now()
               FROM (SELECT amount_cents, interval, currency FROM product_prices
                      WHERE tenant_id = $1 AND product_id = $2 AND is_active
                      ORDER BY position, created_at LIMIT 1) x
              WHERE p.id = $2 AND p.tenant_id = $1",
        )
        .bind(tenant)
        .bind(product_id)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
        Ok(())
    }
}

pub async fn create_price(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<PriceBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    owned_product(&state.db, tenant, id).await?;
    let cur_currency: String =
        sqlx::query_scalar("SELECT currency FROM products WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_one(&state.db)
            .await
            .map_err(AppError::Database)?;
    let interval = check_interval(b.interval.as_deref().unwrap_or("one_off"))?;
    let amount = b.amount_cents.unwrap_or(0).max(0);
    if amount > 100_000_000 {
        return Err(AppError::Validation(
            "That price is larger than a price row may hold.".into(),
        ));
    }
    if let Some(cmp) = b.compare_at_cents.flatten() {
        if cmp <= amount {
            return Err(AppError::Validation(
                "The compare-at price must be higher than the price it is compared against.".into(),
            ));
        }
    }
    let currency = b
        .currency
        .as_deref()
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| s.len() == 3 && s.chars().all(|c| c.is_ascii_alphabetic()))
        .unwrap_or(cur_currency);
    let label: String = clean(b.label.as_deref().unwrap_or(""))
        .chars()
        .take(80)
        .collect();
    let label = if label.is_empty() {
        interval_label(&interval).to_string()
    } else {
        label
    };
    let position: i32 = match b.position {
        Some(p) => p,
        None => sqlx::query_scalar::<_, i32>(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM product_prices WHERE tenant_id = $1 AND product_id = $2",
        )
        .bind(tenant)
        .bind(id)
        .fetch_one(&state.db)
        .await
        .map_err(AppError::Database)?,
    };
    let pid: Uuid = sqlx::query_scalar(
        "INSERT INTO product_prices
            (tenant_id, product_id, label, interval, amount_cents, compare_at_cents, currency, sku, position, is_active)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id",
    )
    .bind(tenant)
    .bind(id)
    .bind(&label)
    .bind(&interval)
    .bind(amount)
    .bind(b.compare_at_cents.flatten())
    .bind(&currency)
    .bind(opt2(&b.sku))
    .bind(position)
    .bind(b.is_active.unwrap_or(true))
    .fetch_one(&state.db)
    .await
    .map_err(map_unique)?;
    sync_legacy_price_row(tenant, id, &state.db).await?;
    Ok(Json(
        json!({ "id": pid, "label": label, "amount_cents": amount, "interval": interval }),
    ))
}

pub async fn update_price(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(price_id): Path<Uuid>,
    Json(b): Json<PriceBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let cur = sqlx::query(
        "SELECT product_id, label, interval, amount_cents, compare_at_cents, currency, sku, position, is_active
           FROM product_prices WHERE id = $1 AND tenant_id = $2",
    )
    .bind(price_id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some(cur) = cur else {
        return Err(AppError::NotFound("no such price on this account".into()));
    };
    let product_id: Uuid = cur.try_get("product_id").map_err(AppError::Database)?;
    let label = b
        .label
        .as_deref()
        .map(clean)
        .filter(|s| !s.is_empty())
        .unwrap_or(
            cur.try_get::<String, _>("label")
                .map_err(AppError::Database)?,
        );
    let interval = match b.interval.as_deref() {
        Some(v) => check_interval(v)?,
        None => cur
            .try_get::<String, _>("interval")
            .map_err(AppError::Database)?,
    };
    let amount = b
        .amount_cents
        .unwrap_or(
            cur.try_get::<i64, _>("amount_cents")
                .map_err(AppError::Database)?,
        )
        .max(0);
    let cmp: Option<i64> = match b.compare_at_cents {
        Some(v) => v,
        None => cur
            .try_get::<Option<i64>, _>("compare_at_cents")
            .ok()
            .flatten(),
    };
    if let Some(c) = cmp {
        if c <= amount {
            return Err(AppError::Validation(
                "The compare-at price must be higher than the price it is compared against.".into(),
            ));
        }
    }
    let currency = b
        .currency
        .as_deref()
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| s.len() == 3 && s.chars().all(|c| c.is_ascii_alphabetic()))
        .unwrap_or(
            cur.try_get::<String, _>("currency")
                .map_err(AppError::Database)?,
        );
    let sku = match b.sku {
        Some(v) => opt_text(&v),
        None => cur.try_get::<Option<String>, _>("sku").ok().flatten(),
    };
    sqlx::query(
        "UPDATE product_prices SET label = $3, interval = $4, amount_cents = $5,
                compare_at_cents = $6, currency = $7, sku = $8, position = $9, is_active = $10,
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(price_id)
    .bind(tenant)
    .bind(&label)
    .bind(&interval)
    .bind(amount)
    .bind(cmp)
    .bind(&currency)
    .bind(&sku)
    .bind(
        b.position
            .unwrap_or(cur.try_get::<i32, _>("position").unwrap_or(0)),
    )
    .bind(
        b.is_active
            .unwrap_or(cur.try_get::<bool, _>("is_active").unwrap_or(true)),
    )
    .execute(&state.db)
    .await
    .map_err(map_unique)?;
    sync_legacy_price_row(tenant, product_id, &state.db).await?;
    Ok(Json(json!({ "ok": true, "id": price_id })))
}

pub async fn delete_price(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(price_id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let row: Option<(Uuid,)> =
        sqlx::query_as("SELECT product_id FROM product_prices WHERE id = $1 AND tenant_id = $2")
            .bind(price_id)
            .bind(tenant)
            .fetch_optional(&state.db)
            .await
            .map_err(AppError::Database)?;
    let Some((product_id,)) = row else {
        return Err(AppError::NotFound("no such price on this account".into()));
    };
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM product_prices WHERE tenant_id = $1 AND product_id = $2 AND id <> $3",
    )
    .bind(tenant)
    .bind(product_id)
    .bind(price_id)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;
    if left == 0 {
        return Err(AppError::Conflict(
            "A product needs at least one price — edit this one instead of removing the last price."
                .into(),
        ));
    }
    sqlx::query("DELETE FROM product_prices WHERE id = $1 AND tenant_id = $2")
        .bind(price_id)
        .bind(tenant)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
    sync_legacy_price_row(tenant, product_id, &state.db).await?;
    Ok(Json(json!({ "ok": true, "deleted": true })))
}

// ── VARIANTS ─────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct VariantBody {
    pub option_name: Option<String>,
    pub label: Option<String>,
    #[serde(default)]
    pub sku: Option<Option<String>>,
    #[serde(default)]
    pub amount_cents: Option<Option<i64>>,
    #[serde(default)]
    pub price_id: Option<Option<Uuid>>,
    pub position: Option<i32>,
    pub is_active: Option<bool>,
}

pub async fn create_variant(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<VariantBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    owned_product(&state.db, tenant, id).await?;
    let option_name: String = clean(b.option_name.as_deref().unwrap_or(""))
        .chars()
        .take(60)
        .collect();
    let label: String = clean(b.label.as_deref().unwrap_or(""))
        .chars()
        .take(80)
        .collect();
    if option_name.is_empty() || label.is_empty() {
        return Err(AppError::Validation(
            "An option needs a name (Size, Seats, Tier) and a choice (Large, 5 seats, Pro).".into(),
        ));
    }
    let price_id = b.price_id.flatten();
    if let Some(pid) = price_id {
        let ok: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM product_prices WHERE id = $1 AND tenant_id = $2 AND product_id = $3",
        )
        .bind(pid)
        .bind(tenant)
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?;
        if ok.is_none() {
            return Err(AppError::Validation(
                "That price does not belong to this product.".into(),
            ));
        }
    }
    if let Some(a) = b.amount_cents.flatten() {
        if a < 0 {
            return Err(AppError::Validation("A price cannot be negative.".into()));
        }
    }
    let position: i32 = match b.position {
        Some(p) => p,
        None => sqlx::query_scalar::<_, i32>(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM product_variants WHERE tenant_id = $1 AND product_id = $2",
        )
        .bind(tenant)
        .bind(id)
        .fetch_one(&state.db)
        .await
        .map_err(AppError::Database)?,
    };
    let vid: Uuid = sqlx::query_scalar(
        "INSERT INTO product_variants
            (tenant_id, product_id, price_id, option_name, label, sku, amount_cents, position, is_active)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id",
    )
    .bind(tenant)
    .bind(id)
    .bind(price_id)
    .bind(&option_name)
    .bind(&label)
    .bind(opt2(&b.sku))
    .bind(b.amount_cents.flatten())
    .bind(position)
    .bind(b.is_active.unwrap_or(true))
    .fetch_one(&state.db)
    .await
    .map_err(map_unique)?;
    Ok(Json(
        json!({ "id": vid, "option_name": option_name, "label": label }),
    ))
}

pub async fn update_variant(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(vid): Path<Uuid>,
    Json(b): Json<VariantBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let cur = sqlx::query(
        "SELECT product_id, option_name, label, sku, amount_cents, price_id, position, is_active
           FROM product_variants WHERE id = $1 AND tenant_id = $2",
    )
    .bind(vid)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some(cur) = cur else {
        return Err(AppError::NotFound("no such option on this account".into()));
    };
    let option_name = b
        .option_name
        .as_deref()
        .map(clean)
        .filter(|s| !s.is_empty())
        .unwrap_or(
            cur.try_get::<String, _>("option_name")
                .map_err(AppError::Database)?,
        );
    let label = b
        .label
        .as_deref()
        .map(clean)
        .filter(|s| !s.is_empty())
        .unwrap_or(
            cur.try_get::<String, _>("label")
                .map_err(AppError::Database)?,
        );
    let sku = match b.sku {
        Some(v) => opt_text(&v),
        None => cur.try_get::<Option<String>, _>("sku").ok().flatten(),
    };
    let amount = match b.amount_cents {
        Some(v) => v.filter(|a| *a >= 0),
        None => cur.try_get::<Option<i64>, _>("amount_cents").ok().flatten(),
    };
    let price_id = match b.price_id {
        Some(v) => v,
        None => cur.try_get::<Option<Uuid>, _>("price_id").ok().flatten(),
    };
    if let Some(pid) = price_id {
        let product_id: Uuid = cur.try_get("product_id").map_err(AppError::Database)?;
        let ok: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM product_prices WHERE id = $1 AND tenant_id = $2 AND product_id = $3",
        )
        .bind(pid)
        .bind(tenant)
        .bind(product_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?;
        if ok.is_none() {
            return Err(AppError::Validation(
                "That price does not belong to this product.".into(),
            ));
        }
    }
    sqlx::query(
        "UPDATE product_variants SET option_name = $3, label = $4, sku = $5, amount_cents = $6,
                price_id = $7, position = $8, is_active = $9, updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(vid)
    .bind(tenant)
    .bind(&option_name)
    .bind(&label)
    .bind(&sku)
    .bind(amount)
    .bind(price_id)
    .bind(
        b.position
            .unwrap_or(cur.try_get::<i32, _>("position").unwrap_or(0)),
    )
    .bind(
        b.is_active
            .unwrap_or(cur.try_get::<bool, _>("is_active").unwrap_or(true)),
    )
    .execute(&state.db)
    .await
    .map_err(map_unique)?;
    Ok(Json(json!({ "ok": true, "id": vid })))
}

pub async fn delete_variant(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(vid): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let done = sqlx::query("DELETE FROM product_variants WHERE id = $1 AND tenant_id = $2")
        .bind(vid)
        .bind(tenant)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
    if done.rows_affected() == 0 {
        return Err(AppError::NotFound("no such option on this account".into()));
    }
    Ok(Json(json!({ "ok": true, "deleted": true })))
}

// ── IMAGES ───────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ImageBody {
    pub url: Option<String>,
    pub alt: Option<String>,
    pub is_cover: Option<bool>,
    pub position: Option<i32>,
}

/// An image address is either a media-library address (a PUBLISHED asset of THIS account) or an
/// https/http link. Anything else is refused in words.
async fn check_image_url(db: &PgPool, tenant: Uuid, raw: &str) -> Result<String, AppError> {
    let u = raw.trim();
    if u.len() > 500 {
        return Err(AppError::Validation(
            "That image address is too long.".into(),
        ));
    }
    if let Some(rest) = u.strip_prefix("/api/public/media/") {
        let id_part = rest.split(['?', '#']).next().unwrap_or(rest);
        let id = Uuid::parse_str(id_part).map_err(|_| {
            AppError::Validation("That media address is not a valid image link.".into())
        })?;
        let found: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM media_assets WHERE id = $1 AND tenant_id = $2 AND is_published = true",
        )
        .bind(id)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?;
        if found.is_none() {
            return Err(AppError::Validation(
                "That image is not a published image of this account. Upload it in the media \
                 library and publish it first."
                    .into(),
            ));
        }
        return Ok(format!("/api/public/media/{id}"));
    }
    if u.starts_with("https://") || u.starts_with("http://") {
        return Ok(u.to_string());
    }
    Err(AppError::Validation(
        "Give the image as an https:// address, or upload it to the media library and paste its \
         /api/public/media/ link."
            .into(),
    ))
}

pub async fn create_image(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<ImageBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    owned_product(&state.db, tenant, id).await?;
    let raw = b.url.as_deref().unwrap_or("");
    if raw.trim().is_empty() {
        return Err(AppError::Validation("An image needs a url.".into()));
    }
    let url = check_image_url(&state.db, tenant, raw).await?;
    let existing: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM product_images WHERE tenant_id = $1 AND product_id = $2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;
    let cover = b.is_cover.unwrap_or(existing == 0);
    if cover {
        sqlx::query(
            "UPDATE product_images SET is_cover = false, updated_at = now()
              WHERE tenant_id = $1 AND product_id = $2 AND is_cover",
        )
        .bind(tenant)
        .bind(id)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
    }
    let img_id: Uuid = sqlx::query_scalar(
        "INSERT INTO product_images (tenant_id, product_id, url, alt, position, is_cover)
         VALUES ($1,$2,$3,$4,$5,$6) RETURNING id",
    )
    .bind(tenant)
    .bind(id)
    .bind(&url)
    .bind(opt_text(&b.alt))
    .bind(b.position.unwrap_or(existing as i32))
    .bind(cover)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;
    Ok(Json(json!({ "id": img_id, "url": url, "is_cover": cover })))
}

pub async fn update_image(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(img_id): Path<Uuid>,
    Json(b): Json<ImageBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let cur: Option<(Uuid, bool)> = sqlx::query_as(
        "SELECT product_id, is_cover FROM product_images WHERE id = $1 AND tenant_id = $2",
    )
    .bind(img_id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some((product_id, was_cover)) = cur else {
        return Err(AppError::NotFound("no such image on this account".into()));
    };
    let cover = b.is_cover.unwrap_or(was_cover);
    if cover && !was_cover {
        sqlx::query(
            "UPDATE product_images SET is_cover = false, updated_at = now()
              WHERE tenant_id = $1 AND product_id = $2 AND is_cover",
        )
        .bind(tenant)
        .bind(product_id)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
    }
    sqlx::query(
        "UPDATE product_images SET is_cover = $3, alt = COALESCE($4, alt),
                position = COALESCE($5, position), updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(img_id)
    .bind(tenant)
    .bind(cover)
    .bind(opt_text(&b.alt))
    .bind(b.position)
    .execute(&state.db)
    .await
    .map_err(AppError::Database)?;
    Ok(Json(json!({ "ok": true, "id": img_id, "is_cover": cover })))
}

pub async fn delete_image(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(img_id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let cur: Option<(Uuid, bool)> = sqlx::query_as(
        "SELECT product_id, is_cover FROM product_images WHERE id = $1 AND tenant_id = $2",
    )
    .bind(img_id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some((product_id, was_cover)) = cur else {
        return Err(AppError::NotFound("no such image on this account".into()));
    };
    sqlx::query("DELETE FROM product_images WHERE id = $1 AND tenant_id = $2")
        .bind(img_id)
        .bind(tenant)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
    if was_cover {
        // Promote the next image to cover so a product with images always has a thumbnail.
        sqlx::query(
            "UPDATE product_images SET is_cover = true
              WHERE id = (SELECT id FROM product_images WHERE tenant_id = $1 AND product_id = $2
                           ORDER BY position, created_at LIMIT 1)",
        )
        .bind(tenant)
        .bind(product_id)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
    }
    Ok(Json(json!({ "ok": true, "deleted": true })))
}

// ── PAYMENT LINK PER PRICE ───────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct LinkBody {
    pub price_id: Option<Uuid>,
    pub variant_id: Option<Uuid>,
    pub checkout_steps: Option<i16>,
    pub label: Option<String>,
    pub description: Option<String>,
}

pub async fn create_product_link(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<LinkBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let prod = sqlx::query(
        "SELECT name, description, is_active, visibility, currency, price_cents, interval
           FROM products WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some(prod) = prod else {
        return Err(AppError::NotFound("no such product on this account".into()));
    };
    let name: String = prod.try_get("name").map_err(AppError::Database)?;
    let is_active: bool = prod.try_get("is_active").map_err(AppError::Database)?;
    let visibility: String = prod.try_get("visibility").map_err(AppError::Database)?;
    if !is_active {
        return Err(AppError::Conflict(
            "This product is archived, so it cannot take new checkouts. Unarchive it to sell it again."
                .into(),
        ));
    }
    if visibility == "internal" {
        return Err(AppError::Conflict(
            "This item is internal, so it has no public checkout. Set its visibility to Public or \
             Private link first."
                .into(),
        ));
    }
    // The price the link sells: the chosen one, else the first active price.
    let price = match b.price_id {
        Some(pid) => sqlx::query(
            "SELECT id, label, interval, amount_cents, currency, is_active
               FROM product_prices WHERE id = $1 AND tenant_id = $2 AND product_id = $3",
        )
        .bind(pid)
        .bind(tenant)
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?,
        None => sqlx::query(
            "SELECT id, label, interval, amount_cents, currency, is_active
               FROM product_prices WHERE tenant_id = $1 AND product_id = $2 AND is_active
              ORDER BY position, created_at LIMIT 1",
        )
        .bind(tenant)
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?,
    };
    let Some(price) = price else {
        return Err(AppError::Validation(
            "This product has no price yet. Add a price (one-time or recurring) before making a \
             payment link."
                .into(),
        ));
    };
    let price_id: Uuid = price.try_get("id").map_err(AppError::Database)?;
    let price_label: String = price.try_get("label").map_err(AppError::Database)?;
    let price_active: bool = price.try_get("is_active").map_err(AppError::Database)?;
    if !price_active {
        return Err(AppError::Conflict(
            "That price is switched off. Switch it on or pick another price.".into(),
        ));
    }
    let mut amount_cents: i64 = price.try_get("amount_cents").map_err(AppError::Database)?;
    let currency: String = price.try_get("currency").map_err(AppError::Database)?;
    let mut variant_id: Option<Uuid> = None;
    if let Some(vid) = b.variant_id {
        let v = sqlx::query(
            "SELECT id, price_id, label, amount_cents, is_active FROM product_variants
              WHERE id = $1 AND tenant_id = $2 AND product_id = $3",
        )
        .bind(vid)
        .bind(tenant)
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?;
        let Some(v) = v else {
            return Err(AppError::Validation(
                "That option does not belong to this product.".into(),
            ));
        };
        let v_active: bool = v.try_get("is_active").unwrap_or(true);
        if !v_active {
            return Err(AppError::Conflict(
                "That option is switched off. Switch it on or pick another option.".into(),
            ));
        }
        let v_price: Option<Uuid> = v.try_get("price_id").ok().flatten();
        if let Some(p) = v_price {
            if p != price_id {
                return Err(AppError::Validation(
                    "That option belongs to a different price of this product.".into(),
                ));
            }
        }
        if let Some(a) = v.try_get::<Option<i64>, _>("amount_cents").ok().flatten() {
            amount_cents = a;
        }
        variant_id = Some(vid);
    }
    if amount_cents <= 0 {
        return Err(AppError::Validation(
            "This price is $0 — set a price of at least $0.01 before making a payment link.".into(),
        ));
    }
    let variant_label: Option<String> = match variant_id {
        Some(vid) => sqlx::query_scalar(
            "SELECT label FROM product_variants WHERE id = $1 AND tenant_id = $2",
        )
        .bind(vid)
        .bind(tenant)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?,
        None => None,
    };
    let label = b
        .label
        .as_deref()
        .map(clean)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| match &variant_label {
            Some(v) => format!("{name} — {price_label} ({v})"),
            None => format!("{name} — {price_label}"),
        });
    let description = b
        .description
        .as_deref()
        .map(clean)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            prod.try_get::<Option<String>, _>("description")
                .ok()
                .flatten()
                .map(|d| strip_html(&d))
                .filter(|d| !d.trim().is_empty())
                .map(|d| d.chars().take(300).collect())
        });
    let link = links::create_link(
        &state.db,
        tenant,
        Uuid::parse_str(&c.sub).ok(),
        links::LinkInput {
            label: Some(label),
            description,
            product_id: Some(id),
            amount_cents: Some(amount_cents),
            currency: Some(currency.clone()),
            checkout_steps: b.checkout_steps,
            address_mode: None,
            expires_in_days: None,
            expires_at: None,
            max_uses: None,
            is_active: Some(true),
            utm_source: None,
            utm_medium: None,
            utm_campaign: None,
            page_label: None,
        },
    )
    .await?;
    sqlx::query(
        "UPDATE payment_links SET price_id = $3, variant_id = $4 WHERE id = $1 AND tenant_id = $2",
    )
    .bind(link.id)
    .bind(tenant)
    .bind(price_id)
    .bind(variant_id)
    .execute(&state.db)
    .await
    .map_err(AppError::Database)?;
    let mut out = links::link_json(&link);
    if let Some(o) = out.as_object_mut() {
        o.insert("price_id".into(), json!(price_id));
        o.insert("variant_id".into(), json!(variant_id));
    }
    Ok(Json(json!({ "link": out })))
}

/// Minimal HTML strip for a link description (keeps the words, drops the tags).
fn strip_html(html: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for ch in html.chars() {
        match ch {
            '<' => depth += 1,
            '>' => depth = (depth - 1).max(0),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ── COPY TRACKED LINK ────────────────────────────────────────────────────────────────────────

/// `POST /api/products/:id/tracked-link` — the item's share link. With an interest tag, the link
/// IS a tracked link (`/track/<slug>`) whose click applies that tag (creating the tag if the
/// account does not have it yet); without one it is the plain public item page.
pub async fn create_tracked_link(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    owned_product(&state.db, tenant, id).await?;
    let row = sqlx::query(
        "SELECT name, slug, interest_tag FROM products WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;
    let slug: String = row.try_get("slug").ok().flatten().unwrap_or_default();
    if slug.is_empty() {
        return Err(AppError::Validation(
            "This item has no public page yet — save it again to give it an address.".into(),
        ));
    }
    let page_url = format!("{}/p/{}", service::PUBLIC_BASE_URL, slug);
    let interest: Option<String> = row
        .try_get::<Option<String>, _>("interest_tag")
        .ok()
        .flatten()
        .map(|s| clean(&s))
        .filter(|s| !s.is_empty());
    let Some(tag_name) = interest else {
        return Ok(Json(json!({
            "url": page_url,
            "tracked": false,
            "note": "No interest tag is set on this item, so this is its plain public page address.",
        })));
    };
    let tag_name: String = tag_name.chars().take(100).collect();
    let tag_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tags (id, tenant_id, name) VALUES ($1, $2, $3)
         ON CONFLICT (tenant_id, name) DO UPDATE SET name = tags.name
         RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(&tag_name)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;
    // One tracked link per (account, target): the same item reuses its link.
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT slug FROM tracked_links WHERE tenant_id = $1 AND target_url = $2 LIMIT 1",
    )
    .bind(tenant)
    .bind(&page_url)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let link_slug: String = match existing {
        Some(s) => {
            sqlx::query(
                "UPDATE tracked_links SET tag_id = COALESCE(tag_id, $3) WHERE tenant_id = $1 AND slug = $2",
            )
            .bind(tenant)
            .bind(&s)
            .bind(tag_id)
            .execute(&state.db)
            .await
            .map_err(AppError::Database)?;
            let _ = sqlx::query(
                "INSERT INTO tracked_link_tags (tracked_link_id, tag_id, tenant_id)
                 SELECT id, $3, $1 FROM tracked_links WHERE tenant_id = $1 AND slug = $2
                 ON CONFLICT DO NOTHING",
            )
            .bind(tenant)
            .bind(&s)
            .bind(tag_id)
            .execute(&state.db)
            .await;
            s
        }
        None => {
            let id_new = Uuid::new_v4();
            let s: String = {
                use rand::Rng;
                let charset = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
                let mut rng = rand::thread_rng();
                (0..12)
                    .map(|_| charset[rng.gen_range(0..charset.len())] as char)
                    .collect()
            };
            sqlx::query(
                "INSERT INTO tracked_links
                    (id, tenant_id, tag_id, slug, target_url, label, link_kind, category, bot_filter)
                 VALUES ($1,$2,$3,$4,$5,$6,'custom','custom',true)",
            )
            .bind(id_new)
            .bind(tenant)
            .bind(tag_id)
            .bind(&s)
            .bind(&page_url)
            .bind(format!("Item page — {}", row.try_get::<String, _>("name").unwrap_or_default()))
            .execute(&state.db)
            .await
            .map_err(AppError::Database)?;
            sqlx::query(
                "INSERT INTO tracked_link_tags (tracked_link_id, tag_id, tenant_id) VALUES ($1,$2,$3)
                 ON CONFLICT DO NOTHING",
            )
            .bind(id_new)
            .bind(tag_id)
            .bind(tenant)
            .execute(&state.db)
            .await
            .map_err(AppError::Database)?;
            s
        }
    };
    Ok(Json(json!({
        "url": format!("{}/track/{}", service::PUBLIC_BASE_URL, link_slug),
        "page_url": page_url,
        "tag": tag_name,
        "tracked": true,
    })))
}

// ── ITEM REPORT AND GROUP REVENUE ────────────────────────────────────────────────────────────

/// `GET /api/products/:id/report` — views, quotes, sales, revenue and refunds for one item.
pub async fn product_report(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    owned_product(&state.db, tenant, id).await?;
    let report = report_for(&state.db, tenant, id).await?;
    Ok(Json(report))
}

async fn report_for(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<Value, AppError> {
    let views: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM product_views WHERE tenant_id = $1 AND product_id = $2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let quotes: (i64, i64) = sqlx::query_as(
        "SELECT count(DISTINCT q.id), COALESCE(SUM(qi.line_total_cents), 0)::bigint
           FROM quote_items qi JOIN quotes q ON q.id = qi.quote_id AND q.tenant_id = qi.tenant_id
          WHERE qi.tenant_id = $1 AND qi.product_id = $2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_one(db)
    .await
    .unwrap_or((0, 0));
    let sales = sqlx::query(
        "SELECT currency, count(*) FILTER (WHERE status = 'paid') AS paid_count,
                COALESCE(SUM(amount_cents) FILTER (WHERE status = 'paid'), 0)::bigint AS revenue_cents,
                count(*) FILTER (WHERE status = 'refunded') AS refunded_count
           FROM purchases WHERE tenant_id = $1 AND product_id = $2
          GROUP BY currency",
    )
    .bind(tenant)
    .bind(id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let mut revenue_cents = 0i64;
    let mut sales_count = 0i64;
    let mut refunds_count = 0i64;
    let mut currency = "USD".to_string();
    for r in &sales {
        currency = r.try_get::<String, _>("currency").unwrap_or_default();
        revenue_cents += r.try_get::<i64, _>("revenue_cents").unwrap_or(0);
        sales_count += r.try_get::<i64, _>("paid_count").unwrap_or(0);
        refunds_count += r.try_get::<i64, _>("refunded_count").unwrap_or(0);
    }
    Ok(json!({
        "product_id": id,
        "views": views,
        "quotes_count": quotes.0,
        "quotes_total_cents": quotes.1,
        "sales_count": sales_count,
        "revenue_cents": revenue_cents,
        "refunds_count": refunds_count,
        "currency": currency,
    }))
}

#[derive(Debug, Default, Deserialize)]
pub struct RevenueQuery {
    pub group_id: Option<Uuid>,
    pub product_id: Option<Uuid>,
}

/// `GET /api/products/revenue[?group_id=]` — the money ledger grouped by product group. The rows
/// are the purchases themselves (paid money, net of refunds); examples never count.
pub async fn revenue_report(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<RevenueQuery>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let rows = sqlx::query(
        "SELECT COALESCE(pu.group_id, p.group_id) AS group_id, g.name AS group_name,
                p.id AS product_id, COALESCE(p.name, pu.product_name) AS product_name,
                pu.currency, count(*) AS sales_count,
                COALESCE(SUM(pu.amount_cents), 0)::bigint AS revenue_cents
           FROM purchases pu
           LEFT JOIN products p ON p.id = pu.product_id AND p.tenant_id = pu.tenant_id
           JOIN product_groups g
             ON g.id = COALESCE(pu.group_id, p.group_id) AND g.tenant_id = pu.tenant_id
          WHERE pu.tenant_id = $1 AND pu.status = 'paid'
            AND COALESCE(p.is_example, false) = false
            AND ($2::uuid IS NULL OR COALESCE(pu.group_id, p.group_id) = $2)
            AND ($3::uuid IS NULL OR p.id = $3)
          GROUP BY 1, g.name, p.id, COALESCE(p.name, pu.product_name), pu.currency
          ORDER BY g.name, 4",
    )
    .bind(tenant)
    .bind(q.group_id)
    .bind(q.product_id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;
    let mut by_group: Vec<(Uuid, String, Vec<Value>)> = Vec::new();
    let mut totals_by_currency: HashMap<String, i64> = HashMap::new();
    for r in &rows {
        let gid: Uuid = r.try_get("group_id").map_err(AppError::Database)?;
        let gname: String = r.try_get("group_name").map_err(AppError::Database)?;
        let cur: String = r.try_get("currency").unwrap_or_else(|_| "USD".into());
        let cents: i64 = r.try_get("revenue_cents").unwrap_or(0);
        *totals_by_currency.entry(cur.clone()).or_insert(0) += cents;
        let line = json!({
            "product_id": r.try_get::<Uuid, _>("product_id").ok(),
            "product_name": r.try_get::<String, _>("product_name").ok(),
            "currency": cur,
            "sales_count": r.try_get::<i64, _>("sales_count").unwrap_or(0),
            "revenue_cents": cents,
        });
        match by_group.iter_mut().find(|(id, _, _)| *id == gid) {
            Some((_, _, lines)) => lines.push(line),
            None => by_group.push((gid, gname, vec![line])),
        }
    }
    let groups: Vec<Value> = by_group
        .into_iter()
        .map(|(gid, gname, lines)| {
            let mut total = 0i64;
            for l in &lines {
                total += l.get("revenue_cents").and_then(Value::as_i64).unwrap_or(0);
            }
            json!({
                "group_id": gid,
                "group_name": gname,
                "revenue_cents": total,
                "products": lines,
            })
        })
        .collect();
    Ok(Json(json!({
        "groups": groups,
        "totals": totals_by_currency.iter().map(|(cur, cents)| json!({ "currency": cur, "revenue_cents": cents })).collect::<Vec<_>>(),
    })))
}

// ── EXAMPLES ─────────────────────────────────────────────────────────────────────────────────

/// Remove every example row of this account (never a real row).
pub async fn remove_examples(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let n = sqlx::query("DELETE FROM products WHERE tenant_id = $1 AND is_example = true")
        .bind(tenant)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?
        .rows_affected();
    Ok(Json(json!({ "ok": true, "removed": n })))
}

/// Seed the four example items for a brand-new account (idempotent: only when the account has no
/// products at all). Called inside the signup transaction; `is_example` is true, visibility is
/// internal (never public), and a default group is created named after the account.
pub async fn seed_examples_tx(
    conn: &mut sqlx::PgConnection,
    tenant_id: Uuid,
    account_name: &str,
) -> Result<u64, sqlx::Error> {
    let existing: i64 = sqlx::query_scalar("SELECT count(*) FROM products WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(&mut *conn)
        .await?;
    if existing > 0 {
        return Ok(0);
    }
    let group_name: String = {
        let n = clean(account_name).chars().take(80).collect::<String>();
        if n.is_empty() {
            "General".to_string()
        } else {
            n
        }
    };
    let group_id: Uuid = sqlx::query_scalar(
        "INSERT INTO product_groups (tenant_id, name, is_default, position)
         VALUES ($1,$2,true,0)
         ON CONFLICT (tenant_id, lower(name)) DO UPDATE SET is_default = true
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(&group_name)
    .fetch_one(&mut *conn)
    .await?;

    struct Ex {
        name: &'static str,
        description: &'static str,
        item_type: &'static str,
        category: &'static str,
        display: &'static str,
        button: &'static str,
        price: i64,
        interval: &'static str,
        addons: Option<&'static str>,
        interest: Option<&'static str>,
        flow: Option<&'static str>,
        suggest: Option<&'static str>,
    }
    let examples = [
        Ex {
            name: "Same-day delivery",
            description: "Same-day local delivery, booked and paid online. Standard arrives by the end of the day; Rush within two hours.",
            item_type: "service",
            category: "Delivery",
            display: "from",
            button: "Book now",
            price: 4500,
            interval: "one_off",
            addons: Some("Signature on delivery"),
            interest: Some("interest-delivery"),
            flow: Some("New customer welcome"),
            suggest: Some("Skin care set"),
        },
        Ex {
            name: "CRM account",
            description: "A CoreSwift CRM workspace for your team: contacts, deals, invoices and automations, billed monthly.",
            item_type: "software",
            category: "Software",
            display: "start_free",
            button: "Start free",
            price: 2900,
            interval: "monthly",
            addons: None,
            interest: Some("interest-software"),
            flow: None,
            suggest: None,
        },
        Ex {
            name: "Skin care set",
            description: "A three-piece skin care set. 24 in stock, shipped within two business days.",
            item_type: "product",
            category: "Retail",
            display: "amount",
            button: "Buy now",
            price: 3800,
            interval: "one_off",
            addons: None,
            interest: Some("interest-skincare"),
            flow: Some("New customer welcome"),
            suggest: None,
        },
        Ex {
            name: "New client bundle",
            description: "A bundled package of three items sold together at one price. Ask for a quote tailored to your scope.",
            item_type: "package",
            category: "Bundle",
            display: "quote",
            button: "Request a quote",
            price: 0,
            interval: "one_off",
            addons: None,
            interest: None,
            flow: None,
            suggest: None,
        },
    ];
    let mut created = 0u64;
    let mut ids: HashMap<&'static str, Uuid> = HashMap::new();
    for ex in &examples {
        let id = Uuid::new_v4();
        let slug = slug_for(ex.name, id);
        let price_set = ex.price > 0;
        sqlx::query(
            "INSERT INTO products
                (id, tenant_id, group_id, name, description, category, item_type, visibility,
                 price_display, button_label, interest_tag, after_purchase_flow, addons, interval,
                 price_cents, currency, price_set, note, slug, is_example)
             VALUES ($1,$2,$3,$4,$5,$6,$7,'internal',$8,$9,$10,$11,$12,$13,$14,'USD',$15,$16,$17,true)",
        )
        .bind(id)
        .bind(tenant_id)
        .bind(group_id)
        .bind(ex.name)
        .bind(ex.description)
        .bind(ex.category)
        .bind(ex.item_type)
        .bind(ex.display)
        .bind(ex.button)
        .bind(ex.interest)
        .bind(ex.flow)
        .bind(ex.addons)
        .bind(ex.interval)
        .bind(ex.price)
        .bind(price_set)
        .bind("Example — edit it and it becomes a real item.")
        .bind(&slug)
        .execute(&mut *conn)
        .await?;
        if price_set {
            sqlx::query(
                "INSERT INTO product_prices
                    (tenant_id, product_id, label, interval, amount_cents, currency, position)
                 VALUES ($1,$2,$3,$4,$5,'USD',0)",
            )
            .bind(tenant_id)
            .bind(id)
            .bind(interval_label(ex.interval))
            .bind(ex.interval)
            .bind(ex.price)
            .execute(&mut *conn)
            .await?;
        }
        ids.insert(ex.name, id);
        created += 1;
    }
    // The Same-day delivery example carries the two options the mockup shows ("Standard, Rush").
    if let Some(delivery_id) = ids.get("Same-day delivery").copied() {
        for (pos, (label, amount)) in [("Standard", None::<i64>), ("Rush", Some(6500i64))]
            .into_iter()
            .enumerate()
        {
            sqlx::query(
                "INSERT INTO product_variants (tenant_id, product_id, option_name, label, amount_cents, position)
                 VALUES ($1,$2,'Delivery',$3,$4,$5) ON CONFLICT DO NOTHING",
            )
            .bind(tenant_id)
            .bind(delivery_id)
            .bind(label)
            .bind(amount)
            .bind(pos as i32)
            .execute(&mut *conn)
            .await?;
        }
    }
    // "Suggest next": each example's suggestion resolves to another example row, so the field
    // shows what a linked next purchase looks like.
    for ex in &examples {
        if let (Some(next_name), Some(self_id)) = (ex.suggest, ids.get(ex.name).copied()) {
            if let Some(next_id) = ids.get(next_name).copied() {
                sqlx::query(
                    "UPDATE products SET suggest_next_product_id = $3 WHERE id = $1 AND tenant_id = $2",
                )
                .bind(self_id)
                .bind(tenant_id)
                .bind(next_id)
                .execute(&mut *conn)
                .await?;
            }
        }
    }
    Ok(created)
}

// ── PUBLIC GALLERY + ITEM PAGE + THE REQUEST FORM (Cards 13 + 14) ───────────────────────────

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// What the public pages read from the account: the name it trades under, its logo, its colour and
/// (when the owner set one) the address its "Start free" button sends a visitor to.
struct ShopBrand {
    business: String,
    logo: Option<String>,
    color: String,
    signup_url: Option<String>,
}

/// The software's signup page a "Start free" item sends a visitor to when the account has not
/// named its own. `tenants.settings.shop.signup_url` overrides it per account (a per-account
/// setting with an editable default — never a per-business choice coded into the page).
const DEFAULT_SIGNUP_URL: &str = "https://app.coreswiftcrm.com/login?register=1";

/// Only a real hex colour reaches the page's CSS; anything else falls back to the standing accent.
fn safe_color(raw: Option<&str>) -> String {
    match raw.map(str::trim) {
        Some(c)
            if c.starts_with('#')
                && (4..=9).contains(&c.len())
                && c[1..].chars().all(|ch| ch.is_ascii_hexdigit()) =>
        {
            c.to_string()
        }
        _ => "#2563eb".to_string(),
    }
}

async fn shop_brand(db: &PgPool, tenant_id: Uuid) -> ShopBrand {
    let row: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT name,
                NULLIF(btrim(coalesce(branding_name, '')), ''),
                NULLIF(btrim(coalesce(logo_url, '')), ''),
                NULLIF(btrim(coalesce(primary_color, '')), ''),
                NULLIF(btrim(coalesce(settings->'shop'->>'signup_url', '')), '')
           FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    match row {
        Some((name, branding, logo, color, signup)) => ShopBrand {
            business: branding.or(name).unwrap_or_else(|| "Shop".to_string()),
            logo,
            color: safe_color(color.as_deref()),
            signup_url: signup.filter(|u| u.starts_with("http://") || u.starts_with("https://")),
        },
        None => ShopBrand {
            business: "Shop".to_string(),
            logo: None,
            color: "#2563eb".to_string(),
            signup_url: None,
        },
    }
}

fn embed_mode(v: Option<&str>) -> bool {
    matches!(
        v.map(str::trim),
        Some("1") | Some("true") | Some("yes") | Some("on")
    )
}

fn public_shell(title: &str, brand: &ShopBrand, embed: bool, body: &str) -> String {
    let logo = match brand.logo.as_deref() {
        Some(u) => format!(
            "<img src=\"{}\" alt=\"{}\" style=\"height:32px;max-width:180px;object-fit:contain;vertical-align:middle\">",
            esc(u),
            esc(&brand.business)
        ),
        None => String::new(),
    };
    let embedded = if embed { " embed" } else { "" };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title><style>\
         body{{font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;margin:0;background:#f6f8fb;color:#111827}}\
         .wrap{{max-width:960px;margin:0 auto;padding:22px 16px 60px}}\
         .shopbar{{display:flex;align-items:center;gap:10px;margin-bottom:14px;font-weight:700;font-size:15px}}\
         body.embed{{background:#fff}} body.embed .shopbar{{display:none}} body.embed .wrap{{padding:10px 10px 24px;max-width:none}}\
         .card{{background:#fff;border:1px solid #e5e7eb;border-radius:12px;padding:18px;box-shadow:0 1px 2px rgba(0,0,0,.04)}}\
         .grid{{display:grid;grid-template-columns:repeat(auto-fill,minmax(220px,1fr));gap:14px}}\
         .thumb{{height:140px;border-radius:10px;background:#eef2ff;display:flex;align-items:center;justify-content:center;overflow:hidden}}\
         .thumb img{{width:100%;height:100%;object-fit:cover}}\
         .muted{{color:#6b7280;font-size:13px}}\
         .price{{font-weight:700;font-size:17px}}\
         .btn{{display:inline-block;background:{color};color:#fff;padding:12px 20px;border-radius:9px;text-decoration:none;font-weight:600;border:0;font-size:15px;cursor:pointer}}\
         h1{{font-size:24px;margin:0 0 6px}} h2{{font-size:18px;margin:0 0 6px}}\
         .pill{{display:inline-block;background:#eef2ff;color:#3730a3;border-radius:999px;padding:2px 10px;font-size:12px;margin-right:6px}}\
         .hero{{display:flex;gap:18px;flex-wrap:wrap}}\
         .hero img{{max-width:360px;width:100%;border-radius:10px;border:1px solid #e5e7eb}}\
         .shots{{display:flex;gap:8px;flex-wrap:wrap;margin-top:8px}}\
         .shots img{{width:76px;height:56px;object-fit:cover;border-radius:6px;border:1px solid #e5e7eb}}\
         label{{font-size:13px;color:#374151;display:block;margin-top:10px}}\
         input,textarea{{width:100%;box-sizing:border-box;padding:9px 10px;border:1px solid #d1d5db;border-radius:8px;font-size:14px;font-family:inherit;margin-top:4px}}\
         .check{{display:flex;gap:8px;align-items:flex-start;font-weight:400;margin-top:12px}} .check input{{width:auto;margin-top:3px}}\
         .opt{{padding:6px 10px;border:1px solid #d1d5db;border-radius:8px;margin:4px 6px 0 0;display:inline-block;font-size:13px}}\
         @media(max-width:600px){{.wrap{{padding:14px 12px 40px}} h1{{font-size:21px}} .hero{{gap:12px}}}}\
         </style></head><body class=\"shop{embedded}\"><div class=\"wrap\">\
         <div class=\"shopbar\">{logo}<span>{business}</span></div>\
         {body}</div>\
         <script>(function(){{\
           if(!/[?&]embed=1/.test(location.search))return;\
           function h(){{try{{parent.postMessage({{type:'coreswift-shop-height',height:document.documentElement.scrollHeight}},'*');}}catch(e){{}}}}\
           window.addEventListener('load',h);window.addEventListener('resize',h);setTimeout(h,200);\
         }})();</script></body></html>",
        title = esc(title),
        color = esc(&brand.color),
        logo = logo,
        business = esc(&brand.business),
        body = body,
        embedded = embedded,
    )
}

fn missing_html(what: &str) -> Response {
    let brand = ShopBrand {
        business: "Shop".to_string(),
        logo: None,
        color: "#2563eb".to_string(),
        signup_url: None,
    };
    let html = public_shell(
        "Not found",
        &brand,
        false,
        &format!(
            "<div class=\"card\"><h1>Not available</h1><p class=\"muted\">{}</p></div>",
            esc(what)
        ),
    );
    (axum::http::StatusCode::NOT_FOUND, Html(html)).into_response()
}

/// One public gallery card.
fn public_card(p: &Value) -> String {
    let name = p.get("name").and_then(Value::as_str).unwrap_or("");
    let slug = p.get("slug").and_then(Value::as_str).unwrap_or("");
    let t = p
        .get("item_type")
        .and_then(Value::as_str)
        .unwrap_or("product");
    let cat = p.get("category").and_then(Value::as_str).unwrap_or("");
    let summary = p.get("price_summary").and_then(Value::as_str).unwrap_or("");
    let cover = p.get("cover_image").and_then(Value::as_str).unwrap_or("");
    let stock = p.get("stock_remaining").and_then(Value::as_i64);
    let sold_out = stock == Some(0);
    let thumb = if cover.is_empty() {
        format!("<span class=\"muted\">{}</span>", esc(t))
    } else {
        format!("<img src=\"{}\" alt=\"{}\">", esc(cover), esc(name))
    };
    let meta = if cat.is_empty() {
        t.to_string()
    } else {
        format!("{t} · {cat}")
    };
    let stock_line = if sold_out {
        "<div class=\"muted\">Sold out</div>".to_string()
    } else {
        match stock {
            Some(n) => format!("<div class=\"muted\">{n} left</div>"),
            None => String::new(),
        }
    };
    format!(
        "<a class=\"card\" style=\"text-decoration:none;color:inherit\" href=\"/p/{slug}\">\
         <div class=\"thumb\">{thumb}</div>\
         <div style=\"margin-top:10px;font-weight:700\">{name}</div>\
         <div class=\"muted\">{meta}</div>\
         <div class=\"price\" style=\"margin-top:8px\">{summary}</div>{stock_line}</a>",
        slug = esc(slug),
        name = esc(name),
        meta = esc(&meta),
        summary = esc(summary)
    )
}

#[derive(Debug, Default, Deserialize)]
pub struct ShopQuery {
    pub group: Option<String>,
    #[serde(default)]
    pub embed: Option<String>,
}

/// Render one account's PUBLIC gallery: Public items only — a private item is never listed here and
/// an internal item is never reachable anywhere public.
async fn render_gallery(
    state: &AppState,
    tenant_id: Uuid,
    slug: Option<&str>,
    q: &ShopQuery,
) -> Response {
    let brand = shop_brand(&state.db, tenant_id).await;
    let embed = embed_mode(q.embed.as_deref());
    let groups = match list_groups(&state.db, tenant_id).await {
        Ok(g) => g,
        Err(_) => Vec::new(),
    };
    let chosen: Option<Uuid> = q.group.as_deref().and_then(|g| Uuid::parse_str(g).ok());
    let f = ProductFilter {
        group_id: chosen,
        item_type: None,
        is_active: Some(true),
        include_examples: Some(false),
        ..Default::default()
    };
    let products = match list_products(state, tenant_id, &f).await {
        Ok(v) => v,
        Err(_) => return missing_html("That shop could not be loaded."),
    };
    let items: Vec<&Value> = products
        .get("products")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|p| p["visibility"] == "public").collect())
        .unwrap_or_default();
    let base = match slug {
        Some(s) => format!("/shop/{}", s),
        None => "/shop".to_string(),
    };
    let keep_embed = if embed { "&embed=1" } else { "" };
    let chips: String = groups
        .iter()
        .filter_map(|g| {
            let id = g.get("id").and_then(Value::as_str)?;
            let name = g.get("name").and_then(Value::as_str)?;
            let active = chosen.map(|c| c.to_string() == id).unwrap_or(false);
            Some(format!(
                "<a class=\"opt\" style=\"{}\" href=\"{base}?group={id}{keep}\">{name}</a>",
                if active {
                    "background:#111827;color:#fff;border-color:#111827"
                } else {
                    ""
                },
                base = esc(&base),
                id = esc(id),
                keep = keep_embed,
                name = esc(name)
            ))
        })
        .collect();
    let cards: String = items.iter().map(|p| public_card(p)).collect();
    let body = format!(
        "<div class=\"card\" style=\"margin-bottom:16px\"><h1>{}</h1>\
         <div class=\"muted\">Browse what we sell. Pick an item to see its price and options.</div>\
         <div style=\"margin-top:10px\"><a class=\"opt\" href=\"{base}{all_keep}\">All groups</a>{chips}</div></div>\
         <div class=\"grid\">{cards}</div><div class=\"muted\" style=\"margin-top:14px\">{n} item(s)</div>",
        esc(&brand.business),
        base = esc(&base),
        all_keep = if embed { "?embed=1" } else { "" },
        chips = chips,
        cards = if cards.is_empty() {
            "<div class=\"card muted\">No public items yet.</div>".to_string()
        } else {
            cards
        },
        n = items.len()
    );
    Html(public_shell(
        &format!("{} — Shop", brand.business),
        &brand,
        embed,
        &body,
    ))
    .into_response()
}

/// `GET /shop/:slug` — the account's PUBLIC gallery (public visibility only).
pub async fn public_shop_page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<ShopQuery>,
) -> Response {
    let tenant: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tenants WHERE slug = $1 AND is_active = true")
            .bind(&slug)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    match tenant {
        Some(t) => render_gallery(&state, t, Some(&slug), &q).await,
        None => missing_html("That shop does not exist."),
    }
}

/// `GET /shop` — the account's own address (its hosted host, e.g. `<name>.coreswiftcrm.com`, or its
/// own domain) resolves the account from the HOST header and shows that account's gallery. On a
/// host that names no account there is no shop.
pub async fn public_shop_by_host(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ShopQuery>,
) -> Response {
    let raw = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let system = crate::calendar_host::system_domain(&state);
    let mut tenant: Option<Uuid> = crate::calendar_host::resolve_host(&state.db, &raw, &system)
        .await
        .ok()
        .flatten()
        .map(|h| h.tenant_id);
    if tenant.is_none() {
        let host = raw
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .trim_end_matches('.')
            .to_lowercase();
        if !host.is_empty() {
            tenant = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM tenants WHERE is_active AND lower(coalesce(custom_domain, '')) = $1 LIMIT 1",
            )
            .bind(&host)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
        }
    }
    match tenant {
        Some(t) => render_gallery(&state, t, None, &q).await,
        None => {
            missing_html("This address has no shop. Open the shop from the account's own page.")
        }
    }
}

/// The item's ONE call to action, decided on the server from the stored item: "start free" goes to
/// the software's signup page, "request a quote" opens the quote request, an item with an active
/// payment link sells through it ("Buy now"), anything else is a booking request. An archived item
/// or one with no stock left has no button at all.
struct ItemCta {
    kind: &'static str,
    label: String,
    url: String,
}

async fn active_link_code(state: &AppState, tenant_id: Uuid, product_id: Uuid) -> Option<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT code FROM payment_links WHERE tenant_id = $1 AND product_id = $2 AND is_active
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(product_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
}

async fn item_cta(state: &AppState, tenant_id: Uuid, product_id: Uuid, p: &Value) -> ItemCta {
    let archived = !p.get("is_active").and_then(Value::as_bool).unwrap_or(true);
    let stock = p.get("stock_remaining").and_then(Value::as_i64);
    let display = p
        .get("price_display")
        .and_then(Value::as_str)
        .unwrap_or("amount");
    let slug = p.get("slug").and_then(Value::as_str).unwrap_or("");
    let label = p
        .get("button_label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if archived {
        return ItemCta {
            kind: "archived",
            label: "No longer available".to_string(),
            url: String::new(),
        };
    }
    if stock == Some(0) {
        return ItemCta {
            kind: "sold_out",
            label: "Sold out".to_string(),
            url: String::new(),
        };
    }
    if display == "start_free" {
        let brand = shop_brand(&state.db, tenant_id).await;
        return ItemCta {
            kind: "start_free",
            label: label.unwrap_or_else(|| "Start free".to_string()),
            url: brand
                .signup_url
                .unwrap_or_else(|| DEFAULT_SIGNUP_URL.to_string()),
        };
    }
    if display == "quote" {
        return ItemCta {
            kind: "quote",
            label: label.unwrap_or_else(|| "Request a quote".to_string()),
            url: format!("/api/public/products/{slug}/request"),
        };
    }
    if let Some(code) = active_link_code(state, tenant_id, product_id).await {
        return ItemCta {
            kind: "buy",
            label: label.unwrap_or_else(|| "Buy now".to_string()),
            url: format!("/buy/{code}"),
        };
    }
    ItemCta {
        kind: "booking",
        label: label.unwrap_or_else(|| "Book now".to_string()),
        url: format!("/api/public/products/{slug}/request"),
    }
}

/// `GET /api/public/products/:slug` — the public item JSON (public / private reachable by slug;
/// internal is 404).
pub async fn public_item_json(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = public_item(&state, &slug).await?;
    Ok(Json(json!({ "product": p })))
}

async fn public_item(state: &AppState, slug: &str) -> Result<Value, AppError> {
    let row =
        sqlx::query("SELECT p.tenant_id, p.id, p.visibility FROM products p WHERE p.slug = $1")
            .bind(slug)
            .fetch_optional(&state.db)
            .await
            .map_err(AppError::Database)?;
    let Some(row) = row else {
        return Err(AppError::NotFound("That item was not found.".into()));
    };
    let visibility: String = row
        .try_get("visibility")
        .unwrap_or_else(|_| "internal".into());
    if visibility == "internal" {
        return Err(AppError::NotFound("That item was not found.".into()));
    }
    let tenant: Uuid = row.try_get("tenant_id").map_err(AppError::Database)?;
    let id: Uuid = row.try_get("id").map_err(AppError::Database)?;
    let detail = get_product(state, tenant, id).await?;
    let mut p = detail.get("product").cloned().unwrap_or(json!({}));
    let cta = item_cta(state, tenant, id, &p).await;
    if let Some(o) = p.as_object_mut() {
        o.insert(
            "cta".into(),
            json!({ "kind": cta.kind, "label": cta.label, "url": cta.url }),
        );
    }
    Ok(p)
}

/// `GET /p/:slug` — one item's public page: photos, details, options, add-ons and ONE main button
/// (Book now / Request a quote / Buy now / Start free). Records a view; if the page is opened with a
/// known contact's email (`?e=`) the item's interest tag is applied. A private item is reachable by
/// its unguessable slug; an internal item is 404. `?embed=1` renders the bare page for a website
/// iframe (it reports its height to the host page).
pub async fn public_item_page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let p = match public_item(&state, &slug).await {
        Ok(p) => p,
        Err(_) => return missing_html("That item does not exist or is not public."),
    };
    let tenant_id =
        match sqlx::query_scalar::<_, Uuid>("SELECT tenant_id FROM products WHERE slug = $1")
            .bind(&slug)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
        {
            Some(t) => t,
            None => return missing_html("That item does not exist or is not public."),
        };
    let product_id: Uuid = p
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .unwrap_or_else(Uuid::nil);
    let contact_id: Option<Uuid> = match q.get("e").map(|s| s.trim().to_lowercase()) {
        Some(email) if !email.is_empty() => sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = $2 LIMIT 1",
        )
        .bind(tenant_id)
        .bind(&email)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten(),
        _ => None,
    };
    let _ = sqlx::query(
        "INSERT INTO product_views (tenant_id, product_id, contact_id, source) VALUES ($1,$2,$3,'page')",
    )
    .bind(tenant_id)
    .bind(product_id)
    .bind(contact_id)
    .execute(&state.db)
    .await;
    if let (Some(cid), Some(tag)) = (
        contact_id,
        p.get("interest_tag")
            .and_then(Value::as_str)
            .map(str::to_string),
    ) {
        if !tag.trim().is_empty() {
            // Name the tag creates it (the app's capture-door convention), then apply it.
            let tag_name: String = tag.trim().chars().take(100).collect();
            let _ = sqlx::query(
                "INSERT INTO tags (id, tenant_id, name) VALUES ($1,$2,$3)
                 ON CONFLICT (tenant_id, name) DO UPDATE SET name = tags.name",
            )
            .bind(Uuid::new_v4())
            .bind(tenant_id)
            .bind(&tag_name)
            .execute(&state.db)
            .await;
            let _ =
                crate::tags::apply_by_name(&state.db, tenant_id, "contact", cid, &tag_name, None)
                    .await;
        }
    }
    let brand = shop_brand(&state.db, tenant_id).await;
    let embed = embed_mode(q.get("embed").map(String::as_str));
    let name = p.get("name").and_then(Value::as_str).unwrap_or("");
    let desc = p.get("description").and_then(Value::as_str).unwrap_or("");
    let summary = p.get("price_summary").and_then(Value::as_str).unwrap_or("");
    let addons = p.get("addons").and_then(Value::as_str).unwrap_or("");
    let t = p
        .get("item_type")
        .and_then(Value::as_str)
        .unwrap_or("product");
    let currency = p.get("currency").and_then(Value::as_str).unwrap_or("USD");
    let stock = p.get("stock_remaining").and_then(Value::as_i64);
    let variants: Vec<&Value> = p
        .get("variants")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|v| v["is_active"] == true).collect())
        .unwrap_or_default();
    let mut opts = String::new();
    for v in &variants {
        let on = v.get("option_name").and_then(Value::as_str).unwrap_or("");
        let lb = v.get("label").and_then(Value::as_str).unwrap_or("");
        let extra = v.get("amount_cents").and_then(Value::as_i64);
        let line = match extra {
            Some(c) => format!("{on}: {lb} ({})", money_short(c, currency)),
            None => format!("{on}: {lb}"),
        };
        opts.push_str(&format!("<span class=\"opt\">{}</span>", esc(&line)));
    }
    let opts_block = if opts.is_empty() {
        String::new()
    } else {
        format!("<div style=\"margin-top:12px\"><label>Options</label><div>{opts}</div></div>")
    };
    let addon_block = if addons.trim().is_empty() {
        String::new()
    } else {
        let items: String = addons
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| format!("<span class=\"opt\">{}</span>", esc(l.trim())))
            .collect();
        format!("<div style=\"margin-top:12px\"><label>Add-ons</label><div>{items}</div></div>")
    };
    // The photos: the cover first, then the rest of the item's gallery.
    let cover = p.get("cover_image").and_then(Value::as_str).unwrap_or("");
    let images: Vec<String> = p
        .get("images")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|i| i.get("url").and_then(Value::as_str).map(str::to_string))
                .filter(|u| !u.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    let main_img = if cover.is_empty() {
        String::new()
    } else {
        format!("<img src=\"{}\" alt=\"{}\">", esc(cover), esc(name))
    };
    let more: String = images
        .iter()
        .filter(|u| cover.is_empty() || u.as_str() != cover)
        .take(8)
        .map(|u| format!("<img src=\"{}\" alt=\"{}\">", esc(u), esc(name)))
        .collect();
    let shots = if more.is_empty() {
        String::new()
    } else {
        format!("<div class=\"shots\">{more}</div>")
    };
    // The stock line: shown only when the owner tracks stock.
    let stock_line = match stock {
        Some(0) => "<div class=\"muted\" style=\"margin-top:8px\"><strong>Sold out</strong></div>"
            .to_string(),
        Some(n) => format!("<div class=\"muted\" style=\"margin-top:8px\">{n} left in stock</div>"),
        None => String::new(),
    };
    // ONE main button.
    let cta = item_cta(&state, tenant_id, product_id, &p).await;
    let (button_html, form_html) = match cta.kind {
        "archived" => (
            "<div class=\"muted\" style=\"margin-top:14px\">This item is no longer available.</div>"
                .to_string(),
            String::new(),
        ),
        "sold_out" => (
            "<div class=\"card\" style=\"display:inline-block;margin-top:14px;padding:10px 14px\">\
             <strong>Sold out</strong> <span class=\"muted\">— none left right now.</span></div>"
                .to_string(),
            String::new(),
        ),
        "start_free" | "buy" => (
            format!(
                "<a class=\"btn\" id=\"ctaMain\" href=\"{}\">{}</a>",
                esc(&cta.url),
                esc(&cta.label)
            ),
            String::new(),
        ),
        kind => {
            let kind = if kind == "quote" { "quote" } else { "booking" };
            let action = format!("/api/public/products/{}/request", slug);
            let button = format!(
                "<button class=\"btn\" id=\"reqOpen\" type=\"button\" data-kind=\"{kind}\">{}</button>",
                esc(&cta.label)
            );
            let form = format!(
                "<div id=\"reqBox\" style=\"display:none;margin-top:16px;max-width:520px\">\
                 <h2>{}</h2>\
                 <form id=\"reqForm\" novalidate>\
                 <input type=\"hidden\" id=\"reqKind\" value=\"{kind}\">\
                 <label>Your name<input id=\"reqName\" autocomplete=\"name\" required maxlength=\"120\"></label>\
                 <label>Email<input id=\"reqEmail\" type=\"email\" autocomplete=\"email\" required maxlength=\"254\"></label>\
                 <label>Phone (optional)<input id=\"reqPhone\" autocomplete=\"tel\" maxlength=\"40\"></label>\
                 <label>Anything we should know?<textarea id=\"reqNote\" rows=\"3\" maxlength=\"1000\"></textarea></label>\
                 <label class=\"check\"><input type=\"checkbox\" id=\"reqConsent\"><span>Email me news and offers from {biz}. Leave this unticked and you will only hear from them about this request.</span></label>\
                 <div style=\"margin-top:14px\"><button class=\"btn\" id=\"reqSend\" type=\"submit\">Send request</button></div>\
                 <div id=\"reqMsg\" class=\"muted\" style=\"margin-top:8px\"></div>\
                 </form></div>\
                 <script>(function(){{\
                   var open=document.getElementById('reqOpen');\
                   var box=document.getElementById('reqBox');\
                   if(open&&box){{open.addEventListener('click',function(e){{e.preventDefault();box.style.display='block';open.style.display='none';var n=document.getElementById('reqName');if(n)n.focus();}});}}\
                   var f=document.getElementById('reqForm');\
                   if(!f)return;\
                   f.addEventListener('submit',function(e){{\
                     e.preventDefault();\
                     var msg=document.getElementById('reqMsg'),btn=document.getElementById('reqSend');\
                     var body={{kind:document.getElementById('reqKind').value,name:document.getElementById('reqName').value,email:document.getElementById('reqEmail').value,phone:document.getElementById('reqPhone').value||null,note:document.getElementById('reqNote').value||null,marketing_opt_in:document.getElementById('reqConsent').checked}};\
                     btn.disabled=true;msg.textContent='Sending\\u2026';\
                     fetch('{action}',{{method:'POST',headers:{{'Content-Type':'application/json'}},body:JSON.stringify(body)}})\
                       .then(function(r){{return r.json().then(function(j){{return {{ok:r.ok,j:j}};}});}})\
                       .then(function(x){{\
                         if(x.ok&&x.j&&x.j.ok){{msg.textContent='';f.innerHTML='<p><strong>'+String(x.j.message||'Thank you.').replace(/[<>&]/g,'')+'</strong></p>';}}\
                         else{{btn.disabled=false;msg.textContent=(x.j&&x.j.message)||'Something went wrong. Please try again.';}}\
                       }})\
                       .catch(function(){{btn.disabled=false;msg.textContent='Something went wrong. Please try again.';}});\
                   }});\
                 }})();</script>",
                if kind == "quote" {
                    "Request a quote"
                } else {
                    "Book this"
                },
                biz = esc(&brand.business),
                action = esc(&action),
            );
            (button, form)
        }
    };
    let body = format!(
        "<div class=\"card\"><div class=\"muted\" style=\"margin-bottom:8px\">{business}</div>\
         <div class=\"hero\"><div style=\"flex:1;min-width:240px\"><h1>{name}</h1>\
         <div><span class=\"pill\">{t}</span></div>\
         <div class=\"price\" style=\"margin:12px 0\">{summary}</div>{stock_line}\
         <div>{desc}</div>{opts_block}{addon_block}\
         <div style=\"margin-top:18px\">{button_html}</div></div>\
         <div style=\"flex:1;min-width:240px\">{main_img}{shots}</div></div>{form_html}</div>",
        business = esc(&brand.business),
        name = esc(name),
        t = esc(t),
        summary = esc(summary),
        stock_line = stock_line,
        desc = if desc.trim().is_empty() {
            String::new()
        } else {
            desc.to_string()
        },
        opts_block = opts_block,
        addon_block = addon_block,
        button_html = button_html,
        main_img = main_img,
        shots = shots,
        form_html = form_html,
    );
    Html(public_shell(name, &brand, embed, &body)).into_response()
}

/// The body of a public "Book now" / "Request a quote" request. NO price field is read: the quote is
/// priced from the stored item, so a price the browser sends (or edits) changes nothing.
#[derive(Debug, Deserialize)]
pub struct ItemRequestBody {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub marketing_opt_in: Option<bool>,
}

/// `POST /api/public/products/:slug/request` — "Book now" / "Request a quote" from the item page.
/// Creates (or reuses, matched by EMAIL) the contact, a deal, and a DRAFT quote carrying this item
/// at the server's price. An internal item is 404; an archived item is closed.
pub async fn public_item_request(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(b): Json<ItemRequestBody>,
) -> ApiResult<Json<Value>> {
    let p = public_item(&state, &slug).await?;
    let tenant_id = sqlx::query_scalar::<_, Uuid>("SELECT tenant_id FROM products WHERE slug = $1")
        .bind(&slug)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::NotFound("That item was not found.".into()))?;
    let product_id: Uuid = p
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| AppError::NotFound("That item was not found.".into()))?;
    if !p.get("is_active").and_then(Value::as_bool).unwrap_or(true) {
        return Err(AppError::Conflict(
            "This item is no longer available.".into(),
        ));
    }
    let product_name = p
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let display = p
        .get("price_display")
        .and_then(Value::as_str)
        .unwrap_or("amount");
    let kind = match b.kind.as_deref().map(str::trim) {
        Some("quote") => "quote",
        Some("booking") | Some("book") => "booking",
        None => {
            if display == "quote" {
                "quote"
            } else {
                "booking"
            }
        }
        Some(_) => {
            return Err(AppError::Validation(
                "A request is either a booking or a quote.".into(),
            ))
        }
    };
    let buyer_name: String = b
        .name
        .as_deref()
        .map(clean)
        .unwrap_or_default()
        .chars()
        .take(120)
        .collect();
    if buyer_name.is_empty() {
        return Err(AppError::Validation("Enter your name.".into()));
    }
    let email = b.email.as_deref().map(clean).unwrap_or_default();
    if email.is_empty() {
        return Err(AppError::Validation(
            "Enter your email address so the seller can reply.".into(),
        ));
    }
    if !links::email_ok(&email) {
        return Err(AppError::Validation(
            "Enter a valid email address, like name@example.com.".into(),
        ));
    }
    let phone = b.phone.as_deref().map(clean).filter(|s| !s.is_empty());
    if let Some(ph) = &phone {
        if !links::phone_ok(ph) {
            return Err(AppError::Validation(
                "Enter a valid phone number (10 digits or more).".into(),
            ));
        }
    }
    let note: Option<String> = b
        .note
        .as_deref()
        .map(clean)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(1000).collect());
    // 1. The contact: an EXISTING contact with this email is reused; only a stranger is created.
    let contact_id = crate::deals::writer::find_or_create_contact(
        &state,
        tenant_id,
        &email,
        Some(&buyer_name),
        phone.as_deref(),
    )
    .await?
    .ok_or_else(|| {
        AppError::Validation("Enter your email address so the seller can reply.".into())
    })?;
    // 2. The marketing answer, exactly as the box was left — never assumed.
    if let Some(opt_in) = b.marketing_opt_in {
        let _ = crate::mail_compliance::record_consent(
            &state.db,
            tenant_id,
            &email,
            opt_in,
            if opt_in {
                "Public item page — marketing box ticked"
            } else {
                "Public item page — marketing box left unticked"
            },
        )
        .await;
    }
    // 3. The deal (the ONE deal writer).
    let price_cents = p
        .get("price_cents")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0);
    let currency = p
        .get("currency")
        .and_then(Value::as_str)
        .unwrap_or("USD")
        .to_string();
    let kind_word = if kind == "quote" {
        "Quote request"
    } else {
        "Booking request"
    };
    let mut deal_notes = format!("{kind_word} from the public item page (/p/{slug}).");
    if let Some(n) = &note {
        deal_notes.push_str(" Visitor wrote: ");
        deal_notes.push_str(n);
    }
    let deal_title: String = format!("{product_name} — {buyer_name}")
        .chars()
        .take(255)
        .collect();
    let actor = crate::deals::writer::Actor::system("public item page");
    let outcome = crate::deals::writer::upsert(
        &state,
        tenant_id,
        crate::deals::models::DealUpsert {
            external_ref: None,
            name: Some(deal_title),
            pipeline_id: None,
            pipeline: None,
            stage_id: None,
            stage: None,
            contact_id: Some(contact_id),
            contact_email: None,
            contact_name: None,
            contact_phone: None,
            company_id: None,
            company_name: None,
            value: Some(price_cents as f64 / 100.0),
            currency: Some(currency.clone()),
            probability: None,
            expected_close_date: None,
            owner_id: None,
            owner_email: None,
            source: Some("Public item page".to_string()),
            notes: Some(deal_notes),
            status: None,
            lost_reason: None,
            exchange_rate: None,
            collaborator_ids: None,
            custom_fields: None,
            metadata: None,
        },
        &actor,
    )
    .await?;
    let deal_id = outcome.deal.id;
    // 4. The DRAFT quote with this item at the SERVER price (unit_price_cents left empty -> the
    //    quote reader takes the product's stored price).
    let quote = crate::quotes::service::create_quote(
        &state.db,
        tenant_id,
        None,
        crate::quotes::service::QuoteInput {
            contact_id: Some(contact_id),
            deal_id: Some(deal_id),
            notes: Some(format!(
                "{kind_word} from the public item page: {product_name} — {buyer_name} asked for a {}.",
                if kind == "quote" { "quote" } else { "booking" }
            )),
            terms: None,
            expires_in_days: None,
            expires_at: None,
            currency: Some(currency),
            discount_cents: None,
            tax_rate_percent: None,
            accepted_stage_id: None,
            require_signature: None,
            items: Some(vec![crate::quotes::service::ItemInput {
                product_id: Some(product_id),
                name: None,
                description: None,
                quantity: Some(json!(1)),
                unit_price_cents: None,
            }]),
        },
    )
    .await?;
    Ok(Json(json!({
        "ok": true,
        "kind": kind,
        "quote_number": quote.quote_number,
        "message": format!(
            "Thank you — {} has your {} and will reply by email.",
            brand_name(&state, tenant_id).await,
            kind_word.to_lowercase()
        ),
    })))
}

async fn brand_name(state: &AppState, tenant_id: Uuid) -> String {
    shop_brand(&state.db, tenant_id).await.business
}

/// `GET /api/products/:id` etc. live in `products::router`.
pub async fn list_products_handler(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(f): Query<ProductFilter>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(list_products(&state, tenant, &f).await?))
}

pub async fn get_product_handler(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(get_product(&state, tenant, id).await?))
}

pub async fn list_groups_handler(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let groups = list_groups(&state.db, tenant).await?;
    Ok(Json(json!({ "groups": groups })))
}

/// `GET /api/products/public/:slug` is the JSON item read; the header import keeps `header` in
/// play for the public JSON content type used by the body-deadline middleware.
#[allow(dead_code)]
fn _ct_json() -> header::HeaderName {
    header::CONTENT_TYPE
}
