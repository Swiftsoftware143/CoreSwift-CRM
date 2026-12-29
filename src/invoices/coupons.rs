//! Discount codes (kanban t_c90937c7, Card 6B) — the code book, the money rule and the triggers.
//!
//! WHAT THIS MODULE OWNS
//!   * **The code book** — one row per discount code in ONE workspace: percent off (`kind =
//!     'percent'`, `percent_bp` 1..=9900) or a fixed amount off (`kind = 'amount'`,
//!     `amount_cents` > 0), an optional product restriction, a total use limit, a per-buyer
//!     limit, an expiry date and an active switch. The code is stored upper-cased and unique
//!     INSIDE its workspace only (`(tenant_id, code)`), so two accounts can both own SAVE20 and
//!     a code never resolves across accounts — every lookup is `tenant_id = $1`.
//!   * **The price rule** — [`compute_discount`] is the ONE calculation: percent is rounded
//!     half-up on the eligible cents, a fixed amount is capped at the eligible cents. The server
//!     always computes the discount from the stored row; a browser only ever sends the code, never
//!     an amount.
//!   * **The use counter** — `coupons.used_count` is spent inside the SAME transaction that holds
//!     the coupon row lock ([`lock_and_price`] → [`spend`]), so two buyers racing the last use of
//!     a 10-use code cannot both get it: the second waits on the lock, reads the new count and is
//!     refused in a plain sentence. [`release_for_invoice`] gives a use back when a draft holding
//!     a code is deleted or its invoice voided, and [`restore_on_full_refund`] gives it back only
//!     when the purchase is FULLY refunded ([`mark_redeemed`] flips a reservation to redeemed on
//!     the paid-in-full step).
//!   * **The triggers** — `CouponApplied` (the code was put on a checkout or an invoice) and
//!     `CouponRedeemed` (the invoice holding it was paid in full). Each fires ONCE per contact for
//!     a rule through the automation entry ledger (so a follow-up goes out on the first
//!     redemption, never once per redemption). A rule may name the code it watches
//!     (`trigger_config.code`).
//!
//! Every refusal is one plain sentence and moves no money.

use crate::errors::AppError;
use crate::invoices::links::LinkRow;
use crate::invoices::service::{self, ResolvedItem};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// A coupon exactly as stored (see migrations/352_coupons.sql).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CouponRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub code: String,
    pub description: Option<String>,
    pub kind: String,
    pub percent_bp: Option<i32>,
    pub amount_cents: Option<i64>,
    pub product_id: Option<Uuid>,
    pub currency: String,
    pub max_uses: Option<i32>,
    pub max_uses_per_buyer: Option<i32>,
    pub used_count: i32,
    pub expires_at: Option<DateTime<Utc>>,
    pub is_active: bool,
    pub created_by: Option<Uuid>,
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
pub struct CouponInput {
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// `percent` or `amount`.
    #[serde(default)]
    pub kind: Option<String>,
    /// The percent off as the operator typed it (20 or 12.5), never both with amount_cents.
    #[serde(default)]
    pub percent: Option<Value>,
    #[serde(default)]
    pub amount_cents: Option<i64>,
    /// Restrict the code to one product of this account.
    #[serde(default, deserialize_with = "double_opt")]
    pub product_id: Option<Option<Uuid>>,
    #[serde(default)]
    pub currency: Option<String>,
    /// Total uses allowed (null = unlimited).
    #[serde(default, deserialize_with = "double_opt")]
    pub max_uses: Option<Option<i64>>,
    /// Uses allowed per buyer (null = unlimited).
    #[serde(default, deserialize_with = "double_opt")]
    pub max_uses_per_buyer: Option<Option<i64>>,
    /// `YYYY-MM-DD` (end of that day, UTC) or an RFC 3339 datetime; null clears the expiry.
    #[serde(default)]
    pub expires_at: Option<Value>,
    /// Expire this many days from now (an easier way to say expires_at).
    #[serde(default)]
    pub expires_in_days: Option<i64>,
    #[serde(default)]
    pub is_active: Option<bool>,
}

/// A code locked and priced inside a transaction. The discount is the server's number.
#[derive(Debug, Clone)]
pub struct LockedCoupon {
    pub coupon: CouponRow,
    pub discount_cents: i64,
    pub eligible_cents: i64,
}

/// A priced code for a PREVIEW (nothing is spent and nothing is written).
#[derive(Debug, Clone)]
pub struct Quote {
    pub coupon: CouponRow,
    pub discount_cents: i64,
    pub eligible_cents: i64,
}

/// What the code is being priced against.
pub enum PriceScope<'a> {
    /// One payment link: its amount and its product (None = a custom-amount link).
    Link {
        amount_cents: i64,
        currency: &'a str,
        product_id: Option<Uuid>,
    },
    /// An invoice's lines.
    Items {
        items: &'a [ResolvedItem],
        currency: &'a str,
    },
}

// ── the code itself ─────────────────────────────────────────────────────────────────────────────

/// The stored form of a code: trimmed, upper-cased, 2-32 letters/numbers/dashes/underscores.
pub fn normalize_code(raw: &str) -> Result<String, AppError> {
    let up = raw.trim().to_uppercase();
    if up.len() < 2 || up.len() > 32 {
        return Err(AppError::Validation(
            "Enter a code of 2 to 32 letters or numbers.".into(),
        ));
    }
    if !up
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(AppError::Validation(
            "A code can use letters, numbers, dashes and underscores only.".into(),
        ));
    }
    Ok(up)
}

