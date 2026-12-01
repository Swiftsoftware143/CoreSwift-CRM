//! The setup documentation, served behind the session (David, 2026-11-26: "make sure none of that is
//! before the login").
//!
//! `/guide.html`, `/onboarding.html`, `/help.html` and `/admin-guide.html` are static files, and a
//! browser navigation to a static file carries no `Authorization` header — so the web server could not
//! tell a signed-in reader from a stranger and anyone who guessed the URL could read exactly how the
//! account is wired. The ADMIN guide is the worst of the four: its own sections map the deployment, the
//! provider signing keys, the impersonation doors and the API-key roles.
//!
//! They are served from here instead, where the session is already resolved by the same middleware as
//! every other private route. The documents ship INSIDE the binary (`include_str!`), so the container needs
//! no copy of the front-end tree and the bytes cannot drift from what was built.
//!
//! The RULE list (kanban t_f0a1f538, 2026-12-01): a document that describes how the platform is set up is
//! NEVER served as a public file — it is added to `doc()` below and its raw path is 301'd to the console
//! on every vhost that used to hold a copy. The four names that live here are exactly that list.

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

/// The four documents, by the name the console asks for.
const GUIDE: &str = include_str!("../public/guide.html");
const ONBOARDING: &str = include_str!("../public/onboarding.html");
const HELP: &str = include_str!("../public/help.html");
/// The operator runbook. Read from the admin console's **Admin Guide** item, never as a public page.
const ADMIN_GUIDE: &str = include_str!("../public/admin-guide.html");

fn doc(name: &str) -> Option<&'static str> {
    match name.trim().trim_end_matches(".html") {
        "guide" => Some(GUIDE),
        "onboarding" => Some(ONBOARDING),
        "help" => Some(HELP),
        "admin-guide" => Some(ADMIN_GUIDE),
        _ => None,
    }
}

/// GET /api/docs/:name — the document's own bytes, to a caller holding a live session.
///
/// Reached only through the authenticated API, so a stranger gets the ordinary 401 with no body. The name is
/// matched against a fixed list; nothing here touches the filesystem, so no path can be walked.
pub async fn get_doc(Path(name): Path<String>) -> Response {
    match doc(&name) {
        Some(body) => Html(body).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            "no such document: guide, onboarding, help or admin-guide",
        )
            .into_response(),
    }
}
