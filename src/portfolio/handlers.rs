//! Portfolio company handlers — CRUD for portfolio_companies
//!
//! Portfolio companies represent sub-companies under a tenant. They
//! are used for multi-entity CRM management, integration targets, etc.

use axum::{
    extract::{Extension, Json, Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;

use super::models::*;
use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// Mask a stored credential — first/last 3 chars only. The raw value stays
/// server-side (webhook dispatch reads it straight from the DB).
fn mask_secret(value: &str) -> String {
    if value.len() > 6 {
        format!("{}...{}", &value[..3], &value[value.len() - 3..])
    } else {
        "***".to_string()
    }
}

/// Project an integration target for API responses with the stored credential
/// redacted (never emit `api_key` itself).
fn target_json(t: &IntegrationTarget) -> serde_json::Value {
    // `api_key` is stored SEALED (`enc:v1:` — t_477d46c2). Open it before masking, so the mask
    // describes the credential the customer pasted and not the envelope around it. Any future
    // consumer of the column must do the same: `crate::secret_box::open(tenant_id, stored)`,
    // never the raw column.
    let key_probe = t
        .api_key
        .as_deref()
        .map(|stored| crate::secret_box::open(t.tenant_id, stored))
        .unwrap_or_default();
    json!({
        "id": t.id,
        "tenant_id": t.tenant_id,
        "portfolio_company_id": t.portfolio_company_id,
        "user_id": t.user_id,
        "name": t.name,
        "provider": t.provider,
        "webhook_url": t.webhook_url,
        "api_key_masked": if key_probe.is_empty() { None } else { Some(mask_secret(&key_probe)) },
        "has_api_key": !key_probe.is_empty(),
        "events": t.events,
        "is_active": t.is_active,
        "created_at": t.created_at,
        "updated_at": t.updated_at,
    })
}

/// GET /api/portfolio — list portfolio companies for the tenant
pub async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let companies = sqlx::query_as::<_, PortfolioCompany>(
        "SELECT id, tenant_id, name, slug, email, description, settings, is_active, created_at, updated_at FROM portfolio_companies WHERE tenant_id = $1 ORDER BY name"
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({"portfolio_companies": companies})))
}

/// POST /api/portfolio/:id/provision — give a company the shape a hand-made account has, again.
///
/// This is the re-sync door the CEO's standard needs: it tops up a missing owner or key, can align an existing
/// account's password to the fleet-derived value (the BV backfill), and can re-send the welcome mail on request.
/// Everything it does is idempotent, so running it twice changes nothing the second time.
#[derive(Debug, serde::Deserialize)]
pub struct ProvisionRequest {
    #[serde(default)]
    pub align_password: bool,
    #[serde(default)]
    pub send_welcome: bool,
}

pub async fn provision_company(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<ProvisionRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let row: Option<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT id, name, slug, COALESCE(email, '') FROM portfolio_companies
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;
    let Some((cid, name, slug, email)) = row else {
        return Err(AppError::NotFound(
            "That portfolio company is not in your account.".into(),
        ));
    };

    let company = super::provision::Company {
        id: cid,
        name: &name,
        slug: &slug,
        email: &email,
    };
    let done = super::provision::provision(
        &s.db,
        &s.config.internal_sync_key,
        &company,
        req.align_password,
        req.send_welcome,
    )
    .await?;

    Ok(Json(serde_json::json!({
        "portfolio_id": cid,
        "tenant_id": done.tenant_id,
        "user_created": done.user_created,
        "user_existed": done.user_existed,
        "password_aligned": done.password_aligned,
        "password_already_correct": done.password_already_correct,
        "key_created": done.key_created,
        "key_existed": done.key_existed,
        "key_prefix": done.key_prefix,
        "mailed": done.mailed,
        // a fingerprint, never a password: two implementations agreeing is what this is for
        "password_fingerprint": super::provision::password_fingerprint(&s.config.internal_sync_key, cid),
    })))
}

/// POST /api/portfolio — create a portfolio company
pub async fn create(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<CreatePortfolioRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if req.name.is_empty() {
        return Err(AppError::Validation("Name is required".into()));
    }
    let slug = req
        .slug
        .clone()
        .unwrap_or_else(|| req.name.to_lowercase().replace(' ', "-"));
    let id = Uuid::new_v4();
    let email = req.email.clone().unwrap_or_default();
    let description = req.description.clone().unwrap_or_default();
    let company = sqlx::query_as::<_, PortfolioCompany>(
        "INSERT INTO portfolio_companies (id, tenant_id, name, slug, email, description, settings) VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING *"
    )
    .bind(id)
    .bind(tenant_id)
    .bind(&req.name)
    .bind(&slug)
    .bind(&email)
    .bind(&description)
    .bind(&req.settings)
    .fetch_one(&s.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!(company))))
}