fn parse_percent_bp(v: &Value) -> Result<i32, AppError> {
    let n: f64 = match v {
        Value::Number(n) => n
            .as_f64()
            .ok_or_else(|| AppError::Validation("The percent off must be a number.".into()))?,
        Value::String(s) => {
            let s = s.trim().trim_end_matches('%').trim();
            s.parse::<f64>().map_err(|_| {
                AppError::Validation("The percent off must be a number, like 20.".into())
            })?
        }
        Value::Null => {
            return Err(AppError::Validation("Enter the percent off.".into()));
        }
        _ => {
            return Err(AppError::Validation(
                "The percent off must be a number, like 20.".into(),
            ));
        }
    };
    if !n.is_finite() || n <= 0.0 {
        return Err(AppError::Validation(
            "The percent off must be more than 0.".into(),
        ));
    }
    if n > 99.0 {
        return Err(AppError::Validation(
            "The percent off cannot be more than 99 % — use a fixed amount off to give a price away."
                .into(),
        ));
    }
    let bp = (n * 100.0).round() as i32;
    if bp < 1 {
        return Err(AppError::Validation(
            "The percent off must be at least 0.01 %.".into(),
        ));
    }
    Ok(bp)
}

/// `YYYY-MM-DD` means the end of that day (UTC); an RFC 3339 datetime is taken as given.
pub fn parse_expiry(v: &Value) -> Result<Option<DateTime<Utc>>, AppError> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                return Ok(None);
            }
            if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
                if let Some(nd) = d.and_hms_opt(23, 59, 59) {
                    return Ok(Some(DateTime::<Utc>::from_naive_utc_and_offset(nd, Utc)));
                }
            }
            if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
                return Ok(Some(dt.with_timezone(&Utc)));
            }
            Err(AppError::Validation(
                "That expiry date could not be read — use a date like 2026-12-31.".into(),
            ))
        }
        _ => Err(AppError::Validation(
            "That expiry date could not be read — use a date like 2026-12-31.".into(),
        )),
    }
}

/// "20", "12.5", "12.25" for a basis-point percent.
pub fn percent_label(bp: i32) -> String {
    let whole = bp / 100;
    let frac = bp % 100;
    if frac == 0 {
        format!("{whole}")
    } else if frac % 10 == 0 {
        format!("{whole}.{}", frac / 10)
    } else {
        format!("{whole}.{frac:02}")
    }
}

/// "20% off" or "$25.00 off".
pub fn coupon_label(c: &CouponRow) -> String {
    if c.kind == "percent" {
        format!("{}% off", percent_label(c.percent_bp.unwrap_or(0)))
    } else {
        format!(
            "{} off",
            service::money(c.amount_cents.unwrap_or(0), &c.currency)
        )
    }
}

/// Active, expired or used up — what a person sees on the code book row.
pub fn coupon_state(c: &CouponRow) -> &'static str {
    if !c.is_active {
        return "inactive";
    }
    if c.expires_at.map(|e| e <= Utc::now()).unwrap_or(false) {
        return "expired";
    }
    if c.max_uses.map(|m| c.used_count >= m).unwrap_or(false) {
        return "used_up";
    }
    "active"
}

pub fn coupon_json(c: &CouponRow, product_name: Option<&str>) -> Value {
    json!({
        "id": c.id,
        "code": c.code,
        "description": c.description,
        "kind": c.kind,
        "percent": c.percent_bp.map(|bp| bp as f64 / 100.0),
        "percent_bp": c.percent_bp,
        "amount_cents": c.amount_cents,
        "label": coupon_label(c),
        "product_id": c.product_id,
        "product_name": product_name,
        "currency": c.currency,
        "max_uses": c.max_uses,
        "max_uses_per_buyer": c.max_uses_per_buyer,
        "used_count": c.used_count,
        "remaining_uses": c.max_uses.map(|m| (m - c.used_count).max(0)),
        "expires_at": c.expires_at,
        "expires_on": c.expires_at.map(|e| e.format("%Y-%m-%d").to_string()),
        "is_active": c.is_active,
        "state": coupon_state(c),
        "created_at": c.created_at,
        "updated_at": c.updated_at,
    })
}

// ── the money rule ──────────────────────────────────────────────────────────────────────────────

/// The ONE discount calculation. Percent rounds half-up on the eligible cents; a fixed amount is
/// capped at the eligible cents so a discount can never exceed what is being bought.
pub fn compute_discount(c: &CouponRow, eligible_cents: i64) -> i64 {
    let e = eligible_cents.max(0);
    if e == 0 {
        return 0;
    }
    match c.kind.as_str() {
        "percent" => {
            let bp = c.percent_bp.unwrap_or(0).max(0) as i128;
            let raw = (e as i128) * bp + 5000;
            ((raw / 10000) as i64).clamp(0, e)
        }
        _ => c.amount_cents.unwrap_or(0).clamp(0, e),
    }
}

