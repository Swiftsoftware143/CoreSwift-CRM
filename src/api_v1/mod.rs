//! The `/api/v1` product surface (kanban t_21b29b36, David 2026-12-08).
//!
//! *"they definitely got to be wired to the API and MCP so I can have the CEOs do it for the other
//! accounts. As well as the front end UI."*
//!
//! Why a second prefix instead of widening `/api/tags`: the console's routes take a SESSION only, and
//! the credential boundary refuses an issued `csk_` key on every session door (403, on purpose — a
//! key must never reach a key-reveal or an account-closure arm). So the capability a CEO needs is
//! mounted here under the fleet-standard `/api/v1` prefix, on the SAME handlers the console calls:
//! [`crate::tags::routes`] and [`crate::analytics::routes`] carry no credential layer, and this
//! module supplies the one middleware that accepts EITHER a workspace's issued key or a console
//! session. One code path, two doors — a key can never reach a capability the console lacks, and a
//! console call can never behave differently from the identical API call.
//!
//! Scoping is the key's: the workspace comes from `external_api::resolve_key` (hash → live
//! `personal_api_keys` row → live workspace), never from the request body or a path. A key for
//! workspace A cannot name workspace B's rows because no route here takes a workspace argument at
//! all. The boundary's role gate still applies: a `read_only` key is refused every write arm, and a
//! `read_write_no_delete` key is refused every delete, at one place both doors share.

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Router,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

/// Everything the product exposes under `/api/v1`: the tag vocabulary, assignment to a contact, and
/// the analytics views that say what the vocabulary and automations did.
pub fn router(state: AppState) -> Router<AppState> {
    let guarded = Router::new()
        .nest("/tags", crate::tags::routes())
        .nest("/analytics", crate::analytics::routes())
        // THE DAILY CALL LIST (kanban t_60fb3c21): today's call list and the results after a call.
        .nest("/call-list", crate::call_list::routes())
        // "MARK JOB DONE" and REFERRALS (kanban t_7b2f3629): the same handlers the console screens
        // call, reachable with a workspace's issued key.
        .nest("/job-done", crate::job_done::routes())
        .nest("/referrals", crate::referrals::routes())
        // INDUSTRY PACKS (kanban t_57952d51): the same preview/load handlers the console screen calls.
        .nest("/industry-packs", crate::industry_packs::routes())
        // AI NEXT STEP (kanban t_b1f2de71): the contact record's "Next step" box, over a key.
        .nest("/next-steps", crate::next_step::routes())
        // MONEY LEFT ON THE TABLE (kanban t_8b1f5c98): the report and its "Create follow-up" draft.
        .nest("/money-left", crate::money_left::routes())
        // WIN-BACK BUILDER AND REPORT (kanban t_8b82d1c2, Card 9): the four-step setup (creates a
        // NORMAL automation in draft), the preview count and the report — over a key or a session.
        .nest("/win-back", crate::win_back::routes())
        // MESSAGE CAP (kanban t_3381e438): the settings, the waiting list, one contact's usage and
        // the report door a fleet app posts its marketing texts to. A read_only key reads; every
        // write (PUT settings, POST report) is refused it by the one role gate.
        .nest("/message-cap", crate::message_cap::routes())
        // QUOTES (kanban t_6adfc57b, Card 4): the quote book over an issued workspace key or a
        // session. Read-only keys may read; every write is refused them by the one role gate.
        .nest("/quotes", crate::quotes::routes())
        // MILESTONE PLAYBOOKS (audit gap 12.8): the same handlers the console screen calls, plus the
        // door other apps post orders, usage, sign-ins and contract dates to.
        .nest("/milestones", crate::milestones::routes())
        // PRODUCT CATALOGUE (kanban t_f7f2e9da, Card 13): the gallery, groups, prices, variants,
        // images, payment links per price, item report and group revenue — the same handlers the
        // console calls. Read-only keys read; every write is refused them by the one role gate.
        .nest("/products", crate::products::routes())
        // INVOICES AND PAYMENTS (kanban t_b921e0e6, Card 6): the same handlers the console screen
        // calls. Read-only keys may read; every write is refused them by the one role gate.
        .nest("/invoices", crate::invoices::routes())
        // SUBSCRIPTIONS AND RENEWAL REMINDERS (kanban t_80381fca, Card 15): the same handlers the
        // console screen calls. Read-only keys may read; every write is refused them by the one
        // role gate.
        .nest("/subscriptions", crate::subscriptions::routes())
        // SPONSORSHIP RECORDS AND REBOOKING (kanban t_a3ccbad0, Card 16): the same handlers the
        // console screen calls. Read-only keys may read; every write is refused them by the one
        // role gate.
        .nest("/sponsorships", crate::sponsorships::routes())
        // GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17): the same handlers the console screen
        // calls. Read-only keys may read; every write is refused them by the one role gate.
        .nest("/bids", crate::bids::routes())
        // THE DISPATCH ARM (kanban t_e5e36ed6): the job doors the directory writes a booking
        // into — `/api/v1/jobs`, `/api/v1/jobs/:id`, `/api/v1/contractors` and the movement
        // steps. Merged at the /api/v1 root because the agreed paths carry no extra segment;
        // the one credential middleware above covers them, so the workspace is the key's.
        .merge(crate::dispatch::routes())
        // THE DISPATCH SWITCH: whether dispatch is on for this account and the acceptance
        // deadline. On `/dispatch/settings` so an agent cannot mistake it for account settings.
        // The per-calendar pricing mode + calculator preview ride the same door.
        .nest(
            "/dispatch",
            crate::dispatch::settings_router().merge(crate::dispatch::pricing_router()),
        )
        .nest(
            "/esign",
            crate::esign::routes().layer(axum::extract::DefaultBodyLimit::max(10 * 1024 * 1024)),
        )
        .nest("/templates", crate::templates::handlers::routes())
        .nest("/playbooks", crate::playbooks::routes())
        // THE PLAYBOOK LIBRARY v5 (kanban t_0a9c4d69, Card 18): the same handlers the console
        // screen calls. Read-only keys read; every write is refused them by the one role gate.
        .nest("/playbook-library", crate::playbook_library::routes())
        .nest("/sequence-events", crate::sequence_events::routes())
        .merge(contacts_router())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            key_or_session,
        ));
    guarded
}

