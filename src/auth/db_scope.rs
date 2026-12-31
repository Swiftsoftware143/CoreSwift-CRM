//! The database tenant scope of a request (ARCHITECTURE D4 / rule 7, kanban t_522c1af9).
//!
//! The app connects as `app_coreswiftcrm` — a login that owns no table and carries no
//! `BYPASSRLS` — and every tenant table is `ENABLE` + `FORCE ROW LEVEL SECURITY`. The policy reads
//! two session variables that this middleware decides, and [`crate::db::connect`]'s connection
//! hook writes them on every checkout:
//!
//!   * a customer request     → `app.tenant_id = <the caller's tenant>` — only that tenant's rows
//!   * system / platform work → `app.service = 'on'`               — cross-tenant BY DESIGN
//!   * neither                → matches NOTHING (fail closed)
//!
//! HOW THE SCOPE IS DECIDED, in order:
//!   1. An issued workspace key (`csk_…`) → its tenant. The key is resolved here in the SERVICE
//!      scope because `personal_api_keys` is itself tenant-protected, and this lookup does NOT
//!      meter or stamp the key — the handler's own `external_api::resolve_key` stays the one
//!      authority for that.
//!   2. A valid session JWT → its workspace (`aid`). An unreadable credential fails closed; the
//!      credential boundary answers 401 anyway.
//!   3. No credential → the SERVICE scope on the public routes, the internal (sibling-app) routes,
//!      the dual-credential route and every non-`/api/` path (the SSR portal and booking pages).
//!      Everything else fails CLOSED: the boundary answers 401 and a request that somehow reached
//!      a handler would read nothing.
//!
//! The platform-admin console is NOT decided here: its router enters the service scope itself,
//! INSIDE its own admin gate (`src/admin_actions/mod.rs`), so a non-admin can never be widened by
//! a path prefix.

use axum::{
    extract::{Request, State},
    http::header,
    middleware::Next,
    response::Response,
};
use uuid::Uuid;

use crate::auth::route_policy;
use crate::tenant_context::{self, Scope};
use crate::AppState;

fn bearer(req: &Request) -> Option<&str> {
    req.headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

fn is_api_path(path: &str) -> bool {
    path.starts_with("/api/")
}

/// Decide the request's database scope and run the request under it. Mounted outermost, so every
/// inner router layer and handler inherits it.
pub async fn db_scope_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();

    if let Some(token) = bearer(&req) {
        // An issued workspace key: tenant-scoped, resolved without metering. The lookup itself
        // runs in the SERVICE scope because `personal_api_keys` is tenant-protected too — nothing
        // is visible before a scope is chosen, so the scope cannot be chosen by a scoped query.
        if token.starts_with("csk_") {
            let found =
                tenant_context::service(crate::external_api::peek_key_tenant(&state, token)).await;
            return match found {
                Some(tenant) => tenant_context::scope(Some(tenant), next.run(req)).await,
                None => tenant_context::run(Scope::Deny, next.run(req)).await,
            };
        }

        // CARD 21: the calendar add-on's own account key (`cswk_...`). Its tenant comes from
        // `cal_api_keys` (stored only as a SHA-256 hash) in the service scope, because the add-on's
        // own tables carry no row-level security. The crate's door still does the full check
        // (revoked, scope, rate limit) — this only decides whose rows the request may see.
        if token.starts_with("cswk_") {
            let found =
                tenant_context::service(crate::calendar_options::peek_key_tenant(&state, token))
                    .await;
            return match found {
                Some(tenant) => tenant_context::scope(Some(tenant), next.run(req)).await,
                None => tenant_context::run(Scope::Deny, next.run(req)).await,
            };
        }

        // A session JWT: the workspace its `aid` claim names. Only a three-segment token is even
        // tried — an opaque credential would otherwise log a verification warning per request.
        // Signature/expiry only; the auth middleware still performs the full session checks
        // (blacklist, live workspace, user).
        if token.matches('.').count() == 2 {
            if let Ok(claims) =
                crate::auth::middleware::verify_token(token, &state.config.jwt_secret)
            {
                let tenant = Uuid::parse_str(claims.aid.trim()).ok();
                if tenant.is_none() {
                    tracing::warn!(
                        workspace = %claims.aid,
                        path = %path,
                        "session carries no usable account id — running fail-closed"
                    );
                }
                return tenant_context::scope(tenant, next.run(req)).await;
            }
        }

        // An unreadable credential on a PROTECTED route fails closed; the boundary answers 401
        // anyway. On a PUBLIC route it must not change the answer: the same request with NO
        // header runs in the SERVICE scope (below), so a browser holding a stale/expired token —
        // an everyday state after a session expires — would otherwise get the fail-closed scope.
        // Measured live 2026-12-10: POST /api/v1/auth/register with a garbage Bearer header read
        // zero rows for the duplicate-email pre-check and then answered 500 "Database error"
        // (`new row violates row-level security policy for table "tenants"`) instead of the
        // plain-English "you already have an account" refusal. Scope is decided by the PATH and
        // its route policy, never by whether the caller happened to send a broken credential.
        if !is_api_path(&path)
            || route_policy::is_public_route(&path)
            || route_policy::is_internal_route(&path)
            || route_policy::is_dual_credential_route(&path)
        {
            return tenant_context::service(next.run(req)).await;
        }

        return tenant_context::run(Scope::Deny, next.run(req)).await;
    }

    // No credential. The public and internal surfaces are how a caller BECOMES authenticated
    // (login, signup, reset, provider webhooks, capture forms, the unsubscribe link), the MCP door
    // resolves its own credential, and the non-`/api/` paths are the SSR portal/booking pages —
    // all cross-tenant by design.
    if !is_api_path(&path)
        || route_policy::is_public_route(&path)
        || route_policy::is_internal_route(&path)
        || route_policy::is_dual_credential_route(&path)
    {
        return tenant_context::service(next.run(req)).await;
    }

    tenant_context::run(Scope::Deny, next.run(req)).await
}

/// The platform-admin console's rows are cross-tenant BY DESIGN, and the gate that decides who may
/// see them (`require_platform_admin_middleware`) runs BEFORE this layer — so being reached at all
/// is the authority. Mounted innermost on the protected admin router only.
pub async fn admin_service_scope(req: Request, next: Next) -> Response {
    tenant_context::service(next.run(req)).await
}
