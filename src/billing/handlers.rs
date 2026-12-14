use super::credits;
use super::models::*;
use crate::auth::models::Claims;
use crate::errors::validate_pagination;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

fn count_or_zero(v: Option<i64>) -> i64 {
    v.unwrap_or(0)
}

/// The billing-cycle vocabulary the schema CHECK enforces, declared ONCE so the create and
/// update arms cannot drift into accepting different values (kanban t_0c1c58d0).
const BILLING_CYCLES: [&str; 2] = ["monthly", "yearly"];

/// The cycle a tenant holds on the Free plan. Every free-plan writer in this crate writes this
/// same value (signup seat, admin tenant create, webhook `tenant.create`, and the cancellation
/// upsert's own INSERT arm); the cancel upsert's UPDATE arm now converges to it instead of
/// keeping the cancelled plan's cycle (kanban t_0c1c58d0).
const FREE_PLAN_BILLING_CYCLE: &str = "monthly";

/// The one validator for the billing-cycle vocabulary, shared by POST (create) and PATCH
/// (update) so a bad value is refused the same way on both arms. Measured live before this:
/// POST answered 422 while PATCH bound the value unvalidated and the DB CHECK surfaced as a
/// generic 500 "Database error" (kanban t_0c1c58d0).
fn validate_billing_cycle(cycle: &str) -> Result<(), AppError> {
    if BILLING_CYCLES.contains(&cycle) {
        Ok(())
    } else {
        Err(AppError::Validation(
            "billing_cycle must be 'monthly' or 'yearly'".to_string(),
        ))
    }
}

/// GET /api/billing/plans — List all active plans
pub async fn list_plans(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(p): Query<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let (page, per_page) = validate_pagination(
        p.get("page").and_then(|v| v.as_i64()),
        p.get("per_page").and_then(|v| v.as_i64()),
    );
    let offset = (page - 1) * per_page;

    // Rendered to the operator/customer as the plan ladder. `sort_order` is the operator's PIN and
    // stays first, but it is NOT a price: two CoreSwift rows carry `sort_order = 2` (Pro $29 and
    // Professional $79), and with no second key the tie was broken by whatever heap order Postgres
    // happened to return — measured live 2026-10-13 this list read Free 0 / Starter 29 /
    // **Professional 79 / Pro 29** / Enterprise 79 / Agency 149, i.e. a $79 plan above a $29 one
    // (kanban t_1fcaacb2, the same class the parent card fixed on missedcallrespondr). It is also
    // a paged read, so the missing tie-break let a row repeat or vanish across pages. Fleet rule
    // for a plan catalogue: cheapest-first — `sort_order` (operator pin) → price → name → id.
    // THE OFF-SALE TIERS, FOR THE OPERATOR ONLY (2026-11-27). `Inbox` and `Pro` ship
    // `is_active = false`, so the active-only read above never returns them — and nothing else in
    // any console listed them, which left the `$1` Inbox plan visible to nobody and switchable only
    // by SQL. `?include_inactive=1` answers the whole catalogue WITH each row's state, and it is
    // gated on the real platform-admin flag: a member of the public, and an ordinary account
    // owner, keep exactly the active-only list they had.
    let wants_inactive = p
        .get("include_inactive")
        .and_then(|v| match v {
            serde_json::Value::Bool(b) => Some(*b),
            serde_json::Value::String(s) => Some(s == "1" || s.eq_ignore_ascii_case("true")),
            serde_json::Value::Number(n) => Some(n.as_i64().unwrap_or(0) != 0),
            _ => None,
        })
        .unwrap_or(false);
    let include_inactive = wants_inactive
        && crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub)
            .await
            .is_ok();

    let plans = sqlx::query_as::<_, Plan>(
        "SELECT * FROM plans WHERE ($3 OR is_active = true) \
         ORDER BY sort_order ASC NULLS LAST, price_monthly ASC NULLS LAST, name ASC, id ASC \
         LIMIT $1 OFFSET $2",
    )
    .bind(per_page)
    .bind(offset)
    .bind(include_inactive)
    .fetch_all(&s.db)
    .await?;

    let total = count_or_zero(
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT COUNT(*) FROM plans WHERE ($1 OR is_active = true)",
        )
        .bind(include_inactive)
        .fetch_one(&s.db)
        .await?,
    );

    // Does this install have a card rail at all? (kanban t_da0e10b9, re-pointed at the per-plan
    // processor model by t_d1a19cf8.) True when SOME processor is configured AND active on the
    // platform's own workspace — the workspace that sells these plans. The customer's plan screen
    // offers a card button only when the answer is yes; the session route names the exact refusal
    // (plan processor unset, untested, or keys missing) the moment a buyer presses it.
    let card_checkout = crate::billing::checkout::any_processor_ready(&s.db).await;
    // …and does it have the PayPal rail? Two rails, two switches: each is offered only when it can
    // actually take money (David, 2026-12-11).
    let paypal_ready = crate::billing::checkout::paypal_ready(&s.db).await;

    // THE TWO NUMBERS, SIDE BY SIDE. Each priced plan answers with its list price and its card price
    // in integer cents, derived by `billing::rails` — the page prints arithmetic it was given and
    // never computes money itself. `plans.price_monthly` is the CARD price (today's price).
    let cent_rows: Vec<(Uuid, i64, i64)> = sqlx::query_as(
        "SELECT id, round(COALESCE(price_monthly, 0) * 100)::bigint, \
                round(COALESCE(price_yearly, 0) * 100)::bigint \
           FROM plans WHERE ($1 OR is_active = true)",
    )
    .bind(include_inactive)
    .fetch_all(&s.db)
    .await?;
    let price_cents: std::collections::HashMap<Uuid, (i64, i64)> = cent_rows
        .into_iter()
        .map(|(id, monthly, yearly)| (id, (monthly, yearly)))
        .collect();

    let mut plans_json = serde_json::to_value(&plans).unwrap_or_else(|_| json!([]));
    if let Some(rows) = plans_json.as_array_mut() {
        for row in rows.iter_mut() {
            let plan_id = row
                .get("id")
                .and_then(Value::as_str)
                .and_then(|v| Uuid::parse_str(v).ok());
            let Some((monthly_cents, yearly_cents)) =
                plan_id.and_then(|id| price_cents.get(&id).copied())
            else {
                continue;
            };
            let month =
                crate::billing::rails::prices_for(crate::billing::rails::Rail::Card, monthly_cents);
            let year =
                crate::billing::rails::prices_for(crate::billing::rails::Rail::Card, yearly_cents);
            // A plan with no price is not priced in two ways: it carries no `pricing` block at all,
            // so the page can never print "$0.00 — 5% off" on the free plan.
            if monthly_cents <= 0 && yearly_cents <= 0 {
                continue;
            }
            if let Some(obj) = row.as_object_mut() {
                obj.insert(
                    "pricing".to_string(),
                    json!({
                        "monthly": {
                            "list_cents": month.list_cents,
                            "card_cents": month.charged_cents,
                            "discount_cents": month.discount_cents,
                        },
                        "yearly": {
                            "list_cents": year.list_cents,
                            "card_cents": year.charged_cents,
                            "discount_cents": year.discount_cents,
                        },
                    }),
                );
            }
        }
    }

    Ok(Json(json!({
        "plans": plans_json,
        "total": total,
        "page": page,
        "per_page": per_page,
        "card_checkout": card_checkout,
        "rails": {
            "card": {"available": card_checkout},
            "paypal": {"available": paypal_ready},
        },
        "discount_copy": crate::billing::rails::CARD_DISCOUNT_COPY,
    })))
}

/// POST /api/billing/plans — Create a plan (admin only)
/// A RECURRING PRICE MUST SAY HOW OFTEN (measured 2026-11-25: "priceType: recurring saves with no
/// interval… every one returning 200"). Returns the validated triplet, or a refusal that names the fix.
///
/// The rule is deliberately one-sided: a plan may be one_time with no interval, and may carry an interval
/// for information, but `recurring` without a unit is refused — that is the state that produced a
/// subscription billing on a schedule nobody recorded.
fn settled_billing(
    price_type: Option<&str>,
    interval: Option<&str>,
    count: Option<i32>,
) -> Result<(Option<String>, Option<String>, Option<i32>), AppError> {
    let ptype = match price_type.map(|v| v.trim().to_lowercase()) {
        None => None,
        Some(v) if v.is_empty() => None,
        Some(v) if v == "one_time" || v == "onetime" || v == "one-time" => {
            Some("one_time".to_string())
        }
        Some(v) if v == "recurring" || v == "reoccurring" || v == "subscription" => {
            Some("recurring".to_string())
        }
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "price_type \"{other}\" is not recognised — use one_time or recurring"
            )))
        }
    };
    let unit = match interval.map(|v| v.trim().to_lowercase()) {
        None => None,
        Some(v) if v.is_empty() => None,
        Some(v) if matches!(v.as_str(), "day" | "week" | "month" | "year") => Some(v),
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "billing_interval \"{other}\" is not recognised — use day, week, month or year"
            )))
        }
    };
    if let Some(c) = count {
        if c <= 0 {
            return Err(AppError::BadRequest(
                "billing_interval_count must be 1 or more".to_string(),
            ));
        }
    }
    if ptype.as_deref() == Some("recurring") && unit.is_none() {
        return Err(AppError::BadRequest(
            "a recurring price needs billing_interval (day, week, month or year) — refusing to save a              subscription that does not say how often it bills"
                .to_string(),
        ));
    }
    Ok((ptype, unit, count))
}