/// `POST/DELETE /api/v1/contacts/:id/tags` — the two arms that name a person rather than an
/// assignment id, because that is how an agent thinks: "put `Source: Google` on contact 123".
fn contacts_router() -> Router<AppState> {
    Router::new()
        .route(
            "/contacts/:id/tags",
            axum::routing::post(assign_named).delete(remove_named),
        )
        .route(
            "/contacts/:id/tags/:tag_id",
            axum::routing::delete(remove_by_id),
        )
}

fn bearer(req: &Request) -> Option<String> {
    req.headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// The tenant comes from the credential — a key resolves through the one metered resolver, a session
/// through the one session verifier. Both end in the same `Claims` shape, so every handler behind
/// this middleware is the console's own handler, unmodified.
async fn key_or_session(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let token = bearer(&req).ok_or(AppError::Unauthorized)?;
    let claims = if token.starts_with("csk_") {
        let (tenant, key_id) = crate::external_api::resolve_key(&state, req.headers()).await?;
        let (user_id, role): (Option<Uuid>, String) = sqlx::query_as(
            "SELECT user_id, api_role FROM personal_api_keys WHERE id = $1 AND is_active = true",
        )
        .bind(key_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::Unauthorized)?;
        let now = chrono::Utc::now().timestamp() as usize;
        Claims {
            sub: user_id.unwrap_or(key_id).to_string(),
            aid: tenant.to_string(),
            role,
            wsid: None,
            exp: now + 120,
            iat: now,
            aud: Some("coreswift-api".into()),
            iss: Some("coreswift".into()),
            scope: None,
        }
    } else {
        crate::tenant_context::service(crate::auth::middleware::authenticate_bearer(&state, &token))
            .await?
    };
    let tenant = Uuid::parse_str(&claims.aid).ok();
    req.extensions_mut().insert(claims);
    Ok(crate::tenant_context::scope(tenant, next.run(req)).await)
}

#[derive(Debug, Deserialize)]
pub struct TagRefBody {
    pub tag_id: Option<String>,
    pub name: Option<String>,
}

/// Resolve `{tag_id | name}` to a tag of THIS workspace. A name the workspace does not have yet is
/// created: the product's own convention at every capture door (`tags::apply_or_create_by_name`) is
/// that naming a tag creates it, and a CEO that has not pre-created "Source: Referral" should not
/// have the assignment silently dropped.
async fn resolve_tag(state: &AppState, tenant: Uuid, body: &TagRefBody) -> Result<Uuid, AppError> {
    if let Some(raw) = body.tag_id.as_deref().filter(|v| !v.trim().is_empty()) {
        let id = Uuid::parse_str(raw.trim())
            .map_err(|_| AppError::Validation("tag_id must be the id the API returns".into()))?;
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM tags WHERE id=$1 AND tenant_id=$2")
                .bind(id)
                .bind(tenant)
                .fetch_optional(&state.db)
                .await?;
        return found.ok_or_else(|| AppError::NotFound(format!("tag {id} not found")));
    }
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::Validation("send tag_id or name".into()))?;
    let name = crate::tags::canonical_name(name);
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tags WHERE tenant_id=$1 AND lower(name)=lower($2) LIMIT 1",
    )
    .bind(tenant)
    .bind(&name)
    .fetch_optional(&state.db)
    .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let created: Uuid = sqlx::query_scalar(
        "INSERT INTO tags (id, tenant_id, name) VALUES ($1, $2, $3)
         ON CONFLICT (tenant_id, name) DO UPDATE SET name = tags.name
         RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(&name)
    .fetch_one(&state.db)
    .await?;
    Ok(created)
}

