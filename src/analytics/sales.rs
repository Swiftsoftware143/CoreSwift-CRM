//! SALE TRACKING BY CAMPAIGN, TRACKED LINK AND AUTOMATION (kanban t_5595cd40).
//!
//! WHAT A SALE IS HERE. A **won deal** (`opportunities.is_won`). Its money is:
//!   * the purchase rows recorded against it (`purchases.source = 'deal'` and
//!     `external_ref = opportunity id`) when it has any — money actually paid, refunds removed; or
//!   * the deal's own value when it has none.
//! The two are NEVER added together: a won deal whose purchase row is paid counts its money once.
//! A refund is a purchase row whose status is `refunded`, and revenue is computed at read time from
//! those rows — so the refund lowers the original sale the next time anybody looks. Money in two
//! currencies is never summed: every total is per currency.
//!
//! WHAT CREDIT IS. When the deal is won, [`attribute_deal`] saves which TOUCH gets it —
//!   * the LAST real click on a tracked link inside the credit window before the sale (default 90
//!     days, editable per workspace in `tenants.settings->'sales'->>'credit_window_days'`), with
//!     the FIRST touch of that window saved beside it: basis `touches`;
//!   * no touch in the window -> the contact's UTM campaign (`contact_attribution.utm_campaign`),
//!     labelled `utm_only`; nothing is invented about a link nobody clicked;
//!   * neither -> `unknown`.
//! Bot clicks (`link_clicks.is_bot`) never count. Old sales are left as `utm_only` / `unknown`.
//!
//! The credit is saved ONCE (unique (tenant_id, opportunity_id), ON CONFLICT DO NOTHING) — winning
//! the same deal twice cannot score it twice. Deals that were already won before this shipped get
//! the same rule applied the first time this module reads them (deterministic: the window is
//! measured from the sale's own time, never from "now").

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Path, Query, State},
    response::IntoResponse,
    Json,
};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use std::collections::BTreeMap;
use uuid::Uuid;

/// The credit window a workspace starts with.
pub const DEFAULT_WINDOW_DAYS: i32 = 90;
pub const MIN_WINDOW_DAYS: i32 = 1;
pub const MAX_WINDOW_DAYS: i32 = 3650;

pub const VIEWS: [&str; 3] = ["campaign", "link", "automation"];

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn normalize_view(raw: Option<&str>) -> Result<String, AppError> {
    let v = raw.unwrap_or("campaign").trim().to_ascii_lowercase();
    let v = match v.as_str() {
        "" => "campaign".to_string(),
        "campaigns" => "campaign".to_string(),
        "links" => "link".to_string(),
        "automations" => "automation".to_string(),
        other => other.to_string(),
    };
    if VIEWS.contains(&v.as_str()) {
        Ok(v)
    } else {
        Err(AppError::BadRequest(format!(
            "view must be one of {}",
            VIEWS.join(", ")
        )))
    }
}

