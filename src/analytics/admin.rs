//! CARD 20 — ADMIN ANALYTICS: company-wide numbers ONLY.
//!
//! David's ruling (2026-12-29, recorded on the card): the admin screen shows totals across the
//! platform — never one tenant's numbers. The two lists (Sister companies, Tenants) carry a
//! "Switch into account" action, which uses the SAME impersonation door as today. The admin's own
//! account analytics is the ordinary account dashboard ("My account").
//!
//! Mounted on the platform-admin router, so the admin gate runs first and the SERVICE scope
//! (cross-tenant by design) is the one this module reads under.

use axum::{
    extract::{Extension, Path, Query, State},
    response::IntoResponse,
    Json,
};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

#[derive(Debug, Deserialize, Default)]
pub struct AdminQuery {
    pub preset: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}

struct Range {
    from: NaiveDate,
    to: NaiveDate,
    prev_from: NaiveDate,
    prev_to: NaiveDate,
    preset: String,
}

async fn resolve(db: &PgPool, q: &AdminQuery) -> Result<Range, AppError> {
    let today: NaiveDate = sqlx::query_scalar("SELECT (now() AT TIME ZONE 'UTC')::date")
        .fetch_one(db)
        .await?;
    let preset = q
        .preset
        .as_deref()
        .unwrap_or("30d")
        .trim()
        .to_ascii_lowercase();
    let (from, to) = match preset.as_str() {
        "today" => (today, today),
        "7d" | "7" => (today - chrono::Duration::days(6), today),
        "30d" | "30" | "" => (today - chrono::Duration::days(29), today),
        "90d" | "90" => (today - chrono::Duration::days(89), today),
        "custom" => {
            let f = q
                .from
                .as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok())
                .ok_or_else(|| AppError::BadRequest("from must be a date (YYYY-MM-DD)".into()))?;
            let t =
                q.to.as_deref()
                    .and_then(|s| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok())
                    .ok_or_else(|| AppError::BadRequest("to must be a date (YYYY-MM-DD)".into()))?;
            if f > t {
                return Err(AppError::BadRequest(
                    "the start date must not be after the end date".into(),
                ));
            }
            (f, t)
        }
        other => {
            return Err(AppError::BadRequest(format!(
                "preset must be today, 7d, 30d, 90d or custom (got '{other}')"
            )))
        }
    };
    let span = (to - from).num_days() + 1;
    if span > 366 {
        return Err(AppError::BadRequest(
            "a range may cover at most 366 days".into(),
        ));
    }
    Ok(Range {
        from,
        to,
        prev_from: from - chrono::Duration::days(span),
        prev_to: from - chrono::Duration::days(1),
        preset,
    })
}

fn fmt_num(n: i64) -> String {
    let neg = n < 0;
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if neg {
        format!("-{out}")
    } else {
        out
    }
}

fn fmt_money(v: f64) -> String {
    let rounded = (v * 100.0).round() / 100.0;
    if (rounded - rounded.trunc()).abs() < 0.005 {
        format!("${}", fmt_num(rounded.trunc() as i64))
    } else {
        format!("${:.2}", rounded)
    }
}

fn compare(cur: f64, prev: f64) -> (Option<f64>, String) {
    if prev == 0.0 {
        if cur == 0.0 {
            (None, "No change on the period before".into())
        } else {
            (None, "Up from nothing on the period before".into())
        }
    } else {
        let pct = (((cur - prev) / prev * 100.0) * 10.0).round() / 10.0;
        let pct = if pct.abs() < 0.05 { 0.0 } else { pct };
        if pct > 0.0 {
            (Some(pct), format!("Up {}% on the period before", pct.abs()))
        } else if pct < 0.0 {
            (
                Some(pct),
                format!("Down {}% on the period before", pct.abs()),
            )
        } else {
            (Some(0.0), "No change on the period before".into())
        }
    }
}

// ── Company-wide numbers for a slice of accounts (portfolio sisters OR client tenants).

