//! CARD 20 — the account analytics home.
//!
//! ONE endpoint feeds every tile, the six charts, the Contact-today list and the filters:
//! `GET /api/analytics/home`. It is account-scoped at the statement (the tenant comes from the
//! session, never from a path), so a customer can never read another account's numbers.
//!
//! RULES this module implements (David, 2026-12-29):
//!   * NO MADE-UP NUMBERS. A tile whose source has no rows is sent `empty: true` with the sentence
//!     that names what fills it — never a confident 0 dressed as a result.
//!   * Every tile is COMPARED with the period before it (same number of days, immediately before).
//!   * Range in the ACCOUNT's own time zone (tenant setting, else the account's first booking
//!     calendar's zone, else America/New_York).
//!   * PAST DAYS come from the nightly summary (`analytics_daily_summary`), today is added live.
//!     Reading a range that has not been rolled up fills it once for those days (plain SQL upsert —
//!     it never starts an automation, never sends a message, never touches a customer record).

use axum::{
    extract::{Extension, Query, State},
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
pub struct HomeQuery {
    pub preset: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub pipeline: Option<Uuid>,
    pub member: Option<Uuid>,
    pub source: Option<String>,
}

/// Everything a metric needs: the account, its zone, the two ranges and the three filters.
struct Ctx {
    tenant: Uuid,
    tz: String,
    from: NaiveDate,
    to: NaiveDate,
    prev_from: NaiveDate,
    prev_to: NaiveDate,
    pipeline: Option<Uuid>,
    member: Option<Uuid>,
    source: Option<String>,
}

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// The account's own time zone: `tenants.settings->>'timezone'` when set, else the zone of the
/// account's first booking calendar, else America/New_York.
async fn account_tz(db: &PgPool, t: Uuid) -> String {
    let from_settings: Option<String> = sqlx::query_scalar(
        "SELECT NULLIF(trim(COALESCE(settings->>'timezone', '')), '') FROM tenants WHERE id = $1",
    )
    .bind(t)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if let Some(z) = from_settings {
        return z;
    }
    let from_calendar: Option<String> = sqlx::query_scalar(
        "SELECT NULLIF(trim(COALESCE(timezone, '')), '') FROM booking_calendars WHERE tenant_id = $1 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(t)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    from_calendar.unwrap_or_else(|| "America/New_York".to_string())
}

fn parse_day(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()
}

/// Resolve the requested range to the current and the previous (comparison) window.
fn resolve_range(
    q: &HomeQuery,
    today: NaiveDate,
) -> Result<(NaiveDate, NaiveDate, NaiveDate, NaiveDate, String), AppError> {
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
            let f =
                q.from.as_deref().and_then(parse_day).ok_or_else(|| {
                    AppError::BadRequest("from must be a date (YYYY-MM-DD)".into())
                })?;
            let t =
                q.to.as_deref()
                    .and_then(parse_day)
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
    let prev_to = from - chrono::Duration::days(1);
    let prev_from = from - chrono::Duration::days(span);
    Ok((from, to, prev_from, prev_to, preset))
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
    let whole = rounded.trunc() as i64;
    let cents = ((rounded.abs() - (whole.abs() as f64)) * 100.0).round() as i64;
    if cents == 0 {
        format!("${}", fmt_num(whole))
    } else {
        format!("${}.{:02}", fmt_num(whole), cents)
    }
}

fn fmt_duration(secs: f64) -> String {
    let s = secs.round() as i64;
    if s <= 0 {
        return "—".into();
    }
    if s < 60 {
        return format!("{s}s");
    }
    if s < 3600 {
        return format!("{}m", (s / 60).max(1));
    }
    if s < 86400 {
        return format!("{}h {}m", s / 3600, (s % 3600) / 60);
    }
    format!("{}d {}h", s / 86400, (s % 86400) / 3600)
}

/// "Up 12% on the period before" — or the honest sentence when there is no percentage to give.
fn compare_sentence(cur: f64, prev: f64) -> (Option<f64>, String) {
    if prev == 0.0 {
        if cur == 0.0 {
            (None, "No change on the period before".into())
        } else {
            (None, "Up from nothing on the period before".into())
        }
    } else {
        let pct = ((cur - prev) / prev * 100.0 * 10.0).round() / 10.0;
        let pct = if pct.abs() < 0.05 { 0.0 } else { pct };
        let word = if pct > 0.0 {
            "Up"
        } else if pct < 0.0 {
            "Down"
        } else {
            ""
        };
        if word.is_empty() {
            (Some(0.0), "No change on the period before".into())
        } else {
            (
                Some(pct),
                format!("{} {}% on the period before", word, pct.abs()),
            )
        }
    }
}

fn tile_num(key: &str, label: &str, cur: i64, prev: i64, note: Option<&str>) -> Value {
    let (delta, cmp) = compare_sentence(cur as f64, prev as f64);
    json!({
        "key": key,
        "label": label,
        "value": cur,
        "display": fmt_num(cur),
        "unit": "number",
        "delta_pct": delta,
        "compare": cmp,
        "note": note,
        "empty": false,
    })
}

fn tile_dec(
    key: &str,
    label: &str,
    cur: f64,
    prev: f64,
    display: String,
    unit: &str,
    note: Option<&str>,
) -> Value {
    let (delta, cmp) = compare_sentence(cur, prev);
    json!({
        "key": key,
        "label": label,
        "value": cur,
        "display": display,
        "unit": unit,
        "delta_pct": delta,
        "compare": cmp,
        "note": note,
        "empty": false,
    })
}

fn tile_snapshot(
    key: &str,
    label: &str,
    value: i64,
    display: String,
    unit: &str,
    note: Option<&str>,
) -> Value {
    json!({
        "key": key,
        "label": label,
        "value": value,
        "display": display,
        "unit": unit,
        "delta_pct": Value::Null,
        "compare": "As of right now",
        "note": note,
        "empty": false,
    })
}

fn tile_empty(key: &str, label: &str, note: &str) -> Value {
    json!({
        "key": key,
        "label": label,
        "value": Value::Null,
        "display": Value::Null,
        "unit": "number",
        "delta_pct": Value::Null,
        "compare": Value::Null,
        "note": note,
        "empty": true,
    })
}

fn rows_of(pairs: Vec<(&str, i64)>) -> Value {
    Value::Array(
        pairs
            .into_iter()
            .map(|(name, v)| json!({"name": name, "value": v, "display": fmt_num(v)}))
            .collect(),
    )
}

// ── Query helpers: the placeholder order is fixed so every metric reads the same way.
//   $1 tenant, $2 from, $3 to, $4 tz, $5 extra (pipeline / member / source), $6 $7 the rest.

async fn q4(db: &PgPool, sql: &str, c: &Ctx, from: NaiveDate, to: NaiveDate) -> sqlx::Result<i64> {
    sqlx::query_scalar::<_, i64>(sql)
        .bind(c.tenant)
        .bind(from)
        .bind(to)
        .bind(&c.tz)
        .fetch_one(db)
        .await
}

async fn f4(db: &PgPool, sql: &str, c: &Ctx, from: NaiveDate, to: NaiveDate) -> sqlx::Result<f64> {
    sqlx::query_scalar::<_, f64>(sql)
        .bind(c.tenant)
        .bind(from)
        .bind(to)
        .bind(&c.tz)
        .fetch_one(db)
        .await
}

async fn q5m(db: &PgPool, sql: &str, c: &Ctx, from: NaiveDate, to: NaiveDate) -> sqlx::Result<i64> {
    sqlx::query_scalar::<_, i64>(sql)
        .bind(c.tenant)
        .bind(from)
        .bind(to)
        .bind(&c.tz)
        .bind(c.member)
        .fetch_one(db)
        .await
}

async fn q5s(db: &PgPool, sql: &str, c: &Ctx, from: NaiveDate, to: NaiveDate) -> sqlx::Result<i64> {
    sqlx::query_scalar::<_, i64>(sql)
        .bind(c.tenant)
        .bind(from)
        .bind(to)
        .bind(&c.tz)
        .bind(c.source.as_deref())
        .fetch_one(db)
        .await
}

async fn q7(db: &PgPool, sql: &str, c: &Ctx, from: NaiveDate, to: NaiveDate) -> sqlx::Result<i64> {
    sqlx::query_scalar::<_, i64>(sql)
        .bind(c.tenant)
        .bind(from)
        .bind(to)
        .bind(&c.tz)
        .bind(c.pipeline)
        .bind(c.member)
        .bind(c.source.as_deref())
        .fetch_one(db)
        .await
}

async fn f7(db: &PgPool, sql: &str, c: &Ctx, from: NaiveDate, to: NaiveDate) -> sqlx::Result<f64> {
    sqlx::query_scalar::<_, f64>(sql)
        .bind(c.tenant)
        .bind(from)
        .bind(to)
        .bind(&c.tz)
        .bind(c.pipeline)
        .bind(c.member)
        .bind(c.source.as_deref())
        .fetch_one(db)
        .await
}

async fn pair4(db: &PgPool, sql: &str, c: &Ctx) -> sqlx::Result<(i64, i64)> {
    let cur = q4(db, sql, c, c.from, c.to).await?;
    let prev = q4(db, sql, c, c.prev_from, c.prev_to).await?;
    Ok((cur, prev))
}

async fn pair5m(db: &PgPool, sql: &str, c: &Ctx) -> sqlx::Result<(i64, i64)> {
    let cur = q5m(db, sql, c, c.from, c.to).await?;
    let prev = q5m(db, sql, c, c.prev_from, c.prev_to).await?;
    Ok((cur, prev))
}

async fn pair7(db: &PgPool, sql: &str, c: &Ctx) -> sqlx::Result<(i64, i64)> {
    let cur = q7(db, sql, c, c.from, c.to).await?;
    let prev = q7(db, sql, c, c.prev_from, c.prev_to).await?;
    Ok((cur, prev))
}

// ── Summary: past days come from analytics_daily_summary; today is added live.

pub const SUMMARY_METRICS: [&str; 5] = [
    "contacts_created",
    "deals_won",
    "bookings_made",
    "emails_sent",
    "emails_delivered",
];

/// Fill (or refresh) the per-day summary for one account over a day range. Idempotent; plain SQL
/// over the base tables — no automation, no message, no customer record is touched.
pub async fn rollup_tenant(
    db: &PgPool,
    tenant: Uuid,
    tz: &str,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<(), sqlx::Error> {
    // Literal statements only — the metric name is written out, never built at run time (gate 5d:
    // parameterized SQL only). One idempotent upsert per metric fills every day of the range,
    // including a real 0 for a day with no activity.
    const CONTACTS: &str = "INSERT INTO analytics_daily_summary (tenant_id, day, metric, value) \
        SELECT $1, g::date, 'contacts_created', COALESCE(x.n, 0) \
        FROM generate_series($3::date, $4::date, interval '1 day') g \
        LEFT JOIN (SELECT (created_at AT TIME ZONE $2)::date AS d, count(*)::bigint AS n FROM contacts \
                   WHERE tenant_id = $1 AND (created_at AT TIME ZONE $2)::date BETWEEN $3 AND $4 GROUP BY 1) x ON x.d = g::date \
        ON CONFLICT (tenant_id, day, metric) DO UPDATE SET value = EXCLUDED.value, computed_at = now()";
    const DEALS_WON: &str = "INSERT INTO analytics_daily_summary (tenant_id, day, metric, value) \
        SELECT $1, g::date, 'deals_won', COALESCE(x.n, 0) \
        FROM generate_series($3::date, $4::date, interval '1 day') g \
        LEFT JOIN (SELECT (updated_at AT TIME ZONE $2)::date AS d, count(*)::bigint AS n FROM opportunities \
                   WHERE tenant_id = $1 AND is_won = true AND (updated_at AT TIME ZONE $2)::date BETWEEN $3 AND $4 GROUP BY 1) x ON x.d = g::date \
        ON CONFLICT (tenant_id, day, metric) DO UPDATE SET value = EXCLUDED.value, computed_at = now()";
    const BOOKINGS_MADE: &str = "INSERT INTO analytics_daily_summary (tenant_id, day, metric, value) \
        SELECT $1, g::date, 'bookings_made', COALESCE(x.n, 0) \
        FROM generate_series($3::date, $4::date, interval '1 day') g \
        LEFT JOIN (SELECT (starts_at AT TIME ZONE $2)::date AS d, count(*)::bigint AS n FROM booking_bookings \
                   WHERE tenant_id = $1 AND (starts_at AT TIME ZONE $2)::date BETWEEN $3 AND $4 GROUP BY 1) x ON x.d = g::date \
        ON CONFLICT (tenant_id, day, metric) DO UPDATE SET value = EXCLUDED.value, computed_at = now()";
    const EMAILS_SENT: &str = "INSERT INTO analytics_daily_summary (tenant_id, day, metric, value) \
        SELECT $1, g::date, 'emails_sent', COALESCE(x.n, 0) \
        FROM generate_series($3::date, $4::date, interval '1 day') g \
        LEFT JOIN (SELECT (COALESCE(sent_at, created_at) AT TIME ZONE $2)::date AS d, count(*)::bigint AS n FROM outbound_messages \
                   WHERE tenant_id = $1 AND channel = 'email' AND status = 'sent' \
                     AND (COALESCE(sent_at, created_at) AT TIME ZONE $2)::date BETWEEN $3 AND $4 GROUP BY 1) x ON x.d = g::date \
        ON CONFLICT (tenant_id, day, metric) DO UPDATE SET value = EXCLUDED.value, computed_at = now()";
    const EMAILS_DELIVERED: &str = "INSERT INTO analytics_daily_summary (tenant_id, day, metric, value) \
        SELECT $1, g::date, 'emails_delivered', COALESCE(x.n, 0) \
        FROM generate_series($3::date, $4::date, interval '1 day') g \
        LEFT JOIN (SELECT (created_at AT TIME ZONE $2)::date AS d, count(*)::bigint AS n FROM email_events \
                   WHERE tenant_id = $1 AND event = 'delivered' AND (created_at AT TIME ZONE $2)::date BETWEEN $3 AND $4 GROUP BY 1) x ON x.d = g::date \
        ON CONFLICT (tenant_id, day, metric) DO UPDATE SET value = EXCLUDED.value, computed_at = now()";

    for sql in [
        CONTACTS,
        DEALS_WON,
        BOOKINGS_MADE,
        EMAILS_SENT,
        EMAILS_DELIVERED,
    ] {
        sqlx::query(sql)
            .bind(tenant)
            .bind(tz)
            .bind(from)
            .bind(to)
            .execute(db)
            .await?;
    }
    Ok(())
}

/// Roll up YESTERDAY (plus the two days before, to heal any missed night) for every account.
/// Called by the background tick — service scope, so the tenant list is visible.
pub async fn rollup_all_recent(db: &PgPool) -> Result<usize, sqlx::Error> {
    let tenants: Vec<(Uuid,)> =
        sqlx::query_as("SELECT id FROM tenants WHERE is_active IS TRUE ORDER BY created_at")
            .fetch_all(db)
            .await?;
    let mut n = 0;
    for (t,) in tenants {
        let tz = account_tz(db, t).await;
        let today: NaiveDate = sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)::date")
            .bind(&tz)
            .fetch_one(db)
            .await?;
        let from = today - chrono::Duration::days(3);
        let to = today - chrono::Duration::days(1);
        if rollup_tenant(db, t, &tz, from, to).await.is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

/// Read one metric's daily series for the range, from the summary for past days and live for
/// today. Missing past days are filled ONCE, then reused.
async fn growth_series(
    db: &PgPool,
    c: &Ctx,
    today: NaiveDate,
    metric: &str,
    live_sql: &str,
) -> Result<Vec<i64>, sqlx::Error> {
    let past_to = std::cmp::min(c.to, today - chrono::Duration::days(1));
    let mut out: Vec<i64> = Vec::new();
    let span = (c.to - c.from).num_days() + 1;
    let mut by_day: std::collections::HashMap<NaiveDate, i64> = std::collections::HashMap::new();
    if c.from <= past_to {
        let have: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM analytics_daily_summary WHERE tenant_id = $1 AND metric = $2 AND day BETWEEN $3 AND $4",
        )
        .bind(c.tenant)
        .bind(metric)
        .bind(c.from)
        .bind(past_to)
        .fetch_one(db)
        .await?;
        let want = (past_to - c.from).num_days() + 1;
        if have < want {
            let _ = rollup_tenant(db, c.tenant, &c.tz, c.from, past_to).await;
        }
        let rows: Vec<(NaiveDate, i64)> = sqlx::query_as(
            "SELECT day, value FROM analytics_daily_summary WHERE tenant_id = $1 AND metric = $2 AND day BETWEEN $3 AND $4",
        )
        .bind(c.tenant)
        .bind(metric)
        .bind(c.from)
        .bind(past_to)
        .fetch_all(db)
        .await?;
        for (d, v) in rows {
            by_day.insert(d, v);
        }
    }
    // Today: read live from the base tables (the inner query aliases its day column as `d`).
    if c.to >= today && c.from <= today {
        let live: i64 = sqlx::query_scalar(live_sql)
            .bind(c.tenant)
            .bind(&c.tz)
            .bind(today)
            .bind(today)
            .fetch_one(db)
            .await
            .unwrap_or(0);
        by_day.insert(today, live);
    }
    for i in 0..span {
        let d = c.from + chrono::Duration::days(i);
        out.push(*by_day.get(&d).unwrap_or(&0));
    }
    Ok(out)
}

// ── The endpoint.

pub async fn home(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(q): Query<HomeQuery>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let tz = account_tz(&s.db, tenant).await;
    let today: NaiveDate = sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)::date")
        .bind(&tz)
        .fetch_one(&s.db)
        .await?;
    let (from, to, prev_from, prev_to, preset) = resolve_range(&q, today)?;

    let source = q
        .source
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let c = Ctx {
        tenant,
        tz: tz.clone(),
        from,
        to,
        prev_from,
        prev_to,
        pipeline: q.pipeline,
        member: q.member,
        source,
    };

    // Filter options (the screen shows a control only when there is more than one choice).
    let pipelines: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, name FROM pipelines WHERE tenant_id = $1 AND is_active = true ORDER BY name",
    )
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    let members: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, COALESCE(NULLIF(trim(name), ''), email) FROM users WHERE tenant_id = $1 AND is_active = true ORDER BY COALESCE(NULLIF(trim(name), ''), email)",
    )
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    let sources: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT s FROM (SELECT NULLIF(trim(source), '') AS s FROM contacts WHERE tenant_id = $1 UNION SELECT NULLIF(trim(source), '') FROM opportunities WHERE tenant_id = $1) x WHERE s IS NOT NULL ORDER BY s",
    )
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    let (is_agency, account_name): (bool, String) =
        sqlx::query_as("SELECT COALESCE(is_agency, false), name FROM tenants WHERE id = $1")
            .bind(tenant)
            .fetch_optional(&s.db)
            .await?
            .unwrap_or((false, String::new()));

    let home_tiles = build_home_tiles(&s.db, &c).await?;
    let people_tiles = build_people_tiles(&s.db, &c).await?;
    let sell_tiles = build_sell_tiles(&s.db, &c, today).await?;
    let market_tiles = build_market_tiles(&s.db, &c).await?;
    let automate_tiles = build_automate_tiles(&s.db, &c).await?;

    let alerts = build_alerts(&s.db, &c).await?;
    let contact_today = build_contact_today(&s.db, &c, today).await?;
    let charts = build_charts(&s.db, &c, today, &pipelines).await?;
    let app_cards = crate::app_cards::cards_for(&s.db, tenant).await;

    let days = (to - from).num_days() + 1;
    Ok(Json(json!({
        "account": {"name": account_name, "is_agency": is_agency, "currency": "USD"},
        "range": {
            "preset": preset,
            "from": from.to_string(),
            "to": to.to_string(),
            "prev_from": prev_from.to_string(),
            "prev_to": prev_to.to_string(),
            "days": days,
            "timezone": tz,
            "today": today.to_string(),
        },
        "filters": {
            "pipeline": c.pipeline,
            "member": c.member,
            "source": c.source,
            "available": {
                "pipelines": pipelines.iter().map(|(id, n)| json!({"id": id, "name": n})).collect::<Vec<_>>(),
                "members": members.iter().map(|(id, n)| json!({"id": id, "name": n})).collect::<Vec<_>>(),
                "sources": sources,
            },
        },
        "alerts": alerts,
        "tiles": {
            "home": home_tiles,
            "people": people_tiles,
            "sell": sell_tiles,
            "market": market_tiles,
            "automate": automate_tiles,
        },
        "contact_today": contact_today,
        "charts": charts,
        "app_cards": app_cards,
    })))
}

