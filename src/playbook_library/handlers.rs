//! HTTP arms for the playbook library (kanban t_0a9c4d69, Card 18). Every arm is scoped to the
//! workspace on the credential; only a platform admin may name another account ("Install into").

use std::collections::HashMap;

use axum::{
    extract::{Path, Query, State},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::auth::platform_admin;
use crate::errors::{ApiResult, AppError};

use super::service::{self, Answers, CatalogFilter, InstallCtx};

fn tenant_of(c: &Claims) -> ApiResult<Uuid> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn actor_of(c: &Claims) -> Option<Uuid> {
    Uuid::parse_str(&c.sub).ok()
}

#[derive(Debug, Deserialize, Default)]
pub struct IntoBody {
    /// Another account's id — platform admin only.
    #[serde(default)]
    pub into: Option<String>,
    /// Accepted only to be refused: the answers come from the account's saved details, never the body.
    #[serde(default)]
    pub answers: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct ConfirmBody {
    #[serde(default, alias = "confirmed_by")]
    pub who: Option<String>,
    #[serde(default, alias = "name")]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TierBody {
    pub min_plan_rank: Option<i32>,
}

/// Where an install lands: this account, or (platform admin only) a named account.
async fn resolve_target(
    s: &crate::AppState,
    c: &Claims,
    tenant: Uuid,
    into: &Option<String>,
) -> ApiResult<(Uuid, bool)> {
    let Some(raw) = into.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok((tenant, false));
    };
    let target = Uuid::parse_str(raw)
        .map_err(|_| AppError::Validation("Choose an account from the list.".into()))?;
    if target == tenant {
        return Ok((tenant, false));
    }
    platform_admin::require_platform_admin(&s.db, &c.sub).await?;
    let name: Option<String> =
        sqlx::query_scalar("SELECT name FROM tenants WHERE id = $1 AND is_active IS NOT FALSE")
            .bind(target)
            .fetch_optional(&s.db)
            .await?;
    if name.is_none() {
        return Err(AppError::NotFound("no account with that id".into()));
    }
    Ok((target, true))
}

async fn install_one(
    s: &crate::AppState,
    c: &Claims,
    code: &str,
    body: IntoBody,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(c)?;
    if body.answers.is_some() {
        return Err(AppError::Validation(
            "Answers come from the account's saved details (PUT /api/playbook-library/answers) — they cannot be passed with an install.".into(),
        ));
    }
    let (target, by_admin) = resolve_target(s, c, tenant, &body.into).await?;
    let source = if by_admin { "admin" } else { "own" };
    let ctx = InstallCtx {
        tenant: target,
        actor: actor_of(c),
        source,
        placed_by_admin: by_admin,
        pack_code: None,
    };
    let db = s.db.clone();
    let outcome = crate::tenant_context::scope(Some(target), async move {
        service::install_playbook(&db, &ctx, code).await
    })
    .await?;
    let mut out = outcome.to_json();
    out["into_account_id"] = json!(target);
    out["into_own_account"] = json!(target == tenant);
    out["added_by_admin"] = json!(by_admin);
    Ok(Json(out))
}

/// `GET .../sending` — this account's sending switch and daily enrolment cap.
pub async fn get_sending(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let st = service::sending_setting(&s.db, tenant).await?;
    Ok(Json(json!({
        "sending_on": st.sending_on,
        "daily_enroll_cap": st.daily_enroll_cap,
        "updated_at": st.updated_at,
    })))
}

#[derive(Debug, Deserialize)]
pub struct SendingBody {
    pub on: bool,
    #[serde(default)]
    pub daily_enroll_cap: Option<i32>,
}

/// `PUT .../sending` — turn customer sending ON/OFF for this account (default OFF) and set the
/// editable daily enrolment cap (25 by default).
pub async fn put_sending(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<SendingBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(
        service::set_sending(&s.db, tenant, actor_of(&c), b.on, b.daily_enroll_cap).await?,
    ))
}

/// `GET /catalog` — the library this account sees.
pub async fn catalog(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let filter = CatalogFilter {
        category: q.get("category").cloned(),
        industry: q.get("industry").cloned(),
        goal: q.get("goal").cloned(),
        q: q.get("q").cloned(),
    };
    Ok(Json(service::catalog_view(&s.db, tenant, &filter).await?))
}

/// `GET /packs` — the packs this account may install.
pub async fn packs(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let v = service::catalog_view(
        &s.db,
        tenant,
        &CatalogFilter {
            category: None,
            industry: None,
            goal: None,
            q: None,
        },
    )
    .await?;
    Ok(Json(json!({"packs": v["packs"], "totals": v["totals"]})))
}

/// `GET /packs/:code` — one pack and what installing it adds.
pub async fn pack_detail(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(service::pack_detail(&s.db, tenant, &code).await?))
}

