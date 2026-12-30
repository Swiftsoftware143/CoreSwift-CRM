//! The subscription record, the reminder scheduler, the renewal charge job, the customer's
//! actions and the report (kanban t_80381fca, Card 15). See `mod.rs` for the shape of the card.

use chrono::{DateTime, Duration, Months, NaiveDate, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

// ── The copy the customer sees ─────────────────────────────────────────────────────────────────

/// The renewal terms a buyer accepts when a subscription starts (saved verbatim, with its hash, in
/// `subscription_terms_acceptances`).
pub const TERMS_VERSION: &str = "renewal-terms-2026-12-v1";
pub const TERMS_TEXT: &str = "Subscription terms: your plan starts on the date of purchase and renews \
automatically at the end of each billing period at the price shown on your receipt, charged to the \
card on file. You can cancel at any time on your subscription page — cancellation takes effect at \
the end of the paid period unless you choose to cancel immediately. If a payment fails we will email \
you and retry on days 1, 3, 5 and 7, and you can update your card on your subscription page at any \
time. Prices can only change with at least 30 days' written notice.";

/// The reminder schedule the owner approves before a subscription item goes on sale: every kind,
/// its timing and the exact message it sends. `{...}` are the values filled in from the record.
pub const REMINDER_COPY_VERSION: &str = "reminders-2026-12-v1";

fn copy_row(kind: &str, when: &str, subject: &str, body: &str) -> Value {
    json!({ "kind": kind, "when": when, "subject": subject, "body": body })
}

/// Every reminder message and its timing, for the owner's approval screen (and the snapshot).
pub fn reminder_catalog() -> Value {
    json!({
        "version": REMINDER_COPY_VERSION,
        "service_messages": "Renewal, trial, price and payment messages are service messages: the message cap and the sales stop rules never block them, and they contain no sales offers.",
        "items": [
            copy_row("renewal_30d", "30 days before a yearly renewal (on by default)",
                "Your {plan} renews in 30 days",
                "Hello,\n\nYour {plan} subscription with {business} renews on {renewal_date}.\n\nPlan: {plan}\nAmount: {amount}\nCard on file: {card}\nRenewal date: {renewal_date}\n\nYour card on file will be charged on the renewal date.\n\nTo cancel, open your subscription page: {cancel_link}\nYou can also pause, change plan or update your card there.\n\n{business}"),
            copy_row("renewal_7d", "7 days before a yearly renewal (on by default)",
                "Your {plan} renews in 7 days",
                "Hello,\n\nYour {plan} subscription with {business} renews on {renewal_date}.\n\nPlan: {plan}\nAmount: {amount}\nCard on file: {card}\nRenewal date: {renewal_date}\n\nYour card on file will be charged on the renewal date.\n\nTo cancel, open your subscription page: {cancel_link}\nYou can also pause, change plan or update your card there.\n\n{business}"),
            copy_row("renewal_3d", "3 days before a monthly renewal (where a lawyer-approved location rule requires it, or the customer asked)",
                "Your {plan} renews in 3 days",
                "Hello,\n\nYour {plan} subscription with {business} renews on {renewal_date}.\n\nPlan: {plan}\nAmount: {amount}\nCard on file: {card}\nRenewal date: {renewal_date}\n\nYour card on file will be charged on the renewal date.\n\nTo cancel, open your subscription page: {cancel_link}\nYou can also pause, change plan or update your card there.\n\n{business}"),
            copy_row("trial_ending_3d", "3 days before the first charge after a trial",
                "Your {plan} free trial ends in 3 days",
                "Hello,\n\nYour free trial of {plan} with {business} ends on {trial_end}. After that your card on file will be charged {amount} and the plan renews on {renewal_date}.\n\nPlan: {plan}\nAmount: {amount}\nCard on file: {card}\nFirst charge date: {trial_end}\n\nTo cancel, open your subscription page: {cancel_link}\n\n{business}"),
            copy_row("price_increase_30d", "at least 30 days before a price change",
                "Your {plan} price is changing",
                "Hello,\n\nYour {plan} subscription with {business} is changing price from {old_amount} to {new_amount} on {price_change_date}. That is at least 30 days' notice.\n\nPlan: {plan}\nNew amount: {new_amount}\nEffective date: {price_change_date}\nCard on file: {card}\n\nTo cancel, open your subscription page: {cancel_link}\n\n{business}"),
            copy_row("card_expiring_30d", "30 days before the card on file expires",
                "Your card on file expires soon",
                "Hello,\n\nOur records show the card on your {plan} subscription with {business} ({card}) expires on {card_expiry}. Update it so your next renewal on {renewal_date} is not interrupted.\n\nUpdate your card: {portal_link}\n\n{business}"),
            copy_row("card_expiring_7d", "7 days before the card on file expires",
                "Your card on file expires in 7 days",
                "Hello,\n\nOur records show the card on your {plan} subscription with {business} ({card}) expires on {card_expiry}. Update it so your next renewal on {renewal_date} is not interrupted.\n\nUpdate your card: {portal_link}\n\n{business}"),
            copy_row("payment_received", "immediately after a payment is received",
                "Payment received — {plan}",
                "Hello,\n\nWe received your payment for {plan} with {business}.\n\nPlan: {plan}\nAmount: {amount}\nCard on file: {card}\nNext renewal date: {renewal_date}\n\nView your subscription: {portal_link}\n\nThank you.\n\n{business}"),
            copy_row("payment_failed", "immediately when a payment fails (with the retry days and a card-update link)",
                "Your {plan} payment did not go through",
                "Hello,\n\nYour payment of {amount} for {plan} with {business} did not go through ({reason}).\n\nPlan: {plan}\nAmount: {amount}\nCard on file: {card}\n\nUpdate your card here: {portal_link}\n{retry_line}\n\n{business}"),
            copy_row("payment_recovered", "immediately after a failed payment is recovered",
                "Thank you — your {plan} payment went through",
                "Hello,\n\nYour payment of {amount} for {plan} with {business} went through and your subscription is active again.\n\nPlan: {plan}\nAmount: {amount}\nCard on file: {card}\nNext renewal date: {renewal_date}\n\nView your subscription: {portal_link}\n\n{business}")
        ]
    })
}

// ── Rows ───────────────────────────────────────────────────────────────────────────────────────

macro_rules! sub_cols {
    () => {
        "id, tenant_id, contact_id, product_id, product_name, sku, source_app, \
external_ref, interval, amount_cents, currency, status, end_reason, started_at, last_cycle_at, \
current_period_start, current_period_end, ended_at, created_at, updated_at, trial_end, card_last4, \
card_brand, card_exp_month, card_exp_year, payment_provider, vault_id, auto_renew, reminders_enabled, \
monthly_reminder_requested, next_amount_cents, price_change_at, cancel_at_period_end, cancel_reason, \
cancel_requested_at, paused_at, pause_reason, past_due_since, portal_token, terms_version, \
terms_accepted_at"
    };
}
pub(crate) use sub_cols;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SubRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub contact_id: Uuid,
    pub product_id: Option<Uuid>,
    pub product_name: String,
    pub sku: Option<String>,
    pub source_app: String,
    pub external_ref: String,
    pub interval: String,
    pub amount_cents: i64,
    pub currency: String,
    pub status: String,
    pub end_reason: Option<String>,
    pub started_at: DateTime<Utc>,
    pub last_cycle_at: DateTime<Utc>,
    pub current_period_start: DateTime<Utc>,
    pub current_period_end: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub trial_end: Option<DateTime<Utc>>,
    pub card_last4: Option<String>,
    pub card_brand: Option<String>,
    pub card_exp_month: Option<i16>,
    pub card_exp_year: Option<i16>,
    pub payment_provider: Option<String>,
    pub vault_id: Option<String>,
    pub auto_renew: bool,
    pub reminders_enabled: bool,
    pub monthly_reminder_requested: bool,
    pub next_amount_cents: Option<i64>,
    pub price_change_at: Option<DateTime<Utc>>,
    pub cancel_at_period_end: bool,
    pub cancel_reason: Option<String>,
    pub cancel_requested_at: Option<DateTime<Utc>>,
    pub paused_at: Option<DateTime<Utc>>,
    pub pause_reason: Option<String>,
    pub past_due_since: Option<DateTime<Utc>>,
    pub portal_token: Uuid,
    pub terms_version: Option<String>,
    pub terms_accepted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct NoticeRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub subscription_id: Uuid,
    pub kind: String,
    pub dedupe_key: String,
    pub scheduled_for: DateTime<Utc>,
    pub status: String,
    pub anchor: Option<String>,
    pub to_email: Option<String>,
    pub subject: Option<String>,
    pub body: Option<String>,
    pub sent_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ChargeRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub subscription_id: Uuid,
    pub period_start: DateTime<Utc>,
    pub period_end: DateTime<Utc>,
    pub amount_cents: i64,
    pub currency: String,
    pub attempt: i16,
    pub status: String,
    pub scheduled_for: DateTime<Utc>,
    pub idempotency_key: String,
    pub provider: Option<String>,
    pub failure_reason: Option<String>,
    pub recovered: bool,
}

#[derive(Debug, Default, serde::Serialize)]
pub struct JobReport {
    pub notices_sent: usize,
    pub notices_skipped: usize,
    pub notices_failed: usize,
    pub charges_succeeded: usize,
    pub charges_failed: usize,
    pub subscriptions_canceled: usize,
    pub subscriptions_paused: usize,
}

// ── Small helpers ──────────────────────────────────────────────────────────────────────────────

pub fn status_label(s: &str) -> &'static str {
    match s {
        "trialing" => "Trial",
        "active" => "Active",
        "past_due" => "Past due",
        "paused" => "Paused",
        "canceling" => "Canceling",
        "canceled" | "cancelled" => "Canceled",
        _ => "Active",
    }
}

pub fn is_live(s: &str) -> bool {
    matches!(s, "active" | "trialing" | "past_due")
}

pub fn end_of_period(from: DateTime<Utc>, interval: &str) -> DateTime<Utc> {
    match interval {
        "weekly" => from + Duration::days(7),
        "monthly" => from + Months::new(1),
        "quarterly" => from + Months::new(3),
        "yearly" => from + Months::new(12),
        _ => from + Months::new(1),
    }
}

pub fn money(cents: i64, currency: &str) -> String {
    let cur = currency.to_uppercase();
    let sym = match cur.as_str() {
        "USD" => "$",
        "EUR" => "€",
        "GBP" => "£",
        _ => "",
    };
    let major = cents / 100;
    let minor = (cents % 100).abs();
    let whole = format!("{}{}", sym, major.abs());
    let sign = if cents < 0 { "-" } else { "" };
    let with_thousands = add_thousands(&whole);
    if sym.is_empty() {
        format!("{}{}{}.{:02} {}", sign, with_thousands, "", minor, cur)
    } else {
        format!("{}{}.{:02}", sign, with_thousands, minor)
    }
}

