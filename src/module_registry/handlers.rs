//! Admin API for the module registry (CS-27).
//!
//! Every route here is mounted on `admin_actions::router`'s PROTECTED group, which carries
//! `auth::platform_admin::require_platform_admin_middleware` — platform-admin authority resolved from
//! the database by JWT subject (`users.is_platform_admin`, migration 071). Never a role string, and
//! never a client-supplied flag.
//!
//! GET  /api/admin/modules                        catalogue + the full per-plan assignment matrix
//! POST /api/admin/plans/:slug/modules            {module_key, enabled}
//! POST /api/admin/plans/:slug/features           {feature_key, enabled, limit_value}
//! POST /api/admin/tenants/:id/overrides          {feature_key, enabled, limit_value}
//! GET  /api/admin/tenants/:id/entitlements       the RESOLVED effective set for that tenant

use axum::{
    extract::{Path, State},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value as JsonValue};
use uuid::Uuid;

use crate::errors::{ApiResult, AppError};
use crate::module_registry;
use crate::AppState;

/// GET /api/admin/modules
pub async fn list_modules(State(s): State<AppState>) -> ApiResult<impl IntoResponse> {
    let cat = module_registry::catalogue(&s.db).await?;
    Ok(Json(cat))
}

// ── CARD 19 — HOW MANY BOOKING CALENDARS EACH PLAN MAY CREATE (David, 2026-12-29) ────────────────
// The number the calendar-create door reads. NULL = no ceiling; 0 = this plan sells no booking
// calendars. It lives in `plan_capacity` (the table that already carries the sequence and playbook
// ceilings) so the operator changes it from the console and the very next create attempt follows
// the new number with no deploy.

/// GET /api/admin/plan-capacity — every plan's ceilings, one row each.
pub async fn list_plan_capacity(State(s): State<AppState>) -> ApiResult<impl IntoResponse> {
    let rows: Vec<(String, Option<i32>, Option<i32>, Option<i32>)> = sqlx::query_as(
        "SELECT pc.plan_slug, pc.max_sequences, pc.max_playbooks, pc.max_calendars \
           FROM plan_capacity pc ORDER BY pc.plan_slug",
    )
    .fetch_all(&s.db)
    .await?;
    let out: Vec<JsonValue> = rows
        .into_iter()
        .map(|(slug, seq, play, cal)| {
            json!({
                "plan_slug": slug,
                "max_sequences": seq,
                "max_playbooks": play,
                // NULL means NO CEILING, and it is sent as null so the console can say "no limit"
                // rather than paint a zero the operator would read as "none allowed".
                "max_calendars": cal,
            })
        })
        .collect();
    Ok(Json(json!({ "plans": out })))
}

#[derive(Debug, Deserialize)]
pub struct CalendarCapacity {
    /// `null` clears the ceiling (unlimited). A number sets it; 0 allows none.
    pub max_calendars: Option<i32>,
}

/// PUT /api/admin/plan-capacity/:slug — set (or clear) how many booking calendars that plan may create.
pub async fn set_plan_capacity(
    State(s): State<AppState>,
    Path(slug): Path<String>,
    Json(req): Json<CalendarCapacity>,
) -> ApiResult<impl IntoResponse> {
    let known: Option<String> =
        sqlx::query_scalar("SELECT plan_slug FROM plan_capacity WHERE plan_slug = $1")
            .bind(&slug)
            .fetch_optional(&s.db)
            .await?;
    if known.is_none() {
        return Err(AppError::NotFound(format!(
            "no plan called '{slug}' has a capacity row"
        )));
    }
    if let Some(n) = req.max_calendars {
        if n < 0 {
            return Err(AppError::Validation(
                "max_calendars is a count: 0 or more, or empty for no ceiling".to_string(),
            ));
        }
    }
    sqlx::query(
        "UPDATE plan_capacity SET max_calendars = $2, updated_at = now() WHERE plan_slug = $1",
    )
    .bind(&slug)
    .bind(req.max_calendars)
    .execute(&s.db)
    .await?;
    tracing::info!(plan = %slug, max_calendars = ?req.max_calendars, "plan calendar ceiling changed");
    list_plan_capacity(State(s)).await
}

#[derive(Debug, Deserialize)]
pub struct ModuleAssign {
    pub module_key: String,
    pub enabled: bool,
}