/// The processor a plan may name (kanban t_d1a19cf8). Two conditions, both from the database:
///   * it is one of the three real processors (`available_providers.key`);
///   * a Test connection for it has PASSED on the platform's own workspace — the workspace that is
///     selling these plans. That is what makes "the plan editor shows only the processors whose Test
///     connection has PASSED" a server fact, not a screen rule.
///
/// A new plan with no processor named inherits the platform's ACTIVE processor, so an operator who has
/// already chosen one does not have to choose again per plan.
async fn plan_processor_for_write(
    state: &AppState,
    requested: Option<&str>,
) -> ApiResult<Option<String>> {
    use crate::payment_processors::slots;

    let requested = requested.map(str::trim).filter(|p| !p.is_empty());
    let Some(name) = requested else {
        return Ok(slots::platform_active(&state.db).await);
    };
    let provider = name.to_ascii_lowercase();
    if !slots::is_known(&provider) {
        return Err(AppError::BadRequest(format!(
            "\"{name}\" is not a payment processor this app can charge on — choose stripe, nmi or epi. \
             Nothing was changed."
        )));
    }
    let proved = slots::tested_processors_platform(&state.db)
        .await
        .contains(&provider);
    if !proved {
        return Err(AppError::BadRequest(format!(
            "{} cannot be chosen for a plan yet: its Test connection has not passed. Open Integration \
             Center → Payment processors, paste its keys and press Test connection — then choose it \
             here. Nothing was changed.",
            slots::provider_name(&provider)
        )));
    }
    Ok(Some(provider))
}

pub async fn create_plan(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreatePlanRequest>,
) -> ApiResult<impl IntoResponse> {
    // A recurring price without an interval is refused here, before any write (2026-11-25).
    let (price_type, interval, interval_count) = settled_billing(
        r.price_type.as_deref(),
        r.billing_interval.as_deref(),
        r.billing_interval_count,
    )?;
    // PLATFORM AUTHORITY, NOT A ROLE STRING (2026-11-27). This gate read `c.role != "agency_admin"`,
    // and NO user on this app carries that role (every registration path writes `owner`), so the
    // operator's own console got 403 on every plan write: the payment page for a plan, an off-sale
    // tier's switch and a plan's deletion were all unreachable, measured live against the platform
    // admin. The authority is the `users.is_platform_admin` column, resolved here exactly as every
    // other admin surface resolves it.
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;
    if r.name.is_empty() || r.slug.is_empty() {
        return Err(AppError::Validation(
            "Name and slug are required".to_string(),
        ));
    }

    // WHICH PROCESSOR CHARGES FOR THIS PLAN (kanban t_d1a19cf8): a real reference, validated against a
    // PASSING Test connection, inheriting the platform's active processor when the operator names none.
    let payment_processor = plan_processor_for_write(&s, r.payment_processor.as_deref()).await?;

    let plan = sqlx::query_as::<_, Plan>(
        r#"INSERT INTO plans (id, name, slug, description, price_monthly, price_yearly, features, payment_processor, thank_you_url, price_type, billing_interval, billing_interval_count, is_active, sort_order)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, COALESCE($13, true), COALESCE($14, 0)) RETURNING *"#
    )
    .bind(Uuid::new_v4())
    .bind(&r.name)
    .bind(&r.slug)
    .bind(&r.description)
    .bind(Decimal::from_f64_retain(r.price_monthly).unwrap_or(Decimal::ZERO))
    .bind(Decimal::from_f64_retain(r.price_yearly).unwrap_or(Decimal::ZERO))
    .bind(&r.features)
    .bind(&payment_processor)
    .bind(&r.thank_you_url)
    .bind(&price_type)
    .bind(&interval)
    .bind(interval_count)
    .bind(r.is_active)
    .bind(r.sort_order)
    .fetch_one(&s.db)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref d) = e {
            if d.constraint() == Some("plans_slug_key") {
                return AppError::Duplicate(format!("Plan slug '{}' exists", r.slug));
            }
        }
        AppError::Database(e)
    })?;

    Ok((StatusCode::CREATED, Json(json!(plan))))
}

/// GET /api/billing/plans/{id} — Get plan details
pub async fn get_plan(
    State(s): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let plan = sqlx::query_as::<_, Plan>("SELECT * FROM plans WHERE id = $1")
        .bind(id)
        .fetch_optional(&s.db)
        .await?
        .ok_or(AppError::NotFound(format!("Plan {id} not found")))?;

    Ok(Json(json!(plan)))
}

/// GET /api/billing/plans/slug/{slug} — one plan by slug, ACTIVE OR NOT.
///
/// The Inbox plan ($1/month, $10/year) ships `is_active = false` until a payment page exists, so
/// `GET /plans` (which filters on `is_active`) cannot show it. This read is what lets the console
/// display the standalone door honestly — its own annual price and a "Request this plan" path
/// instead of a purchase button — without activating a plan nobody can pay for.
pub async fn get_plan_by_slug(
    State(s): State<AppState>,
    Path(slug): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let plan = sqlx::query_as::<_, Plan>("SELECT * FROM plans WHERE slug = $1")
        .bind(&slug)
        .fetch_optional(&s.db)
        .await?
        .ok_or(AppError::NotFound(format!("Plan {slug} not found")))?;

    Ok(Json(json!(plan)))
}

/// PATCH /api/billing/plans/{id} — Update plan (admin only)
pub async fn update_plan(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdatePlanRequest>,
) -> ApiResult<impl IntoResponse> {
    // PLATFORM AUTHORITY, NOT A ROLE STRING (2026-11-27). This gate read `c.role != "agency_admin"`,
    // and NO user on this app carries that role (every registration path writes `owner`), so the
    // operator's own console got 403 on every plan write: the payment page for a plan, an off-sale
    // tier's switch and a plan's deletion were all unreachable, measured live against the platform
    // admin. The authority is the `users.is_platform_admin` column, resolved here exactly as every
    // other admin surface resolves it.
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let existing = sqlx::query_as::<_, Plan>("SELECT * FROM plans WHERE id = $1")
        .bind(id)
        .fetch_optional(&s.db)
        .await?
        .ok_or(AppError::NotFound(format!("Plan {id} not found")))?;

    let price_monthly = r
        .price_monthly
        .and_then(Decimal::from_f64_retain)
        .unwrap_or(existing.price_monthly);
    let price_yearly = r
        .price_yearly
        .and_then(Decimal::from_f64_retain)
        .unwrap_or(existing.price_yearly);

    // The billing schedule, validated against what is already stored so a plan cannot lose its interval
    // by being edited with only a price in the payload.
    let (price_type, interval, interval_count) = settled_billing(
        r.price_type.as_deref().or(existing.price_type.as_deref()),
        r.billing_interval
            .as_deref()
            .or(existing.billing_interval.as_deref()),
        r.billing_interval_count.or(existing.billing_interval_count),
    )?;

    // THE PLAN'S PROCESSOR (kanban t_d1a19cf8). Three states, deliberately distinct: absent = leave it,
    // `""` = clear it (inherit the platform's active processor), a name = switch it after the same
    // PASSING-Test validation the create arm applies.
    let processor_write: Option<String> = match r.payment_processor.as_deref() {
        None => existing.payment_processor.clone(),
        Some("") => None,
        Some(name) => plan_processor_for_write(&s, Some(name)).await?,
    };

    let plan = sqlx::query_as::<_, Plan>(
        r#"UPDATE plans SET
            name = COALESCE($1, name),
            description = COALESCE($2, description),
            price_monthly = $3,
            price_yearly = $4,
            features = COALESCE($5, features),
            payment_processor = $6,
            thank_you_url = COALESCE($7, thank_you_url),
            is_active = COALESCE($8, is_active),
            price_type = $10,
            billing_interval = $11,
            billing_interval_count = $12,
            sort_order = COALESCE($13, sort_order),
            updated_at = NOW()
           WHERE id = $9 RETURNING *"#,
    )
    .bind(&r.name)
    .bind(&r.description)
    .bind(price_monthly)
    .bind(price_yearly)
    .bind(&r.features)
    .bind(&processor_write)
    .bind(&r.thank_you_url)
    .bind(r.is_active)
    .bind(id)
    .bind(&price_type)
    .bind(&interval)
    .bind(interval_count)
    .bind(r.sort_order)
    .fetch_one(&s.db)
    .await?;

    Ok(Json(json!(plan)))
}

