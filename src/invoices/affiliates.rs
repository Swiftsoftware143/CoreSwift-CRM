//! The affiliate program of one workspace (kanban t_7ed58583, Card 6E).
//!
//! WHAT THIS MODULE OWNS
//!   * **Affiliates** — one partner of ONE workspace: a short public code (`/a/<CODE>`), a name,
//!     the email/phone the self-purchase rule compares against, and the rate: a PERCENT of the
//!     money actually collected, or a FIXED amount per credited sale.
//!   * **The tracked link** — `/a/<CODE>` records a touch in `affiliate_clicks` and sends the
//!     visitor on to the affiliate's target page (or the link's own `?to=`). It also sets a
//!     first-party cookie `sw_aff` for the workspace's attribution window (default 90 days), so
//!     the checkout page carries the code. **Rule for a later touch:** the last affiliate whose
//!     code the buyer carried before paying is the one credited (a later click replaces the
//!     earlier one); once a sale is paid and credited the ledger row is keyed by the invoice, so
//!     no later touch can rewrite it.
//!   * **The commission ledger** — ONE row per invoice (`uq_affiliate_commissions_invoice`), so a
//!     repeated webhook credits a sale once. The earning is computed on money ACTUALLY COLLECTED
//!     (paid − refunded, after coupons) — never on the list price. Status: pending -> approved ->
//!     paid; a refund claws the earning back (reversed_cents) and a fully refunded sale reads
//!     `reversed`. A self-purchase (buyer email/phone matches the affiliate's) is refused: one
//!     `void` row with a plain reason and nothing earned.
//!   * **The payout view** — what is owed per affiliate (the sum of APPROVED commissions net of
//!     reversals), the workspace's minimum payout threshold, mark-paid with a reference, and
//!     every payout's history. CoreSwift records the payout; it does not move the money.
//!   * **The affiliate's own statement** — a public page at `/affiliate/<portal token>` (the
//!     token is unguessable and is never the code): clicks, each credited sale and its status,
//!     and each payout paid to them.
//!   * **Triggers** — `AffiliateCommissionEarned` (a sale just earned a commission) and
//!     `AffiliatePayoutPaid` (a payout was marked paid).

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::invoices::service::{self, InvoiceRow};
use crate::AppState;
use axum::extract::{Extension, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::HashMap;
use uuid::Uuid;

pub const DEFAULT_WINDOW_DAYS: i32 = 90;
pub const DEFAULT_MIN_PAYOUT_CENTS: i64 = 5000;
pub const WINDOW_MIN_DAYS: i32 = 1;
pub const WINDOW_MAX_DAYS: i32 = 365;
/// The cookie that carries the affiliate code from `/a/<code>` to the checkout page.
pub const AFF_COOKIE: &str = "sw_aff";
/// The most a percent affiliate may be given (90%): a workspace never pays out more than it kept.
pub const MAX_BP: i32 = 9000;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AffiliateRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub code: String,
    pub name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub commission_kind: String,
    pub commission_bp: Option<i32>,
    pub commission_amount_cents: Option<i64>,
    pub currency: String,
    pub target_url: Option<String>,
    pub portal_code: String,
    pub is_active: bool,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CommissionRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub affiliate_id: Uuid,
    pub invoice_id: Uuid,
    pub contact_id: Option<Uuid>,
    pub currency: String,
    pub sale_cents: i64,
    pub commission_kind: String,
    pub commission_bp: Option<i32>,
    pub commission_amount_cents: Option<i64>,
    pub commission_cents: i64,
    pub reversed_cents: i64,
    pub paid_cents: i64,
    pub status: String,
    pub reason: Option<String>,
    pub payout_id: Option<Uuid>,
    pub approved_at: Option<DateTime<Utc>>,
    pub paid_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PayoutRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub affiliate_id: Uuid,
    pub amount_cents: i64,
    pub currency: String,
    pub commission_count: i32,
    pub reference: String,
    pub note: Option<String>,
    pub paid_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AffiliateInput {
    pub name: Option<String>,
    pub code: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub commission_kind: Option<String>,
    pub commission_bp: Option<i32>,
    pub commission_amount_cents: Option<i64>,
    pub currency: Option<String>,
    pub target_url: Option<String>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SettingsInput {
    pub attribution_window_days: Option<i32>,
    pub min_payout_cents: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PayoutInput {
    pub affiliate_id: Option<Uuid>,
    pub reference: Option<String>,
    pub note: Option<String>,
}

fn clean(s: &str) -> String {
    crate::security::free_text::strip_nul(s.trim())
}

fn opt_text(v: &Option<String>) -> Option<String> {
    v.as_deref().map(clean).filter(|s| !s.trim().is_empty())
}

fn digits(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_digit()).collect()
}

/// (digits equal when both carry a full number — the last 10 digits).
pub fn same_phone(a: &str, b: &str) -> bool {
    let da = digits(a);
    let db = digits(b);
    if da.len() < 10 || db.len() < 10 {
        return false;
    }
    da[da.len() - 10..] == db[db.len() - 10..]
}

pub fn affiliate_link(code: &str) -> String {
    format!("{}/a/{}", service::PUBLIC_BASE_URL, code)
}

pub fn statement_url(token: &str) -> String {
    format!("{}/affiliate/{}", service::PUBLIC_BASE_URL, token)
}

fn rate_label(kind: &str, bp: Option<i32>, amount: Option<i64>, currency: &str) -> String {
    if kind == "percent" {
        let bp = bp.unwrap_or(0);
        if bp % 100 == 0 {
            format!("{}% of each sale", bp / 100)
        } else {
            format!("{:.2}% of each sale", bp as f64 / 100.0)
        }
    } else {
        format!("{} per sale", service::money(amount.unwrap_or(0), currency))
    }
}

/// The commission on money ACTUALLY COLLECTED. Percent floors to the cent; a fixed amount never
/// exceeds the money collected (a $25 commission on a $20 sale is $20, not $25).
pub fn commission_on(kind: &str, bp: Option<i32>, amount: Option<i64>, net_cents: i64) -> i64 {
    if net_cents <= 0 {
        return 0;
    }
    match kind {
        "percent" => ((net_cents as i128) * (bp.unwrap_or(0) as i128) / 10_000) as i64,
        "amount" => amount.unwrap_or(0).min(net_cents).max(0),
        _ => 0,
    }
}

pub fn status_label(s: &str) -> &'static str {
    match s {
        "pending" => "Pending",
        "approved" => "Approved",
        "paid" => "Paid",
        "reversed" => "Reversed",
        "void" => "Void",
        _ => "Pending",
    }
}

pub fn net_of(c: &CommissionRow) -> i64 {
    (c.commission_cents - c.reversed_cents).max(0)
}

// ── settings ────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    pub window_days: i32,
    pub min_payout_cents: i64,
}

pub async fn settings(db: &PgPool, tenant: Uuid) -> Settings {
    let row: Option<(i32, i64)> = sqlx::query_as(
        "SELECT attribution_window_days, min_payout_cents FROM affiliate_program_settings \
          WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    match row {
        Some((w, m)) => Settings {
            window_days: w,
            min_payout_cents: m,
        },
        None => Settings {
            window_days: DEFAULT_WINDOW_DAYS,
            min_payout_cents: DEFAULT_MIN_PAYOUT_CENTS,
        },
    }
}

