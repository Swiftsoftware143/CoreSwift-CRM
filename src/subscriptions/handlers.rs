//! HTTP arms for subscriptions: the console / issued-key surface, the customer's own page
//! (`/s/<token>`) and its JSON doors. Every public arm is keyed by the unguessable portal token and
//! answers ONE subscription of ONE workspace; the tenant always comes from the row, never the body.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    Extension, Json,
};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use std::collections::HashMap;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};

use super::service::{self, SubRow};

type Result<T> = std::result::Result<T, AppError>;

fn tenant_of(c: &Claims) -> Result<Uuid> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

// ── Console / issued-key arms ────────────────────────────────────────────────────────────────

pub async fn list_subscriptions(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let status = q.get("status").cloned().unwrap_or_default();
    let search = q
        .get("q")
        .cloned()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let subs: Vec<SubRow> = sqlx::query_as::<_, SubRow>(concat!(
        "SELECT ",
        service::sub_cols!(),
        " FROM subscriptions WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 500"
    ))
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;
    let mut out = Vec::new();
    for sub in subs {
        if !status.is_empty() {
            let want = status.as_str();
            let is = match want {
                "canceled" => matches!(sub.status.as_str(), "canceled" | "cancelled"),
                other => sub.status == other,
            };
            if !is {
                continue;
            }
        }
        let v = service::sub_json(&s.db, &sub, false).await;
        if !search.is_empty() {
            let hay = format!(
                "{} {} {}",
                sub.product_name.to_lowercase(),
                v.get("contact_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_lowercase(),
                v.get("contact_email")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_lowercase()
            );
            if !hay.contains(&search) {
                continue;
            }
        }
        out.push(v);
    }
    let report = service::report(&s.db, tenant).await?;
    Ok(Json(json!({
        "subscriptions": out,
        "report": report,
        "settings": service::settings_json(&s.db, tenant).await,
    })))
}

pub async fn subscription_report(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let report = service::report(&s.db, tenant).await?;
    Ok(Json(
        json!({ "report": report, "settings": service::settings_json(&s.db, tenant).await }),
    ))
}

pub async fn get_settings(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(
        json!({ "settings": service::settings_json(&s.db, tenant).await }),
    ))
}

pub async fn get_subscription(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let sub = service::load(&s.db, tenant, id).await?;
    let view = service::sub_json(&s.db, &sub, false).await;
    let notices: Vec<Value> = sqlx::query(
        "SELECT id, kind, dedupe_key, scheduled_for, status, to_email, subject, body, sent_at, reason, anchor
           FROM subscription_notices WHERE tenant_id = $1 AND subscription_id = $2
          ORDER BY scheduled_for DESC, created_at DESC LIMIT 200",
    )
    .bind(tenant)
    .bind(sub.id)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?
    .iter()
    .map(|r| {
        json!({
            "id": r.get::<Uuid, _>("id"),
            "kind": r.get::<String, _>("kind"),
            "dedupe_key": r.get::<String, _>("dedupe_key"),
            "scheduled_for": r.get::<DateTime<Utc>, _>("scheduled_for"),
            "status": r.get::<String, _>("status"),
            "to_email": r.get::<Option<String>, _>("to_email"),
            "subject": r.get::<Option<String>, _>("subject"),
            "body": r.get::<Option<String>, _>("body"),
            "sent_at": r.get::<Option<DateTime<Utc>>, _>("sent_at"),
            "reason": r.get::<Option<String>, _>("reason"),
        })
    })
    .collect();
    let charges: Vec<Value> = sqlx::query(
        "SELECT id, period_start, period_end, amount_cents, currency, attempt, status, scheduled_for,
                attempted_at, provider_txn_id, failure_reason, retryable, recovered, idempotency_key
           FROM subscription_charges WHERE tenant_id = $1 AND subscription_id = $2
          ORDER BY period_end DESC, attempt ASC LIMIT 200",
    )
    .bind(tenant)
    .bind(sub.id)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?
    .iter()
    .map(|r| {
        json!({
            "id": r.get::<Uuid, _>("id"),
            "period_start": r.get::<DateTime<Utc>, _>("period_start"),
            "period_end": r.get::<DateTime<Utc>, _>("period_end"),
            "amount_cents": r.get::<i64, _>("amount_cents"),
            "currency": r.get::<String, _>("currency"),
            "attempt": r.get::<i16, _>("attempt"),
            "status": r.get::<String, _>("status"),
            "scheduled_for": r.get::<DateTime<Utc>, _>("scheduled_for"),
            "attempted_at": r.get::<Option<DateTime<Utc>>, _>("attempted_at"),
            "provider_txn_id": r.get::<Option<String>, _>("provider_txn_id"),
            "failure_reason": r.get::<Option<String>, _>("failure_reason"),
            "retryable": r.get::<Option<bool>, _>("retryable"),
            "recovered": r.get::<bool, _>("recovered"),
            "idempotency_key": r.get::<String, _>("idempotency_key"),
        })
    })
    .collect();
    let terms: Vec<Value> = sqlx::query(
        "SELECT terms_version, terms_text, terms_hash, accepted_at, accepted_via
           FROM subscription_terms_acceptances WHERE tenant_id = $1 AND subscription_id = $2
          ORDER BY accepted_at DESC LIMIT 10",
    )
    .bind(tenant)
    .bind(sub.id)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?
    .iter()
    .map(|r| {
        json!({
            "terms_version": r.get::<String, _>("terms_version"),
            "terms_text": r.get::<String, _>("terms_text"),
            "terms_hash": r.get::<String, _>("terms_hash"),
            "accepted_at": r.get::<DateTime<Utc>, _>("accepted_at"),
            "accepted_via": r.get::<String, _>("accepted_via"),
        })
    })
    .collect();
    Ok(Json(json!({
        "subscription": view,
        "notices": notices,
        "charges": charges,
        "terms_acceptances": terms,
    })))
}