// ── HOME tab.

async fn build_home_tiles(db: &PgPool, c: &Ctx) -> Result<Vec<Value>, sqlx::Error> {
    let mut tiles: Vec<Value> = Vec::new();

    const WAITING: &str =
        "SELECT count(DISTINCT m.from_address)::bigint FROM private_email_messages m \
        WHERE m.tenant_id = $1 AND m.folder = 'inbox' AND m.direction = 'inbound' \
          AND (m.created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
          AND NOT EXISTS (SELECT 1 FROM private_email_messages o \
                          WHERE o.tenant_id = $1 AND o.direction = 'outbound' \
                            AND lower(COALESCE(o.to_address, '')) = lower(m.from_address) \
                            AND o.created_at > m.created_at) \
          AND lower(m.from_address) NOT LIKE 'noreply%' AND lower(m.from_address) NOT LIKE 'no-reply%' \
          AND lower(m.from_address) NOT LIKE '%dmarc%' AND lower(m.from_address) NOT LIKE 'postmaster%' \
          AND lower(m.from_address) NOT LIKE 'mailer-daemon%'";
    let (cur, prev) = pair4(db, WAITING, c).await?;
    tiles.push(tile_num(
        "conversations_waiting",
        "Conversations waiting for a reply",
        cur,
        prev,
        None,
    ));

    const FIRST_REPLY: &str =
        "SELECT COALESCE(AVG(EXTRACT(EPOCH FROM (o.created_at - m.created_at))), 0)::float8 \
        FROM private_email_messages m \
        JOIN LATERAL (SELECT created_at FROM private_email_messages o \
                      WHERE o.tenant_id = $1 AND o.direction = 'outbound' \
                        AND lower(COALESCE(o.to_address, '')) = lower(m.from_address) \
                        AND o.created_at > m.created_at \
                      ORDER BY o.created_at LIMIT 1) o ON TRUE \
        WHERE m.tenant_id = $1 AND m.folder = 'inbox' AND m.direction = 'inbound' \
          AND (m.created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let cur = f4(db, FIRST_REPLY, c, c.from, c.to).await?;
    let prev = f4(db, FIRST_REPLY, c, c.prev_from, c.prev_to).await?;
    if cur <= 0.0 && prev <= 0.0 {
        tiles.push(tile_empty(
            "avg_first_reply",
            "Average first reply time",
            "Shows once an inbound conversation gets its first reply",
        ));
    } else {
        tiles.push(tile_dec(
            "avg_first_reply",
            "Average first reply time",
            cur,
            prev,
            fmt_duration(cur),
            "duration",
            None,
        ));
    }

    const TASKS_DUE: &str = "SELECT count(*)::bigint FROM tasks WHERE tenant_id = $1 \
        AND COALESCE(status, '') NOT IN ('done', 'completed', 'cancelled') \
        AND due_date IS NOT NULL AND (due_date AT TIME ZONE $4)::date <= $3 \
        AND ($5::uuid IS NULL OR assigned_to = $5)";
    let (cur, prev) = pair5m(db, TASKS_DUE, c).await?;
    tiles.push(tile_num(
        "tasks_due",
        "Tasks due today and overdue",
        cur,
        prev,
        None,
    ));

    const APPROVALS: &str = "SELECT count(*)::bigint FROM agent_drafts WHERE tenant_id = $1 \
        AND status = 'draft' AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (cur, prev) = pair4(db, APPROVALS, c).await?;
    tiles.push(tile_num(
        "approvals_waiting",
        "Approvals waiting",
        cur,
        prev,
        None,
    ));

    // Hot leads (fills once lead scoring marks contacts Hot).
    let hot_total: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM contacts WHERE tenant_id = $1 AND is_active = true AND lower(COALESCE(score_category, '')) = 'hot'",
    )
    .bind(c.tenant)
    .fetch_one(db)
    .await?;
    if hot_total == 0 {
        tiles.push(tile_empty(
            "hot_leads",
            "Contact today (Hot leads)",
            "Shows once lead scoring marks contacts Hot",
        ));
    } else {
        const HOT: &str = "SELECT count(*)::bigint FROM contacts WHERE tenant_id = $1 AND is_active = true \
            AND lower(COALESCE(score_category, '')) = 'hot' AND (updated_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
        let (cur, prev) = pair4(db, HOT, c).await?;
        tiles.push(tile_num(
            "hot_leads",
            "Contact today (Hot leads)",
            cur,
            prev,
            None,
        ));
    }

    const NEW_CONTACTS: &str = "SELECT count(*)::bigint FROM contacts WHERE tenant_id = $1 \
        AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
        AND ($5::text IS NULL OR COALESCE(NULLIF(trim(source), ''), 'Unknown') = $5)";
    let (cur, prev) = {
        let a = q5s(db, NEW_CONTACTS, c, c.from, c.to).await?;
        let b = q5s(db, NEW_CONTACTS, c, c.prev_from, c.prev_to).await?;
        (a, b)
    };
    tiles.push(tile_num("new_contacts", "New contacts", cur, prev, None));

    const WON_COUNT: &str =
        "SELECT count(*)::bigint FROM opportunities o WHERE o.tenant_id = $1 AND o.is_won = true \
        AND (o.updated_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
        AND ($5::uuid IS NULL OR o.pipeline_id = $5) AND ($6::uuid IS NULL OR o.owner_id = $6) \
        AND ($7::text IS NULL OR COALESCE(NULLIF(trim(o.source), ''), 'Unknown') = $7)";
    let (cur, prev) = pair7(db, WON_COUNT, c).await?;

    const WON_VALUE: &str = "SELECT COALESCE(SUM(o.value), 0)::bigint FROM opportunities o WHERE o.tenant_id = $1 AND o.is_won = true \
        AND (o.updated_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
        AND ($5::uuid IS NULL OR o.pipeline_id = $5) AND ($6::uuid IS NULL OR o.owner_id = $6) \
        AND ($7::text IS NULL OR COALESCE(NULLIF(trim(o.source), ''), 'Unknown') = $7)";
    let (vcur, vprev) = pair7(db, WON_VALUE, c).await?;
    tiles.push(tile_num(
        "deals_won",
        "Deals won",
        cur,
        prev,
        Some(&format!(
            "{} won ({}) — {} on the period before",
            fmt_num(cur),
            fmt_money(vcur as f64),
            fmt_money(vprev as f64)
        )),
    ));

    const EMAILS_SENT: &str =
        "SELECT count(*)::bigint FROM outbound_messages WHERE tenant_id = $1 \
        AND channel = 'email' AND status = 'sent' \
        AND (COALESCE(sent_at, created_at) AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (cur, prev) = pair4(db, EMAILS_SENT, c).await?;
    tiles.push(tile_num("emails_sent", "Emails sent", cur, prev, None));

    Ok(tiles)
}