pub async fn save_settings(
    db: &PgPool,
    tenant: Uuid,
    input: SettingsInput,
) -> Result<Value, AppError> {
    let cur = settings(db, tenant).await;
    let window = input.attribution_window_days.unwrap_or(cur.window_days);
    if !(WINDOW_MIN_DAYS..=WINDOW_MAX_DAYS).contains(&window) {
        return Err(AppError::Validation(format!(
            "The attribution window must be between {WINDOW_MIN_DAYS} and {WINDOW_MAX_DAYS} days."
        )));
    }
    let min_payout = input.min_payout_cents.unwrap_or(cur.min_payout_cents);
    if min_payout < 0 {
        return Err(AppError::Validation(
            "The minimum payout cannot be below zero.".into(),
        ));
    }
    sqlx::query(
        "INSERT INTO affiliate_program_settings
            (tenant_id, attribution_window_days, min_payout_cents, updated_at)
         VALUES ($1, $2, $3, NOW())
         ON CONFLICT (tenant_id) DO UPDATE
            SET attribution_window_days = EXCLUDED.attribution_window_days,
                min_payout_cents = EXCLUDED.min_payout_cents,
                updated_at = NOW()",
    )
    .bind(tenant)
    .bind(window)
    .bind(min_payout)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    Ok(json!({
        "attribution_window_days": window,
        "min_payout_cents": min_payout,
        "min_payout_label": service::money(min_payout, "USD"),
        "window_label": format!("{window} days"),
    }))
}

fn settings_json(s: Settings) -> Value {
    json!({
        "attribution_window_days": s.window_days,
        "min_payout_cents": s.min_payout_cents,
        "min_payout_label": service::money(s.min_payout_cents, "USD"),
        "window_label": format!("{} days", s.window_days),
    })
}

// ── affiliates ──────────────────────────────────────────────────────────────────────────────────

fn gen_code() -> String {
    // 8 characters from an alphabet without look-alikes (0/O, 1/I/L).
    const ALPHA: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut out = String::with_capacity(8);
    let seed = Uuid::new_v4();
    for b in seed.as_bytes().iter().take(8) {
        out.push(ALPHA[(*b as usize) % ALPHA.len()] as char);
    }
    out
}

fn normalize_code(raw: &str) -> String {
    raw.trim().to_uppercase()
}

fn code_ok(code: &str) -> bool {
    let len = code.len();
    (3..=24).contains(&len)
        && code
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

pub async fn get_affiliate(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<AffiliateRow, AppError> {
    sqlx::query_as::<_, AffiliateRow>("SELECT * FROM affiliates WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::NotFound("That affiliate was not found.".into()))
}

pub async fn create_affiliate(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    input: AffiliateInput,
) -> Result<AffiliateRow, AppError> {
    let name = opt_text(&input.name)
        .ok_or_else(|| AppError::Validation("Enter the affiliate's name.".into()))?;
    if name.chars().count() > 120 {
        return Err(AppError::Validation("That name is too long.".into()));
    }
    let email = opt_text(&input.email).map(|e| e.to_lowercase());
    if let Some(e) = &email {
        if !crate::invoices::links::email_ok(e) {
            return Err(AppError::Validation(
                "Enter a valid email address for the affiliate, like name@example.com.".into(),
            ));
        }
    }
    let phone = opt_text(&input.phone);
    if let Some(p) = &phone {
        if !crate::invoices::links::phone_ok(p) {
            return Err(AppError::Validation(
                "Enter a valid phone number for the affiliate (10 digits or more).".into(),
            ));
        }
    }
    let kind = opt_text(&input.commission_kind)
        .map(|k| k.to_lowercase())
        .unwrap_or_else(|| "percent".to_string());
    if kind != "percent" && kind != "amount" {
        return Err(AppError::Validation(
            "The commission is either a percent of each sale or a fixed amount per sale.".into(),
        ));
    }
    let (bp, amount) = if kind == "percent" {
        let bp = input.commission_bp.ok_or_else(|| {
            AppError::Validation("Enter the commission percent (for example 20 for 20%).".into())
        })?;
        if bp < 1 || bp > MAX_BP {
            return Err(AppError::Validation(
                "The commission percent must be between 1% and 90%.".into(),
            ));
        }
        (Some(bp), None)
    } else {
        let amount = input.commission_amount_cents.ok_or_else(|| {
            AppError::Validation("Enter the fixed commission amount, in cents.".into())
        })?;
        if amount <= 0 {
            return Err(AppError::Validation(
                "The fixed commission must be more than zero.".into(),
            ));
        }
        (None, Some(amount))
    };
    let currency = opt_text(&input.currency)
        .map(|c| c.to_uppercase())
        .filter(|c| c.len() == 3)
        .unwrap_or_else(|| "USD".to_string());
    let target_url = opt_text(&input.target_url);
    if let Some(u) = &target_url {
        if !(u.starts_with("http://") || u.starts_with("https://") || u.starts_with('/')) {
            return Err(AppError::Validation(
                "The target address must start with https:// or be a path on this site.".into(),
            ));
        }
    }
    let code = match opt_text(&input.code) {
        Some(c) => {
            let c = normalize_code(&c);
            if !code_ok(&c) {
                return Err(AppError::Validation(
                    "The code must be 3 to 24 letters or digits (no spaces).".into(),
                ));
            }
            c
        }
        None => gen_code(),
    };
    // The public link /a/<code> resolves one affiliate with no workspace in the URL, so a code is
    // unique across the fleet.
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM affiliates WHERE lower(code) = lower($1))",
    )
    .bind(&code)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    if taken {
        return Err(AppError::Conflict(format!(
            "The code {code} is already used by another affiliate — pick another."
        )));
    }
    let row: AffiliateRow = sqlx::query_as(
        "INSERT INTO affiliates
            (tenant_id, code, name, email, phone, commission_kind, commission_bp,
             commission_amount_cents, currency, target_url, is_active, created_by)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
         RETURNING *",
    )
    .bind(tenant)
    .bind(&code)
    .bind(&name)
    .bind(&email)
    .bind(&phone)
    .bind(&kind)
    .bind(bp)
    .bind(amount)
    .bind(&currency)
    .bind(&target_url)
    .bind(input.is_active.unwrap_or(true))
    .bind(actor)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    Ok(row)
}

pub async fn update_affiliate(
    db: &PgPool,
    tenant: Uuid,
    id: Uuid,
    input: AffiliateInput,
) -> Result<AffiliateRow, AppError> {
    let cur = get_affiliate(db, tenant, id).await?;
    let name = match opt_text(&input.name) {
        Some(n) => {
            if n.chars().count() > 120 {
                return Err(AppError::Validation("That name is too long.".into()));
            }
            n
        }
        None => cur.name.clone(),
    };
    let email = match &input.email {
        Some(raw) => match opt_text(&Some(raw.clone())) {
            Some(e) => {
                let e = e.to_lowercase();
                if !crate::invoices::links::email_ok(&e) {
                    return Err(AppError::Validation(
                        "Enter a valid email address for the affiliate, like name@example.com."
                            .into(),
                    ));
                }
                Some(e)
            }
            None => None,
        },
        None => cur.email.clone(),
    };
    let phone = match &input.phone {
        Some(raw) => match opt_text(&Some(raw.clone())) {
            Some(p) => {
                if !crate::invoices::links::phone_ok(&p) {
                    return Err(AppError::Validation(
                        "Enter a valid phone number for the affiliate (10 digits or more).".into(),
                    ));
                }
                Some(p)
            }
            None => None,
        },
        None => cur.phone.clone(),
    };
    let kind = match opt_text(&input.commission_kind) {
        Some(k) => {
            let k = k.to_lowercase();
            if k != "percent" && k != "amount" {
                return Err(AppError::Validation(
                    "The commission is either a percent of each sale or a fixed amount per sale."
                        .into(),
                ));
            }
            k
        }
        None => cur.commission_kind.clone(),
    };
    let (bp, amount) = if kind == "percent" {
        let bp = input.commission_bp.or(cur.commission_bp).ok_or_else(|| {
            AppError::Validation("Enter the commission percent (for example 20 for 20%).".into())
        })?;
        if bp < 1 || bp > MAX_BP {
            return Err(AppError::Validation(
                "The commission percent must be between 1% and 90%.".into(),
            ));
        }
        (Some(bp), None)
    } else {
        let amount = input
            .commission_amount_cents
            .or(cur.commission_amount_cents)
            .ok_or_else(|| {
                AppError::Validation("Enter the fixed commission amount, in cents.".into())
            })?;
        if amount <= 0 {
            return Err(AppError::Validation(
                "The fixed commission must be more than zero.".into(),
            ));
        }
        (None, Some(amount))
    };
    let target_url = match &input.target_url {
        Some(raw) => match opt_text(&Some(raw.clone())) {
            Some(u) => {
                if !(u.starts_with("http://") || u.starts_with("https://") || u.starts_with('/')) {
                    return Err(AppError::Validation(
                        "The target address must start with https:// or be a path on this site."
                            .into(),
                    ));
                }
                Some(u)
            }
            None => None,
        },
        None => cur.target_url.clone(),
    };
    let code = match opt_text(&input.code) {
        Some(c) => {
            let c = normalize_code(&c);
            if !code_ok(&c) {
                return Err(AppError::Validation(
                    "The code must be 3 to 24 letters or digits (no spaces).".into(),
                ));
            }
            if c != cur.code {
                let taken: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM affiliates WHERE lower(code) = lower($1) \
                       AND id <> $2)",
                )
                .bind(&c)
                .bind(cur.id)
                .fetch_one(db)
                .await
                .map_err(AppError::Database)?;
                if taken {
                    return Err(AppError::Conflict(format!(
                        "The code {c} is already used by another affiliate — pick another."
                    )));
                }
            }
            c
        }
        None => cur.code.clone(),
    };
    let row: AffiliateRow = sqlx::query_as(
        "UPDATE affiliates
            SET code = $3, name = $4, email = $5, phone = $6, commission_kind = $7,
                commission_bp = $8, commission_amount_cents = $9, target_url = $10,
                is_active = $11, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2
         RETURNING *",
    )
    .bind(cur.id)
    .bind(tenant)
    .bind(&code)
    .bind(&name)
    .bind(&email)
    .bind(&phone)
    .bind(&kind)
    .bind(bp)
    .bind(amount)
    .bind(&target_url)
    .bind(input.is_active.unwrap_or(cur.is_active))
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;
    Ok(row)
}

