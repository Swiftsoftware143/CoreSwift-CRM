//! Growth tools — the thirteen upgrades from David's list (kanban t_95b5125d).
//!
//! One module, one mount (`/api/growth`), because these are cross-cutting: they read the contact,
//! the deal, the score and the mail tables that already exist rather than owning a domain of their
//! own. Every route is session-authenticated here and reaches an issued API key through the agent
//! door (`/api/agent/growth/...`), which re-issues the call against this same handler — so the key
//! scope is the key's own role (a `read_only` key is refused on every write) and there is no second
//! implementation to drift.
//!
//! The two public surfaces are the prequalification form and a shared client report. They are
//! deliberately anonymous (a prospect fills a form; a client opens a report link) and are named in
//! `auth::route_policy::PUBLIC_ROUTES` with their census.

pub mod capture;
pub mod handlers;
pub mod mcp;
pub mod public;
pub mod report;

use crate::AppState;
use axum::{
    middleware,
    routing::{get, patch, post},
    Router,
};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        // 2 — what to do next with a deal
        .route("/next-best-action/:id", get(handlers::next_best_action))
        // 3 — keyword reply triggers
        .route(
            "/keyword-triggers",
            get(handlers::list_keyword_triggers).post(handlers::create_keyword_trigger),
        )
        .route(
            "/keyword-triggers/evaluate",
            post(handlers::evaluate_keyword_trigger),
        )
        .route(
            "/keyword-triggers/:id",
            patch(handlers::update_keyword_trigger).delete(handlers::delete_keyword_trigger),
        )
        // 4 — enrichment
        .route("/enrich/:contact_id", post(handlers::enrich_contact))
        // 5 — AI fit scoring
        .route("/fit/:contact_id", post(handlers::fit_contact))
        // 6 — AI-drafted outreach
        .route("/outreach/draft", post(handlers::draft_outreach))
        .route("/outreach", get(handlers::list_drafts))
        .route("/outreach/:id/approve", post(handlers::approve_draft))
        .route("/outreach/:id/discard", post(handlers::discard_draft))
        // 7 — the Q1–Q8 prequalification form
        .route(
            "/prequal",
            get(handlers::list_prequal).post(handlers::create_prequal),
        )
        .route(
            "/prequal/:id",
            get(handlers::get_prequal).patch(handlers::update_prequal),
        )
        // 8 — per-tag sync toggles
        .route(
            "/sync-tags",
            get(handlers::list_sync_toggles).put(handlers::set_sync_toggle),
        )
        // 9 — auto city tagging
        .route("/city-tags/apply", post(handlers::city_tag_apply))
        // 10 — lead-source attribution
        .route("/attribution", post(handlers::record_attribution))
        .route("/attribution/:contact_id", get(handlers::get_attribution))
        // 11 — recurring task templates
        .route(
            "/task-templates",
            get(handlers::list_templates).post(handlers::create_template),
        )
        .route(
            "/task-templates/:id",
            patch(handlers::update_template).delete(handlers::delete_template),
        )
        .route("/task-templates/:id/run", post(handlers::run_template))
        // 12 — pipeline revenue forecasting
        .route("/forecast", get(report::forecast))
        // 13 — client monthly report
        .route("/client-report/:company_id", get(report::client_report))
        .route(
            "/client-report/:company_id/share",
            post(report::share_report),
        )
        // settings for the capture-time behaviours
        .route(
            "/settings",
            get(handlers::get_settings).put(handlers::put_settings),
        )
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}

/// The two anonymous surfaces, mounted at `/api/public/growth`.
pub fn public_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/prequal/:slug",
            get(public::prequal_get).post(public::prequal_submit),
        )
        .route("/report/:token", get(public::report_get))
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
}