fn add_thousands(s: &str) -> String {
    let (sign, digits) = if let Some(rest) = s.strip_prefix('-') {
        ("-", rest)
    } else {
        ("", s)
    };
    let (sym, body) = if digits
        .chars()
        .next()
        .map(|c| !c.is_ascii_digit())
        .unwrap_or(false)
    {
        (digits.chars().next().unwrap().to_string(), &digits[1..])
    } else {
        (String::new(), digits)
    };
    let mut out = String::new();
    for (i, ch) in body.chars().enumerate() {
        if i > 0 && (body.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{}{}{}", sign, sym, out)
}

pub fn date_label(d: DateTime<Utc>) -> String {
    d.format("%B %-d, %Y").to_string()
}

pub fn portal_url(token: Uuid) -> String {
    format!("{}/s/{}", crate::invoices::service::PUBLIC_BASE_URL, token)
}

fn anchor_key(d: DateTime<Utc>) -> String {
    d.timestamp().to_string()
}

fn card_line(sub: &SubRow) -> String {
    match (
        sub.card_last4.as_deref(),
        sub.card_exp_month,
        sub.card_exp_year,
    ) {
        (Some(last4), Some(m), Some(y)) => {
            format!("card ending {} (expires {:02}/{:04})", last4, m, y)
        }
        (Some(last4), _, _) => format!("card ending {}", last4),
        _ => "the card we have on file".to_string(),
    }
}

fn card_expiry_end(month: i16, year: i16) -> Option<DateTime<Utc>> {
    if !(1..=12).contains(&month) || !(2000..=2100).contains(&year) {
        return None;
    }
    let start = NaiveDate::from_ymd_opt(year as i32, month as u32, 1)?;
    let end = start.checked_add_months(Months::new(1))? - Duration::days(1);
    let dt = end.and_hms_opt(23, 59, 59)?;
    Some(DateTime::<Utc>::from_naive_utc_and_offset(dt, Utc))
}

pub async fn load(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<SubRow, AppError> {
    sqlx::query_as::<_, SubRow>(concat!(
        "SELECT ",
        sub_cols!(),
        " FROM subscriptions WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::NotFound("That subscription was not found.".into()))
}

pub async fn load_by_id(db: &PgPool, id: Uuid) -> Result<SubRow, AppError> {
    sqlx::query_as::<_, SubRow>(concat!(
        "SELECT ",
        sub_cols!(),
        " FROM subscriptions WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::NotFound("That subscription was not found.".into()))
}

pub async fn load_by_token(db: &PgPool, token: Uuid) -> Result<Option<SubRow>, AppError> {
    sqlx::query_as::<_, SubRow>(concat!(
        "SELECT ",
        sub_cols!(),
        " FROM subscriptions WHERE portal_token = $1"
    ))
    .bind(token)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)
}

pub async fn contact_info(db: &PgPool, contact_id: Uuid) -> (String, Option<String>) {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT btrim(COALESCE(first_name, '') || ' ' || COALESCE(last_name, '')), email
           FROM contacts WHERE id = $1",
    )
    .bind(contact_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    match row {
        Some((name, email)) => (
            if name.trim().is_empty() {
                "there".to_string()
            } else {
                name
            },
            email.filter(|e| e.contains('@')),
        ),
        None => ("there".to_string(), None),
    }
}

pub async fn tenant_name(db: &PgPool, tenant: Uuid) -> String {
    sqlx::query_scalar::<_, String>("SELECT name FROM tenants WHERE id = $1")
        .bind(tenant)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "your account".to_string())
}

// ── The auto-renewal gate (David's Decision 4) ────────────────────────────────────────────────

/// Whether this workspace may run the auto-renewal machinery (reminders + charges) today.
/// A portfolio/owner workspace tests it; every other workspace waits for a recorded lawyer approval.
pub async fn auto_renew_allowed(db: &PgPool, tenant: Uuid) -> bool {
    let portfolio: Option<bool> =
        sqlx::query_scalar("SELECT is_portfolio FROM tenants WHERE id = $1")
            .bind(tenant)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
    if portfolio == Some(true) {
        return true;
    }
    let live: Option<bool> = sqlx::query_scalar(
        "SELECT (auto_renew_live AND lawyer_approved_at IS NOT NULL)
           FROM subscription_settings WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    live.unwrap_or(false)
}

pub async fn settings_json(db: &PgPool, tenant: Uuid) -> Value {
    let portfolio: bool =
        sqlx::query_scalar::<_, Option<bool>>("SELECT is_portfolio FROM tenants WHERE id = $1")
            .bind(tenant)
            .fetch_optional(db)
            .await
            .ok()
            .flatten()
            .flatten()
            .unwrap_or(false);
    let row: Option<(Option<DateTime<Utc>>, Option<String>, bool)> = sqlx::query_as(
        "SELECT lawyer_approved_at, lawyer_approved_by, auto_renew_live
           FROM subscription_settings WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let (approved_at, approved_by, live_flag) = match row {
        Some((a, b, l)) => (a, b, l),
        None => (None, None, false),
    };
    let allowed = portfolio || (live_flag && approved_at.is_some());
    let reason = if allowed {
        if portfolio {
            "This is the owner's own workspace, so auto-renewing subscriptions run here for testing until the renewal terms are confirmed.".to_string()
        } else {
            "The renewal terms are on record, so auto-renewal is live for customers.".to_string()
        }
    } else {
        "Auto-renewing subscriptions are not live for customers yet — the renewal notices, consent and cancellation wording are still being reviewed. Fixed-term (one payment) items can still be sold.".to_string()
    };
    json!({
        "auto_renew_allowed": allowed,
        "own_testing": portfolio,
        "lawyer_approved_at": approved_at,
        "lawyer_approved_by": approved_by,
        "auto_renew_live": live_flag,
        "reason": reason,
    })
}

// ── Location rules (only lawyer-approved rows count) ─────────────────────────────────────────

pub async fn monthly_required_for(db: &PgPool, sub: &SubRow) -> bool {
    if sub.monthly_reminder_requested {
        return true;
    }
    let loc: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT country, state FROM contacts WHERE id = $1")
            .bind(sub.contact_id)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
    let Some((country, state)) = loc else {
        return false;
    };
    let Some(country) = country.filter(|c| !c.trim().is_empty()) else {
        return false;
    };
    let state = state.unwrap_or_default();
    let rule: Option<bool> = sqlx::query_scalar(
        "SELECT monthly_reminder_required FROM renewal_location_rules
          WHERE lawyer_approved = true AND lawyer_approved_at IS NOT NULL
            AND (upper(country_code) = upper($1)
                 OR (upper($1) IN ('USA', 'UNITED STATES', 'UNITED STATES OF AMERICA') AND upper(country_code) = 'US'))
            AND (region_code = '' OR upper(region_code) = upper($2))
          ORDER BY (region_code <> '') DESC LIMIT 1",
    )
    .bind(country.trim())
    .bind(state.trim())
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    rule.unwrap_or(false)
}

// ── Reminder scheduling ──────────────────────────────────────────────────────────────────────

/// The reminders this record calls for right now: (kind, dedupe key, scheduled_for, anchor).
/// Notices whose date has already passed are NOT returned (they are skipped; the next one sends).
pub fn reminder_plan(
    sub: &SubRow,
    monthly_required: bool,
    now: DateTime<Utc>,
) -> Vec<(String, String, DateTime<Utc>, String)> {
    let mut out: Vec<(String, String, DateTime<Utc>, String)> = Vec::new();
    if !sub.auto_renew || !is_live(&sub.status) || sub.cancel_at_period_end {
        return out;
    }
    let end = sub.current_period_end;
    let end_anchor = anchor_key(end);
    let push = |out: &mut Vec<(String, String, DateTime<Utc>, String)>,
                kind: &str,
                at: DateTime<Utc>,
                anchor: &str| {
        if at > now {
            out.push((
                kind.to_string(),
                format!("{}:{}", kind, anchor),
                at,
                anchor.to_string(),
            ));
        }
    };
    match sub.interval.as_str() {
        "yearly" => {
            push(
                &mut out,
                "renewal_30d",
                end - Duration::days(30),
                &end_anchor,
            );
            push(&mut out, "renewal_7d", end - Duration::days(7), &end_anchor);
        }
        "monthly" => {
            if monthly_required || sub.monthly_reminder_requested {
                push(&mut out, "renewal_3d", end - Duration::days(3), &end_anchor);
            }
        }
        _ => {}
    }
    if let Some(te) = sub.trial_end {
        if sub.status == "trialing" && te > now {
            let a = anchor_key(te);
            push(&mut out, "trial_ending_3d", te - Duration::days(3), &a);
        }
    }
    if let (Some(next), Some(at)) = (sub.next_amount_cents, sub.price_change_at) {
        if at > now && next != sub.amount_cents {
            let a = anchor_key(at);
            push(&mut out, "price_increase_30d", at - Duration::days(30), &a);
        }
    }
    if let (Some(m), Some(y)) = (sub.card_exp_month, sub.card_exp_year) {
        if let Some(exp) = card_expiry_end(m, y) {
            if exp > now {
                let a = anchor_key(exp);
                push(&mut out, "card_expiring_30d", exp - Duration::days(30), &a);
                push(&mut out, "card_expiring_7d", exp - Duration::days(7), &a);
            }
        }
    }
    out
}

/// Recalculate a subscription's scheduled reminders from its record. Cancels scheduled ones that
/// no longer apply (renewal date moved, plan/price changed, canceled, paused), inserts the new
/// ones, and records a skipped row for a reminder whose date had already passed.
pub async fn schedule_notices(db: &PgPool, sub: &SubRow) -> Result<(), AppError> {
    let now = Utc::now();
    let monthly = if sub.interval == "monthly" {
        monthly_required_for(db, sub).await
    } else {
        false
    };
    let desired = reminder_plan(sub, monthly, now);
    let keys: Vec<String> = desired.iter().map(|(_, k, _, _)| k.clone()).collect();

    if desired.is_empty() {
        sqlx::query(
            "UPDATE subscription_notices
                SET status = 'cancelled', reason = COALESCE(reason, 'no longer applies'), updated_at = NOW()
              WHERE subscription_id = $1 AND status = 'scheduled'",
        )
        .bind(sub.id)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
        return Ok(());
    }

    sqlx::query(
        "UPDATE subscription_notices
            SET status = 'cancelled', reason = 'reminder replaced after the record changed', updated_at = NOW()
          WHERE subscription_id = $1 AND status = 'scheduled' AND NOT (dedupe_key = ANY($2))",
    )
    .bind(sub.id)
    .bind(&keys)
    .execute(db)
    .await
    .map_err(AppError::Database)?;

    for (kind, key, at, anchor) in desired {
        sqlx::query(
            "INSERT INTO subscription_notices (tenant_id, subscription_id, kind, dedupe_key, scheduled_for, anchor, status)
             VALUES ($1, $2, $3, $4, $5, $6, 'scheduled')
             ON CONFLICT (subscription_id, dedupe_key) DO UPDATE
                SET scheduled_for = EXCLUDED.scheduled_for,
                    status = CASE WHEN subscription_notices.status IN ('scheduled', 'cancelled')
                                  THEN 'scheduled' ELSE subscription_notices.status END,
                    reason = CASE WHEN subscription_notices.status = 'cancelled'
                                  THEN NULL ELSE subscription_notices.reason END,
                    updated_at = NOW()
              WHERE subscription_notices.status IN ('scheduled', 'cancelled')",
        )
        .bind(sub.tenant_id)
        .bind(sub.id)
        .bind(&kind)
        .bind(&key)
        .bind(at)
        .bind(&anchor)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
    }
    Ok(())
}

/// Record the reminders that were already past when the record was created: skipped, so the legal
/// record shows they were considered and the next one is what sends.
pub async fn record_passed_reminders(db: &PgPool, sub: &SubRow) -> Result<(), AppError> {
    let now = Utc::now();
    let monthly = if sub.interval == "monthly" {
        monthly_required_for(db, sub).await
    } else {
        false
    };
    if !sub.auto_renew || !is_live(&sub.status) || sub.cancel_at_period_end {
        return Ok(());
    }
    let end = sub.current_period_end;
    let end_anchor = anchor_key(end);
    let mut passed: Vec<(String, DateTime<Utc>, String)> = Vec::new();
    match sub.interval.as_str() {
        "yearly" => {
            for (k, d) in [("renewal_30d", 30), ("renewal_7d", 7)] {
                let at = end - Duration::days(d);
                if at <= now {
                    passed.push((k.to_string(), at, end_anchor.clone()));
                }
            }
        }
        "monthly" => {
            if monthly || sub.monthly_reminder_requested {
                let at = end - Duration::days(3);
                if at <= now {
                    passed.push(("renewal_3d".to_string(), at, end_anchor.clone()));
                }
            }
        }
        _ => {}
    }
    for (kind, at, anchor) in passed {
        let key = format!("{}:{}", kind, anchor);
        sqlx::query(
            "INSERT INTO subscription_notices (tenant_id, subscription_id, kind, dedupe_key, scheduled_for, anchor, status, reason)
             VALUES ($1, $2, $3, $4, $5, $6, 'skipped', 'its date had already passed when the subscription was recorded')
             ON CONFLICT (subscription_id, dedupe_key) DO NOTHING",
        )
        .bind(sub.tenant_id)
        .bind(sub.id)
        .bind(&kind)
        .bind(&key)
        .bind(at)
        .bind(&anchor)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
    }
    Ok(())
}

/// Cancel every scheduled reminder (subscription canceled or paused).
pub async fn cancel_scheduled_notices(
    db: &PgPool,
    sub_id: Uuid,
    reason: &str,
) -> Result<u64, AppError> {
    let r = sqlx::query(
        "UPDATE subscription_notices
            SET status = 'cancelled', reason = $2, updated_at = NOW()
          WHERE subscription_id = $1 AND status = 'scheduled'",
    )
    .bind(sub_id)
    .bind(reason)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    Ok(r.rows_affected())
}

// ── Composing a notice ───────────────────────────────────────────────────────────────────────

fn days_label(kind: &str) -> i64 {
    match kind {
        "renewal_30d" | "card_expiring_30d" | "price_increase_30d" => 30,
        "renewal_7d" | "card_expiring_7d" => 7,
        "renewal_3d" | "trial_ending_3d" => 3,
        _ => 0,
    }
}

pub fn compose_notice(
    kind: &str,
    sub: &SubRow,
    business: &str,
    failure_reason: Option<&str>,
) -> (String, String) {
    let link = portal_url(sub.portal_token);
    let cancel_link = format!("{}?action=cancel", link);
    let amount = money(sub.amount_cents, &sub.currency);
    let renewal = date_label(sub.current_period_end);
    let card = card_line(sub);
    match kind {
        "renewal_30d" | "renewal_7d" | "renewal_3d" => {
            let n = days_label(kind);
            (
                format!("Your {} renews in {} days", sub.product_name, n),
                format!(
                    "Hello,\n\nYour {} subscription with {} renews on {}.\n\nPlan: {}\nAmount: {}\nCard on file: {}\nRenewal date: {}\n\nYour card on file will be charged on the renewal date.\n\nTo cancel, open your subscription page: {}\nYou can also pause, change plan or update your card there.\n\n{}",
                    sub.product_name, business, renewal, sub.product_name, amount, card, renewal, cancel_link, business
                ),
            )
        }
        "trial_ending_3d" => {
            let first = sub
                .trial_end
                .map(date_label)
                .unwrap_or_else(|| renewal.clone());
            (
                format!("Your {} free trial ends in 3 days", sub.product_name),
                format!(
                    "Hello,\n\nYour free trial of {} with {} ends on {}. After that your card on file will be charged {} and the plan renews on {}.\n\nPlan: {}\nAmount: {}\nCard on file: {}\nFirst charge date: {}\n\nTo cancel, open your subscription page: {}\n\n{}",
                    sub.product_name, business, first, amount, renewal, sub.product_name, amount, card, first, cancel_link, business
                ),
            )
        }
        "price_increase_30d" => {
            let new_amt = sub
                .next_amount_cents
                .map(|c| money(c, &sub.currency))
                .unwrap_or_else(|| amount.clone());
            let when = sub
                .price_change_at
                .map(date_label)
                .unwrap_or_else(|| renewal.clone());
            (
                format!("Your {} price is changing", sub.product_name),
                format!(
                    "Hello,\n\nYour {} subscription with {} is changing price from {} to {} on {}. That is at least 30 days' notice.\n\nPlan: {}\nNew amount: {}\nEffective date: {}\nCard on file: {}\n\nTo cancel, open your subscription page: {}\n\n{}",
                    sub.product_name, business, amount, new_amt, when, sub.product_name, new_amt, when, card, cancel_link, business
                ),
            )
        }
        "card_expiring_30d" | "card_expiring_7d" => {
            let n = days_label(kind);
            let exp = match (sub.card_exp_month, sub.card_exp_year) {
                (Some(m), Some(y)) => format!("{:02}/{:04}", m, y),
                _ => "soon".to_string(),
            };
            (
                format!("Your card on file expires in {} days", n),
                format!(
                    "Hello,\n\nOur records show the card on your {} subscription with {} ({}) expires on {}. Update it so your next renewal on {} is not interrupted.\n\nUpdate your card: {}\n\n{}",
                    sub.product_name, business, card, exp, renewal, link, business
                ),
            )
        }
        "payment_received" => (
            format!("Payment received — {}", sub.product_name),
            format!(
                "Hello,\n\nWe received your payment for {} with {}.\n\nPlan: {}\nAmount: {}\nCard on file: {}\nNext renewal date: {}\n\nView your subscription: {}\n\nThank you.\n\n{}",
                sub.product_name, business, sub.product_name, amount, card, renewal, link, business
            ),
        ),
        "payment_recovered" => (
            format!("Thank you — your {} payment went through", sub.product_name),
            format!(
                "Hello,\n\nYour payment of {} for {} with {} went through and your subscription is active again.\n\nPlan: {}\nAmount: {}\nCard on file: {}\nNext renewal date: {}\n\nView your subscription: {}\n\n{}",
                amount, sub.product_name, business, sub.product_name, amount, card, renewal, link, business
            ),
        ),
        "payment_failed" => {
            let reason = failure_reason.unwrap_or("the card was declined");
            let retry_line = "We will retry the payment on days 1, 3, 5 and 7. If all four attempts fail, the subscription is paused and your data is kept.";
            (
                format!("Your {} payment did not go through", sub.product_name),
                format!(
                    "Hello,\n\nYour payment of {} for {} with {} did not go through ({}).\n\nPlan: {}\nAmount: {}\nCard on file: {}\n\nUpdate your card here: {}\n{}\n\n{}",
                    amount, sub.product_name, business, reason, sub.product_name, amount, card, link, retry_line, business
                ),
            )
        }
        "subscription_canceled" => (
            format!("Your {} subscription is canceled", sub.product_name),
            format!(
                "Hello,\n\nYour {} subscription with {} is canceled. {} Your data is kept.\n\nView your subscription: {}\n\n{}",
                sub.product_name,
                business,
                if let Some(end) = sub.ended_at {
                    format!("It ended on {}.", date_label(end))
                } else {
                    String::new()
                },
                link,
                business
            ),
        ),
        "subscription_started" => (
            format!("Your {} subscription is active", sub.product_name),
            format!(
                "Hello,\n\nYour {} subscription with {} is active.\n\nPlan: {}\nAmount: {}\nCard on file: {}\nRenewal date: {}\n\nView your subscription: {}\n\n{}",
                sub.product_name, business, sub.product_name, amount, card, renewal, link, business
            ),
        ),
        "subscription_renewed" => (
            format!("Your {} subscription renewed", sub.product_name),
            format!(
                "Hello,\n\nYour {} subscription with {} renewed.\n\nPlan: {}\nAmount: {}\nCard on file: {}\nNext renewal date: {}\n\nView your subscription: {}\n\n{}",
                sub.product_name, business, sub.product_name, amount, card, renewal, link, business
            ),
        ),
        _ => (
            format!("About your {} subscription", sub.product_name),
            format!("Hello,\n\nAn update about your {} subscription with {}.\n\n{}\n\n{}", sub.product_name, business, link, business),
        ),
    }
}

/// Draft a win-back message for a canceled subscription, based on the ONE reason given. Saved as a
/// DRAFT (never sent automatically) for 30-60 days later.
pub fn winback_draft(sub: &SubRow, business: &str, reason: Option<&str>) -> (String, String) {
    let how = match reason.unwrap_or("").trim() {
        "Too expensive" => "They said it was too expensive — lead with the cheaper plan or a pause.",
        "Not using it enough" => "They said they were not using it enough — offer to pause and come back when they are ready.",
        "Missing a feature" => "They said something was missing — name the help or the feature and ask what would bring them back.",
        "Switching to something else" => "They are trying something else — offer to help or to compare before they are gone.",
        _ => "Ask what would bring them back, and offer help or a pause.",
    };
    (
        format!("Draft: win-back for {}", sub.product_name),
        format!(
            "DRAFT win-back message (not sent), 45 days after the cancellation.\n\nCustomer: {}\nPlan they left: {} ({})\nReason they gave: {}\nWhat to say: {}\n\nSuggested note:\n\"Hi — we hope things are well. Your {} plan ended on {} and we kept your data. If it would help, we can restart it, switch you to a smaller plan, or answer anything that got in the way. Just reply.\"\n\n{}",
            sub.product_name,
            sub.product_name,
            money(sub.amount_cents, &sub.currency),
            reason.unwrap_or("(no reason given)"),
            how,
            sub.product_name,
            sub.ended_at.map(date_label).unwrap_or_else(|| "recently".to_string()),
            business
        ),
    )
}

/// The ONE matching save option for a cancellation reason: pause, downgrade, or help.
pub fn save_offer(reason: Option<&str>, sub: &SubRow) -> Value {
    match reason.unwrap_or("").trim() {
        "Too expensive" => json!({
            "kind": "downgrade",
            "title": "Switch to a smaller plan instead?",
            "body": format!("Keep your data and stay on {} — move to a cheaper plan from the button below, or keep canceling.", sub.product_name),
            "button": "See smaller plans"
        }),
        "Not using it enough" => json!({
            "kind": "pause",
            "title": "Pause instead of canceling?",
            "body": "Nothing is charged while paused, your data stays, and you can pick up where you left off whenever you're ready.",
            "button": "Pause my subscription"
        }),
        _ => json!({
            "kind": "help",
            "title": "Want us to help first?",
            "body": "Tell us what happened and the account owner will reach out. You can still cancel at any time.",
            "button": "Ask for help"
        }),
    }
}

// ── Creating the record automatically from a paid sale ──────────────────────────────────────

/// After an invoice is paid in full: if it sold a recurring item, create (or find) the ONE
/// subscription record, save the accepted terms, schedule the reminders and say so.
pub async fn on_invoice_paid(
    db: &PgPool,
    inv: &crate::invoices::service::InvoiceRow,
    payment: &crate::invoices::service::PaymentRow,
) -> Result<(), AppError> {
    if inv.status != "paid" {
        return Ok(());
    }
    // A payment made on the customer's own subscription page (update card / failed renewal) is
    // settled against the subscription it was raised for — never a second subscription.
    if handle_subscription_payment_invoice(db, inv, payment).await? {
        return Ok(());
    }
    ensure_from_invoice(db, inv, payment).await
}

async fn ensure_from_invoice(
    db: &PgPool,
    inv: &crate::invoices::service::InvoiceRow,
    payment: &crate::invoices::service::PaymentRow,
) -> Result<(), AppError> {
    let item: Option<(Option<Uuid>, String, Option<String>, String, i64, i64)> = sqlx::query_as(
        "SELECT i.product_id, p.name, p.sku, p.interval, i.line_total_cents, i.unit_price_cents
           FROM invoice_items i
           JOIN products p ON p.id = i.product_id AND p.tenant_id = i.tenant_id
          WHERE i.invoice_id = $1 AND i.tenant_id = $2
            AND p.interval <> 'one_off'
          ORDER BY i.position LIMIT 1",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some((product_id, product_name, sku, interval, line_total, unit_price)) = item else {
        return Ok(());
    };
    let amount = if line_total > 0 {
        line_total
    } else {
        unit_price
    };
    if amount <= 0 {
        return Ok(());
    }
    let external_ref = format!("invoice:{}", inv.id);
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM subscriptions
          WHERE tenant_id = $1 AND lower(source_app) = 'coreswift' AND lower(external_ref) = lower($2)",
    )
    .bind(inv.tenant_id)
    .bind(&external_ref)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    if existing.is_some() {
        return Ok(());
    }

    // The card the processor kept for this payment, when it kept one.
    let card: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i16>,
        Option<i16>,
    )> = sqlx::query_as(
        "SELECT provider, vault_id, card_last4, card_exp_month, card_exp_year
               FROM invoice_payments
              WHERE id = $1 AND tenant_id = $2",
    )
    .bind(payment.id)
    .bind(inv.tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let (provider, vault_id, last4, exp_m, exp_y) = match card {
        Some((p, v, l, m, y)) => (p, v, l, m, y),
        None => (None, None, None, None, None),
    };

    let now = Utc::now();
    let period_end = end_of_period(now, &interval);
    let terms_hash = hex::encode(Sha256::digest(TERMS_TEXT.as_bytes()));

    let sub_id: Uuid = sqlx::query_scalar(
        "INSERT INTO subscriptions
            (tenant_id, contact_id, product_id, product_name, sku, source_app, external_ref, interval,
             amount_cents, currency, status, started_at, last_cycle_at, current_period_start,
             current_period_end, payment_provider, vault_id, card_last4, card_exp_month, card_exp_year,
             terms_version, terms_accepted_at)
         VALUES ($1, $2, $3, $4, $5, 'coreswift', $6, $7, $8, $9, 'active', $10, $10, $10, $11,
                 $12, $13, $14, $15, $16, $17, $10)
         RETURNING id",
    )
    .bind(inv.tenant_id)
    .bind(inv.contact_id)
    .bind(product_id)
    .bind(&product_name)
    .bind(&sku)
    .bind(&external_ref)
    .bind(&interval)
    .bind(amount)
    .bind(&inv.currency)
    .bind(now)
    .bind(period_end)
    .bind(&provider)
    .bind(&vault_id)
    .bind(&last4)
    .bind(exp_m)
    .bind(exp_y)
    .bind(TERMS_VERSION)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;

    // The legal record: the terms in force when this buyer subscribed, verbatim + hash.
    let _ = sqlx::query(
        "INSERT INTO subscription_terms_acceptances
            (tenant_id, subscription_id, terms_version, terms_text, terms_hash, accepted_via)
         VALUES ($1, $2, $3, $4, $5, 'invoice')
         ON CONFLICT (subscription_id, terms_version) DO NOTHING",
    )
    .bind(inv.tenant_id)
    .bind(sub_id)
    .bind(TERMS_VERSION)
    .bind(TERMS_TEXT)
    .bind(&terms_hash)
    .execute(db)
    .await;

    let sub = load_by_id(db, sub_id).await?;
    let _ = record_passed_reminders(db, &sub).await;
    let _ = schedule_notices(db, &sub).await;
    let _ = queue_notice_now(db, &sub, "payment_received", None).await;
    crate::invoices::service::fire_trigger(
        db,
        inv.tenant_id,
        inv.contact_id,
        "SubscriptionStarted",
    )
    .await;
    Ok(())
}

/// Record an immediate notice (payment received / failed / recovered) and let the sender pick it
/// up in the same pass.
pub async fn queue_notice_now(
    db: &PgPool,
    sub: &SubRow,
    kind: &str,
    dedupe_suffix: Option<&str>,
) -> Result<(), AppError> {
    let key = match dedupe_suffix {
        Some(s) => format!("{}:{}", kind, s),
        None => format!("{}:{}", kind, anchor_key(sub.current_period_end)),
    };
    let now = Utc::now();
    sqlx::query(
        "INSERT INTO subscription_notices (tenant_id, subscription_id, kind, dedupe_key, scheduled_for, status)
         VALUES ($1, $2, $3, $4, $5, 'scheduled')
         ON CONFLICT (subscription_id, dedupe_key) DO NOTHING",
    )
    .bind(sub.tenant_id)
    .bind(sub.id)
    .bind(kind)
    .bind(&key)
    .bind(now)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    Ok(())
}

// ── The reminder sender ─────────────────────────────────────────────────────────────────────

/// Re-check the record immediately before sending: does this notice still apply?
async fn notice_still_applies(db: &PgPool, n: &NoticeRow) -> Result<Option<SubRow>, String> {
    let sub = match load_by_id(db, n.subscription_id).await {
        Ok(s) => s,
        Err(_) => return Err("the subscription no longer exists".to_string()),
    };
    if matches!(sub.status.as_str(), "canceled" | "cancelled" | "paused") {
        return Err(format!(
            "the subscription is {}",
            status_label(&sub.status).to_lowercase()
        ));
    }
    match n.kind.as_str() {
        "renewal_30d" | "renewal_7d" | "renewal_3d" => {
            if !sub.auto_renew || sub.cancel_at_period_end || !sub.reminders_enabled {
                return Err("the subscription no longer renews".to_string());
            }
            match n.anchor.as_deref() {
                Some(a) if a == anchor_key(sub.current_period_end) => Ok(Some(sub)),
                _ => {
                    let monthly = sub.interval == "monthly";
                    if monthly && !monthly_required_for(db, &sub).await {
                        return Err(
                            "the monthly renewal reminder does not apply to this customer"
                                .to_string(),
                        );
                    }
                    Err("the renewal date moved".to_string())
                }
            }
        }
        "trial_ending_3d" => match (sub.trial_end, n.anchor.as_deref()) {
            (Some(te), Some(a)) if sub.status == "trialing" && a == anchor_key(te) => Ok(Some(sub)),
            _ => Err("the trial has already ended or moved".to_string()),
        },
        "price_increase_30d" => match (
            sub.price_change_at,
            sub.next_amount_cents,
            n.anchor.as_deref(),
        ) {
            (Some(at), Some(next), Some(a)) if next != sub.amount_cents && a == anchor_key(at) => {
                Ok(Some(sub))
            }
            _ => Err("the price change no longer applies".to_string()),
        },
        "card_expiring_30d" | "card_expiring_7d" => match (sub.card_exp_month, sub.card_exp_year) {
            (Some(m), Some(y)) => match card_expiry_end(m, y) {
                Some(exp) if n.anchor.as_deref() == Some(anchor_key(exp).as_str()) => Ok(Some(sub)),
                _ => Err("the card on file changed".to_string()),
            },
            _ => Err("there is no card expiry on file".to_string()),
        },
        "payment_received"
        | "payment_failed"
        | "payment_recovered"
        | "subscription_started"
        | "subscription_renewed" => Ok(Some(sub)),
        _ => Ok(Some(sub)),
    }
}

/// Send every due reminder (service messages: nothing here checks the message cap or the sales
/// stop rules, and every message carries no sales offer). Returns the pass report.
pub async fn send_due_notices(
    db: &PgPool,
    only_tenant: Option<Uuid>,
) -> Result<JobReport, AppError> {
    let mut rep = JobReport::default();
    let due: Vec<NoticeRow> = sqlx::query_as(
        "SELECT id, tenant_id, subscription_id, kind, dedupe_key, scheduled_for, status, anchor,
                to_email, subject, body, sent_at, reason
           FROM subscription_notices
          WHERE status = 'scheduled' AND scheduled_for <= NOW()
            AND ($1::uuid IS NULL OR tenant_id = $1)
          ORDER BY scheduled_for
          LIMIT 500",
    )
    .bind(only_tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;

    for n in due {
        let sub = match notice_still_applies(db, &n).await {
            Ok(Some(s)) => s,
            Ok(None) => continue,
            Err(why) => {
                sqlx::query(
                    "UPDATE subscription_notices SET status = 'cancelled', reason = $2, updated_at = NOW()
                      WHERE id = $1 AND status = 'scheduled'",
                )
                .bind(n.id)
                .bind(&why)
                .execute(db)
                .await
                .map_err(AppError::Database)?;
                rep.notices_skipped += 1;
                continue;
            }
        };
        // Decision 4: outside the owner's own workspace, nothing is sent until the renewal terms
        // are confirmed — the reminder stays on record, skipped with the reason.
        if !auto_renew_allowed(db, sub.tenant_id).await {
            sqlx::query(
                "UPDATE subscription_notices SET status = 'skipped', reason = $2, updated_at = NOW()
                  WHERE id = $1 AND status = 'scheduled'",
            )
            .bind(n.id)
            .bind("auto-renewal is own-testing only until the renewal terms are confirmed")
            .execute(db)
            .await
            .map_err(AppError::Database)?;
            rep.notices_skipped += 1;
            continue;
        }
        let (_name, email) = contact_info(db, sub.contact_id).await;
        let Some(email) = email else {
            sqlx::query(
                "UPDATE subscription_notices SET status = 'skipped', reason = 'no email address on the contact', updated_at = NOW()
                  WHERE id = $1 AND status = 'scheduled'",
            )
            .bind(n.id)
            .execute(db)
            .await
            .map_err(AppError::Database)?;
            rep.notices_skipped += 1;
            continue;
        };
        let business = tenant_name(db, sub.tenant_id).await;
        let (subject, body) = if n.kind == "payment_failed" {
            let reason: Option<String> = sqlx::query_scalar(
                "SELECT failure_reason FROM subscription_charges
                  WHERE subscription_id = $1 AND status = 'failed'
                  ORDER BY attempted_at DESC NULLS LAST LIMIT 1",
            )
            .bind(sub.id)
            .fetch_optional(db)
            .await
            .ok()
            .flatten()
            .flatten();
            compose_notice(&n.kind, &sub, &business, reason.as_deref())
        } else {
            compose_notice(&n.kind, &sub, &business, None)
        };
        match crate::email::send_plain_email_tracked(db, sub.tenant_id, &email, &subject, &body)
            .await
        {
            Ok(outbound_id) => {
                sqlx::query(
                    "UPDATE subscription_notices
                        SET status = 'sent', to_email = $2, subject = $3, body = $4, sent_at = NOW(),
                            outbound_message_id = $5, reason = NULL, updated_at = NOW()
                      WHERE id = $1 AND status = 'scheduled'",
                )
                .bind(n.id)
                .bind(&email)
                .bind(&subject)
                .bind(&body)
                .bind(outbound_id)
                .execute(db)
                .await
                .map_err(AppError::Database)?;
                rep.notices_sent += 1;
                if matches!(n.kind.as_str(), "renewal_30d" | "renewal_7d" | "renewal_3d") {
                    crate::invoices::service::fire_trigger(
                        db,
                        sub.tenant_id,
                        sub.contact_id,
                        "SubscriptionRenewingSoon",
                    )
                    .await;
                }
            }
            Err(e) => {
                tracing::warn!(notice = %n.id, error = %e, "subscription notice could not be queued");
                sqlx::query(
                    "UPDATE subscription_notices SET status = 'failed', reason = $2, updated_at = NOW()
                      WHERE id = $1 AND status = 'scheduled'",
                )
                .bind(n.id)
                .bind(e.chars().take(300).collect::<String>())
                .execute(db)
                .await
                .map_err(AppError::Database)?;
                rep.notices_failed += 1;
            }
        }
    }
    Ok(rep)
}

// ── The renewal charge job ───────────────────────────────────────────────────────────────────

/// Does the processor's refusal mean \"never retry this card\"? The card rule: do not retry a charge
/// when the processor says not to.
pub fn hard_decline(message: &str) -> bool {
    let m = message.to_lowercase();
    const STOP: [&str; 12] = [
        "stolen",
        "lost card",
        "pick up card",
        "fraud",
        "do not honor",
        "do not retry",
        "invalid customer vault",
        "invalid card number",
        "closed account",
        "account closed",
        "cannot charge a card",
        "expired card",
    ];
    STOP.iter().any(|k| m.contains(k))
}

/// Run the renewal billing pass: end subscriptions whose cancel-at-period-end reached the period
/// end, then charge what is due (fresh renewals and due retries). One charge per renewal period.
pub async fn renewal_scan(db: &PgPool, only_tenant: Option<Uuid>) -> Result<JobReport, AppError> {
    let mut rep = JobReport::default();
    let now = Utc::now();

    // 1. Canceling subscriptions that have reached the end of the paid period: end now, no charge.
    let ending: Vec<SubRow> = {
        sqlx::query_as::<_, SubRow>(concat!(
            "SELECT ",
            sub_cols!(),
            " FROM subscriptions
              WHERE cancel_at_period_end = true AND status IN ('active', 'trialing', 'canceling', 'past_due')
                AND current_period_end <= $1
                AND ($2::uuid IS NULL OR tenant_id = $2)"
        ))
            .bind(now)
            .bind(only_tenant)
            .fetch_all(db)
            .await
            .map_err(AppError::Database)?
    };
    for sub in ending {
        finish_cancel(db, &sub, "cancelled at the end of the paid period").await?;
        rep.subscriptions_canceled += 1;
    }

    // 2. Fresh renewals due today.
    let due: Vec<SubRow> = {
        sqlx::query_as::<_, SubRow>(concat!(
            "SELECT ",
            sub_cols!(),
            " FROM subscriptions
              WHERE status IN ('active', 'trialing') AND auto_renew = true
                AND amount_cents > 0 AND vault_id IS NOT NULL AND vault_id <> ''
                AND current_period_end <= $1 AND cancel_at_period_end = false
                AND (trial_end IS NULL OR trial_end <= $1)
                AND ($2::uuid IS NULL OR tenant_id = $2)
              ORDER BY current_period_end
              LIMIT 200"
        ))
        .bind(now)
        .bind(only_tenant)
        .fetch_all(db)
        .await
        .map_err(AppError::Database)?
    };
    for sub in due {
        if !auto_renew_allowed(db, sub.tenant_id).await {
            continue;
        }
        let key = format!(
            "subscription:{}:period:{}",
            sub.id,
            anchor_key(sub.current_period_end)
        );
        let claimed: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO subscription_charges
                (tenant_id, subscription_id, period_start, period_end, amount_cents, currency,
                 attempt, status, scheduled_for, provider, idempotency_key)
             VALUES ($1, $2, $3, $4, $5, $6, 1, 'pending', NOW(), $7, $8)
             ON CONFLICT (idempotency_key) DO NOTHING
             RETURNING id",
        )
        .bind(sub.tenant_id)
        .bind(sub.id)
        .bind(sub.current_period_start)
        .bind(sub.current_period_end)
        .bind(sub.amount_cents)
        .bind(&sub.currency)
        .bind(sub.payment_provider.as_deref().unwrap_or("nmi"))
        .bind(&key)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?;
        let Some(charge_id) = claimed else {
            continue; // already attempted (or charged) for this period
        };
        attempt_charge(db, charge_id, &mut rep).await?;
    }

    // 3. Retries that are due.
    let retries: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM subscription_charges
          WHERE status = 'pending' AND attempt > 1 AND scheduled_for <= NOW()
            AND ($1::uuid IS NULL OR tenant_id = $1)
          ORDER BY scheduled_for
          LIMIT 200",
    )
    .bind(only_tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    for charge_id in retries {
        attempt_charge(db, charge_id, &mut rep).await?;
    }
    Ok(rep)
}

async fn load_charge(db: &PgPool, id: Uuid) -> Result<ChargeRow, AppError> {
    sqlx::query_as::<_, ChargeRow>(
        "SELECT id, tenant_id, subscription_id, period_start, period_end, amount_cents, currency,
                attempt, status, scheduled_for, idempotency_key, provider, failure_reason, recovered
           FROM subscription_charges WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::NotFound("That charge was not found.".into()))
}

async fn attempt_charge(db: &PgPool, charge_id: Uuid, rep: &mut JobReport) -> Result<(), AppError> {
    let charge = load_charge(db, charge_id).await?;
    if charge.status != "pending" {
        return Ok(());
    }
    let sub = match load_by_id(db, charge.subscription_id).await {
        Ok(s) => s,
        Err(_) => {
            mark_charge(
                &db,
                charge_id,
                "skipped",
                Some("the subscription no longer exists"),
                None,
            )
            .await?;
            return Ok(());
        }
    };
    // Check the record again immediately before charging.
    let skip_reason = if matches!(sub.status.as_str(), "canceled" | "cancelled" | "paused") {
        Some(format!(
            "the subscription is {}",
            status_label(&sub.status).to_lowercase()
        ))
    } else if sub.cancel_at_period_end || !sub.auto_renew {
        Some("the subscription will not renew".to_string())
    } else if anchor_key(sub.current_period_end) != anchor_key(charge.period_end) {
        Some("the renewal period already moved".to_string())
    } else if !auto_renew_allowed(db, sub.tenant_id).await {
        Some("auto-renewal is own-testing only until the renewal terms are confirmed".to_string())
    } else {
        None
    };
    if let Some(why) = skip_reason {
        mark_charge(&db, charge_id, "skipped", Some(&why), None).await?;
        return Ok(());
    }
    let Some(vault) = sub.vault_id.clone().filter(|v| !v.trim().is_empty()) else {
        mark_charge(
            &db,
            charge_id,
            "failed",
            Some("no saved card handle to charge"),
            Some(true),
        )
        .await?;
        rep.charges_failed += 1;
        after_failure(
            db,
            &sub,
            &charge,
            "no saved card handle to charge",
            true,
            rep,
        )
        .await?;
        return Ok(());
    };
    let provider = charge
        .provider
        .clone()
        .filter(|p| !p.trim().is_empty())
        .or_else(|| sub.payment_provider.clone())
        .unwrap_or_else(|| "nmi".to_string());

    let result = match crate::payment_processors::slots::load(db, sub.tenant_id, &provider).await {
        Ok(Some(slot)) => {
            let desc = format!(
                "{} renewal ({})",
                sub.product_name,
                date_label(charge.period_end)
            );
            crate::payment_processors::adapters::charge_stored(
                &slot,
                &vault,
                charge.amount_cents,
                &charge.currency,
                &desc,
                &charge.idempotency_key,
            )
            .await
        }
        Ok(None) => Err(AppError::ServiceUnavailable(format!(
            "The payment processor ({}) is not connected on this workspace.",
            provider
        ))),
        Err(e) => Err(AppError::Database(e)),
    };

    match result {
        Ok(txn) => {
            record_success(db, &sub, &charge, &txn, rep).await?;
        }
        Err(e) => {
            let msg = e.to_string();
            let retryable = !hard_decline(&msg);
            mark_charge(db, charge_id, "failed", Some(&msg), Some(retryable)).await?;
            rep.charges_failed += 1;
            after_failure(db, &sub, &charge, &msg, retryable, rep).await?;
        }
    }
    Ok(())
}

async fn mark_charge(
    db: &PgPool,
    charge_id: Uuid,
    status: &str,
    reason: Option<&str>,
    retryable: Option<bool>,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE subscription_charges
            SET status = $2, failure_reason = $3, retryable = $4, attempted_at = NOW(), updated_at = NOW()
          WHERE id = $1",
    )
    .bind(charge_id)
    .bind(status)
    .bind(reason)
    .bind(retryable)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    Ok(())
}

async fn record_success(
    db: &PgPool,
    sub: &SubRow,
    charge: &ChargeRow,
    txn: &str,
    rep: &mut JobReport,
) -> Result<(), AppError> {
    let recovered = sub.past_due_since.is_some() || charge.attempt > 1;
    let purchase_id: Uuid = sqlx::query_scalar(
        "INSERT INTO purchases
            (tenant_id, contact_id, product_id, product_name, amount_cents, currency, status, interval,
             source, external_ref, paid_at, note, subscription_id, period_start, period_end)
         VALUES ($1, $2, $3, $4, $5, $6, 'paid', $7, 'subscription', $8, NOW(),
                 'Subscription renewal charge', $9, $10, $11)
         ON CONFLICT (tenant_id, source, external_ref) WHERE external_ref IS NOT NULL
         DO UPDATE SET amount_cents = EXCLUDED.amount_cents, status = 'paid',
                       paid_at = COALESCE(purchases.paid_at, NOW()), updated_at = NOW()
         RETURNING id",
    )
    .bind(sub.tenant_id)
    .bind(sub.contact_id)
    .bind(sub.product_id)
    .bind(&sub.product_name)
    .bind(charge.amount_cents)
    .bind(&charge.currency)
    .bind(&sub.interval)
    .bind(charge.id.to_string())
    .bind(sub.id)
    .bind(charge.period_start)
    .bind(charge.period_end)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)?;

    sqlx::query(
        "UPDATE subscription_charges
            SET status = 'succeeded', provider_txn_id = $2, attempted_at = NOW(), failure_reason = NULL,
                purchase_id = $3, recovered = $4, updated_at = NOW()
          WHERE id = $1",
    )
    .bind(charge.id)
    .bind(txn)
    .bind(purchase_id)
    .bind(recovered)
    .execute(db)
    .await
    .map_err(AppError::Database)?;

    // Any other pending attempt for this period is settled by this one.
    sqlx::query(
        "UPDATE subscription_charges
            SET status = 'skipped', failure_reason = 'already paid for this period', updated_at = NOW()
          WHERE subscription_id = $1 AND period_end = $2 AND status = 'pending' AND id <> $3",
    )
    .bind(sub.id)
    .bind(charge.period_end)
    .bind(charge.id)
    .execute(db)
    .await
    .map_err(AppError::Database)?;

    // Advance the period; a price change already effective on the new period becomes the price.
    let new_start = charge.period_end;
    let new_end = end_of_period(new_start, &sub.interval);
    let mut new_amount = sub.amount_cents;
    let mut next_amount = sub.next_amount_cents;
    let mut price_change_at = sub.price_change_at;
    if let (Some(next), Some(at)) = (sub.next_amount_cents, sub.price_change_at) {
        if at <= new_start {
            new_amount = next;
            next_amount = None;
            price_change_at = None;
        }
    }
    sqlx::query(
        "UPDATE subscriptions
            SET status = 'active', current_period_start = $2, current_period_end = $3,
                last_cycle_at = NOW(), past_due_since = NULL, amount_cents = $4,
                next_amount_cents = $5, price_change_at = $6, updated_at = NOW()
          WHERE id = $1",
    )
    .bind(sub.id)
    .bind(new_start)
    .bind(new_end)
    .bind(new_amount)
    .bind(next_amount)
    .bind(price_change_at)
    .execute(db)
    .await
    .map_err(AppError::Database)?;

    let fresh = load_by_id(db, sub.id).await?;
    let _ = schedule_notices(db, &fresh).await;
    let kind = if recovered {
        "payment_recovered"
    } else {
        "subscription_renewed"
    };
    let _ = queue_notice_now(db, &fresh, kind, Some(&anchor_key(charge.period_end))).await;
    if recovered {
        let _ = queue_notice_now(
            db,
            &fresh,
            "payment_received",
            Some(&anchor_key(charge.period_end)),
        )
        .await;
    }
    crate::invoices::service::fire_trigger(
        db,
        fresh.tenant_id,
        fresh.contact_id,
        "SubscriptionRenewed",
    )
    .await;
    rep.charges_succeeded += 1;
    Ok(())
}

async fn after_failure(
    db: &PgPool,
    sub: &SubRow,
    charge: &ChargeRow,
    reason: &str,
    retryable: bool,
    rep: &mut JobReport,
) -> Result<(), AppError> {
    let now = Utc::now();
    let attempt = charge.attempt.max(1);
    // Days 1, 3, 5 and 7 after the first failure: +1, then +2, +2, +2 days.
    let gap_days: i64 = if attempt <= 1 { 1 } else { 2 };
    let schedule_next = retryable && attempt < 5;

    if schedule_next {
        let next_at = now + Duration::days(gap_days);
        let key = format!(
            "subscription:{}:period:{}:retry:{}",
            sub.id,
            anchor_key(charge.period_end),
            attempt + 1
        );
        let _ = sqlx::query(
            "INSERT INTO subscription_charges
                (tenant_id, subscription_id, period_start, period_end, amount_cents, currency,
                 attempt, status, scheduled_for, provider, idempotency_key)
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'pending', $8, $9, $10)
             ON CONFLICT (idempotency_key) DO NOTHING",
        )
        .bind(sub.tenant_id)
        .bind(sub.id)
        .bind(charge.period_start)
        .bind(charge.period_end)
        .bind(charge.amount_cents)
        .bind(&charge.currency)
        .bind(attempt + 1)
        .bind(next_at)
        .bind(charge.provider.as_deref().unwrap_or("nmi"))
        .bind(&key)
        .execute(db)
        .await;
        sqlx::query(
            "UPDATE subscriptions SET status = 'past_due', past_due_since = COALESCE(past_due_since, NOW()), updated_at = NOW()
              WHERE id = $1 AND status <> 'canceled' AND status <> 'cancelled' AND status <> 'paused'",
        )
        .bind(sub.id)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
        if sub.past_due_since.is_none() {
            crate::invoices::service::fire_trigger(
                db,
                sub.tenant_id,
                sub.contact_id,
                "SubscriptionPastDue",
            )
            .await;
        }
    } else {
        // Either the processor said not to retry, or every retry failed: PAUSE, keep the data.
        let pause_reason = if retryable {
            "Payment failed after retries on days 1, 3, 5 and 7 — the card needs updating."
        } else {
            "The payment processor declined the card and asked us not to retry — the card needs updating."
        };
        sqlx::query(
            "UPDATE subscriptions SET status = 'paused', paused_at = NOW(), pause_reason = $2, updated_at = NOW()
              WHERE id = $1 AND status NOT IN ('canceled', 'cancelled')",
        )
        .bind(sub.id)
        .bind(pause_reason)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
        let _ = cancel_scheduled_notices(db, sub.id, "the subscription is paused").await;
        // Any other pending retry for this subscription is moot now.
        let _ = sqlx::query(
            "UPDATE subscription_charges SET status = 'skipped', failure_reason = 'the subscription is paused', updated_at = NOW()
              WHERE subscription_id = $1 AND status = 'pending'",
        )
        .bind(sub.id)
        .execute(db)
        .await;
        rep.subscriptions_paused += 1;
    }

    let fresh = match load_by_id(db, sub.id).await {
        Ok(f) => f,
        Err(_) => sub.clone(),
    };
    let _ = queue_notice_now(
        db,
        &fresh,
        "payment_failed",
        Some(&anchor_key(charge.period_end)),
    )
    .await;
    crate::invoices::service::fire_trigger(
        db,
        fresh.tenant_id,
        fresh.contact_id,
        "SubscriptionPaymentFailed",
    )
    .await;
    let _ = reason;
    Ok(())
}

// ── Cancel / pause / resume / cancel-immediately ─────────────────────────────────────────────

/// The end-of-period cancellation: status Canceled, reminders gone, win-back draft saved.
pub async fn finish_cancel(db: &PgPool, sub: &SubRow, end_reason: &str) -> Result<(), AppError> {
    let now = Utc::now();
    sqlx::query(
        "UPDATE subscriptions
            SET status = 'canceled', cancel_at_period_end = true, ended_at = COALESCE(ended_at, $2),
                end_reason = $3, updated_at = NOW()
          WHERE id = $1",
    )
    .bind(sub.id)
    .bind(now)
    .bind(end_reason)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    let _ = cancel_scheduled_notices(db, sub.id, "the subscription was canceled").await;
    let _ = sqlx::query(
        "UPDATE subscription_charges SET status = 'skipped', failure_reason = 'the subscription was canceled', updated_at = NOW()
          WHERE subscription_id = $1 AND status = 'pending'",
    )
    .bind(sub.id)
    .execute(db)
    .await;
    let fresh = load_by_id(db, sub.id).await.unwrap_or_else(|_| sub.clone());
    let business = tenant_name(db, fresh.tenant_id).await;
    // The win-back draft: 30-60 days out (45), DRAFT until the owner turns it on.
    let (subject, body) = winback_draft(&fresh, &business, fresh.cancel_reason.as_deref());
    let _ = sqlx::query(
        "INSERT INTO subscription_notices
            (tenant_id, subscription_id, kind, dedupe_key, scheduled_for, status, subject, body, anchor)
         VALUES ($1, $2, 'winback_draft', $3, $4, 'draft', $5, $6, $7)
         ON CONFLICT (subscription_id, dedupe_key) DO NOTHING",
    )
    .bind(fresh.tenant_id)
    .bind(fresh.id)
    .bind(format!("winback:{}", fresh.id))
    .bind(now + Duration::days(45))
    .bind(&subject)
    .bind(&body)
    .bind(anchor_key(now))
    .execute(db)
    .await;
    let _ = queue_notice_now(db, &fresh, "subscription_canceled", Some(&anchor_key(now))).await;
    crate::invoices::service::fire_trigger(
        db,
        fresh.tenant_id,
        fresh.contact_id,
        "SubscriptionCanceled",
    )
    .await;
    Ok(())
}

/// The customer (or the owner) cancels. `immediate` ends it now; otherwise it takes effect at the
/// end of the paid period (status Caneling, no further charge, reminders gone).
pub async fn cancel(
    db: &PgPool,
    sub: &SubRow,
    reason: Option<&str>,
    immediate: bool,
) -> Result<SubRow, AppError> {
    if matches!(sub.status.as_str(), "canceled" | "cancelled") {
        return Err(AppError::Conflict(
            "This subscription is already canceled.".into(),
        ));
    }
    if immediate {
        sqlx::query(
            "UPDATE subscriptions
                SET cancel_reason = COALESCE($2, cancel_reason), cancel_requested_at = NOW(),
                    cancel_at_period_end = true, updated_at = NOW()
              WHERE id = $1",
        )
        .bind(sub.id)
        .bind(reason)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
        let fresh = load_by_id(db, sub.id).await?;
        finish_cancel(db, &fresh, "cancelled immediately by the customer").await?;
        return load_by_id(db, sub.id).await;
    }
    sqlx::query(
        "UPDATE subscriptions
            SET status = 'canceling', cancel_at_period_end = true,
                cancel_reason = COALESCE($2, cancel_reason), cancel_requested_at = NOW(), updated_at = NOW()
          WHERE id = $1",
    )
    .bind(sub.id)
    .bind(reason)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    let _ =
        cancel_scheduled_notices(db, sub.id, "the subscription is canceling at period end").await;
    let _ = sqlx::query(
        "UPDATE subscription_charges SET status = 'skipped', failure_reason = 'the subscription is canceling', updated_at = NOW()
          WHERE subscription_id = $1 AND status = 'pending'",
    )
    .bind(sub.id)
    .execute(db)
    .await;
    load_by_id(db, sub.id).await
}

pub async fn pause(db: &PgPool, sub: &SubRow, reason: Option<&str>) -> Result<SubRow, AppError> {
    if matches!(sub.status.as_str(), "canceled" | "cancelled") {
        return Err(AppError::Conflict(
            "This subscription is canceled, so it cannot be paused.".into(),
        ));
    }
    if sub.status == "paused" {
        return load_by_id(db, sub.id).await;
    }
    sqlx::query(
        "UPDATE subscriptions SET status = 'paused', paused_at = NOW(), pause_reason = $2, updated_at = NOW()
          WHERE id = $1",
    )
    .bind(sub.id)
    .bind(reason.unwrap_or("Paused by the customer"))
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    let _ = cancel_scheduled_notices(db, sub.id, "the subscription is paused").await;
    let _ = sqlx::query(
        "UPDATE subscription_charges SET status = 'skipped', failure_reason = 'the subscription is paused', updated_at = NOW()
          WHERE subscription_id = $1 AND status = 'pending'",
    )
    .bind(sub.id)
    .execute(db)
    .await;
    load_by_id(db, sub.id).await
}

pub async fn resume(db: &PgPool, sub: &SubRow) -> Result<SubRow, AppError> {
    if matches!(sub.status.as_str(), "canceled" | "cancelled") {
        return Err(AppError::Conflict(
            "This subscription is canceled. Buy the plan again to restart it.".into(),
        ));
    }
    sqlx::query(
        "UPDATE subscriptions
            SET status = 'active', paused_at = NULL, pause_reason = NULL, past_due_since = NULL,
                cancel_at_period_end = false, cancel_requested_at = NULL, updated_at = NOW()
          WHERE id = $1",
    )
    .bind(sub.id)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    let fresh = load_by_id(db, sub.id).await?;
    let _ = schedule_notices(db, &fresh).await;
    Ok(fresh)
}

/// Move the renewal date (and so the reminders): the old scheduled reminders are replaced by the
/// new dates, and a reminder whose date has already passed for the new date is recorded as skipped.
pub async fn set_renewal_date(
    db: &PgPool,
    sub: &SubRow,
    new_date: DateTime<Utc>,
) -> Result<SubRow, AppError> {
    if matches!(sub.status.as_str(), "canceled" | "cancelled") {
        return Err(AppError::Conflict(
            "This subscription is canceled, so its renewal date cannot move.".into(),
        ));
    }
    if new_date <= Utc::now() {
        return Err(AppError::Validation(
            "Pick a renewal date in the future.".into(),
        ));
    }
    sqlx::query(
        "UPDATE subscriptions SET current_period_end = $2, updated_at = NOW() WHERE id = $1",
    )
    .bind(sub.id)
    .bind(new_date)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    let fresh = load_by_id(db, sub.id).await?;
    schedule_notices(db, &fresh).await?;
    let _ = record_passed_reminders(db, &fresh).await;
    Ok(fresh)
}

/// Schedule a price change at least 30 days out (the price-increase reminder is scheduled from it).
pub async fn schedule_price_change(
    db: &PgPool,
    sub: &SubRow,
    new_amount_cents: i64,
    effective_at: DateTime<Utc>,
) -> Result<SubRow, AppError> {
    if new_amount_cents <= 0 {
        return Err(AppError::Validation(
            "The new price must be more than zero. To end the plan, cancel the subscription."
                .into(),
        ));
    }
    let now = Utc::now();
    if effective_at <= now {
        return Err(AppError::Validation(
            "Pick a date in the future. A price increase needs at least 30 days' notice.".into(),
        ));
    }
    if effective_at < now + Duration::days(30) {
        return Err(AppError::Validation(
            "A price increase needs at least 30 days' notice — choose a date 30 or more days from today."
                .into(),
        ));
    }
    if matches!(sub.status.as_str(), "canceled" | "cancelled") {
        return Err(AppError::Conflict(
            "This subscription is canceled, so its price cannot change.".into(),
        ));
    }
    sqlx::query(
        "UPDATE subscriptions SET next_amount_cents = $2, price_change_at = $3, updated_at = NOW()
          WHERE id = $1",
    )
    .bind(sub.id)
    .bind(new_amount_cents)
    .bind(effective_at)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    let fresh = load_by_id(db, sub.id).await?;
    schedule_notices(db, &fresh).await?;
    Ok(fresh)
}

// ── The customer page's update-card / pay invoice ────────────────────────────────────────────

/// True when the processor kept a card for the payment that paid this invoice (so a renewal can
/// charge it) — or when the invoice was raised by the customer's own subscription page.
pub async fn invoice_wants_card(db: &PgPool, tenant: Uuid, invoice_id: Uuid) -> bool {
    let request: Option<Uuid> = sqlx::query_scalar(
        "SELECT invoice_id FROM subscription_payment_requests WHERE invoice_id = $1 AND tenant_id = $2",
    )
    .bind(invoice_id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if request.is_some() {
        return true;
    }
    let recurring: Option<i64> = sqlx::query_scalar(
        "SELECT COUNT(*) FROM invoice_items i
           JOIN products p ON p.id = i.product_id AND p.tenant_id = i.tenant_id
          WHERE i.invoice_id = $1 AND i.tenant_id = $2 AND p.interval <> 'one_off'",
    )
    .bind(invoice_id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    recurring.unwrap_or(0) > 0
}

/// Create (or reuse) the one invoice that lets the customer update their card and pay the next
/// period on the processor's own page. Returns the invoice's public page URL.
pub async fn create_update_card_invoice(db: &PgPool, sub: &SubRow) -> Result<String, AppError> {
    if matches!(sub.status.as_str(), "canceled" | "cancelled") {
        return Err(AppError::Conflict(
            "This subscription is canceled. Buy the plan again to restart it.".into(),
        ));
    }
    // Reuse an open request's invoice so a double press never raises two invoices.
    let open: Option<(String,)> = sqlx::query_as(
        "SELECT i.public_code
           FROM subscription_payment_requests r
           JOIN invoices i ON i.id = r.invoice_id AND i.tenant_id = r.tenant_id
          WHERE r.subscription_id = $1 AND r.tenant_id = $2 AND r.resolved_at IS NULL
            AND i.status IN ('draft', 'sent', 'viewed')
          ORDER BY r.created_at DESC LIMIT 1",
    )
    .bind(sub.id)
    .bind(sub.tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    if let Some((code,)) = open {
        return Ok(format!(
            "{}/i/{}",
            crate::invoices::service::PUBLIC_BASE_URL,
            code
        ));
    }
    // Charge today's price, unless a scheduled price change is already effective.
    let amount = match (sub.next_amount_cents, sub.price_change_at) {
        (Some(next), Some(at)) if at <= Utc::now() => next,
        _ => sub.amount_cents,
    };
    if amount <= 0 {
        return Err(AppError::Conflict(
            "This subscription has no amount to charge — there is nothing to pay.".into(),
        ));
    }
    let input = crate::invoices::service::InvoiceInput {
        contact_id: Some(sub.contact_id),
        deal_id: None,
        notes: Some(format!(
            "Subscription renewal — {} ({})",
            sub.product_name,
            date_label(sub.current_period_end)
        )),
        terms: Some(TERMS_TEXT.to_string()),
        currency: Some(sub.currency.clone()),
        discount_cents: None,
        tax_rate_percent: None,
        deposit_cents: None,
        deposit_percent: None,
        due_date: None,
        due_in_days: Some(7),
        items: Some(vec![crate::invoices::service::ItemInput {
            product_id: sub.product_id,
            name: Some(format!(
                "{} — renewal through {}",
                sub.product_name,
                date_label(sub.current_period_end)
            )),
            description: None,
            quantity: None,
            unit_price_cents: Some(amount),
        }]),
        coupon_code: None,
    };
    let inv = crate::invoices::service::create_invoice(db, sub.tenant_id, None, input).await?;
    sqlx::query(
        "INSERT INTO subscription_payment_requests
            (invoice_id, tenant_id, subscription_id, kind, period_start, period_end)
         VALUES ($1, $2, $3, 'update_card', $4, $5)",
    )
    .bind(inv.id)
    .bind(sub.tenant_id)
    .bind(sub.id)
    .bind(sub.current_period_start)
    .bind(sub.current_period_end)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    let sent = crate::invoices::service::send_invoice(db, sub.tenant_id, inv.id).await?;
    Ok(crate::invoices::service::public_url(&sent))
}

/// A subscription invoice was paid: swap the card, settle the pending renewal, advance the period.
/// Returns true when this invoice belonged to a subscription request (so no new record is made).
async fn handle_subscription_payment_invoice(
    db: &PgPool,
    inv: &crate::invoices::service::InvoiceRow,
    payment: &crate::invoices::service::PaymentRow,
) -> Result<bool, AppError> {
    let req: Option<(
        Uuid,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
    )> = sqlx::query_as(
        "SELECT subscription_id, period_start, period_end, resolved_at
               FROM subscription_payment_requests
              WHERE invoice_id = $1 AND tenant_id = $2",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some((sub_id, _p_start, p_end, resolved_at)) = req else {
        return Ok(false);
    };
    if resolved_at.is_some() {
        return Ok(true);
    }
    let sub = match load_by_id(db, sub_id).await {
        Ok(s) => s,
        Err(_) => return Ok(true),
    };
    let was_past_due = sub.past_due_since.is_some();

    // The card the processor just kept for this payment becomes the card on the subscription.
    let card: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i16>,
        Option<i16>,
    )> = sqlx::query_as(
        "SELECT provider, vault_id, card_last4, card_exp_month, card_exp_year
               FROM invoice_payments WHERE id = $1 AND tenant_id = $2",
    )
    .bind(payment.id)
    .bind(inv.tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let (provider, vault, last4, exp_m, exp_y) = match card {
        Some((p, v, l, m, y)) => (p, v, l, m, y),
        None => (None, None, None, None, None),
    };

    // The invoice's own purchase row carries this money — attach it to the subscription & period.
    let purchase_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM purchases WHERE tenant_id = $1 AND source = 'invoice' AND external_ref = $2",
    )
    .bind(inv.tenant_id)
    .bind(inv.id.to_string())
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;

    let period_end = p_end.unwrap_or(sub.current_period_end);
    // Was this payment for the period that is now due?
    let settles_current = anchor_key(period_end) == anchor_key(sub.current_period_end);

    if let Some(pid) = purchase_id {
        let _ = sqlx::query(
            "UPDATE purchases
                SET subscription_id = $2, period_start = $3, period_end = $4,
                    interval = $5, updated_at = NOW()
              WHERE id = $1",
        )
        .bind(pid)
        .bind(sub.id)
        .bind(sub.current_period_start)
        .bind(period_end)
        .bind(&sub.interval)
        .execute(db)
        .await;
    }

    // Settle any pending renewal attempts for this subscription.
    sqlx::query(
        "UPDATE subscription_charges SET status = 'skipped', failure_reason = 'paid by the customer on the update-card page', updated_at = NOW()
          WHERE subscription_id = $1 AND status = 'pending'",
    )
    .bind(sub.id)
    .execute(db)
    .await
    .map_err(AppError::Database)?;

    if settles_current {
        // Record the settled charge for this period (external = paid by invoice, not charged by us).
        let key = format!(
            "subscription:{}:period:{}:external",
            sub.id,
            anchor_key(period_end)
        );
        let _ = sqlx::query(
            "INSERT INTO subscription_charges
                (tenant_id, subscription_id, period_start, period_end, amount_cents, currency, attempt,
                 status, scheduled_for, attempted_at, provider, provider_txn_id, idempotency_key,
                 purchase_id, recovered)
             VALUES ($1, $2, $3, $4, $5, $6, 0, 'succeeded', NOW(), NOW(), $7, $8, $9, $10, $11)
             ON CONFLICT (idempotency_key) DO NOTHING",
        )
        .bind(sub.tenant_id)
        .bind(sub.id)
        .bind(sub.current_period_start)
        .bind(period_end)
        .bind(inv.total_cents.max(sub.amount_cents))
        .bind(&sub.currency)
        .bind(&provider)
        .bind(payment.provider_txn_id.as_deref())
        .bind(&key)
        .bind(purchase_id)
        .bind(was_past_due)
        .execute(db)
        .await;

        let new_start = period_end;
        let new_end = end_of_period(new_start, &sub.interval);
        let mut new_amount = sub.amount_cents;
        let mut next_amount = sub.next_amount_cents;
        let mut price_change_at = sub.price_change_at;
        if let (Some(next), Some(at)) = (sub.next_amount_cents, sub.price_change_at) {
            if at <= new_start {
                new_amount = next;
                next_amount = None;
                price_change_at = None;
            }
        }
        sqlx::query(
            "UPDATE subscriptions
                SET status = CASE WHEN cancel_at_period_end THEN 'canceling' ELSE 'active' END,
                    current_period_start = $2, current_period_end = $3, last_cycle_at = NOW(),
                    past_due_since = NULL, paused_at = NULL, pause_reason = NULL,
                    amount_cents = $4, next_amount_cents = $5, price_change_at = $6,
                    payment_provider = COALESCE($7, payment_provider),
                    vault_id = COALESCE($8, vault_id),
                    card_last4 = COALESCE($9, card_last4),
                    card_exp_month = COALESCE($10, card_exp_month),
                    card_exp_year = COALESCE($11, card_exp_year),
                    updated_at = NOW()
              WHERE id = $1",
        )
        .bind(sub.id)
        .bind(new_start)
        .bind(new_end)
        .bind(new_amount)
        .bind(next_amount)
        .bind(price_change_at)
        .bind(&provider)
        .bind(&vault)
        .bind(&last4)
        .bind(exp_m)
        .bind(exp_y)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
    } else {
        // A payment toward a different (earlier/later) period only swaps the card.
        sqlx::query(
            "UPDATE subscriptions
                SET payment_provider = COALESCE($2, payment_provider),
                    vault_id = COALESCE($3, vault_id),
                    card_last4 = COALESCE($4, card_last4),
                    card_exp_month = COALESCE($5, card_exp_month),
                    card_exp_year = COALESCE($6, card_exp_year),
                    updated_at = NOW()
              WHERE id = $1",
        )
        .bind(sub.id)
        .bind(&provider)
        .bind(&vault)
        .bind(&last4)
        .bind(exp_m)
        .bind(exp_y)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
    }

    sqlx::query(
        "UPDATE subscription_payment_requests SET resolved_at = NOW() WHERE invoice_id = $1 AND tenant_id = $2",
    )
    .bind(inv.id)
    .bind(inv.tenant_id)
    .execute(db)
    .await
    .map_err(AppError::Database)?;

    let fresh = load_by_id(db, sub.id).await?;
    if settles_current && is_live(&fresh.status) {
        let _ = schedule_notices(db, &fresh).await;
        if was_past_due {
            let _ = queue_notice_now(
                db,
                &fresh,
                "payment_recovered",
                Some(&anchor_key(period_end)),
            )
            .await;
        }
        crate::invoices::service::fire_trigger(
            db,
            fresh.tenant_id,
            fresh.contact_id,
            "SubscriptionRenewed",
        )
        .await;
    }
    Ok(true)
}

// ── The report ───────────────────────────────────────────────────────────────────────────────

/// Monthly recurring revenue in cents: each live subscription's amount normalised to a month.
pub fn mrr_cents(subs: &[SubRow]) -> i64 {
    let mut total = 0i64;
    for s in subs {
        if !matches!(s.status.as_str(), "active" | "trialing" | "past_due")
            || s.cancel_at_period_end
        {
            continue;
        }
        if !s.auto_renew {
            continue;
        }
        total += match s.interval.as_str() {
            "yearly" => (s.amount_cents as f64 / 12.0).round() as i64,
            "quarterly" => (s.amount_cents as f64 / 3.0).round() as i64,
            "weekly" => (s.amount_cents as f64 * 52.0 / 12.0).round() as i64,
            _ => s.amount_cents,
        };
    }
    total
}

pub async fn report(db: &PgPool, tenant: Uuid) -> Result<Value, AppError> {
    let subs: Vec<SubRow> = sqlx::query_as::<_, SubRow>(concat!(
        "SELECT ",
        sub_cols!(),
        " FROM subscriptions WHERE tenant_id = $1"
    ))
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let now = Utc::now();
    let month_start = now - Duration::days(30);
    let count = |s: &SubRow, st: &str| s.status == st;
    let active = subs
        .iter()
        .filter(|s| matches!(s.status.as_str(), "active" | "trialing"))
        .count();
    let trialing = subs.iter().filter(|s| count(s, "trialing")).count();
    let past_due = subs.iter().filter(|s| count(s, "past_due")).count();
    let paused = subs.iter().filter(|s| count(s, "paused")).count();
    let canceling = subs.iter().filter(|s| count(s, "canceling")).count();
    let new_30d = subs.iter().filter(|s| s.started_at >= month_start).count();
    let canceled_30d = subs
        .iter()
        .filter(|s| {
            matches!(s.status.as_str(), "canceled" | "cancelled")
                && s.ended_at.map(|e| e >= month_start).unwrap_or(false)
        })
        .count();
    let recovered: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscription_charges
          WHERE tenant_id = $1 AND recovered = true AND status = 'succeeded' AND attempted_at >= $2",
    )
    .bind(tenant)
    .bind(month_start)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .unwrap_or(0);
    let recovered_cents: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_cents), 0) FROM subscription_charges
          WHERE tenant_id = $1 AND recovered = true AND status = 'succeeded' AND attempted_at >= $2",
    )
    .bind(tenant)
    .bind(month_start)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .unwrap_or(0);
    let currency = subs
        .first()
        .map(|s| s.currency.clone())
        .unwrap_or_else(|| "USD".to_string());
    let mrr = mrr_cents(&subs);
    Ok(json!({
        "active_subscriptions": active,
        "trialing": trialing,
        "past_due": past_due,
        "paused": paused,
        "canceling": canceling,
        "mrr_cents": mrr,
        "mrr_label": money(mrr, &currency),
        "currency": currency,
        "new_30d": new_30d,
        "canceled_30d": canceled_30d,
        "recovered_payments_30d": recovered,
        "recovered_cents_30d": recovered_cents,
        "recovered_label_30d": money(recovered_cents, &currency),
        "total_subscriptions": subs.len(),
    }))
}

// ── Retention items (DRAFT until the owner turns them on) ───────────────────────────────────

pub const RETENTION_KINDS: [(&str, &str, &str); 5] = [
    (
        "first_30_days",
        "First 30 days sequence",
        "A welcome-and-check-in sequence over the first 30 days after a subscription starts.",
    ),
    (
        "monthly_results",
        "Monthly results email",
        "One email a month to each subscriber with what they got that month.",
    ),
    (
        "risk_alert",
        "Risk alert for the account owner",
        "Tells the account owner when a subscriber has not logged in, has a failed payment, or has an unresolved ticket.",
    ),
    (
        "gift_6_month",
        "Optional IncentiveSwift gift at 6 months",
        "An optional gift (through IncentiveSwift) for subscribers at 6 months.",
    ),
    (
        "gift_12_month",
        "Optional IncentiveSwift gift at 12 months",
        "An optional gift (through IncentiveSwift) for subscribers at 12 months.",
    ),
];

pub async fn ensure_retention_rows(db: &PgPool, tenant: Uuid) -> Result<(), AppError> {
    for (kind, _, _) in RETENTION_KINDS {
        sqlx::query(
            "INSERT INTO subscription_retention (tenant_id, kind, enabled) VALUES ($1, $2, false)
             ON CONFLICT (tenant_id, kind) DO NOTHING",
        )
        .bind(tenant)
        .bind(kind)
        .execute(db)
        .await
        .map_err(AppError::Database)?;
    }
    Ok(())
}

pub async fn retention_list(db: &PgPool, tenant: Uuid) -> Result<Vec<Value>, AppError> {
    ensure_retention_rows(db, tenant).await?;
    let rows: Vec<(String, bool)> =
        sqlx::query_as("SELECT kind, enabled FROM subscription_retention WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_all(db)
            .await
            .map_err(AppError::Database)?;
    let map: std::collections::HashMap<String, bool> = rows.into_iter().collect();
    Ok(RETENTION_KINDS
        .iter()
        .map(|(kind, title, desc)| {
            json!({
                "kind": kind,
                "title": title,
                "description": desc,
                "enabled": map.get(*kind).copied().unwrap_or(false),
                "status": if map.get(*kind).copied().unwrap_or(false) { "On" } else { "Draft" },
            })
        })
        .collect())
}

// ── The item's reminder approval ────────────────────────────────────────────────────────────

/// The publish gate for a recurring item: it may go public only after the owner approved every
/// reminder message and its timing, and only on a workspace allowed to run auto-renewal at all
/// (the owner's own for testing until the renewal terms are recorded — David's Decision 4).
pub async fn publish_reminder_gate(
    db: &PgPool,
    tenant: Uuid,
    product_id: Option<Uuid>,
    name: &str,
) -> Result<(), AppError> {
    if !auto_renew_allowed(db, tenant).await {
        return Err(AppError::Conflict(format!(
            "\"{name}\" renews on its own, so it cannot go on sale for customers yet — the renewal notices, consent and cancellation wording are still being reviewed. Keep it private, or sell it as a one-time item."
        )));
    }
    let Some(pid) = product_id else {
        return Err(AppError::Conflict(format!(
            "Before \"{name}\" goes on sale, save it as a private item, review every reminder message and its timing, and approve them."
        )));
    };
    let approved: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT subscription_reminders_approved_at FROM products WHERE id = $1 AND tenant_id = $2",
    )
    .bind(pid)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    .flatten();
    if approved.is_none() {
        return Err(AppError::Conflict(format!(
            "Before \"{name}\" goes on sale, review every reminder message and its timing and approve them."
        )));
    }
    Ok(())
}

/// The preview an owner sees before a subscription item goes on sale: every message, its timing,
/// and the timing with the item's own name. Refused for a one-off item (no reminders apply).
pub async fn reminders_preview(
    db: &PgPool,
    tenant: Uuid,
    product_id: Uuid,
) -> Result<Value, AppError> {
    let row: Option<(String, String, i64, String, Option<DateTime<Utc>>, Option<String>, serde_json::Value)> =
        sqlx::query_as(
            "SELECT name, interval, price_cents, currency, subscription_reminders_approved_at,
                    subscription_reminders_approved_by, COALESCE(subscription_reminders_snapshot, 'null'::jsonb)
               FROM products WHERE id = $1 AND tenant_id = $2",
        )
        .bind(product_id)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?;
    let Some((name, interval, price_cents, currency, approved_at, approved_by, snapshot)) = row
    else {
        return Err(AppError::NotFound("That item was not found.".into()));
    };
    if interval == "one_off" {
        return Err(AppError::Validation(
            "That item is a one-off, so it has no subscription reminders. Change its charged interval to publish a subscription item."
                .into(),
        ));
    }
    let catalog = reminder_catalog();
    let monthly_rule = monthly_rule_note(db, tenant).await;
    Ok(json!({
        "product_id": product_id,
        "product_name": name,
        "interval": interval,
        "price_cents": price_cents,
        "price_label": money(price_cents, &currency),
        "catalog": catalog,
        "monthly_rule": monthly_rule,
        "approved_at": approved_at,
        "approved_by": approved_by,
        "snapshot": snapshot,
        "auto_renew": settings_json(db, tenant).await,
    }))
}

async fn monthly_rule_note(db: &PgPool, tenant: Uuid) -> Value {
    let _ = (db, tenant);
    json!({
        "monthly_3d_rule": "A monthly renewal reminder (3 days before) is sent where a lawyer-approved location rule requires it, or when the customer asks for it.",
        "location_rules_loaded": false,
        "note": "Location rules are loaded only after a lawyer has checked them; none are loaded yet."
    })
}

/// Approve the reminder copy and timing for a subscription item (the snapshot is kept as proof).
pub async fn approve_reminders(
    db: &PgPool,
    tenant: Uuid,
    actor: &str,
    product_id: Uuid,
) -> Result<Value, AppError> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT name, interval FROM products WHERE id = $1 AND tenant_id = $2")
            .bind(product_id)
            .bind(tenant)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
    let Some((name, interval)) = row else {
        return Err(AppError::NotFound("That item was not found.".into()));
    };
    if interval == "one_off" {
        return Err(AppError::Validation(
            "That item is a one-off, so it has no subscription reminders to approve.".into(),
        ));
    }
    let snapshot = json!({
        "approved_for": name,
        "interval": interval,
        "copy_version": REMINDER_COPY_VERSION,
        "catalog": reminder_catalog(),
        "approved_at": Utc::now(),
        "approved_by": actor,
        "terms_version": TERMS_VERSION,
        "terms_text": TERMS_TEXT,
    });
    sqlx::query(
        "UPDATE products
            SET subscription_reminders_approved_at = NOW(), subscription_reminders_approved_by = $2,
                subscription_reminders_snapshot = $3, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $4",
    )
    .bind(product_id)
    .bind(actor)
    .bind(&snapshot)
    .bind(tenant)
    .execute(db)
    .await
    .map_err(AppError::Database)?;
    let _ = ensure_retention_rows(db, tenant).await;
    Ok(json!({ "approved": true, "product_id": product_id, "snapshot": snapshot }))
}

