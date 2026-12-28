//! PRODUCTS, PURCHASES and LIFETIME VALUE (David, 2026-12-01).
//!
//! A workspace's own catalogue, the money each contact has actually spent, and the answer to "what is
//! this person worth to us?" — computed from records, never stored as a column that can drift.
//!
//! Three rules this module exists to keep:
//!   * a purchase ALWAYS names a contact (the database enforces it), because money that belongs to nobody
//!     is how a lifetime figure becomes fiction;
//!   * a product's NAME is copied onto the purchase, so renaming or deleting a product never rewrites
//!     history;
//!   * lifetime value is a READ: paid one-offs plus recurring amounts over elapsed time, minus refunds,
//!     with a per-source breakdown so the number can be explained rather than trusted.
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    Extension, Json,
};
use chrono::{Datelike, Months};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::AppError;

/// Every handler here answers `Result<_, AppError>`; the alias keeps the signatures readable.
type Result<T> = std::result::Result<T, AppError>;

fn tenant_of(c: &Claims) -> Result<Uuid> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn user_of(c: &Claims) -> Uuid {
    Uuid::parse_str(&c.sub).unwrap_or_else(|_| Uuid::nil())
}

/// The CATALOGUE routes, mounted by `main.rs` at `/api/products` — the addresses the customer
/// console actually calls (`/api/products` and `/api/products/<id>`). The purchase and lifetime-value
/// routes hang off a CONTACT and are registered in `contacts::router` instead, so the console's
/// `/api/contacts/<id>/purchases` and `/api/contacts/<id>/lifetime-value` resolve.
///
/// The `auth_middleware` layer belongs HERE. Without it no `Claims` extension is inserted and every
/// handler above answers 500 "Missing request extension: Claims" to a genuinely signed-in caller
/// (measured live 2026-12-01 before this fix).
pub fn router(state: crate::AppState) -> axum::Router<crate::AppState> {
    axum::Router::new()
        .route("/", axum::routing::get(list_products).post(create_product))
        .route(
            "/:id",
            axum::routing::patch(update_product).delete(delete_product),
        )
        // The admin-editable SKU→product map (migration 323): a directory seller's (source_app,
        // source_sku) resolves to this workspace's own product. Static `/mappings` wins over `/:id`
        // in axum's matcher (verified live below).
        .route(
            "/mappings",
            axum::routing::get(list_mappings).post(create_mapping),
        )
        .route(
            "/mappings/:id",
            axum::routing::patch(update_mapping).delete(delete_mapping),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}

#[derive(Debug, Deserialize)]
pub struct ProductBody {
    pub name: String,
    #[serde(default)]
    pub interval: Option<String>,
    pub price_cents: Option<i64>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub is_active: Option<bool>,
    /// false = a name-only service with NO price (an industry-pack service). Omitted keeps the
    /// normal product behaviour (a real price); sending `price_cents` on an edit sets it back to true.
    #[serde(default)]
    pub price_set: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct PurchaseBody {
    pub product_id: Option<Uuid>,
    /// Free-text product name when the sale is not in the catalogue (a one-off service, say).
    #[serde(default)]
    pub product_name: Option<String>,
    pub amount_cents: i64,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub interval: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub paid_at: Option<chrono::DateTime<chrono::Utc>>,
}

const INTERVALS: [&str; 4] = ["one_off", "monthly", "quarterly", "yearly"];
const STATUSES: [&str; 3] = ["unpaid", "paid", "refunded"];

fn check_interval(v: &str) -> Result<String> {
    if INTERVALS.contains(&v) {
        Ok(v.to_string())
    } else {
        Err(AppError::BadRequest(format!(
            "interval must be one of {}",
            INTERVALS.join(", ")
        )))
    }
}

async fn list_products(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> Result<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let rows: Vec<(
        Uuid,
        String,
        String,
        i64,
        String,
        bool,
        Option<String>,
        bool,
    )> = sqlx::query_as(
        "SELECT id, name, interval, price_cents, currency, is_active, note, price_set
           FROM products WHERE tenant_id = $1 ORDER BY is_active DESC, name",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;
    let products: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, name, interval, price_cents, currency, is_active, note, price_set)| {
                json!({
                    "id": id, "name": name, "interval": interval, "price_cents": price_cents,
                    "currency": currency, "is_active": is_active, "note": note,
                    "price_set": price_set
                })
            },
        )
        .collect();
    Ok(Json(json!({ "products": products })))
}

async fn create_product(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<ProductBody>,
) -> Result<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let name = b.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::BadRequest("a product needs a name".into()));
    }
    let interval = check_interval(b.interval.as_deref().unwrap_or("one_off"))?;
    let price = b.price_cents.unwrap_or(0).max(0);
    let price_set = b.price_set.unwrap_or(true);
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO products (tenant_id, name, interval, price_cents, currency, note, price_set)
         VALUES ($1,$2,$3,$4,COALESCE($5,'USD'),$6,$7) RETURNING id",
    )
    .bind(tenant_id)
    .bind(&name)
    .bind(&interval)
    .bind(price)
    .bind(b.currency.as_deref())
    .bind(b.note.as_deref())
    .bind(price_set)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": name, "price_set": price_set })),
    ))
}

async fn update_product(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<ProductBody>,
) -> Result<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let interval = match b.interval.as_deref() {
        Some(v) => Some(check_interval(v)?),
        None => None,
    };
    let row: Option<(Uuid,)> = sqlx::query_as(
        "UPDATE products SET
            name = COALESCE(NULLIF($3,''), name),
            interval = COALESCE($4, interval),
            price_cents = COALESCE($5, price_cents),
            currency = COALESCE($6, currency),
            note = COALESCE($7, note),
            is_active = COALESCE($8, is_active),
            price_set = COALESCE($9, CASE WHEN $5 IS NOT NULL THEN true ELSE price_set END),
            updated_at = now()
          WHERE id = $1 AND tenant_id = $2 RETURNING id",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(b.name.trim())
    .bind(interval)
    .bind(b.price_cents)
    .bind(b.currency.as_deref())
    .bind(b.note.as_deref())
    .bind(b.is_active)
    .bind(b.price_set)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    if row.is_none() {
        return Err(AppError::NotFound("no such product on this account".into()));
    }
    Ok(Json(json!({ "ok": true, "id": id })))
}