/// The workspace's credit window in days. Unset or unusable -> the default (90).
pub async fn window_days(db: &PgPool, tenant_id: Uuid) -> Result<i32, AppError> {
    let raw: Option<String> = sqlx::query_scalar(
        "SELECT settings->'sales'->>'credit_window_days' FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await?
    .flatten();
    Ok(clamp_days(
        raw.as_deref().and_then(|s| s.trim().parse::<i32>().ok()),
    ))
}

fn clamp_days(raw: Option<i32>) -> i32 {
    match raw {
        Some(d) if (MIN_WINDOW_DAYS..=MAX_WINDOW_DAYS).contains(&d) => d,
        _ => DEFAULT_WINDOW_DAYS,
    }
}

/// The one statement that writes a sale's credit. `$2` restricts it to ONE deal (the moment a deal
/// is won); NULL means "every won deal of this workspace that has no credit row yet" (the backfill
/// for sales that were already won). Idempotent by the unique key.
const INSERT_SQL: &str = r#"
WITH w AS (SELECT $4::int AS days),
cand AS (
    SELECT o.id AS opportunity_id, o.contact_id,
           COALESCE(o.updated_at, o.created_at) AS occurred_at,
           COALESCE(NULLIF(o.currency, ''), 'USD') AS currency
      FROM opportunities o
     WHERE o.tenant_id = $1 AND o.is_won = true AND o.contact_id IS NOT NULL
       AND ($2::uuid IS NULL OR o.id = $2)
       AND NOT EXISTS (SELECT 1 FROM sale_attributions a
                        WHERE a.tenant_id = o.tenant_id AND a.opportunity_id = o.id)
),
tch AS (
    SELECT c.opportunity_id, ck.id, ck.clicked_at, ck.tracked_link_id,
           ck.campaign_id, ck.campaign_name,
           ck.automation_rule_id, ck.automation_name, ck.step_label,
           row_number() OVER (PARTITION BY c.opportunity_id ORDER BY ck.clicked_at DESC, ck.id DESC) AS rn_last,
           row_number() OVER (PARTITION BY c.opportunity_id ORDER BY ck.clicked_at ASC, ck.id ASC) AS rn_first
      FROM cand c
      JOIN w ON true
      JOIN link_clicks ck
        ON ck.tenant_id = $1 AND ck.contact_id = c.contact_id AND ck.is_bot = false
       AND ck.clicked_at <= c.occurred_at
       AND ck.clicked_at >= c.occurred_at - (w.days || ' days')::interval
)
INSERT INTO sale_attributions
    (tenant_id, opportunity_id, contact_id, occurred_at, currency, basis,
     credited_touch_id, credited_link_id, credited_link_label,
     credited_campaign_id, credited_campaign_name,
     credited_automation_rule_id, credited_automation_name, credited_step_label, credited_clicked_at,
     first_touch_id, first_touch_clicked_at, first_link_id, first_campaign_id, first_automation_rule_id,
     utm_campaign, window_days)
SELECT $1, c.opportunity_id, c.contact_id, c.occurred_at, c.currency,
       CASE WHEN lt.id IS NOT NULL THEN 'touches'
            WHEN NULLIF(ca.utm_campaign, '') IS NOT NULL THEN 'utm_only'
            ELSE 'unknown' END,
       lt.id, lt.tracked_link_id,
       CASE WHEN lt.id IS NOT NULL THEN COALESCE(NULLIF(tl.label, ''), tl.slug) END,
       lt.campaign_id, lt.campaign_name,
       lt.automation_rule_id, lt.automation_name, lt.step_label, lt.clicked_at,
       ft.id, ft.clicked_at, ft.tracked_link_id, ft.campaign_id, ft.automation_rule_id,
       CASE WHEN lt.id IS NULL THEN NULLIF(ca.utm_campaign, '') END,
       w.days
  FROM cand c
 CROSS JOIN w
  LEFT JOIN tch lt ON lt.opportunity_id = c.opportunity_id AND lt.rn_last = 1
  LEFT JOIN tch ft ON ft.opportunity_id = c.opportunity_id AND ft.rn_first = 1
  LEFT JOIN tracked_links tl ON tl.id = lt.tracked_link_id AND tl.tenant_id = $1
  LEFT JOIN contact_attribution ca ON ca.tenant_id = $1 AND ca.contact_id = c.contact_id
ON CONFLICT (tenant_id, opportunity_id) DO NOTHING
"#;

/// Write the credit row(s). `deal` = Some(id) for one deal (the win hook), None for the backfill.
async fn insert_missing(db: &PgPool, tenant_id: Uuid, deal: Option<Uuid>) -> Result<u64, AppError> {
    let days = window_days(db, tenant_id).await?;
    let res = sqlx::query(INSERT_SQL)
        .bind(tenant_id)
        .bind(deal)
        .bind(deal)
        .bind(days)
        .execute(db)
        .await?;
    Ok(res.rows_affected())
}

/// A deal was won: SAVE which touch gets credit. Best effort by design — a failure here must never
/// fail the win (the money is already recorded); the report's backfill applies the same rule on the
/// next read, so nothing is lost either way.
pub async fn attribute_deal(db: &PgPool, tenant_id: Uuid, opportunity_id: Uuid) {
    match insert_missing(db, tenant_id, Some(opportunity_id)).await {
        Ok(_) => {}
        Err(e) => tracing::warn!(
            tenant = %tenant_id, opportunity = %opportunity_id, error = %e,
            "the won deal's sale credit could not be saved now; the report backfill will apply the same rule"
        ),
    }
}

/// Every won deal of this workspace that has no credit row yet. Idempotent, tenant-scoped.
pub async fn ensure_tenant(db: &PgPool, tenant_id: Uuid) -> Result<u64, AppError> {
    insert_missing(db, tenant_id, None).await
}

// ── the report ───────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ReportQuery {
    #[serde(default)]
    pub view: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct WindowBody {
    pub days: i32,
}

/// One saved credit row + the deal and contact it names.
struct SaleRow {
    opportunity_id: Uuid,
    contact_id: Option<Uuid>,
    occurred_at: DateTime<Utc>,
    window_days: i32,
    basis: String,
    credited_touch_id: Option<Uuid>,
    credited_link_id: Option<Uuid>,
    credited_link_label: Option<String>,
    credited_campaign_id: Option<Uuid>,
    credited_campaign_name: Option<String>,
    credited_automation_rule_id: Option<Uuid>,
    credited_automation_name: Option<String>,
    credited_step_label: Option<String>,
    credited_clicked_at: Option<DateTime<Utc>>,
    first_touch_id: Option<Uuid>,
    first_touch_clicked_at: Option<DateTime<Utc>>,
    first_link_id: Option<Uuid>,
    first_campaign_id: Option<Uuid>,
    first_automation_rule_id: Option<Uuid>,
    utm_campaign: Option<String>,
    deal_name: String,
    deal_value: f64,
    deal_currency: String,
    contact_name: Option<String>,
    contact_email: Option<String>,
}

#[derive(Debug, Clone)]
struct Touch {
    id: Uuid,
    clicked_at: DateTime<Utc>,
    link_id: Option<Uuid>,
    link_label: Option<String>,
    campaign_id: Option<Uuid>,
    campaign_name: Option<String>,
    automation_rule_id: Option<Uuid>,
    automation_name: Option<String>,
    step_label: Option<String>,
}

impl Touch {
    fn to_json(&self, credited: bool) -> Value {
        json!({
            "id": self.id,
            "clicked_at": self.clicked_at,
            "link_id": self.link_id,
            "link_label": self.link_label,
            "campaign_id": self.campaign_id,
            "campaign_name": self.campaign_name,
            "automation_rule_id": self.automation_rule_id,
            "automation_name": self.automation_name,
            "step_label": self.step_label,
            "credited": credited,
        })
    }
}

const SALE_SQL: &str = r#"
SELECT a.opportunity_id, a.contact_id, a.occurred_at, a.window_days, a.basis,
       a.credited_touch_id, a.credited_link_id, a.credited_link_label,
       a.credited_campaign_id, a.credited_campaign_name,
       a.credited_automation_rule_id, a.credited_automation_name, a.credited_step_label, a.credited_clicked_at,
       a.first_touch_id, a.first_touch_clicked_at, a.first_link_id, a.first_campaign_id, a.first_automation_rule_id,
       a.utm_campaign,
       o.name AS deal_name, COALESCE(o.value, 0)::float8 AS deal_value,
       COALESCE(NULLIF(o.currency, ''), 'USD') AS deal_currency,
       NULLIF(btrim(COALESCE(c.first_name, '') || ' ' || COALESCE(c.last_name, '')), '') AS contact_name,
       c.email AS contact_email
  FROM sale_attributions a
  JOIN opportunities o ON o.id = a.opportunity_id AND o.tenant_id = a.tenant_id
  LEFT JOIN contacts c ON c.id = a.contact_id AND c.tenant_id = a.tenant_id
 WHERE a.tenant_id = $1 AND o.is_won = true
   AND ($2::uuid IS NULL OR a.opportunity_id = $2)
 ORDER BY a.occurred_at DESC, a.opportunity_id
"#;

const MONEY_SQL: &str = r#"
SELECT p.external_ref, p.currency,
       COALESCE(SUM(CASE WHEN p.status IN ('paid', 'cancelled') THEN p.amount_cents ELSE 0 END), 0)::bigint AS paid_cents,
       COUNT(*) FILTER (WHERE p.status = 'refunded')::bigint AS refunded_n
  FROM purchases p
 WHERE p.tenant_id = $1 AND p.source = 'deal' AND p.external_ref = ANY($2)
 GROUP BY p.external_ref, p.currency
"#;

/// Invoice payments linked to a WON deal (kanban t_b921e0e6, Card 6): the money ACTUALLY PAID on
/// that deal's invoices (refunds removed). When a deal has invoice money it replaces the deal's
/// own ledger row / value — never added to it, so the sale still counts once.
const INVOICE_MONEY_SQL: &str = r#"
SELECT i.deal_id::text AS deal_ref, p.currency,
       COALESCE(SUM(CASE WHEN p.status IN ('paid', 'cancelled') THEN p.amount_cents ELSE 0 END), 0)::bigint AS paid_cents,
       COUNT(*) FILTER (WHERE p.status = 'refunded')::bigint AS refunded_n
  FROM purchases p
  JOIN invoices i ON i.id::text = split_part(p.external_ref, ':', 1) AND i.tenant_id = p.tenant_id
 WHERE p.tenant_id = $1 AND p.source = 'invoice' AND i.deal_id = ANY($2::uuid[])
 GROUP BY i.deal_id, p.currency
"#;

/// The invoice revenue that is NOT on a won deal (card 6): every paid invoice that has no won deal
/// yet — so it counts in `invoices.currencies` here, once, and moves onto its deal's row when that
/// deal is won. A refund lowers the amount on the very next read.
///
/// A purchases row tied to an invoice is either the invoice's own row (`external_ref` = the
/// invoice id) or an accepted offer's own row (`<invoice id>:bump:<offer id>`, kanban t_2cfbb71f):
/// both carry money for that invoice, so the join reads the invoice id it starts with and the
/// report counts the item and every accepted offer exactly once.
const INVOICE_SECTION_SQL: &str = r#"
SELECT p.currency,
       count(DISTINCT i.id)::bigint AS invoice_count,
       COALESCE(SUM(CASE WHEN p.status IN ('paid', 'cancelled') THEN p.amount_cents ELSE 0 END), 0)::bigint AS revenue_cents,
       COALESCE(SUM(i.refunded_cents), 0)::bigint AS refunded_cents
  FROM purchases p
  JOIN invoices i ON i.id::text = split_part(p.external_ref, ':', 1) AND i.tenant_id = p.tenant_id
  LEFT JOIN opportunities o ON o.id = i.deal_id AND o.tenant_id = i.tenant_id AND o.is_won = true
 WHERE p.tenant_id = $1 AND p.source = 'invoice' AND o.id IS NULL
 GROUP BY p.currency
 ORDER BY 3 DESC
"#;

const INVOICE_SALES_SQL: &str = r#"
SELECT i.invoice_number, i.contact_id, i.status, i.total_cents, i.paid_cents, i.refunded_cents,
       i.currency, i.source, p.amount_cents, p.checkout_steps, p.payment_link_id, p.offer_kind,
       pl.label AS link_label, pl.utm_campaign, pl.utm_source, pl.utm_medium, pl.page_label,
       COALESCE(NULLIF(btrim(COALESCE(c.first_name, '') || ' ' || COALESCE(c.last_name, '')), ''),
                c.email) AS contact_name
  FROM purchases p
  JOIN invoices i ON i.id::text = split_part(p.external_ref, ':', 1) AND i.tenant_id = p.tenant_id
  LEFT JOIN opportunities o ON o.id = i.deal_id AND o.tenant_id = i.tenant_id AND o.is_won = true
  LEFT JOIN payment_links pl ON pl.id = p.payment_link_id AND pl.tenant_id = p.tenant_id
  LEFT JOIN contacts c ON c.id = i.contact_id AND c.tenant_id = i.tenant_id
 WHERE p.tenant_id = $1 AND p.source = 'invoice' AND o.id IS NULL
 ORDER BY p.updated_at DESC LIMIT 200
"#;

const TOUCH_SQL: &str = r#"
SELECT ck.contact_id, ck.id, ck.clicked_at, ck.tracked_link_id,
       COALESCE(NULLIF(tl.label, ''), tl.slug) AS link_label,
       ck.campaign_id, ck.campaign_name,
       ck.automation_rule_id, ck.automation_name, ck.step_label
  FROM link_clicks ck
  LEFT JOIN tracked_links tl ON tl.id = ck.tracked_link_id AND tl.tenant_id = ck.tenant_id
 WHERE ck.tenant_id = $1 AND ck.is_bot = false
   AND ck.contact_id = ANY($2)
   AND ck.clicked_at >= $3
 ORDER BY ck.clicked_at DESC, ck.id DESC
"#;

async fn load_sales(
    db: &PgPool,
    tenant_id: Uuid,
    only: Option<Uuid>,
) -> Result<Vec<SaleRow>, AppError> {
    let rows = sqlx::query(SALE_SQL)
        .bind(tenant_id)
        .bind(only)
        .fetch_all(db)
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(SaleRow {
            opportunity_id: r.try_get("opportunity_id")?,
            contact_id: r.try_get("contact_id")?,
            occurred_at: r.try_get("occurred_at")?,
            window_days: r.try_get("window_days")?,
            basis: r.try_get("basis")?,
            credited_touch_id: r.try_get("credited_touch_id")?,
            credited_link_id: r.try_get("credited_link_id")?,
            credited_link_label: r.try_get("credited_link_label")?,
            credited_campaign_id: r.try_get("credited_campaign_id")?,
            credited_campaign_name: r.try_get("credited_campaign_name")?,
            credited_automation_rule_id: r.try_get("credited_automation_rule_id")?,
            credited_automation_name: r.try_get("credited_automation_name")?,
            credited_step_label: r.try_get("credited_step_label")?,
            credited_clicked_at: r.try_get("credited_clicked_at")?,
            first_touch_id: r.try_get("first_touch_id")?,
            first_touch_clicked_at: r.try_get("first_touch_clicked_at")?,
            first_link_id: r.try_get("first_link_id")?,
            first_campaign_id: r.try_get("first_campaign_id")?,
            first_automation_rule_id: r.try_get("first_automation_rule_id")?,
            utm_campaign: r.try_get("utm_campaign")?,
            deal_name: r.try_get("deal_name")?,
            deal_value: r.try_get("deal_value")?,
            deal_currency: r.try_get("deal_currency")?,
            contact_name: r.try_get("contact_name")?,
            contact_email: r.try_get("contact_email")?,
        });
    }
    Ok(out)
}