// ── The whole pass (worker + the console's "run now") ───────────────────────────────────────

pub async fn run_jobs(db: &PgPool, only_tenant: Option<Uuid>) -> Result<JobReport, AppError> {
    let mut rep = renewal_scan(db, only_tenant).await?;
    let sent = send_due_notices(db, only_tenant).await?;
    rep.notices_sent += sent.notices_sent;
    rep.notices_skipped += sent.notices_skipped;
    rep.notices_failed += sent.notices_failed;
    Ok(rep)
}

/// Alert the account owner when a sent reminder's address hard-bounced.
pub async fn alert_bounced_notices(db: &PgPool) -> Result<u64, AppError> {
    let rows: Vec<(Uuid, Uuid, Uuid, String, Option<String>)> = sqlx::query_as(
        "SELECT n.id, n.tenant_id, n.subscription_id, n.kind, n.to_email
           FROM subscription_notices n
           JOIN email_suppressions s
             ON s.tenant_id = n.tenant_id
            AND lower(s.address) = lower(n.to_email)
            AND s.reason = 'hard_bounce'
          WHERE n.status = 'sent' AND n.to_email IS NOT NULL
            AND COALESCE((n.meta ->> 'bounce_alerted'), '') = ''
          LIMIT 100",
    )
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    let mut told = 0u64;
    for (notice_id, tenant, sub_id, kind, email) in rows {
        let user: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM users WHERE tenant_id = $1 ORDER BY created_at LIMIT 1",
        )
        .bind(tenant)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
        if let Some(user_id) = user {
            let title = "A subscription reminder bounced";
            let message = format!(
                "The {} reminder for a subscription could not be delivered to {}. Update the customer's email address so the notice reaches them.",
                kind.replace('_', " "),
                email.unwrap_or_else(|| "the customer".to_string())
            );
            let _ = sqlx::query(
                "INSERT INTO notifications (tenant_id, user_id, title, message, body, notification_type, read)
                 VALUES ($1, $2, $3, $4, $4, 'subscription_bounce', false)",
            )
            .bind(tenant)
            .bind(user_id)
            .bind(title)
            .bind(&message)
            .execute(db)
            .await;
        }
        let _ = sqlx::query(
            "UPDATE subscription_notices
                SET meta = jsonb_set(COALESCE(meta, '{}'::jsonb), '{bounce_alerted}', 'true'::jsonb),
                    updated_at = NOW()
              WHERE id = $1",
        )
        .bind(notice_id)
        .execute(db)
        .await;
        let _ = sub_id;
        told += 1;
    }
    Ok(told)
}