/// DELETE /api/billing/plans/{id} — Delete plan (admin only)
pub async fn delete_plan(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    // PLATFORM AUTHORITY, NOT A ROLE STRING (2026-11-27). This gate read `c.role != "agency_admin"`,
    // and NO user on this app carries that role (every registration path writes `owner`), so the
    // operator's own console got 403 on every plan write: the payment page for a plan, an off-sale
    // tier's switch and a plan's deletion were all unreachable, measured live against the platform
    // admin. The authority is the `users.is_platform_admin` column, resolved here exactly as every
    // other admin surface resolves it.
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let r = sqlx::query("DELETE FROM plans WHERE id = $1")
        .bind(id)
        .execute(&s.db)
        .await?;

    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Plan {id} not found")));
    }
    Ok(Json(json!({"message": "Plan deleted"})))
}

/// The tenant's plan NAME, resolved through the SAME two steps `GET /api/billing/subscription`
/// answers (its `tenant_plans` row -> that plan's name, else the `free` plan row's name), so the
/// two surfaces can never disagree about which tier a workspace is on.
///
/// WHY IT LIVES HERE (2026-12-11): `GET /api/auth/me` is the one identity call every console makes
/// on boot. Carrying the plan name on it means the plan badge and the "Level" row can be painted
/// from a read that already succeeded, instead of waiting on a SECOND, heavier route that can be
/// refused or slow — the measured complaint was a console showing NO level at all while the account
/// was plainly on a paid tier. `checkPlan()` stays the authority and overwrites this when its own
/// read lands; this is the fallback that makes "no level" impossible while identity is known.
///
/// An install with no plan row AND no `free` row answers `None`: the badge then paints nothing,
/// because a tier nobody stored is not a tier to invent.
pub async fn tenant_plan_name(db: &sqlx::PgPool, tenant_id: Uuid) -> Option<String> {
    let own = sqlx::query_scalar::<_, String>(
        "SELECT p.name
           FROM tenant_plans tp
           JOIN plans p ON p.id = tp.plan_id
          WHERE tp.tenant_id = $1
          ORDER BY tp.created_at DESC
          LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if own.is_some() {
        return own;
    }
    sqlx::query_scalar::<_, String>("SELECT name FROM plans WHERE slug = 'free' LIMIT 1")
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
}

// ====== Subscription ======

/// GET /api/billing/subscription — Get current tenant's subscription
pub async fn get_subscription(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let sub = sqlx::query_as::<_, TenantPlan>("SELECT * FROM tenant_plans WHERE tenant_id = $1")
        .bind(tid)
        .fetch_optional(&s.db)
        .await?;

    match sub {
        Some(s) => Ok(Json(json!(s))),
        None => {
            let free_plan =
                sqlx::query_as::<_, Plan>("SELECT * FROM plans WHERE slug = 'free' LIMIT 1")
                    .fetch_optional(&s.db)
                    .await?;
            Ok(Json(
                json!({"subscription": null, "default_plan": free_plan}),
            ))
        }
    }
}

/// The upgrade-event body CoreSwift sends to FunnelSwift. Pure, so the product rule is testable:
/// the affiliate fields are present ONLY when this product's attribution exists — never another
/// product's affiliate, never an empty string.
pub(crate) fn upgrade_event_payload(
    email: &str,
    plan_name: &str,
    plan_price: f64,
    event_id: &str,
    affiliate_id: Option<Uuid>,
) -> serde_json::Value {
    let mut payload = serde_json::json!({
        "source_app": "coreswift",
        "email": email,
        "plan_name": plan_name,
        "plan_price": plan_price,
        "event_id": event_id,
    });
    if let Some(affiliate_id) = affiliate_id {
        payload["affiliate_id"] = serde_json::json!(affiliate_id);
        payload["product"] = serde_json::json!("coreswift");
    }
    payload
}

/// Fire-and-forget notification to FunnelSwift that a tenant upgraded to a paid plan,
/// so the referring affiliate is credited (permanent, no expiry).
///
/// THE MONEY EVENT CARRIES ONLY THIS PRODUCT'S AFFILIATE (kanban t_18083483): `affiliate_id` is
/// the `(person, coreswift)` attribution row read from `affiliate_attributions`, never a person's
/// affiliate for some other software and never an empty string (a caller that has no attribution
/// sends no affiliate-shaped field at all).
pub(crate) async fn notify_funnelswift_upgrade(
    config: &crate::config::AppConfig,
    email: &str,
    plan_name: &str,
    plan_price: f64,
    event_id: &str,
    affiliate_id: Option<Uuid>,
) {
    if email.is_empty() || config.funnelswift_url.is_empty() {
        return;
    }
    let url = format!(
        "{}/api/v1/internal/affiliate/upgrade-event",
        config.funnelswift_url.trim_end_matches('/')
    );
    let key = config.internal_sync_key.clone();
    let payload = upgrade_event_payload(email, plan_name, plan_price, event_id, affiliate_id);
    crate::tenant_context::spawn_scoped(async move {
        let _ = reqwest::Client::new()
            .post(&url)
            .header("x-internal-key", key)
            .json(&payload)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await;
    });
}

/// Resolve the tenant's owner email + plan, and notify FunnelSwift if it's a PAID upgrade.
/// Free plan is the initial attribution (handled at tag time), not an upgrade.
pub(crate) async fn attribute_plan_upgrade(state: &AppState, tenant_id: Uuid, plan_id: Uuid) {
    let plan: Option<(String, Option<f64>)> =
        sqlx::query_as("SELECT name, price_monthly::float8 FROM plans WHERE id = $1")
            .bind(plan_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let Some((plan_name, price)) = plan else {
        return;
    };
    let plan_price = price.unwrap_or(0.0);
    if plan_price <= 0.0 {
        return;
    }
    let email: Option<String> = sqlx::query_scalar(
        "SELECT email FROM users WHERE tenant_id = $1 AND role = 'owner' LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some(email) = email else {
        return;
    };
    // THE (PERSON, PRODUCT) PAIR IS THE SOURCE OF TRUTH (kanban t_18083483). Read this product's
    // attribution for the person (the account column is a mirror, used only as a fallback for an
    // account that predates the pair table).
    let affiliate_id: Option<Uuid> = sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT COALESCE( \
             (SELECT affiliate_id FROM affiliate_attributions \
               WHERE person_email = lower($1) AND product = 'coreswift' LIMIT 1), \
             (SELECT referred_by_affiliate_id FROM tenants WHERE id = $2))",
    )
    .bind(&email)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
    .flatten();
    notify_funnelswift_upgrade(
        &state.config,
        &email,
        &plan_name,
        plan_price,
        &Uuid::new_v4().to_string(),
        affiliate_id,
    )
    .await
}

/// May this caller write the tenant's plan / billing record?
///
/// DECISION (kanban t_8d91f70c, measured 2026-10-02). Both writers of `tenant_plans` in this
/// module used to open with `role != "client_admin" && role != "agency_admin"`. **No user in the
/// live database holds `client_admin`** (`select role, count(*) from users group by 1` on
/// `coreswift_crm`: agency_admin 1, owner 5, admin 1, client_admin 0), so the predicate was
/// unsatisfiable and the only arm that binds a caller-chosen `billing_cycle` was unreachable for
/// every real customer — while the served workspace panel PRINTS the cycle as a stat
/// (`www-app/coreswift/index.html`, "Billing cycle" next to the Cancel button). Measured with a
/// token minted from this container's `JWT_SECRET`: `POST`/`PATCH /api/billing/subscription` -> 403
/// for the tenant's own `owner`, 200/422 for `agency_admin`, so the route itself is alive and only
/// the role gate refuses.
///
/// The intent question the card raised was "may the tenant's own owner/admin change its own
/// plan/cycle (the cancel arm's `is_tenant_billing_owner`), or is this operator-only?". Measured
/// against the app's own contracts, it is OPERATOR-only:
///
/// * these arms are not cycle-only. `PATCH` binds `plan_id` and `feature_overrides` as well, i.e.
///   a whole-column write of WHAT THE TENANT CAN ACCESS. The platform-gated overlay for exactly
///   that is `POST /api/admin/tenants/:id/overrides` (`module_registry::handlers::set_override`,
///   behind `require_platform_admin_middleware`), and the admin guide documents per-tenant
///   overrides as the ADMIN's instrument ("an explicit per-tenant entry in
///   `tenant_plans.feature_overrides` wins"). Handing `PATCH` to tenant `owner` would therefore
///   let any owner assign itself the most expensive plan and self-grant every feature;
/// * there is no payment or settlement path in this app to compensate: the checkout arm and its
///   provider webhooks were RETIRED 2026-09-25 (kanban t_0fe500d4), no payment provider exists in
///   the four `available_providers` integrations, and the retirement note states payment
///   collection "is a deliberate build rather than a wire-up". So "the tenant picks a paid plan"
///   would be a free elevation;
/// * that is the same shape — and the same answer — as David's own queue item WS-15 on
///   WorkflowSwift ("billing.enabled=false and no self-serve checkout ... restore a WORKING admin
///   plan-assignment path ... admin-only via the real platform-admin gate", proved with a
///   non-admin 403 and no plan row changed).
///
/// The authority is resolved the way this crate already resolves platform authority
/// (`auth::platform_admin`'s module doc: no role string can express it; it is the
/// `users.is_platform_admin` column resolved from the database by `claims.sub`, and it fails
/// closed for a missing row, a non-UUID subject or a NULL flag). `cancel_subscription` deliberately
/// keeps `is_tenant_billing_owner`: cancelling to Free is a tenant-scoped downshift and is a
/// different contract from assigning entitlements.
///
/// NOTE (out of scope here, carded): with this gate the operator can only write its OWN tenant
/// (`tid` comes from `Claims.aid`), and this app has no route that moves ANOTHER tenant onto a
/// plan — the WS-15 analogue for CoreSwift.
async fn require_subscription_operator(s: &AppState, c: &Claims) -> Result<(), AppError> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await
}