/// One affiliate's totals: clicks, credited sales, what is owed (approved, net of reversals),
/// pending, and what has been paid out.
async fn affiliate_totals(db: &PgPool, tenant: Uuid, id: Uuid) -> Value {
    let clicks: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM affiliate_clicks WHERE tenant_id = $1 AND affiliate_id = $2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let (sales, credited, pending, approved, paid, reversed): (i64, i64, i64, i64, i64, i64) =
        sqlx::query_as(
            "SELECT count(*)::bigint,
                    COALESCE(SUM(commission_cents - reversed_cents) FILTER (WHERE status IN ('approved','paid')), 0)::bigint,
                    COALESCE(SUM(commission_cents - reversed_cents) FILTER (WHERE status = 'pending'), 0)::bigint,
                    COALESCE(SUM(commission_cents - reversed_cents) FILTER (WHERE status = 'approved'), 0)::bigint,
                    COALESCE(SUM(paid_cents), 0)::bigint,
                    COALESCE(SUM(reversed_cents), 0)::bigint
               FROM affiliate_commissions
              WHERE tenant_id = $1 AND affiliate_id = $2",
        )
        .bind(tenant)
        .bind(id)
        .fetch_one(db)
        .await
        .unwrap_or((0, 0, 0, 0, 0, 0));
    json!({
        "clicks": clicks,
        "sales_count": sales,
        "credited_cents": credited,
        "pending_cents": pending,
        "approved_cents": approved,
        "owed_cents": approved,
        "paid_cents": paid,
        "reversed_cents": reversed,
    })
}

pub async fn affiliate_json(db: &PgPool, tenant: Uuid, a: &AffiliateRow) -> Value {
    let totals = affiliate_totals(db, tenant, a.id).await;
    json!({
        "id": a.id,
        "name": a.name,
        "code": a.code,
        "email": a.email,
        "phone": a.phone,
        "commission_kind": a.commission_kind,
        "commission_bp": a.commission_bp,
        "commission_amount_cents": a.commission_amount_cents,
        "rate_label": rate_label(&a.commission_kind, a.commission_bp, a.commission_amount_cents, &a.currency),
        "currency": a.currency,
        "target_url": a.target_url,
        "is_active": a.is_active,
        "link_url": affiliate_link(&a.code),
        "statement_url": statement_url(&a.portal_code),
        "clicks": totals["clicks"],
        "sales_count": totals["sales_count"],
        "pending_cents": totals["pending_cents"],
        "approved_cents": totals["approved_cents"],
        "owed_cents": totals["owed_cents"],
        "paid_cents": totals["paid_cents"],
        "reversed_cents": totals["reversed_cents"],
        "created_at": a.created_at,
        "updated_at": a.updated_at,
    })
}

pub async fn list_affiliates(db: &PgPool, tenant: Uuid) -> Result<Vec<Value>, AppError> {
    let rows: Vec<AffiliateRow> =
        sqlx::query_as("SELECT * FROM affiliates WHERE tenant_id = $1 ORDER BY created_at DESC")
            .bind(tenant)
            .fetch_all(db)
            .await
            .map_err(AppError::Database)?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        out.push(affiliate_json(db, tenant, r).await);
    }
    Ok(out)
}

fn commission_json(
    c: &CommissionRow,
    affiliate_name: &str,
    affiliate_code: &str,
    invoice_number: &str,
) -> Value {
    json!({
        "id": c.id,
        "affiliate_id": c.affiliate_id,
        "affiliate_name": affiliate_name,
        "affiliate_code": affiliate_code,
        "invoice_id": c.invoice_id,
        "invoice_number": invoice_number,
        "contact_id": c.contact_id,
        "currency": c.currency,
        "sale_cents": c.sale_cents,
        "sale_label": service::money(c.sale_cents, &c.currency),
        "commission_kind": c.commission_kind,
        "commission_bp": c.commission_bp,
        "commission_amount_cents": c.commission_amount_cents,
        "rate_label": rate_label(&c.commission_kind, c.commission_bp, c.commission_amount_cents, &c.currency),
        "commission_cents": c.commission_cents,
        "commission_label": service::money(c.commission_cents, &c.currency),
        "reversed_cents": c.reversed_cents,
        "reversed_label": service::money(c.reversed_cents, &c.currency),
        "net_cents": net_of(c),
        "net_label": service::money(net_of(c), &c.currency),
        "paid_cents": c.paid_cents,
        "status": c.status,
        "status_label": status_label(&c.status),
        "reason": c.reason,
        "payout_id": c.payout_id,
        "approved_at": c.approved_at,
        "paid_at": c.paid_at,
        "created_at": c.created_at,
        "updated_at": c.updated_at,
    })
}