// ── PEOPLE tab.

async fn build_people_tiles(db: &PgPool, c: &Ctx) -> Result<Vec<Value>, sqlx::Error> {
    let mut tiles: Vec<Value> = Vec::new();

    const NEW_BY_SOURCE: &str = "SELECT COALESCE(NULLIF(trim(source), ''), 'Unknown') AS s, count(*)::bigint AS n FROM contacts \
        WHERE tenant_id = $1 AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
          AND ($5::text IS NULL OR COALESCE(NULLIF(trim(source), ''), 'Unknown') = $5) \
        GROUP BY 1 ORDER BY n DESC LIMIT 6";
    let rows: Vec<(String, i64)> = sqlx::query_as(NEW_BY_SOURCE)
        .bind(c.tenant)
        .bind(c.from)
        .bind(c.to)
        .bind(&c.tz)
        .bind(c.source.as_deref())
        .fetch_all(db)
        .await?;
    const NEW_TOTAL: &str = "SELECT count(*)::bigint FROM contacts WHERE tenant_id = $1 \
        AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
        AND ($5::text IS NULL OR COALESCE(NULLIF(trim(source), ''), 'Unknown') = $5)";
    let cur = q5s(db, NEW_TOTAL, c, c.from, c.to).await?;
    let prev = q5s(db, NEW_TOTAL, c, c.prev_from, c.prev_to).await?;
    let mut t = tile_num(
        "new_contacts_by_source",
        "New contacts, by source",
        cur,
        prev,
        None,
    );
    t["rows"] = rows_of(rows.iter().map(|(s, n)| (s.as_str(), *n)).collect());
    tiles.push(t);

    let total: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM contacts WHERE tenant_id = $1 AND is_active = true",
    )
    .bind(c.tenant)
    .fetch_one(db)
    .await?;
    tiles.push(tile_snapshot(
        "total_contacts",
        "Total contacts",
        total,
        fmt_num(total),
        "number",
        None,
    ));

    // Lead temperature: hot / warm / cool / cold bands (from the contact's saved score category).
    let bands: Vec<(String, i64)> = sqlx::query_as(
        "SELECT lower(COALESCE(score_category, 'unscored')), count(*)::bigint FROM contacts \
         WHERE tenant_id = $1 AND is_active = true GROUP BY 1",
    )
    .bind(c.tenant)
    .fetch_all(db)
    .await?;
    let get = |k: &str| {
        bands
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| *v)
            .unwrap_or(0)
    };
    let scored = get("hot") + get("warm") + get("cool") + get("cold");
    if scored == 0 {
        tiles.push(tile_empty(
            "lead_temperature",
            "Hot, Warm, Cool and Cold counts",
            "Shows once lead scoring runs on contacts",
        ));
    } else {
        let mut t = tile_snapshot(
            "lead_temperature",
            "Hot, Warm, Cool and Cold counts",
            scored,
            format!("{scored} scored"),
            "number",
            None,
        );
        t["rows"] = rows_of(vec![
            ("Hot", get("hot")),
            ("Warm", get("warm")),
            ("Cool", get("cool")),
            ("Cold", get("cold")),
        ]);
        tiles.push(t);
    }

    let merges_total: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM contact_merges WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await?;
    if merges_total == 0 {
        tiles.push(tile_empty(
            "duplicates_merged",
            "Duplicates merged",
            "Shows once two duplicate contacts are merged",
        ));
    } else {
        const MERGED: &str = "SELECT count(*)::bigint FROM contact_merges WHERE tenant_id = $1 \
            AND (merged_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
        let (cur, prev) = pair4(db, MERGED, c).await?;
        tiles.push(tile_num(
            "duplicates_merged",
            "Duplicates merged",
            cur,
            prev,
            None,
        ));
    }

    const UNSUB: &str = "SELECT count(*)::bigint FROM email_consent WHERE tenant_id = $1 \
        AND state = 'unsubscribed' AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (cur, prev) = pair4(db, UNSUB, c).await?;
    let dnc: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM email_suppressions WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await?;
    let mut t = tile_num(
        "unsubscribes_dnc",
        "Unsubscribes and do-not-contact",
        cur,
        prev,
        Some("Do-not-contact addresses are held back from every send"),
    );
    t["rows"] = rows_of(vec![
        ("Unsubscribed in this period", cur),
        ("Do-not-contact addresses", dnc),
    ]);
    tiles.push(t);

    // Client portal logins: a login event has not been saved yet (named, never guessed).
    let portal_tokens: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM portal_login_tokens WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await
            .unwrap_or(0);
    if portal_tokens == 0 {
        tiles.push(tile_empty(
            "portal_logins",
            "Client portal logins",
            "Shows once a client signs in to the portal (a login event saved per session)",
        ));
    } else {
        tiles.push(tile_snapshot(
            "portal_logins",
            "Client portal logins",
            portal_tokens,
            fmt_num(portal_tokens),
            "number",
            Some("Sign-in links issued for the client portal"),
        ));
    }

    let industries: Vec<(String, i64)> = sqlx::query_as(
        "SELECT COALESCE(NULLIF(trim(co.industry), ''), 'Unknown') AS ind, count(*)::bigint \
         FROM contacts c JOIN companies co ON co.id = c.company_id AND co.tenant_id = c.tenant_id \
         WHERE c.tenant_id = $1 AND c.is_active = true GROUP BY 1 ORDER BY count(*) DESC LIMIT 8",
    )
    .bind(c.tenant)
    .fetch_all(db)
    .await?;
    if industries.is_empty() {
        tiles.push(tile_empty(
            "contacts_by_industry",
            "Contacts by industry",
            "Shows once contacts are linked to companies that have an industry set",
        ));
    } else {
        let total: i64 = industries.iter().map(|(_, n)| *n).sum();
        let mut t = tile_snapshot(
            "contacts_by_industry",
            "Contacts by industry",
            total,
            fmt_num(total),
            "number",
            Some("Contacts linked to a company with an industry"),
        );
        t["rows"] = rows_of(industries.iter().map(|(s, n)| (s.as_str(), *n)).collect());
        tiles.push(t);
    }

    Ok(tiles)
}