/// POST /api/billing/subscription — Create subscription
pub async fn create_subscription(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateSubscriptionRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;

    require_subscription_operator(&s, &c).await?;

    sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT id FROM plans WHERE id = $1 AND is_active = true",
    )
    .bind(r.plan_id)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Plan not found or inactive".to_string()))?;

    validate_billing_cycle(&r.billing_cycle)?;

    let count = count_or_zero(
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT COUNT(*) FROM tenant_plans WHERE tenant_id = $1",
        )
        .bind(tid)
        .fetch_one(&s.db)
        .await?,
    );

    if count > 0 {
        return Err(AppError::Duplicate(
            "Account already has a subscription".to_string(),
        ));
    }

    let sub = sqlx::query_as::<_, TenantPlan>(
        r#"INSERT INTO tenant_plans (id, tenant_id, plan_id, status, billing_cycle, trial_ends_at, current_period_starts_at, current_period_ends_at)
           VALUES ($1, $2, $3, 'trialing', $4, NOW() + INTERVAL '14 days', NOW(), NOW() + INTERVAL '1 month')
           RETURNING *"#
    )
    .bind(Uuid::new_v4()).bind(tid).bind(r.plan_id).bind(&r.billing_cycle)
    .fetch_one(&s.db).await?;

    // The mailbox states are settled in the SAME request that changed the plan (kanban
    // t_9207d95b): a `trial`/`receive_only` mailbox becomes `paid` the moment this answers, so the
    // console, the audit trail and the send path cannot disagree. Sending itself never waited for
    // this (it reads the plan), so a failure here is a bookkeeping warning, not a lost upgrade.
    if let Err(e) = crate::private_email::trial::reconcile_access_modes(&s.db, tid).await {
        tracing::warn!(
            error = %e,
            tenant = %tid,
            "could not settle mailbox states after a plan change"
        );
    }

    crate::audit::logger::log_event(
        &s.db,
        tid,
        Some(uid),
        "subscription.created",
        "subscription",
        Some(sub.id),
        Some(json!({"plan_id": r.plan_id})),
        None,
    )
    .await;

    // Credit the referring affiliate if this is a paid-plan subscription.
    attribute_plan_upgrade(&s, tid, r.plan_id).await;

    Ok((StatusCode::CREATED, Json(json!(sub))))
}

/// PATCH /api/billing/subscription — Update subscription
pub async fn update_subscription(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<UpdateSubscriptionRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;

    require_subscription_operator(&s, &c).await?;

    // This arm binds the caller's value straight into the column, so it must validate it the
    // same way the create arm does; without this the DB CHECK answered a generic 500.
    if let Some(cycle) = r.billing_cycle.as_deref() {
        validate_billing_cycle(cycle)?;
    }

    // The plan this arm can move the workspace ONTO must exist and be ON SALE (kanban
    // t_5d1d6d31). Before this, `plan_id` was bound straight into the column: a caller could park
    // a workspace on a plan whose only door is a dead checkout — the Inbox plan ships
    // `is_active = false` for exactly that reason. The refusal names the plan and changes nothing.
    let target_plan = match r.plan_id {
        Some(pid) => Some(crate::billing::lines::plan_for_write(&s.db, None, Some(pid)).await?),
        None => None,
    };

    let existing =
        sqlx::query_as::<_, TenantPlan>("SELECT * FROM tenant_plans WHERE tenant_id = $1")
            .bind(tid)
            .fetch_optional(&s.db)
            .await?
            .ok_or(AppError::NotFound("No subscription found".to_string()))?;

    let sub = sqlx::query_as::<_, TenantPlan>(
        r#"-- A plan change RESETS the period: the new line starts now, so a $29 plan after a $1 plan
           -- is one full period at $29 from this moment — never a partial charge on top of the $1
           -- (kanban t_5d1d6d31, "no proration surprise"). `plan_lines` closes the old line in the
           -- same statement (trigger, migration 144), so the two can never both be open.
           UPDATE tenant_plans SET
            plan_id = COALESCE($1, plan_id),
            billing_cycle = COALESCE($2, billing_cycle),
            feature_overrides = COALESCE($3, feature_overrides),
            status = CASE WHEN $1 IS NULL THEN status ELSE 'active' END,
            canceled_at = CASE WHEN $1 IS NULL THEN canceled_at ELSE NULL END,
            trial_ends_at = CASE WHEN $1 IS NULL THEN trial_ends_at ELSE NULL END,
            current_period_starts_at = CASE WHEN $1 IS NULL THEN current_period_starts_at ELSE NOW() END,
            current_period_ends_at = CASE WHEN $1 IS NULL THEN current_period_ends_at
                                          WHEN COALESCE($2, billing_cycle) = 'yearly' THEN NOW() + INTERVAL '1 year'
                                          ELSE NOW() + INTERVAL '1 month' END,
            updated_at = NOW()
           WHERE id = $4 RETURNING *"#,
    )
    .bind(target_plan.as_ref().map(|p| p.id))
    .bind(&r.billing_cycle)
    .bind(&r.feature_overrides)
    .bind(existing.id)
    .fetch_one(&s.db)
    .await?;

    // Same rule as `create_subscription`: the plan change and the mailbox's stored state settle
    // together, in this request (kanban t_9207d95b).
    if let Err(e) = crate::private_email::trial::reconcile_access_modes(&s.db, tid).await {
        tracing::warn!(
            error = %e,
            tenant = %tid,
            "could not settle mailbox states after a plan change"
        );
    }

    // The money trail: the plan it left (with its price) and the plan it is on now. The $1 line's
    // ending is the ledger's job; this row is what an operator reads in the audit log.
    let previous_money = crate::billing::lines::plan_money(&s.db, existing.plan_id).await?;
    let new_price = target_plan
        .as_ref()
        .and_then(|p| p.price_monthly.to_f64())
        .unwrap_or_else(|| previous_money.as_ref().map(|m| m.1).unwrap_or(0.0));

    crate::audit::logger::log_event(
        &s.db,
        tid,
        Some(uid),
        "subscription.updated",
        "subscription",
        Some(sub.id),
        Some(json!({
            "plan_id_old": existing.plan_id,
            "plan_id_new": sub.plan_id,
            "previous_plan_slug": previous_money.as_ref().map(|m| m.0.clone()),
            "previous_price_monthly": previous_money.as_ref().map(|m| m.1),
            "price_monthly": new_price,
            "previous_line_ended": existing.plan_id != sub.plan_id,
        })),
        None,
    )
    .await;

    // Credit the referring affiliate if the plan changed to a paid plan.
    if r.plan_id.is_some() {
        attribute_plan_upgrade(&s, tid, sub.plan_id).await;
    }

    Ok(Json(json!(sub)))
}