/// POST /api/admin/plans/:slug/modules — grant or revoke a whole module for a plan.
pub async fn assign_module(
    State(s): State<AppState>,
    Path(slug): Path<String>,
    Json(r): Json<ModuleAssign>,
) -> ApiResult<impl IntoResponse> {
    let plan_id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM plans WHERE slug = $1")
        .bind(&slug)
        .fetch_optional(&s.db)
        .await?;
    let Some(plan_id) = plan_id else {
        return Err(AppError::NotFound(format!("No plan with slug '{slug}'")));
    };

    let module_id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM modules WHERE key = $1")
        .bind(&r.module_key)
        .fetch_optional(&s.db)
        .await?;
    let Some(module_id) = module_id else {
        return Err(AppError::Validation(format!(
            "'{}' is not a registered module",
            r.module_key
        )));
    };

    sqlx::query(
        "INSERT INTO plan_modules (plan_id, module_id, enabled) VALUES ($1, $2, $3)
         ON CONFLICT (plan_id, module_id)
         DO UPDATE SET enabled = EXCLUDED.enabled, updated_at = now()",
    )
    .bind(plan_id)
    .bind(module_id)
    .bind(r.enabled)
    .execute(&s.db)
    .await?;

    Ok(Json(json!({
        "plan": slug,
        "module_key": r.module_key,
        "enabled": r.enabled,
        "ok": true
    })))
}

#[derive(Debug, Deserialize)]
pub struct FeatureAssign {
    pub feature_key: String,
    pub enabled: bool,
    #[serde(default)]
    pub limit_value: Option<f64>,
}

/// POST /api/admin/plans/:slug/features — grant or revoke ONE feature, and set a limit when the
/// feature is of kind `limit`. Toggling one feature never touches a sibling (separate rows).
pub async fn assign_feature(
    State(s): State<AppState>,
    Path(slug): Path<String>,
    Json(r): Json<FeatureAssign>,
) -> ApiResult<impl IntoResponse> {
    let plan_id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM plans WHERE slug = $1")
        .bind(&slug)
        .fetch_optional(&s.db)
        .await?;
    let Some(plan_id) = plan_id else {
        return Err(AppError::NotFound(format!("No plan with slug '{slug}'")));
    };

    let feat: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, kind FROM module_features WHERE key = $1")
            .bind(&r.feature_key)
            .fetch_optional(&s.db)
            .await?;
    let Some((feature_id, kind)) = feat else {
        return Err(AppError::Validation(format!(
            "'{}' is not a registered feature",
            r.feature_key
        )));
    };
    if kind == "limit" && r.enabled && r.limit_value.is_none() {
        // A limit feature needs a value to mean anything. Refuse the write rather than store a row
        // that reads as "on" with no ceiling.
        return Err(AppError::Validation(format!(
            "'{}' is a limit — send limit_value with it",
            r.feature_key
        )));
    }

    sqlx::query(
        "INSERT INTO plan_module_features (plan_id, module_feature_id, enabled, limit_value)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (plan_id, module_feature_id)
         DO UPDATE SET enabled = EXCLUDED.enabled, limit_value = EXCLUDED.limit_value,
                       updated_at = now()",
    )
    .bind(plan_id)
    .bind(feature_id)
    .bind(r.enabled)
    .bind(if kind == "limit" { r.limit_value } else { None })
    .execute(&s.db)
    .await?;

    Ok(Json(json!({
        "plan": slug,
        "feature_key": r.feature_key,
        "kind": kind,
        "enabled": r.enabled,
        "limit_value": if kind == "limit" { r.limit_value } else { None },
        "ok": true
    })))
}

#[derive(Debug, Deserialize)]
pub struct OverrideAssign {
    pub feature_key: String,
    pub enabled: bool,
    #[serde(default)]
    pub limit_value: Option<f64>,
    /// `clear: true` REMOVES the override so the plan decides again — the arm the console needs to
    /// undo a grant it made (a set-only door would make a wrong override permanent).
    #[serde(default)]
    pub clear: bool,
}

