use super::models::*;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;

/// The workspaces this caller may switch between.
///
/// A TEST workspace is not one of them (2026-12-04). `GET /api/admin/tenants` already leaves
/// `tenants.probe_harness IS NOT NULL` rows out of the operator's default view, because a fixture
/// that proves the console paints is the NEWEST tenant row and opened the tenants screen as the
/// first "customer" (measured 2026-11-30). This door — the account switcher every signed-in console
/// reads — carried no such filter, so the same fixture (`verify-fixture-<nonce>`) still appeared in
/// the switcher and in any client built on this list: a workspace nobody can sign in to, offered to
/// the operator as an account. One policy, both doors: probe rows are reported only when the caller
/// asks for them (`?include_probe=1`), which keeps the sweep tooling able to see them.
pub async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let include_probe = matches!(
        q.get("include_probe").map(String::as_str),
        Some("1") | Some("true")
    );
    let accounts = if c.role == "agency_admin" {
        sqlx::query_as::<_, Account>(
            "SELECT * FROM tenants WHERE is_active=true AND ($1::bool OR probe_harness IS NULL) ORDER BY name",
        )
        .bind(include_probe)
        .fetch_all(&s.db)
        .await?
    } else {
        sqlx::query_as::<_, Account>("SELECT * FROM tenants WHERE id=$1 AND is_active=true")
            .bind(aid)
            .fetch_all(&s.db)
            .await?
    };
    Ok(Json(json!({"accounts": accounts})))
}

pub async fn create(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateAccountRequest>,
) -> ApiResult<impl IntoResponse> {
    if c.role != "agency_admin" {
        return Err(AppError::Forbidden);
    }
    if r.name.is_empty() || r.slug.is_empty() {
        return Err(AppError::Validation("Name and slug required".to_string()));
    }
    // The ADDRESS, through the same predicate signup uses (2026-12-09): an agency admin minting a
    // sub-account is minting a workspace whose host is `<slug>.coreswiftcrm.com`, so a reserved or
    // unroutable label here produced a client workspace with no working address.
    let slug = crate::security::tenant_address::checked(&r.slug).map_err(AppError::Validation)?;
    // The mint and its plan row commit TOGETHER (kanban t_6f225dd4). A sub-account that landed with
    // no `tenant_plans` row resolved through `module_registry::resolve`'s `no_plan` arm — every
    // registered module granted and NO numeric ceiling — so an agency admin could mint workspaces
    // that escaped every allowance. It now gets the same platform default a signup gets.
    let mut tx = s.db.begin().await?;
    let account = sqlx::query_as::<_, Account>("INSERT INTO tenants(id,name,slug,logo_url,primary_color,accent_color,custom_domain) VALUES($1,$2,$3,$4,$5,$6,$7) RETURNING *")
        .bind(Uuid::new_v4()).bind(&r.name).bind(&slug).bind(&r.logo_url).bind(&r.primary_color).bind(&r.accent_color).bind(&r.custom_domain)
        .fetch_one(&mut *tx).await.map_err(|e| { if let sqlx::Error::Database(ref d) = e { if d.constraint() == Some("tenants_slug_key") { return AppError::Duplicate(format!("Slug '{}' exists", r.slug)); } } AppError::Database(e) })?;
    crate::billing::seat_default_plan(&mut tx, account.id).await?;
    // The account's own key, in the SAME transaction (plan §6 rule 5, kanban t_a68c7658): a
    // sub-account minted here is a real workspace an operator will hand to a client, so it must
    // never land keyless. No user is created on this door, so the key is attributed to the
    // workspace itself (`user_id` NULL is the shape this table already allows).
    crate::personal_api_keys::mint_account_key(&mut tx, account.id, None, &account.name).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!(account))))
}