/// PUT /api/admin/tenants/:id/plan — put ANOTHER tenant on a plan (platform admin only).
///
/// WHY THIS EXISTS (kanban t_f1ffb865 — the WS-15 analogue). Before it, NO surface in this app
/// could move a tenant onto a plan. Both writers above take the tenant id from `Claims.aid`, so
/// the operator could only ever write its own workspace (`Swift Admin's Workspace`), and
/// `POST /api/billing/subscription` additionally 409s for any tenant that already holds a row —
/// which every signup seat writes. `admin_actions::router` carried /tenants, /users, /site,
/// /email-config, /modules, /plans/:slug/{modules,features} and /tenants/:id/{overrides,
/// entitlements} and no plan write at all. Measured 2026-10-02: 3 of 14 tenants had a
/// `tenant_plans` row (all `free|active|monthly`, the signup seat's own INSERT) and the rest had
/// no row at all, so every tenant was stuck on its signup plan with no way off it but hand SQL.
///
/// AUTHORITY. The route is mounted on `admin_actions::router`, which layers
/// `require_platform_admin_middleware` over every protected route, and the call below is defence
/// in depth (the same predicate, the same `users.is_platform_admin` column resolved from the DB
/// by `claims.sub`, failing closed). No role string is consulted — `agency_admin` is a role a
/// minted user can carry (measured on t_8d91f70c), which is exactly why the app resolves
/// platform authority from the column instead.
///
/// WHAT IT DELIBERATELY DOES NOT DO.
/// * It never decides pricing or entitlements: no `plans` row, no `plan_modules` /
///   `plan_module_features` assignment and no `tenant_plans.feature_overrides` is written. The
///   per-tenant entitlement instrument stays the platform-gated
///   `POST /api/admin/tenants/:id/overrides`.
/// * It never writes `credit_balance` / `lifetime_credits` — credits are their own contract.
/// * A tenant holding no row is NOT invented: the INSERT arm seats the plan and nothing else, so
///   the resolver sees a real plan instead of the `no_plan` legacy tolerance (which allows every
///   gated module).
///
/// Two arms, one statement. `tenant_plans` carries a real UNIQUE CONSTRAINT on `tenant_id`
/// (`tenant_plans_tenant_id_key`), so `ON CONFLICT (tenant_id)` is a genuine arbiter here — unlike
/// the phantom `ON CONFLICT (aid)` that got WS-15's predecessor deleted. The same shape is what
/// `cancel_subscription` already writes. The UPDATE arm clears `trial_ends_at`: it is read
/// (`monitoring::account_health_handler` queues a "trial expiring" reminder, `ai::engine` reports
/// it), and an `active` row left carrying one would keep advertising a trial that no longer runs.
pub async fn assign_tenant_plan(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(tenant_id): Path<Uuid>,
    Json(r): Json<AssignPlanRequest>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    // The target tenant must exist. Checked before the plan so a typo'd id is a 404 and not a
    // confusing 422 about a slug that was fine.
    let tenant: Option<(Option<String>,)> =
        sqlx::query_as("SELECT name FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    let Some((tenant_name,)) = tenant else {
        return Err(AppError::NotFound(format!("Tenant {tenant_id} not found")));
    };

    // Resolve the requested plan through the app's own plan vocabulary. A slug is unique in
    // `plans`. EVERY plan write asks `plan_for_write`, which refuses a plan that is not ON SALE
    // (kanban t_5d1d6d31): the Inbox plan ships `is_active = false` until a buyer can really pay,
    // and seating a workspace on it would hand a customer a plan whose only door is a dead
    // checkout. The refusal names the plan and changes nothing.
    let slug = r
        .plan_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let plan = crate::billing::lines::plan_for_write(&s.db, slug.as_deref(), r.plan_id).await?;
    let (plan_id, plan_slug, plan_name) = (plan.id, plan.slug, plan.name);
    let price_monthly = plan.price_monthly;

    // Cycle: an explicit value must be in the schema's vocabulary, otherwise an existing row
    // keeps its own cycle and a first-time assignment gets the first of the declared pair.
    let existing: Option<TenantPlan> =
        sqlx::query_as::<_, TenantPlan>("SELECT * FROM tenant_plans WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    let cycle: String = match r.billing_cycle.as_deref() {
        Some(cycle) => {
            validate_billing_cycle(cycle)?;
            cycle.to_string()
        }
        None => existing
            .as_ref()
            .map(|t| t.billing_cycle.clone())
            .unwrap_or_else(|| BILLING_CYCLES[0].to_string()),
    };

    let created_row = existing.is_none();

    // The plan the workspace is leaving, with its price: the audit row has to say that the OLD
    // line ended and what it cost, or "the $1 was cancelled" is unreadable afterwards
    // (kanban t_5d1d6d31).
    let previous_plan: Option<(String, Option<f64>)> = match existing.as_ref() {
        Some(t) => {
            sqlx::query_as(
                "SELECT slug, CAST(price_monthly AS double precision) FROM plans WHERE id = $1",
            )
            .bind(t.plan_id)
            .fetch_optional(&s.db)
            .await?
        }
        None => None,
    };

    let sub = sqlx::query_as::<_, TenantPlan>(
        r#"-- One statement, two arms. The conflict arbiter is the real unique constraint
           -- `tenant_plans_tenant_id_key` on (tenant_id); see the handler doc.
           INSERT INTO tenant_plans
               (id, tenant_id, plan_id, status, billing_cycle,
                current_period_starts_at, current_period_ends_at)
           VALUES ($1, $2, $3, 'active', $4, NOW(),
                   NOW() + CASE WHEN $4 = 'yearly' THEN INTERVAL '1 year' ELSE INTERVAL '1 month' END)
           ON CONFLICT (tenant_id) DO UPDATE SET
               plan_id = EXCLUDED.plan_id,
               status = 'active',
               billing_cycle = EXCLUDED.billing_cycle,
               canceled_at = NULL,
               trial_ends_at = NULL,
               current_period_starts_at = EXCLUDED.current_period_starts_at,
               current_period_ends_at = EXCLUDED.current_period_ends_at,
               updated_at = NOW()
           RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(plan_id)
    .bind(&cycle)
    .fetch_one(&s.db)
    .await?;

    // Settle the mailbox states in the same request as the plan move (kanban t_9207d95b). This is
    // the writer the console's upgrade path uses, so `receive_only` must not survive it.
    if let Err(e) = crate::private_email::trial::reconcile_access_modes(&s.db, tenant_id).await {
        tracing::warn!(
            error = %e,
            tenant = %tenant_id,
            "could not settle mailbox states after a plan change"
        );
    }

    crate::audit::logger::log_event(
        &s.db,
        tenant_id,
        Uuid::parse_str(&c.sub).ok(),
        "subscription.plan_assigned",
        "subscription",
        Some(sub.id),
        Some(json!({
            "plan_id_old": existing.as_ref().map(|t| t.plan_id),
            "plan_id_new": plan_id,
            "plan_slug": plan_slug,
            "billing_cycle": cycle,
            "created_row": created_row,
            "assigned_by": c.sub,
            // The money trail (kanban t_5d1d6d31): what the workspace was on, what it cost, and
            // what it is on now. A plan change ENDS the previous line in this same statement —
            // `plan_lines` carries the closed line with its own price and end time.
            "previous_plan_slug": previous_plan.as_ref().map(|p| p.0.clone()),
            "previous_price_monthly": previous_plan.as_ref().and_then(|p| p.1),
            "price_monthly": price_monthly.to_f64(),
            "previous_line_ended": previous_plan
                .as_ref()
                .map(|p| p.0 != plan_slug)
                .unwrap_or(false),
        })),
        None,
    )
    .await;

    // Same contract as the two writers above: a PAID assignment tells the referring affiliate.
    attribute_plan_upgrade(&s, tenant_id, plan_id).await;

    // ── AND TELL THE PEOPLE WHO ASKED (2026-11-30) ─────────────────────────────────────────────
    // The guide promises a customer who requests a plan that "nothing is charged and your plan does
    // not change until the team switches it on AND TELLS YOU". Only the seating half existed: this
    // handler wrote `tenant_plans` and returned, so a buyer's workspace changed silently and the
    // person who asked never learned their plan was live. Both arms live here, after the write and
    // the audit row, and NEITHER may fail the request — a plan already seated must not answer a
    // failure because a notification did not send.
    //
    // WHO is told: the workspace's first admin-ish user, because that is the person who files a
    // plan request. WHAT stops the mail is the same two gates the operator alerts use — a synthetic
    // (harness/probe) identity, and the operator's own account — so a proof run can never page a
    // human, and David is never mailed about his own workspace's plan.
    let mut notified_email = false;
    let mut notified_reason: Option<String> = None;
    let mut notification_id: Option<Uuid> = None;
    // A re-seat of the tier it is already on is not news; only a real move is worth a message.
    let plan_changed = previous_plan
        .as_ref()
        .map(|p| p.0 != plan_slug)
        .unwrap_or(true);
    if plan_changed {
        let owner: Option<(Uuid, String, String, bool)> = sqlx::query_as(
            r#"SELECT id, email,
                      COALESCE(NULLIF(first_name, ''), NULLIF(name, ''), email),
                      COALESCE(is_platform_admin, false)
                 FROM users
                WHERE tenant_id = $1
                  AND role::text IN ('owner', 'admin', 'account_owner', 'agency_admin')
                ORDER BY created_at ASC, id ASC
                LIMIT 1"#,
        )
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await
        .unwrap_or(None);

        match owner {
            None => {
                notified_reason =
                    Some("this workspace has no owner address to write to".to_string());
            }
            Some((owner_id, owner_email, owner_name, owner_is_operator)) => {
                let price = price_monthly.to_f64();
                let cost_clause = match price {
                    Some(p) if p > 0.0 => format!(
                        "${:.2} a {}",
                        p,
                        if cycle == "yearly" { "year" } else { "month" }
                    ),
                    _ => "there is nothing to pay today".to_string(),
                };
                // The in-app notice: the console's Notifications screen is where a customer
                // actually notices, and it survives a mailbox that bounces.
                let nid = Uuid::new_v4();
                let title = format!("Your plan is now {}", plan_name);
                let message = format!(
                    "Our team switched this workspace onto the {} plan — {}. Everything else about \
                     the workspace is unchanged.",
                    plan_name, cost_clause
                );
                match sqlx::query(
                    "INSERT INTO notifications (id, tenant_id, user_id, title, message, body, \
                     notification_type, read) VALUES ($1, $2, $3, $4, $5, $5, 'plan', false)",
                )
                .bind(nid)
                .bind(tenant_id)
                .bind(owner_id)
                .bind(&title)
                .bind(&message)
                .execute(&s.db)
                .await
                {
                    Ok(_) => notification_id = Some(nid),
                    Err(e) => tracing::warn!(
                        error = %e,
                        tenant = %tenant_id,
                        "the plan change was written but its in-app notice was not"
                    ),
                }

                // The email arm, gated exactly like the operator alerts.
                if let Some(reason) =
                    crate::security::probe_addr::synthetic_requester(&owner_email, &owner_name)
                {
                    tracing::info!(
                        reason = reason,
                        recipient = %owner_email,
                        tenant = %tenant_id,
                        "plan-activated email WITHHELD: the recipient is a synthetic (harness) identity"
                    );
                    notified_reason =
                        Some("this workspace's address is a test identity".to_string());
                } else if owner_is_operator {
                    tracing::info!(
                        recipient = %owner_email,
                        tenant = %tenant_id,
                        "plan-activated email WITHHELD: the owner is a platform operator"
                    );
                    notified_reason =
                        Some("the workspace belongs to a platform operator".to_string());
                } else {
                    let vars = json!({
                        "name": owner_name,
                        "email": owner_email,
                        "plan_name": plan_name.clone(),
                        "plan_cost": cost_clause,
                    });
                    match crate::email::send_template_email(
                        &s.db,
                        tenant_id,
                        &owner_email,
                        "plan_activated",
                        &vars,
                    )
                    .await
                    {
                        Ok(()) => notified_email = true,
                        Err(e) => {
                            tracing::warn!(
                                error = %e,
                                recipient = %owner_email,
                                tenant = %tenant_id,
                                "the plan change was written but its email was not queued"
                            );
                            notified_reason = Some(format!("the mail transport refused: {e}"));
                        }
                    }
                }
            }
        }
    } else {
        notified_reason = Some("the workspace was already on this plan".to_string());
    }

    tracing::info!(
        tenant = %tenant_id,
        plan = %plan_slug,
        cycle = %cycle,
        created_row,
        "Platform operator moved a tenant onto a plan (t_f1ffb865)"
    );

    Ok(Json(json!({
        "message": "Plan assigned",
        "tenant_id": tenant_id,
        "tenant_name": tenant_name,
        "plan": { "id": plan_id, "slug": plan_slug, "name": plan_name },
        "billing_cycle": cycle,
        "created_row": created_row,
        // Whether the customer was actually told, and — when they were not — why. The admin
        // console prints this, so an operator pressing Assign learns in the same breath whether the
        // person who asked for the plan has been written to, instead of assuming a message went out.
        "notified_email": notified_email,
        "notified_reason": notified_reason,
        "notification_id": notification_id,
        "subscription": sub,
    })))
}

/// May this caller cancel the tenant's own subscription?
///
/// The gate previously tested `role != "client_admin" && role != "agency_admin"`, but NO
/// code path in this schema ever assigns `client_admin` — the tenant-admin role that is
/// actually written is `owner` (38 of 47 users; see `admin_actions` tenant creation).
/// The predicate was therefore unsatisfiable for every real customer: a tenant could not
/// cancel its own subscription at all. The roles admitted here are the schema's own
/// definition of tenant admin (`owner`/`admin`, the pair the tenant handlers already gate
/// on) plus the platform `agency_admin`, who may act on a tenant's behalf.
///
/// `member` and `impersonated` are deliberately excluded — the former is not an
/// administrative role, and an impersonation token is scoped to read a tenant, not to
/// change what it is billed for.
pub(crate) fn is_tenant_billing_owner(role: &str) -> bool {
    matches!(role, "owner" | "admin" | "agency_admin")
}

/// POST /api/billing/subscription/cancel — Cancel subscription (downgrades to free)
pub async fn cancel_subscription(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;

    if !is_tenant_billing_owner(&c.role) {
        return Err(AppError::Forbidden);
    }

    // ── A PROTECTED WORKSPACE CANNOT CANCEL ITSELF (2026-12-06) ──────────────────────────────
    // The platform's own workspace holds the selling catalogue and the fleet's sending mailboxes;
    // the portfolio workspaces are the owner's own seats. A self-service cancel on either drops the
    // row to Free and — on the platform workspace — reconciles every mailbox to `receive_only` in the
    // SAME request: measured live 2026-12-06, one empty POST cut outbound sending on 61 mailboxes.
    // Those rows stay on their plan and are moved deliberately from the platform console, never by a
    // button on the workspace's own Billing screen. A normal customer cancels exactly as before.
    if let Some((slug, is_portfolio)) = sqlx::query_as::<_, (String, bool)>(
        "SELECT slug, COALESCE(is_portfolio, false) FROM tenants WHERE id = $1",
    )
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    {
        if is_portfolio || slug == crate::billing::revenue::PLATFORM_TENANT_SLUG {
            return Err(AppError::Conflict(
                "This workspace is the platform's own (or a portfolio workspace): its plan cannot be \
                 cancelled from self-service. Change it deliberately from the platform console."
                    .to_string(),
            ));
        }
    }

    let existing = sqlx::query_as::<_, TenantPlan>(
        "SELECT * FROM tenant_plans WHERE tenant_id = $1 AND (status = 'active' OR status = 'trialing')"
    )
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("No active subscription".to_string()))?;

    let _ = sqlx::query("UPDATE tenant_plans SET status = 'canceled', canceled_at = NOW(), updated_at = NOW() WHERE id = $1")
        .bind(existing.id).execute(&s.db).await?;

    // Auto-assign free plan
    if let Some(fp) =
        sqlx::query_scalar::<_, Option<Uuid>>("SELECT id FROM plans WHERE slug = 'free' LIMIT 1")
            .fetch_one(&s.db)
            .await?
    {
        let _ = sqlx::query(
            r#"INSERT INTO tenant_plans (id, tenant_id, plan_id, status, billing_cycle, current_period_starts_at, current_period_ends_at)
               VALUES ($1, $2, $3, 'active', $4, NOW(), NOW() + INTERVAL '100 years')
               ON CONFLICT (tenant_id) DO UPDATE SET plan_id = $3, status = 'active', billing_cycle = $4,
                                                     canceled_at = NULL, updated_at = NOW()"#
        )
        .bind(Uuid::new_v4()).bind(tid).bind(fp).bind(FREE_PLAN_BILLING_CYCLE)
        .execute(&s.db).await;
    }

    // Cancel lands the tenant on Free, and its mailbox states must say what that means in the same
    // request (kanban t_9207d95b): still inside the trial window → `trial`; the window is over →
    // `receive_only`; a mailbox that was `paid` is not left claiming to be paid.
    if let Err(e) = crate::private_email::trial::reconcile_access_modes(&s.db, tid).await {
        tracing::warn!(
            error = %e,
            tenant = %tid,
            "could not settle mailbox states after a cancellation"
        );
    }

    crate::audit::logger::log_event(
        &s.db,
        tid,
        Some(uid),
        "subscription.canceled",
        "subscription",
        Some(existing.id),
        None,
        None,
    )
    .await;

    Ok(Json(
        json!({"message": "Subscription canceled, downgraded to Free plan"}),
    ))
}

