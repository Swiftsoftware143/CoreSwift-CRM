//! Plans module — the one live endpoint left in it.
//!
//! This module used to carry a full plan CRUD (`list`/`create`/`get`/`update`/`delete`) behind a
//! `claims.role == "agency_admin"` check. None of it was reachable: `plans::router()` was never
//! nested in `main.rs`, and **every real user carries `role = 'owner'`**, so the role test could
//! never pass for anybody. The live plan endpoints are `/api/billing/plans*` (billing::handlers),
//! and the admin console manages gating through `/api/admin/*` (module registry).
//!
//! The dead handlers went with this change. They were not harmless: they were the only code that
//! still declared the phantom `plans` columns `max_deals`, `max_users`, `max_storage_mb` and
//! `payment_link`, so any future lane that wired one of those routes up would have shipped a 500.
//! The FunnelSwift affiliate-product sync helper went with them (it was reachable only from the
//! dead create/update/delete) — it is in git history if plan CRUD is ever built for real.
//!
//! What is left is mounted at `GET /api/billing/plans/registry` and gated on the REAL
//! platform-admin claim (`users.is_platform_admin`), the same gate as every other admin surface.

use axum::{
    extract::{Extension, State},
    response::IntoResponse,
    Json,
};
use serde_json::json;

use crate::auth::models::Claims;
use crate::errors::ApiResult;
use crate::AppState;

/// The boolean feature keys the admin can toggle per plan, plus every plan's current values.
/// Read straight from the module registry tables — the catalogue is DATA, so a newly registered
/// module appears here with no code change (it used to be a Rust const). Shape kept identical for
/// the existing admin console:
/// `{ "features": [{key, label, module, note, is_active}], "plans": [{slug, name, features}] }`.
pub async fn feature_registry(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    // Was `claims.role != "agency_admin"` -> 403 for literally everyone, including the platform
    // admin. Authority is now the real flag, resolved server-side.
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    // THE PER-PLAN STATE COMES FROM THE TABLE THE GATE READS (David, 2026-11-30). It used to come
    // from `plans.features`, a legacy jsonb blob the resolver stopped reading when the module
    // registry landed — so the console's checkbox and the gate's answer were two different facts,
    // and ticking a feature on a plan changed nothing. `plan_module_features` is what
    // `module_registry::resolve` reads, so the box and the door cannot disagree.
    let rows: Vec<(String, String, serde_json::Value)> = sqlx::query_as(
        "SELECT p.slug, p.name, \
                COALESCE((SELECT jsonb_object_agg(f.key, pf.enabled) \
                            FROM plan_module_features pf \
                            JOIN module_features f ON f.id = pf.module_feature_id \
                           WHERE pf.plan_id = p.id), '{}'::jsonb) AS features \
           FROM plans p \
          ORDER BY p.sort_order ASC NULLS LAST, p.name ASC",
    )
    .fetch_all(&s.db)
    .await?;

    let feats: Vec<(String, String, String, Option<String>, bool)> = sqlx::query_as(
        "SELECT f.key, f.name, m.key, f.description, f.is_active
           FROM module_features f JOIN modules m ON m.id = f.module_id
          WHERE f.kind = 'boolean' AND m.is_active
          ORDER BY m.sort_order, f.sort_order, f.key",
    )
    .fetch_all(&s.db)
    .await?;

    // WHOLE MODULES TOO (David, 2026-11-30: "as the admin I should be able to assign this feature to
    // whatever plan that I want"). A capability can be sold as a MODULE (`plan_modules.enabled`, e.g.
    // `client_portal`) and the feature-only matrix could not show it at all, so the one capability he
    // asked to assign had no box. Both levels are returned, each with the state the resolver reads.
    let mods: Vec<(String, String, serde_json::Value)> = sqlx::query_as(
        "SELECT m.key, m.name, \
                COALESCE((SELECT jsonb_object_agg(p.slug, pm.enabled) \
                            FROM plan_modules pm JOIN plans p ON p.id = pm.plan_id \
                           WHERE pm.module_id = m.id), '{}'::jsonb) AS plans \
           FROM modules m WHERE m.is_active \
          ORDER BY m.sort_order, m.key",
    )
    .fetch_all(&s.db)
    .await?;

    Ok(Json(json!({
        "features": feats
            .into_iter()
            .map(|(key, label, module, note, is_active)| json!({
                "key": key,
                "label": label,
                "module": module,
                "note": note.unwrap_or_default(),
                "is_active": is_active,
            }))
            .collect::<Vec<_>>(),
        "modules": mods
            .into_iter()
            .map(|(key, label, plans)| json!({
                "key": key,
                "label": label,
                "plans": plans,
            }))
            .collect::<Vec<_>>(),
        "plans": rows
            .into_iter()
            .map(|(slug, name, features)| json!({ "slug": slug, "name": name, "features": features }))
            .collect::<Vec<_>>(),
    })))
}