async fn slice_numbers(db: &PgPool, r: &Range, portfolio: bool) -> Result<Value, sqlx::Error> {
    let total: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM tenants t WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1")
    .bind(portfolio)
    .fetch_one(db)
    .await?;

    let new_cur: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM tenants t WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1 AND (t.created_at AT TIME ZONE 'UTC')::date BETWEEN $2 AND $3")
    .bind(portfolio)
    .bind(r.from)
    .bind(r.to)
    .fetch_one(db)
    .await?;
    let new_prev: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM tenants t WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1 AND (t.created_at AT TIME ZONE 'UTC')::date BETWEEN $2 AND $3")
    .bind(portfolio)
    .bind(r.prev_from)
    .bind(r.prev_to)
    .fetch_one(db)
    .await?;

    let closed: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM tenants t WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1 AND t.is_active = false")
    .bind(portfolio)
    .fetch_one(db)
    .await?;

    let active_30: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM tenants t WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1 AND EXISTS \
         (SELECT 1 FROM users u WHERE u.tenant_id = t.id AND u.last_login_at >= now() - interval '30 days')")
    .bind(portfolio)
    .fetch_one(db)
    .await?;

    let contacts_stored: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM contacts c JOIN tenants t ON t.id = c.tenant_id \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1 AND c.is_active = true")
    .bind(portfolio)
    .fetch_one(db)
    .await?;

    let emails_cur: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM outbound_messages om JOIN tenants t ON t.id = om.tenant_id \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1 AND om.channel = 'email' AND om.status = 'sent' \
           AND (COALESCE(om.sent_at, om.created_at) AT TIME ZONE 'UTC')::date BETWEEN $2 AND $3")
    .bind(portfolio)
    .bind(r.from)
    .bind(r.to)
    .fetch_one(db)
    .await?;
    let emails_prev: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM outbound_messages om JOIN tenants t ON t.id = om.tenant_id \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1 AND om.channel = 'email' AND om.status = 'sent' \
           AND (COALESCE(om.sent_at, om.created_at) AT TIME ZONE 'UTC')::date BETWEEN $2 AND $3")
    .bind(portfolio)
    .bind(r.prev_from)
    .bind(r.prev_to)
    .fetch_one(db)
    .await?;

    let plans: Vec<(String, i64)> = sqlx::query_as("SELECT COALESCE(p.name, 'No plan'), count(*)::bigint FROM tenants t \
         LEFT JOIN LATERAL (SELECT p.name FROM tenant_plans tp JOIN plans p ON p.id = tp.plan_id \
                            WHERE tp.tenant_id = t.id AND tp.status IN ('active', 'trialing') \
                            ORDER BY tp.created_at DESC NULLS LAST, tp.id DESC LIMIT 1) p ON TRUE \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1 GROUP BY 1 ORDER BY count(*) DESC")
    .bind(portfolio)
    .fetch_all(db)
    .await?;

    // AI cost estimate (tokens × published per-million rates) — labelled Estimate.
    let ai: (i64, i64) = sqlx::query_as("SELECT COALESCE(SUM(au.tokens_in), 0)::bigint, COALESCE(SUM(au.tokens_out), 0)::bigint \
         FROM ai_usage au JOIN tenants t ON t.id = au.tenant_id \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1 AND (au.created_at AT TIME ZONE 'UTC')::date BETWEEN $2 AND $3")
    .bind(portfolio)
    .bind(r.from)
    .bind(r.to)
    .fetch_one(db)
    .await
    .unwrap_or((0, 0));
    let ai_cost = ai.0 as f64 / 1_000_000.0 * 0.15 + ai.1 as f64 / 1_000_000.0 * 0.60;

    Ok(json!({
        "accounts_total": total,
        "accounts_new": {"value": new_cur, "prev": new_prev},
        "accounts_closed": closed,
        "active_30_days": active_30,
        "accounts_per_plan": plans.iter().map(|(n, c)| json!({"name": n, "value": c})).collect::<Vec<_>>(),
        "contacts_stored": contacts_stored,
        "emails_sent": {"value": emails_cur, "prev": emails_prev},
        "ai_tokens": {"in": ai.0, "out": ai.1},
        "ai_cost_usd": (ai_cost * 100.0).round() / 100.0,
        "ai_cost_note": "Estimate at $0.15 per million tokens in and $0.60 per million tokens out",
    }))
}