/// The ledger, newest first. `affiliate_id` and `status` narrow it; empty = every row.
pub async fn list_commissions(
    db: &PgPool,
    tenant: Uuid,
    affiliate_id: Option<Uuid>,
    status: Option<&str>,
) -> Result<Vec<Value>, AppError> {
    let rows: Vec<CommissionRow> = sqlx::query_as(
        "SELECT * FROM affiliate_commissions
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR affiliate_id = $2)
            AND ($3::text IS NULL OR status = $3)
          ORDER BY created_at DESC
          LIMIT 500",
    )
    .bind(tenant)
    .bind(affiliate_id)
    .bind(status)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let affs: Vec<(Uuid, String, String)> =
        sqlx::query_as("SELECT id, name, code FROM affiliates WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_all(db)
            .await
            .map_err(AppError::Database)?;
    let names: std::collections::HashMap<Uuid, (String, String)> = affs
        .into_iter()
        .map(|(id, name, code)| (id, (name, code)))
        .collect();
    let ids: Vec<Uuid> = rows.iter().map(|c| c.invoice_id).collect();
    let invs: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, invoice_number FROM invoices WHERE tenant_id = $1 AND id = ANY($2)",
    )
    .bind(tenant)
    .bind(&ids)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let numbers: std::collections::HashMap<Uuid, String> = invs.into_iter().collect();
    Ok(rows
        .iter()
        .map(|c| {
            let (name, code) = names
                .get(&c.affiliate_id)
                .cloned()
                .unwrap_or((String::from("Affiliate"), String::new()));
            let number = numbers.get(&c.invoice_id).cloned().unwrap_or_default();
            commission_json(c, &name, &code, &number)
        })
        .collect())
}

pub async fn approve_commission(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<Value, AppError> {
    let row: Option<CommissionRow> = sqlx::query_as(
        "UPDATE affiliate_commissions
            SET status = 'approved', approved_at = NOW(), updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 AND status = 'pending'
            AND commission_cents - reversed_cents > 0
         RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some(c) = row else {
        let cur: Option<CommissionRow> =
            sqlx::query_as("SELECT * FROM affiliate_commissions WHERE id = $1 AND tenant_id = $2")
                .bind(id)
                .bind(tenant)
                .fetch_optional(db)
                .await
                .map_err(AppError::Database)?;
        return Err(match cur {
            None => AppError::NotFound("That commission was not found.".into()),
            Some(cur) => match cur.status.as_str() {
                "approved" | "paid" => AppError::Conflict(format!(
                    "That commission is already {}.",
                    status_label(&cur.status).to_lowercase()
                )),
                "reversed" => AppError::Conflict(
                    "That sale was refunded, so there is nothing to approve.".into(),
                ),
                "void" => AppError::Conflict(
                    "That sale earned nothing — it was refused at the start.".into(),
                ),
                _ => AppError::Conflict("That commission cannot be approved.".into()),
            },
        });
    };
    let (aff, inv): (String, String) = sqlx::query_as(
        "SELECT a.name, i.invoice_number FROM affiliates a, invoices i
          WHERE a.id = $1 AND i.id = $2",
    )
    .bind(c.affiliate_id)
    .bind(c.invoice_id)
    .fetch_one(db)
    .await
    .unwrap_or((String::from("Affiliate"), String::new()));
    let code: String = sqlx::query_scalar("SELECT code FROM affiliates WHERE id = $1")
        .bind(c.affiliate_id)
        .fetch_one(db)
        .await
        .unwrap_or_default();
    Ok(json!({ "commission": commission_json(&c, &aff, &code, &inv) }))
}

// ── the payout view and mark-paid ───────────────────────────────────────────────────────────────

pub async fn payout_view(db: &PgPool, tenant: Uuid) -> Result<Value, AppError> {
    let s = settings(db, tenant).await;
    let affs: Vec<AffiliateRow> =
        sqlx::query_as("SELECT * FROM affiliates WHERE tenant_id = $1 ORDER BY name ASC")
            .bind(tenant)
            .fetch_all(db)
            .await
            .map_err(AppError::Database)?;
    let mut list = Vec::new();
    let mut total_owed: i64 = 0;
    let mut total_pending: i64 = 0;
    let mut total_paid: i64 = 0;
    for a in &affs {
        let (approved_net, approved_count, pending_net, paid_total, overpaid): (i64, i64, i64, i64, i64) =
            sqlx::query_as(
                "SELECT COALESCE(SUM(commission_cents - reversed_cents) FILTER (WHERE status = 'approved'), 0)::bigint,
                        count(*) FILTER (WHERE status = 'approved' AND commission_cents - reversed_cents > 0)::bigint,
                        COALESCE(SUM(commission_cents - reversed_cents) FILTER (WHERE status = 'pending'), 0)::bigint,
                        COALESCE(SUM(paid_cents), 0)::bigint,
                        COALESCE(SUM(GREATEST(paid_cents - (commission_cents - reversed_cents), 0)), 0)::bigint
                   FROM affiliate_commissions
                  WHERE tenant_id = $1 AND affiliate_id = $2",
            )
            .bind(tenant)
            .bind(a.id)
            .fetch_one(db)
            .await
            .unwrap_or((0, 0, 0, 0, 0));
        total_owed += approved_net;
        total_pending += pending_net;
        total_paid += paid_total;
        let shortfall = (s.min_payout_cents - approved_net).max(0);
        list.push(json!({
            "affiliate_id": a.id,
            "name": a.name,
            "code": a.code,
            "is_active": a.is_active,
            "rate_label": rate_label(&a.commission_kind, a.commission_bp, a.commission_amount_cents, &a.currency),
            "owed_cents": approved_net,
            "owed_label": service::money(approved_net, &a.currency),
            "approved_count": approved_count,
            "pending_cents": pending_net,
            "pending_label": service::money(pending_net, &a.currency),
            "paid_total_cents": paid_total,
            "paid_total_label": service::money(paid_total, &a.currency),
            "overpaid_cents": overpaid,
            "can_pay": approved_count > 0 && approved_net > 0 && approved_net >= s.min_payout_cents,
            "shortfall_cents": shortfall,
            "shortfall_label": service::money(shortfall, &a.currency),
        }));
    }
    // What the ledger says is approved, summed straight from the rows — the view total and this
    // figure are the same money (the proof reads both).
    let approved_sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(commission_cents - reversed_cents), 0)::bigint
           FROM affiliate_commissions
          WHERE tenant_id = $1 AND status = 'approved'",
    )
    .bind(tenant)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let payouts: Vec<PayoutRow> = sqlx::query_as(
        "SELECT * FROM affiliate_payouts WHERE tenant_id = $1
          ORDER BY paid_at DESC LIMIT 100",
    )
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let payout_list: Vec<Value> = payouts
        .iter()
        .map(|p| {
            let name = affs
                .iter()
                .find(|a| a.id == p.affiliate_id)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| String::from("Affiliate"));
            payout_json(p, &name)
        })
        .collect();
    Ok(json!({
        "affiliates": list,
        "payouts": payout_list,
        "threshold_cents": s.min_payout_cents,
        "threshold_label": service::money(s.min_payout_cents, "USD"),
        "window_days": s.window_days,
        "totals": {
            "owed_cents": total_owed,
            "owed_label": service::money(total_owed, "USD"),
            "approved_commissions_sum_cents": approved_sum,
            "pending_cents": total_pending,
            "paid_cents": total_paid,
        },
    }))
}

fn payout_json(p: &PayoutRow, affiliate_name: &str) -> Value {
    json!({
        "id": p.id,
        "affiliate_id": p.affiliate_id,
        "affiliate_name": affiliate_name,
        "amount_cents": p.amount_cents,
        "amount_label": service::money(p.amount_cents, &p.currency),
        "currency": p.currency,
        "commission_count": p.commission_count,
        "reference": p.reference,
        "note": p.note,
        "paid_at": p.paid_at,
        "created_at": p.created_at,
    })
}