/// The list value a code applies to: the whole invoice, or only the lines of the product the code
/// is restricted to. `None` = the restricted product is not on this invoice at all.
pub fn eligible_for_items(c: &CouponRow, items: &[ResolvedItem]) -> Option<i64> {
    match c.product_id {
        None => Some(items.iter().map(|i| i.line_total_cents.max(0)).sum()),
        Some(pid) => {
            let mut any = false;
            let mut sum = 0i64;
            for it in items {
                if it.product_id == Some(pid) {
                    any = true;
                    sum += it.line_total_cents.max(0);
                }
            }
            if any {
                Some(sum)
            } else {
                None
            }
        }
    }
}

fn product_sentence(c: &CouponRow, product_name: Option<&str>) -> String {
    match product_name {
        Some(n) if !n.trim().is_empty() => {
            format!("The code {} works only on {}.", c.code, n.trim())
        }
        _ => format!(
            "The code {} works only on one product, which is not in this purchase.",
            c.code
        ),
    }
}

/// Is the code usable at all right now (before anything about the basket is looked at)? One plain
/// sentence when it is not.
pub fn state_refusal(c: &CouponRow) -> Option<String> {
    if !c.is_active {
        return Some(format!(
            "The code {} is switched off, so it cannot be used.",
            c.code
        ));
    }
    if let Some(exp) = c.expires_at {
        if exp <= Utc::now() {
            return Some(format!(
                "The code {} expired on {}.",
                c.code,
                exp.format("%b %-d, %Y")
            ));
        }
    }
    if let Some(max) = c.max_uses {
        if c.used_count >= max {
            return Some(format!(
                "The code {} has reached its limit of {} uses.",
                c.code, max
            ));
        }
    }
    None
}

/// Every rule except the per-buyer count (that one needs a query), and the discount. Returns the
/// discount in cents.
fn evaluate(
    c: &CouponRow,
    scope: &PriceScope,
    product_name: Option<&str>,
    per_buyer_hits: Option<i64>,
) -> Result<(i64, i64), AppError> {
    if let Some(msg) = state_refusal(c) {
        return Err(AppError::Validation(msg));
    }
    let (eligible, currency) = match scope {
        PriceScope::Link {
            amount_cents,
            currency,
            product_id,
        } => {
            let allowed = match c.product_id {
                None => true,
                Some(pid) => *product_id == Some(pid),
            };
            if !allowed {
                return Err(AppError::Validation(product_sentence(c, product_name)));
            }
            ((*amount_cents).max(0), *currency)
        }
        PriceScope::Items { items, currency } => match eligible_for_items(c, items) {
            Some(e) => (e, *currency),
            None => return Err(AppError::Validation(product_sentence(c, product_name))),
        },
    };
    if c.kind == "amount" && !c.currency.eq_ignore_ascii_case(currency) {
        return Err(AppError::Validation(format!(
            "The code {} is in {}, so it cannot be used on a {} payment.",
            c.code, c.currency, currency
        )));
    }
    if eligible <= 0 {
        return Err(AppError::Validation(format!(
            "There is nothing for the code {} to discount.",
            c.code
        )));
    }
    let discount = compute_discount(c, eligible);
    if discount <= 0 {
        return Err(AppError::Validation(format!(
            "The code {} gives nothing off this amount.",
            c.code
        )));
    }
    // A code never takes the whole price: there must be something left to charge, or the
    // checkout could not take a payment at all.
    if discount >= eligible {
        return Err(AppError::Validation(format!(
            "The code {} covers the whole amount, so there is nothing to pay. Use a smaller \
             discount, or remove the code.",
            c.code
        )));
    }
    if let Some(limit) = c.max_uses_per_buyer {
        let hits = per_buyer_hits.unwrap_or(0);
        if hits >= limit as i64 {
            return Err(AppError::Conflict(format!(
                "This buyer has already used the code {} as many times as allowed.",
                c.code
            )));
        }
    }
    Ok((discount, eligible))
}

async fn product_name_on(db: &PgPool, tenant: Uuid, pid: Uuid) -> Option<String> {
    sqlx::query_scalar::<_, String>("SELECT name FROM products WHERE id = $1 AND tenant_id = $2")
        .bind(pid)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
}

async fn per_buyer_hits_on(
    db: &PgPool,
    tenant: Uuid,
    coupon_id: Uuid,
    buyer_email: &str,
    exclude_invoice: Option<Uuid>,
) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM coupon_redemptions
          WHERE tenant_id = $1 AND coupon_id = $2 AND buyer_email = $3
            AND status IN ('reserved', 'redeemed')
            AND ($4::uuid IS NULL OR invoice_id <> $4)",
    )
    .bind(tenant)
    .bind(coupon_id)
    .bind(buyer_email)
    .bind(exclude_invoice)
    .fetch_one(db)
    .await
    .unwrap_or(0)
}

/// The sentence a buyer gets when a code cannot be used. A code that does not exist in THIS
/// workspace is simply "not valid" — it never reveals a code another account owns.
async fn find_for(db: &PgPool, tenant: Uuid, code: &str) -> Result<CouponRow, AppError> {
    let row: Option<CouponRow> =
        sqlx::query_as("SELECT * FROM coupons WHERE tenant_id = $1 AND code = $2")
            .bind(tenant)
            .bind(code)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
    row.ok_or_else(|| {
        AppError::Validation("That code is not valid. Check the spelling and try again.".into())
    })
}