/// The touches that helped each sale: the contact's real clicks inside that sale's own window, and
/// not after the sale. Read straight from `link_clicks` so a refund/report view never invents one.
async fn load_touches(
    db: &PgPool,
    tenant_id: Uuid,
    sales: &[SaleRow],
) -> Result<Vec<(Option<Uuid>, Touch)>, AppError> {
    let mut contacts: Vec<Uuid> = sales.iter().filter_map(|s| s.contact_id).collect();
    contacts.sort();
    contacts.dedup();
    if contacts.is_empty() {
        return Ok(Vec::new());
    }
    let Some(oldest) = sales
        .iter()
        .map(|s| s.occurred_at - Duration::days(i64::from(s.window_days.max(1))))
        .min()
    else {
        return Ok(Vec::new());
    };
    let rows = sqlx::query(TOUCH_SQL)
        .bind(tenant_id)
        .bind(&contacts)
        .bind(oldest)
        .fetch_all(db)
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push((
            r.try_get("contact_id")?,
            Touch {
                id: r.try_get("id")?,
                clicked_at: r.try_get("clicked_at")?,
                link_id: r.try_get("tracked_link_id")?,
                link_label: r.try_get("link_label")?,
                campaign_id: r.try_get("campaign_id")?,
                campaign_name: r.try_get("campaign_name")?,
                automation_rule_id: r.try_get("automation_rule_id")?,
                automation_name: r.try_get("automation_name")?,
                step_label: r.try_get("step_label")?,
            },
        ));
    }
    Ok(out)
}