/// Mark the affiliate's approved commissions paid, with the reference the money was sent by. The
/// amount is the sum of the approved rows, net of reversals; it must reach the workspace's
/// minimum payout threshold. One payment row, every approved commission becomes `paid`.
pub async fn mark_paid(
    db: &PgPool,
    tenant: Uuid,
    actor: Option<Uuid>,
    input: PayoutInput,
) -> Result<Value, AppError> {
    let aff_id = input
        .affiliate_id
        .ok_or_else(|| AppError::Validation("Choose the affiliate to pay.".into()))?;
    let aff = get_affiliate(db, tenant, aff_id).await?;
    let reference = opt_text(&input.reference).ok_or_else(|| {
        AppError::Validation(
            "Enter the payout reference — the bank transfer, check number or payment id you paid by."
                .into(),
        )
    })?;
    if reference.chars().count() > 120 {
        return Err(AppError::Validation("That reference is too long.".into()));
    }
    let note = opt_text(&input.note);
    let s = settings(db, tenant).await;

    let mut tx = db.begin().await.map_err(AppError::Database)?;
    let rows: Vec<CommissionRow> = sqlx::query_as(
        "SELECT * FROM affiliate_commissions
          WHERE tenant_id = $1 AND affiliate_id = $2 AND status = 'approved'
            AND commission_cents - reversed_cents > 0
          FOR UPDATE",
    )
    .bind(tenant)
    .bind(aff_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let amount: i64 = rows.iter().map(net_of).sum();
    if rows.is_empty() || amount <= 0 {
        tx.rollback().await.ok();
        return Err(AppError::Conflict(format!(
            "There is nothing approved to pay {} yet — approve the commissions first.",
            aff.name
        )));
    }
    if amount < s.min_payout_cents {
        tx.rollback().await.ok();
        return Err(AppError::Conflict(format!(
            "{} is owed {}, below the {} minimum payout. Approve more commissions, or lower the \
             minimum in the program settings.",
            aff.name,
            service::money(amount, &rows[0].currency),
            service::money(s.min_payout_cents, "USD")
        )));
    }
    let payout: PayoutRow = sqlx::query_as(
        "INSERT INTO affiliate_payouts
            (tenant_id, affiliate_id, amount_cents, currency, commission_count, reference, note,
             created_by)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
         RETURNING *",
    )
    .bind(tenant)
    .bind(aff_id)
    .bind(amount)
    .bind(&rows[0].currency)
    .bind(rows.len() as i32)
    .bind(&reference)
    .bind(&note)
    .bind(actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    for c in &rows {
        sqlx::query(
            "UPDATE affiliate_commissions
                SET status = 'paid', payout_id = $3, paid_cents = commission_cents - reversed_cents,
                    paid_at = NOW(), updated_at = NOW()
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(c.id)
        .bind(tenant)
        .bind(payout.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;
    }
    tx.commit().await.map_err(AppError::Database)?;

    // Payout marked paid: the workspace's automations hear it once per affiliate.
    crate::invoices::service::fire_trigger_entity(
        db,
        tenant,
        "AffiliatePayoutPaid",
        "affiliate",
        aff.id,
    )
    .await;

    Ok(json!({
        "payout": payout_json(&payout, &aff.name),
        "commissions": rows.len(),
    }))
}

// ── the ledger: one credit per sale, on money actually collected ───────────────────────────────

fn is_self_purchase(aff: &AffiliateRow, email: Option<&str>, phone: Option<&str>) -> bool {
    if let (Some(a), Some(b)) = (aff.email.as_deref(), email) {
        let a = a.trim().to_lowercase();
        let b = b.trim().to_lowercase();
        if !a.is_empty() && a == b {
            return true;
        }
    }
    if let (Some(a), Some(b)) = (aff.phone.as_deref(), phone) {
        if same_phone(a, b) {
            return true;
        }
    }
    false
}

/// Recompute one invoice's commission row from what the invoice has ACTUALLY COLLECTED
/// (paid − refunded). Called after every payment and every refund, so the ledger always equals the
/// money kept, never the list price:
///   * a new credited sale writes a `pending` row and fires AffiliateCommissionEarned;
///   * a refund lowers the earning (the difference goes into reversed_cents); a fully refunded
///     sale reads `reversed` with nothing owed;
///   * a self-purchase (buyer email/phone = the affiliate's) writes one `void` row and earns
///     nothing;
///   * a repeated call (a duplicate webhook, a second delivery) finds the same row and changes
///     nothing — the unique index on (tenant, invoice) is the one-credit-per-sale rule.
pub async fn sync_invoice(
    db: &PgPool,
    tenant: Uuid,
    invoice_id: Uuid,
) -> Result<Option<Value>, AppError> {
    let mut tx = db.begin().await.map_err(AppError::Database)?;
    // Lock the invoice: two deliveries (a webhook retry racing the return page) wait their turn and
    // the second one reads the row the first wrote.
    let inv: Option<InvoiceRow> =
        sqlx::query_as("SELECT * FROM invoices WHERE id = $1 AND tenant_id = $2 FOR UPDATE")
            .bind(invoice_id)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(AppError::Database)?;
    let Some(inv) = inv else {
        tx.rollback().await.ok();
        return Ok(None);
    };
    let Some(aff_id) = inv.affiliate_id else {
        tx.rollback().await.ok();
        return Ok(None);
    };
    let aff: Option<AffiliateRow> =
        sqlx::query_as("SELECT * FROM affiliates WHERE id = $1 AND tenant_id = $2")
            .bind(aff_id)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(AppError::Database)?;
    let Some(aff) = aff else {
        tx.rollback().await.ok();
        return Ok(None);
    };

    // The money ACTUALLY COLLECTED on this invoice (paid − refunded) — never the list price.
    let net = service::net_paid_cents(&inv);
    let (c_email, c_phone): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT email, phone FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(inv.contact_id)
            .bind(tenant)
            .fetch_optional(&mut *tx)
            .await
            .map_err(AppError::Database)?
            .unwrap_or((None, None));
    let self_purchase = is_self_purchase(&aff, c_email.as_deref(), c_phone.as_deref());
    // Card 13: a PRODUCT may carry its own affiliate commission rate (basis points) — when it does,
    // that rate is used for a sale of that product instead of the affiliate's default rate.
    let product_bp: Option<i32> = sqlx::query_scalar(
        "SELECT p.affiliate_commission_bp FROM invoice_items ii
           JOIN products p ON p.id = ii.product_id AND p.tenant_id = ii.tenant_id
          WHERE ii.invoice_id = $1 AND ii.tenant_id = $2 AND ii.checkout_offer_id IS NULL
            AND p.affiliate_commission_bp IS NOT NULL
          ORDER BY ii.position ASC, ii.id ASC LIMIT 1",
    )
    .bind(invoice_id)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?
    .flatten();
    // The rate the commission row RECORDS: the product's own rate when the item carries one,
    // otherwise the affiliate's. The stored row names the rate that was actually earned.
    let (eff_kind, eff_bp, eff_amount) = match product_bp {
        Some(bp) => ("percent".to_string(), Some(bp), None),
        None => (
            aff.commission_kind.clone(),
            aff.commission_bp,
            aff.commission_amount_cents,
        ),
    };
    let entitlement = if self_purchase {
        0
    } else {
        commission_on(&eff_kind, eff_bp, eff_amount, net)
    };
    let existing: Option<CommissionRow> = sqlx::query_as(
        "SELECT * FROM affiliate_commissions WHERE tenant_id = $1 AND invoice_id = $2",
    )
    .bind(tenant)
    .bind(invoice_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?;

    let mut newly_earned = false;
    match existing {
        None => {
            if self_purchase && net > 0 {
                sqlx::query(
                    "INSERT INTO affiliate_commissions
                        (tenant_id, affiliate_id, invoice_id, contact_id, currency, sale_cents,
                         commission_kind, commission_bp, commission_amount_cents, commission_cents,
                         reversed_cents, status, reason)
                     VALUES ($1,$2,$3,$4,$5,0,$6,$7,$8,0,0,'void',$9)
                     ON CONFLICT (tenant_id, invoice_id) DO NOTHING",
                )
                .bind(tenant)
                .bind(aff.id)
                .bind(invoice_id)
                .bind(inv.contact_id)
                .bind(&inv.currency)
                .bind(&eff_kind)
                .bind(eff_bp)
                .bind(eff_amount)
                .bind("An affiliate cannot earn on their own purchase.")
                .execute(&mut *tx)
                .await
                .map_err(AppError::Database)?;
            } else if entitlement > 0 {
                sqlx::query(
                    "INSERT INTO affiliate_commissions
                        (tenant_id, affiliate_id, invoice_id, contact_id, currency, sale_cents,
                         commission_kind, commission_bp, commission_amount_cents, commission_cents,
                         reversed_cents, status)
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,0,'pending')
                     ON CONFLICT (tenant_id, invoice_id) DO NOTHING",
                )
                .bind(tenant)
                .bind(aff.id)
                .bind(invoice_id)
                .bind(inv.contact_id)
                .bind(&inv.currency)
                .bind(net)
                .bind(&eff_kind)
                .bind(eff_bp)
                .bind(eff_amount)
                .bind(entitlement)
                .execute(&mut *tx)
                .await
                .map_err(AppError::Database)?;
                newly_earned = true;
            }
        }
        Some(c) => {
            if c.status != "void" {
                if self_purchase {
                    sqlx::query(
                        "UPDATE affiliate_commissions
                            SET status = 'void', commission_cents = 0, reversed_cents = 0,
                                sale_cents = 0, reason = $3, updated_at = NOW()
                          WHERE id = $1 AND tenant_id = $2",
                    )
                    .bind(c.id)
                    .bind(tenant)
                    .bind("An affiliate cannot earn on their own purchase.")
                    .execute(&mut *tx)
                    .await
                    .map_err(AppError::Database)?;
                } else {
                    // The earning only ever reflects money kept: commission_cents is the most that
                    // was ever earned, reversed_cents the part a refund took back.
                    let earned = c.commission_cents.max(entitlement);
                    let reversed = (earned - entitlement).max(0);
                    let status = if entitlement == 0 && earned > 0 {
                        "reversed"
                    } else if c.status == "reversed" && entitlement > 0 {
                        "pending"
                    } else {
                        c.status.as_str()
                    };
                    let reason: Option<String> = if status == "reversed" {
                        Some("Refunded — the sale's money was returned.".to_string())
                    } else if reversed > 0 {
                        Some("Partly refunded — the earning follows the money kept.".to_string())
                    } else {
                        None
                    };
                    if earned != c.commission_cents
                        || reversed != c.reversed_cents
                        || status != c.status
                        || net != c.sale_cents
                    {
                        sqlx::query(
                            "UPDATE affiliate_commissions
                                SET sale_cents = $3, commission_cents = $4, reversed_cents = $5,
                                    status = $6, reason = $7, updated_at = NOW()
                              WHERE id = $1 AND tenant_id = $2",
                        )
                        .bind(c.id)
                        .bind(tenant)
                        .bind(net)
                        .bind(earned)
                        .bind(reversed)
                        .bind(status)
                        .bind(&reason)
                        .execute(&mut *tx)
                        .await
                        .map_err(AppError::Database)?;
                    }
                }
            }
        }
    }
    tx.commit().await.map_err(AppError::Database)?;

    if newly_earned {
        crate::invoices::service::fire_trigger(
            db,
            tenant,
            inv.contact_id,
            "AffiliateCommissionEarned",
        )
        .await;
    }
    let after: Option<CommissionRow> = sqlx::query_as(
        "SELECT * FROM affiliate_commissions WHERE tenant_id = $1 AND invoice_id = $2",
    )
    .bind(tenant)
    .bind(invoice_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    Ok(after.map(|c| {
        json!({
            "id": c.id,
            "affiliate_id": c.affiliate_id,
            "invoice_id": c.invoice_id,
            "sale_cents": c.sale_cents,
            "commission_cents": c.commission_cents,
            "reversed_cents": c.reversed_cents,
            "net_cents": net_of(&c),
            "status": c.status,
            "newly_earned": newly_earned,
        })
    }))
}

// ── the checkout carries the code ───────────────────────────────────────────────────────────────

/// Resolve the affiliate code a checkout was opened with, INSIDE the checkout's transaction: an
/// active affiliate of this workspace, with a touch (a click) recorded — the code itself records
/// one when the buyer carried it in from somewhere else (`source = 'checkout'`). No code, an
/// unknown code or a switched-off affiliate = no attribution, and the checkout runs as normal.
pub async fn resolve_checkout_code(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    raw_code: Option<&str>,
    link_id: Uuid,
    link_url: &str,
) -> Result<Option<(Uuid, String)>, AppError> {
    let Some(raw) = raw_code.map(normalize_code).filter(|c| !c.is_empty()) else {
        return Ok(None);
    };
    if raw.len() > 24 {
        return Ok(None);
    }
    let aff: Option<AffiliateRow> = sqlx::query_as(
        "SELECT * FROM affiliates WHERE lower(code) = lower($1) AND tenant_id = $2 \
          AND is_active = TRUE",
    )
    .bind(&raw)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await
    .map_err(AppError::Database)?;
    let Some(aff) = aff else {
        return Ok(None);
    };
    let window_days: i32 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT attribution_window_days FROM affiliate_program_settings \
                           WHERE tenant_id = $1), $2)",
    )
    .bind(tenant)
    .bind(DEFAULT_WINDOW_DAYS)
    .fetch_one(&mut **tx)
    .await
    .unwrap_or(DEFAULT_WINDOW_DAYS);
    let recent: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM affiliate_clicks
                         WHERE tenant_id = $1 AND affiliate_id = $2
                           AND clicked_at > now() - make_interval(days => $3))",
    )
    .bind(tenant)
    .bind(aff.id)
    .bind(window_days)
    .fetch_one(&mut **tx)
    .await
    .map_err(AppError::Database)?;
    if !recent {
        // The buyer carried the code to the checkout with no click inside the window: the code is
        // the touch. Recorded so the click log is complete.
        let _ = sqlx::query(
            "INSERT INTO affiliate_clicks (tenant_id, affiliate_id, code, source, target_url)
             VALUES ($1,$2,$3,'checkout',$4)",
        )
        .bind(tenant)
        .bind(aff.id)
        .bind(&aff.code)
        .bind(link_url)
        .execute(&mut **tx)
        .await;
    }
    let _ = link_id;
    Ok(Some((aff.id, aff.code)))
}