pub async fn get(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if c.role != "agency_admin" && aid != id {
        return Err(AppError::Forbidden);
    }
    Ok(Json(json!(sqlx::query_as::<_, Account>(
        "SELECT * FROM tenants WHERE id=$1"
    )
    .bind(id)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound(format!(
        "Account {id} not found"
    )))?)))
}

pub async fn update(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateAccountRequest>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if c.role != "agency_admin" && aid != id {
        return Err(AppError::Forbidden);
    }
    // A RENAME is an address change (2026-12-09): the same predicate, so a workspace can never be
    // moved onto a platform host or a label the edge cannot route.
    let slug = match r.slug.as_deref() {
        Some(raw) => {
            Some(crate::security::tenant_address::checked(raw).map_err(AppError::Validation)?)
        }
        None => None,
    };
    Ok(Json(json!(sqlx::query_as::<_, Account>("UPDATE tenants SET name=COALESCE($1,name), slug=COALESCE($2,slug), logo_url=COALESCE($3,logo_url), primary_color=COALESCE($4,primary_color), accent_color=COALESCE($5,accent_color), custom_domain=COALESCE($6,custom_domain), is_active=COALESCE($7,is_active), updated_at=NOW() WHERE id=$8 RETURNING *")
        .bind(&r.name).bind(&slug).bind(&r.logo_url).bind(&r.primary_color).bind(&r.accent_color).bind(&r.custom_domain).bind(r.is_active).bind(id).fetch_optional(&s.db).await?.ok_or(AppError::NotFound(format!("Account {id} not found")))?)))
}

pub async fn delete(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    if c.role != "agency_admin" {
        return Err(AppError::Forbidden);
    }
    // The workspace you are signed in as is a lockout, not a cleanup (kanban t_c88f907f).
    let aid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if aid == id {
        return Err(AppError::Conflict(
            "refusing to delete the workspace you are signed in as".to_string(),
        ));
    }
    // ONE writer for workspace destruction (`tenant_purge`): the same statement the fleet door
    // uses, with the same portfolio guard. The console keeps its own semantics — it is the
    // operator's deliberate path, so it may still delete a workspace that has real users — and
    // the response now reports what went with the workspace instead of a bare `{"message":…}`.
    let report = crate::tenant_purge::delete_tenant(
        &s.db,
        id,
        crate::tenant_purge::Door::AdminConsole,
        None,
    )
    .await?;
    Ok(Json(report.to_json()))
}

pub async fn get_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if c.role != "agency_admin" && aid != id {
        return Err(AppError::Forbidden);
    }
    let settings = sqlx::query_scalar::<_, Option<serde_json::Value>>(
        "SELECT settings FROM tenants WHERE id=$1",
    )
    .bind(id)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound(format!("Account {id} not found")))?;
    Ok(Json(
        json!({"settings": settings.unwrap_or(serde_json::Value::Object(Default::default()))}),
    ))
}

pub async fn update_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(settings): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if c.role != "agency_admin" && aid != id {
        return Err(AppError::Forbidden);
    }
    // BRANDING IS NOT PART OF THE SETTINGS DOCUMENT ANY MORE (David, 2026-11-30): it has ONE store
    // — the `tenants` columns — and ONE writer, `PUT /api/account/branding`. A panel that still
    // posts `email_branding` would recreate the second writable copy this work deleted, so it is
    // refused in words instead of being silently dropped.
    if settings
        .get(crate::branding::SETTINGS_KEY)
        .filter(|v| !v.is_null())
        .is_some()
    {
        return Err(AppError::BadRequest(
            "Branding is now on its own screen (Settings -> Branding) and saves to one record. \
             Save it there; this request must not carry an email_branding object."
                .into(),
        ));
    }
    let r = sqlx::query("UPDATE tenants SET settings=$1, updated_at=NOW() WHERE id=$2")
        .bind(&settings)
        .bind(id)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Account {id} not found")));
    }
    Ok(Json(
        json!({"message":"Settings updated","settings": settings}),
    ))
}