fn touches_for(all: &[(Option<Uuid>, Touch)], sale: &SaleRow) -> Vec<Touch> {
    let Some(contact) = sale.contact_id else {
        return Vec::new();
    };
    let floor = sale.occurred_at - Duration::days(i64::from(sale.window_days.max(1)));
    all.iter()
        .filter(|(c, t)| {
            *c == Some(contact) && t.clicked_at <= sale.occurred_at && t.clicked_at >= floor
        })
        .map(|(_, t)| t.clone())
        .collect()
}

fn money(cents: i64) -> f64 {
    (cents as f64) / 100.0
}

fn non_empty(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

/// The sentence shown on a sale: what it was credited to.
fn credited_label(s: &SaleRow) -> String {
    match s.basis.as_str() {
        "touches" => {
            let mut parts: Vec<&str> = Vec::new();
            if let Some(v) = non_empty(&s.credited_campaign_name) {
                parts.push(v);
            }
            if let Some(v) = non_empty(&s.credited_link_label) {
                parts.push(v);
            }
            if let Some(v) = non_empty(&s.credited_automation_name) {
                parts.push(v);
            }
            if parts.is_empty() {
                "A tracked link click".to_string()
            } else {
                parts.join(" · ")
            }
        }
        "utm_only" => match non_empty(&s.utm_campaign) {
            Some(u) => format!("UTM only — {u}"),
            None => "UTM only".to_string(),
        },
        _ => "Unknown".to_string(),
    }
}

fn sale_json(
    s: &SaleRow,
    currency: &str,
    revenue_cents: i64,
    refunded: bool,
    touches: Vec<Touch>,
) -> Value {
    let touch_list: Vec<Value> = touches
        .iter()
        .map(|t| t.to_json(Some(t.id) == s.credited_touch_id))
        .collect();
    let credited_to = json!({
        "basis": s.basis,
        "label": credited_label(s),
        "campaign": non_empty(&s.credited_campaign_name),
        "link": non_empty(&s.credited_link_label),
        "automation": non_empty(&s.credited_automation_name),
        "step": non_empty(&s.credited_step_label),
        "clicked_at": s.credited_clicked_at,
        "utm_campaign": if s.basis == "utm_only" { non_empty(&s.utm_campaign) } else { None },
    });
    let first_touch = s.first_touch_id.map(|_| {
        json!({
            "clicked_at": s.first_touch_clicked_at,
            "link_id": s.first_link_id,
            "campaign_id": s.first_campaign_id,
            "automation_rule_id": s.first_automation_rule_id,
        })
    });
    json!({
        "sale_kind": "deal",
        "opportunity_id": s.opportunity_id,
        "name": s.deal_name,
        "contact_id": s.contact_id,
        "contact_name": s.contact_name,
        "contact_email": s.contact_email,
        "currency": currency,
        "revenue": money(revenue_cents),
        "revenue_cents": revenue_cents,
        "refunded": refunded,
        "occurred_at": s.occurred_at,
        "deal_value": s.deal_value,
        "basis": s.basis,
        "credited_to": credited_to,
        "credited_touch_id": s.credited_touch_id,
        "first_touch": first_touch,
        "window_days": s.window_days,
        "touches": touch_list,
    })
}

/// Revenue lines for one sale: its own money rows per currency when it has any, else its value.
/// Never the two together (that is the "counts once" rule) and never two currencies added.
fn sale_lines(s: &SaleRow, linked: Option<&[(String, i64, i64)]>) -> Vec<(String, i64, bool)> {
    match linked {
        Some(groups) if !groups.is_empty() => groups
            .iter()
            .map(|(cur, paid, refunded_n)| (cur.clone(), *paid, *refunded_n > 0))
            .collect(),
        _ => {
            let cents = (s.deal_value * 100.0).round() as i64;
            vec![(s.deal_currency.clone(), cents.max(0), false)]
        }
    }
}

/// (key, label, kind) of the bucket this sale falls in for one view.
fn bucket_of(view: &str, s: &SaleRow) -> (String, String, String) {
    if s.basis == "utm_only" {
        let utm = non_empty(&s.utm_campaign).unwrap_or("");
        if view == "campaign" && !utm.is_empty() {
            return (
                format!("utm_only:{utm}"),
                format!("UTM only — {utm}"),
                "utm_only".to_string(),
            );
        }
        return (
            "utm_only".to_string(),
            "UTM only".to_string(),
            "utm_only".to_string(),
        );
    }
    if s.basis != "touches" {
        return (
            "unknown".to_string(),
            "Unknown".to_string(),
            "unknown".to_string(),
        );
    }
    match view {
        "link" => match (s.credited_link_id, non_empty(&s.credited_link_label)) {
            (Some(id), label) => (
                format!("link:{id}"),
                label.unwrap_or("Tracked link").to_string(),
                "link".to_string(),
            ),
            (None, Some(label)) => (
                format!("link:name:{label}"),
                label.to_string(),
                "link".to_string(),
            ),
            (None, None) => (
                "none:link".to_string(),
                "No tracked link".to_string(),
                "none".to_string(),
            ),
        },
        "automation" => match (
            s.credited_automation_rule_id,
            non_empty(&s.credited_automation_name),
        ) {
            (Some(id), name) => (
                format!("automation:{id}"),
                name.unwrap_or("Automation (removed)").to_string(),
                "automation".to_string(),
            ),
            (None, _) => (
                "none:automation".to_string(),
                "No automation".to_string(),
                "none".to_string(),
            ),
        },
        _ => match (s.credited_campaign_id, non_empty(&s.credited_campaign_name)) {
            (Some(id), name) => (
                format!("campaign:{id}"),
                name.unwrap_or("Campaign (removed)").to_string(),
                "campaign".to_string(),
            ),
            (None, Some(name)) => (
                format!("campaign:name:{name}"),
                name.to_string(),
                "campaign".to_string(),
            ),
            (None, None) => (
                "none:campaign".to_string(),
                "No campaign".to_string(),
                "none".to_string(),
            ),
        },
    }
}

struct Bucket {
    key: String,
    label: String,
    kind: String,
    sale_count: i64,
    revenue_cents: i64,
    sale_ids: Vec<Uuid>,
    sales: Vec<Value>,
}

/// The whole report for one view: per currency, the buckets, each with its sales and the list of
/// sales behind the number. Every total is per currency (currencies are never added together).
pub(crate) async fn build_report(
    db: &PgPool,
    tenant_id: Uuid,
    view: &str,
) -> Result<Value, AppError> {
    let sales = load_sales(db, tenant_id, None).await?;
    let touches = load_touches(db, tenant_id, &sales).await?;

    let refs: Vec<String> = sales.iter().map(|s| s.opportunity_id.to_string()).collect();
    let mut linked: BTreeMap<String, Vec<(String, i64, i64)>> = BTreeMap::new();
    if !refs.is_empty() {
        let rows = sqlx::query(MONEY_SQL)
            .bind(tenant_id)
            .bind(&refs)
            .fetch_all(db)
            .await?;
        for r in rows {
            let ext: String = r.try_get("external_ref")?;
            let cur: String = r.try_get("currency")?;
            let paid: i64 = r.try_get("paid_cents")?;
            let refunded: i64 = r.try_get("refunded_n")?;
            linked.entry(ext).or_default().push((cur, paid, refunded));
        }
    }

    // Invoice payments on a won deal: money actually paid replaces the deal's ledger row / value.
    let mut invoice_linked: BTreeMap<String, Vec<(String, i64, i64)>> = BTreeMap::new();
    let deal_ids: Vec<Uuid> = sales.iter().map(|s| s.opportunity_id).collect();
    if !deal_ids.is_empty() {
        let rows = sqlx::query(INVOICE_MONEY_SQL)
            .bind(tenant_id)
            .bind(&deal_ids)
            .fetch_all(db)
            .await?;
        for r in rows {
            let ext: String = r.try_get("deal_ref")?;
            let cur: String = r.try_get("currency")?;
            let paid: i64 = r.try_get("paid_cents")?;
            let refunded: i64 = r.try_get("refunded_n")?;
            invoice_linked
                .entry(ext)
                .or_default()
                .push((cur, paid, refunded));
        }
    }

    let mut per_currency: BTreeMap<String, Vec<Bucket>> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();

    for s in &sales {
        let touch_list = touches_for(&touches, s);
        let id = s.opportunity_id.to_string();
        // Invoice money wins when there is any (the money actually paid); otherwise the deal's own
        // ledger row; otherwise the deal value. Never the two added together.
        let groups = invoice_linked
            .get(&id)
            .or_else(|| linked.get(&id))
            .map(|v| v.as_slice());
        for (currency, revenue_cents, refunded) in sale_lines(s, groups) {
            let detail = sale_json(s, &currency, revenue_cents, refunded, touch_list.clone());
            let (key, label, kind) = bucket_of(view, s);
            let buckets = per_currency.entry(currency.clone()).or_default();
            if !order.contains(&currency) {
                order.push(currency.clone());
            }
            if let Some(b) = buckets.iter_mut().find(|b| b.key == key) {
                b.sale_count += 1;
                b.revenue_cents += revenue_cents;
                b.sale_ids.push(s.opportunity_id);
                b.sales.push(detail);
            } else {
                buckets.push(Bucket {
                    key,
                    label,
                    kind,
                    sale_count: 1,
                    revenue_cents,
                    sale_ids: vec![s.opportunity_id],
                    sales: vec![detail],
                });
            }
        }
    }

    order.sort_by_key(|c| {
        let total: i64 = per_currency
            .get(c)
            .map(|b| b.iter().map(|x| x.revenue_cents).sum())
            .unwrap_or(0);
        std::cmp::Reverse(total)
    });

    let mut currencies: Vec<Value> = Vec::new();
    for currency in &order {
        let mut buckets = per_currency.remove(currency).unwrap_or_default();
        // The report always shows an Unknown row and a UTM only row, so a zero on either is VISIBLE
        // instead of looking like the category does not exist.
        if !buckets.iter().any(|b| b.key == "unknown") {
            buckets.push(Bucket {
                key: "unknown".to_string(),
                label: "Unknown".to_string(),
                kind: "unknown".to_string(),
                sale_count: 0,
                revenue_cents: 0,
                sale_ids: Vec::new(),
                sales: Vec::new(),
            });
        }
        if !buckets.iter().any(|b| b.kind == "utm_only") {
            buckets.push(Bucket {
                key: "utm_only".to_string(),
                label: "UTM only".to_string(),
                kind: "utm_only".to_string(),
                sale_count: 0,
                revenue_cents: 0,
                sale_ids: Vec::new(),
                sales: Vec::new(),
            });
        }
        let rank = |k: &str| match k {
            "unknown" => 2,
            "utm_only" => 1,
            _ => 0,
        };
        buckets.sort_by(|a, b| {
            rank(&a.kind)
                .cmp(&rank(&b.kind))
                .then(b.revenue_cents.cmp(&a.revenue_cents))
                .then(a.label.to_lowercase().cmp(&b.label.to_lowercase()))
        });
        let total_sales: i64 = buckets.iter().map(|b| b.sale_count).sum();
        let total_cents: i64 = buckets.iter().map(|b| b.revenue_cents).sum();
        let groups: Vec<Value> = buckets
            .into_iter()
            .map(|b| {
                json!({
                    "key": b.key,
                    "label": b.label,
                    "kind": b.kind,
                    "sale_count": b.sale_count,
                    "revenue": money(b.revenue_cents),
                    "revenue_cents": b.revenue_cents,
                    "sale_ids": b.sale_ids,
                    "sales": b.sales,
                })
            })
            .collect();
        currencies.push(json!({
            "currency": currency,
            "sale_count": total_sales,
            "revenue": money(total_cents),
            "revenue_cents": total_cents,
            "groups": groups,
        }));
    }

    // What this report cannot see, said out loud: paid money recorded on a contact with no deal
    // attached is NOT a sale here. Counting it silently would double-count a deal's own ledger row;
    // hiding it would make the total look complete when it is not.
    let outside: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT p.currency, count(*)::bigint, COALESCE(SUM(p.amount_cents), 0)::bigint
           FROM purchases p
          WHERE p.tenant_id = $1 AND p.status IN ('paid', 'cancelled')
            AND p.source <> 'invoice'
            AND NOT EXISTS (SELECT 1 FROM opportunities o
                             WHERE o.tenant_id = p.tenant_id AND o.is_won = true
                               AND o.id::text = p.external_ref AND p.source = 'deal')
          GROUP BY p.currency
          ORDER BY 2 DESC",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await?;
    let outside_rows: Vec<Value> = outside
        .into_iter()
        .map(|(cur, n, cents)| json!({ "currency": cur, "purchases": n, "revenue": money(cents) }))
        .collect();

    // INVOICE REVENUE (card 6): the paid invoices that are not on a won deal yet. Each invoice's
    // one purchases row carries its money kept (paid − refunded), so a refund lowers this figure
    // the next time anybody looks. An invoice on a won deal is counted in that deal's row above
    // instead — never in both.
    let inv_rows = sqlx::query(INVOICE_SECTION_SQL)
        .bind(tenant_id)
        .fetch_all(db)
        .await?;
    let mut inv_currencies: Vec<Value> = Vec::new();
    for r in inv_rows {
        let cur: String = r.try_get("currency")?;
        let n: i64 = r.try_get("invoice_count")?;
        let cents: i64 = r.try_get("revenue_cents")?;
        let refunded: i64 = r.try_get("refunded_cents")?;
        inv_currencies.push(json!({
            "currency": cur,
            "invoice_count": n,
            "revenue": money(cents),
            "revenue_cents": cents,
            "refunded": money(refunded),
            "refunded_cents": refunded,
        }));
    }
    let sale_rows = sqlx::query(INVOICE_SALES_SQL)
        .bind(tenant_id)
        .fetch_all(db)
        .await?;
    let mut inv_sales: Vec<Value> = Vec::new();
    for r in sale_rows {
        let cur: String = r.try_get("currency")?;
        let cents: i64 = r.try_get("amount_cents")?;
        let steps: Option<i16> = r.try_get("checkout_steps").ok().flatten();
        inv_sales.push(json!({
            "invoice_number": r.try_get::<String, _>("invoice_number")?,
            "contact_id": r.try_get::<Uuid, _>("contact_id")?,
            "contact_name": r.try_get::<Option<String>, _>("contact_name")?,
            "status": r.try_get::<String, _>("status")?,
            "currency": cur,
            "revenue": money(cents),
            "revenue_cents": cents,
            "total_cents": r.try_get::<i64, _>("total_cents")?,
            "paid_cents": r.try_get::<i64, _>("paid_cents")?,
            "refunded_cents": r.try_get::<i64, _>("refunded_cents")?,
            "source": r.try_get::<String, _>("source")?,
            "offer_kind": r.try_get::<Option<String>, _>("offer_kind")?,
            "checkout_steps": steps,
            "payment_link_id": r.try_get::<Option<Uuid>, _>("payment_link_id")?,
            "link_label": r.try_get::<Option<String>, _>("link_label")?,
            "utm_source": r.try_get::<Option<String>, _>("utm_source")?,
            "utm_medium": r.try_get::<Option<String>, _>("utm_medium")?,
            "utm_campaign": r.try_get::<Option<String>, _>("utm_campaign")?,
            "page_label": r.try_get::<Option<String>, _>("page_label")?,
        }));
    }

    let days = window_days(db, tenant_id).await?;
    Ok(json!({
        "view": view,
        "views": VIEWS,
        "window_days": days,
        "window_default_days": DEFAULT_WINDOW_DAYS,
        "scope": "Won deals. A deal's revenue is the money paid on its own purchase records or invoices (refunds removed); a deal with none counts its value. Paid invoices not on a won deal are counted once in `invoices`.",
        "billing_note": "Currencies are never added together: every total is per currency.",
        "currencies": currencies,
        "invoices": {
            "currencies": inv_currencies,
            "sales": inv_sales,
        },
        "paid_without_a_deal": outside_rows,
        "generated_at": Utc::now(),
    }))
}

/// `GET /api/v1/analytics/sales[?view=campaign|link|automation]` — the revenue report in three
/// views. Each bucket carries `sale_count`, `revenue` and the list of sales behind the number, and
/// each currency's buckets add up to that currency's total.
pub async fn sales_report(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<ReportQuery>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant_of(&c)?;
    let view = normalize_view(q.view.as_deref())?;
    ensure_tenant(&s.db, t).await?;
    let report = build_report(&s.db, t, &view).await?;
    Ok(Json(report))
}

/// `GET /api/v1/analytics/sales/deal/:id` — one sale: "Credited to", the earlier touches that
/// helped (inside its window, real clicks only), and the money behind it.
pub async fn sale_detail(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant_of(&c)?;
    insert_missing(&s.db, t, Some(id)).await?;
    let sales = load_sales(&s.db, t, Some(id)).await?;
    let Some(row) = sales.into_iter().next() else {
        return Err(AppError::NotFound(
            "no such won deal on this account".into(),
        ));
    };
    let touches = load_touches(&s.db, t, std::slice::from_ref(&row)).await?;
    let touch_list = touches_for(&touches, &row);
    let refs = vec![row.opportunity_id.to_string()];
    let rows = sqlx::query(MONEY_SQL)
        .bind(t)
        .bind(&refs)
        .fetch_all(&s.db)
        .await?;
    let mut groups: Vec<(String, i64, i64)> = Vec::new();
    for r in rows {
        let cur: String = r.try_get("currency")?;
        let paid: i64 = r.try_get("paid_cents")?;
        let refunded: i64 = r.try_get("refunded_n")?;
        groups.push((cur, paid, refunded));
    }
    let lines: Vec<Value> = sale_lines(
        &row,
        if groups.is_empty() {
            None
        } else {
            Some(&groups)
        },
    )
    .into_iter()
    .map(|(cur, cents, refunded)| sale_json(&row, &cur, cents, refunded, touch_list.clone()))
    .collect();
    Ok(Json(json!({
        "sale": lines.first(),
        "currencies": lines,
        "opportunity_id": row.opportunity_id,
        "window_days": row.window_days,
    })))
}

/// `GET /api/v1/analytics/sales/window` — the credit window this workspace uses.
pub async fn get_window(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant_of(&c)?;
    let days = window_days(&s.db, t).await?;
    Ok(Json(json!({
        "window_days": days,
        "default_days": DEFAULT_WINDOW_DAYS,
        "min": MIN_WINDOW_DAYS,
        "max": MAX_WINDOW_DAYS,
        "note": "A sale is credited to the last link click in this window before the sale. Changing it applies to sales credited from now on; sales already credited keep the window they were credited with.",
    })))
}

/// `PATCH /api/v1/analytics/sales/window` — change the window (default 90 days).
pub async fn set_window(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<WindowBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant_of(&c)?;
    if !(MIN_WINDOW_DAYS..=MAX_WINDOW_DAYS).contains(&b.days) {
        return Err(AppError::Validation(format!(
            "The credit window must be between {MIN_WINDOW_DAYS} and {MAX_WINDOW_DAYS} days."
        )));
    }
    // NESTED jsonb: jsonb_set cannot create a MISSING intermediate object ({sales} here), so the
    // tenant's settings started empty and the write silently changed nothing (measured live
    // 2026-12-28). The merge writes the object and its key in one statement.
    sqlx::query(
        "UPDATE tenants
            SET settings = COALESCE(settings, '{}'::jsonb)
              || jsonb_build_object('sales',
                   COALESCE(settings->'sales', '{}'::jsonb)
                   || jsonb_build_object('credit_window_days', $2::int))
          WHERE id = $1",
    )
    .bind(t)
    .bind(b.days)
    .execute(&s.db)
    .await?;
    let user = Uuid::parse_str(&c.sub).ok();
    crate::audit::logger::log_event(
        &s.db,
        t,
        user,
        "sales_attribution.window",
        "tenant",
        Some(t),
        Some(json!({ "credit_window_days": b.days })),
        None,
    )
    .await;
    let days = window_days(&s.db, t).await?;
    Ok(Json(json!({ "window_days": days })))
}