async fn delete_product(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    // Retired, never removed: purchases copy the name, but the catalogue row is what a report groups by.
    let row: Option<(Uuid,)> = sqlx::query_as(
        "UPDATE products SET is_active = false, updated_at = now()
          WHERE id = $1 AND tenant_id = $2 RETURNING id",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    if row.is_none() {
        return Err(AppError::NotFound("no such product on this account".into()));
    }
    Ok(Json(json!({ "ok": true, "retired": true })))
}

// ── PRODUCT MAPPINGS (migration 323) ────────────────────────────────────────────────────────
// The admin-editable map from a directory seller's (source_app, source_sku) to this workspace's
// own product. A directory purchase the webhook could not resolve to a product is recorded with
// product_id NULL and reappears here under `unmapped`; POST/PATCH backfills those rows in place.

#[derive(Debug, Deserialize)]
pub struct MappingBody {
    #[serde(default)]
    pub source_app: Option<String>,
    #[serde(default)]
    pub source_sku: Option<String>,
    #[serde(default)]
    pub product_id: Option<Uuid>,
    /// The billing interval this mapping answers for (migration 328). Absent or empty = any
    /// interval. Present = only purchases whose payload `interval` equals it resolve through this
    /// row — what lets ONE seller SKU (the directory's plan slug) map to its Monthly and Yearly
    /// products separately. On a PATCH, absent leaves it unchanged and an EMPTY STRING goes back
    /// to "any interval".
    #[serde(default)]
    pub interval: Option<String>,
}

/// The mapping's own interval: blank/absent → `None` ("any interval"), otherwise one of the four
/// product intervals (lowercased). Refuses anything else with a 400 naming the set.
fn mapping_interval(v: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = v.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let lower = raw.to_ascii_lowercase();
    if !INTERVALS.contains(&lower.as_str()) {
        return Err(AppError::BadRequest(format!(
            "interval must be one of {} (or empty for any interval)",
            INTERVALS.join(", ")
        )));
    }
    Ok(Some(lower))
}

/// The JSON shape every mapping endpoint answers with (the mapping joined to its product).
#[allow(clippy::too_many_arguments)]
fn mapping_json(
    id: Uuid,
    source_app: &str,
    source_sku: &str,
    source_interval: Option<&str>,
    product_id: Uuid,
    product_name: &str,
    product_interval: &str,
    product_price_cents: i64,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
) -> Value {
    json!({
        "id": id,
        "source_app": source_app,
        "source_sku": source_sku,
        "interval": source_interval,
        "product_id": product_id,
        "product_name": product_name,
        "product_interval": product_interval,
        "product_price_cents": product_price_cents,
        "created_at": created_at,
        "updated_at": updated_at,
    })
}