// ── the public tracked link: /a/<code> ──────────────────────────────────────────────────────────

fn append_aff(target: &str, code: &str) -> String {
    if target.contains("aff=") {
        return target.to_string();
    }
    let sep = if target.contains('?') { '&' } else { '?' };
    // Keep any fragment after the query string.
    if let Some((base, frag)) = target.split_once('#') {
        format!("{base}{sep}aff={code}#{frag}")
    } else {
        format!("{target}{sep}aff={code}")
    }
}

fn ua_hash(headers: &HeaderMap, tenant: Uuid) -> Option<String> {
    use sha2::{Digest, Sha256};
    let ua = headers.get(header::USER_AGENT)?.to_str().ok()?;
    let ua: String = ua.chars().take(512).collect();
    let mut h = Sha256::new();
    h.update(tenant.as_bytes());
    h.update(ua.as_bytes());
    Some(format!("{:x}", h.finalize()))
}

/// `GET /a/<code>` — the affiliate's tracked link. Records the touch, sets the attribution cookie
/// for the workspace's window, and sends the visitor on to the link's `?to=` (when it is a safe
/// address) or the affiliate's own target address (default: this site's home).
pub async fn public_affiliate_link(
    State(s): State<AppState>,
    Path(code): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let code = normalize_code(&code);
    let aff: Option<AffiliateRow> = sqlx::query_as(
        "SELECT * FROM affiliates WHERE lower(code) = lower($1) AND is_active = TRUE",
    )
    .bind(&code)
    .fetch_optional(&s.db)
    .await
    .ok()
    .flatten();
    let Some(aff) = aff else {
        return not_found_page(
            "Affiliate link not found",
            "Check the link you were sent, or ask the person who gave it to you for a new one.",
        );
    };
    let to = q
        .get("to")
        .map(|t| t.trim().to_string())
        .filter(|t| t.starts_with("https://") || t.starts_with("http://") || t.starts_with('/'));
    let base_target = to
        .or_else(|| aff.target_url.clone())
        .unwrap_or_else(|| "/".to_string());
    let target = append_aff(&base_target, &aff.code);
    let window_days = settings(&s.db, aff.tenant_id).await.window_days;
    let _ = sqlx::query(
        "INSERT INTO affiliate_clicks (tenant_id, affiliate_id, code, source, target_url, user_agent_hash)
         VALUES ($1,$2,$3,'link',$4,$5)",
    )
    .bind(aff.tenant_id)
    .bind(aff.id)
    .bind(&aff.code)
    .bind(&target)
    .bind(ua_hash(&headers, aff.tenant_id))
    .execute(&s.db)
    .await;
    let cookie = format!(
        "{AFF_COOKIE}={}; Path=/; Max-Age={}; SameSite=Lax",
        aff.code,
        window_days as i64 * 86_400
    );
    let mut resp = (StatusCode::FOUND, [(header::LOCATION, target)]).into_response();
    if let Ok(v) = cookie.parse() {
        resp.headers_mut().insert(header::SET_COOKIE, v);
    }
    resp
}