/// Price a code for a payment link WITHOUT spending anything (the price the buyer sees before
/// paying). The same checks the checkout runs.
pub async fn preview_for_link(
    db: &PgPool,
    link: &LinkRow,
    raw_code: &str,
    buyer_email: Option<&str>,
) -> Result<Quote, AppError> {
    let code = normalize_code(raw_code)?;
    let c = find_for(db, link.tenant_id, &code).await?;
    let pname = match c.product_id {
        Some(pid) => product_name_on(db, link.tenant_id, pid).await,
        None => None,
    };
    let email = buyer_email
        .map(|e| e.trim().to_lowercase())
        .unwrap_or_default();
    let hits = if c.max_uses_per_buyer.is_some() {
        if email.is_empty() {
            return Err(AppError::Validation(format!(
                "The code {} is limited to a number of uses per buyer — enter your email address first.",
                c.code
            )));
        }
        Some(per_buyer_hits_on(db, link.tenant_id, c.id, &email, None).await)
    } else {
        None
    };
    let scope = PriceScope::Link {
        amount_cents: link.amount_cents,
        currency: &link.currency,
        product_id: link.product_id,
    };
    let (discount, eligible) = evaluate(&c, &scope, pname.as_deref(), hits)?;
    Ok(Quote {
        coupon: c,
        discount_cents: discount,
        eligible_cents: eligible,
    })
}

/// Price a code for an invoice's lines without writing anything.
pub async fn preview_for_invoice(
    db: &PgPool,
    tenant: Uuid,
    raw_code: &str,
    items: &[ResolvedItem],
    currency: &str,
    buyer_email: Option<&str>,
    exclude_invoice: Option<Uuid>,
) -> Result<Quote, AppError> {
    let code = normalize_code(raw_code)?;
    let c = find_for(db, tenant, &code).await?;
    let pname = match c.product_id {
        Some(pid) => product_name_on(db, tenant, pid).await,
        None => None,
    };
    let email = buyer_email
        .map(|e| e.trim().to_lowercase())
        .unwrap_or_default();
    let hits = if c.max_uses_per_buyer.is_some() {
        if email.is_empty() {
            return Err(AppError::Validation(format!(
                "The code {} is limited to a number of uses per buyer — add an email address to the customer first.",
                c.code
            )));
        }
        Some(per_buyer_hits_on(db, tenant, c.id, &email, exclude_invoice).await)
    } else {
        None
    };
    let scope = PriceScope::Items { items, currency };
    let (discount, eligible) = evaluate(&c, &scope, pname.as_deref(), hits)?;
    Ok(Quote {
        coupon: c,
        discount_cents: discount,
        eligible_cents: eligible,
    })
}

/// Re-price the code an invoice ALREADY carries (a draft whose lines changed): the rules about
/// the buyer and the use limit were settled when the code was applied, only the amount moved.
pub async fn reprice_invoice(
    db: &PgPool,
    tenant: Uuid,
    coupon_id: Uuid,
    items: &[ResolvedItem],
    currency: &str,
) -> Result<Option<(i64, i64)>, AppError> {
    let row: Option<CouponRow> =
        sqlx::query_as("SELECT * FROM coupons WHERE id = $1 AND tenant_id = $2")
            .bind(coupon_id)
            .bind(tenant)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
    let Some(c) = row else { return Ok(None) };
    if c.kind == "amount" && !c.currency.eq_ignore_ascii_case(currency) {
        return Ok(Some((0, 0)));
    }
    let eligible = eligible_for_items(&c, items).unwrap_or(0);
    // eligible == 0 (no line of the restricted product, or an empty invoice) means the code no
    // longer applies to these lines at all — the caller says so in a sentence.
    Ok(Some((compute_discount(&c, eligible), eligible)))
}

// ── the atomic use counter ──────────────────────────────────────────────────────────────────────

/// Lock the code row inside the caller's transaction, check every rule against the LOCKED state
/// and price the discount. The row lock is what makes a usage limit atomic: a second buyer waits
/// here until the first commits and then reads the new `used_count`.
pub async fn lock_and_price(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    raw_code: &str,
    scope: PriceScope<'_>,
    buyer_email: Option<&str>,
    exclude_invoice: Option<Uuid>,
) -> Result<LockedCoupon, AppError> {
    let code = normalize_code(raw_code)?;
    let row: Option<CouponRow> =
        sqlx::query_as("SELECT * FROM coupons WHERE tenant_id = $1 AND code = $2 FOR UPDATE")
            .bind(tenant)
            .bind(&code)
            .fetch_optional(&mut **tx)
            .await
            .map_err(AppError::Database)?;
    let c = row.ok_or_else(|| {
        AppError::Validation("That code is not valid. Check the spelling and try again.".into())
    })?;
    let pname = match c.product_id {
        Some(pid) => sqlx::query_scalar::<_, String>(
            "SELECT name FROM products WHERE id = $1 AND tenant_id = $2",
        )
        .bind(pid)
        .bind(tenant)
        .fetch_optional(&mut **tx)
        .await
        .ok()
        .flatten(),
        None => None,
    };
    let email = buyer_email
        .map(|e| e.trim().to_lowercase())
        .unwrap_or_default();
    let hits = if c.max_uses_per_buyer.is_some() {
        if email.is_empty() {
            return Err(AppError::Validation(format!(
                "The code {} is limited to a number of uses per buyer — an email address is needed before it can be used.",
                c.code
            )));
        }
        Some(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM coupon_redemptions
                  WHERE tenant_id = $1 AND coupon_id = $2 AND buyer_email = $3
                    AND status IN ('reserved', 'redeemed')
                    AND ($4::uuid IS NULL OR invoice_id <> $4)",
            )
            .bind(tenant)
            .bind(c.id)
            .bind(&email)
            .bind(exclude_invoice)
            .fetch_one(&mut **tx)
            .await
            .map_err(AppError::Database)?,
        )
    } else {
        None
    };
    let (discount, eligible) = evaluate(&c, &scope, pname.as_deref(), hits)?;
    Ok(LockedCoupon {
        coupon: c,
        discount_cents: discount,
        eligible_cents: eligible,
    })
}