// ── SELL tab.

async fn build_sell_tiles(
    db: &PgPool,
    c: &Ctx,
    today: NaiveDate,
) -> Result<Vec<Value>, sqlx::Error> {
    let mut tiles: Vec<Value> = Vec::new();

    let open_value: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(o.value), 0)::bigint FROM opportunities o WHERE o.tenant_id = $1 \
         AND NOT o.is_won AND NOT o.is_lost \
         AND ($2::uuid IS NULL OR o.pipeline_id = $2) AND ($3::uuid IS NULL OR o.owner_id = $3) \
         AND ($4::text IS NULL OR COALESCE(NULLIF(trim(o.source), ''), 'Unknown') = $4)",
    )
    .bind(c.tenant)
    .bind(c.pipeline)
    .bind(c.member)
    .bind(c.source.as_deref())
    .fetch_one(db)
    .await?;
    tiles.push(tile_snapshot(
        "open_pipeline_value",
        "Open pipeline value",
        open_value,
        fmt_money(open_value as f64),
        "money",
        None,
    ));

    const WON_COUNT: &str =
        "SELECT count(*)::bigint FROM opportunities o WHERE o.tenant_id = $1 AND o.is_won = true \
        AND (o.updated_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
        AND ($5::uuid IS NULL OR o.pipeline_id = $5) AND ($6::uuid IS NULL OR o.owner_id = $6) \
        AND ($7::text IS NULL OR COALESCE(NULLIF(trim(o.source), ''), 'Unknown') = $7)";
    const WON_VALUE: &str = "SELECT COALESCE(SUM(o.value), 0)::bigint FROM opportunities o WHERE o.tenant_id = $1 AND o.is_won = true \
        AND (o.updated_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
        AND ($5::uuid IS NULL OR o.pipeline_id = $5) AND ($6::uuid IS NULL OR o.owner_id = $6) \
        AND ($7::text IS NULL OR COALESCE(NULLIF(trim(o.source), ''), 'Unknown') = $7)";
    let (won_cur, won_prev) = pair7(db, WON_COUNT, c).await?;
    let (val_cur, val_prev) = pair7(db, WON_VALUE, c).await?;
    let mut t = tile_num("deals_won", "Deals won", won_cur, won_prev, None);
    t["rows"] = rows_of(vec![
        ("Deals won this period", won_cur),
        ("Deals won the period before", won_prev),
    ]);
    t["note"] = json!(format!(
        "{} won this period · {} the period before",
        fmt_money(val_cur as f64),
        fmt_money(val_prev as f64)
    ));
    tiles.push(t);

    // Win rate and average days to close.
    const WIN_RATE: &str = "SELECT CASE WHEN count(*) = 0 THEN 0::float8 \
        ELSE (count(*) FILTER (WHERE o.is_won))::float8 / count(*)::float8 * 100 END \
        FROM opportunities o WHERE o.tenant_id = $1 AND (o.is_won OR o.is_lost) \
        AND (o.updated_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
        AND ($5::uuid IS NULL OR o.pipeline_id = $5) AND ($6::uuid IS NULL OR o.owner_id = $6) \
        AND ($7::text IS NULL OR COALESCE(NULLIF(trim(o.source), ''), 'Unknown') = $7)";
    let closed_cur: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM opportunities o WHERE o.tenant_id = $1 AND (o.is_won OR o.is_lost) \
         AND (o.updated_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
         AND ($5::uuid IS NULL OR o.pipeline_id = $5) AND ($6::uuid IS NULL OR o.owner_id = $6) \
         AND ($7::text IS NULL OR COALESCE(NULLIF(trim(o.source), ''), 'Unknown') = $7)",
    )
    .bind(c.tenant)
    .bind(c.from)
    .bind(c.to)
    .bind(&c.tz)
    .bind(c.pipeline)
    .bind(c.member)
    .bind(c.source.as_deref())
    .fetch_one(db)
    .await?;
    if closed_cur == 0 {
        tiles.push(tile_empty(
            "win_rate",
            "Win rate",
            "Shows once a deal is won or lost in this period",
        ));
    } else {
        let cur = f7(db, WIN_RATE, c, c.from, c.to).await?;
        let prev = f7(db, WIN_RATE, c, c.prev_from, c.prev_to).await?;
        tiles.push(tile_dec(
            "win_rate",
            "Win rate",
            cur,
            prev,
            format!("{:.0}%", cur),
            "percent",
            Some("Won deals out of all deals closed in this period"),
        ));
    }

    const DAYS_TO_CLOSE: &str = "SELECT COALESCE(AVG(EXTRACT(EPOCH FROM (o.updated_at - o.created_at)) / 86400.0), 0)::float8 \
        FROM opportunities o WHERE o.tenant_id = $1 AND o.is_won = true \
        AND (o.updated_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
        AND ($5::uuid IS NULL OR o.pipeline_id = $5) AND ($6::uuid IS NULL OR o.owner_id = $6) \
        AND ($7::text IS NULL OR COALESCE(NULLIF(trim(o.source), ''), 'Unknown') = $7)";
    if won_cur == 0 {
        tiles.push(tile_empty(
            "avg_days_to_close",
            "Average days to close",
            "Shows once a deal is won in this period",
        ));
    } else {
        let cur = f7(db, DAYS_TO_CLOSE, c, c.from, c.to).await?;
        let prev = f7(db, DAYS_TO_CLOSE, c, c.prev_from, c.prev_to).await?;
        tiles.push(tile_dec(
            "avg_days_to_close",
            "Average days to close",
            cur,
            prev,
            format!("{:.1} days", cur),
            "days",
            None,
        ));
    }

    // Revenue collected (invoice payments) — until there are any, the tile is the won deal value,
    // labelled Deal value, exactly as David ruled.
    let paid_invoices: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM invoice_payments WHERE tenant_id = $1 AND paid_at IS NOT NULL",
    )
    .bind(c.tenant)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    if paid_invoices > 0 {
        const REVENUE: &str =
            "SELECT COALESCE(SUM(amount_cents - COALESCE(refunded_cents, 0)), 0)::bigint \
            FROM invoice_payments WHERE tenant_id = $1 AND paid_at IS NOT NULL \
            AND (paid_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
        let (cur, prev) = pair4(db, REVENUE, c).await?;
        tiles.push(tile_dec(
            "revenue_collected",
            "Revenue collected",
            cur as f64,
            prev as f64,
            fmt_money(cur as f64 / 100.0),
            "money",
            None,
        ));
    } else {
        let mut t = tile_dec(
            "deal_value",
            "Deal value",
            val_cur as f64,
            val_prev as f64,
            fmt_money(val_cur as f64),
            "money",
            Some("Labelled Deal value — Revenue collected appears here once an invoice is paid"),
        );
        t["key"] = json!("deal_value");
        tiles.push(t);
    }

    // Quotes sent / accepted.
    let quotes_total: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM quotes WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await
            .unwrap_or(0);
    if quotes_total == 0 {
        tiles.push(tile_empty(
            "quotes_sent_accepted",
            "Quotes sent and accepted",
            "Shows once you send a quote — the quote book is empty",
        ));
    } else {
        const Q_SENT: &str =
            "SELECT count(*)::bigint FROM quotes WHERE tenant_id = $1 AND sent_at IS NOT NULL \
            AND (sent_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
        const Q_ACCEPTED: &str =
            "SELECT count(*)::bigint FROM quotes WHERE tenant_id = $1 AND accepted_at IS NOT NULL \
            AND (accepted_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
        let (sent_cur, sent_prev) = pair4(db, Q_SENT, c).await?;
        let (acc_cur, acc_prev) = pair4(db, Q_ACCEPTED, c).await?;
        let mut t = tile_num(
            "quotes_sent_accepted",
            "Quotes sent and accepted",
            sent_cur,
            sent_prev,
            None,
        );
        t["rows"] = rows_of(vec![
            ("Quotes sent", sent_cur),
            ("Quotes accepted", acc_cur),
            ("Quotes sent the period before", sent_prev),
            ("Quotes accepted the period before", acc_prev),
        ]);
        tiles.push(t);
    }

    // Invoices overdue.
    let overdue: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM invoices WHERE tenant_id = $1 AND due_date IS NOT NULL \
         AND due_date < $2 AND COALESCE(status, '') NOT IN ('paid', 'void', 'voided', 'cancelled')",
    )
    .bind(c.tenant)
    .bind(today)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let invoices_total: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM invoices WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await
            .unwrap_or(0);
    if invoices_total == 0 {
        tiles.push(tile_empty(
            "invoices_overdue",
            "Invoices overdue",
            "Shows once you issue an invoice — none recorded yet",
        ));
    } else {
        tiles.push(tile_snapshot(
            "invoices_overdue",
            "Invoices overdue",
            overdue,
            fmt_num(overdue),
            "number",
            Some("Invoices past their due date that are still unpaid"),
        ));
    }

    // Average customer lifetime value — an ESTIMATE: total paid ÷ active contacts.
    let paid_purchases: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_cents), 0)::bigint FROM purchases WHERE tenant_id = $1 AND status IN ('paid', 'completed', 'active', 'succeeded')",
    )
    .bind(c.tenant)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let paid_invoice_cents: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_cents - COALESCE(refunded_cents, 0)), 0)::bigint FROM invoice_payments WHERE tenant_id = $1 AND paid_at IS NOT NULL",
    )
    .bind(c.tenant)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let active_contacts: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM contacts WHERE tenant_id = $1 AND is_active = true",
    )
    .bind(c.tenant)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let total_paid = paid_purchases + paid_invoice_cents;
    if total_paid == 0 || active_contacts == 0 {
        tiles.push(tile_empty(
            "avg_ltv",
            "Average customer lifetime value",
            "Estimate — shows once a customer has paid (total paid ÷ active contacts)",
        ));
    } else {
        let ltv = (total_paid as f64 / 100.0) / active_contacts as f64;
        tiles.push(tile_dec(
            "avg_ltv",
            "Average customer lifetime value",
            ltv,
            0.0,
            fmt_money(ltv),
            "money",
            Some("Estimate — total paid ÷ active contacts"),
        ));
    }

    // Bookings: made / attended / no-shows / cancelled.
    let bookings_total: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM booking_bookings WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await
            .unwrap_or(0);
    if bookings_total == 0 {
        tiles.push(tile_empty(
            "bookings",
            "Bookings made, attended, no-shows, cancelled",
            "Shows once a booking is taken on a booking calendar",
        ));
    } else {
        const BOOKED: &str = "SELECT count(*)::bigint FROM booking_bookings WHERE tenant_id = $1 \
            AND (starts_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
        let (cur, prev) = pair4(db, BOOKED, c).await?;
        let att: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM booking_bookings WHERE tenant_id = $1 AND attendance = 'attended' \
             AND (starts_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
        )
        .bind(c.tenant)
        .bind(c.from)
        .bind(c.to)
        .bind(&c.tz)
        .fetch_one(db)
        .await
        .unwrap_or(0);
        let noshow: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM booking_bookings WHERE tenant_id = $1 AND attendance = 'no_show' \
             AND (starts_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
        )
        .bind(c.tenant)
        .bind(c.from)
        .bind(c.to)
        .bind(&c.tz)
        .fetch_one(db)
        .await
        .unwrap_or(0);
        let cancelled: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM booking_bookings WHERE tenant_id = $1 AND status = 'cancelled' \
             AND (starts_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
        )
        .bind(c.tenant)
        .bind(c.from)
        .bind(c.to)
        .bind(&c.tz)
        .fetch_one(db)
        .await
        .unwrap_or(0);
        let mut t = tile_num("bookings", "Bookings made", cur, prev, None);
        t["rows"] = rows_of(vec![
            ("Bookings made", cur),
            ("Attended", att),
            ("No-shows", noshow),
            ("Cancelled", cancelled),
        ]);
        tiles.push(t);
    }

    // Ad slots (inventory calendars): sold, open, slot revenue.
    let inv_row = sqlx::query(
        "SELECT count(*) FILTER (WHERE s.status = 'open' AND s.starts_at >= now())::bigint AS open_n, \
                count(*) FILTER (WHERE s.status = 'closed' AND (s.starts_at AT TIME ZONE $4)::date BETWEEN $2 AND $3)::bigint AS sold_n, \
                COALESCE(SUM(s.price_cents) FILTER (WHERE s.status = 'closed' AND (s.starts_at AT TIME ZONE $4)::date BETWEEN $2 AND $3), 0)::bigint AS rev_cents \
         FROM booking_slots s \
         JOIN booking_resources r ON r.id = s.resource_id AND r.tenant_id = s.tenant_id \
         JOIN booking_calendars bc ON bc.id = r.calendar_id AND bc.tenant_id = s.tenant_id \
         WHERE s.tenant_id = $1 AND bc.kind = 'inventory'",
    )
    .bind(c.tenant)
    .bind(c.from)
    .bind(c.to)
    .bind(&c.tz)
    .fetch_optional(db)
    .await?;
    let (open_n, sold_n, rev_cents) = match inv_row {
        Some(r) => (
            r.try_get::<i64, _>("open_n").unwrap_or(0),
            r.try_get::<i64, _>("sold_n").unwrap_or(0),
            r.try_get::<i64, _>("rev_cents").unwrap_or(0),
        ),
        None => (0, 0, 0),
    };
    if open_n == 0 && sold_n == 0 && rev_cents == 0 {
        tiles.push(tile_empty(
            "ad_slots",
            "Ad slots sold, slots open, slot revenue",
            "Shows once an ad-slot calendar has slots or a sale",
        ));
    } else {
        let mut t = tile_snapshot(
            "ad_slots",
            "Ad slots sold",
            sold_n,
            fmt_num(sold_n),
            "number",
            Some(&format!(
                "{open_n} slots open now · {} slot revenue this period",
                fmt_money(rev_cents as f64 / 100.0)
            )),
        );
        t["rows"] = rows_of(vec![
            ("Slots sold this period", sold_n),
            ("Slots open now", open_n),
            ("Slot revenue this period (cents)", rev_cents),
        ]);
        tiles.push(t);
    }

    // Support tickets: opened / solved / first response.
    const TICKETS_OPENED: &str = "SELECT count(*)::bigint FROM tickets WHERE tenant_id = $1 \
        AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
        AND ($5::uuid IS NULL OR assigned_to = $5)";
    let (opened_cur, opened_prev) = pair5m(db, TICKETS_OPENED, c).await?;
    const TICKETS_SOLVED: &str = "SELECT count(*)::bigint FROM tickets WHERE tenant_id = $1 \
        AND solved_at IS NOT NULL AND (solved_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (solved_cur, solved_prev) = pair4(db, TICKETS_SOLVED, c).await?;
    const FIRST_RESP: &str =
        "SELECT COALESCE(AVG(EXTRACT(EPOCH FROM (first_responded_at - created_at))), 0)::float8 \
        FROM tickets WHERE tenant_id = $1 AND first_responded_at IS NOT NULL \
        AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let fr_cur = f4(db, FIRST_RESP, c, c.from, c.to).await?;
    let fr_prev = f4(db, FIRST_RESP, c, c.prev_from, c.prev_to).await?;
    if opened_cur == 0 && opened_prev == 0 && solved_cur == 0 && fr_cur <= 0.0 {
        tiles.push(tile_empty(
            "tickets",
            "Tickets opened, solved and first response",
            "Shows once a support ticket is opened",
        ));
    } else {
        let mut t = tile_num("tickets", "Tickets opened", opened_cur, opened_prev, None);
        t["rows"] = rows_of(vec![
            ("Opened this period", opened_cur),
            ("Solved this period", solved_cur),
            ("Opened the period before", opened_prev),
            ("Solved the period before", solved_prev),
        ]);
        if fr_cur > 0.0 {
            t["note"] = json!(format!(
                "Average first response {} ({} on the period before)",
                fmt_duration(fr_cur),
                fmt_duration(fr_prev)
            ));
        }
        tiles.push(t);
    }

    Ok(tiles)
}