// ── the affiliate's own statement: /affiliate/<token> ───────────────────────────────────────────

/// The statement behind an unguessable portal token: the affiliate's link and rate, clicks,
/// every credited sale (date, amount, commission, status) and every payout paid to them.
pub async fn statement_by_token(db: &PgPool, token: &str) -> Result<Value, AppError> {
    let token = token.trim();
    if token.is_empty() || token.len() > 64 {
        return Err(AppError::NotFound("That statement was not found.".into()));
    }
    let aff: Option<AffiliateRow> =
        sqlx::query_as("SELECT * FROM affiliates WHERE portal_code = $1")
            .bind(token)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
    let Some(aff) = aff else {
        return Err(AppError::NotFound("That statement was not found.".into()));
    };
    let rows: Vec<CommissionRow> = sqlx::query_as(
        "SELECT * FROM affiliate_commissions
          WHERE tenant_id = $1 AND affiliate_id = $2
          ORDER BY created_at DESC LIMIT 500",
    )
    .bind(aff.tenant_id)
    .bind(aff.id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let ids: Vec<Uuid> = rows.iter().map(|c| c.invoice_id).collect();
    let invs: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, invoice_number FROM invoices WHERE tenant_id = $1 AND id = ANY($2)",
    )
    .bind(aff.tenant_id)
    .bind(&ids)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let numbers: std::collections::HashMap<Uuid, String> = invs.into_iter().collect();
    let commissions: Vec<Value> = rows
        .iter()
        .map(|c| {
            let number = numbers.get(&c.invoice_id).cloned().unwrap_or_default();
            json!({
                "id": c.id,
                "invoice_number": number,
                "date": c.created_at,
                "sale_cents": c.sale_cents,
                "sale_label": service::money(c.sale_cents, &c.currency),
                "commission_cents": c.commission_cents,
                "commission_label": service::money(c.commission_cents, &c.currency),
                "reversed_cents": c.reversed_cents,
                "net_cents": net_of(c),
                "net_label": service::money(net_of(c), &c.currency),
                "status": c.status,
                "status_label": status_label(&c.status),
                "paid_at": c.paid_at,
                "reason": c.reason,
            })
        })
        .collect();
    let payouts: Vec<PayoutRow> = sqlx::query_as(
        "SELECT * FROM affiliate_payouts WHERE tenant_id = $1 AND affiliate_id = $2
          ORDER BY paid_at DESC LIMIT 200",
    )
    .bind(aff.tenant_id)
    .bind(aff.id)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let payouts: Vec<Value> = payouts.iter().map(|p| payout_json(p, &aff.name)).collect();
    let clicks: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM affiliate_clicks WHERE tenant_id = $1 AND affiliate_id = $2",
    )
    .bind(aff.tenant_id)
    .bind(aff.id)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let s = settings(db, aff.tenant_id).await;
    let business: Option<String> = sqlx::query_scalar("SELECT name FROM tenants WHERE id = $1")
        .bind(aff.tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
    let totals = affiliate_totals(db, aff.tenant_id, aff.id).await;
    Ok(json!({
        "business": business.unwrap_or_else(|| "CoreSwift".to_string()),
        "affiliate": {
            "name": aff.name,
            "code": aff.code,
            "is_active": aff.is_active,
            "rate_label": rate_label(&aff.commission_kind, aff.commission_bp, aff.commission_amount_cents, &aff.currency),
            "link_url": affiliate_link(&aff.code),
            "clicks": clicks,
        },
        "totals": totals,
        "commissions": commissions,
        "payouts": payouts,
        "window_days": s.window_days,
        "threshold_label": service::money(s.min_payout_cents, "USD"),
    }))
}

// ── HTTP handlers: the console / issued-key arms (mounted under /api/v1/invoices) ───────────────

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn actor(c: &Claims) -> Option<Uuid> {
    Uuid::parse_str(&c.sub).ok()
}

/// `GET /api/v1/invoices/affiliates` — the affiliate book, with each one's link and totals.
pub async fn list_affiliates_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let rows = list_affiliates(&s.db, t).await?;
    let st = settings(&s.db, t).await;
    Ok(Json(json!({
        "affiliates": rows,
        "count": rows.len(),
        "settings": settings_json(st),
    })))
}

/// `POST /api/v1/invoices/affiliates` — a new affiliate.
pub async fn create_affiliate_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(input): Json<AffiliateInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = create_affiliate(&s.db, t, actor(&c), input).await?;
    let v = affiliate_json(&s.db, t, &row).await;
    Ok((StatusCode::CREATED, Json(json!({ "affiliate": v }))))
}

/// `GET /api/v1/invoices/affiliates/settings` — the attribution window and minimum payout.
pub async fn get_settings_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let st = settings(&s.db, t).await;
    Ok(Json(json!({ "settings": settings_json(st) })))
}

/// `PUT /api/v1/invoices/affiliates/settings`
pub async fn put_settings_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(input): Json<SettingsInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let v = save_settings(&s.db, t, input).await?;
    Ok(Json(json!({ "settings": v })))
}

/// `GET /api/v1/invoices/affiliates/payouts` — the payout view: owed per affiliate, threshold,
/// every recorded payout, and the ledger's approved total.
pub async fn payout_view_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(payout_view(&s.db, t).await?))
}