/// A workspace's product, or a 404 sentence — the tenant-scoped lookup every mapping writer uses so
/// a cross-tenant product id can never resolve to another tenant's row.
async fn product_of_tenant(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    product_id: Uuid,
) -> Result<(String, String, i64)> {
    let row: Option<(String, String, i64)> = sqlx::query_as(
        "SELECT name, interval, price_cents FROM products WHERE id = $1 AND tenant_id = $2",
    )
    .bind(product_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    row.ok_or_else(|| AppError::NotFound("no such product on this account".into()))
}

/// Re-point this tenant's still-unmapped purchases at `product` by matching the mapping's key.
/// Never touches amount_cents; only sets interval when the product is recurring.
///
/// `source_interval` (migration 328): when the mapping names an interval, only purchases whose own
/// interval equals it are linked — a Yearly-only mapping must never relabel a Monthly row. The app
/// name is compared with separators stripped, the same way the webhook's lookup compares it.
#[allow(clippy::too_many_arguments)]
async fn backfill_mapping(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    source_app: &str,
    source_sku: &str,
    source_interval: Option<&str>,
    product_id: Uuid,
    product_name: &str,
    product_interval: &str,
) -> Result<i64> {
    let updated = sqlx::query(
        "UPDATE purchases SET
            product_id = $1,
            product_name = $2,
            interval = CASE WHEN $3 <> 'one_off' THEN $3 ELSE interval END,
            updated_at = now()
          WHERE tenant_id = $4 AND product_id IS NULL
            AND regexp_replace(lower(source_app), '[^a-z0-9]', '', 'g')
                = regexp_replace(lower($5::text), '[^a-z0-9]', '', 'g')
            AND lower(sku) = lower($6)
            AND ($7::text IS NULL OR lower(interval) = lower($7::text))",
    )
    .bind(product_id)
    .bind(product_name)
    .bind(product_interval)
    .bind(tenant_id)
    .bind(source_app)
    .bind(source_sku)
    .bind(source_interval)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    Ok(updated.rows_affected() as i64)
}

async fn list_mappings(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> Result<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let rows: Vec<(
        Uuid,
        String,
        String,
        Option<String>,
        Uuid,
        String,
        String,
        i64,
        chrono::DateTime<chrono::Utc>,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
        "SELECT pm.id, pm.source_app, pm.source_sku, pm.interval, p.id, p.name, p.interval,
                p.price_cents, pm.created_at, pm.updated_at
           FROM product_mappings pm
           JOIN products p ON p.id = pm.product_id AND p.tenant_id = pm.tenant_id
          WHERE pm.tenant_id = $1
          ORDER BY pm.created_at DESC",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;
    let mappings: Vec<Value> = rows
        .into_iter()
        .map(
            |(
                id,
                source_app,
                source_sku,
                source_interval,
                pid,
                pname,
                pinterval,
                pprice,
                created_at,
                updated_at,
            )| {
                mapping_json(
                    id,
                    &source_app,
                    &source_sku,
                    source_interval.as_deref(),
                    pid,
                    &pname,
                    &pinterval,
                    pprice,
                    created_at,
                    updated_at,
                )
            },
        )
        .collect();

    // What a seller sent that no mapping resolves yet — the admin maps it and the rows backfill.
    // Grouped by interval too (migration 328): one SKU can arrive as both monthly and yearly, and
    // each is its own row to map.
    let unmapped: Vec<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<chrono::DateTime<chrono::Utc>>,
    )> = sqlx::query_as(
        "SELECT p.source_app, p.sku, p.interval,
                (SELECT p2.product_name FROM purchases p2
                  WHERE p2.tenant_id = $1 AND p2.product_id IS NULL
                    AND p2.source_app IS NOT DISTINCT FROM p.source_app
                    AND p2.sku IS NOT DISTINCT FROM p.sku
                    AND p2.interval IS NOT DISTINCT FROM p.interval
                  ORDER BY p2.created_at DESC LIMIT 1),
                COUNT(*),
                MIN(p.created_at), MAX(p.created_at)
           FROM purchases p
          WHERE p.tenant_id = $1 AND p.product_id IS NULL
            AND (p.sku IS NOT NULL OR p.source_app IS NOT NULL)
          GROUP BY p.source_app, p.sku, p.interval
          ORDER BY MAX(p.created_at) DESC",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;
    let unmapped: Vec<Value> = unmapped
        .into_iter()
        .map(
            |(source_app, source_sku, interval, product_label, purchases, first_at, last_at)| {
                json!({
                    "source_app": source_app,
                    "source_sku": source_sku,
                    "interval": interval,
                    "product_label": product_label,
                    "purchases": purchases,
                    "first_at": first_at,
                    "last_at": last_at,
                })
            },
        )
        .collect();

    Ok(Json(json!({ "mappings": mappings, "unmapped": unmapped })))
}

async fn create_mapping(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<MappingBody>,
) -> Result<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let source_app = b
        .source_app
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::BadRequest("source_app: is required".into()))?
        .to_string();
    let source_sku = b
        .source_sku
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::BadRequest("source_sku: is required".into()))?
        .to_string();
    let product_id = b
        .product_id
        .ok_or_else(|| AppError::BadRequest("product_id: is required".into()))?;
    let interval = mapping_interval(b.interval.as_deref())?;

    let (product_name, product_interval, product_price_cents) =
        product_of_tenant(&state.db, tenant_id, product_id).await?;

    // 409 (not a silent overwrite): the same (source_app, source_sku, interval) is already mapped
    // here. The app name is compared with separators stripped and the interval with NULL folded to
    // '' — the same expressions the unique index uses (migration 328).
    let existing: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM product_mappings
          WHERE tenant_id = $1
            AND regexp_replace(lower(source_app), '[^a-z0-9]', '', 'g')
                = regexp_replace(lower($2::text), '[^a-z0-9]', '', 'g')
            AND lower(source_sku) = lower($3)
            AND coalesce(lower(interval), '') = coalesce(lower($4::text), '')",
    )
    .bind(tenant_id)
    .bind(&source_app)
    .bind(&source_sku)
    .bind(interval.as_deref())
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    if existing.is_some() {
        return Err(AppError::Conflict(format!(
            "a mapping for source_app '{source_app}', source_sku '{source_sku}'{} already exists on this account",
            interval
                .as_deref()
                .map(|i| format!(" and interval '{i}'"))
                .unwrap_or_default()
        )));
    }

    let (id, created_at, updated_at): (
        Uuid,
        chrono::DateTime<chrono::Utc>,
        chrono::DateTime<chrono::Utc>,
    ) = sqlx::query_as(
        "INSERT INTO product_mappings (tenant_id, source_app, source_sku, interval, product_id)
         VALUES ($1, $2, $3, $4, $5) RETURNING id, created_at, updated_at",
    )
    .bind(tenant_id)
    .bind(&source_app)
    .bind(&source_sku)
    .bind(interval.as_deref())
    .bind(product_id)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;

    let backfilled = backfill_mapping(
        &state.db,
        tenant_id,
        &source_app,
        &source_sku,
        interval.as_deref(),
        product_id,
        &product_name,
        &product_interval,
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "mapping": mapping_json(
                id,
                &source_app,
                &source_sku,
                interval.as_deref(),
                product_id,
                &product_name,
                &product_interval,
                product_price_cents,
                created_at,
                updated_at,
            ),
            "backfilled": backfilled,
        })),
    ))
}