/// Inside the same transaction as [`lock_and_price`]: spend one use and write the redemption row
/// (`reserved`). Calling it for an invoice that already holds this same code is a no-op, so
/// re-saving a draft never spends a second use.
#[allow(clippy::too_many_arguments)]
pub async fn spend(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    locked: &LockedCoupon,
    invoice_id: Uuid,
    contact_id: Option<Uuid>,
    buyer_email: &str,
    total_cents: i64,
) -> Result<(), AppError> {
    let existing: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT coupon_id, status FROM coupon_redemptions WHERE tenant_id = $1 AND invoice_id = $2",
    )
    .bind(tenant)
    .bind(invoice_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(AppError::Database)?;
    let mut revive = false;
    if let Some((cid, status)) = &existing {
        if *cid != locked.coupon.id {
            return Err(AppError::Conflict(
                "This invoice already carries a different discount code. Nothing was changed."
                    .into(),
            ));
        }
        if status == "reserved" || status == "redeemed" {
            // This invoice already holds one of the code's uses — never spend a second one.
            return Ok(());
        }
        // The row was 'released' (the draft was edited or voided and the use given back): the
        // use is spent again below and the same row is revived.
        revive = true;
    }
    let spent: Option<i32> = sqlx::query_scalar(
        "UPDATE coupons SET used_count = used_count + 1, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 AND is_active IS NOT FALSE
            AND (max_uses IS NULL OR used_count < max_uses)
            AND (expires_at IS NULL OR expires_at > NOW())
          RETURNING used_count",
    )
    .bind(locked.coupon.id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(AppError::Database)?;
    if spent.is_none() {
        return Err(AppError::Conflict(format!(
            "The code {} is no longer usable. Nothing was charged.",
            locked.coupon.code
        )));
    }
    let email = buyer_email.trim().to_lowercase();
    if revive {
        sqlx::query(
            "UPDATE coupon_redemptions
                SET status = 'reserved', contact_id = $3, buyer_email = $4, code = $5,
                    discount_cents = $6, pre_discount_cents = $7, total_cents = $8,
                    reserved_at = NOW(), redeemed_at = NULL, refunded_at = NULL,
                    released_at = NULL, updated_at = NOW()
              WHERE tenant_id = $1 AND invoice_id = $2",
        )
        .bind(tenant)
        .bind(invoice_id)
        .bind(contact_id)
        .bind(&email)
        .bind(&locked.coupon.code)
        .bind(locked.discount_cents)
        .bind(locked.eligible_cents)
        .bind(total_cents)
        .execute(&mut **tx)
        .await
        .map_err(AppError::Database)?;
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO coupon_redemptions
            (tenant_id, coupon_id, invoice_id, contact_id, buyer_email, code, status,
             discount_cents, pre_discount_cents, total_cents)
         VALUES ($1,$2,$3,$4,$5,$6,'reserved',$7,$8,$9)",
    )
    .bind(tenant)
    .bind(locked.coupon.id)
    .bind(invoice_id)
    .bind(contact_id)
    .bind(&email)
    .bind(&locked.coupon.code)
    .bind(locked.discount_cents)
    .bind(locked.eligible_cents)
    .bind(total_cents)
    .execute(&mut **tx)
    .await
    .map_err(AppError::Database)?;
    Ok(())
}

/// A draft's lines changed while it holds a code: keep the reservation, move the numbers.
pub async fn amend_redemption(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    invoice_id: Uuid,
    discount_cents: i64,
    pre_discount_cents: i64,
    total_cents: i64,
) {
    let _ = sqlx::query(
        "UPDATE coupon_redemptions
            SET discount_cents = $3, pre_discount_cents = $4, total_cents = $5, updated_at = NOW()
          WHERE tenant_id = $1 AND invoice_id = $2 AND status = 'reserved'",
    )
    .bind(tenant)
    .bind(invoice_id)
    .bind(discount_cents)
    .bind(pre_discount_cents)
    .bind(total_cents)
    .execute(&mut **tx)
    .await;
}

async fn give_back(tx: &mut Transaction<'_, Postgres>, tenant: Uuid, coupon_id: Uuid) -> bool {
    sqlx::query(
        "UPDATE coupons SET used_count = GREATEST(used_count - 1, 0), updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(coupon_id)
    .bind(tenant)
    .execute(&mut **tx)
    .await
    .is_ok()
}

/// A reservation that never became a purchase (draft deleted, invoice voided): give the use back.
pub async fn release_for_invoice(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    invoice_id: Uuid,
) -> bool {
    let cid: Option<Uuid> = sqlx::query_scalar(
        "UPDATE coupon_redemptions
            SET status = 'released', released_at = NOW(), updated_at = NOW()
          WHERE tenant_id = $1 AND invoice_id = $2 AND status = 'reserved'
          RETURNING coupon_id",
    )
    .bind(tenant)
    .bind(invoice_id)
    .fetch_optional(&mut **tx)
    .await
    .ok()
    .flatten();
    match cid {
        Some(cid) => give_back(tx, tenant, cid).await,
        None => false,
    }
}

/// The invoice was paid in full: the reserved use becomes a redemption. Returns the coupon id and
/// code when this call flipped it (the caller fires the CouponRedeemed trigger on that).
pub async fn mark_redeemed(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    invoice_id: Uuid,
) -> Option<(Uuid, String)> {
    sqlx::query_as(
        "UPDATE coupon_redemptions
            SET status = 'redeemed', redeemed_at = COALESCE(redeemed_at, NOW()), updated_at = NOW()
          WHERE tenant_id = $1 AND invoice_id = $2 AND status = 'reserved'
          RETURNING coupon_id, code",
    )
    .bind(tenant)
    .bind(invoice_id)
    .fetch_optional(&mut **tx)
    .await
    .ok()
    .flatten()
}

/// The purchase was FULLY refunded: the redemption is undone and the use goes back to the code.
/// A partial refund changes nothing.
pub async fn restore_on_full_refund(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    invoice_id: Uuid,
) -> bool {
    let cid: Option<Uuid> = sqlx::query_scalar(
        "UPDATE coupon_redemptions
            SET status = 'refunded', refunded_at = NOW(), updated_at = NOW()
          WHERE tenant_id = $1 AND invoice_id = $2 AND status = 'redeemed'
          RETURNING coupon_id",
    )
    .bind(tenant)
    .bind(invoice_id)
    .fetch_optional(&mut **tx)
    .await
    .ok()
    .flatten();
    match cid {
        Some(cid) => give_back(tx, tenant, cid).await,
        None => false,
    }
}

// ── the code book (console / API / MCP) ─────────────────────────────────────────────────────────

fn clean_text(s: &str) -> String {
    crate::security::free_text::strip_nul(s)
}

/// `GET /api/invoices/coupons` — newest first, with the product name each code is restricted to.
pub async fn list_coupons(db: &PgPool, tenant: Uuid) -> Result<Vec<Value>, AppError> {
    let rows: Vec<CouponRow> =
        sqlx::query_as("SELECT * FROM coupons WHERE tenant_id = $1 ORDER BY created_at DESC")
            .bind(tenant)
            .fetch_all(db)
            .await
            .map_err(AppError::Database)?;
    let pids: Vec<Uuid> = rows.iter().filter_map(|r| r.product_id).collect();
    let mut names: std::collections::HashMap<Uuid, String> = std::collections::HashMap::new();
    if !pids.is_empty() {
        let got: Vec<(Uuid, String)> =
            sqlx::query_as("SELECT id, name FROM products WHERE tenant_id = $1 AND id = ANY($2)")
                .bind(tenant)
                .bind(&pids)
                .fetch_all(db)
                .await
                .map_err(AppError::Database)?;
        for (id, name) in got {
            names.insert(id, name);
        }
    }
    Ok(rows
        .iter()
        .map(|c| {
            coupon_json(
                c,
                c.product_id.and_then(|p| names.get(&p)).map(|s| s.as_str()),
            )
        })
        .collect())
}

pub async fn get_coupon(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<CouponRow, AppError> {
    let row: Option<CouponRow> =
        sqlx::query_as("SELECT * FROM coupons WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
    row.ok_or_else(|| AppError::NotFound("That discount code was not found.".into()))
}

pub async fn create_coupon(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    input: CouponInput,
) -> Result<CouponRow, AppError> {
    let code = normalize_code(input.code.as_deref().unwrap_or(""))?;
    let kind = input
        .kind
        .as_deref()
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| "percent".to_string());
    let (percent_bp, amount_cents) = match kind.as_str() {
        "percent" => {
            let v = input.percent.as_ref().unwrap_or(&Value::Null);
            (Some(parse_percent_bp(v)?), None)
        }
        "amount" => {
            let cents = input.amount_cents.unwrap_or(0);
            if cents <= 0 {
                return Err(AppError::Validation(
                    "Enter the amount off in cents (for example 2500 for $25.00 off).".into(),
                ));
            }
            (None, Some(cents))
        }
        _ => {
            return Err(AppError::Validation(
                "Choose percent off or a fixed amount off.".into(),
            ));
        }
    };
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
    let product_id = input.product_id.clone().unwrap_or(None);
    if let Some(pid) = product_id {
        if product_name_on(db, tenant, pid).await.is_none() {
            return Err(AppError::Validation(
                "That product was not found in this account.".into(),
            ));
        }
    }
    let max_uses = match input.max_uses.clone().unwrap_or(None) {
        Some(n) if n <= 0 => {
            return Err(AppError::Validation(
                "The total use limit must be 1 or more, or left empty for no limit.".into(),
            ))
        }
        Some(n) if n > 1_000_000 => {
            return Err(AppError::Validation(
                "The total use limit cannot be more than a million.".into(),
            ))
        }
        Some(n) => Some(n as i32),
        None => None,
    };
    let per_buyer = match input.max_uses_per_buyer.clone().unwrap_or(None) {
        Some(n) if n <= 0 => {
            return Err(AppError::Validation(
                "The per-buyer limit must be 1 or more, or left empty for no limit.".into(),
            ))
        }
        Some(n) if n > 1000 => {
            return Err(AppError::Validation(
                "The per-buyer limit cannot be more than 1000.".into(),
            ))
        }
        Some(n) => Some(n as i32),
        None => None,
    };
    let expires_at = match (input.expires_at.as_ref(), input.expires_in_days) {
        (Some(v), _) => parse_expiry(v)?,
        (None, Some(d)) => {
            if d < 1 {
                return Err(AppError::Validation(
                    "Expire in at least 1 day, or leave the expiry empty.".into(),
                ));
            }
            Some(Utc::now() + chrono::Duration::days(d))
        }
        (None, None) => None,
    };
    if let Some(e) = expires_at {
        if e <= Utc::now() {
            return Err(AppError::Validation(
                "That expiry date has already passed — pick a future date, or leave it empty."
                    .into(),
            ));
        }
    }
    let description = input
        .description
        .as_deref()
        .map(clean_text)
        .filter(|s| !s.trim().is_empty());
    let is_active = input.is_active.unwrap_or(true);
    let row: Option<CouponRow> = sqlx::query_as(
        "INSERT INTO coupons
            (id, tenant_id, code, description, kind, percent_bp, amount_cents, product_id,
             currency, max_uses, max_uses_per_buyer, expires_at, is_active, created_by)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
         ON CONFLICT (tenant_id, code) DO NOTHING
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(&code)
    .bind(&description)
    .bind(&kind)
    .bind(percent_bp)
    .bind(amount_cents)
    .bind(product_id)
    .bind(&currency)
    .bind(max_uses)
    .bind(per_buyer)
    .bind(expires_at)
    .bind(is_active)
    .bind(actor)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    row.ok_or_else(|| {
        AppError::Conflict(format!(
            "A discount code called {code} already exists in this account."
        ))
    })
}

pub async fn update_coupon(
    db: &PgPool,
    tenant: Uuid,
    id: Uuid,
    input: CouponInput,
) -> Result<CouponRow, AppError> {
    let existing = get_coupon(db, tenant, id).await?;
    let code = match input.code.as_deref() {
        Some(raw) if !raw.trim().is_empty() => normalize_code(raw)?,
        _ => existing.code.clone(),
    };
    if code != existing.code {
        let taken: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM coupons WHERE tenant_id = $1 AND code = $2 AND id <> $3",
        )
        .bind(tenant)
        .bind(&code)
        .bind(id)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?;
        if taken.is_some() {
            return Err(AppError::Conflict(format!(
                "A discount code called {code} already exists in this account."
            )));
        }
    }
    let kind = input
        .kind
        .as_deref()
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| existing.kind.clone());
    if kind != "percent" && kind != "amount" {
        return Err(AppError::Validation(
            "Choose percent off or a fixed amount off.".into(),
        ));
    }
    let percent_bp: Option<i32> = if kind == "percent" {
        match input.percent.as_ref() {
            Some(v) if !v.is_null() => Some(parse_percent_bp(v)?),
            _ => {
                if existing.kind == "percent" {
                    existing.percent_bp
                } else {
                    return Err(AppError::Validation("Enter the percent off.".into()));
                }
            }
        }
    } else {
        None
    };
    let amount_cents: Option<i64> = if kind == "amount" {
        match input.amount_cents {
            Some(c) if c > 0 => Some(c),
            Some(_) => {
                return Err(AppError::Validation(
                    "The amount off must be more than 0.".into(),
                ))
            }
            None => {
                if existing.kind == "amount" && existing.amount_cents.is_some() {
                    existing.amount_cents
                } else {
                    return Err(AppError::Validation(
                        "Enter the amount off in cents (for example 2500 for $25.00 off).".into(),
                    ));
                }
            }
        }
    } else {
        None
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
    let product_id = match input.product_id.clone() {
        Some(v) => v,
        None => existing.product_id,
    };
    if let Some(pid) = product_id {
        if product_name_on(db, tenant, pid).await.is_none() {
            return Err(AppError::Validation(
                "That product was not found in this account.".into(),
            ));
        }
    }
    let max_uses: Option<i32> = match input.max_uses.clone() {
        Some(v) => match v {
            Some(n) if n <= 0 => {
                return Err(AppError::Validation(
                    "The total use limit must be 1 or more, or left empty for no limit.".into(),
                ))
            }
            Some(n) if n > 1_000_000 => {
                return Err(AppError::Validation(
                    "The total use limit cannot be more than a million.".into(),
                ))
            }
            Some(n) => Some(n as i32),
            None => None,
        },
        None => existing.max_uses,
    };
    if let Some(m) = max_uses {
        if existing.used_count > m {
            return Err(AppError::Validation(format!(
                "The code {} has already been used {} times, so its limit cannot be lowered below that.",
                existing.code, existing.used_count
            )));
        }
    }
    let per_buyer: Option<i32> = match input.max_uses_per_buyer.clone() {
        Some(v) => match v {
            Some(n) if n <= 0 => {
                return Err(AppError::Validation(
                    "The per-buyer limit must be 1 or more, or left empty for no limit.".into(),
                ))
            }
            Some(n) if n > 1000 => {
                return Err(AppError::Validation(
                    "The per-buyer limit cannot be more than 1000.".into(),
                ))
            }
            Some(n) => Some(n as i32),
            None => None,
        },
        None => existing.max_uses_per_buyer,
    };
    let expires_at: Option<DateTime<Utc>> = match (input.expires_at.as_ref(), input.expires_in_days)
    {
        (Some(v), _) => parse_expiry(v)?,
        (None, Some(d)) => {
            if d < 1 {
                return Err(AppError::Validation(
                    "Expire in at least 1 day, or leave the expiry empty.".into(),
                ));
            }
            Some(Utc::now() + chrono::Duration::days(d))
        }
        (None, None) => existing.expires_at,
    };
    let description = match input.description.as_deref() {
        Some(s) => {
            let c = clean_text(s);
            if c.trim().is_empty() {
                None
            } else {
                Some(c)
            }
        }
        None => existing.description.clone(),
    };
    let is_active = input.is_active.unwrap_or(existing.is_active);
    let row: CouponRow = sqlx::query_as(
        "UPDATE coupons
            SET code = $3, description = $4, kind = $5, percent_bp = $6, amount_cents = $7,
                product_id = $8, currency = $9, max_uses = $10, max_uses_per_buyer = $11,
                expires_at = $12, is_active = $13, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2
          RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(&code)
    .bind(&description)
    .bind(&kind)
    .bind(percent_bp)
    .bind(amount_cents)
    .bind(product_id)
    .bind(&currency)
    .bind(max_uses)
    .bind(per_buyer)
    .bind(expires_at)
    .bind(is_active)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    Ok(row)
}

/// A code that has been used is never deleted — it is switched off. An unused code is deleted.
pub async fn delete_coupon(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<(), AppError> {
    let existing = get_coupon(db, tenant, id).await?;
    let used: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM coupon_redemptions WHERE tenant_id = $1 AND coupon_id = $2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    if used > 0 || existing.used_count > 0 {
        return Err(AppError::Conflict(format!(
            "The code {} has already been used — switch it off instead of deleting it.",
            existing.code
        )));
    }
    sqlx::query("DELETE FROM coupons WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
    Ok(())
}

// ── triggers: CouponApplied and CouponRedeemed ──────────────────────────────────────────────────

/// Fire a workspace's coupon automations for one contact. A rule may name the code it watches
/// (`trigger_config.code`, or `coupon_id`); an empty, `*` or missing value watches every code.
/// The entry ledger makes each rule fire ONCE per contact per code — the sentence "a follow-up
/// fires on the first redemption of a code".
pub async fn fire_coupon_trigger(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    named: &str,
    dotted: &str,
    c: &CouponRow,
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
            tracing::warn!(tenant = %tenant_id, error = %e, "coupon trigger: could not load rules");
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
        let want_code = cfg
            .get("code")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_uppercase())
            .filter(|s| !s.is_empty() && s != "*");
        if let Some(want) = want_code {
            if want != c.code.to_uppercase() {
                continue;
            }
        }
        if let Some(want) = cfg.get("coupon_id").and_then(|v| v.as_str()) {
            if !want.trim().is_empty()
                && want != "*"
                && want.parse::<Uuid>().map(|id| id != c.id).unwrap_or(false)
            {
                continue;
            }
        }
        let entered = if crate::automation::engine::allows_reentry(&rule) {
            true
        } else {
            match crate::automation::engine::enter_once(
                db, tenant_id, rule.id, contact_id, "coupon", None,
            )
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(rule = %rule.id, error = %e, "coupon trigger: entry ledger write failed");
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
                "coupon automation action failed");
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

pub async fn fire_coupon_applied(db: &PgPool, tenant: Uuid, contact_id: Uuid, c: &CouponRow) {
    fire_coupon_trigger(db, tenant, contact_id, "CouponApplied", "coupon.applied", c).await;
}

pub async fn fire_coupon_redeemed(db: &PgPool, tenant: Uuid, contact_id: Uuid, c: &CouponRow) {
    fire_coupon_trigger(
        db,
        tenant,
        contact_id,
        "CouponRedeemed",
        "coupon.redeemed",
        c,
    )
    .await;
}

/// Load a coupon by id for the trigger after a transaction committed (None when it was deleted).
pub async fn find_by_id(db: &PgPool, tenant: Uuid, id: Uuid) -> Option<CouponRow> {
    sqlx::query_as::<_, CouponRow>("SELECT * FROM coupons WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
}

// ── the public preview ──────────────────────────────────────────────────────────────────────────

/// The JSON the payment page paints before the buyer pays: the server's own numbers, labelled.
pub fn quote_json(q: &Quote, base_cents: i64, currency: &str) -> Value {
    let total = (base_cents - q.discount_cents).max(0);
    json!({
        "code": q.coupon.code,
        "kind": q.coupon.kind,
        "label": coupon_label(&q.coupon),
        "discount_cents": q.discount_cents,
        "list_cents": base_cents,
        "total_cents": total,
        "currency": currency,
        "discount_label": format!("-{}", service::money(q.discount_cents, currency)),
        "list_label": service::money(base_cents, currency),
        "total_label": service::money(total, currency),
    })
}
