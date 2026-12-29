//! Serves the canvas screen (plain HTML/JS/CSS, no build step).
//! Mount with `Router::nest("/automations/canvas", ui::router(UiConfig { .. }))`.
//! To place the canvas inside an existing CoreSwift page instead, load
//! canvas.css and canvas.js and call `FlowCanvas.mount(element, { apiBase })`.

use axum::http::header;
use axum::response::{Html, IntoResponse};
use axum::routing::get;
use axum::Router;

pub const CANVAS_JS: &str = include_str!("../ui/canvas.js");
pub const CANVAS_CSS: &str = include_str!("../ui/canvas.css");
const CANVAS_HTML: &str = include_str!("../ui/canvas.html");

#[derive(Debug, Clone)]
pub struct UiConfig {
    /// Where the API router is mounted, e.g. "/api/automations".
    pub api_base: String,
    /// Where this UI router is mounted, e.g. "/automations/canvas".
    pub asset_base: String,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn page(cfg: &UiConfig) -> String {
    CANVAS_HTML.replace("{{API_BASE}}", &esc(&cfg.api_base)).replace("{{ASSET_BASE}}", &esc(cfg.asset_base.trim_end_matches('/')))
}

pub fn router(cfg: UiConfig) -> Router {
    let html = page(&cfg);
    Router::new()
        .route("/", get(move || async move { Html(html) }))
        .route("/canvas.js", get(|| async { ([(header::CONTENT_TYPE, "application/javascript; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], CANVAS_JS).into_response() }))
        .route("/canvas.css", get(|| async { ([(header::CONTENT_TYPE, "text/css; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], CANVAS_CSS).into_response() }))
}
