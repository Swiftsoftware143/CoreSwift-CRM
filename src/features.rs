//! Feature limit enforcement — reads limits from plans table (JSONB features + dedicated columns).
//!
//! Plan-level BOOLEAN gating no longer lives here. It is data-driven: `crate::module_registry`
//! resolves a tenant's entitlement from the `modules` / `module_features` / `plan_modules` /
//! `plan_module_features` tables that the ADMIN assigns through `/api/admin/plans/:slug/*`.
//!
//! Removed in this change (they were the hardcoding David asked to delete):
//!   * the catalogue as a Rust const (the `FeatureDef` list)
//!   * the alias bridge table next to it, whose own comment warned that drift made the gate
//!     "silently stop enforcing". The four alias pairs are now `modules.legacy_feature_key`
//!     DATA, folded into the seed by migration 072.
//!   * `feature_registry_json` — the admin UI now reads the catalogue from the database via
//!     `GET /api/admin/modules`.
use crate::errors::AppError;
use crate::module_registry;
use sqlx::PgPool;
use uuid::Uuid;

// `enforce_feature_limit()` + `count_usage()` used to live here. They carried the last hardcoded
// limit catalogue in this file — a `max_industries` arm that read `plans` through `tenants.plan_id`
// (NULL for every one of the 118 live tenants, so the "limit" was silently the literal fallback 1 and
// would not have moved when the admin changed it) plus jsonb arms for max_users / pipelines /
// integrations / max_contacts. Both were dead (`#[allow(dead_code)]`, zero callers): boolean gating
// went to `module_registry`, and the industry ceiling is now resolved there too, as the admin-assignable
// `limit_max_industries` feature (`crate::industries::handlers::industry_limit`). Deleted rather than
// left as a second source of truth that silently stops enforcing (kanban t_0986ba98).
//
// `get_usage_json` below is still the live reader of the legacy numeric keys; its `industries` number
// now comes from `industries::handlers::active_count` — the SAME expression the industry gate checks.

// The usage numbers below are the SHARED expressions: `get_usage_json` renders them and every
// numeric gate (`enforce_usage_limit`) checks them, so the number a customer sees and the number
// the gate enforces cannot drift (same discipline as `industries::handlers::active_count`).
//
// `#[allow(dead_code)]` is not used: each one has a live caller (the guard or the usage JSON).
pub async fn count_contacts(db: &PgPool, tenant_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM contacts WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(db)
        .await
        .unwrap_or(0)
}

pub async fn count_pipelines(db: &PgPool, tenant_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM pipelines WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(db)
        .await
        .unwrap_or(0)
}

pub async fn count_integrations(db: &PgPool, tenant_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM integrations WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(db)
        .await
        .unwrap_or(0)
}

/// Tickets captured for this workspace, from EVERY arm that can create one: the console, the public
/// form, the customer portal, the embed widget and email-to-ticket. This is the number the help-desk
/// readout names, and it is the same `COUNT(*)` the queue lists, so a "N requests you cannot open"
/// notice cannot overstate what is actually stored (kanban t_969f576a).
///
/// A PLAN REQUEST IS EXCLUDED (2026-12-03): a signup or Upgrade ask lives in `tickets` with
/// `source = 'plan_request'` so the plan-request queue can read it, but it is demand for a plan, not
/// a support conversation — counting it here would consume the workspace's ticket ceiling and put
/// an unanswered plan ask on the help-desk readout.
pub async fn count_tickets(db: &PgPool, tenant_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM tickets WHERE tenant_id = $1 AND source <> 'plan_request'",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await
    .unwrap_or(0)
}

/// Active users of the workspace — `users.is_active`, the same expression the plan's
/// `limit_max_users` ceiling is written against (an inactive member does not consume a seat).
pub async fn count_active_users(db: &PgPool, tenant_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE tenant_id = $1 AND is_active = true")
        .bind(tenant_id)
        .fetch_one(db)
        .await
        .unwrap_or(0)
}