/// One row per account for the list: plan, last active, status, switch-in target.
async fn list_accounts(db: &PgPool, portfolio: bool) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT t.id::text AS id, t.name, t.slug, t.is_active, t.created_at::text AS created_at, \
                COALESCE(t.is_agency, false) AS is_agency, \
                COALESCE((t.settings->>'hide_powered_by')::boolean, false) AS hide_powered_by, \
                pj.plan_name, pj.plan_slug, pj.plan_status, (pj.tp_id IS NULL) AS no_plan, \
                (SELECT u.email FROM users u WHERE u.tenant_id = t.id \
                 ORDER BY CASE WHEN u.role::text IN ('owner','account_owner','admin','agency_admin','company_admin','client_admin') THEN 0 ELSE 1 END, u.created_at ASC, u.id ASC LIMIT 1) AS owner_email, \
                (SELECT max(u.last_login_at) FROM users u WHERE u.tenant_id = t.id) AS last_active \
         FROM tenants t \
         LEFT JOIN LATERAL (SELECT tp.id AS tp_id, p.name AS plan_name, p.slug AS plan_slug, tp.status::text AS plan_status \
                            FROM tenant_plans tp JOIN plans p ON p.id = tp.plan_id \
                            WHERE tp.tenant_id = t.id AND tp.status IN ('active', 'trialing') \
                            ORDER BY tp.created_at DESC NULLS LAST, tp.id DESC LIMIT 1) pj ON TRUE \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = $1 \
         ORDER BY t.created_at ASC",
    )
    .bind(portfolio)
    .fetch_all(db)
    .await?;

    Ok(rows
        .iter()
        .map(|r| {
            let id: String = r.try_get("id").unwrap_or_default();
            let name: String = r.try_get("name").unwrap_or_default();
            let is_active: Option<bool> = r.try_get("is_active").unwrap_or(None);
            let plan: Option<String> = r.try_get("plan_name").ok().flatten();
            let plan_status: Option<String> = r.try_get("plan_status").ok().flatten();
            let no_plan: bool = r.try_get("no_plan").unwrap_or(false);
            let is_agency: bool = r.try_get("is_agency").unwrap_or(false);
            let hide: bool = r.try_get("hide_powered_by").unwrap_or(false);
            let last_active: Option<chrono::DateTime<chrono::Utc>> =
                r.try_get("last_active").ok().flatten();
            let owner: Option<String> = r.try_get("owner_email").ok().flatten();
            json!({
                "id": id,
                "name": name,
                "status": match is_active { Some(true) => "active", Some(false) => "closed", None => "unknown" },
                "plan": if no_plan { "No plan".to_string() } else { plan.unwrap_or_else(|| "No plan".into()) },
                "plan_status": plan_status,
                "is_agency": is_agency,
                "hide_powered_by": hide,
                "owner_email": owner,
                "last_active": last_active.map(|d| d.format("%Y-%m-%d %H:%M").to_string()),
                "last_active_iso": last_active.map(|d| d.to_rfc3339()),
            })
        })
        .collect())
}