/// The contact must belong to this workspace, or the caller is refused (a foreign id is a 404 — the
/// same answer a missing one gets, so a key cannot probe another workspace's ids).
async fn owned_contact(state: &AppState, tenant: Uuid, contact_id: Uuid) -> Result<(), AppError> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM contacts WHERE id=$1 AND tenant_id=$2")
            .bind(contact_id)
            .bind(tenant)
            .fetch_optional(&state.db)
            .await?;
    found
        .map(|_| ())
        .ok_or_else(|| AppError::NotFound(format!("contact {contact_id} not found")))
}

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// `POST /api/v1/contacts/:id/tags` — idempotent: the same call twice is one assignment and the same
/// assignment id.
async fn assign_named(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
    Json(body): Json<TagRefBody>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&c)?;
    owned_contact(&s, tenant, contact_id).await?;
    let tag_id = resolve_tag(&s, tenant, &body).await?;
    crate::tags::apply_by_name(
        &s.db,
        tenant,
        "contact",
        contact_id,
        &sqlx::query_scalar::<_, String>("SELECT name FROM tags WHERE id=$1 AND tenant_id=$2")
            .bind(tag_id)
            .bind(tenant)
            .fetch_one(&s.db)
            .await?,
        Some(Uuid::parse_str(&c.sub).unwrap_or(tag_id)),
    )
    .await?;
    // Answer the assignment row, not a bare "ok": an agent needs the id to remove it later, and the
    // console's contact card reads the same table.
    let assignment: (Uuid, Uuid) = sqlx::query_as(
        "SELECT id, tag_id FROM tag_assignments
          WHERE tag_id=$1 AND entity_type='contact' AND entity_id=$2 AND tenant_id=$3",
    )
    .bind(tag_id)
    .bind(contact_id)
    .bind(tenant)
    .fetch_one(&s.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": assignment.0,
            "tag_id": assignment.1,
            "contact_id": contact_id,
            "entity_type": "contact",
            "entity_id": contact_id,
        })),
    ))
}

/// `DELETE /api/v1/contacts/:id/tags` with `{tag_id | name}` in the body, and
/// `DELETE /api/v1/contacts/:id/tags/:tag_id` — both remove the one assignment, idempotently.
async fn remove_named(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
    Json(body): Json<TagRefBody>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&c)?;
    owned_contact(&s, tenant, contact_id).await?;
    let tag_id = resolve_known_tag(&s, tenant, &body).await?;
    remove_assignment(&s, tenant, contact_id, tag_id).await
}

async fn remove_by_id(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((contact_id, tag_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&c)?;
    owned_contact(&s, tenant, contact_id).await?;
    let known: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tags WHERE id=$1 AND tenant_id=$2")
            .bind(tag_id)
            .bind(tenant)
            .fetch_optional(&s.db)
            .await?;
    let tag_id = known.ok_or_else(|| AppError::NotFound(format!("tag {tag_id} not found")))?;
    remove_assignment(&s, tenant, contact_id, tag_id).await
}

/// A REMOVE never mints a tag: naming one this workspace does not have removes nothing, and the
/// caller is told so (404) instead of being answered a confident "removed".
async fn resolve_known_tag(
    state: &AppState,
    tenant: Uuid,
    body: &TagRefBody,
) -> Result<Uuid, AppError> {
    if body.tag_id.is_some() {
        return resolve_tag(state, tenant, body).await;
    }
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::Validation("send tag_id or name".into()))?;
    let name = crate::tags::canonical_name(name);
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM tags WHERE tenant_id=$1 AND lower(name)=lower($2) LIMIT 1",
    )
    .bind(tenant)
    .bind(&name)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("tag \"{name}\" not found")))
}

async fn remove_assignment(
    state: &AppState,
    tenant: Uuid,
    contact_id: Uuid,
    tag_id: Uuid,
) -> ApiResult<impl IntoResponse> {
    let result = sqlx::query(
        "DELETE FROM tag_assignments
          WHERE tag_id=$1 AND entity_type='contact' AND entity_id=$2 AND tenant_id=$3",
    )
    .bind(tag_id)
    .bind(contact_id)
    .bind(tenant)
    .execute(&state.db)
    .await?;
    Ok(Json(json!({
        "removed": result.rows_affected() > 0,
        "tag_id": tag_id,
        "contact_id": contact_id,
    })))
}