pub async fn get_usage_json(db: &PgPool, tenant_id: Uuid) -> serde_json::Value {
    let contacts = count_contacts(db, tenant_id).await;
    // The SAME expression the industry gate checks (`industries::handlers::active_count`): the
    // tenant's ACTIVE industry tabs, read through the `industries` view. Counting every row — the
    // shape this had while the module was unmounted — would count deactivated tabs too, so the number
    // would not move when a user deactivated one (kanban t_0986ba98).
    let industries = crate::industries::handlers::active_count(db, tenant_id)
        .await
        .unwrap_or(0);
    let pipelines = count_pipelines(db, tenant_id).await;
    let users = count_active_users(db, tenant_id).await;
    // The api-key surface's daily counter — the SAME `api_call_usage` row `meter_api_call`
    // increments and the same number its ceiling is compared against (t_4ca3ecd7).
    let api_calls_today = count_api_calls_today(db, tenant_id).await.unwrap_or(0);
    // ── CAPTURE-OVER-CEILING (kanban t_3e3965fc, widened by t_e2364c41) ─────────────────────────
    // The contacts ceiling is a HARD stop only on the paths where the workspace's OWN user adds a
    // contact (`POST /api/contacts` and the CSV import). The SEVEN INGEST arms that accept a lead
    // ANOTHER app has already captured — the external api-key surface `POST /api/external/contacts`
    // (the spoke ingest the Integration Centre hands a sibling app; t_e2364c41), plus
    // `/api/v1/internal/tag-provision`, `/api/v1/webhooks/cross-app/tag-sync`, `/inbound/v3/*`, the
    // private-email inbound webhook, the admin webhook hub (`/api/webhook`) and
    // `/api/internal/contacts` — are deliberately NOT gated: their callers are fire-and-forget
    // (FunnelSwift's push is a `tokio::spawn` whose only failure handling is a `tracing::warn`), so a
    // 402 there does not upsell, it silently drops a lead the sibling already captured. A workspace
    // past its ceiling on captured leads is therefore a NORMAL state, and that is exactly why this
    // readout has to say so: without it the ceiling can be exceeded with the tenant never knowing.
    //
    // The ceiling is the SAME value `enforce_usage_limit` compares on the add paths, resolved
    // through the plan-assignment row the admin's Features & Plans panel edits, so the number the
    // tenant is shown and the number that refuses an add cannot drift (t_f49e4299).
    let contacts_limit = usage_ceiling(db, tenant_id, "limit_max_contacts")
        .await
        .unwrap_or(None);
    // Strictly ABOVE, not "at": `limit == 0` means "not included on this plan" and a workspace with
    // 0 contacts has not exceeded anything yet.
    let contacts_over_limit = matches!(contacts_limit, Some(limit) if contacts > limit);
    // ── THE HELP DESK'S PUBLIC INTAKE (kanban t_969f576a — DECISION (a)) ─────────────────────────
    // The `tickets` module's FeatureGate wraps the TENANT router only (`src/tickets/mod.rs`): the
    // ticket queue and the admin support panel are plan-gated, while the PUBLIC arms — the embed
    // widget script, the customer portal page/form and `POST /s/:tenant_id/ticket` — are not
    // (`src/main.rs` mounts those with only the body-read deadline).
    //
    // DECIDED (a): the intake arm stays OPEN. Its caller is the workspace's OWN customer, not the
    // workspace — refusing their request tells the tenant nothing about the billing question, throws
    // the request away before the plan can change, and lands on a third party who is not a party to
    // it. That is the same line the contacts ceiling follows for INGEST arms ("a captured lead is
    // never refused"). What was wrong was not the open intake, it was the SILENCE: a workspace could
    // hold requests its own queue refuses to open and never be told, so nobody could act on either
    // side of the upsell. The three fields below are what tells it, in the shape the contacts ceiling
    // uses (`contacts_limit` / `contacts_over_limit`) — a readout the console renders and the same
    // resolution the gate enforces, so the two cannot disagree.
    let tickets = count_tickets(db, tenant_id).await;
    // `unwrap_or(true)`: a failed resolve reports the workspace as ABLE to read its queue rather than
    // inventing a notice from a lookup that did not answer. The queue itself still refuses at the
    // gate; this readout must not accuse a workspace of a state it cannot confirm.
    let tickets_readable = feature_gate_open(db, tenant_id, "tickets")
        .await
        .unwrap_or(true);
    serde_json::json!({
        "contacts": contacts,
        "contacts_limit": contacts_limit,
        "contacts_over_limit": contacts_over_limit,
        "industries": industries,
        "pipelines": pipelines,
        "users": users,
        "api_calls_today": api_calls_today,
        "tickets": tickets,
        "tickets_readable": tickets_readable,
        "support_intake_unreadable": tickets > 0 && !tickets_readable
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// NUMERIC CEILINGS (the `limits` module).
//
// A boolean flag is enforced by reading the plan key; a numeric limit is enforced by comparing
// USAGE against it — so each wired key needs both halves in ONE place: the ceiling resolved from
// the registry row the admin's Features & Plans panel edits, and the usage count above. The guard
// is called ONLY on the route that ADDS the counted row: a usage ceiling copied onto a
// GET/PATCH/DELETE wedges the tenant at its limit (on FunnelSwift every list/edit/delete 402d), and
// a usage limit can never be checked on a read.
//
// House semantics — identical to `support_widgets::create_widget` and
// `private_email::feature_gate::limit_for`:
//   * the plan assignment says `enabled = false` -> ceiling 0 -> "not available on your plan";
//   * a NEGATIVE assignment is the documented unlimited sentinel -> no ceiling;
//   * an enabled limit with no number has no ceiling;
//   * a tenant with NO active plan row keeps its modules (`no_plan`) -> no ceiling, rather than
//     this module inventing one the admin never assigned.
// ─────────────────────────────────────────────────────────────────────────────

/// The effective integer ceiling of a `kind = 'limit'` registry feature, or `None` for "no ceiling".
pub async fn usage_ceiling(
    db: &PgPool,
    tenant_id: Uuid,
    key: &str,
) -> Result<Option<i64>, AppError> {
    let ent = module_registry::resolve(db, tenant_id, key).await?;
    if !ent.enabled {
        return Ok(Some(0));
    }
    Ok(match ent.limit_value {
        None => None,
        Some(v) if v < 0.0 => None,
        Some(v) => Some(v.floor() as i64),
    })
}

/// The 402 body for a reached ceiling — one wording for every limit so the panel guide and the
/// API agree, and an upsell (402), not a malformed-request (400).
///
/// Appends the plan that lifts the ceiling, with the number it sells and its price — the wording the
/// seat ceiling already uses (`auth::team::seat_refusal`). A customer at 100/100 contacts was told
/// "Upgrade your plan for more contacts." and then shown four plans that do not print their contact
/// allowances side by side (measured 2026-12-03). The first sentence stays byte-identical so the
/// console's 402 handling and the admin guide keep matching it; the named plan is an ADDITION, and a
/// query error simply yields the old sentence.
pub async fn limit_reached_error(
    db: &PgPool,
    tenant_id: Uuid,
    key: &str,
    label: &str,
    plural: &str,
    usage: i64,
    limit: i64,
) -> AppError {
    let mut msg = format!(
        "{} limit reached ({}/{}). Upgrade your plan for more {}.",
        label, usage, limit, plural
    );
    // The workspace's OWN plan may already sell a bigger allowance (an operator override lowered
    // this one). Naming a "next plan" there would be false — they already hold it — so say what
    // actually happened and point at the operator.
    if let Some(own) = own_plan_ceiling(db, tenant_id, key).await {
        if own > limit {
            msg.push_str(&format!(
                " Your plan already includes {own} {plural} — this workspace's allowance was \
                 lowered, so ask your operator to raise it."
            ));
            return AppError::UpgradeRequired(msg);
        }
    }
    if limit <= 0 {
        // The ceiling is switched off on this plan: name the cheapest OTHER plan that has it.
        if let Some((name, price)) = next_plan_with(db, tenant_id, key).await {
            msg.push_str(&price_sentence(&name, price));
        }
        return AppError::UpgradeRequired(msg);
    }
    // A numeric ceiling: name the cheapest ACTIVE plan that sells a STRICTLY HIGHER one.
    let next: Option<(String, f64, f64)> = sqlx::query_as(
        r#"
        SELECT p.name, p.price_monthly::float8, pf.limit_value::float8
          FROM plans p
          JOIN plan_module_features pf ON pf.plan_id = p.id
          JOIN module_features f ON f.id = pf.module_feature_id
         WHERE f.key = $1 AND pf.enabled AND p.is_active
           AND pf.limit_value IS NOT NULL AND pf.limit_value > $2
           AND p.id NOT IN (SELECT plan_id FROM tenant_plans
                             WHERE tenant_id = $3 AND status = 'active')
         ORDER BY p.price_monthly ASC NULLS LAST
         LIMIT 1
        "#,
    )
    .bind(key)
    .bind(limit as f64)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if let Some((name, price, raises)) = next {
        msg.push_str(&raises_sentence(&name, price, raises as i64));
    }
    AppError::UpgradeRequired(msg)
}

/// `" <Plan> includes it for $N/month."` — shared with the module gate below.
fn price_sentence(name: &str, price: f64) -> String {
    if price > 0.0 {
        format!(" {name} includes it for ${price:.0}/month.")
    } else {
        format!(" {name} includes it at no cost.")
    }
}

/// `" <Plan> raises that to N for $X/month."` — the numeric-ceiling sibling of `price_sentence`.
fn raises_sentence(name: &str, price: f64, raises: i64) -> String {
    if price > 0.0 {
        format!(" {name} raises that to {raises} for ${price:.0}/month.")
    } else {
        format!(" {name} raises that to {raises} at no cost.")
    }
}

/// The ceiling the workspace's OWN active plan sells for `key`, ignoring overrides.
///
/// Used to tell "the plan does not have it" apart from "an operator lowered this workspace's
/// allowance": only the first is an upsell, and naming the customer's own plan as the upgrade
/// (measured 2026-12-03 on a Free probe with an override of 1: "Free raises that to 100 for
/// $0/month") is nonsense a customer would rightly complain about.
async fn own_plan_ceiling(db: &PgPool, tenant_id: Uuid, key: &str) -> Option<i64> {
    let row: Option<(f64,)> = sqlx::query_as(
        r#"
        SELECT pf.limit_value::float8
          FROM tenant_plans tp
          JOIN plan_module_features pf ON pf.plan_id = tp.plan_id
          JOIN module_features f ON f.id = pf.module_feature_id
         WHERE tp.tenant_id = $1 AND tp.status = 'active'
           AND f.key = $2 AND pf.enabled AND pf.limit_value IS NOT NULL
         ORDER BY pf.limit_value DESC
         LIMIT 1
        "#,
    )
    .bind(tenant_id)
    .bind(key)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    row.map(|(v,)| v as i64)
}

/// Whether the workspace's OWN active plan GRANTS `key` (module arm or feature arm), ignoring
/// overrides. `false` on any query error, so a failure can only ever under-claim.
async fn own_plan_grants(db: &PgPool, tenant_id: Uuid, key: &str) -> bool {
    sqlx::query_scalar::<_, bool>(
        r#"
        SELECT EXISTS (
            SELECT 1 FROM tenant_plans tp
             WHERE tp.tenant_id = $1 AND tp.status = 'active'
               AND (
                 EXISTS (SELECT 1 FROM plan_modules pm
                           JOIN modules m ON m.id = pm.module_id
                          WHERE pm.plan_id = tp.plan_id AND m.key = $2 AND pm.enabled)
                 OR EXISTS (SELECT 1 FROM plan_module_features pf
                           JOIN module_features f ON f.id = pf.module_feature_id
                          WHERE pf.plan_id = tp.plan_id AND f.key = $2 AND pf.enabled)
               ))
        "#,
    )
    .bind(tenant_id)
    .bind(key)
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

/// Deny with **402** when `usage` has reached the tenant's ceiling for `key`.
///
/// Returns the effective ceiling (`None` = no ceiling) so a BULK path (CSV import) can keep
/// enforcing the same number row by row instead of asking for it a second time.
pub async fn enforce_usage_limit(
    db: &PgPool,
    tenant_id: Uuid,
    key: &str,
    label: &str,
    plural: &str,
    usage: i64,
) -> Result<Option<i64>, AppError> {
    let Some(limit) = usage_ceiling(db, tenant_id, key).await? else {
        return Ok(None);
    };
    if usage >= limit {
        return Err(limit_reached_error(db, tenant_id, key, label, plural, usage, limit).await);
    }
    Ok(Some(limit))
}

// ─────────────────────────────────────────────────────────────────────────────
// THE PER-DAY API-CALL CEILING (`limit_api_calls_per_day`).
//
// Unlike the stock limits above, this one counts a FLOW, not a collection of rows: the api-key
// surface (`/api/external`, the endpoint the Integration Centre hands a tenant and the sibling
// apps push captured leads into). Its counter is therefore its own table, keyed by (tenant, UTC
// day) — the day boundary is the primary key, so there is no reset job and no clock drift to
// reason about. One row per tenant per day that the tenant actually used the API.
//
// Cost: ONE upsert per authenticated api-key request, and ONLY on that surface — the console's own
// JWT routes are never metered, so a workspace at its ceiling cannot wedge itself out of its UI.
// ─────────────────────────────────────────────────────────────────────────────

/// The registry key (migration 107) — read through the same plan-assignment row the admin's
/// Features & Plans panel writes, like every other limit in this module.
pub const API_CALLS_PER_DAY_KEY: &str = "limit_api_calls_per_day";

/// The Phase-3 specialist-module keys (migration 114, kanban t_9b2e0c3e). Each is a
/// `module_features` row of `kind = 'limit'` INSIDE the `limits` module, so it is read through
/// `usage_ceiling` like every other ceiling and is panel-editable with one press.
/// `-1` = unlimited, `0` = not included (both handled by `usage_ceiling`).
pub const BOOKINGS_LIMIT_KEY: &str = "limit_bookings";
pub const SCORING_RULES_LIMIT_KEY: &str = "limit_scoring_rules";

/// Notification CHANNEL entitlements (migration 114). ONE BOOLEAN PER CHANNEL rather than a single
/// numeric `notifications_channels` cap: this feature's shape is a NAMED pair (in_app + email on
/// Pro, + sms + whatsapp on Enterprise), and the refusal has to NAME the channel it is refusing.
/// A count could do neither, and would register a panel knob no code path compares against.
pub const NOTIF_IN_APP_KEY: &str = "notifications_in_app";
pub const NOTIF_EMAIL_KEY: &str = "notifications_email";
pub const NOTIF_SMS_KEY: &str = "notifications_sms";
pub const NOTIF_WHATSAPP_KEY: &str = "notifications_whatsapp";

/// TODAY's (UTC) api-call count for one tenant — the row `meter_api_call` increments, so the
/// number `GET /api/auth/me/usage` renders and the number the gate compares cannot drift.
pub async fn count_api_calls_today(db: &PgPool, tenant_id: Uuid) -> Result<i64, AppError> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE((SELECT calls FROM api_call_usage
                           WHERE tenant_id = $1 AND day = CURRENT_DATE), 0)::bigint",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await
    .map_err(AppError::Database)
}

/// Meter ONE authenticated api-key request, denying with **402** once the day's ceiling is reached.
///
/// Called from `external_api::resolve_key`, which every api-key request passes through exactly
/// once. The increment is CONDITIONAL on being under the ceiling, so a refused request is not
/// counted and a hot loop cannot inflate the counter.
pub async fn meter_api_call(db: &PgPool, tenant_id: Uuid, label: &str) -> Result<(), AppError> {
    let Some(limit) = usage_ceiling(db, tenant_id, API_CALLS_PER_DAY_KEY).await? else {
        // No ceiling assigned (or a tenant with no active plan): still count, so the usage readout
        // is real the moment the admin assigns a number.
        sqlx::query(
            "INSERT INTO api_call_usage (tenant_id, day, calls) VALUES ($1, CURRENT_DATE, 1)
             ON CONFLICT (tenant_id, day)
             DO UPDATE SET calls = api_call_usage.calls + 1, updated_at = now()",
        )
        .bind(tenant_id)
        .execute(db)
        .await?;
        return Ok(());
    };

    // A disabled limit row is ceiling 0 — "not available on your plan" — and must not be counted.
    if limit <= 0 {
        return Err(limit_reached_error(
            db,
            tenant_id,
            API_CALLS_PER_DAY_KEY,
            label,
            "API calls",
            0,
            limit,
        )
        .await);
    }

    let counted: Option<i64> = sqlx::query_scalar(
        "INSERT INTO api_call_usage (tenant_id, day, calls) VALUES ($1, CURRENT_DATE, 1)
         ON CONFLICT (tenant_id, day)
         DO UPDATE SET calls = api_call_usage.calls + 1, updated_at = now()
         WHERE api_call_usage.calls < $2::bigint
         RETURNING calls::bigint",
    )
    .bind(tenant_id)
    .bind(limit)
    .fetch_optional(db)
    .await?;

    if counted.is_none() {
        let used = count_api_calls_today(db, tenant_id).await.unwrap_or(limit);
        return Err(limit_reached_error(
            db,
            tenant_id,
            API_CALLS_PER_DAY_KEY,
            label,
            "API calls",
            used,
            limit,
        )
        .await);
    }
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Per-plan BOOLEAN feature gating.
//
// Resolution order (most specific wins), all of it DATA now — see `module_registry::resolve`:
//   1. tenant_plans.feature_overrides->>'<key>'          per-tenant override
//   2. the tenant's active plan's assignment rows        plan_modules / plan_module_features
//   3. DENY                                              (fail-closed)
//
// It used to be a JSONB lookup on `plans.features` with `unset => ALLOWED`, bridged by a
// hardcoded alias table.
// An unset key being allowed meant a module could ship ungated and a renamed key could silently stop
// enforcing; the registry replaced both. Seeding `plan_modules` from the same `plans.features` data
// (migration 072) is what kept that switch behaviour-preserving.
// ─────────────────────────────────────────────────────────────────────────────

/// The cheapest ACTIVE plan that GRANTS `key`, with its monthly price — the plan a customer can move
/// to in order to unlock a module the gate just refused.
///
/// The same resolution order `module_registry::resolve` uses: the module arm (`plan_modules`) first,
/// then the feature arm (`plan_module_features`). Only an ACTIVE plan is named — pointing a customer
/// at a plan nobody sells is a dead end (the rule `auth::team::next_seat_plan` and
/// `private_email::feature_gate::next_mailbox_plan` already follow). Any query error yields `None`,
/// so the refusal still answers: naming the plan is an improvement, never a new failure mode.
async fn next_plan_with(db: &PgPool, tenant_id: Uuid, key: &str) -> Option<(String, f64)> {
    let by_module: Option<(String, f64)> = sqlx::query_as(
        r#"
        SELECT p.name, p.price_monthly::float8
          FROM plans p
          JOIN plan_modules pm ON pm.plan_id = p.id
          JOIN modules m ON m.id = pm.module_id
         WHERE m.key = $1 AND pm.enabled AND p.is_active
           AND p.id NOT IN (SELECT plan_id FROM tenant_plans
                             WHERE tenant_id = $2 AND status = 'active')
         ORDER BY p.price_monthly ASC NULLS LAST
         LIMIT 1
        "#,
    )
    .bind(key)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if by_module.is_some() {
        return by_module;
    }
    sqlx::query_as(
        r#"
        SELECT p.name, p.price_monthly::float8
          FROM plans p
          JOIN plan_module_features pf ON pf.plan_id = p.id
          JOIN module_features f ON f.id = pf.module_feature_id
         WHERE f.key = $1 AND pf.enabled AND p.is_active
           AND p.id NOT IN (SELECT plan_id FROM tenant_plans
                             WHERE tenant_id = $2 AND status = 'active')
         ORDER BY p.price_monthly ASC NULLS LAST
         LIMIT 1
        "#,
    )
    .bind(key)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

pub async fn enforce_feature_flag(
    db: &PgPool,
    tenant_id: Uuid,
    feature_key: &str,
    label: &str,
) -> Result<(), AppError> {
    if feature_gate_open(db, tenant_id, feature_key).await? {
        return Ok(());
    }
    // Name the plan that unlocks the module, with its price — the same house wording the seat
    // ceiling uses ("Professional includes 15 people for $79/month"). A bare "Upgrade to access it."
    // sent a Free customer to a screen with four plans and no idea which one they needed (measured
    // 2026-12-03: every readout on a Free workspace named the module but never the level). The first
    // sentence is kept byte-identical because the console and the admin guide match that shape.
    let unlock = if own_plan_grants(db, tenant_id, feature_key).await {
        " It is included in your plan — this workspace's access was switched off, so ask your \
         operator to restore it."
            .to_string()
    } else {
        match next_plan_with(db, tenant_id, feature_key).await {
            Some((name, price)) => price_sentence(&name, price),
            None => String::new(),
        }
    };
    Err(AppError::UpgradeRequired(format!(
        "{} is not available on your current plan. Upgrade to access it.{unlock}",
        label
    )))
}

/// The gate's OWN answer as a boolean: `true` when a request from this workspace would be admitted.
///
/// `enforce_feature_flag` is this function plus the 402 body, so the refusal a route answers and the
/// state a READOUT reports (`get_usage_json`) are the same resolution and cannot drift — the same
/// discipline the numeric ceilings use, where the number a tenant is shown is the expression the gate
/// compares. Added for the help-desk readout (kanban t_969f576a): the workspace has to be told when
/// its public intake is capturing requests its own queue refuses to open.
///
/// The two ways in:
///   * `ent.enabled` — an explicit per-tenant override, or the workspace's active plan, grants the key;
///   * `source == "no_plan"` — the workspace holds NO active plan row at all: GRANTS everything. Kept
///     open by decision (kanban t_e6141896, ARM (a)) and made VISIBLE instead of closed — the measured
///     blast radius of closing it is 14 live workspaces (122/81/78-contact accounts among them) whose
///     replacement tier is a pricing call, so the console and the admin guide now say out loud what
///     this arm does and the operator seats a plan with one press. See `module_registry`'s module docs
///     for the numbers, the rejected alternative and the ordered way to reverse it.
pub async fn feature_gate_open(db: &PgPool, tenant_id: Uuid, key: &str) -> Result<bool, AppError> {
    let ent = module_registry::resolve(db, tenant_id, key).await?;
    Ok(ent.enabled || ent.source == "no_plan")
}

/// Middleware state for `gate_mw`: which module protects which router.
#[derive(Clone)]
pub struct FeatureGate {
    pub db: PgPool,
    pub key: &'static str,
    pub label: &'static str,
}

impl FeatureGate {
    pub fn new(db: PgPool, key: &'static str, label: &'static str) -> Self {
        Self { db, key, label }
    }
}

/// Enforce a module's plan flag on every request that reaches it.
///
/// MUST be layered INSIDE the auth middleware (i.e. listed before it, since the
/// last `.layer()` applied is the outermost) so `Claims` is already in the request
/// extensions. A request with no claims is passed through untouched — unauthenticated
/// routes are not this layer's business, and the auth layer will reject them anyway.
pub async fn gate_mw(
    axum::extract::State(gate): axum::extract::State<FeatureGate>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, AppError> {
    if let Some(claims) = req.extensions().get::<crate::auth::models::Claims>() {
        if let Ok(tenant_id) = Uuid::parse_str(&claims.aid) {
            enforce_feature_flag(&gate.db, tenant_id, gate.key, gate.label).await?;
        }
    }
    Ok(next.run(req).await)
}