/// GET /api/portfolio/{id} — get a single portfolio company
pub async fn get(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let company = sqlx::query_as::<_, PortfolioCompany>(
        "SELECT id, tenant_id, name, slug, email, description, settings, is_active, created_at, updated_at FROM portfolio_companies WHERE id = $1 AND tenant_id = $2"
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Portfolio company not found".into()))?;
    Ok(Json(json!(company)))
}

/// PUT /api/portfolio/{id} — update a portfolio company
pub async fn update(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdatePortfolioRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let company = sqlx::query_as::<_, PortfolioCompany>(
        "UPDATE portfolio_companies SET name = COALESCE($1, name), slug = COALESCE($2, slug), email = COALESCE($3, email), description = COALESCE($4, description), settings = COALESCE($5, settings), updated_at = NOW() WHERE id = $6 AND tenant_id = $7 RETURNING *"
    )
    .bind(&req.name)
    .bind(&req.slug)
    .bind(&req.email)
    .bind(&req.description)
    .bind(&req.settings)
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Portfolio company not found".into()))?;

    Ok(Json(json!(company)))
}

/// DELETE /api/portfolio/{id} — delete a portfolio company
pub async fn delete(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let result = sqlx::query("DELETE FROM portfolio_companies WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_id)
        .execute(&s.db)
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Portfolio company not found".into()));
    }

    Ok(Json(json!({"message": "Deleted"})))
}

/// GET /api/portfolio/{id}/targets — list integration targets for a portfolio company
pub async fn list_targets(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let targets = sqlx::query_as::<_, IntegrationTarget>(
        "SELECT id, tenant_id, portfolio_company_id, user_id, name, provider, webhook_url, api_key, events, is_active, created_at, updated_at FROM integration_targets WHERE portfolio_company_id = $1 AND tenant_id = $2 ORDER BY name"
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({
        "integration_targets": targets.iter().map(target_json).collect::<Vec<_>>()
    })))
}

/// POST /api/portfolio/internal — internal sync, no JWT
pub async fn internal_create(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let key = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    // config.rs defaults INTERNAL_SYNC_KEY to "", and an unset key would then authenticate an
    // empty x-internal-key header. Refuse when this server has no key configured (fail closed).
    if s.config.internal_sync_key.is_empty() || key != s.config.internal_sync_key {
        return Err(AppError::Unauthorized);
    }

    let tenant_id = req
        .get("tenant_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| AppError::Validation("tenant_id required".into()))?;

    let name = req
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Company")
        .to_string();
    let slug = req
        .get("slug")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| name.to_lowercase().replace(' ', "-"));
    let email = req
        .get("email")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let description = req
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let id = Uuid::new_v4();

    // Harness provenance (kanban t_59666121, same helper/arms as 7ddb2ad): this sync mints a
    // tenant on behalf of an internal caller, so a harness-driven portfolio push would otherwise
    // land a root indistinguishable from a customer's on every sweep arm — the nightly key-gap
    // guard reports any bare-uuid-slug tenant with no marker. NULL when the header is absent or
    // ill-formed (harness_marker never fails), which is the previous behaviour for every real caller.
    let probe_harness = crate::auth::handlers::harness_marker(&headers);

    // Ensure tenant exists (FK constraint). The mint and its plan row commit TOGETHER (kanban
    // t_6f225dd4): a tenant with no `tenant_plans` row resolves through
    // `module_registry::resolve`'s `no_plan` arm — every registered module granted and NO numeric
    // ceiling. An id that ALREADY exists (the ON CONFLICT arm) is deliberately NOT re-seated: this
    // only writes a plan row for a tenant it actually created.
    let mut tx = s.db.begin().await?;
    let created: Option<(Uuid,)> = sqlx::query_as(
        "INSERT INTO tenants (id, name, slug, probe_harness) VALUES ($1, $2, $3, $4) ON CONFLICT (id) DO NOTHING RETURNING id",
    )
    .bind(tenant_id)
    .bind(&name)
    .bind(&slug)
    .bind(&probe_harness)
    .fetch_optional(&mut *tx)
    .await?;
    if created.is_some() {
        crate::billing::seat_default_plan(&mut tx, tenant_id).await?;
    }
    tx.commit().await?;

    // …and its key (plan §6 rule 5, kanban t_a68c7658). BEST EFFORT, the same shape as the two
    // sibling sync sinks (kanban t_e2364c41): the mint used to run INSIDE the tenant transaction,
    // so a workspace with no active user made it fail and rolled the mint back — this route answered
    // 400 and created nothing for every new tenant_id (measured on the live container, t_59666121).
    // A sync request is never refused because a key could not be minted; the mint runs the moment
    // the tenant commits and `personal_api_keys::sweep_missing_account_keys` repairs a miss. Only
    // for the tenant this request actually CREATED: the ON CONFLICT arm above is an existing
    // workspace and keeps whatever key it already holds.
    if created.is_some() {
        crate::personal_api_keys::mint_account_key_best_effort(&s.db, tenant_id, None, &name).await;
    }

    sqlx::query(
        "INSERT INTO portfolio_companies (id, tenant_id, name, slug, email, description) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (id) DO NOTHING"
    )
    .bind(id)
    .bind(tenant_id)
    .bind(&name)
    .bind(&slug)
    .bind(&email)
    .bind(&description)
    .execute(&s.db)
    .await?;

    Ok(Json(json!({"status": "synced", "id": id.to_string()})))
}