#[derive(Debug, Deserialize)]
pub struct CancelBody {
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub immediate: bool,
}

pub async fn cancel_subscription(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<CancelBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let sub = service::load(&s.db, tenant, id).await?;
    let fresh = service::cancel(&s.db, &sub, body.reason.as_deref(), body.immediate).await?;
    Ok(Json(
        json!({ "subscription": service::sub_json(&s.db, &fresh, false).await }),
    ))
}

pub async fn pause_subscription(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let sub = service::load(&s.db, tenant, id).await?;
    let reason = body.get("reason").and_then(Value::as_str);
    let fresh = service::pause(&s.db, &sub, reason).await?;
    Ok(Json(
        json!({ "subscription": service::sub_json(&s.db, &fresh, false).await }),
    ))
}

pub async fn resume_subscription(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let sub = service::load(&s.db, tenant, id).await?;
    let fresh = service::resume(&s.db, &sub).await?;
    Ok(Json(
        json!({ "subscription": service::sub_json(&s.db, &fresh, false).await }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct PriceBody {
    pub amount_cents: i64,
    pub effective_at: DateTime<Utc>,
}

pub async fn change_price(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<PriceBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let sub = service::load(&s.db, tenant, id).await?;
    let fresh =
        service::schedule_price_change(&s.db, &sub, body.amount_cents, body.effective_at).await?;
    Ok(Json(
        json!({ "subscription": service::sub_json(&s.db, &fresh, false).await }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct RenewalDateBody {
    pub renewal_date: DateTime<Utc>,
}

pub async fn set_renewal_date(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<RenewalDateBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let sub = service::load(&s.db, tenant, id).await?;
    let fresh = service::set_renewal_date(&s.db, &sub, body.renewal_date).await?;
    Ok(Json(
        json!({ "subscription": service::sub_json(&s.db, &fresh, false).await }),
    ))
}

pub async fn patch_reminders(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let sub = service::load(&s.db, tenant, id).await?;
    if let Some(enabled) = body.get("reminders_enabled").and_then(Value::as_bool) {
        if !enabled
            && sub.reminders_enabled
            && body.get("confirm_renewal_off").and_then(Value::as_bool) != Some(true)
        {
            return Err(AppError::Conflict(
                "Some locations require renewal reminders. Confirm to turn them off.".into(),
            ));
        }
        sqlx::query(
            "UPDATE subscriptions SET reminders_enabled = $2, updated_at = NOW() WHERE id = $1 AND tenant_id = $3",
        )
        .bind(sub.id)
        .bind(enabled)
        .bind(tenant)
        .execute(&s.db)
        .await
        .map_err(AppError::Database)?;
    }
    if let Some(monthly) = body
        .get("monthly_reminder_requested")
        .and_then(Value::as_bool)
    {
        sqlx::query(
            "UPDATE subscriptions SET monthly_reminder_requested = $2, updated_at = NOW() WHERE id = $1 AND tenant_id = $3",
        )
        .bind(sub.id)
        .bind(monthly)
        .bind(tenant)
        .execute(&s.db)
        .await
        .map_err(AppError::Database)?;
    }
    let fresh = service::load(&s.db, tenant, id).await?;
    if fresh.reminders_enabled && service::is_live(&fresh.status) {
        service::schedule_notices(&s.db, &fresh).await?;
    } else {
        service::cancel_scheduled_notices(&s.db, fresh.id, "reminders are off").await?;
    }
    Ok(Json(
        json!({ "subscription": service::sub_json(&s.db, &fresh, false).await }),
    ))
}

pub async fn reminders_preview(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let product_id = q
        .get("product_id")
        .and_then(|v| Uuid::parse_str(v.trim()).ok())
        .ok_or_else(|| AppError::Validation("Choose the item to preview reminders for.".into()))?;
    let preview = service::reminders_preview(&s.db, tenant, product_id).await?;
    Ok(Json(json!({ "preview": preview })))
}

pub async fn reminders_approve(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let product_id = body
        .get("product_id")
        .and_then(Value::as_str)
        .and_then(|v| Uuid::parse_str(v.trim()).ok())
        .ok_or_else(|| {
            AppError::Validation("Choose the item whose reminders you are approving.".into())
        })?;
    if body.get("confirm").and_then(Value::as_bool) != Some(true) {
        return Err(AppError::Validation(
            "Read the reminder messages and timing, then confirm to approve them for this item."
                .into(),
        ));
    }
    let actor = body
        .get("approved_by")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .unwrap_or_else(|| "account owner".to_string());
    let out = service::approve_reminders(&s.db, tenant, &actor, product_id).await?;
    Ok(Json(out))
}

pub async fn retention_list(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let items = service::retention_list(&s.db, tenant).await?;
    Ok(Json(json!({ "retention": items, "draft": true })))
}

pub async fn retention_set(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(kind): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let valid = service::RETENTION_KINDS.iter().any(|(k, _, _)| *k == kind);
    if !valid {
        return Err(AppError::NotFound("No such keeping-them item.".into()));
    }
    let enabled = body
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| AppError::Validation("Say whether to switch it on or off.".into()))?;
    service::ensure_retention_rows(&s.db, tenant).await?;
    sqlx::query(
        "UPDATE subscription_retention SET enabled = $3, updated_at = NOW() WHERE tenant_id = $1 AND kind = $2",
    )
    .bind(tenant)
    .bind(&kind)
    .bind(enabled)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;
    let items = service::retention_list(&s.db, tenant).await?;
    Ok(Json(json!({ "retention": items })))
}

pub async fn run_due(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    // Fleet rule 4.14 — NO MACHINE CREDENTIAL TOUCHES MONEY: the due pass can charge saved
    // cards, so a durable API key (role `workspace` or `read_only`) is refused here in the
    // fleet's one sentence; a signed-in person runs it from the console.
    if matches!(c.role.as_str(), "workspace" | "read_only") {
        return Err(AppError::ForbiddenReason(
            crate::api_proxy::FINANCE_REFUSAL.to_string(),
        ));
    }
    let tenant = tenant_of(&c)?;
    let rep = service::run_jobs(&s.db, Some(tenant)).await?;
    Ok(Json(json!({ "ran": rep })))
}

// ── The customer's own page (portal token) ───────────────────────────────────────────────────

async fn sub_from_token(s: &crate::AppState, token: &str) -> Result<SubRow> {
    let token = Uuid::parse_str(token.trim())
        .map_err(|_| AppError::NotFound("That subscription page was not found.".into()))?;
    Ok(service::load_by_token(&s.db, token)
        .await?
        .ok_or_else(|| AppError::NotFound("That subscription page was not found.".into()))?)
}

async fn plans_for(s: &crate::AppState, sub: &SubRow) -> Vec<Value> {
    let rows = sqlx::query(
        "SELECT id, name, interval, price_cents, currency, sku
           FROM products
          WHERE tenant_id = $1 AND is_active = true AND interval <> 'one_off'
            AND COALESCE(item_type, 'product') <> 'internal' AND visibility <> 'internal'
          ORDER BY price_cents ASC LIMIT 50",
    )
    .bind(sub.tenant_id)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    rows.iter()
        .filter(|r| r.get::<String, _>("currency").eq_ignore_ascii_case(&sub.currency))
        .map(|r| {
            json!({
                "product_id": r.get::<Uuid, _>("id"),
                "name": r.get::<String, _>("name"),
                "interval": r.get::<String, _>("interval"),
                "price_cents": r.get::<i64, _>("price_cents"),
                "price_label": service::money(r.get::<i64, _>("price_cents"), &r.get::<String, _>("currency")),
                "sku": r.get::<Option<String>, _>("sku"),
            })
        })
        .collect()
}

async fn public_view(s: &crate::AppState, sub: &SubRow) -> Value {
    let business = service::tenant_name(&s.db, sub.tenant_id).await;
    let view = service::sub_json(&s.db, sub, true).await;
    let plans = plans_for(s, sub).await;
    json!({
        "subscription": view,
        "plans": plans,
        "business": business,
        "offer_kinds": ["Too expensive", "Not using it enough", "Missing a feature", "Switching to something else", "Something else"],
    })
}

pub async fn public_subscription(
    State(s): State<crate::AppState>,
    Path(token): Path<String>,
) -> ApiResult<Json<Value>> {
    let sub = sub_from_token(&s, &token).await?;
    Ok(Json(public_view(&s, &sub).await))
}

pub async fn public_cancel_offer(
    State(s): State<crate::AppState>,
    Path(token): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let sub = sub_from_token(&s, &token).await?;
    let reason = body.get("reason").and_then(Value::as_str);
    let offer = service::save_offer(reason, &sub);
    Ok(Json(json!({
        "offer": offer,
        "subscription": service::sub_json(&s.db, &sub, true).await,
        "cancel_link": format!("{}?action=cancel", service::portal_url(sub.portal_token)),
    })))
}

pub async fn public_cancel(
    State(s): State<crate::AppState>,
    Path(token): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let sub = sub_from_token(&s, &token).await?;
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // Taking the matching save option instead of canceling.
    match body.get("take_offer").and_then(Value::as_str) {
        Some("pause") => {
            let fresh = service::pause(&s.db, &sub, reason).await?;
            return Ok(Json(json!({
                "paused": true,
                "subscription": service::sub_json(&s.db, &fresh, true).await,
                "message": "Your subscription is paused. Nothing is charged while paused and your data is kept.",
            })));
        }
        Some("help") => {
            // Tell the account owner this customer asked for help before canceling. Nothing is canceled.
            let owner: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM users WHERE tenant_id = $1 ORDER BY created_at LIMIT 1",
            )
            .bind(sub.tenant_id)
            .fetch_optional(&s.db)
            .await
            .ok()
            .flatten();
            if let Some(uid) = owner {
                let (name, email) = service::contact_info(&s.db, sub.contact_id).await;
                let _ = sqlx::query(
                    "INSERT INTO notifications (tenant_id, user_id, title, message, body, notification_type, read)
                     VALUES ($1, $2, $3, $4, $4, 'subscription_cancel_help', false)",
                )
                .bind(sub.tenant_id)
                .bind(uid)
                .bind(format!("{} asked for help before canceling", if name == "there" { "A customer".to_string() } else { name.clone() }))
                .bind(format!(
                    "{} ({}) opened the cancel page for {} and asked for help first. Reason: {}. You can still cancel any time.",
                    name,
                    email.unwrap_or_default(),
                    sub.product_name,
                    reason.unwrap_or("not given")
                ))
                .execute(&s.db)
                .await;
            }
            return Ok(Json(json!({
                "help_requested": true,
                "subscription": service::sub_json(&s.db, &sub, true).await,
                "message": "Thanks — the account owner will reach out. You can still cancel below at any time.",
            })));
        }
        Some("downgrade") => {
            return Ok(Json(json!({
                "choose_plan": true,
                "subscription": service::sub_json(&s.db, &sub, true).await,
                "plans": plans_for(&s, &sub).await,
                "message": "Pick a smaller plan below. You can still cancel at any time.",
            })));
        }
        _ => {}
    }
    let immediate = body
        .get("immediate")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let fresh = service::cancel(&s.db, &sub, reason, immediate).await?;
    Ok(Json(json!({
        "canceled": true,
        "subscription": service::sub_json(&s.db, &fresh, true).await,
        "message": if immediate {
            "Your subscription is canceled now.".to_string()
        } else {
            format!("Your subscription is canceled and will end on {}. You will not be charged again.", service::date_label(fresh.current_period_end))
        },
    })))
}

pub async fn public_pause(
    State(s): State<crate::AppState>,
    Path(token): Path<String>,
) -> ApiResult<Json<Value>> {
    let sub = sub_from_token(&s, &token).await?;
    let fresh = service::pause(&s.db, &sub, Some("Paused by the customer")).await?;
    Ok(Json(json!({
        "paused": true,
        "subscription": service::sub_json(&s.db, &fresh, true).await,
        "message": "Your subscription is paused. Nothing is charged while paused.",
    })))
}

pub async fn public_resume(
    State(s): State<crate::AppState>,
    Path(token): Path<String>,
) -> ApiResult<Json<Value>> {
    let sub = sub_from_token(&s, &token).await?;
    let fresh = service::resume(&s.db, &sub).await?;
    Ok(Json(json!({
        "resumed": true,
        "subscription": service::sub_json(&s.db, &fresh, true).await,
        "message": "Your subscription is active again.",
    })))
}

pub async fn public_change_plan(
    State(s): State<crate::AppState>,
    Path(token): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let sub = sub_from_token(&s, &token).await?;
    if matches!(sub.status.as_str(), "canceled" | "cancelled") {
        return Err(AppError::Conflict(
            "This subscription is canceled. Buy a plan again to restart it.".into(),
        ));
    }
    let product_id = body
        .get("product_id")
        .and_then(Value::as_str)
        .and_then(|v| Uuid::parse_str(v.trim()).ok())
        .ok_or_else(|| AppError::Validation("Choose the plan you want.".into()))?;
    let row = sqlx::query(
        "SELECT name, sku, interval, price_cents, currency, visibility, COALESCE(item_type, 'product') AS item_type
           FROM products WHERE id = $1 AND tenant_id = $2 AND is_active = true",
    )
    .bind(product_id)
    .bind(sub.tenant_id)
    .fetch_optional(&s.db)
    .await
    .map_err(AppError::Database)?;
    let Some(row) = row else {
        return Err(AppError::NotFound("That plan was not found.".into()));
    };
    let interval: String = row.get("interval");
    if interval == "one_off" {
        return Err(AppError::Validation(
            "That item is a one-time purchase, not a plan.".into(),
        ));
    }
    if row.get::<String, _>("visibility") == "internal" {
        return Err(AppError::NotFound("That plan was not found.".into()));
    }
    let currency: String = row.get("currency");
    if !currency.eq_ignore_ascii_case(&sub.currency) {
        return Err(AppError::Validation(
            "A subscription's currency cannot change. Pick a plan in the same currency.".into(),
        ));
    }
    let amount: i64 = row.get("price_cents");
    if amount <= 0 {
        return Err(AppError::Validation(
            "That plan does not have a price yet. Pick another plan or contact the business."
                .into(),
        ));
    }
    sqlx::query(
        "UPDATE subscriptions
            SET product_id = $2, product_name = $3, sku = $4, interval = $5, amount_cents = $6,
                next_amount_cents = NULL, price_change_at = NULL,
                status = CASE WHEN status IN ('canceling', 'paused') THEN 'active' ELSE status END,
                cancel_at_period_end = false, cancel_requested_at = NULL, cancel_reason = NULL,
                paused_at = NULL, pause_reason = NULL, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $7",
    )
    .bind(sub.id)
    .bind(product_id)
    .bind(row.get::<String, _>("name"))
    .bind(row.get::<Option<String>, _>("sku"))
    .bind(&interval)
    .bind(amount)
    .bind(sub.tenant_id)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;
    let fresh = service::load(&s.db, sub.tenant_id, sub.id).await?;
    service::schedule_notices(&s.db, &fresh).await?;
    Ok(Json(json!({
        "changed": true,
        "subscription": service::sub_json(&s.db, &fresh, true).await,
        "message": "Your plan has been changed.",
    })))
}

pub async fn public_update_card(
    State(s): State<crate::AppState>,
    Path(token): Path<String>,
) -> ApiResult<Json<Value>> {
    let sub = sub_from_token(&s, &token).await?;
    let url = service::create_update_card_invoice(&s.db, &sub).await?;
    Ok(Json(json!({
        "pay_url": url,
        "amount_cents": sub.next_amount_cents.unwrap_or(sub.amount_cents),
        "message": "Open the secure page to enter your new card. Your card details never touch this app.",
    })))
}

pub async fn public_monthly_reminders(
    State(s): State<crate::AppState>,
    Path(token): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let sub = sub_from_token(&s, &token).await?;
    let want = body.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    sqlx::query(
        "UPDATE subscriptions SET monthly_reminder_requested = $2, updated_at = NOW() WHERE id = $1",
    )
    .bind(sub.id)
    .bind(want)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;
    let fresh = service::load_by_id(&s.db, sub.id).await?;
    service::schedule_notices(&s.db, &fresh).await?;
    Ok(Json(json!({
        "monthly_reminder_requested": want,
        "message": if want { "You will get a reminder 3 days before each monthly renewal." } else { "The monthly reminder is off." },
    })))
}

// ── The customer page (/s/<token>) ──────────────────────────────────────────────────────────

pub async fn public_page(State(s): State<crate::AppState>, Path(token): Path<String>) -> Response {
    let sub = match sub_from_token(&s, &token).await {
        Ok(x) => x,
        Err(_) => {
            return (
                StatusCode::NOT_FOUND,
                Html("<html><body><h1>Subscription page not found</h1><p>Please use the link in your email.</p></body></html>".to_string()),
            )
                .into_response();
        }
    };
    let business = service::tenant_name(&s.db, sub.tenant_id).await;
    Html(page_html(&token, &business, &sub.product_name)).into_response()
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn page_html(token: &str, business: &str, plan: &str) -> String {
    let b = html_escape(business);
    let p = html_escape(plan);
    let api = format!("/api/public/subscriptions/{}", token);
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Your subscription — {p}</title>
<style>
body{{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;background:#f6f7f9;color:#111;margin:0;padding:24px}}
.card{{max-width:640px;margin:0 auto;background:#fff;border-radius:14px;padding:24px;box-shadow:0 2px 12px rgba(0,0,0,.06)}}
h1{{font-size:22px;margin:0 0 4px}} h2{{font-size:16px;margin:22px 0 8px}}
.muted{{color:#666;font-size:14px}} .row{{display:flex;justify-content:space-between;padding:6px 0;border-bottom:1px solid #eee;gap:12px}}
.btn{{display:inline-block;border:0;border-radius:8px;padding:10px 16px;font-size:15px;cursor:pointer;margin:6px 8px 0 0;background:#111;color:#fff}}
.btn.alt{{background:#e9ecf1;color:#111}} .btn.danger{{background:#b42318;color:#fff}}
.msg{{margin-top:12px;padding:10px 12px;border-radius:8px;background:#eef4ff;font-size:14px}}
.err{{background:#fdecea;color:#7a1c12}}
label{{display:block;font-size:13px;color:#333;margin-top:8px}}
select,textarea{{width:100%;box-sizing:border-box;padding:8px;border:1px solid #ccc;border-radius:8px;font-size:14px;margin-top:4px}}
.hide{{display:none}}
</style></head><body><div class="card">
<h1 id="planTitle">Your {p} subscription</h1>
<div class="muted" id="biz">{b}</div>
<div id="details" class="muted" style="margin-top:14px">Loading…</div>
<div id="msg" class="msg hide"></div>

<h2>Manage your plan</h2>
<button class="btn alt" onclick="updateCard()">Update your card</button>
<button class="btn alt" id="pauseBtn" onclick="pauseSub()">Pause</button>
<button class="btn alt" id="resumeBtn" onclick="resumeSub()">Resume</button>
<button class="btn alt" onclick="showPlans()">Change plan</button>
<button class="btn danger" id="cancelBtn" onclick="startCancel()">Cancel subscription</button>
<div id="plans" class="hide" style="margin-top:10px"></div>
<div id="monthlyBox" class="hide" style="margin-top:8px"></div>

<div id="cancelBox" class="hide" style="margin-top:16px;border-top:1px solid #eee;padding-top:12px">
  <h2>Cancel subscription</h2>
  <label for="reason">May we ask why you are leaving? (optional)</label>
  <select id="reason">
    <option value="">Prefer not to say</option>
    <option>Too expensive</option>
    <option>Not using it enough</option>
    <option>Missing a feature</option>
    <option>Switching to something else</option>
    <option>Something else</option>
  </select>
  <button class="btn alt" onclick="askOffer()">Continue</button>
  <div id="offerBox" class="hide" style="margin-top:12px"></div>
  <div style="margin-top:10px">
    <button class="btn danger" id="confirmCancelBtn" onclick="confirmCancel(false)">Cancel at the end of the paid period</button>
    <button class="btn alt" onclick="confirmCancel(true)">Cancel now</button>
  </div>
</div>
<div class="muted" style="margin-top:18px">Need help? Reply to any email from {b}.</div>
</div>
<script>
var API = {api_json};
var SUB = null; var PLANS = [];
function esc(s){{return String(s==null?'':s).replace(/[&<>"]/g,function(c){{return {{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}}[c];}});}}
function say(text, isErr){{var m=document.getElementById('msg');m.textContent=text;m.className='msg'+(isErr?' err':'');}}
async function call(method, path, body){{
  var r = await fetch(API + path, {{method: method, headers: {{'Content-Type':'application/json'}}, body: body?JSON.stringify(body):undefined}});
  var j = await r.json().catch(function(){{return {{}};}});
  if(!r.ok){{ throw new Error(j.error||j.message||('Request failed ('+r.status+')')); }}
  return j;
}}
function render(data){{
  SUB = data.subscription; PLANS = data.plans || [];
  var d = SUB;
  document.getElementById('planTitle').textContent = 'Your ' + d.product_name + ' subscription';
  var rows = [
    ['Status', d.status_label],
    ['Plan', d.product_name],
    ['Amount', d.amount_label + ' / ' + d.interval],
    ['Renewal date', new Date(d.current_period_end).toLocaleDateString(undefined, {{year:'numeric',month:'long',day:'numeric'}})],
    ['Card on file', d.card_label]
  ];
  if(d.trial_end) rows.push(['Trial ends', new Date(d.trial_end).toLocaleDateString()]);
  if(d.next_amount_cents) rows.push(['New price', '$' + (d.next_amount_cents/100).toFixed(2) + ' from ' + new Date(d.price_change_at).toLocaleDateString()]);
  if(d.cancel_at_period_end) rows.push(['Cancels', 'At the end of the paid period']);
  document.getElementById('details').innerHTML = rows.map(function(r){{return '<div class="row"><span>'+esc(r[0])+'</span><span><b>'+esc(r[1])+'</b></span></div>';}}).join('');
  document.getElementById('cancelBtn').style.display = (d.status==='canceled'||d.status==='cancelled') ? 'none' : '';
  document.getElementById('pauseBtn').style.display = (d.status==='active'||d.status==='trialing'||d.status==='past_due') ? '' : 'none';
  document.getElementById('resumeBtn').style.display = (d.status==='paused'||d.status==='canceling') ? '' : 'none';
  var mb = document.getElementById('monthlyBox');
  if(d.interval === 'monthly'){{
    mb.className='';
    mb.innerHTML = '<label style="display:flex;gap:8px;align-items:center"><input type="checkbox" id="monthlyChk" '+((d.monthly_reminder_requested)?'checked':'')+' onchange="toggleMonthly(this.checked)"> Remind me 3 days before each monthly renewal</label>';
  }}
}}
async function load(){{ var d = await call('GET',''); render(d); }}
async function updateCard(){{ try{{ var d = await call('POST','/update-card',{{}}); say(d.message + ' Opening the secure page…'); window.location = d.pay_url; }}catch(e){{ say(e.message, true); }} }}
async function pauseSub(){{ try{{ var d = await call('POST','/pause',{{}}); say(d.message); await load(); }}catch(e){{ say(e.message,true); }} }}
async function resumeSub(){{ try{{ var d = await call('POST','/resume',{{}}); say(d.message); await load(); }}catch(e){{ say(e.message,true); }} }}
async function toggleMonthly(on){{ try{{ var d = await call('POST','/monthly-reminders',{{enabled:on}}); say(d.message); }}catch(e){{ say(e.message,true); }} }}
function showPlans(){{
  var box = document.getElementById('plans');
  box.className='';
  box.innerHTML = '<h2>Choose a plan</h2>' + PLANS.map(function(p){{
    return '<button class="btn alt" onclick="changePlan(\''+p.product_id+'\')">'+esc(p.name)+' — '+esc(p.price_label)+' / '+esc(p.interval)+'</button>';
  }}).join('') + '<div class="muted" style="margin-top:6px">Picking a plan keeps your data and keeps you subscribed.</div>';
}}
async function changePlan(id){{ try{{ var d = await call('POST','/change-plan',{{product_id:id}}); say(d.message); document.getElementById('plans').className='hide'; await load(); }}catch(e){{ say(e.message,true); }} }}
function startCancel(){{ document.getElementById('cancelBox').className=''; document.getElementById('offerBox').className='hide'; }}
async function askOffer(){{
  try{{
    var reason = document.getElementById('reason').value;
    var d = await call('POST','/cancel-offer',{{reason:reason}});
    var o = d.offer; var box = document.getElementById('offerBox');
    box.className=''; box.innerHTML = '<div class="msg"><b>'+esc(o.title)+'</b><br>'+esc(o.body)+'</div>' +
      '<button class="btn" onclick="takeOffer(\''+o.kind+'\')">'+esc(o.button)+'</button>' +
      '<div class="muted" style="margin-top:6px">You can still cancel below at any time.</div>';
  }}catch(e){{ say(e.message,true); }}
}}
async function takeOffer(kind){{
  try{{
    if(kind === 'downgrade'){{ showPlans(); return; }}
    var reason = document.getElementById('reason').value;
    var d = await call('POST','/cancel',{{reason:reason, take_offer:kind}});
    if(d.paused){{ say(d.message); document.getElementById('cancelBox').className='hide'; await load(); return; }}
    say(d.message);
  }}catch(e){{ say(e.message,true); }}
}}
async function confirmCancel(immediate){{
  try{{
    var reason = document.getElementById('reason').value;
    var d = await call('POST','/cancel',{{reason:reason, immediate:immediate}});
    say(d.message); document.getElementById('cancelBox').className='hide'; await load();
  }}catch(e){{ say(e.message,true); }}
}}
load().catch(function(e){{ say(e.message, true); }});
</script></body></html>"#,
        p = p,
        b = b,
        api_json = serde_json::to_string(&api).unwrap_or_else(|_| "\"\"".to_string())
    )
}

// Keep unused imports tidy for the linter.
#[allow(dead_code)]
fn _unused(_: Duration, _: Utc) {}
