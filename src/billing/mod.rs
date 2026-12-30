//! Billing module — plan tiers, tenant subscriptions, and feature toggles.
//!
//! Provides CRUD for plan definitions, subscription management per tenant, and the caller's own
//! entitlements (`GET /api/billing/entitlements`, resolved through the module registry the gate
//! uses). The legacy `GET /api/billing/features` readout — five booleans off `plans.features`
//! that 404'd for every workspace holding no subscription row — was DELETED 2026-12-30
//! (kanban t_30a87823): no screen, no tool, no doc and no caller named it.

pub mod checkout;
pub mod credits;
pub mod handlers;
pub mod lines;
pub mod models;
pub mod rails;
pub mod readiness;
pub mod revenue;

use crate::AppState;
use axum::{middleware, Router};

/// Build the billing router with auth middleware.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/plans", axum::routing::get(handlers::list_plans))
        .route("/plans", axum::routing::post(handlers::create_plan))
        // Feature toggles the admin can set per plan — the admin UI reads its switches
        // from here. NOTE: the `plans` module (src/plans/) defines its own router with
        // this route, but that router is NOT nested in main.rs, so the module is dead
        // code; this mounted path is the live one.
        .route(
            "/plans/registry",
            axum::routing::get(crate::plans::handlers::feature_registry),
        )
        .route(
            "/plans/slug/:slug",
            axum::routing::get(handlers::get_plan_by_slug),
        )
        .route("/plans/:id", axum::routing::get(handlers::get_plan))
        .route("/plans/:id", axum::routing::patch(handlers::update_plan))
        .route("/plans/:id", axum::routing::delete(handlers::delete_plan))
        .route(
            "/subscription",
            axum::routing::get(handlers::get_subscription),
        )
        .route(
            "/subscription",
            axum::routing::post(handlers::create_subscription),
        )
        .route(
            "/subscription",
            axum::routing::patch(handlers::update_subscription),
        )
        .route(
            "/subscription/cancel",
            axum::routing::post(handlers::cancel_subscription),
        )
        // THE CUSTOMER'S OWN ANSWER to "what does my plan include" (2026-12-03): resolved
        // through the module registry the gate itself uses, and never a 404 for a workspace
        // that holds no subscription row. Scoped on the session's workspace, no parameter.
        .route(
            "/entitlements",
            axum::routing::get(handlers::get_entitlements),
        )
        // WHAT DOES THIS WORKSPACE PAY? (kanban t_5d1d6d31). One read for the billing screen:
        // the single amount due, the fact that there is exactly one open line, and the plan line
        // that ended when the workspace last moved. Inbox is a standalone $1 door — upgrading
        // cancels it in the same action, so the console must be able to show ONE bill, never two.
        .route("/summary", axum::routing::get(lines::summary))
        // CAN ANYBODY PAY? (kanban t_f11f71fb, 2026-11-11). This app's only money arm is a plan's
        // own hosted payment page, so the operator's dashboard needs to know whether any of them
        // actually OPENS — not whether a row exists. Read-only, platform-admin only, cached
        // (`readiness.rs` carries the measurements and the non-vacuity rules).
        .route(
            "/readiness",
            axum::routing::get(readiness::payment_readiness),
        )
        // WHAT DOES THIS INSTALL BILL EACH MONTH? (2026-12-05). The operator's MRR/ARR read: active
        // customer subscriptions at their plan's own price, with the portfolio/platform/probe seats
        // counted separately so the number never flatters itself. Platform-admin only, like readiness.
        .route("/revenue", axum::routing::get(revenue::revenue_summary))
        // CAN A BUYER PAY BY CARD? (kanban t_da0e10b9). The hosted-link arm below is one way to be
        // paid; this is the other, and it is the one that cannot rot: the session is minted from the
        // plan row we hold, against the operator's own provider secret. A buyer pressing "Pay by
        // card" gets a real hosted page instead of a dead link. `checkout.rs` carries the refusals
        // (inactive plan, no price for that interval, no key, provider said no — all named, all
        // 4xx/503, never a 500).
        .route(
            "/checkout/session",
            axum::routing::post(checkout::create_session),
        )
        // WHAT DID THE PROCESSOR SAY? The buyer's return page reads this instead of trusting the URL it
        // arrived on: `pending` until the processor's signed webhook says paid (kanban t_d1a19cf8).
        .route(
            "/checkout/status",
            axum::routing::get(checkout::session_status),
        )
        // Credit-based billing
        .route(
            "/credits/balance",
            axum::routing::get(handlers::get_credit_balance),
        )
        .route(
            "/credits/usage",
            axum::routing::get(handlers::get_credit_usage),
        )
        // NOTE: POST /credits/buy was removed (2026-09-21). It inserted a 'credit_purchase' row for
        // the caller's tenant with no payment, no role check and no provider session — i.e. any
        // authenticated user could mint credits.
        //
        // NOTE: POST /checkout/create — and with it the Stripe/PayPal/Square/Paddle session
        // helpers and the two public provider webhooks — was RETIRED (2026-09-25, kanban
        // t_0fe500d4) as unfinished scaffolding: no shipped surface called it, no plan could gate
        // it, the four providers were absent from `available_providers` (so no tenant could ever
        // configure the key it demands), paypal was unimplemented and square/paddle returned a URL
        // with no implementation behind it. There is therefore no public purchase route in this
        // module today; plan changes go through POST/PATCH /subscription. See the retirement note
        // in handlers.rs and /opt/swift/audits/t_0fe500d4/ for the measurements and for what a
        // deliberate payment build would have to cover.
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// THE PLATFORM DEFAULT, SEATED AT CREATION (kanban t_6f225dd4)
//
// `module_registry::resolve` treats a tenant with no active `tenant_plans` row as `no_plan`:
// EVERY registered module granted and NO numeric ceiling (`features::usage_ceiling` returns
// `None`). That tolerance is deliberate and is named in the console + admin guide (kanban
// t_e6141896, ARM (a)), but it must not be something a creation path can *produce* — otherwise a
// mint silently manufactures an unlimited workspace, and the population grows.
//
// Measured 2026-10-02 on coreswift_crm: 9 sites `INSERT INTO tenants`; four of them (the public
// signup's two arms, the admin chat action `tenants.create`, and the automation-webhook hub
// `tenants.create`) already seat `free`, and five did not — the two cross-app ingest sinks
// (`tag_provision_handler::handle_tag_provision`, `webhooks::cross_app_tag_sync::handle_tag_sync`),
// the portfolio internal sync, `POST /api/account`, and `admin_actions::cross_app_sync`. All five
// now call this. 14 of 17 live tenants were row-less BECAUSE those paths minted them.
//
// The rule is the signup rule, unchanged: the workspace gets the platform default (`free`), in the
// SAME TRANSACTION as the tenant INSERT, so a mint either lands with a plan or does not land. It
// decides no pricing — `free` is already what every self-serve signup gets, and moving a workspace
// to another tier stays the operator's instrument
// (`billing::handlers::assign_tenant_plan`, PUT /api/admin/tenants/:id/plan).
//
// It cannot drop a captured lead. Every ingest arm that must never refuse a capture is deliberately
// ungated (kanban t_e2364c41): `external_api`'s spoke ingest carries no `limit_max_contacts` guard,
// and both mint paths above write contacts with their own `INSERT INTO contacts` that consults no
// ceiling at all — so a sink seated on `free` (ceiling 100) keeps capturing past its ceiling, and
// `GET /api/auth/me/usage` reports `contacts_over_limit` instead of the lead vanishing. Proven live
// on both arms (audits/t_6f225dd4, leg 6: 120 seeded + 1 captured = 121 on a `free`-seated sink).

