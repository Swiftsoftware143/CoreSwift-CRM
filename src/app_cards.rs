//! THE PHONE'S APP CARDS (David, 2026-12-29; Card 20 — the Today tab).
//!
//! One card for EVERY sister app, always: MissedCall Respondr, Agent Hub, FunnelSwift, IncentiveSwift.
//! An account that already uses the app gets its REAL number — the records that app has actually
//! handed CoreSwift in the last 30 days, straight out of `app_sync_logs`. An account that does not
//! gets an invite: the app's name, one line on what it does for them, and a free sign-up address.
//!
//! No prices (David was explicit: "No prices on the card"), no invented numbers — a card that has
//! nothing true to say says nothing rather than guessing.

use axum::extract::{Extension, State};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{middleware, Json, Router};
use serde_json::json;
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// One sister app as the phone shows it.
struct Sister {
    slug: &'static str,
    name: &'static str,
    /// One line, plain words, no prices: what this app does for the person reading the card.
    line: &'static str,
    /// Where "Start free" goes. The address is the app's own sign-up door.
    signup_url: &'static str,
}

/// The four apps David named, in his order. (`slug` is the key `app_connections.app_slug` stores —
/// "missedcall-responder" is the Respondr connector, "swift-agent-hub" the Agent Hub one.)
const SISTERS: [Sister; 4] = [
    Sister {
        slug: "missedcall-responder",
        name: "MissedCall Respondr",
        line: "Texts back every caller you miss, so the lead lands here instead of going to the next shop.",
        signup_url: "https://app.missedcallrespondr.com/register/",
    },
    Sister {
        slug: "swift-agent-hub",
        name: "SwiftAgentHub",
        line: "AI agents that answer, qualify and follow up on every lead for you.",
        signup_url: "https://agents.mcontrol.fyi",
    },
    Sister {
        slug: "funnelswift",
        name: "FunnelSwift",
        line: "Landing pages and funnels whose opt-ins come straight into this CRM.",
        signup_url: "https://funnelswift.net/signup.html",
    },
    Sister {
        slug: "incentiveswift",
        name: "IncentiveSwift",
        line: "Loyalty programmes and rewards that keep customers coming back.",
        signup_url: "https://incentiveswift.com/signup.html",
    },
];

pub fn routes() -> Router<AppState> {
    Router::new().route("/", get(cards))
}

/// The console's mount: a signed-in session, the same `auth_middleware` every console screen uses.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// `GET /api/app-cards` — four cards, one per sister app, for the account reading them.
pub async fn cards(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant(&claims)?;
    let cards = cards_for(&state.db, tenant_id).await;
    Ok(Json(json!({ "cards": cards })))
}

/// The same four cards for any caller that already has the account (the analytics home shows them
/// on its Home tab, read-only). One query path, so the two screens can never disagree.
pub async fn cards_for(db: &sqlx::PgPool, tenant_id: Uuid) -> Vec<serde_json::Value> {
    // Which of the four this account has connected. A missing row is simply "not using it".
    let connected: Vec<String> = sqlx::query_scalar(
        "SELECT app_slug FROM app_connections
          WHERE tenant_id = $1 AND status = 'connected'
            AND app_slug = ANY($2)",
    )
    .bind(tenant_id)
    .bind(SISTERS.iter().map(|s| s.slug).collect::<Vec<_>>())
    .fetch_all(db)
    .await
    .unwrap_or_default();

    // The REAL number: records the app has actually handed CoreSwift in the last 30 days. Read from
    // the sync log, so it is what happened, never what might. A connection with no sync rows yet has
    // no number to show and says so rather than showing a zero dressed as a result.
    let synced: Vec<(String, i64)> = sqlx::query_as(
        "SELECT app_slug, COALESCE(SUM(records_succeeded), 0)::bigint
           FROM app_sync_logs
          WHERE tenant_id = $1
            AND app_slug = ANY($2)
            AND COALESCE(completed_at, started_at) >= now() - interval '30 days'
          GROUP BY app_slug",
    )
    .bind(tenant_id)
    .bind(SISTERS.iter().map(|s| s.slug).collect::<Vec<_>>())
    .fetch_all(db)
    .await
    .unwrap_or_default();

    SISTERS
        .iter()
        .map(|s| {
            let is_on = connected.iter().any(|c| c == s.slug);
            let n = synced
                .iter()
                .find(|(slug, _)| slug == s.slug)
                .map(|(_, n)| *n);
            let mut card = json!({
                "slug": s.slug,
                "name": s.name,
                "line": s.line,
                "state": if is_on { "connected" } else { "invite" },
                "url": s.signup_url,
            });
            if is_on {
                // A connected app shows its number when it has one; when it has not synced anything
                // in 30 days the card still says it is connected, and claims no figure.
                if let Some(n) = n {
                    card["stat"] = json!({
                        "value": n,
                        "label": "records from this app · 30 days",
                    });
                }
            } else {
                card["signup_url"] = json!(s.signup_url);
            }
            card
        })
        .collect()
}