/// POST /api/portfolio/{id}/targets — create an integration target for a portfolio company
pub async fn create_target(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<CreateTargetRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if req.name.is_empty() || req.webhook_url.is_empty() {
        return Err(AppError::Validation(
            "Name and webhook_url are required".into(),
        ));
    }
    // S7: refuse a non-https / internal destination at the console (400), not on the first send.
    let webhook_url = crate::security::ssrf::check_url(&req.webhook_url)?.to_string();
    // `integration_targets.provider` is NOT NULL — a request without it used to reach the INSERT and
    // come back as a bare 500 "Database error". Validate it where the caller can act on it.
    let provider = req.provider.as_deref().unwrap_or("").trim().to_string();
    if provider.is_empty() {
        return Err(AppError::Validation(
            "provider is required (webhook, n8n, zapier, slack or generic)".into(),
        ));
    }
    // Seal the third-party credential at rest (CS-21 family, t_477d46c2). Nothing consumes the
    // plaintext today — the only other reads of this table are the redacted list and a COUNT(*) —
    // so a future consumer MUST decrypt with `crate::secret_box::open(tenant_id, stored)` and never
    // interpolate the column. No key submitted => the column stays NULL, as before.
    let stored_api_key = match req.api_key.as_deref().filter(|k| !k.is_empty()) {
        Some(key) => Some(crate::secret_box::seal(tenant_id, key)?),
        None => None,
    };
    let target = sqlx::query_as::<_, IntegrationTarget>(
        "INSERT INTO integration_targets (id, tenant_id, portfolio_company_id, name, provider, webhook_url, api_key, events) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *"
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(id)
    .bind(&req.name)
    .bind(&provider)
    .bind(&webhook_url)
    .bind(&stored_api_key)
    .bind(&req.events)
    .fetch_one(&s.db)
    .await?;
    Ok((StatusCode::CREATED, Json(target_json(&target))))
}

/// DELETE /api/portfolio/:id/targets/:target_id — remove a target.
///
/// The panel had only list and create, so a target with a mistyped URL could never be taken away:
/// the owner could add a wrong endpoint and live with it forever (David, 2026-11-21).
pub async fn delete_target(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((id, target_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let removed = sqlx::query(
        "DELETE FROM integration_targets WHERE id = $1 AND portfolio_company_id = $2 AND tenant_id = $3",
    )
    .bind(target_id)
    .bind(id)
    .bind(tenant_id)
    .execute(&s.db)
    .await?
    .rows_affected();
    if removed == 0 {
        return Err(AppError::NotFound("No such target on this company".into()));
    }
    Ok(Json(json!({ "deleted": true })))
}

/// POST /api/portfolio/:id/targets/:target_id/test — deliver one event NOW.
///
/// Without this the owner wires an endpoint and waits for a real sync to find out whether it works,
/// which is the same silence that made the whole panel look dead. The test says plainly whether the
/// endpoint answered, and with what status.
pub async fn test_target(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((id, target_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let exists: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM integration_targets WHERE id = $1 AND portfolio_company_id = $2 AND tenant_id = $3",
    )
    .bind(target_id)
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;
    if exists.is_none() {
        return Err(AppError::NotFound("No such target on this company".into()));
    }

    // Send through the same path a real event takes, so a passing test means the real thing works.
    let report = crate::portfolio::targets::deliver_one(
        &s.db,
        target_id,
        crate::portfolio::targets::EVENT_TEST,
        &json!({ "test": true, "note": "This is a test from the Portfolio screen. A real sync sends portfolio.synced." }),
    )
    .await?;

    Ok(Json(json!({
        "delivered": report.delivered,
        "failed": report.failed,
        "detail": if report.delivered > 0 { "The endpoint answered. Your automation will receive real events here." }
                  else { "The endpoint did not accept the test. Check the URL, and whether it needs the API key." },
    })))
}