/// `GET /api/admin/analytics/overview` — all accounts together.
pub async fn overview(
    State(s): State<AppState>,
    Query(q): Query<AdminQuery>,
) -> ApiResult<impl IntoResponse> {
    let r = resolve(&s.db, &q).await?;
    let all = slice_numbers(&s.db, &r, false).await?;
    let sisters = slice_numbers(&s.db, &r, true).await?;
    let tenants = slice_numbers(&s.db, &r, false).await?;

    let total = all["accounts_total"].as_i64().unwrap_or(0)
        + sisters["accounts_total"].as_i64().unwrap_or(0);
    let new_cur = all["accounts_new"]["value"].as_i64().unwrap_or(0)
        + sisters["accounts_new"]["value"].as_i64().unwrap_or(0);
    let new_prev = all["accounts_new"]["prev"].as_i64().unwrap_or(0)
        + sisters["accounts_new"]["prev"].as_i64().unwrap_or(0);
    let closed = all["accounts_closed"].as_i64().unwrap_or(0)
        + sisters["accounts_closed"].as_i64().unwrap_or(0);
    let active30 = all["active_30_days"].as_i64().unwrap_or(0)
        + sisters["active_30_days"].as_i64().unwrap_or(0);
    let contacts = all["contacts_stored"].as_i64().unwrap_or(0)
        + sisters["contacts_stored"].as_i64().unwrap_or(0);
    let emails_cur = all["emails_sent"]["value"].as_i64().unwrap_or(0)
        + sisters["emails_sent"]["value"].as_i64().unwrap_or(0);
    let emails_prev = all["emails_sent"]["prev"].as_i64().unwrap_or(0)
        + sisters["emails_sent"]["prev"].as_i64().unwrap_or(0);
    let ai_cost =
        all["ai_cost_usd"].as_f64().unwrap_or(0.0) + sisters["ai_cost_usd"].as_f64().unwrap_or(0.0);
    let tokens_in = all["ai_tokens"]["in"].as_i64().unwrap_or(0)
        + sisters["ai_tokens"]["in"].as_i64().unwrap_or(0);
    let tokens_out = all["ai_tokens"]["out"].as_i64().unwrap_or(0)
        + sisters["ai_tokens"]["out"].as_i64().unwrap_or(0);

    // Accounts per plan across BOTH groups.
    let plans: Vec<(String, i64)> = sqlx::query_as(
        "SELECT COALESCE(p.name, 'No plan'), count(*)::bigint FROM tenants t \
         LEFT JOIN LATERAL (SELECT p.name FROM tenant_plans tp JOIN plans p ON p.id = tp.plan_id \
                            WHERE tp.tenant_id = t.id AND tp.status IN ('active', 'trialing') \
                            ORDER BY tp.created_at DESC NULLS LAST, tp.id DESC LIMIT 1) p ON TRUE \
         WHERE t.probe_harness IS NULL GROUP BY 1 ORDER BY count(*) DESC",
    )
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();

    let (delta, cmp) = compare(new_cur as f64, new_prev as f64);
    let (edelta, ecmp) = compare(emails_cur as f64, emails_prev as f64);
    let _ = tenants;

    Ok(Json(json!({
        "range": {"preset": r.preset, "from": r.from.to_string(), "to": r.to.to_string(),
                  "prev_from": r.prev_from.to_string(), "prev_to": r.prev_to.to_string(),
                  "days": (r.to - r.from).num_days() + 1, "timezone": "UTC"},
        "tiles": [
            {"key": "accounts_total", "label": "Accounts (all)", "value": total, "display": fmt_num(total),
             "unit": "number", "compare": "Sister companies and client accounts together", "delta_pct": Value::Null, "note": null, "empty": false},
            {"key": "accounts_new", "label": "New accounts this period", "value": new_cur, "display": fmt_num(new_cur),
             "unit": "number", "delta_pct": delta, "compare": cmp, "note": null, "empty": false},
            {"key": "accounts_closed", "label": "Closed accounts", "value": closed, "display": fmt_num(closed),
             "unit": "number", "delta_pct": Value::Null, "compare": "Closed accounts on the platform", "note": null, "empty": false},
            {"key": "active_30_days", "label": "Active in the last 30 days", "value": active30, "display": fmt_num(active30),
             "unit": "number", "delta_pct": Value::Null, "compare": "An account with a sign-in in the last 30 days", "note": null, "empty": false},
            {"key": "accounts_per_plan", "label": "Accounts per plan", "value": total, "display": fmt_num(total),
             "unit": "number", "delta_pct": Value::Null, "compare": "Accounts by the plan they are on",
             "rows": plans.iter().map(|(n, c)| json!({"name": n, "value": c, "display": fmt_num(*c)})).collect::<Vec<_>>(), "note": null, "empty": false},
            {"key": "contacts_stored", "label": "Contacts stored", "value": contacts, "display": fmt_num(contacts),
             "unit": "number", "delta_pct": Value::Null, "compare": "Active contacts across every account", "note": null, "empty": false},
            {"key": "emails_sent", "label": "Emails sent", "value": emails_cur, "display": fmt_num(emails_cur),
             "unit": "number", "delta_pct": edelta, "compare": ecmp, "note": null, "empty": false},
            {"key": "ai_cost", "label": "AI cost", "value": (ai_cost * 100.0).round() / 100.0, "display": fmt_money(ai_cost),
             "unit": "money", "delta_pct": Value::Null, "compare": "Estimate from tokens used this period",
             "note": format!("Estimate at $0.15 per million tokens in and $0.60 per million tokens out — {} in, {} out", fmt_num(tokens_in), fmt_num(tokens_out)), "empty": false},
        ],
    })))
}