/// The platform default plan a freshly created workspace is seated on.
pub const DEFAULT_PLAN_SLUG: &str = "free";

/// Seat the platform default plan on a tenant that was JUST created, on the caller's connection —
/// pass `&mut *tx` from inside the same transaction as the `INSERT INTO tenants`.
///
/// Fails (rolling the caller's transaction back, so no row-less tenant can commit) when the
/// platform default is not configured. The statement is the one the signup seat writes
/// (`auth::handlers::resolve_account`): `status='active'`, `billing_cycle='monthly'`, and
/// `ON CONFLICT (tenant_id) DO NOTHING` — `tenant_plans_tenant_id_key` is a real UNIQUE constraint,
/// so the arbiter is genuine and an existing row is never overwritten.
pub async fn seat_default_plan(
    conn: &mut sqlx::PgConnection,
    tenant_id: uuid::Uuid,
) -> Result<(), crate::errors::AppError> {
    let plan_id: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT id FROM plans WHERE slug = $1 AND is_active = true LIMIT 1")
            .bind(DEFAULT_PLAN_SLUG)
            .fetch_optional(&mut *conn)
            .await?;

    let Some(plan_id) = plan_id else {
        return Err(crate::errors::AppError::BadRequest(format!(
            "Platform default plan '{DEFAULT_PLAN_SLUG}' is not configured"
        )));
    };

    seat_plan(conn, tenant_id, plan_id).await
}