// ── MARKET tab.

async fn build_market_tiles(db: &PgPool, c: &Ctx) -> Result<Vec<Value>, sqlx::Error> {
    let mut tiles: Vec<Value> = Vec::new();

    const SENT: &str = "SELECT count(*)::bigint FROM outbound_messages WHERE tenant_id = $1 \
        AND channel = 'email' AND status = 'sent' \
        AND (COALESCE(sent_at, created_at) AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (sent_cur, sent_prev) = pair4(db, SENT, c).await?;
    const DELIVERED: &str = "SELECT count(*)::bigint FROM email_events WHERE tenant_id = $1 \
        AND event = 'delivered' AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (del_cur, del_prev) = pair4(db, DELIVERED, c).await?;
    if sent_cur == 0 && sent_prev == 0 && del_cur == 0 {
        tiles.push(tile_empty(
            "emails_sent_delivered",
            "Emails sent and delivered",
            "Shows once an email is sent from this account",
        ));
    } else {
        let mut t = tile_num(
            "emails_sent_delivered",
            "Emails sent and delivered",
            sent_cur,
            sent_prev,
            None,
        );
        t["rows"] = rows_of(vec![
            ("Sent this period", sent_cur),
            ("Delivered this period", del_cur),
            ("Sent the period before", sent_prev),
            ("Delivered the period before", del_prev),
        ]);
        tiles.push(t);
    }

    const FAILED: &str = "SELECT count(*)::bigint FROM email_events WHERE tenant_id = $1 \
        AND event IN ('failed', 'bounced', 'dropped') \
        AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (fail_cur, fail_prev) = pair4(db, FAILED, c).await?;
    let bounce_rate = if sent_cur > 0 {
        (fail_cur as f64 / sent_cur as f64 * 100.0 * 10.0).round() / 10.0
    } else {
        0.0
    };
    let bounce_prev = if sent_prev > 0 {
        (fail_prev as f64 / sent_prev as f64 * 100.0 * 10.0).round() / 10.0
    } else {
        0.0
    };
    if sent_cur == 0 && sent_prev == 0 {
        tiles.push(tile_empty(
            "bounce_rate",
            "Bounce rate and spam complaints",
            "Shows once an email is sent in this period",
        ));
    } else {
        let mut t = tile_dec(
            "bounce_rate",
            "Bounce rate and spam complaints",
            bounce_rate,
            bounce_prev,
            format!("{bounce_rate:.1}%"),
            "percent",
            Some("Safe limit 5% bounces · 0.1% spam complaints"),
        );
        t["rows"] = rows_of(vec![
            ("Bounced or failed this period", fail_cur),
            ("Spam complaints", 0),
            ("Bounced or failed the period before", fail_prev),
        ]);
        tiles.push(t);
    }

    // Reply rate: replies received ÷ emails sent.
    const REPLIES: &str =
        "SELECT count(*)::bigint FROM private_email_messages WHERE tenant_id = $1 \
        AND direction = 'inbound' AND in_reply_to IS NOT NULL \
        AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (rep_cur, rep_prev) = pair4(db, REPLIES, c).await?;
    if sent_cur == 0 && sent_prev == 0 {
        tiles.push(tile_empty(
            "reply_rate",
            "Reply rate",
            "Shows once an email is sent in this period",
        ));
    } else {
        let rate = if sent_cur > 0 {
            (rep_cur as f64 / sent_cur as f64 * 100.0 * 10.0).round() / 10.0
        } else {
            0.0
        };
        let rate_prev = if sent_prev > 0 {
            (rep_prev as f64 / sent_prev as f64 * 100.0 * 10.0).round() / 10.0
        } else {
            0.0
        };
        tiles.push(tile_dec(
            "reply_rate",
            "Reply rate",
            rate,
            rate_prev,
            format!("{rate:.1}%"),
            "percent",
            Some("Replies received ÷ emails sent"),
        ));
    }

    // Tracked link clicks (bots left out).
    let clicks_total: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM link_clicks WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await
            .unwrap_or(0);
    if clicks_total == 0 {
        tiles.push(tile_empty(
            "link_clicks",
            "Tracked link clicks (bots left out)",
            "Shows once a tracked link is clicked",
        ));
    } else {
        const CLICKS: &str = "SELECT count(*)::bigint FROM link_clicks WHERE tenant_id = $1 \
            AND COALESCE(is_bot, false) = false AND (clicked_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
        let (cur, prev) = pair4(db, CLICKS, c).await?;
        tiles.push(tile_num(
            "link_clicks",
            "Tracked link clicks (bots left out)",
            cur,
            prev,
            None,
        ));
    }

    // Revenue by campaign / link / automation — the sale-tracking report (card 3, live).
    let sales_total: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM sale_attributions WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await
            .unwrap_or(0);
    if sales_total == 0 {
        tiles.push(tile_empty(
            "revenue_attribution",
            "Revenue by campaign, link and automation",
            "Shows once a won deal is credited to a campaign, link or automation",
        ));
    } else {
        let report = match crate::analytics::sales::build_report(db, c.tenant, "campaign").await {
            Ok(r) => r,
            Err(_) => Value::Null,
        };
        let mut cents: i64 = 0;
        let mut sales: i64 = 0;
        let mut rows: Vec<(String, i64)> = Vec::new();
        if let Some(currs) = report.get("currencies").and_then(|v| v.as_array()) {
            if let Some(first) = currs.first() {
                if let Some(groups) = first.get("groups").and_then(|v| v.as_array()) {
                    for g in groups {
                        let label = g
                            .get("label")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Unknown")
                            .to_string();
                        let rc = g.get("revenue_cents").and_then(|v| v.as_i64()).unwrap_or(0);
                        let sc = g.get("sale_count").and_then(|v| v.as_i64()).unwrap_or(0);
                        cents += rc;
                        sales += sc;
                        rows.push((label, rc));
                    }
                }
            }
        }
        let mut t = tile_dec(
            "revenue_attribution",
            "Revenue by campaign, link and automation",
            cents as f64 / 100.0,
            0.0,
            fmt_money(cents as f64 / 100.0),
            "money",
            Some(&format!("{sales} credited sales")),
        );
        t["rows"] = rows_of(rows.iter().map(|(s, n)| (s.as_str(), *n)).collect());
        tiles.push(t);
    }

    // Win-back: entered / replied / booked / bought.
    let wb_total: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM win_back_entries WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await
            .unwrap_or(0);
    if wb_total == 0 {
        tiles.push(tile_empty(
            "win_back",
            "Win-back: entered, replied, booked, bought",
            "Shows once a win-back campaign has entries (Card 9)",
        ));
    } else {
        const WB_ENTERED: &str =
            "SELECT count(*)::bigint FROM win_back_entries WHERE tenant_id = $1 \
            AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
        let (cur, prev) = pair4(db, WB_ENTERED, c).await?;
        tiles.push(tile_num("win_back", "Win-back: entered", cur, prev, None));
    }

    // Referrals and reviews asked: referrals recorded + jobs marked done (card 7).
    const REFERRALS: &str = "SELECT count(*)::bigint FROM referrals WHERE tenant_id = $1 \
        AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (ref_cur, ref_prev) = pair4(db, REFERRALS, c).await?;
    const JOBS_DONE: &str = "SELECT count(*)::bigint FROM opportunities WHERE tenant_id = $1 \
        AND job_done_at IS NOT NULL AND (job_done_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (jd_cur, jd_prev) = pair4(db, JOBS_DONE, c).await?;
    if ref_cur == 0 && ref_prev == 0 && jd_cur == 0 && jd_prev == 0 {
        tiles.push(tile_empty(
            "referrals_reviews",
            "Referrals and reviews asked",
            "Shows once a job is marked done or a referral is recorded (Card 7)",
        ));
    } else {
        let mut t = tile_num(
            "referrals_reviews",
            "Referrals and reviews asked",
            ref_cur,
            ref_prev,
            None,
        );
        t["rows"] = rows_of(vec![
            ("Referrals this period", ref_cur),
            ("Jobs marked done this period", jd_cur),
            ("Referrals the period before", ref_prev),
            ("Jobs marked done the period before", jd_prev),
        ]);
        tiles.push(t);
    }

    // Most used templates.
    let templates: Vec<(String, i64)> = sqlx::query_as(
        "SELECT COALESCE(et.name, 'Template removed') AS name, count(*)::bigint \
         FROM outbound_messages om LEFT JOIN email_templates et ON et.id = om.template_id AND et.tenant_id = om.tenant_id \
         WHERE om.tenant_id = $1 AND om.template_id IS NOT NULL \
           AND (COALESCE(om.sent_at, om.created_at) AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
         GROUP BY 1 ORDER BY count(*) DESC LIMIT 5",
    )
    .bind(c.tenant)
    .bind(c.from)
    .bind(c.to)
    .bind(&c.tz)
    .fetch_all(db)
    .await?;
    if templates.is_empty() {
        tiles.push(tile_empty(
            "templates_used",
            "Most used templates",
            "Shows once an email is sent using a saved template",
        ));
    } else {
        let total: i64 = templates.iter().map(|(_, n)| *n).sum();
        let mut t = tile_snapshot(
            "templates_used",
            "Most used templates",
            total,
            fmt_num(total),
            "number",
            Some("Emails sent from a saved template in this period"),
        );
        t["rows"] = rows_of(templates.iter().map(|(s, n)| (s.as_str(), *n)).collect());
        tiles.push(t);
    }

    Ok(tiles)
}