/// GET /api/billing/features — Get effective features for current tenant
pub async fn get_features(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let row = sqlx::query_as::<_, (Uuid, String, Option<String>, Option<String>, serde_json::Value, serde_json::Value)>(
        r#"SELECT p.id, p.slug, p.payment_processor, p.thank_you_url, p.features, COALESCE(tp.feature_overrides, '{}'::jsonb)
           FROM tenant_plans tp
           JOIN plans p ON tp.plan_id = p.id
           WHERE tp.tenant_id = $1 AND tp.status IN ('active', 'trialing')"#
    )
    .bind(tid)
    .fetch_optional(&s.db)
    .await?;

    let (plan_id, plan_slug, payment_processor, thank_you_url, plan_features, overrides) = match row
    {
        Some(r) => r,
        None => {
            return Err(AppError::NotFound(
                "No active subscription — assign a plan first".to_string(),
            ))
        }
    };

    let (features, limits) = merge_features(&plan_features, &overrides);

    Ok(Json(json!(FeaturesResponse {
        plan: PlanSummary {
            id: plan_id,
            name: plan_slug.clone(),
            slug: plan_slug,
            payment_processor,
            thank_you_url
        },
        features,
        limits,
    })))
}

/// GET /api/billing/credits/balance — Get available credit balance
pub async fn get_credit_balance(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // `get_credit_summary` now propagates a failed usage query instead of answering with a
    // zeroed summary, so this is a real error path, not decoration (t_5d7f823e).
    let summary = credits::get_credit_summary(&s.db, tid).await?;
    Ok(Json(summary))
}