/// A JSON view of one subscription for the console and the customer page.
pub async fn sub_json(db: &PgPool, sub: &SubRow, for_customer: bool) -> Value {
    let (name, email) = contact_info(db, sub.contact_id).await;
    let link = portal_url(sub.portal_token);
    let mut v = json!({
        "id": sub.id,
        "product_id": sub.product_id,
        "product_name": sub.product_name,
        "sku": sub.sku,
        "interval": sub.interval,
        "amount_cents": sub.amount_cents,
        "amount_label": money(sub.amount_cents, &sub.currency),
        "currency": sub.currency,
        "status": sub.status,
        "status_label": status_label(&sub.status),
        "started_at": sub.started_at,
        "renewal_date": sub.current_period_end,
        "current_period_start": sub.current_period_start,
        "current_period_end": sub.current_period_end,
        "trial_end": sub.trial_end,
        "card_last4": sub.card_last4,
        "card_brand": sub.card_brand,
        "card_exp_month": sub.card_exp_month,
        "card_exp_year": sub.card_exp_year,
        "card_label": card_line(sub),
        "auto_renew": sub.auto_renew,
        "reminders_enabled": sub.reminders_enabled,
        "monthly_reminder_requested": sub.monthly_reminder_requested,
        "cancel_at_period_end": sub.cancel_at_period_end,
        "cancel_reason": sub.cancel_reason,
        "paused_at": sub.paused_at,
        "pause_reason": sub.pause_reason,
        "past_due_since": sub.past_due_since,
        "next_amount_cents": sub.next_amount_cents,
        "price_change_at": sub.price_change_at,
        "ended_at": sub.ended_at,
        "end_reason": sub.end_reason,
        "portal_url": link,
        "terms_version": sub.terms_version,
        "terms_accepted_at": sub.terms_accepted_at,
        "source_app": sub.source_app,
    });
    if let Some(o) = v.as_object_mut() {
        if for_customer {
            o.insert("contact_name".into(), json!(name));
            o.insert("contact_email".into(), json!(email));
        } else {
            o.insert("contact_id".into(), json!(sub.contact_id));
            o.insert("contact_name".into(), json!(name));
            o.insert("contact_email".into(), json!(email));
            o.insert("portal_token".into(), json!(sub.portal_token));
            o.insert("vault_id".into(), json!(sub.vault_id));
            o.insert("payment_provider".into(), json!(sub.payment_provider));
            o.insert("source_app".into(), json!(sub.source_app));
            o.insert("external_ref".into(), json!(sub.external_ref));
        }
    }
    v
}