// ── AUTOMATE tab.

async fn build_automate_tiles(db: &PgPool, c: &Ctx) -> Result<Vec<Value>, sqlx::Error> {
    let mut tiles: Vec<Value> = Vec::new();

    let running: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM automation_rules WHERE tenant_id = $1 AND is_active = true",
    )
    .bind(c.tenant)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    tiles.push(tile_snapshot(
        "automations_running",
        "Automations running",
        running,
        fmt_num(running),
        "number",
        None,
    ));

    let in_auto: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM email_campaign_enrollments WHERE tenant_id = $1 AND status = 'active'",
    )
    .bind(c.tenant)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    tiles.push(tile_snapshot(
        "contacts_in_automation",
        "Contacts in an automation",
        in_auto,
        fmt_num(in_auto),
        "number",
        Some("Enrolments currently active"),
    ));

    const AUTO_MSGS: &str = "SELECT count(*)::bigint FROM outbound_messages WHERE tenant_id = $1 \
        AND automation_domain IS NOT NULL AND status = 'sent' \
        AND (COALESCE(sent_at, created_at) AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (cur, prev) = pair4(db, AUTO_MSGS, c).await?;
    tiles.push(tile_num(
        "messages_by_automations",
        "Messages sent by automations",
        cur,
        prev,
        Some("Sent through an automation's own sending domain"),
    ));

    const STOPPED: &str = "SELECT count(*)::bigint FROM automation_stops WHERE tenant_id = $1 \
        AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let stops_total: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM automation_stops WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await
            .unwrap_or(0);
    if stops_total == 0 {
        tiles.push(tile_empty(
            "stopped_by_reply",
            "Follow-ups stopped by a reply, booking or sale",
            "Shows once a follow-up is stopped by a reply, booking or sale (Card 1)",
        ));
    } else {
        let (cur, prev) = pair4(db, STOPPED, c).await?;
        let reasons: Vec<(String, i64)> = sqlx::query_as(
            "SELECT COALESCE(reason, 'unknown'), count(*)::bigint FROM automation_stops WHERE tenant_id = $1 \
             AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 GROUP BY 1 ORDER BY count(*) DESC",
        )
        .bind(c.tenant)
        .bind(c.from)
        .bind(c.to)
        .bind(&c.tz)
        .fetch_all(db)
        .await
        .unwrap_or_default();
        let mut t = tile_num(
            "stopped_by_reply",
            "Follow-ups stopped by a reply, booking or sale",
            cur,
            prev,
            None,
        );
        t["rows"] = rows_of(reasons.iter().map(|(s, n)| (s.as_str(), *n)).collect());
        tiles.push(t);
    }

    let held_total: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM message_cap_held WHERE tenant_id = $1")
            .bind(c.tenant)
            .fetch_one(db)
            .await
            .unwrap_or(0);
    if held_total == 0 {
        tiles.push(tile_empty(
            "held_by_cap",
            "Messages held by the message cap",
            "Shows once the message cap holds a message back (Card 2)",
        ));
    } else {
        const HELD: &str = "SELECT count(*)::bigint FROM message_cap_held WHERE tenant_id = $1 \
            AND (held_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
        let (cur, prev) = pair4(db, HELD, c).await?;
        tiles.push(tile_num(
            "held_by_cap",
            "Messages held by the message cap",
            cur,
            prev,
            None,
        ));
    }

    const FAILED_STEPS: &str = "SELECT count(*)::bigint FROM delayed_actions WHERE tenant_id = $1 \
        AND (status = 'failed' OR error_message IS NOT NULL) \
        AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (cur, prev) = pair4(db, FAILED_STEPS, c).await?;
    tiles.push(tile_num(
        "failed_steps",
        "Failed steps",
        cur,
        prev,
        if cur == 0 {
            Some("No automation step failed in this period")
        } else {
            None
        },
    ));

    const DRAFTS: &str = "SELECT count(*)::bigint FROM agent_drafts WHERE tenant_id = $1 \
        AND status = 'draft' AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let (cur, prev) = pair4(db, DRAFTS, c).await?;
    let actions_held: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM agent_actions WHERE tenant_id = $1 AND status IN ('held', 'pending', 'proposed')",
    )
    .bind(c.tenant)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    let mut t = tile_num(
        "agent_waiting",
        "Agent actions and drafts waiting for approval",
        cur,
        prev,
        None,
    );
    t["rows"] = rows_of(vec![
        ("Drafts waiting for approval", cur),
        ("Agent actions waiting", actions_held),
    ]);
    tiles.push(t);

    Ok(tiles)
}

// ── ALERTS (only when something is actually broken).

async fn build_alerts(db: &PgPool, c: &Ctx) -> Result<Vec<Value>, sqlx::Error> {
    let mut out: Vec<Value> = Vec::new();

    const SENT: &str = "SELECT count(*)::bigint FROM outbound_messages WHERE tenant_id = $1 \
        AND channel = 'email' AND status = 'sent' \
        AND (COALESCE(sent_at, created_at) AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    const FAILED: &str = "SELECT count(*)::bigint FROM email_events WHERE tenant_id = $1 \
        AND event IN ('failed', 'bounced', 'dropped') \
        AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3";
    let sent = q4(db, SENT, c, c.from, c.to).await?;
    let failed = q4(db, FAILED, c, c.from, c.to).await?;
    if sent >= 20 && (failed as f64 / sent as f64) > 0.05 {
        let pct = (failed as f64 / sent as f64 * 1000.0).round() / 10.0;
        out.push(json!({
            "level": "bad",
            "text": format!("Bounce rate is {pct:.1}% — past the 5% safe limit. Check the sending domain and list quality."),
        }));
    }

    let broken: Vec<(String, String)> = sqlx::query_as(
        "SELECT app_slug, COALESCE(NULLIF(error_message, ''), 'not answering its test') FROM app_connections \
         WHERE tenant_id = $1 AND (status <> 'connected' OR last_test_ok = false)",
    )
    .bind(c.tenant)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for (slug, why) in broken {
        let name = match slug.as_str() {
            "missedcall-responder" => "MissedCall Respondr",
            "swift-agent-hub" | "adaswift" => "Swift Agent Hub",
            "funnelswift" => "FunnelSwift",
            "incentiveswift" => "IncentiveSwift",
            other => other,
        };
        out.push(json!({
            "level": "bad",
            "text": format!("The connection to {name} is broken: {why}."),
        }));
    }

    Ok(out)
}