/// GET /api/billing/credits/usage — Get detailed transaction history
pub async fn get_credit_usage(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(p): Query<Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let (page, per_page) = validate_pagination(
        p.get("page").and_then(|v| v.as_i64()),
        p.get("per_page").and_then(|v| v.as_i64()),
    );
    let offset = (page - 1) * per_page;

    // description is NULLABLE with no default and NULL is real data: the served shell already
    // falls back to '' for it (`String(desc || '')`, www-app/coreswift/index.html), so the element
    // decodes as Option<String> exactly like contacts.email on t_b25a9002 (t_d6eeea96)
    let txns = sqlx::query_as::<_, (Uuid, String, i32, Option<String>, Option<chrono::DateTime<chrono::Utc>>)>(
        "SELECT id, action_type, credits, description, created_at FROM credit_transactions WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT $2 OFFSET $3"
    ).bind(tid).bind(per_page).bind(offset).fetch_all(&s.db).await?;

    let total = count_or_zero(
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT COUNT(*) FROM credit_transactions WHERE tenant_id = $1",
        )
        .bind(tid)
        .fetch_one(&s.db)
        .await?,
    );

    Ok(Json(
        json!({"transactions": txns, "total": total, "page": page, "per_page": per_page}),
    ))
}

// ──────────────────────────────────────────────
// Stripe / PayPal / Square / Paddle checkout — RETIRED (kanban t_0fe500d4, 2026-09-25)
// ──────────────────────────────────────────────
// POST /api/billing/checkout/create, its four provider helpers (create_{stripe,paypal,square,
// paddle}_session), the two public provider webhooks and the credential-delivery path were
// scaffolding from commit 439590f and are gone.  Measured live (evidence in
// /opt/swift/audits/t_0fe500d4/):
//
//   * no shipped surface ever called the route: no served shell (www, www-app, www-admin) contains
//     the path, and the workspace shell's upgrade modal rendered an <button> with no onclick;
//   * no entitlement was sold: there is no `modules` / `module_features` / `plan_module_features`
//     row for checkout, payments or billing (only `limits.limit_monthly_credits`), so the admin
//     console never offered it, and the four providers are absent from `available_providers` —
//     POST /api/provider-keys answered 422 "Unknown provider 'square'" for each of them, so no
//     tenant could ever configure the key the handler demands (422 "No active square API key
//     configured").  The only working caller needed a `provider_keys` row written BY HAND;
//   * three of the four arms were not implementations: paypal answered "PayPal checkout not yet
//     implemented", square/paddle minted local `sqr-…` / `pdl-…` ids with a URL
//     (/checkout/square/<uuid>) that no route serves — measured: it resolves to the sign-in shell —
//     and only stripe reached a provider API at all;
//   * nothing consumed the result: the single writer of `credit_transactions` binds a NEGATIVE
//     cost, so a completed session granted no credits, and plan changes happen through
//     POST /api/billing/subscription, which credits the referring affiliate through FunnelSwift
//     directly (`notify_funnelswift_upgrade`);
//   * live usage was zero: `checkout_sessions` held no row for any tenant and no tenant ever held
//     a checkout provider key.
//
// The two public receivers accepted ANY unsigned body — no signature, no shared secret — and on a
// session match would create a tenant + user and mail credentials for it.  That is the
// unverified-receiver class, and they existed only to complete a checkout session, so they are
// retired with the route: leaving them in place would have put a 42P01 back into the container log,
// the exact defect migration 096 had just closed.
//
// Migration 097 drops `checkout_sessions`, created by 096 for the INSERT these helpers owned.
// Payment collection, if wanted, is a deliberate build rather than a wire-up: seed the four
// `available_providers` rows, implement square/paddle (or answer 501 for them — never a minted URL
// that does not exist upstream), verify provider webhook signatures, grant the purchase (credits
// or `tenant_plans`), and give it a caller in the shell.

