//! HTTP Basic authentication for the DAV surface (kanban t_c335f8fa).
//!
//! A DAV client — Apple Contacts, Thunderbird, Outlook — cannot attach a bearer token: it speaks
//! HTTP Basic and nothing else. So the credential is a per-user APP PASSWORD, minted in
//! Profile → App passwords, stored only as an argon2 hash in `dav_app_passwords`, and verified by
//! the SAME `auth::handlers::verify_password` the sign-in form uses. One hasher, one answer to
//! "does this password match".
//!
//! Two things worth knowing about the shape:
//!
//! * **The login name is the person's sign-in email** (or, for a client that asks for a username,
//!   the id in the URL a previous discovery step returned). Both resolve the same `users` row.
//! * **A verified credential is memoised for 30 SECONDS.** Argon2 is deliberately slow (~20 ms),
//!   and a DAV client makes one request per card — an address book of a few thousand contacts would
//!   spend a minute hashing passwords to download itself. 30 s keeps a sync fast while making a
//!   revoke take effect on the next pass of the client's own poll, not on a restart. The cache is
//!   keyed on a SHA-256 of the Authorization header, never on the plaintext.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use uuid::Uuid;

use crate::AppState;

pub const REALM: &str = "CoreSwift Contacts";

const CACHE_TTL: Duration = Duration::from_secs(30);

/// Wrong-password budget, per client address, per [`FAILURE_WINDOW`]. A DAV client never
/// re-authenticates this often, so a correct credential is never throttled; a password guesser is.
const MAX_FAILURES: u32 = 20;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

/// The 429 for a caller that has spent its wrong-password budget. It names the wait, so a client
/// backs off instead of hammering.
pub fn too_many_failures() -> Response {
    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        "Too many wrong passwords from this address. Wait a minute and try again — or make a new          app password in Profile, App passwords.",
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    response
}

/// The client's address, from the headers the edge sets (`X-Real-IP`, then the last hop of
/// `X-Forwarded-For`). The same order the API rate limiter uses; kept here as a headers-only
/// function because the DAV surface has no `Request` to hand it once the body is being read.
pub fn client_ip(headers: &HeaderMap) -> IpAddr {
    if let Some(real) = headers.get("X-Real-IP").and_then(|v| v.to_str().ok()) {
        if let Ok(ip) = real.trim().parse::<IpAddr>() {
            return ip;
        }
    }
    if let Some(forwarded) = headers.get("X-Forwarded-For").and_then(|v| v.to_str().ok()) {
        if let Some(last) = forwarded.rsplit(',').next() {
            if let Ok(ip) = last.trim().parse::<IpAddr>() {
                return ip;
            }
        }
    }
    IpAddr::from([127, 0, 0, 1])
}

fn failures() -> &'static Mutex<HashMap<IpAddr, (u32, Instant)>> {
    static FAILURES: OnceLock<Mutex<HashMap<IpAddr, (u32, Instant)>>> = OnceLock::new();
    FAILURES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn exhausted(ip: IpAddr) -> bool {
    let Ok(mut guard) = failures().lock() else {
        // A poisoned lock must never become a lockout: fall back to no throttling.
        return false;
    };
    match guard.get(&ip) {
        Some((count, since)) if Instant::now().duration_since(*since) < FAILURE_WINDOW => {
            *count >= MAX_FAILURES
        }
        _ => {
            guard.remove(&ip);
            false
        }
    }
}

fn note_failure(ip: IpAddr) {
    let Ok(mut guard) = failures().lock() else {
        return;
    };
    if guard.len() > 4096 {
        guard.clear();
    }
    let entry = guard.entry(ip).or_insert((0, Instant::now()));
    if Instant::now().duration_since(entry.1) >= FAILURE_WINDOW {
        *entry = (1, Instant::now());
    } else {
        entry.0 = entry.0.saturating_add(1);
    }
}

fn clear_failures(ip: IpAddr) {
    if let Ok(mut guard) = failures().lock() {
        guard.remove(&ip);
    }
}

/// The caller of one DAV request, resolved from the app password it presented.
#[derive(Debug, Clone)]
pub struct DavUser {
    pub user_id: Uuid,
    pub tenant_id: Uuid,
    pub email: String,
    pub name: String,
    /// The path segment that names this person: their user id. Stable and unguessable, and it is
    /// the ONLY thing that decides which address books a request may reach.
    pub slug: String,
}

#[derive(FromRow)]
struct UserRow {
    id: Uuid,
    tenant_id: Uuid,
    email: String,
    name: String,
    is_active: bool,
}

#[derive(FromRow)]
struct PasswordRow {
    id: Uuid,
    password_hash: String,
}