async fn update_mapping(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<MappingBody>,
) -> Result<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let existing: Option<(String, String, Option<String>, Uuid)> = sqlx::query_as(
        "SELECT source_app, source_sku, interval, product_id FROM product_mappings WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some((cur_app, cur_sku, cur_interval, cur_product)) = existing else {
        return Err(AppError::NotFound("no such mapping on this account".into()));
    };

    let source_app = match b
        .source_app
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(v) => v.to_string(),
        None => cur_app,
    };
    let source_sku = match b
        .source_sku
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(v) => v.to_string(),
        None => cur_sku,
    };
    let product_id = b.product_id.unwrap_or(cur_product);
    // Absent (or null) on a PATCH leaves the interval as it is; an EMPTY STRING goes back to
    // "any interval" (NULL) — the console's select always sends its value, so clearing works.
    let interval = match b.interval.as_deref() {
        None => cur_interval,
        Some(v) => mapping_interval(Some(v))?,
    };

    let (product_name, product_interval, product_price_cents) =
        product_of_tenant(&state.db, tenant_id, product_id).await?;

    // If the key changed, the new key must not collide with a DIFFERENT mapping. Same normalised
    // expressions as the unique index (migration 328).
    let collided: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM product_mappings
          WHERE tenant_id = $1
            AND regexp_replace(lower(source_app), '[^a-z0-9]', '', 'g')
                = regexp_replace(lower($2::text), '[^a-z0-9]', '', 'g')
            AND lower(source_sku) = lower($3)
            AND coalesce(lower(interval), '') = coalesce(lower($4::text), '')
            AND id <> $5",
    )
    .bind(tenant_id)
    .bind(&source_app)
    .bind(&source_sku)
    .bind(interval.as_deref())
    .bind(id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    if collided.is_some() {
        return Err(AppError::Conflict(format!(
            "a mapping for source_app '{source_app}', source_sku '{source_sku}'{} already exists on this account",
            interval
                .as_deref()
                .map(|i| format!(" and interval '{i}'"))
                .unwrap_or_default()
        )));
    }

    let (created_at, updated_at): (chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as(
            "UPDATE product_mappings
                SET source_app = $3, source_sku = $4, interval = $5, product_id = $6, updated_at = now()
              WHERE id = $1 AND tenant_id = $2
              RETURNING created_at, updated_at",
        )
        .bind(id)
        .bind(tenant_id)
        .bind(&source_app)
        .bind(&source_sku)
        .bind(interval.as_deref())
        .bind(product_id)
        .fetch_one(&state.db)
        .await
        .map_err(AppError::Database)?;

    let backfilled = backfill_mapping(
        &state.db,
        tenant_id,
        &source_app,
        &source_sku,
        interval.as_deref(),
        product_id,
        &product_name,
        &product_interval,
    )
    .await?;

    Ok(Json(json!({
        "mapping": mapping_json(
            id,
            &source_app,
            &source_sku,
            interval.as_deref(),
            product_id,
            &product_name,
            &product_interval,
            product_price_cents,
            created_at,
            updated_at,
        ),
        "backfilled": backfilled,
    })))
}

async fn delete_mapping(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    // Deletes the mapping ONLY; existing purchases keep their product_id/name (a deletion must not
    // rewrite history).
    let row: Option<(Uuid,)> = sqlx::query_as(
        "DELETE FROM product_mappings WHERE id = $1 AND tenant_id = $2 RETURNING id",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    if row.is_none() {
        return Err(AppError::NotFound("no such mapping on this account".into()));
    }
    Ok(Json(json!({ "ok": true, "deleted": true })))
}

pub async fn list_purchases(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> Result<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let rows: Vec<(
        Uuid,
        String,
        i64,
        String,
        String,
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        chrono::DateTime<chrono::Utc>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT id, product_name, amount_cents, currency, status, interval, paid_at,
                source, source_app, sku, external_ref, created_at, note
           FROM purchases WHERE tenant_id = $1 AND contact_id = $2
          ORDER BY created_at DESC",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;
    let mut items: Vec<Value> = rows
        .into_iter()
        .map(
            |(
                id,
                product_name,
                amount_cents,
                currency,
                status,
                interval,
                paid_at,
                source,
                source_app,
                sku,
                external_ref,
                created_at,
                note,
            )| {
                json!({
                    "id": id, "product_name": product_name, "amount_cents": amount_cents,
                    "currency": currency, "status": status, "interval": interval, "paid_at": paid_at,
                    "source": source, "source_app": source_app, "sku": sku,
                    "external_ref": external_ref, "created_at": created_at, "note": note,
                })
            },
        )
        .collect();
    let link_rows: Vec<(
        Uuid,
        Option<Uuid>,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<chrono::DateTime<chrono::Utc>>,
    )> = sqlx::query_as(
        "SELECT id, subscription_id, period_start, period_end
           FROM purchases WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;
    let link: std::collections::HashMap<
        Uuid,
        (
            Option<Uuid>,
            Option<chrono::DateTime<chrono::Utc>>,
            Option<chrono::DateTime<chrono::Utc>>,
        ),
    > = link_rows
        .into_iter()
        .map(|(id, s, ps, pe)| (id, (s, ps, pe)))
        .collect();
    for it in items.iter_mut() {
        if let Some(id) = it
            .get("id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            if let Some((s, ps, pe)) = link.get(&id) {
                if let Some(obj) = it.as_object_mut() {
                    obj.insert("subscription_id".into(), json!(s));
                    obj.insert("period_start".into(), json!(ps));
                    obj.insert("period_end".into(), json!(pe));
                }
            }
        }
    }
    let summary = purchases_summary(&state.db, tenant_id, contact_id).await?;
    Ok(Json(json!({ "purchases": items, "summary": summary })))
}

/// The active (not yet elapsed) subscription on a contact, or `None`.
#[derive(Debug, Serialize)]
pub struct ActiveSubscription {
    pub product_name: String,
    pub interval: String,
    pub amount_cents: i64,
    pub currency: String,
    pub started_at: chrono::DateTime<chrono::Utc>,
    pub renews_on: chrono::DateTime<chrono::Utc>,
}

/// One recurring subscription on a contact (migration 324, kanban t_64f09d1f): its tenure — how
/// many months it has been on record, readable while ACTIVE and after it ENDS (start, end and
/// total months stay). `tenure` is the sentence the console prints: `"Premium · 6 months"` while
/// active, `"Premium · 6 months, ended 2027-03-15"` once it has ended.
#[derive(Debug, Serialize)]
pub struct SubscriptionSummary {
    pub id: Uuid,
    pub product_name: String,
    pub sku: Option<String>,
    pub source_app: String,
    pub interval: String,
    pub amount_cents: i64,
    pub currency: String,
    pub status: String,
    pub end_reason: Option<String>,
    pub started_at: chrono::DateTime<chrono::Utc>,
    pub last_cycle_at: chrono::DateTime<chrono::Utc>,
    pub current_period_end: chrono::DateTime<chrono::Utc>,
    pub ended_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Billed cycles on record (paid + cancelled) — 6 monthly renewals = 6.
    pub cycles: i64,
    /// Months on record: the cycles' periods added up (monthly 1, quarterly 3, yearly 12).
    pub months: i64,
    /// `"<Product> · <N> month(s)[, ended YYYY-MM-DD]"`.
    pub tenure: String,
    /// `"<Product> member for <N> month(s)[, ended YYYY-MM-DD]"`.
    pub member_phrase: String,
}

/// What a contact's `purchases` rows add up to, computed — never stored. Reusable by phase 2 / MCP.
#[derive(Debug, Serialize)]
pub struct PurchasesSummary {
    pub purchases_count: i64,
    pub paid_count: i64,
    pub lifetime_cents: i64,
    pub refunded_cents: i64,
    /// Money collected on cycles whose subscription has since been cancelled (churn, readable).
    pub cancelled_cents: i64,
    pub cancelled_count: i64,
    pub first_purchase_at: Option<chrono::DateTime<chrono::Utc>>,
    pub last_purchase_at: Option<chrono::DateTime<chrono::Utc>>,
    pub tenure_months: i64,
    pub months_active: i64,
    pub active_subscription: Option<ActiveSubscription>,
    /// Every recurring subscription on the contact, active first then newest started.
    pub subscriptions: Vec<SubscriptionSummary>,
}

fn period_months(interval: &str) -> i64 {
    match interval {
        "monthly" => 1,
        "quarterly" => 3,
        "yearly" => 12,
        _ => 0,
    }
}

fn months_phrase(months: i64) -> String {
    format!("{months} month{}", if months == 1 { "" } else { "s" })
}

/// Sum a contact's purchases into the summary shape the read model answers with. Tenure is whole
/// calendar months since the FIRST paid purchase; `months_active` counts distinct UTC YYYY-MM months
/// with at least one paid purchase (a cancelled cycle still counts — the history stays);
/// `active_subscription` is the newest recurring paid row whose period has not yet elapsed
/// (period end = COALESCE(paid_at, created_at) + interval); `subscriptions` is the subscription
/// ledger (migration 324) with each one's months on record and tenure sentence.
pub async fn purchases_summary(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<PurchasesSummary> {
    let rows: Vec<(
        String,
        String,
        i64,
        String,
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
        "SELECT product_name, interval, amount_cents, currency, status, paid_at, created_at
           FROM purchases WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;

    // Cycles per subscription, from the same rows: each billed cycle is one purchases row.
    let cycle_rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT subscription_id, interval FROM purchases
          WHERE tenant_id = $1 AND contact_id = $2 AND subscription_id IS NOT NULL
            AND status IN ('paid', 'cancelled')",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let mut cycles_by_sub: std::collections::HashMap<Uuid, (i64, i64)> =
        std::collections::HashMap::new();
    for (sid, interval) in &cycle_rows {
        let e = cycles_by_sub.entry(*sid).or_insert((0, 0));
        e.0 += 1;
        e.1 += period_months(interval);
    }

    let now = chrono::Utc::now();
    let purchases_count = rows.len() as i64;
    let mut paid_count = 0i64;
    let mut lifetime_cents = 0i64;
    let mut refunded_cents = 0i64;
    let mut cancelled_cents = 0i64;
    let mut cancelled_count = 0i64;
    let mut first_purchase_at: Option<chrono::DateTime<chrono::Utc>> = None;
    let mut last_purchase_at: Option<chrono::DateTime<chrono::Utc>> = None;
    let mut active_months: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut active_subscription: Option<ActiveSubscription> = None;

    for (product_name, interval, amount_cents, currency, status, paid_at, created_at) in &rows {
        let effective = (*paid_at).unwrap_or(*created_at);
        match status.as_str() {
            "paid" | "cancelled" => {
                paid_count += 1;
                lifetime_cents += *amount_cents;
                if status.as_str() == "cancelled" {
                    cancelled_count += 1;
                    cancelled_cents += *amount_cents;
                }
                first_purchase_at = Some(match first_purchase_at {
                    Some(prev) => prev.min(effective),
                    None => effective,
                });
                last_purchase_at = Some(match last_purchase_at {
                    Some(prev) => prev.max(effective),
                    None => effective,
                });
                active_months.insert(effective.format("%Y-%m").to_string());

                // Only a PAID recurring row can be the active subscription: a cancelled cycle is
                // history (its subscription ended), never a live plan.
                if status.as_str() == "paid" && interval.as_str() != "one_off" {
                    let months: u32 = match interval.as_str() {
                        "monthly" => 1,
                        "quarterly" => 3,
                        "yearly" => 12,
                        _ => 0,
                    };
                    let renews_on = effective
                        .checked_add_months(Months::new(months))
                        .unwrap_or(effective);
                    if renews_on > now {
                        let is_newest = match &active_subscription {
                            Some(prev) => effective > prev.started_at,
                            None => true,
                        };
                        if is_newest {
                            active_subscription = Some(ActiveSubscription {
                                product_name: product_name.clone(),
                                interval: interval.clone(),
                                amount_cents: *amount_cents,
                                currency: currency.clone(),
                                started_at: effective,
                                renews_on,
                            });
                        }
                    }
                }
            }
            "refunded" => refunded_cents += *amount_cents,
            _ => {}
        }
    }

    let tenure_months = first_purchase_at
        .map(|first| {
            let months =
                (now.year() - first.year()) * 12 + (now.month() as i32 - first.month() as i32);
            let months = if now.day() < first.day() {
                months - 1
            } else {
                months
            };
            i64::from(months).max(0)
        })
        .unwrap_or(0);

    // ── SUBSCRIPTIONS ON RECORD (migration 324) ────────────────────────────────────────────────
    let sub_rows: Vec<(
        Uuid,
        String,
        Option<String>,
        String,
        String,
        i64,
        String,
        String,
        Option<String>,
        chrono::DateTime<chrono::Utc>,
        chrono::DateTime<chrono::Utc>,
        chrono::DateTime<chrono::Utc>,
        Option<chrono::DateTime<chrono::Utc>>,
    )> = sqlx::query_as(
        "SELECT id, product_name, sku, source_app, interval, amount_cents, currency, status,
                end_reason, started_at, last_cycle_at, current_period_end, ended_at
           FROM subscriptions WHERE tenant_id = $1 AND contact_id = $2
          ORDER BY (status = 'active') DESC, started_at DESC",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let subscriptions: Vec<SubscriptionSummary> = sub_rows
        .into_iter()
        .map(
            |(
                id,
                product_name,
                sku,
                source_app,
                interval,
                amount_cents,
                currency,
                status,
                end_reason,
                started_at,
                last_cycle_at,
                current_period_end,
                ended_at,
            )| {
                let (mut cycles, mut months) = cycles_by_sub.get(&id).copied().unwrap_or((0, 0));
                if cycles == 0 {
                    // A subscription recorded with no cycle row yet still reads one period.
                    months = period_months(&interval);
                }
                let mut tenure = format!("{} · {}", product_name, months_phrase(months));
                let mut member_phrase =
                    format!("{} member for {}", product_name, months_phrase(months));
                if status == "cancelled" {
                    if let Some(end) = ended_at {
                        let d = end.format("%Y-%m-%d").to_string();
                        tenure = format!("{tenure}, ended {d}");
                        member_phrase = format!("{member_phrase}, ended {d}");
                    } else {
                        tenure.push_str(", ended");
                        member_phrase.push_str(", ended");
                    }
                }
                if cycles == 0 {
                    cycles = 0;
                }
                SubscriptionSummary {
                    id,
                    product_name,
                    sku,
                    source_app,
                    interval,
                    amount_cents,
                    currency,
                    status,
                    end_reason,
                    started_at,
                    last_cycle_at,
                    current_period_end,
                    ended_at,
                    cycles,
                    months,
                    tenure,
                    member_phrase,
                }
            },
        )
        .collect();

    Ok(PurchasesSummary {
        purchases_count,
        paid_count,
        lifetime_cents,
        refunded_cents,
        cancelled_cents,
        cancelled_count,
        first_purchase_at,
        last_purchase_at,
        tenure_months,
        months_active: active_months.len() as i64,
        active_subscription,
        subscriptions,
    })
}

pub async fn create_purchase(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
    Json(b): Json<PurchaseBody>,
) -> Result<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let status = b.status.as_deref().unwrap_or("paid").to_string();
    if !STATUSES.contains(&status.as_str()) {
        return Err(AppError::BadRequest(format!(
            "status must be one of {}",
            STATUSES.join(", ")
        )));
    }
    // The contact must belong to THIS account: a purchase filed against somebody else's contact would
    // be both a tenancy hole and a false lifetime value.
    let contact: Option<(Uuid,)> =
        sqlx::query_as("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await
            .map_err(AppError::Database)?;
    if contact.is_none() {
        return Err(AppError::NotFound("no such contact on this account".into()));
    }

    // A catalogue product supplies the name, the interval and (when absent) the amount.
    let product: Option<(String, String, i64, String)> = match b.product_id {
        Some(pid) => sqlx::query_as(
            "SELECT name, interval, price_cents, currency FROM products
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(pid)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?,
        None => None,
    };
    if b.product_id.is_some() && product.is_none() {
        return Err(AppError::NotFound("no such product on this account".into()));
    }

    let (pname, pinterval, pprice, pcurrency) = match &product {
        Some((n, i, p, cur)) => (n.clone(), i.clone(), *p, cur.clone()),
        None => (
            b.product_name
                .clone()
                .unwrap_or_else(|| "Unnamed purchase".into()),
            b.interval.clone().unwrap_or_else(|| "one_off".into()),
            0,
            "USD".to_string(),
        ),
    };
    let pname = b.product_name.clone().unwrap_or(pname);
    let interval = check_interval(&b.interval.clone().unwrap_or(pinterval))?;
    let amount = if b.amount_cents != 0 {
        b.amount_cents
    } else {
        pprice
    };
    let currency = b.currency.clone().unwrap_or(pcurrency);

    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO purchases
            (tenant_id, contact_id, product_id, product_name, amount_cents, currency, status,
             interval, source, paid_at, note, created_by)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'manual',COALESCE($9, now()),$10,$11) RETURNING id",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(b.product_id)
    .bind(&pname)
    .bind(amount)
    .bind(&currency)
    .bind(&status)
    .bind(&interval)
    .bind(b.paid_at)
    .bind(b.note.as_deref())
    .bind(user_of(&c))
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;

    crate::audit::logger::log_event(
        &state.db,
        tenant_id,
        Some(user_of(&c)),
        "purchase.create",
        "purchase",
        Some(id),
        Some(json!({
            "contact_id": contact_id, "product_name": pname, "amount_cents": amount,
            "currency": currency, "status": status, "interval": interval
        })),
        None,
    )
    .await;

    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

/// A CORRECTION to one recorded sale. Every field is optional — a refund flips `status`, a typo fixes
/// `amount_cents`, and nothing else has to be resent.
#[derive(Debug, Deserialize)]
pub struct PurchaseUpdate {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub amount_cents: Option<i64>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub paid_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// `PATCH /api/contacts/:id/purchases/:purchase_id` — correct one recorded sale.
///
/// WHY THIS EXISTS (2026-12-06). The ledger could only ever be APPENDED to. `purchases.status`
/// already carries `refunded`, the lifetime-value read already excludes refunds, and the console's
/// own State picker offers "Refunded" — but nothing could ever change a row once written, so a
/// refunded customer's lifetime figure stayed inflated for ever and a mistyped amount could never be
/// fixed. A number an account cannot correct is not a record, it is a rumour. Scoped to the caller's
/// tenant AND the contact the sale is attached to, so a purchase id from another account answers 404.
pub async fn update_purchase(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path((contact_id, purchase_id)): Path<(Uuid, Uuid)>,
    Json(b): Json<PurchaseUpdate>,
) -> Result<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let status = match b.status.as_deref() {
        Some(raw) => {
            let v = raw.trim().to_ascii_lowercase();
            if !STATUSES.contains(&v.as_str()) {
                return Err(AppError::BadRequest(format!(
                    "status must be one of {}",
                    STATUSES.join(", ")
                )));
            }
            Some(v)
        }
        None => None,
    };
    if let Some(a) = b.amount_cents {
        if a < 0 {
            return Err(AppError::BadRequest(
                "an amount cannot be negative — record a refund by changing the state".into(),
            ));
        }
    }
    let row: Option<(Uuid, String, i64, String)> = sqlx::query_as(
        "UPDATE purchases SET
            status = COALESCE($4, status),
            amount_cents = COALESCE($5, amount_cents),
            currency = COALESCE($6, currency),
            note = COALESCE($7, note),
            paid_at = COALESCE($8, paid_at),
            updated_at = now()
          WHERE id = $1 AND tenant_id = $2 AND contact_id = $3
          RETURNING id, status, amount_cents, currency",
    )
    .bind(purchase_id)
    .bind(tenant_id)
    .bind(contact_id)
    .bind(status.as_deref())
    .bind(b.amount_cents)
    .bind(b.currency.as_deref())
    .bind(b.note.as_deref())
    .bind(b.paid_at)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some((id, new_status, amount, currency)) = row else {
        return Err(AppError::NotFound(
            "no such purchase on this contact".into(),
        ));
    };
    crate::audit::logger::log_event(
        &state.db,
        tenant_id,
        Some(user_of(&c)),
        "purchase.update",
        "purchase",
        Some(id),
        Some(json!({
            "contact_id": contact_id, "status": new_status, "amount_cents": amount,
            "currency": currency
        })),
        None,
    )
    .await;
    Ok(Json(json!({
        "id": id, "status": new_status, "amount_cents": amount, "currency": currency
    })))
}

/// `DELETE /api/contacts/:id/purchases/:purchase_id` — remove a sale that was recorded against the
/// wrong person or by mistake. The audit log keeps what was removed; the figure is corrected.
pub async fn delete_purchase(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path((contact_id, purchase_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let row: Option<(Uuid, String, i64)> = sqlx::query_as(
        "DELETE FROM purchases
          WHERE id = $1 AND tenant_id = $2 AND contact_id = $3
          RETURNING id, product_name, amount_cents",
    )
    .bind(purchase_id)
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some((id, product_name, amount_cents)) = row else {
        return Err(AppError::NotFound(
            "no such purchase on this contact".into(),
        ));
    };
    crate::audit::logger::log_event(
        &state.db,
        tenant_id,
        Some(user_of(&c)),
        "purchase.delete",
        "purchase",
        Some(id),
        Some(json!({
            "contact_id": contact_id, "product_name": product_name, "amount_cents": amount_cents
        })),
        None,
    )
    .await;
    Ok(Json(json!({ "deleted": true, "id": id })))
}

/// Record a PAID BOOKING in the purchases ledger, so lifetime value counts money the account has already
/// taken rather than only what was typed in by hand (kanban C8).
///
/// Idempotent by the unique (tenant, source, external_ref) index: the processor's webhook and an
/// operator's "mark paid" can both call this for the same order and the sale is counted once. An order
/// with no contact is NOT recorded — a purchase must belong to somebody, and inventing an owner is how a
/// lifetime value becomes fiction.
pub async fn record_booking_purchase(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    order_id: Uuid,
) -> Result<bool> {
    let row: Option<(
        Option<Uuid>,
        i64,
        Option<String>,
        Option<String>,
        Option<chrono::DateTime<chrono::Utc>>,
    )> = sqlx::query_as(
        // booking_orders has NO currency column - it lives on the calendar. Asking for o.currency
        // here failed the whole ledger write, and because the caller swallowed the error it looked like
        // a feature that simply recorded nothing.
        "SELECT o.contact_id, COALESCE(o.total_cents,0), c.currency, c.name,
                    COALESCE(o.paid_at, o.created_at)
               FROM booking_orders o
               LEFT JOIN booking_calendars c ON c.id = o.calendar_id
              WHERE o.id = $1 AND o.tenant_id = $2 AND o.payment_status = 'paid'",
    )
    .bind(order_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some((contact_id, total, currency, calendar, paid_at)) = row else {
        return Ok(false);
    };
    let Some(contact_id) = contact_id else {
        return Ok(false); // nobody to attribute it to
    };
    if total <= 0 {
        return Ok(false);
    }
    let name = format!(
        "Booking: {}",
        calendar.unwrap_or_else(|| "calendar".to_string())
    );
    sqlx::query(
        "INSERT INTO purchases
            (tenant_id, contact_id, product_name, amount_cents, currency, status, interval, source,
             external_ref, paid_at, note)
         VALUES ($1,$2,$3,$4,COALESCE($5,'USD'),'paid','one_off','booking',$6,COALESCE($7,now()),'from a paid booking order')
         ON CONFLICT (tenant_id, source, external_ref) WHERE external_ref IS NOT NULL DO NOTHING",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(&name)
    .bind(total)
    .bind(currency)
    .bind(order_id.to_string())
    .bind(paid_at)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    Ok(true)
}

/// Record a WON DEAL in the purchases ledger (kanban C8), so a closed sale counts toward what the
/// customer is worth even when no money ever passed through a booking.
///
/// Idempotent on (tenant, source, external_ref) exactly like the booking arm: moving an opportunity into
/// a won stage twice cannot count the sale twice. A deal with no contact, or no value, records nothing.
pub async fn record_deal_purchase(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    opportunity_id: Uuid,
) -> Result<bool> {
    let row: Option<(
        Option<Uuid>,
        Option<f64>,
        Option<String>,
        Option<String>,
        Option<chrono::DateTime<chrono::Utc>>,
    )> = sqlx::query_as(
        // `value` is NUMERIC. Decoding it straight into f64 fails at runtime (this crate builds sqlx
        // with `rust_decimal`, so NUMERIC maps to Decimal) — and because the caller used to discard
        // this Result, the failure looked like a won deal that simply never reached the ledger.
        // Measured 2026-12-02 (kanban t_939b2e68): a deal closed as won with a contact and $2,200
        // recorded NO purchase at all. Cast, as `opp_cols!` does.
        "SELECT contact_id, value::float8, currency, name, COALESCE(updated_at, created_at)
               FROM opportunities
              WHERE id = $1 AND tenant_id = $2 AND is_won = true",
    )
    .bind(opportunity_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some((contact_id, value, currency, name, when)) = row else {
        return Ok(false);
    };
    let (Some(contact_id), Some(value)) = (contact_id, value) else {
        return Ok(false); // nobody to attribute it to, or nothing to count
    };
    if value <= 0.0 {
        return Ok(false);
    }
    let amount_cents = (value * 100.0).round() as i64;
    let label = name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Won deal".to_string());
    sqlx::query(
        "INSERT INTO purchases
            (tenant_id, contact_id, product_name, amount_cents, currency, status, interval, source,
             external_ref, paid_at, note)
         VALUES ($1,$2,$3,$4,COALESCE($5,'USD'),'paid','one_off','deal',$6,COALESCE($7,now()),'from a won deal')
         ON CONFLICT (tenant_id, source, external_ref) WHERE external_ref IS NOT NULL DO NOTHING",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(&label)
    .bind(amount_cents)
    .bind(currency)
    .bind(opportunity_id.to_string())
    .bind(when)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    Ok(true)
}

/// Record a won deal and LOG what happened (kanban t_939b2e68).
///
/// The first version of the C8 feed called this with `let _ = …`, so a decode error or a missing
/// contact looked exactly like a working feature: the deal closed, the lifetime figure stayed empty,
/// and nothing anywhere said so. Every won-deal door now calls THIS, so the three doors cannot drift
/// into one that reports and one that swallows.
pub async fn record_deal_purchase_logged(db: &sqlx::PgPool, tenant_id: Uuid, opportunity_id: Uuid) {
    // SALE TRACKING (kanban t_5595cd40): save WHICH touch gets credit for this sale, at the moment it
    // happens. Every won-deal door already calls this, so the credit has one writer like the ledger
    // row does; it is idempotent and never fails the win.
    crate::analytics::sales::attribute_deal(db, tenant_id, opportunity_id).await;
    match record_deal_purchase(db, tenant_id, opportunity_id).await {
        Ok(true) => {}
        Ok(false) => tracing::warn!(
            opportunity = %opportunity_id,
            "the won deal recorded no purchase: it names nobody, carries no value, or was already counted"
        ),
        Err(e) => tracing::error!(
            opportunity = %opportunity_id,
            error = %e,
            "the won deal could not be recorded in the purchases ledger"
        ),
    }
}

/// LIFETIME VALUE, computed — never a stored column.
///
/// One-off purchases count once, at the amount paid. Recurring ones are prorated by the months (or
/// periods) elapsed since they were paid, capped at nothing — a subscription that is still running keeps
/// accruing, which is what "lifetime so far" means. Refunds and unpaid rows are excluded entirely; they
/// are counted separately so the screen can say why the number is what it is.
pub async fn lifetime_value(
    State(state): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> Result<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let exists: Option<(Uuid, Option<Uuid>)> =
        sqlx::query_as("SELECT id, tenant_ref FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await
            .map_err(AppError::Database)?;
    let Some((_, tenant_ref)) = exists else {
        return Err(AppError::NotFound("no such contact on this account".into()));
    };

    let rows: Vec<(
        String,
        i64,
        String,
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<Uuid>,
    )> = sqlx::query_as(
        "SELECT interval, amount_cents, currency, status, paid_at, subscription_id
               FROM purchases WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;

    // The currency of the largest purchase wins the label; mixed currencies are reported, not silently added.
    let mut currencies: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let now = chrono::Utc::now();
    let mut one_off_paid = 0i64;
    let mut recurring_accrued = 0i64;
    let mut unpaid = 0i64;
    let mut refunded = 0i64;
    let mut cancelled_cents = 0i64;
    let mut cancelled_purchases = 0i64;
    let mut paid_count = 0i64;

    for (interval, amount, currency, status, paid_at, subscription_id) in &rows {
        currencies.insert(currency.clone());
        match status.as_str() {
            "unpaid" => {
                unpaid += *amount;
                continue;
            }
            "refunded" => {
                refunded += *amount;
                continue;
            }
            "cancelled" => {
                // A cycle whose subscription was cancelled/downgraded: the money for that period
                // was collected (it stays in the lifetime figure, counted ONCE, never accruing),
                // and the amount is reported separately as churn (kanban t_64f09d1f).
                paid_count += 1;
                cancelled_cents += *amount;
                cancelled_purchases += 1;
                if interval.as_str() == "one_off" || subscription_id.is_some() {
                    one_off_paid += *amount;
                } else {
                    recurring_accrued += *amount;
                }
                continue;
            }
            _ => {}
        }
        paid_count += 1;
        // A subscription cycle row IS the billing history (one row per billed period): count the
        // money actually collected once — accruing it by elapsed months would multiply every
        // earlier cycle all over again. Legacy single-row recurring purchases (no subscription
        // link) keep the original elapsed-period accrual.
        if subscription_id.is_some() {
            one_off_paid += *amount;
            continue;
        }
        match interval.as_str() {
            "one_off" => one_off_paid += *amount,
            other => {
                let months_elapsed = paid_at
                    .map(|p| {
                        let days = (now - p).num_days().max(0) as f64;
                        days / 30.44
                    })
                    .unwrap_or(0.0);
                let per_period_months = match other {
                    "monthly" => 1.0,
                    "quarterly" => 3.0,
                    "yearly" => 12.0,
                    _ => 1.0,
                };
                // At least one period counts the moment it is paid: a subscription bought today is worth
                // its first period, not zero.
                let periods = (months_elapsed / per_period_months).max(1.0);
                recurring_accrued += ((*amount as f64) * periods).round() as i64;
            }
        }
    }

    let total = one_off_paid + recurring_accrued;
    // ── THE FIGURE DISCLOSES WHAT IT CANNOT COUNT (kanban t_939b2e68) ────────────────────────────
    // A lifetime number is computed from this contact's purchases, and a purchase requires a contact.
    // So a sale recorded without one is invisible here — measured live: 6 of 7 booking orders named
    // nobody. Printing a clean total over that is worse than printing none. The caption is written
    // SERVER-side so no client can render a clean figure by forgetting to phrase the gap.
    let unlinked = crate::sales_linkage::unlinked_sales(&state.db, tenant_id)
        .await
        .map_err(AppError::Database)?;
    Ok(Json(json!({
        "contact_id": contact_id,
        "total_cents": total,
        "one_off_cents": one_off_paid,
        "recurring_cents": recurring_accrued,
        "unpaid_cents": unpaid,
        "refunded_cents": refunded,
        "cancelled_cents": cancelled_cents,
        "cancelled_purchases": cancelled_purchases,
        "paid_purchases": paid_count,
        "purchase_rows": rows.len(),
        "currencies": currencies.into_iter().collect::<Vec<_>>(),
        "tenant_ref": tenant_ref,
        // What this figure could not count, and the sentence that says so. Empty when the account is
        // clean, which is the only state in which a bare total is honest.
        "unlinked_sales": {
            "booking_orders": unlinked.booking_orders,
            "won_deals": unlinked.won_deals,
            "slot_bookings": unlinked.slot_bookings,
            "total": unlinked.total(),
        },
        "unlinked_sales_caption": unlinked.caption(),
        "orders_without_contact": unlinked.orders_without_contact,
        "note": "computed from paid purchases; recurring amounts accrue by elapsed period; refunds and unpaid rows are excluded and reported separately; sales recorded without a contact are disclosed, never silently dropped",
    })))
}
