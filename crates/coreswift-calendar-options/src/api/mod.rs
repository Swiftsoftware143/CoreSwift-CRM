//! Axum routes. Four groups, so CoreSwift can mount each behind the right middleware:
//!
//! - `owner_router`  — signed-in account owners (CoreSwift's auth middleware must insert
//!   `Extension<AuthContext>`): options, staff, services, dispatch, API keys, webhooks, feeds.
//! - `widget_router` — the public booking page and embed (no sign-in).
//! - `public_api_router` — `/v1/...` for a customer's own app, with an account API key.
//! - `feed_router`   — `/ical/{token}` calendar feeds.
//! - `mcp_router`    — `/mcp`, an MCP server so agents can book, with account API keys.
//!
//! `router` merges all four.

use std::sync::Arc;

use axum::{Extension, Router, http::HeaderMap};

use crate::engine::Engine;
use crate::error::{CalError, Result};
use crate::host::{Access, AuthContext};
use crate::keys::sha256_hex;
use crate::model::{ApiKey, Scope};

pub mod mcp;
pub mod owner;
pub mod public;

pub type AppState = Arc<Engine>;

pub fn router(engine: Arc<Engine>) -> Router {
    owner_router(engine.clone())
        .merge(widget_router(engine.clone()))
        .merge(public_api_router(engine.clone()))
        .merge(feed_router(engine.clone()))
        .merge(mcp_router(engine))
}

/// `/mcp`: MCP server (streamable HTTP) for agents, with account API keys.
pub fn mcp_router(engine: Arc<Engine>) -> Router {
    mcp::routes().with_state(engine)
}

pub fn owner_router(engine: Arc<Engine>) -> Router {
    owner::routes().with_state(engine)
}
pub fn widget_router(engine: Arc<Engine>) -> Router {
    public::widget_routes().with_state(engine)
}
pub fn public_api_router(engine: Arc<Engine>) -> Router {
    public::api_routes().with_state(engine)
}
pub fn feed_router(engine: Arc<Engine>) -> Router {
    public::feed_routes().with_state(engine)
}

/// Signed-in owner, allowed by CoreSwift to manage this calendar (or the account when None).
pub(crate) async fn owner_ctx(
    e: &Engine,
    ctx: Option<Extension<AuthContext>>,
    calendar_id: Option<&str>,
) -> Result<AuthContext> {
    let ctx = ctx.map(|Extension(c)| c).ok_or(CalError::Unauthorized)?;
    e.host
        .authorize(Some(&ctx), calendar_id, Access::Manage)
        .await?;
    if let Some(id) = calendar_id {
        let cal = e.calendar(id).await?;
        if cal.tenant_id != ctx.tenant_id {
            return Err(CalError::not_found("calendar not found"));
        }
    }
    Ok(ctx)
}

/// Account API key from `Authorization: Bearer cswk_...` or `X-Api-Key: cswk_...`.
pub(crate) async fn api_key(e: &Engine, headers: &HeaderMap, scope: Scope) -> Result<ApiKey> {
    if !e.features.public_api {
        return Err(CalError::FeatureOff("public API"));
    }
    api_key_scoped(e, headers, Some(scope)).await
}

/// Key check shared by /v1 and MCP. `scope` None = any valid key (MCP checks scope per tool).
pub(crate) async fn api_key_scoped(
    e: &Engine,
    headers: &HeaderMap,
    scope: Option<Scope>,
) -> Result<ApiKey> {
    if !e.features.api_keys {
        return Err(CalError::FeatureOff("API keys"));
    }
    let raw = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .or_else(|| headers.get("x-api-key").and_then(|v| v.to_str().ok()))
        .map(str::trim)
        .filter(|k| k.starts_with(crate::keys::API_KEY_PREFIX))
        .ok_or(CalError::Unauthorized)?;
    let key = e
        .store
        .api_key_by_hash(&sha256_hex(raw))
        .await?
        .ok_or(CalError::Unauthorized)?;
    if key.revoked_at.is_some() {
        return Err(CalError::Unauthorized);
    }
    if !e.limiter.check(key.id) {
        return Err(CalError::RateLimited);
    }
    if let Some(scope) = scope
        && !key.scopes.contains(&scope)
    {
        return Err(CalError::Forbidden(
            format!("this API key doesn't have the {scope:?} scope").to_lowercase(),
        ));
    }
    // Recording last use is best effort.
    let _ = e.store.touch_api_key(key.id, e.host.now()).await;
    Ok(key)
}

pub(crate) async fn key_calendar(
    e: &Engine,
    key: &ApiKey,
    calendar_id: &str,
) -> Result<crate::host::HostCalendar> {
    let cal = e.calendar(calendar_id).await?;
    if cal.tenant_id != key.tenant_id {
        return Err(CalError::not_found("calendar not found"));
    }
    Ok(cal)
}