/// `POST /api/v1/invoices/affiliates/payouts` — mark the affiliate's approved commissions paid.
pub async fn mark_paid_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(input): Json<PayoutInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let v = mark_paid(&s.db, t, actor(&c), input).await?;
    Ok(Json(v))
}

/// `GET /api/v1/invoices/affiliates/commissions` — the ledger (optional `affiliate_id`, `status`).
pub async fn list_commissions_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let aff = q
        .get("affiliate_id")
        .and_then(|v| Uuid::parse_str(v.trim()).ok());
    let status = q
        .get("status")
        .map(|v| v.trim().to_lowercase())
        .filter(|v| ["pending", "approved", "paid", "reversed", "void"].contains(&v.as_str()));
    let rows = list_commissions(&s.db, t, aff, status.as_deref()).await?;
    Ok(Json(json!({ "commissions": rows, "count": rows.len() })))
}

/// `POST /api/v1/invoices/affiliates/commissions/:id/approve`
pub async fn approve_commission_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(approve_commission(&s.db, t, id).await?))
}

/// `GET /api/v1/invoices/affiliates/:id`
pub async fn get_affiliate_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = get_affiliate(&s.db, t, id).await?;
    Ok(Json(
        json!({ "affiliate": affiliate_json(&s.db, t, &row).await }),
    ))
}

/// `PUT /api/v1/invoices/affiliates/:id`
pub async fn update_affiliate_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(input): Json<AffiliateInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = update_affiliate(&s.db, t, id, input).await?;
    Ok(Json(
        json!({ "affiliate": affiliate_json(&s.db, t, &row).await }),
    ))
}

/// `GET /api/public/affiliates/:token` — the affiliate's own statement (token is the credential).
pub async fn public_statement(
    State(s): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let v = statement_by_token(&s.db, &token).await?;
    Ok(Json(v))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn page_shell(title: &str, body: &str) -> Response {
    Html(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{t}</title><style>\
         body{{margin:0;background:#0b1220;color:#e5e7eb;font:16px/1.5 system-ui,-apple-system,Segoe UI,sans-serif}}\
         .wrap{{max-width:760px;margin:0 auto;padding:28px 18px 60px}}\
         h1{{font-size:22px;margin:0 0 4px}} h2{{font-size:16px;margin:26px 0 8px;color:#cbd5e1}}\
         .muted{{color:#94a3b8;font-size:14px}}\
         .card{{background:#111a2e;border:1px solid #1f2a44;border-radius:12px;padding:16px;margin:12px 0}}\
         table{{width:100%;border-collapse:collapse;font-size:14px}}\
         th,td{{text-align:left;padding:8px 6px;border-bottom:1px solid #1f2a44}}\
         th{{color:#94a3b8;font-weight:600}} .num{{text-align:right}}\
         .pill{{display:inline-block;padding:2px 8px;border-radius:999px;background:#1e293b;font-size:12px}}\
         a{{color:#93c5fd}} code{{background:#1e293b;padding:2px 6px;border-radius:6px}}\
         </style></head><body><div class=\"wrap\">{body}</div></body></html>",
        t = esc(title),
        body = body
    ))
    .into_response()
}

/// `GET /affiliate/<token>` — the affiliate's own statement page (plain HTML, their phone).
pub async fn public_statement_page(
    State(s): State<AppState>,
    Path(token): Path<String>,
) -> Response {
    let v = match statement_by_token(&s.db, &token).await {
        Ok(v) => v,
        Err(_) => {
            return not_found_page(
                "Statement not found",
                "Check the link you were sent. This address is personal to one affiliate.",
            )
        }
    };
    let aff = &v["affiliate"];
    let totals = &v["totals"];
    let mut rows = String::new();
    if let Some(list) = v["commissions"].as_array() {
        for c in list {
            rows.push_str(&format!(
                "<tr><td>{date}</td><td>{inv}</td><td class=\"num\">{sale}</td>\
                 <td class=\"num\">{comm}</td><td><span class=\"pill\">{st}</span></td></tr>",
                date = esc(&c["date"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(10)
                    .collect::<String>()),
                inv = esc(c["invoice_number"].as_str().unwrap_or("")),
                sale = esc(c["sale_label"].as_str().unwrap_or("")),
                comm = esc(c["net_label"].as_str().unwrap_or("")),
                st = esc(c["status_label"].as_str().unwrap_or("")),
            ));
        }
    }
    if rows.is_empty() {
        rows.push_str("<tr><td colspan=\"5\" class=\"muted\">No credited sales yet.</td></tr>");
    }
    let mut prows = String::new();
    if let Some(list) = v["payouts"].as_array() {
        for p in list {
            prows.push_str(&format!(
                "<tr><td>{date}</td><td class=\"num\">{amt}</td><td>{refe}</td></tr>",
                date = esc(&p["paid_at"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(10)
                    .collect::<String>()),
                amt = esc(p["amount_label"].as_str().unwrap_or("")),
                refe = esc(p["reference"].as_str().unwrap_or("")),
            ));
        }
    }
    if prows.is_empty() {
        prows.push_str("<tr><td colspan=\"3\" class=\"muted\">No payouts yet.</td></tr>");
    }
    let body = format!(
        "<h1>{name} — affiliate statement</h1>\
         <div class=\"muted\">{biz} · {rate} · window {window} days</div>\
         <div class=\"card\"><div class=\"muted\">Your link</div>\
         <div><code>{link}</code></div>\
         <div class=\"muted\" style=\"margin-top:8px\">Clicks: {clicks} · Owed to you: <strong>{owed}</strong> \
         (approved, not yet paid) · Paid to you: {paid} · Waiting approval: {pending}</div></div>\
         <h2>Credited sales</h2>\
         <table><thead><tr><th>Date</th><th>Invoice</th><th class=\"num\">Sale</th>\
         <th class=\"num\">Your commission</th><th>Status</th></tr></thead><tbody>{rows}</tbody></table>\
         <h2>Payouts</h2>\
         <table><thead><tr><th>Date</th><th class=\"num\">Amount</th><th>Reference</th></tr></thead>\
         <tbody>{prows}</tbody></table>\
         <p class=\"muted\" style=\"margin-top:24px\">Commission is paid on the money actually \
         collected, after discounts and refunds. Payouts run once your approved balance reaches {threshold}.</p>",
        name = esc(aff["name"].as_str().unwrap_or("Affiliate")),
        biz = esc(v["business"].as_str().unwrap_or("")),
        rate = esc(aff["rate_label"].as_str().unwrap_or("")),
        window = v["window_days"].as_i64().unwrap_or(90),
        link = esc(aff["link_url"].as_str().unwrap_or("")),
        clicks = aff["clicks"].as_i64().unwrap_or(0),
        owed = esc(totals["owed_cents"].as_i64().map(|c| service::money(c, "USD")).unwrap_or_default().as_str()),
        paid = esc(totals["paid_cents"].as_i64().map(|c| service::money(c, "USD")).unwrap_or_default().as_str()),
        pending = esc(totals["pending_cents"].as_i64().map(|c| service::money(c, "USD")).unwrap_or_default().as_str()),
        rows = rows,
        prows = prows,
        threshold = esc(v["threshold_label"].as_str().unwrap_or("$50.00")),
    );
    page_shell(
        &format!(
            "{} — affiliate statement",
            aff["name"].as_str().unwrap_or("Affiliate")
        ),
        &body,
    )
}

fn not_found_page(title: &str, message: &str) -> Response {
    let body = format!(
        "<h1>{}</h1><p class=\"muted\">{}</p>",
        esc(title),
        esc(message)
    );
    let mut r = page_shell(title, &body);
    *r.status_mut() = StatusCode::NOT_FOUND;
    r
}