/// `POST /packs/:code/install` — install every playbook the pack names, once.
pub async fn install_pack(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
    Json(body): Json<IntoBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    if body.answers.is_some() {
        return Err(AppError::Validation(
            "Answers come from the account's saved details — they cannot be passed with an install.".into(),
        ));
    }
    let (target, by_admin) = resolve_target(&s, &c, tenant, &body.into).await?;
    let ctx = InstallCtx {
        tenant: target,
        actor: actor_of(&c),
        source: if by_admin { "admin" } else { "own" },
        placed_by_admin: by_admin,
        pack_code: None,
    };
    let db = s.db.clone();
    let out = crate::tenant_context::scope(Some(target), async move {
        service::install_pack(&db, &ctx, &code).await
    })
    .await?;
    let mut out = out;
    out["into_account_id"] = json!(target);
    out["into_own_account"] = json!(target == tenant);
    out["added_by_admin"] = json!(by_admin);
    Ok(Json(out))
}

/// `GET /playbooks/:code` — one playbook with its messages filled from this account's answers.
pub async fn playbook_detail(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(service::playbook_detail(&s.db, tenant, &code).await?))
}

/// `POST /playbooks/:code/install` — install one playbook as drafts.
pub async fn install_playbook(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
    Json(body): Json<IntoBody>,
) -> ApiResult<Json<Value>> {
    install_one(&s, &c, &code, body).await
}

/// `POST /playbooks/:code/turn-on` — the ONLY door that can make an installed playbook send.
pub async fn turn_on(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(service::turn_on(&s.db, tenant, &code).await?))
}

/// `POST /playbooks/:code/turn-off` — back to draft.
pub async fn turn_off(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(service::turn_off(&s.db, tenant, &code).await?))
}

/// `POST /playbooks/:code/confirm-check` — record who confirmed the Check-first note and when.
pub async fn confirm_check(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
    Json(body): Json<ConfirmBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let who = body.who.or(body.name).unwrap_or_default();
    Ok(Json(
        service::confirm_check(&s.db, tenant, &code, &who).await?,
    ))
}

/// `PUT /playbooks/:code/tier` — the admin-editable tier map (platform admin only).
pub async fn set_tier(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
    Json(body): Json<TierBody>,
) -> ApiResult<Json<Value>> {
    platform_admin::require_platform_admin(&s.db, &c.sub).await?;
    let rank = body.min_plan_rank.ok_or_else(|| {
        AppError::Validation(
            "Give the plan tier: 0 (every plan) to 3 (Enterprise and Agency).".into(),
        )
    })?;
    let row = service::set_playbook_tier(&s.db, &code, rank, actor_of(&c)).await?;
    Ok(Json(json!({
        "code": row.code,
        "name": row.name,
        "min_plan_rank": row.min_plan_rank,
    })))
}

/// `GET /answers` — the account's saved answers.
pub async fn get_answers(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let a = service::load_answers(&s.db, tenant).await?;
    Ok(Json(json!({
        "answers": a,
        "missing": service::missing_answer_labels(&a),
        "fields": service::ANSWER_FIELDS,
        "note": "These four answers are filled into every message the library installs for this account.",
    })))
}

/// `PUT /answers` — save the account's answers once; every install reuses them.
pub async fn put_answers(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(input): Json<Answers>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let a = service::save_answers(&s.db, tenant, actor_of(&c), input).await?;
    Ok(Json(json!({
        "answers": a,
        "missing": service::missing_answer_labels(&a),
        "saved": true,
    })))
}

/// `GET /updates` — installed playbooks whose shared definition is newer.
pub async fn updates(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(service::updates(&s.db, tenant).await?))
}

/// `POST /updates/:code/accept` — accept the newer wording; the account's own edits are kept.
pub async fn accept_update(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(service::accept_update(&s.db, tenant, &code).await?))
}

/// `GET /report` — this account's own results (Professional and up).
pub async fn report(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    Ok(Json(service::report(&s.db, tenant).await?))
}

/// `GET /gates` — the release gates and who confirmed them.
pub async fn gates(
    State(s): State<crate::AppState>,
    Extension(_c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let rows = service::gates(&s.db).await?;
    Ok(Json(json!({"gates": rows})))
}

/// `POST /gates/:gate/confirm` — record the owner's confirmation of a release gate.
pub async fn confirm_gate(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(gate): Path<String>,
    Json(body): Json<ConfirmBody>,
) -> ApiResult<Json<Value>> {
    platform_admin::require_platform_admin(&s.db, &c.sub).await?;
    let who = body.who.or(body.name).unwrap_or_default();
    let row = service::confirm_gate(&s.db, &gate, &who).await?;
    Ok(Json(json!(row)))
}

/// `GET /accounts` — the accounts an admin can install into ("Install into" picker).
pub async fn accounts(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    platform_admin::require_platform_admin(&s.db, &c.sub).await?;
    Ok(Json(service::account_options(&s.db).await?))
}