/// The 401 a DAV client understands: it carries `WWW-Authenticate`, which is what makes Apple
/// Contacts, Thunderbird and Outlook show their own "enter your password" sheet instead of an
/// error.
pub fn challenge() -> Response {
    let mut response = (
        StatusCode::UNAUTHORIZED,
        "Sign in with the email address you use for CoreSwift and an app password from \
         Profile, App passwords.",
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(&format!("Basic realm=\"{REALM}\", charset=\"UTF-8\""))
    {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

fn split_basic(raw: &str) -> Option<&str> {
    let (scheme, rest) = raw.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("basic") {
        Some(rest.trim())
    } else {
        None
    }
}

fn cache() -> &'static Mutex<HashMap<String, (Instant, DavUser)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, DavUser)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(raw: &str) -> String {
    let digest = Sha256::digest(raw.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn cached(key: &str) -> Option<DavUser> {
    let guard = cache().lock().ok()?;
    let (at, user) = guard.get(key)?;
    if at.elapsed() <= CACHE_TTL {
        Some(user.clone())
    } else {
        None
    }
}

fn remember(key: String, user: DavUser) {
    if let Ok(mut guard) = cache().lock() {
        if guard.len() > 512 {
            guard.clear();
        }
        guard.insert(key, (Instant::now(), user));
    }
}

/// Resolve the caller from the request's `Authorization: Basic` header, or answer the 401.
///
/// A caller that has spent its wrong-password budget for this address is refused **before** any
/// hashing happens ([`too_many_failures`]). Only a request that PRESENTED a wrong credential counts
/// against that budget: an unauthenticated discovery probe is a plain 401 and is not a guess.
pub async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
    ip: IpAddr,
) -> Result<DavUser, Response> {
    if exhausted(ip) {
        return Err(too_many_failures());
    }
    match verify(state, headers).await {
        Ok(user) => {
            clear_failures(ip);
            Ok(user)
        }
        Err(response) => {
            if headers.contains_key(header::AUTHORIZATION) {
                note_failure(ip);
            }
            Err(response)
        }
    }
}

async fn verify(state: &AppState, headers: &HeaderMap) -> Result<DavUser, Response> {
    let raw = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(challenge)?;

    let key = cache_key(raw);
    if let Some(user) = cached(&key) {
        return Ok(user);
    }

    let encoded = split_basic(raw).ok_or_else(challenge)?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| challenge())?;
    let text = String::from_utf8(decoded).map_err(|_| challenge())?;
    let (login, password) = text.split_once(':').ok_or_else(challenge)?;
    let login = login.trim();
    if login.is_empty() || password.is_empty() {
        return Err(challenge());
    }

    // `users.email` is unique, but only case-SENSITIVELY. Two accounts may differ by case alone, and
    // a `LIMIT 1` lookup would then test the presented password against whichever row the planner
    // returned first: the right person's correct app password would be refused because their case
    // twin won the race. So every candidate is tried and the first whose live app password verifies
    // is the caller — ambiguity resolves on the credential, never on the plan.
    let candidates = sqlx::query_as::<_, UserRow>(
        "SELECT id, tenant_id, email, name, is_active FROM users \
         WHERE lower(email) = lower($1) OR id::text = $1 \
         ORDER BY created_at ASC LIMIT 4",
    )
    .bind(login)
    .fetch_all(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("dav: the user lookup failed: {e}");
        challenge()
    })?;

    // A wrong login and a wrong password answer identically: the refusal must not say which half
    // was wrong, or the endpoint becomes a way to ask "does this person have an account here".
    let mut matched: Option<(Uuid, UserRow)> = None;
    for user in candidates {
        if !user.is_active {
            continue;
        }
        let passwords = sqlx::query_as::<_, PasswordRow>(
            "SELECT id, password_hash FROM dav_app_passwords \
             WHERE user_id = $1 AND revoked_at IS NULL \
             ORDER BY created_at DESC",
        )
        .bind(user.id)
        .fetch_all(&state.db)
        .await
        .map_err(|e| {
            tracing::error!("dav: the app-password lookup failed: {e}");
            challenge()
        })?;
        for row in &passwords {
            if crate::auth::handlers::verify_password(password, &row.password_hash).unwrap_or(false)
            {
                matched = Some((row.id, user));
                break;
            }
        }
        if matched.is_some() {
            break;
        }
    }
    let Some((password_id, user)) = matched else {
        return Err(challenge());
    };

    // The console's only evidence that a saved app password works. Best effort: a failure here
    // must never refuse a correct credential.
    let _ = sqlx::query(
        "UPDATE dav_app_passwords SET last_used_at = NOW() \
         WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < NOW() - interval '5 minutes')",
    )
    .bind(password_id)
    .execute(&state.db)
    .await;

    let dav_user = DavUser {
        user_id: user.id,
        tenant_id: user.tenant_id,
        email: user.email,
        name: user.name,
        slug: user.id.to_string(),
    };
    remember(key, dav_user.clone());
    Ok(dav_user)
}