/// POST /api/admin/tenants/:id/overrides — an explicit per-tenant override, which wins over the
/// tenant's plan (resolution step 1).
pub async fn set_override(
    State(s): State<AppState>,
    Path(tenant_id): Path<Uuid>,
    Json(r): Json<OverrideAssign>,
) -> ApiResult<impl IntoResponse> {
    let known: Option<String> = sqlx::query_scalar(
        "SELECT key FROM modules WHERE key = $1
         UNION ALL SELECT key FROM module_features WHERE key = $1 LIMIT 1",
    )
    .bind(&r.feature_key)
    .fetch_optional(&s.db)
    .await?;
    if known.is_none() {
        return Err(AppError::Validation(format!(
            "'{}' is neither a registered module nor feature",
            r.feature_key
        )));
    }

    let value: JsonValue = match r.limit_value {
        Some(l) => json!({ "enabled": r.enabled, "limit_value": l }),
        None => json!(r.enabled),
    };

    let n = if r.clear {
        sqlx::query(
            "UPDATE tenant_plans
                SET feature_overrides = COALESCE(feature_overrides, '{}'::jsonb) - $2,
                    updated_at = now()
              WHERE tenant_id = $1 AND status = 'active'",
        )
        .bind(tenant_id)
        .bind(&r.feature_key)
        .execute(&s.db)
        .await?
        .rows_affected()
    } else {
        sqlx::query(
            "UPDATE tenant_plans
                SET feature_overrides = jsonb_set(
                        COALESCE(feature_overrides, '{}'::jsonb), ARRAY[$2], $3::jsonb, true),
                    updated_at = now()
              WHERE tenant_id = $1 AND status = 'active'",
        )
        .bind(tenant_id)
        .bind(&r.feature_key)
        .bind(value.to_string())
        .execute(&s.db)
        .await?
        .rows_affected()
    };

    if n == 0 {
        return Err(AppError::NotFound(format!(
            "Tenant {tenant_id} has no active plan — assign a plan before overriding features"
        )));
    }

    let resolved = module_registry::resolve(&s.db, tenant_id, &r.feature_key).await?;
    Ok(Json(json!({
        "tenant_id": tenant_id,
        "feature_key": r.feature_key,
        "cleared": r.clear,
        "resolved": resolved,
        "ok": true
    })))
}

/// GET /api/admin/tenants/:id/entitlements — the effective set the tenant actually gets.
///
/// The `plan` object names the tier AND the row it was read from (`billing_cycle`, `status`), so
/// the admin console's per-tenant card can show the state it is about to change instead of only a
/// tier name (kanban t_f1ffb865). `trialing` counts as "on a plan" for the same reason the
/// tenant-facing reader treats it that way (`billing::handlers::get_features`).
///
/// `entitlements` is the per-SOURCE enumeration `resolve_all` returns (a key registered in both
/// `modules` and `module_features` has two entries, byte-identical, because `resolve()` answers with
/// the module arm first). `denied` is the human-facing SUMMARY of that set, so it names each denied
/// key once — measured on `free` before this change it printed
/// `ai_enabled, ai_enabled, private_email, private_email, tickets, tickets` (kanban t_7b7becec).
///
/// `no_plan` is the one state a bare `plan: null` cannot express: an account with no active
/// `tenant_plans` row resolves through `module_registry::resolve`'s `no_plan` arm, which GRANTS
/// every registered key (`enforce_feature_flag` returns `Ok` for it, and `usage_ceiling` reports no
/// ceiling). The console renders the label the gate's own answer implies (kanban t_e6141896).
pub async fn tenant_entitlements(
    State(s): State<AppState>,
    Path(tenant_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let plan: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT p.slug, p.name, tp.billing_cycle, tp.status FROM tenant_plans tp
          JOIN plans p ON p.id = tp.plan_id
          WHERE tp.tenant_id = $1 AND tp.status IN ('active', 'trialing') LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;

    let resolved = module_registry::resolve_all(&s.db, tenant_id).await?;
    // Read the state off the RESOLUTION, not off `plan.is_none()`: a row in another status
    // (`canceled`, `past_due`) also leaves `plan` null, and that account is NOT on the no_plan arm.
    let no_plan = resolved.iter().any(|e| e.source == "no_plan");
    // Human names for the module AND feature keys (both registries), read once. This endpoint is
    // READ BY A PERSON: the operator's Features & plans card prints this list as a sentence
    // (`denied: ...`), so a machine key like `notifications_whatsapp` is not an answer. A key with
    // no row in either registry keeps its key rather than vanishing.
    let names: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, name FROM modules WHERE is_active \
         UNION ALL SELECT key, name FROM module_features WHERE is_active",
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
    // First occurrence wins, so the summary keeps the array's own `ORDER BY key` ordering; the
    // name is resolved from the key AFTER de-duplication so a key in both registries is listed once.
    let mut seen = std::collections::HashSet::new();
    let mut denied: Vec<String> = Vec::new();
    for e in resolved.iter().filter(|e| !e.enabled) {
        if seen.insert(e.key.as_str()) {
            denied.push(name_of(&e.key));
        }
    }

    Ok(Json(json!({
        "tenant_id": tenant_id,
        "plan": plan.map(|(slug, name, cycle, status)| json!({
            "slug": slug, "name": name, "billing_cycle": cycle, "status": status
        })),
        "no_plan": no_plan,
        "entitlements": resolved,
        "denied": denied,
    })))
}