/// `GET /api/admin/analytics/sister-companies` — David's six businesses as ONE group + the list.
pub async fn sister_companies(
    State(s): State<AppState>,
    Query(q): Query<AdminQuery>,
) -> ApiResult<impl IntoResponse> {
    let r = resolve(&s.db, &q).await?;
    let nums = slice_numbers(&s.db, &r, true).await?;
    let list = list_accounts(&s.db, true).await?;
    Ok(Json(json!({
        "range": {"preset": r.preset, "from": r.from.to_string(), "to": r.to.to_string(),
                  "prev_from": r.prev_from.to_string(), "prev_to": r.prev_to.to_string(),
                  "days": (r.to - r.from).num_days() + 1, "timezone": "UTC"},
        "numbers": nums,
        "accounts": list,
    })))
}

/// `GET /api/admin/analytics/tenants` — client accounts (paying and free) + the list.
pub async fn tenants(
    State(s): State<AppState>,
    Query(q): Query<AdminQuery>,
) -> ApiResult<impl IntoResponse> {
    let r = resolve(&s.db, &q).await?;
    let nums = slice_numbers(&s.db, &r, false).await?;
    let list = list_accounts(&s.db, false).await?;
    Ok(Json(json!({
        "range": {"preset": r.preset, "from": r.from.to_string(), "to": r.to.to_string(),
                  "prev_from": r.prev_from.to_string(), "prev_to": r.prev_to.to_string(),
                  "days": (r.to - r.from).num_days() + 1, "timezone": "UTC"},
        "numbers": nums,
        "accounts": list,
    })))
}

/// `GET /api/admin/analytics/money` — client subscription + add-on revenue from NMI or Epi only.
/// Sister companies are LEFT OUT so client revenue stays accurate. Waits on the processor choice.
pub async fn money(
    State(s): State<AppState>,
    Query(q): Query<AdminQuery>,
) -> ApiResult<impl IntoResponse> {
    let r = resolve(&s.db, &q).await?;
    let processor: Option<String> = sqlx::query_scalar(
        "SELECT active_provider FROM payment_processor_settings \
         WHERE active_provider IN ('nmi', 'epi', 'epay') ORDER BY updated_at DESC LIMIT 1",
    )
    .fetch_optional(&s.db)
    .await?
    .flatten()
    .map(|s: String| s.to_ascii_lowercase());

    let Some(prov) = processor else {
        return Ok(Json(json!({
            "range": {"preset": r.preset, "from": r.from.to_string(), "to": r.to.to_string(),
                      "prev_from": r.prev_from.to_string(), "prev_to": r.prev_to.to_string(),
                      "days": (r.to - r.from).num_days() + 1, "timezone": "UTC"},
            "available": false,
            "processor": null,
            "note": "Money waits on the processor choice: revenue appears here once NMI or Epi is connected. Stripe is never used, and sister companies are never counted.",
            "tiles": [],
        })));
    };

    // Client accounts only: is_portfolio must be false.
    let charges_cur: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(sc.amount_cents), 0)::bigint FROM subscription_charges sc \
         JOIN tenants t ON t.id = sc.tenant_id \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = false \
           AND sc.status = 'succeeded' AND (COALESCE(sc.attempted_at, sc.created_at) AT TIME ZONE 'UTC')::date BETWEEN $1 AND $2",
    )
    .bind(r.from)
    .bind(r.to)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let charges_prev: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(sc.amount_cents), 0)::bigint FROM subscription_charges sc \
         JOIN tenants t ON t.id = sc.tenant_id \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = false \
           AND sc.status = 'succeeded' AND (COALESCE(sc.attempted_at, sc.created_at) AT TIME ZONE 'UTC')::date BETWEEN $1 AND $2",
    )
    .bind(r.prev_from)
    .bind(r.prev_to)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let failed_cur: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM subscription_charges sc JOIN tenants t ON t.id = sc.tenant_id \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = false \
           AND sc.status = 'failed' AND (COALESCE(sc.attempted_at, sc.created_at) AT TIME ZONE 'UTC')::date BETWEEN $1 AND $2",
    )
    .bind(r.from)
    .bind(r.to)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let refunds_cur: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(COALESCE(ip.refunded_cents, 0)), 0)::bigint FROM invoice_payments ip \
         JOIN tenants t ON t.id = ip.tenant_id \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = false \
           AND ip.paid_at IS NOT NULL AND (ip.paid_at AT TIME ZONE 'UTC')::date BETWEEN $1 AND $2",
    )
    .bind(r.from)
    .bind(r.to)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let upgrades_cur: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM tenant_plans tp JOIN tenants t ON t.id = tp.tenant_id \
         WHERE t.probe_harness IS NULL AND COALESCE(t.is_portfolio, false) = false \
           AND (tp.created_at AT TIME ZONE 'UTC')::date BETWEEN $1 AND $2",
    )
    .bind(r.from)
    .bind(r.to)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);

    let (d, cmp) = compare(charges_cur as f64, charges_prev as f64);
    Ok(Json(json!({
        "range": {"preset": r.preset, "from": r.from.to_string(), "to": r.to.to_string(),
                  "prev_from": r.prev_from.to_string(), "prev_to": r.prev_to.to_string(),
                  "days": (r.to - r.from).num_days() + 1, "timezone": "UTC"},
        "available": true,
        "processor": prov,
        "note": "Client accounts only — sister companies are never counted. Stripe is never used.",
        "tiles": [
            {"key": "subscription_revenue", "label": "Subscription and add-on revenue", "value": charges_cur as f64 / 100.0,
             "display": fmt_money(charges_cur as f64 / 100.0), "unit": "money", "delta_pct": d, "compare": cmp, "note": null, "empty": false},
            {"key": "failed_payments", "label": "Failed payments", "value": failed_cur, "display": fmt_num(failed_cur),
             "unit": "number", "delta_pct": Value::Null, "compare": "Charge attempts that failed this period", "note": null, "empty": false},
            {"key": "refunds", "label": "Refunds", "value": refunds_cur as f64 / 100.0, "display": fmt_money(refunds_cur as f64 / 100.0),
             "unit": "money", "delta_pct": Value::Null, "compare": "Refunded against paid invoices this period", "note": null, "empty": false},
            {"key": "upgrades", "label": "Plan changes", "value": upgrades_cur, "display": fmt_num(upgrades_cur),
             "unit": "number", "delta_pct": Value::Null, "compare": "Plan assignments recorded this period", "note": null, "empty": false},
        ],
    })))
}