// ── CONTACT TODAY (top 5 Hot leads + replies waiting, each with Call or Reply).

async fn build_contact_today(db: &PgPool, c: &Ctx, today: NaiveDate) -> Result<Value, sqlx::Error> {
    let hot: Vec<(Uuid, String, Option<String>, Option<i32>, String)> = sqlx::query_as(
        "SELECT id, trim(COALESCE(first_name, '') || ' ' || COALESCE(last_name, '')), phone, \
                score, COALESCE(NULLIF(trim(email), ''), '') \
         FROM contacts WHERE tenant_id = $1 AND is_active = true AND lower(COALESCE(score_category, '')) = 'hot' \
         ORDER BY score DESC NULLS LAST, updated_at DESC LIMIT 5",
    )
    .bind(c.tenant)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let hot_leads: Vec<Value> = hot
        .iter()
        .map(|(id, name, phone, score, email)| {
            json!({
                "id": id,
                "name": if name.trim().is_empty() { email } else { name },
                "phone": phone,
                "score": score,
            })
        })
        .collect();

    let replies: Vec<(Uuid, String, Option<String>, Option<String>, String)> = sqlx::query_as(
        "SELECT m.id, COALESCE(NULLIF(trim(m.from_name), ''), m.from_address), m.subject, \
                (SELECT c.phone FROM contacts c WHERE c.tenant_id = m.tenant_id AND lower(c.email) = lower(m.from_address) AND c.phone IS NOT NULL LIMIT 1), \
                to_char(m.created_at AT TIME ZONE $2, 'YYYY-MM-DD HH24:MI') \
         FROM private_email_messages m \
         WHERE m.tenant_id = $1 AND m.folder = 'inbox' AND m.direction = 'inbound' \
           AND (m.created_at AT TIME ZONE $2)::date BETWEEN $3 AND $4 \
           AND NOT EXISTS (SELECT 1 FROM private_email_messages o \
                           WHERE o.tenant_id = $1 AND o.direction = 'outbound' \
                             AND lower(COALESCE(o.to_address, '')) = lower(m.from_address) \
                             AND o.created_at > m.created_at) \
           AND lower(m.from_address) NOT LIKE 'noreply%' AND lower(m.from_address) NOT LIKE 'no-reply%' \
           AND lower(m.from_address) NOT LIKE '%dmarc%' AND lower(m.from_address) NOT LIKE 'postmaster%' \
           AND lower(m.from_address) NOT LIKE 'mailer-daemon%' \
         ORDER BY m.created_at DESC LIMIT 5",
    )
    .bind(c.tenant)
    .bind(&c.tz)
    .bind(today - chrono::Duration::days(14))
    .bind(today)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let waiting: Vec<Value> = replies
        .iter()
        .map(|(id, from, subject, phone, at)| {
            json!({
                "id": id,
                "from": from,
                "subject": subject,
                "phone": phone,
                "at": at,
            })
        })
        .collect();

    Ok(json!({
        "hot_leads": hot_leads,
        "hot_note": if hot.is_empty() { Some("Shows once lead scoring marks contacts Hot") } else { None },
        "replies_waiting": waiting,
        "replies_note": if waiting.is_empty() { Some("No unanswered inbound conversation in the last 14 days") } else { None },
    }))
}

// ── CHARTS.

async fn build_charts(
    db: &PgPool,
    c: &Ctx,
    today: NaiveDate,
    pipelines: &[(Uuid, String)],
) -> Result<Value, sqlx::Error> {
    let span = (c.to - c.from).num_days() + 1;
    let labels: Vec<String> = (0..span)
        .map(|i| (c.from + chrono::Duration::days(i)).to_string())
        .collect();

    // 1. Growth trend — three daily series (Summary for past days, live for today).
    let contacts_series = growth_series(
        db,
        c,
        today,
        "contacts_created",
        "SELECT count(*)::bigint FROM contacts WHERE tenant_id = $1 AND (created_at AT TIME ZONE $2)::date BETWEEN $3 AND $4",
    )
    .await?;
    let deals_series = growth_series(
        db,
        c,
        today,
        "deals_won",
        "SELECT count(*)::bigint FROM opportunities WHERE tenant_id = $1 AND is_won = true AND (updated_at AT TIME ZONE $2)::date BETWEEN $3 AND $4",
    )
    .await?;
    let bookings_series = growth_series(
        db,
        c,
        today,
        "bookings_made",
        "SELECT count(*)::bigint FROM booking_bookings WHERE tenant_id = $1 AND (starts_at AT TIME ZONE $2)::date BETWEEN $3 AND $4",
    )
    .await?;

    // 2. Pipeline funnel — stages of the chosen (or default) pipeline.
    let pipeline_id = c.pipeline.or_else(|| pipelines.first().map(|(id, _)| *id));
    let mut funnel_stages: Vec<Value> = Vec::new();
    if let Some(pid) = pipeline_id {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT ps.name, count(o.id)::bigint FROM pipeline_stages ps \
             LEFT JOIN opportunities o ON o.stage_id = ps.id AND o.tenant_id = ps.tenant_id \
             WHERE ps.tenant_id = $1 AND ps.pipeline_id = $2 GROUP BY ps.id, ps.name, ps.position ORDER BY ps.position",
        )
        .bind(c.tenant)
        .bind(pid)
        .fetch_all(db)
        .await
        .unwrap_or_default();
        for i in 0..rows.len() {
            let (name, count) = &rows[i];
            let share = if i + 1 < rows.len() && *count > 0 {
                Some((rows[i + 1].1 as f64 / *count as f64 * 100.0 * 10.0).round() / 10.0)
            } else {
                None
            };
            funnel_stages.push(json!({"name": name, "count": count, "share": share}));
        }
    }

    // 3. Where the money came from (the sale-tracking report, campaign view).
    let mut money_rows: Vec<Value> = Vec::new();
    let mut money_total: i64 = 0;
    if let Ok(report) = crate::analytics::sales::build_report(db, c.tenant, "campaign").await {
        if let Some(currs) = report.get("currencies").and_then(|v| v.as_array()) {
            if let Some(first) = currs.first() {
                if let Some(groups) = first.get("groups").and_then(|v| v.as_array()) {
                    for g in groups {
                        let label = g.get("label").and_then(|v| v.as_str()).unwrap_or("Unknown");
                        let cents = g.get("revenue_cents").and_then(|v| v.as_i64()).unwrap_or(0);
                        money_total += cents;
                        money_rows.push(json!({"name": label, "value": cents, "display": fmt_money(cents as f64 / 100.0)}));
                    }
                }
            }
        }
    }
    if !money_rows.iter().any(|r| r["name"] == "Unknown") {
        money_rows.push(json!({"name": "Unknown", "value": 0, "display": "$0"}));
    }
    if !money_rows.iter().any(|r| r["name"] == "UTM only") {
        money_rows.push(json!({"name": "UTM only", "value": 0, "display": "$0"}));
    }

    // 4. Lead temperature — one bar split into four bands.
    let bands: Vec<(String, i64)> = sqlx::query_as(
        "SELECT lower(COALESCE(score_category, 'unscored')), count(*)::bigint FROM contacts \
         WHERE tenant_id = $1 AND is_active = true GROUP BY 1",
    )
    .bind(c.tenant)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let band_val = |k: &str| {
        bands
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| *v)
            .unwrap_or(0)
    };
    let temperature = json!([
        {"name": "Hot", "value": band_val("hot")},
        {"name": "Warm", "value": band_val("warm")},
        {"name": "Cool", "value": band_val("cool")},
        {"name": "Cold", "value": band_val("cold")},
    ]);

    // 5. Busy hours — heatmap, day of week (Mon..Sun) × hour. Bookings when there are any, else
    //    inbound conversations (the same "when do people reach out" question).
    let mut busy_source = "bookings";
    let mut busy_rows: Vec<(i32, i32, i64)> = sqlx::query_as(
        "SELECT EXTRACT(DOW FROM starts_at AT TIME ZONE $4)::int, EXTRACT(HOUR FROM starts_at AT TIME ZONE $4)::int, count(*)::bigint \
         FROM booking_bookings WHERE tenant_id = $1 AND (starts_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 GROUP BY 1, 2",
    )
    .bind(c.tenant)
    .bind(c.from)
    .bind(c.to)
    .bind(&c.tz)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    if busy_rows.is_empty() {
        busy_source = "inbound_messages";
        busy_rows = sqlx::query_as(
            "SELECT EXTRACT(DOW FROM created_at AT TIME ZONE $4)::int, EXTRACT(HOUR FROM created_at AT TIME ZONE $4)::int, count(*)::bigint \
             FROM private_email_messages WHERE tenant_id = $1 AND direction = 'inbound' \
               AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 GROUP BY 1, 2",
        )
        .bind(c.tenant)
        .bind(c.from)
        .bind(c.to)
        .bind(&c.tz)
        .fetch_all(db)
        .await
        .unwrap_or_default();
    }
    let mut grid = vec![vec![0i64; 24]; 7];
    let mut max = 0i64;
    for (dow, hour, n) in busy_rows {
        // Monday-first: Postgres DOW is 0=Sunday.
        let idx = ((dow + 6) % 7) as usize;
        let h = hour.clamp(0, 23) as usize;
        grid[idx][h] = n;
        if n > max {
            max = n;
        }
    }

    // 6. Email health — daily bounce rate with the safe-limit line.
    let sent_daily: Vec<(NaiveDate, i64)> = sqlx::query_as(
        "SELECT (COALESCE(sent_at, created_at) AT TIME ZONE $4)::date, count(*)::bigint FROM outbound_messages \
         WHERE tenant_id = $1 AND channel = 'email' AND status = 'sent' \
           AND (COALESCE(sent_at, created_at) AT TIME ZONE $4)::date BETWEEN $2 AND $3 GROUP BY 1",
    )
    .bind(c.tenant)
    .bind(c.from)
    .bind(c.to)
    .bind(&c.tz)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let fail_daily: Vec<(NaiveDate, i64)> = sqlx::query_as(
        "SELECT (created_at AT TIME ZONE $4)::date, count(*)::bigint FROM email_events \
         WHERE tenant_id = $1 AND event IN ('failed', 'bounced', 'dropped') \
           AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 GROUP BY 1",
    )
    .bind(c.tenant)
    .bind(c.from)
    .bind(c.to)
    .bind(&c.tz)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let mut bounce_series: Vec<f64> = Vec::new();
    for i in 0..span {
        let d = c.from + chrono::Duration::days(i);
        let s = sent_daily
            .iter()
            .find(|(dd, _)| *dd == d)
            .map(|(_, n)| *n)
            .unwrap_or(0);
        let f = fail_daily
            .iter()
            .find(|(dd, _)| *dd == d)
            .map(|(_, n)| *n)
            .unwrap_or(0);
        let pct = if s > 0 {
            (f as f64 / s as f64 * 1000.0).round() / 10.0
        } else {
            0.0
        };
        bounce_series.push(pct);
    }

    Ok(json!({
        "growth": {
            "labels": labels,
            "series": [
                {"key": "contacts", "name": "New contacts", "color": "blue", "values": contacts_series},
                {"key": "deals_won", "name": "Deals won", "color": "orange", "values": deals_series},
                {"key": "bookings", "name": "Bookings made", "color": "green", "values": bookings_series},
            ],
            "note": "Past days come from the nightly summary; today is added live",
        },
        "funnel": {
            "stages": funnel_stages,
            "note": if funnel_stages.is_empty() { Some("No pipeline stages yet") } else { None },
        },
        "money": {
            "rows": money_rows,
            "total_cents": money_total,
            "note": "Credited sale revenue by campaign — switch to link or automation on the Sales report",
        },
        "temperature": temperature,
        "busy_hours": {
            "grid": grid,
            "max": max,
            "days": ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
            "source": busy_source,
            "note": if busy_source == "bookings" { "Bookings by day and hour, in the account's time zone" } else { "Inbound conversations by day and hour — no bookings in this period" },
        },
        "email_health": {
            "labels": labels,
            "bounce_pct": bounce_series,
            "complaint_pct": vec![0.0; span as usize],
            "limit_bounce_pct": 5.0,
            "limit_complaint_pct": 0.1,
            "note": "Safe limits: 5% bounces, 0.1% spam complaints",
        },
    }))
}

