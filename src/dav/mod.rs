//! The DAV module: CardDAV today, CalDAV next (kanban t_c335f8fa).
//!
//! This is the SHARED framework, on purpose. The CalDAV card that follows extends
//! [`auth`] (HTTP Basic against an app password), [`xml`] (the multistatus envelope and the
//! property/href reader) and the [`carddav`] handler shape (one `any()` dispatcher per path,
//! because `PROPFIND` and `REPORT` are methods axum's router does not name). It must not build a
//! second DAV framework: two would answer the same URLs differently the first time one of them is
//! fixed.
//!
//! # Two surfaces, two credential shapes
//!
//! * `/dav/**` and `/.well-known/carddav` — machine clients. Authenticated by HTTP Basic with a
//!   per-user APP PASSWORD ([`auth`]), because no DAV client can send a bearer token. These paths
//!   are deliberately OUTSIDE `auth::route_policy`'s `/api/**` boundary: the boundary demands a
//!   bearer credential, and the DAV dispatcher answers its own `401` with the `WWW-Authenticate`
//!   header that makes Apple Contacts, Thunderbird and Outlook show their password sheet.
//! * `/api/dav/app-passwords` — the console surface that mints and revokes those passwords. It is
//!   a session door like every other console control (see [`passwords`]), never an API-key door.

pub mod auth;
pub mod carddav;
pub mod passwords;
pub mod xml;

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{middleware, routing::any, Router};

use crate::AppState;

/// The most one DAV request body may carry. A vCard is a few hundred bytes; a megabyte is generous
/// and keeps a hostile body from holding a worker.
pub const MAX_DAV_BODY: usize = 1024 * 1024;

/// The DAV surface itself, mounted at the ROOT (not under `/api`) because that is the URL a client
/// is given and the URL `.well-known/carddav` points into.
pub fn router(_state: AppState) -> Router<AppState> {
    Router::new()
        .route("/dav", any(carddav::bare_redirect))
        .route("/dav/", any(carddav::root))
        .route("/dav/*path", any(carddav::dispatch))
        .layer(axum::extract::DefaultBodyLimit::max(MAX_DAV_BODY))
}

/// Profile → App passwords. Session-authenticated: minting a credential that can read the whole
/// address book is a console act, not something an issued API key may do.
pub fn console_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/app-passwords",
            axum::routing::get(passwords::list).post(passwords::create),
        )
        .route(
            "/app-passwords/:id",
            axum::routing::delete(passwords::revoke),
        )
        .layer(middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}

/// `/.well-known/carddav` — where every client starts (RFC 6764).
///
/// With a credential it answers the principal's URL, so discovery goes straight to the person's own
/// address books. Without one it points at `/dav/`, which is where the client will then be asked
/// for its password — a bare `301` is how a client that probes the well-known path before it has
/// credentials must be able to discover anything at all.
pub async fn well_known(
    axum::extract::State(state): axum::extract::State<AppState>,
    headers: HeaderMap,
) -> Response {
    if headers.contains_key(header::AUTHORIZATION) {
        let ip = auth::client_ip(&headers);
        match auth::authenticate(&state, &headers, ip).await {
            Ok(user) => redirect(&format!("/dav/principals/{}/", user.slug)),
            Err(refusal) => refusal,
        }
    } else {
        redirect("/dav/")
    }
}

fn redirect(location: &str) -> Response {
    let mut response = StatusCode::MOVED_PERMANENTLY.into_response();
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}