/// The TOP tier on sale: the highest-priced ACTIVE plan, tie-broken by the operator's own
/// `sort_order`. Read-only, so a caller can know the tier (and record its slug) BEFORE it seats it.
///
/// Owner/portfolio workspaces carry the top plan in every fleet app (David's standing rule): those
/// rows are the operator's own ventures and internal accounts, never a customer whose tier is a
/// pricing decision. `cross_app_sync` (the console's "Sync New Company") uses this to seat a company
/// that names no tier, so an owner workspace starts on the top tier instead of the self-serve
/// `free` default (measured 2026-12-03: every existing portfolio row already held an active
/// `tenant_plans` row — BV Premiere Products and Xride Drivers are on Agency — while the console's
/// unnamed default still seated `free`; this closes that gap for future mints).
pub async fn top_active_plan(
    db: &sqlx::PgPool,
) -> Result<Option<(uuid::Uuid, String)>, crate::errors::AppError> {
    let row: Option<(uuid::Uuid, String)> = sqlx::query_as(
        "SELECT id, slug FROM plans \n          WHERE is_active = true \n          ORDER BY price_monthly DESC NULLS LAST, sort_order ASC, slug ASC \n          LIMIT 1",
    )
    .fetch_optional(db)
    .await?;
    Ok(row)
}

/// Seat ONE plan on a tenant that was JUST created, on the caller's connection — pass `&mut *tx`
/// from inside the transaction that inserts the tenant, so a workspace can never commit without its
/// plan row.
///
/// The caller resolves and validates the plan (`billing::lines::plan_for_write` refuses a tier that
/// is not on sale); this function owns the WRITE, so the signup seat, the operator's assign route and
/// the admin portfolio-sync mint all produce one row shape. `ON CONFLICT (tenant_id) DO NOTHING`
/// arbitrates on the real UNIQUE constraint `tenant_plans_tenant_id_key`, so an existing row is never
/// overwritten.
pub async fn seat_plan(
    conn: &mut sqlx::PgConnection,
    tenant_id: uuid::Uuid,
    plan_id: uuid::Uuid,
) -> Result<(), crate::errors::AppError> {
    // The seat writes a REAL billing period, not the table's `now()/now()` default. Every seat
    // used to omit the two columns, so `current_period_ends_at = current_period_starts_at` — a
    // zero-length period that reads as "the period this plan was paid for ended the moment it
    // began" on the bill panel and in the account export / MCP subscription read.
    //
    // The conventions are the ones this app already writes elsewhere: a FREE plan is perpetual
    // (`cancel_subscription` seats free with `NOW() + INTERVAL '100 years'`) and a paid plan runs
    // one monthly cycle (`create_subscription` seats `NOW() + INTERVAL '1 month'`).
    let free = sqlx::query_scalar::<_, bool>("SELECT price_monthly = 0 FROM plans WHERE id = $1")
        .bind(plan_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| crate::errors::AppError::NotFound("Plan not found".to_string()))?;

    sqlx::query(
        r#"INSERT INTO tenant_plans
               (tenant_id, plan_id, status, billing_cycle,
                current_period_starts_at, current_period_ends_at)
           VALUES ($1, $2, 'active', 'monthly', NOW(),
                   NOW() + CASE WHEN $3 THEN INTERVAL '100 years' ELSE INTERVAL '1 month' END)
           ON CONFLICT (tenant_id) DO NOTHING"#,
    )
    .bind(tenant_id)
    .bind(plan_id)
    .bind(free)
    .execute(&mut *conn)
    .await?;

    Ok(())
}