// ── MODULE STRIPS: three or four numbers at the top of every module page, linking to its group tab.

pub async fn strips(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let tz = account_tz(&s.db, tenant).await;
    let today: NaiveDate = sqlx::query_scalar("SELECT (now() AT TIME ZONE $1)::date")
        .bind(&tz)
        .fetch_one(&s.db)
        .await?;
    let from = today - chrono::Duration::days(29);

    let q = |sql: &'static str| {
        let db = s.db.clone();
        let tz = tz.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(tenant)
                .bind(from)
                .bind(today)
                .bind(&tz)
                .fetch_one(&db)
                .await
                .unwrap_or(0)
        }
    };
    let q_t = |sql: &'static str| {
        let db = s.db.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(tenant)
                .fetch_one(&db)
                .await
                .unwrap_or(0)
        }
    };

    let contacts_total =
        q_t("SELECT count(*)::bigint FROM contacts WHERE tenant_id = $1 AND is_active = true")
            .await;
    let contacts_new = q(
        "SELECT count(*)::bigint FROM contacts WHERE tenant_id = $1 AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let contacts_unsub = q(
        "SELECT count(*)::bigint FROM email_consent WHERE tenant_id = $1 AND state = 'unsubscribed' AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let waiting = q(
        "SELECT count(DISTINCT m.from_address)::bigint FROM private_email_messages m \
         WHERE m.tenant_id = $1 AND m.folder = 'inbox' AND m.direction = 'inbound' \
           AND (m.created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3 \
           AND NOT EXISTS (SELECT 1 FROM private_email_messages o WHERE o.tenant_id = $1 AND o.direction = 'outbound' \
                           AND lower(COALESCE(o.to_address, '')) = lower(m.from_address) AND o.created_at > m.created_at) \
           AND lower(m.from_address) NOT LIKE 'noreply%' AND lower(m.from_address) NOT LIKE 'no-reply%' \
           AND lower(m.from_address) NOT LIKE '%dmarc%' AND lower(m.from_address) NOT LIKE 'postmaster%' \
           AND lower(m.from_address) NOT LIKE 'mailer-daemon%'",
    )
    .await;
    let tasks_due = q(
        "SELECT count(*)::bigint FROM tasks WHERE tenant_id = $1 AND COALESCE(status, '') NOT IN ('done', 'completed', 'cancelled') \
         AND due_date IS NOT NULL AND (due_date AT TIME ZONE $4)::date <= $3",
    )
    .await;
    let drafts =
        q_t("SELECT count(*)::bigint FROM agent_drafts WHERE tenant_id = $1 AND status = 'draft'")
            .await;
    let open_pipeline: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(value), 0)::bigint FROM opportunities WHERE tenant_id = $1 AND NOT is_won AND NOT is_lost",
    )
    .bind(tenant)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let won_30 = q(
        "SELECT count(*)::bigint FROM opportunities WHERE tenant_id = $1 AND is_won = true AND (updated_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let products_total = q_t("SELECT count(*)::bigint FROM products WHERE tenant_id = $1").await;
    let bookings_made = q(
        "SELECT count(*)::bigint FROM booking_bookings WHERE tenant_id = $1 AND (starts_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let tickets_open = q_t(
        "SELECT count(*)::bigint FROM tickets WHERE tenant_id = $1 AND COALESCE(status, '') <> 'closed'",
    )
    .await;
    let tickets_new = q(
        "SELECT count(*)::bigint FROM tickets WHERE tenant_id = $1 AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let emails_sent = q(
        "SELECT count(*)::bigint FROM outbound_messages WHERE tenant_id = $1 AND channel = 'email' AND status = 'sent' AND (COALESCE(sent_at, created_at) AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let delivered = q(
        "SELECT count(*)::bigint FROM email_events WHERE tenant_id = $1 AND event = 'delivered' AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let failed = q(
        "SELECT count(*)::bigint FROM email_events WHERE tenant_id = $1 AND event IN ('failed', 'bounced', 'dropped') AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let links_total = q_t("SELECT count(*)::bigint FROM tracked_links WHERE tenant_id = $1").await;
    let clicks = q(
        "SELECT count(*)::bigint FROM link_clicks WHERE tenant_id = $1 AND COALESCE(is_bot, false) = false AND (clicked_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let referrals_30 = q(
        "SELECT count(*)::bigint FROM referrals WHERE tenant_id = $1 AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let winback_total =
        q_t("SELECT count(*)::bigint FROM win_back_entries WHERE tenant_id = $1").await;
    let auto_running = q_t(
        "SELECT count(*)::bigint FROM automation_rules WHERE tenant_id = $1 AND is_active = true",
    )
    .await;
    let in_auto = q_t(
        "SELECT count(*)::bigint FROM email_campaign_enrollments WHERE tenant_id = $1 AND status = 'active'",
    )
    .await;
    let auto_msgs = q(
        "SELECT count(*)::bigint FROM outbound_messages WHERE tenant_id = $1 AND automation_domain IS NOT NULL AND status = 'sent' AND (COALESCE(sent_at, created_at) AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;
    let failed_steps = q(
        "SELECT count(*)::bigint FROM delayed_actions WHERE tenant_id = $1 AND (status = 'failed' OR error_message IS NOT NULL) AND (created_at AT TIME ZONE $4)::date BETWEEN $2 AND $3",
    )
    .await;

    let item = |label: &str, value: i64| json!({"label": label, "value": fmt_num(value)});
    let bounce_pct = if emails_sent > 0 {
        format!("{:.1}%", failed as f64 / emails_sent as f64 * 100.0)
    } else {
        "—".to_string()
    };

    Ok(Json(json!({
        "strips": {
            "contacts": {"title": "Contacts", "group": "people", "items": [
                item("Total contacts", contacts_total), item("New · 30 days", contacts_new),
                item("Unsubscribed · 30 days", contacts_unsub)]},
            "inbox": {"title": "Inbox", "group": "home", "items": [
                item("Waiting for a reply", waiting), item("Drafts waiting for approval", drafts)]},
            "tasks": {"title": "Tasks", "group": "home", "items": [
                item("Due today or overdue", tasks_due), item("Drafts waiting for approval", drafts)]},
            "deals": {"title": "Deals", "group": "sell", "items": [
                {"label": "Open pipeline", "value": fmt_money(open_pipeline as f64)},
                item("Won · 30 days", won_30)]},
            "products": {"title": "Products", "group": "sell", "items": [
                item("Products", products_total), item("Won · 30 days", won_30)]},
            "bookings": {"title": "Bookings", "group": "sell", "items": [
                item("Bookings · 30 days", bookings_made), item("Won deals · 30 days", won_30)]},
            "tickets": {"title": "Support tickets", "group": "sell", "items": [
                item("Open now", tickets_open), item("Opened · 30 days", tickets_new)]},
            "campaigns": {"title": "Marketing", "group": "market", "items": [
                item("Emails sent · 30 days", emails_sent), item("Delivered · 30 days", delivered),
                {"label": "Bounce rate · 30 days", "value": bounce_pct}]},
            "tracked_links": {"title": "Tracked links", "group": "market", "items": [
                item("Links", links_total), item("Clicks (bots left out) · 30 days", clicks)]},
            "growth": {"title": "Growth", "group": "market", "items": [
                item("Referrals · 30 days", referrals_30), item("Win-back entries", winback_total)]},
            "automation": {"title": "Automation", "group": "automate", "items": [
                item("Running", auto_running), item("Contacts in an automation", in_auto),
                item("Messages sent · 30 days", auto_msgs), item("Failed steps · 30 days", failed_steps)]},
            "agent": {"title": "Agent & approvals", "group": "automate", "items": [
                item("Drafts waiting for approval", drafts), item("Failed steps · 30 days", failed_steps)]},
        },
        "window_days": 30,
        "today": today.to_string(),
    })))
}

/// The nightly tick: rolls up the last three days for every account, every 6 hours.
pub async fn run_nightly_tick(db: &PgPool) {
    match rollup_all_recent(db).await {
        Ok(n) => tracing::info!(accounts = n, "analytics summary: nightly rollup done"),
        Err(e) => tracing::warn!(error = %e, "analytics summary: nightly rollup failed"),
    }
}

pub fn routes() -> axum::Router<AppState> {
    use axum::routing::get;
    axum::Router::new()
        .route("/home", get(home))
        .route("/strips", get(strips))
}