/// GET /api/v1/public/plans — the ANONYMOUS price list the marketing pricing page reads.
///
/// The served page at `nginx/www/coreswift/pricing.html` printed hand-authored bullets and said
/// "nothing is charged on this page: the CoreSwift team switches the workspace on and emails you",
/// while no surface told a visitor HOW to send the money — this app has no card till at all
/// (`checkout_sessions` was dropped by migration 097). This read lets the page carry the operator's
/// own `payment_instructions` (written on the console's How Customers Pay screen) beside the tiers,
/// and the customer console's plan ladder reads the same payload.
///
/// Deliberately NARROW, and narrower than the authenticated `GET /api/billing/plans`: `slug`,
/// `name`, the two amounts, the plan's REAL allowance ceilings (read from its own `features`: seats,
/// contacts, pipelines, integrations, storage, AI, daily API calls — the numbers the software
/// enforces, not the 0/1 legacy columns), and the operator's words. No plan
/// `id`, no `payment_processor`, no raw `features` blob, no timestamps — a visitor
/// needs a price list and a way to pay, and the ids and payment links are the console's business.
/// `is_active = false` rows never reach a member of the public. Pricing/order mirrors the operator
/// ladder ("cheapest first"): `sort_order` pin → price → name → id.
pub async fn public_list_plans(State(s): State<AppState>) -> ApiResult<impl IntoResponse> {
    let rows = sqlx::query(
        "SELECT slug, name, price_monthly::text AS price_monthly, price_yearly::text AS price_yearly, \
         monthly_credits, max_industries, features \
         FROM plans WHERE is_active = true \
         ORDER BY sort_order ASC NULLS LAST, price_monthly ASC NULLS LAST, name ASC, id ASC",
    )
    .fetch_all(&s.db)
    .await?;

    let mut plans: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            // The plan's OWN ceilings, read from the `features` object the software ENFORCES
            // (`module_registry` / the billing gate read this same blob). The two legacy columns
            // below (`monthly_credits`/`max_industries`) are 0/1 on every tier, so a buyer reading
            // only those saw every plan as identical; these are the numbers that actually differ.
            let feats = r.try_get::<Option<serde_json::Value>, _>("features")
                .ok().flatten()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            let num = |k: &str| feats.get(k).and_then(|v| v.as_i64());
            json!({
                "slug": r.try_get::<Option<String>, _>("slug").ok().flatten(),
                "name": r.try_get::<Option<String>, _>("name").ok().flatten(),
                "price_monthly": r.try_get::<Option<String>, _>("price_monthly").ok().flatten(),
                "price_yearly": r.try_get::<Option<String>, _>("price_yearly").ok().flatten(),
                "limits": {
                    "monthly_credits": r.try_get::<Option<i32>, _>("monthly_credits").ok().flatten(),
                    "max_industries": r.try_get::<Option<i32>, _>("max_industries").ok().flatten(),
                    "max_users": num("max_users"),
                    "max_contacts": num("max_contacts"),
                    "pipelines": num("pipelines"),
                    "integrations": num("integrations"),
                    "storage_gb": feats.get("storage_gb").and_then(|v| v.as_f64()),
                    "ai_enabled": feats.get("ai_enabled").and_then(|v| v.as_bool()),
                    "api_calls_per_day": num("api_calls_per_day"),
                    // THE INBOX TIER'S OWN CEILINGS (2026-12-04). The $1 plan sells a private
                    // mailbox, not seats or pipelines, so its numbers live under the
                    // `email_*`/`private_email` keys the private-email gate reads. Without them
                    // here the price list had nothing to print for that tier and the only way to
                    // describe it was hand-written prose that could drift from the gate. Additive:
                    // a plan that carries none of these keys simply omits them (null).
                    "email_mailboxes": num("email_mailboxes"),
                    "email_domains": num("email_domains"),
                    "email_history_days": num("email_history_days"),
                    "email_storage_mb": num("email_storage_mb"),
                    "private_email": feats.get("private_email").and_then(|v| v.as_bool()),
                },
            })
        })
        .collect();

    // HOW TO PAY: the operator's own details, published so a VISITOR on the pricing page — not only
    // an operator reading the console — can see how this installation takes the money while no card
    // provider is configured. Empty or absent keeps every surface exactly as it shipped.
    let payment_instructions = crate::billing_instructions::load(&s.db).await;

    // CAN A BUYER PAY RIGHT NOW? (CEO finding 2026-12-14: "paid plans' hosted payment pages answer not
    // found ... with no processor, the page should still render and refuse honestly the way the checkout
    // rails do"). A visitor page cannot ask the authenticated processor read, so the two honest answers
    // travel WITH the price list: whether a card till is wired (a configured AND active processor) and
    // whether the PayPal rail can take money. NO keys, NO processor ids - two booleans and the rail's
    // NAME, so a page can say "card payments are on" or "nothing is charged yet and here is how to pay".
    let card_ready = crate::billing::checkout::any_processor_ready(&s.db).await;
    let paypal_ready = crate::billing::checkout::paypal_ready(&s.db).await;
    let card_rail: Option<String> = if card_ready {
        crate::payment_processors::slots::platform_active(&s.db).await
    } else {
        None
    };

    // THE PAYMENT LINK, COMPUTED NOT STORED (CEO card 2026-12-14: "write verified checkout URLs into Plans &
    // Billing"). `plans.checkout_url` was dropped by migration 241 because a pasted external URL is a link
    // nobody can verify and it had rotted to 404 on every plan. The hosted page at /pay/<slug> is the
    // destination now, so the URL is DERIVED from the slug that is already in the row: it cannot go stale,
    // cannot point at another plan, and is the same string the browser is actually served.
    let app_url = std::env::var("APP_BASE_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| crate::billing::checkout::DEFAULT_APP_URL.to_string());
    let app_url = app_url.trim_end_matches('/').to_string();
    for plan in plans.iter_mut() {
        if let Some(obj) = plan.as_object_mut() {
            if let Some(slug) = obj.get("slug").and_then(|v| v.as_str()).map(str::to_string) {
                obj.insert(
                    "checkout_url".to_string(),
                    json!(format!("{app_url}/pay/{slug}")),
                );
            }
        }
    }

    Ok(Json(json!({
        "plans": plans,
        "total": plans.len(),
        "payment_instructions": payment_instructions,
        "can_pay": {
            "card": card_ready,
            "card_rail": card_rail,
            "paypal": paypal_ready,
            "any": card_ready || paypal_ready,
        },
    })))
}

// ── WHAT DOES THIS PLAN INCLUDE? (measured 2026-12-03) ────────────────────────────────────────────
//
// `GET /api/billing/features` is the legacy readout: five booleans off `plans.features`, and it
// answers 404 `No active subscription — assign a plan first` for a workspace that holds no active
// `tenant_plans` row — i.e. every brand-new Free signup (the row only appears when something calls
// `GET /billing/subscription`). The gate that actually REFUSES a request does not read those
// booleans at all: it resolves through the module registry (`module_registry::resolve`). So a
// customer could only discover what their plan excludes by clicking a screen and reading a 402, one
// panel at a time, and the console had no truthful source for a plan badge.
//
// This is that source: the CALLER'S OWN workspace, resolved through the same `resolve_all` the
// admin readout uses, so the screen and the gate can never disagree. It never answers 404 — a
// workspace with no plan row resolves through the registry's `no_plan` arm, which is reported
// explicitly rather than guessed at.
pub async fn get_entitlements(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    // The plan the workspace is on. No row is NOT an error here: the registry's `no_plan` arm
    // decides what that means, and the console shows it.
    let plan: Option<(String, String)> = sqlx::query_as(
        "SELECT p.slug, p.name
           FROM tenant_plans tp
           JOIN plans p ON p.id = tp.plan_id
          WHERE tp.tenant_id = $1 AND tp.status IN ('active', 'trialing')
          LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;

    // Human names for every catalogued key, read once. `resolve_all` enumerates `modules` UNION
    // `module_features`, so a FEATURE key (email_sending, helpdesk_kb_learning, …) is answered by
    // this read too — reading `modules` alone named those keys with their raw machine form, which
    // the console prints verbatim into the gate sentence ("🔒 email_sending is not included in
    // your Free plan"), against the plain-English rule. First occurrence wins, modules before
    // features, exactly like `module_registry::handlers::tenant_entitlements`. A key with no row
    // (a plan override on a retired key) still keeps its own name.
    let names: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, name FROM ( \
           SELECT key, name, 0 AS src FROM modules WHERE is_active \
           UNION ALL SELECT key, name, 1 AS src FROM module_features WHERE is_active \
         ) t ORDER BY key, src",
    )
    .fetch_all(&s.db)
    .await?;
    let name_of = |key: &str| -> String {
        names
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| key.to_string())
    };

    let resolved = crate::module_registry::resolve_all(&s.db, tenant_id).await?;
    let no_plan = resolved.iter().any(|e| e.source == "no_plan");
    // `resolve_all` reports a key more than once when both the module and one of its features is
    // registered (the admin readout dedupes for the same reason); first occurrence wins.
    let mut seen = std::collections::HashSet::new();
    let mut modules: Vec<Value> = Vec::new();
    for e in resolved.iter() {
        if !seen.insert(e.key.as_str()) {
            continue;
        }
        modules.push(json!({
            "key": e.key,
            "name": name_of(&e.key),
            "enabled": e.enabled,
            "source": e.source,
        }));
    }
    let denied: Vec<Value> = modules
        .iter()
        .filter(|m| m.get("enabled").and_then(|v| v.as_bool()) == Some(false))
        .map(|m| json!({ "key": m.get("key"), "name": m.get("name") }))
        .collect();

    Ok(Json(json!({
        "plan": plan.map(|(slug, name)| json!({ "slug": slug, "name": name })),
        "no_plan": no_plan,
        "denied": denied,
        "modules": modules,
    })))
}

#[cfg(test)]
mod upgrade_event_payload_tests {
    use super::upgrade_event_payload;
    use uuid::Uuid;

    #[test]
    fn an_attributed_product_carries_its_own_affiliate() {
        let aid = Uuid::from_u128(0xaa11);
        let p = upgrade_event_payload("a@b.co", "Starter", 29.0, "evt-1", Some(aid));
        assert_eq!(p["affiliate_id"], aid.to_string());
        assert_eq!(p["product"], "coreswift");
        assert_eq!(p["source_app"], "coreswift");
    }

    #[test]
    fn an_unattributed_person_sends_no_affiliate_shaped_field() {
        let p = upgrade_event_payload("a@b.co", "Starter", 29.0, "evt-2", None);
        assert!(p.get("affiliate_id").is_none());
        assert!(p.get("product").is_none());
    }
}