/// `GET /api/admin/analytics/health` — sending health across all accounts, failed automation steps,
/// broken connections to Respondr / Agent Hub / FunnelSwift / IncentiveSwift.
pub async fn health(
    State(s): State<AppState>,
    Query(q): Query<AdminQuery>,
) -> ApiResult<impl IntoResponse> {
    let r = resolve(&s.db, &q).await?;

    let sent: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM outbound_messages om JOIN tenants t ON t.id = om.tenant_id \
         WHERE t.probe_harness IS NULL AND om.channel = 'email' AND om.status = 'sent' \
           AND (COALESCE(om.sent_at, om.created_at) AT TIME ZONE 'UTC')::date BETWEEN $1 AND $2",
    )
    .bind(r.from)
    .bind(r.to)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let failed: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM email_events ee JOIN tenants t ON t.id = ee.tenant_id \
         WHERE t.probe_harness IS NULL AND ee.event IN ('failed', 'bounced', 'dropped') \
           AND (ee.created_at AT TIME ZONE 'UTC')::date BETWEEN $1 AND $2",
    )
    .bind(r.from)
    .bind(r.to)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let complaints: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM email_events ee JOIN tenants t ON t.id = ee.tenant_id \
         WHERE t.probe_harness IS NULL AND ee.event IN ('complained', 'spam_complaint') \
           AND (ee.created_at AT TIME ZONE 'UTC')::date BETWEEN $1 AND $2",
    )
    .bind(r.from)
    .bind(r.to)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let failed_steps: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM delayed_actions da JOIN tenants t ON t.id = da.tenant_id \
         WHERE t.probe_harness IS NULL AND (da.status = 'failed' OR da.error_message IS NOT NULL) \
           AND (da.created_at AT TIME ZONE 'UTC')::date BETWEEN $1 AND $2",
    )
    .bind(r.from)
    .bind(r.to)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let sync_failed: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(sl.records_failed), 0)::bigint FROM app_sync_logs sl JOIN tenants t ON t.id = sl.tenant_id \
         WHERE t.probe_harness IS NULL \
           AND (COALESCE(sl.completed_at, sl.started_at) AT TIME ZONE 'UTC')::date BETWEEN $1 AND $2",
    )
    .bind(r.from)
    .bind(r.to)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);

    let broken_rows = sqlx::query(
        "SELECT t.name AS account, ac.app_slug, ac.status, COALESCE(ac.error_message, '') AS error, ac.last_test_at \
         FROM app_connections ac JOIN tenants t ON t.id = ac.tenant_id \
         WHERE t.probe_harness IS NULL AND (ac.status <> 'connected' OR ac.last_test_ok = false) \
         ORDER BY t.name, ac.app_slug LIMIT 200",
    )
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    let broken: Vec<Value> = broken_rows
        .iter()
        .map(|row| {
            let slug: String = row.try_get("app_slug").unwrap_or_default();
            let name = match slug.as_str() {
                "missedcall-responder" => "MissedCall Respondr",
                "swift-agent-hub" | "adaswift" => "Swift Agent Hub",
                "funnelswift" => "FunnelSwift",
                "incentiveswift" => "IncentiveSwift",
                other => other,
            };
            json!({
                "account": row.try_get::<String, _>("account").unwrap_or_default(),
                "app": name,
                "app_slug": slug,
                "status": row.try_get::<String, _>("status").unwrap_or_default(),
                "error": row.try_get::<String, _>("error").unwrap_or_default(),
            })
        })
        .collect();

    let bounce_pct = if sent > 0 {
        ((failed as f64 / sent as f64 * 100.0) * 10.0).round() / 10.0
    } else {
        0.0
    };

    Ok(Json(json!({
        "range": {"preset": r.preset, "from": r.from.to_string(), "to": r.to.to_string(),
                  "prev_from": r.prev_from.to_string(), "prev_to": r.prev_to.to_string(),
                  "days": (r.to - r.from).num_days() + 1, "timezone": "UTC"},
        "tiles": [
            {"key": "emails_sent", "label": "Emails sent (all accounts)", "value": sent, "display": fmt_num(sent),
             "unit": "number", "compare": "Every account, this period", "delta_pct": Value::Null, "note": null, "empty": false},
            {"key": "bounce_rate", "label": "Bounce and failure rate", "value": bounce_pct, "display": format!("{bounce_pct:.1}%"),
             "unit": "percent", "compare": "Safe limit 5%", "delta_pct": Value::Null,
             "rows": [{"name": "Bounced or failed", "value": failed, "display": fmt_num(failed)},
                      {"name": "Spam complaints", "value": complaints, "display": fmt_num(complaints)}],
             "note": null, "empty": false},
            {"key": "failed_automation_steps", "label": "Failed automation steps", "value": failed_steps, "display": fmt_num(failed_steps),
             "unit": "number", "compare": "Delayed actions that failed this period", "delta_pct": Value::Null, "note": null, "empty": false},
            {"key": "failed_sync_records", "label": "Failed app sync records", "value": sync_failed, "display": fmt_num(sync_failed),
             "unit": "number", "compare": "Records the connected apps could not hand over this period", "delta_pct": Value::Null, "note": null, "empty": false},
        ],
        "broken_connections": broken,
        "api_errors": null,
        "api_errors_note": "No API error counter is recorded across accounts yet",
    })))
}

#[derive(Debug, Deserialize)]
pub struct PoweredByBody {
    pub hide: bool,
}

/// `PUT /api/admin/tenants/:id/powered-by` — David's admin override: hide the small "Powered by
/// CoreSwift" line for ONE agency at a time. Only an agency account can carry the override.
pub async fn set_powered_by(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<PoweredByBody>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let is_agency: Option<bool> = sqlx::query_scalar(
        "SELECT COALESCE(is_agency, false) FROM tenants WHERE id = $1 AND probe_harness IS NULL",
    )
    .bind(id)
    .fetch_optional(&s.db)
    .await?
    .flatten();
    let Some(agency) = is_agency else {
        return Err(AppError::NotFound("no such account".into()));
    };
    if !agency {
        return Err(AppError::ForbiddenReason(
            "Only an agency account can hide the Powered by CoreSwift line.".into(),
        ));
    }
    sqlx::query(
        "UPDATE tenants SET settings = jsonb_set(COALESCE(settings, '{}'::jsonb), '{hide_powered_by}', to_jsonb($2::boolean), true), updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(b.hide)
    .execute(&s.db)
    .await?;
    Ok(Json(
        json!({ "ok": true, "tenant_id": id, "hide_powered_by": b.hide }),
    ))
}
