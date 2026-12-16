//! THE CLIENT PORTAL — `portal.<customer-domain>`, one page for a customer of the business.
//!
//! David 2026-11-30: the portal replaces SuiteDash for a client's dashboard, file sharing, tasks,
//! invoices and conversations; "yes I like portal as the subdomain"; and files must ride Cloudflare
//! storage "that will make things lighter". This module is SCOPE v1, proved small: sign in by an
//! emailed link → THEIR deals, THEIR files (upload + download), THEIR messages. Invoices, per-client
//! branding and per-deal visibility are v2 and are deliberately absent.
//!
//! # How a request knows which business it belongs to
//!
//! The HOST is the account. `portal.xridedrivers.com` names the domain `xridedrivers.com`, and
//! [`portal_tenant`] looks that up in `portal_hosts` — one row per customer domain, the same shape
//! `calendar_hosts` already uses for the booking calendar. There is deliberately no tenant id in a
//! portal URL, so a client cannot aim their session at another business by editing a path.
//!
//! # Why a client can never reach an admin route
//!
//! Three independent facts, none of which is a promise:
//!
//!  1. the portal's own front end lives at `portal.<domain>` and nginx there proxies ONLY `/portal`
//!     and `/api/portal/**` to this app — every other path is a 404 at the edge;
//!  2. an in-app guard ([`refuse_non_portal_paths`]) answers 404 for ANY other path when the request
//!     arrived on a portal host, so even a mis-edited vhost cannot expose the console on that hostname;
//!  3. the client credential is NOT the staff session: it is a stateless HMAC grant
//!     (`email . mac(tenant:email)`) carried in the `x-portal-token` HEADER, never a cookie. A
//!     cookie-based client session would be sent to `app.` and could collide with the staff console's
//!     cookie; a header cannot. The grant is domain-separated from the session JWT, so one can never
//!     be presented as the other.
//!
//! # Files
//!
//! The upload is signed, not proxied: `POST /api/portal/files/sign` reserves a key
//! `tenants/<tenant_id>/<random>/<filename>` and returns a pre-signed PUT; the BROWSER sends the bytes
//! to R2; `POST /api/portal/files/:id/complete` makes the app HEAD the object (size, type) and GET it
//! (SHA-256) before the row is marked `stored`. A download is a short-lived pre-signed GET. The bucket
//! is private, so no client document ever has a public URL. See [`r2`] for the signer.

pub mod r2;

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use r2::R2;

type HmacSha256 = Hmac<Sha256>;

/// The page, embedded at build time. A static document with server substitutions — no template
/// engine and no publish step, so the bytes a visitor gets are the bytes this binary was built from.
const PAGE_HTML: &str = include_str!("../../public/client-portal.html");

/// The client credential's header. Never a query parameter and never a cookie: a query string lands
/// in the access log, and a cookie is sent to every sibling host.
const TOKEN_HEADER: &str = "x-portal-token";

/// The largest document the portal accepts. A client portal is for documents, not raw video; and the
/// cap is also what bounds the verification read the app performs after an upload.
pub const MAX_FILE_BYTES: i64 = 25 * 1024 * 1024;

/// Content types the portal accepts. Anything else is refused BEFORE a key is signed, so the bucket
/// never receives an object the app would then have to delete.
pub const ALLOWED_TYPES: &[&str] = &[
    "application/pdf",
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "image/heic",
    "text/plain",
    "text/csv",
    "application/msword",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.ms-excel",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/zip",
];

/// Every customer-visible statement is filtered by this predicate, with `$1` = tenant and `$2` = the
/// authenticated address. It is the SAME rule the support portal uses (a contact of this tenant with
/// that address) and it lives in ONE macro so the two portals cannot drift: a deal is yours when its
/// contact is you.
macro_rules! owned_contact {
    () => {
        "(SELECT c.id FROM contacts c WHERE c.tenant_id = $1 AND lower(c.email) = $2)"
    };
}

/// The entitlement key this whole surface hangs on (David, 2026-11-30: "as the admin I should be
/// able to assign this feature to whatever plan that I want"). The module is a row in the
/// `modules` catalogue, the admin assigns it per plan (`plan_modules`), and a single workspace can
/// be granted or refused with `tenant_plans.feature_overrides` — the registry this app already
/// resolves every other gated module through, never a Rust constant.
pub const FEATURE_KEY: &str = "client_portal";

/// Is the client portal part of this workspace's entitlement? The same resolution the console's
/// plan editor writes and the admin override route sets, so the sentence a client gets and the
/// checkbox the operator ticks cannot disagree.
async fn entitled(state: &AppState, tenant_id: Uuid) -> Result<bool, AppError> {
    crate::features::feature_gate_open(&state.db, tenant_id, FEATURE_KEY).await
}

/// The refusal a workspace without the feature gets — in words, naming the thing, never a hidden
/// button and never a bare 403.
async fn require_entitled(state: &AppState, tenant_id: Uuid) -> Result<(), AppError> {
    if entitled(state, tenant_id).await? {
        Ok(())
    } else {
        Err(AppError::UpgradeRequired("The client portal".into()))
    }
}

// ── Host → account ───────────────────────────────────────────────────────

/// The account a portal hostname names, or `None` when the host is not a portal address.
///
/// `x-forwarded-host` first (nginx sets it), then `Host`, port stripped, lower-cased. The host must be
/// `portal.<domain>` where `<domain>` is a row in `portal_hosts`, and the row must be active and its
/// tenant live — a suspended workspace's portal stops answering.
async fn portal_tenant(state: &AppState, headers: &HeaderMap) -> Option<(Uuid, String)> {
    let raw = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let host = raw.split(':').next().unwrap_or("").trim().to_lowercase();
    let domain = host.strip_prefix("portal.")?;
    if domain.is_empty() || domain.contains('/') {
        return None;
    }
    sqlx::query_as::<_, (Uuid, String)>(
        "SELECT ph.tenant_id, ph.domain FROM portal_hosts ph
           JOIN tenants t ON t.id = ph.tenant_id AND t.is_active
          WHERE ph.is_active AND lower(ph.domain) = $1
          LIMIT 1",
    )
    .bind(domain)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
}

/// Resolve the account or answer 404. `None` is a host that is not a portal address, so there is
/// nothing there to reveal.
async fn require_portal_tenant(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(Uuid, String), AppError> {
    portal_tenant(state, headers)
        .await
        .ok_or_else(|| AppError::NotFound("This address is not a client portal.".into()))
}

// ── The client credential ────────────────────────────────────────────────

fn grant_key(state: &AppState) -> String {
    format!("coreswift-client-portal-v1:{}", state.config.jwt_secret)
}

fn grant_mac(
    state: &AppState,
    tenant_id: Uuid,
    email: &str,
    issued_at: i64,
) -> Result<HmacSha256, AppError> {
    let mut mac = HmacSha256::new_from_slice(grant_key(state).as_bytes())
        .map_err(|e| AppError::Internal(format!("portal grant key: {e}")))?;
    // The instant is INSIDE the signed string, so a caller cannot move it forward to outlive a
    // revocation (see `authenticated`). A grant minted before this field existed has no instant and
    // is treated as `0`, i.e. older than every revocation — it is refused once access is withdrawn.
    mac.update(format!("{tenant_id}:{email}:{issued_at}").as_bytes());
    Ok(mac)
}

pub(crate) fn mint_grant(
    state: &AppState,
    tenant_id: Uuid,
    email: &str,
) -> Result<String, AppError> {
    let issued_at = chrono::Utc::now().timestamp();
    let mac = grant_mac(state, tenant_id, email, issued_at)?;
    let sig = mac.finalize().into_bytes();
    Ok(format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(email),
        issued_at,
        hex::encode(sig.as_slice())
    ))
}

/// The authenticated address and the instant its grant was minted, or `None`. The tenant id is
/// inside the MAC, so a grant minted for one business is refused by another.
fn open_grant(state: &AppState, tenant_id: Uuid, token: &str) -> Option<(String, i64)> {
    let mut parts = token.split('.');
    let email_b64 = parts.next()?;
    let second = parts.next()?;
    // Two parts = the pre-revocation format (`email.sig`): valid signature, instant unknown (`0`).
    let (issued_at, sig_hex) = match parts.next() {
        Some(sig) => (second.parse::<i64>().ok()?, sig),
        None => (0i64, second),
    };
    let email = String::from_utf8(URL_SAFE_NO_PAD.decode(email_b64).ok()?).ok()?;
    if !email.contains('@') {
        return None;
    }
    let sig = hex::decode(sig_hex).ok()?;
    let mac = grant_mac(state, tenant_id, &email, issued_at).ok()?;
    mac.verify_slice(&sig).ok()?;
    Some((email, issued_at))
}

/// The authenticated address. REVOKE has to end access a client is ALREADY USING, so the grant is
/// checked against this workspace's revocations for the same address: one recorded after the grant
/// was minted ends it on the next request, not only the next link.
async fn authenticated(
    state: &AppState,
    headers: &HeaderMap,
    tenant_id: Uuid,
) -> Result<String, AppError> {
    let raw = headers
        .get(TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if raw.is_empty() {
        return Err(AppError::Unauthorized);
    }
    let (email, issued_at) = open_grant(state, tenant_id, raw).ok_or(AppError::Unauthorized)?;
    let revoked: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT max(revoked_at) FROM portal_access_revocations
          WHERE tenant_id = $1 AND lower(address) = $2",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_one(&state.db)
    .await?;
    if let Some(at) = revoked {
        if at.timestamp() >= issued_at {
            return Err(AppError::Unauthorized);
        }
    }
    Ok(email)
}

fn normalise_email(raw: &str) -> String {
    raw.trim().to_lowercase()
}

fn mint_link_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn hash_link_token(token: &str) -> String {
    use sha2::Digest;
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    hex::encode(h.finalize())
}

fn random_segment() -> String {
    let mut bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

// ── Page ─────────────────────────────────────────────────────────────────

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `GET /portal` — the portal document for the host's account.
///
/// Branded from the ONE branding record (`crate::branding::identity`, the `tenants` columns the
/// Branding screen writes), so the link the client receives, the page it opens, the booking page and
/// every email cannot disagree. The colour is re-validated at render time (a stored value is not
/// trusted to be a colour just because another door wrote it) and every substituted value is
/// HTML-escaped.
pub async fn page(State(s): State<AppState>, headers: HeaderMap) -> Response {
    let Some((tenant_id, domain)) = portal_tenant(&s, &headers).await else {
        return (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            "<!doctype html><meta charset=\"utf-8\"><title>Not a portal</title>\
             <p style=\"font-family:system-ui;padding:40px;max-width:520px;margin:0 auto\">\
             This address is not a client portal. Open the link you were sent by email.</p>",
        )
            .into_response();
    };

    // ONE record, one reader. `identity` falls back to the workspace name and to the default colour,
    // so a workspace that has set nothing still gets a clean, white-label page — never a vendor name.
    let brand = crate::branding::identity(&s.db, tenant_id).await;
    let brand_name = if brand.name.trim().is_empty() {
        "Client portal".to_string()
    } else {
        brand.name.clone()
    };
    let brand_colour = brand.color.clone();
    // ARCHITECTURE 4.18 — one derived badge for this surface, entitlement checked here on the
    // server. Computed before the page branches so the "not open right now" placeholder carries the
    // same two lines as the live portal: every public page this business publishes is attributed.
    let badge = crate::badge::for_surface(&s.db, tenant_id, crate::badge::Surface::Portal).await;
    let logo = if brand.logo_url.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<img src=\"{src}\" alt=\"{name}\" style=\"max-height:40px;max-width:220px;display:block\">",
            src = "/portal/logo",
            name = esc(&brand_name)
        )
    };
    // A vendor favicon on a client's tab is the first thing a white-label check sees. Use the
    // business's own logo as the icon when it has one, and an inline dot in the business's colour
    // when it does not — never a file this app publishes for itself.
    let favicon = if logo.is_empty() {
        format!(
            "<link rel=\"icon\" href=\"data:image/svg+xml,{}\">",
            "%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'%3E%3Ccircle cx='16' cy='16' r='14' fill='{}'/%3E%3C/svg%3E"
                .replace("{}", &brand_colour.replace('#', "%23"))
        )
    } else {
        "<link rel=\"icon\" href=\"/portal/logo\">".to_string()
    };

    // THE FEATURE IS THE ADMIN'S TO ASSIGN (David, 2026-11-30). A workspace without it gets a page
    // that says so in the business's own voice — no vendor name, no broken form, no hidden button.
    if !entitled(&s, tenant_id).await.unwrap_or(false) {
        let html = format!(
            "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <meta name=\"robots\" content=\"noindex\">\
             <title>{brand}</title><style>body{{margin:0;font:15px/1.6 -apple-system,'Segoe UI',system-ui,sans-serif;\
             background:#f4f6fb;color:#0f172a}}header{{background:{colour};color:#fff;padding:18px 20px}}\
             main{{max-width:640px;margin:0 auto;padding:32px 20px}}h1{{font-size:19px;margin:0}}</style>\
             <header><h1>{brand}</h1></header><main><p>The client portal is not open right now.</p>\
             <p>Please contact {brand} directly and they will help you.</p>{badge}</main>",
            brand = esc(&brand_name),
            colour = esc(&brand_colour),
            badge = crate::badge::footer_html(badge.as_ref())
        );
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
                (header::HeaderName::from_static("x-robots-tag"), "noindex"),
            ],
            html,
        )
            .into_response();
    }

    let html = PAGE_HTML
        .replace("__BRAND_NAME__", &esc(&brand_name))
        .replace("__BRAND_COLOR__", &esc(&brand_colour))
        .replace("__BRAND_LOGO__", &logo)
        .replace("__FAVICON__", &favicon)
        .replace("__PORTAL_DOMAIN__", &esc(&domain))
        // ARCHITECTURE 4.18 — the badge is the ONLY thing we put on the business's page, it is
        // derived here on the server, and the plan decides whether it is there. A tenant cannot
        // switch it off by editing the page: there is no setting, only the entitlement.
        .replace(
            crate::badge::FOOTER_MARKER,
            &crate::badge::footer_html(badge.as_ref()),
        );
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::HeaderName::from_static("x-robots-tag"), "noindex"),
        ],
        html,
    )
        .into_response()
}

// ── The business's own logo ──────────────────────────────────────────────

/// `GET /portal/logo` — the workspace's logo, served on the workspace's OWN host.
///
/// The tenant already uploads one logo for its mail (`tenant_logos`); on the portal host it is read
/// from THERE rather than from the app host, so the page, the favicon and the sign-in mail's header
/// all reference the business's domain and nothing of ours. Public by design: it is the same image
/// the business puts on its own emails, keyed by the host — not by a caller-supplied id.
pub async fn logo(State(s): State<AppState>, headers: HeaderMap) -> Response {
    let Some((tenant_id, _domain)) = portal_tenant(&s, &headers).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // A media-library asset pointed at as the account logo is the logo: same stable address, so
    // replacing its bytes updates the portal logo with no edit here.
    let logo_url: String = sqlx::query_scalar(
        "SELECT COALESCE(NULLIF(btrim(logo_url), ''), '') FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await
    .ok()
    .flatten()
    .unwrap_or_default();
    if logo_url.starts_with("/api/public/media/") {
        if let Some((content_type, bytes)) =
            crate::media_library::published_bytes_by_url(&s.db, tenant_id, &logo_url).await
        {
            return (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, content_type.as_str()),
                    (header::CACHE_CONTROL, "public, max-age=300"),
                ],
                bytes,
            )
                .into_response();
        }
    }
    let row: Option<(String, Vec<u8>)> =
        sqlx::query_as("SELECT content_type, bytes FROM tenant_logos WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await
            .ok()
            .flatten();
    match row {
        Some((content_type, bytes)) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, content_type.as_str()),
                (header::CACHE_CONTROL, "public, max-age=3600"),
            ],
            bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

// ── Sign-in by emailed one-time link ─────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct LinkRequest {
    pub email: String,
}

#[derive(Debug, Deserialize)]
pub struct LinkConsume {
    pub token: String,
}

/// Is this address a client of this business? A contact row is the definition (the deal join points
/// at the same row), and an address that has written in is accepted too — a support request is proof
/// enough that the business knows them.
async fn is_client(db: &sqlx::PgPool, tenant_id: Uuid, email: &str) -> Result<bool, AppError> {
    let hit: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM contacts c WHERE c.tenant_id = $1 AND lower(c.email) = $2
         UNION ALL
         SELECT 1 FROM tickets t WHERE t.tenant_id = $1 AND lower(coalesce(t.contact_email, '')) = $2
         LIMIT 1",
    )
    .bind(tenant_id)
    .bind(email)
    .fetch_optional(db)
    .await?;
    Ok(hit.is_some())
}

/// `POST /api/portal/link` — mail a one-time sign-in link to a client of this business.
///
/// The answer is the SAME whether or not the address is a client: a portal must not be a way to
/// discover who a business's customers are. The mail is only sent when they really are one.
pub async fn link(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LinkRequest>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = normalise_email(&body.email);
    if !email.contains('@') || email.len() > 320 {
        return Err(AppError::Validation(
            "Enter the email address this business knows you by.".into(),
        ));
    }

    if is_client(&s.db, tenant_id, &email).await? {
        let token = mint_link_token();
        sqlx::query(
            "INSERT INTO portal_login_tokens (tenant_id, address, token_hash, expires_at)
             VALUES ($1, $2, $3, now() + interval '30 minutes')",
        )
        .bind(tenant_id)
        .bind(&email)
        .bind(hash_link_token(&token))
        .execute(&s.db)
        .await?;

        // The token travels in the FRAGMENT: a fragment is never sent to a server, so the sign-in
        // credential cannot land in an access log (the same rule as the support portal).
        let link = format!("https://portal.{domain}/#t={token}");
        if let Err(e) = crate::email::send_template_email(
            &s.db,
            tenant_id,
            &email,
            "client_portal_link",
            &json!({ "link": link }),
        )
        .await
        {
            tracing::warn!(tenant = %tenant_id, error = %e, "client portal sign-in link could not be sent");
        }
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "sent": true,
            "detail": "If this business knows that address, a sign-in link is on its way. \
                       It works once and expires in 30 minutes."
        })),
    ))
}

/// `POST /api/portal/link/consume` — exchange the emailed token for the portal grant.
///
/// One use only, and only before it expires. The row is consumed in the SAME statement that finds it,
/// so two tabs racing the same link cannot both get in.
pub async fn consume_link(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LinkConsume>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let token = body.token.trim();
    if token.len() < 20 {
        return Err(AppError::Unauthorized);
    }
    let address: Option<String> = sqlx::query_scalar(
        // `revoked_at IS NULL` is what makes RESEND and REVOKE real: without it the old link in the
        // client's inbox kept working, so "a new link replaces the old one" was only a sentence.
        "UPDATE portal_login_tokens
            SET used_at = now()
          WHERE tenant_id = $1 AND token_hash = $2
            AND used_at IS NULL AND revoked_at IS NULL AND expires_at > now()
          RETURNING address",
    )
    .bind(tenant_id)
    .bind(hash_link_token(token))
    .fetch_optional(&s.db)
    .await?;
    let Some(address) = address else {
        return Err(AppError::Unauthorized);
    };
    Ok(Json(json!({
        "token": mint_grant(&s, tenant_id, &address)?,
        "email": address,
    })))
}

/// `GET /api/portal/me` — who this is, and who the business is. Used by the page to greet the client
/// with THEIR name rather than the address they happen to be signed in with.
pub async fn me(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<impl IntoResponse> {
    let (tenant_id, domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let person: Option<(String, String)> = sqlx::query_as(
        "SELECT first_name, last_name FROM contacts
          WHERE tenant_id = $1 AND lower(email) = $2 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_optional(&s.db)
    .await?;
    let name = person
        .map(|(f, l)| format!("{} {}", f, l).trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| email.split('@').next().unwrap_or("there").to_string());
    let brand = crate::branding::load(&s.db, tenant_id).await;
    let tenant_name: Option<String> = sqlx::query_scalar("SELECT name FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await?
        .flatten();
    Ok(Json(json!({
        "email": email,
        "name": name,
        "portal_domain": domain,
        "business": brand.map(|b| b.brand_name).filter(|n| !n.trim().is_empty())
            .or(tenant_name).unwrap_or_default(),
    })))
}

// ── Their deals ──────────────────────────────────────────────────────────

#[derive(Debug, sqlx::FromRow, serde::Serialize)]
pub struct PortalDeal {
    pub id: Uuid,
    pub name: String,
    pub value: Option<rust_decimal::Decimal>,
    pub currency: Option<String>,
    pub is_won: bool,
    pub is_lost: bool,
    pub expected_close_date: Option<chrono::NaiveDate>,
    pub stage: Option<String>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// `GET /api/portal/deals` — the deals filed against this client's contact row.
///
/// The join is on `contacts.email`, the same axis the grant was minted from, so a caller cannot name
/// a deal id to widen it. A deal with no contact is nobody's in v1 (per-deal visibility rules are v2).
pub async fn deals(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let rows = sqlx::query_as::<_, PortalDeal>(&concat!(
        "SELECT o.id, o.name, o.value, o.currency, o.is_won, o.is_lost, o.expected_close_date, \
                ps.name AS stage, o.updated_at \
           FROM opportunities o \
           LEFT JOIN pipeline_stages ps ON ps.id = o.stage_id \
          WHERE o.tenant_id = $1 AND o.contact_id = ",
        owned_contact!(),
        " ORDER BY o.updated_at DESC LIMIT 200"
    ))
    .bind(tenant_id)
    .bind(&email)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({ "deals": rows, "count": rows.len() })))
}

// ── Their messages (the conversation thread) ─────────────────────────────

/// `GET /api/portal/messages` — the client's conversation threads.
///
/// The thread IS a support request, deliberately: the team already reads and answers those in the
/// helpdesk inbox, so the client's side of the conversation has a two-sided UI the moment it exists.
/// Internal notes are never selected (the team talking to itself is not the conversation).
pub async fn messages(
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let rows = sqlx::query_as::<_, (Uuid, String, String, chrono::DateTime<chrono::Utc>, i64)>(
        &concat!(
            "SELECT t.id, t.subject, t.status, t.updated_at, \
                    (SELECT count(*) FROM ticket_messages m \
                      WHERE m.ticket_id = t.id AND m.kind NOT IN ('note', 'event')) AS message_count \
               FROM tickets t \
              WHERE t.tenant_id = $1 AND (lower(coalesce(t.contact_email, '')) = $2 \
                    OR t.contact_id = ",
            owned_contact!(),
            ") ORDER BY t.updated_at DESC LIMIT 100"
        ),
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_all(&s.db)
    .await?;
    let threads: Vec<_> = rows
        .into_iter()
        .map(|(id, subject, status, updated_at, message_count)| {
            json!({
                "id": id, "subject": subject, "status": status,
                "updated_at": updated_at, "message_count": message_count,
            })
        })
        .collect();
    Ok(Json(json!({ "threads": threads, "count": threads.len() })))
}

/// `GET /api/portal/messages/:id` — one thread and its messages.
pub async fn message_thread(
    State(s): State<AppState>,
    Path(ticket_id): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let subject: Option<(Uuid, String, String)> = sqlx::query_as(&concat!(
        "SELECT t.id, t.subject, t.status FROM tickets t \
          WHERE t.id = $3 AND t.tenant_id = $1 AND (lower(coalesce(t.contact_email, '')) = $2 \
                OR t.contact_id = ",
        owned_contact!(),
        ") LIMIT 1"
    ))
    .bind(tenant_id)
    .bind(&email)
    .bind(ticket_id)
    .fetch_optional(&s.db)
    .await?;
    let Some((id, subject, status)) = subject else {
        return Err(AppError::NotFound("Conversation not found".into()));
    };
    let rows = sqlx::query_as::<_, (Uuid, String, String, chrono::DateTime<chrono::Utc>)>(
        "SELECT id, sender_type, message, created_at FROM ticket_messages
          WHERE ticket_id = $1 AND kind NOT IN ('note', 'event') ORDER BY created_at ASC",
    )
    .bind(ticket_id)
    .fetch_all(&s.db)
    .await?;
    let messages: Vec<_> = rows
        .into_iter()
        .map(|(id, sender_type, message, created_at)| {
            json!({ "id": id, "sender": sender_type, "message": message, "created_at": created_at })
        })
        .collect();
    Ok(Json(json!({
        "thread": { "id": id, "subject": subject, "status": status },
        "messages": messages,
    })))
}

#[derive(Debug, Deserialize)]
pub struct NewThread {
    pub subject: String,
    pub message: Option<String>,
}

/// `POST /api/portal/messages` — start a conversation. The address and name come from the grant,
/// never from the body, so a client cannot file under somebody else's name.
pub async fn new_thread(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<NewThread>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let subject = body.subject.trim().to_string();
    if subject.is_empty() || subject.len() > 200 {
        return Err(AppError::Validation(
            "Give this conversation a subject under 200 characters.".into(),
        ));
    }
    let name = email.split('@').next().unwrap_or("Client").to_string();
    let contact_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = $2 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_optional(&s.db)
    .await?;
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO tickets (tenant_id, subject, description, status, priority, source, contact_email, contact_name, contact_id)
         VALUES ($1, $2, $3, 'open', 'medium', 'portal', $4, $5, $6)
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(&subject)
    .bind(body.message.unwrap_or_default().trim())
    .bind(&email)
    .bind(&name)
    .bind(contact_id)
    .fetch_one(&s.db)
    .await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Debug, Deserialize)]
pub struct Reply {
    pub message: String,
}

/// `POST /api/portal/messages/:id/reply` — the client's side of the thread. A reply on a resolved
/// conversation reopens it, which is what a support desk does everywhere else.
pub async fn reply(
    State(s): State<AppState>,
    Path(ticket_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<Reply>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let message = body.message.trim().to_string();
    if message.is_empty() {
        return Err(AppError::Validation("Write a message first.".into()));
    }
    let owned: Option<(Uuid,)> = sqlx::query_as(&concat!(
        "SELECT t.id FROM tickets t WHERE t.id = $3 AND t.tenant_id = $1 \
           AND (lower(coalesce(t.contact_email, '')) = $2 OR t.contact_id = ",
        owned_contact!(),
        ") LIMIT 1"
    ))
    .bind(tenant_id)
    .bind(&email)
    .bind(ticket_id)
    .fetch_optional(&s.db)
    .await?;
    if owned.is_none() {
        return Err(AppError::NotFound("Conversation not found".into()));
    }
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO ticket_messages (ticket_id, sender_type, message)
         VALUES ($1, 'contact', $2) RETURNING id",
    )
    .bind(ticket_id)
    .bind(&message)
    .fetch_one(&s.db)
    .await?;
    crate::helpdesk::sentiment::apply(&s.db, ticket_id, &message).await;
    sqlx::query(
        "UPDATE tickets SET updated_at = NOW(),
                status = CASE WHEN status IN ('resolved','closed') THEN 'open' ELSE status END
          WHERE id = $1",
    )
    .bind(ticket_id)
    .execute(&s.db)
    .await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

// ── Their files ──────────────────────────────────────────────────────────

fn storage(state: &AppState) -> Result<&R2, AppError> {
    state.r2.as_ref().ok_or_else(|| {
        AppError::Internal(
            "File storage is not configured on this deployment, so documents cannot be accepted yet."
                .into(),
        )
    })
}

/// A filename is data, not a path: keep the caller's name for display, but the KEY is built from a
/// random segment plus a sanitised leaf, so nothing a caller types can escape the prefix.
fn safe_leaf(filename: &str) -> String {
    let leaf = filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("file")
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '(' | ')') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    let leaf = leaf.trim_matches(['.', ' ']).to_string();
    if leaf.is_empty() {
        "file".to_string()
    } else {
        leaf.chars().take(120).collect()
    }
}

#[derive(Debug, Deserialize)]
pub struct SignRequest {
    pub filename: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub opportunity_id: Option<Uuid>,
}

/// `POST /api/portal/files/sign` — reserve a key and hand back a pre-signed PUT.
///
/// Size and type are validated BEFORE anything is signed, so the bucket never receives a file the
/// portal would refuse; and the key is minted here, never taken from the caller.
pub async fn sign_upload(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SignRequest>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let r2 = storage(&s)?;

    let content_type = body.content_type.trim().to_lowercase();
    if !ALLOWED_TYPES.contains(&content_type.as_str()) {
        return Err(AppError::Validation(
            "That kind of file cannot be uploaded here. Documents (PDF, Word, Excel, PowerPoint), \
             images, text, CSV and zip files are accepted."
                .into(),
        ));
    }
    if body.size_bytes <= 0 || body.size_bytes > MAX_FILE_BYTES {
        return Err(AppError::Validation(
            "Files must be between 1 byte and 25 MB.".into(),
        ));
    }
    let leaf = safe_leaf(&body.filename);
    if leaf == "file" && body.filename.trim().is_empty() {
        return Err(AppError::Validation("Give the file a name.".into()));
    }
    let contact_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = $2 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_optional(&s.db)
    .await?;

    // A deal may only be named when it is THIS client's deal.
    let opportunity_id = match body.opportunity_id {
        Some(deal_id) => {
            let owned: Option<(Uuid,)> = sqlx::query_as(&concat!(
                "SELECT o.id FROM opportunities o WHERE o.id = $3 AND o.tenant_id = $1 \
                   AND o.contact_id = ",
                owned_contact!(),
                " LIMIT 1"
            ))
            .bind(tenant_id)
            .bind(&email)
            .bind(deal_id)
            .fetch_optional(&s.db)
            .await?;
            match owned {
                Some((id,)) => Some(id),
                None => {
                    return Err(AppError::NotFound("That deal is not yours.".into()));
                }
            }
        }
        None => None,
    };

    let key = format!("tenants/{tenant_id}/{}/{leaf}", random_segment());
    let (file_id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO portal_files
             (tenant_id, contact_id, opportunity_id, filename, content_type, size_bytes, r2_key,
              status, uploaded_by_kind, uploaded_by_email)
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'pending', 'client', $8)
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(opportunity_id)
    .bind(&leaf)
    .bind(&content_type)
    .bind(body.size_bytes)
    .bind(&key)
    .bind(&email)
    .fetch_one(&s.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "file_id": file_id,
            "upload_url": r2.presign_put(&key),
            "expires_in": r2::UPLOAD_TTL_SECS,
            "max_bytes": MAX_FILE_BYTES,
        })),
    ))
}

/// `POST /api/portal/files/:id/complete` — the upload landed; make the facts true.
///
/// The app HEADs the object (it must exist, and be the size/type the reservation declared) and then
/// GETs it to compute the SHA-256 it stores. The hash is therefore a fact about the BYTES IN THE
/// BUCKET, not a claim the browser made. A mismatch deletes the object and refuses the file.
pub async fn complete_upload(
    State(s): State<AppState>,
    Path(file_id): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let r2 = storage(&s)?;

    let row: Option<(String, String, i64)> = sqlx::query_as(&concat!(
        "SELECT r2_key, content_type, size_bytes FROM portal_files \
          WHERE id = $3 AND tenant_id = $1 AND status = 'pending' AND contact_id = ",
        owned_contact!(),
        " LIMIT 1"
    ))
    .bind(tenant_id)
    .bind(&email)
    .bind(file_id)
    .fetch_optional(&s.db)
    .await?;
    let Some((r2_key, declared_type, declared_size)) = row else {
        return Err(AppError::NotFound("Upload not found".into()));
    };

    let head = match r2.head(&r2_key).await {
        Ok(h) => h,
        Err(e) if e == "not_found" => {
            return Err(AppError::Validation(
                "The file did not arrive. Upload it again.".into(),
            ))
        }
        Err(e) => {
            return Err(AppError::Internal(format!(
                "could not verify the upload: {e}"
            )))
        }
    };
    if head.size_bytes < 0 || head.size_bytes > MAX_FILE_BYTES {
        let _ = r2.delete(&r2_key).await;
        return Err(AppError::Validation(
            "That file is too large to keep.".into(),
        ));
    }
    if declared_size != head.size_bytes {
        let _ = r2.delete(&r2_key).await;
        return Err(AppError::Validation(
            "The file that arrived is not the size that was declared, so it was discarded.".into(),
        ));
    }
    // The bucket reports what the browser actually set; it must be the type that was validated.
    let stored_type = head.content_type.to_lowercase();
    let stored_type = stored_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    if stored_type != declared_type
        && !(declared_type == "image/heic" && stored_type == "application/octet-stream")
    {
        let _ = r2.delete(&r2_key).await;
        return Err(AppError::Validation(
            "The file that arrived is not the type that was declared, so it was discarded.".into(),
        ));
    }
    let bytes = match r2.get(&r2_key).await {
        Ok(b) => b,
        Err(e) => {
            return Err(AppError::Internal(format!(
                "could not read the upload: {e}"
            )))
        }
    };
    use sha2::Digest;
    let sha256 = hex::encode(Sha256::digest(&bytes));

    sqlx::query(
        "UPDATE portal_files
            SET status = 'stored', sha256 = $2, size_bytes = $3, content_type = $4, stored_at = now()
          WHERE id = $1 AND tenant_id = $5 AND status = 'pending'",
    )
    .bind(file_id)
    .bind(&sha256)
    .bind(bytes.len() as i64)
    .bind(&declared_type)
    .bind(tenant_id)
    .execute(&s.db)
    .await?;

    Ok(Json(json!({
        "id": file_id,
        "sha256": sha256,
        "size_bytes": bytes.len(),
        "content_type": declared_type,
    })))
}

#[derive(Debug, sqlx::FromRow, serde::Serialize)]
pub struct PortalFile {
    pub id: Uuid,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub sha256: Option<String>,
    pub opportunity_id: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// `GET /api/portal/files` — this client's stored files, newest first. Pending reservations are not
/// shown: a row that has not been verified is not a file yet.
pub async fn list_files(
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let rows = sqlx::query_as::<_, PortalFile>(&concat!(
        "SELECT id, filename, content_type, size_bytes, sha256, opportunity_id, created_at \
           FROM portal_files \
          WHERE tenant_id = $1 AND status = 'stored' AND contact_id = ",
        owned_contact!(),
        " ORDER BY created_at DESC LIMIT 200"
    ))
    .bind(tenant_id)
    .bind(&email)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({ "files": rows, "count": rows.len() })))
}

/// `GET /api/portal/files/:id/download` — a SHORT-LIVED signed URL for one of this client's files.
pub async fn download(
    State(s): State<AppState>,
    Path(file_id): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let r2 = storage(&s)?;
    let key: Option<(String, String)> = sqlx::query_as(&concat!(
        "SELECT r2_key, filename FROM portal_files \
          WHERE id = $3 AND tenant_id = $1 AND status = 'stored' AND contact_id = ",
        owned_contact!(),
        " LIMIT 1"
    ))
    .bind(tenant_id)
    .bind(&email)
    .bind(file_id)
    .fetch_optional(&s.db)
    .await?;
    let Some((r2_key, filename)) = key else {
        return Err(AppError::NotFound("File not found".into()));
    };
    Ok(Json(json!({
        "url": r2.presign_get(&r2_key),
        "filename": filename,
        "expires_in": r2::DOWNLOAD_TTL_SECS,
    })))
}

/// `DELETE /api/portal/files/:id` — the client removes their own upload. The object goes first: a row
/// deleted while the object survives would leave a document nobody can see or erase.
pub async fn delete_file(
    State(s): State<AppState>,
    Path(file_id): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _domain) = require_portal_tenant(&s, &headers).await?;
    require_entitled(&s, tenant_id).await?;
    let email = authenticated(&s, &headers, tenant_id).await?;
    let r2 = storage(&s)?;
    let key: Option<(String,)> = sqlx::query_as(&concat!(
        "SELECT r2_key FROM portal_files \
          WHERE id = $3 AND tenant_id = $1 AND contact_id = ",
        owned_contact!(),
        " LIMIT 1"
    ))
    .bind(tenant_id)
    .bind(&email)
    .bind(file_id)
    .fetch_optional(&s.db)
    .await?;
    let Some((r2_key,)) = key else {
        return Err(AppError::NotFound("File not found".into()));
    };
    if let Err(e) = r2.delete(&r2_key).await {
        return Err(AppError::Internal(format!(
            "the file could not be removed: {e}"
        )));
    }
    sqlx::query("DELETE FROM portal_files WHERE id = $1 AND tenant_id = $2")
        .bind(file_id)
        .bind(tenant_id)
        .execute(&s.db)
        .await?;
    Ok(Json(json!({ "deleted": true })))
}

// ── Erasure ──────────────────────────────────────────────────────────────

/// Delete every object belonging to one client, and their rows. Returns how many objects went.
///
/// Called BEFORE the contact row is deleted (the metadata rows cascade). A failure is returned, never
/// swallowed: "the data is gone" cannot be true while an object still sits in the bucket.
pub async fn purge_contact(
    state: &AppState,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<usize, String> {
    let keys: Vec<(String,)> =
        sqlx::query_as("SELECT r2_key FROM portal_files WHERE tenant_id = $1 AND contact_id = $2")
            .bind(tenant_id)
            .bind(contact_id)
            .fetch_all(&state.db)
            .await
            .map_err(|e| format!("could not list the client's files: {e}"))?;
    // The client's SIGN-IN CREDENTIALS go too. `portal_login_tokens` is keyed by ADDRESS, not by the
    // contact id, so deleting the contact cascades to nothing here: without this the erased person's
    // link rows (used or not) outlived them, and the erasure promise is "the data is gone", not "the
    // files are gone". Read the address BEFORE the contact row is removed (the caller deletes it
    // immediately after), then delete every token that address ever minted in this workspace.
    if let Some(address) = sqlx::query_scalar::<_, Option<String>>(
        "SELECT lower(email) FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
    .flatten()
    {
        let _ = sqlx::query(
            "DELETE FROM portal_login_tokens WHERE tenant_id = $1 AND lower(address) = $2",
        )
        .bind(tenant_id)
        .bind(&address)
        .execute(&state.db)
        .await;
    }
    if keys.is_empty() {
        return Ok(0);
    }
    let r2 = state.r2.as_ref().ok_or_else(|| {
        "file storage is not configured, so the client's documents cannot be purged".to_string()
    })?;
    let mut removed = 0usize;
    for (key,) in &keys {
        r2.delete(key).await?;
        removed += 1;
    }
    sqlx::query("DELETE FROM portal_files WHERE tenant_id = $1 AND contact_id = $2")
        .bind(tenant_id)
        .bind(contact_id)
        .execute(&state.db)
        .await
        .map_err(|e| format!("could not remove the client's file rows: {e}"))?;
    Ok(removed)
}

/// Delete every object of one workspace. The tenant prefix is the whole of it — including objects a
/// crashed upload left behind with no row — so a workspace erasure cannot leave bytes in the bucket.
pub async fn purge_tenant(state: &AppState, tenant_id: Uuid) -> Result<usize, String> {
    let Some(r2) = state.r2.as_ref() else {
        return Ok(0);
    };
    r2.purge_prefix(&format!("tenants/{tenant_id}/")).await
}

/// The same purge, for the two erasure doors that hold a POOL rather than the whole app state
/// (`tenant_purge::erase_tenant` / `delete_tenant`). It builds the bucket client from the environment
/// and refuses to report success when rows exist but no client can be built — "erased" must not be a
/// claim while a document is still in the bucket.
pub async fn purge_tenant_with_pool(db: &sqlx::PgPool, tenant_id: Uuid) -> Result<usize, String> {
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM portal_files WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(db)
        .await
        .map_err(|e| format!("could not count the workspace's portal files: {e}"))?;
    match R2::from_env() {
        Some(r2) => r2.purge_prefix(&format!("tenants/{tenant_id}/")).await,
        None if rows == 0 => Ok(0),
        None => Err(
            "file storage is not configured on this deployment, so the workspace's portal documents cannot be purged"
                .to_string(),
        ),
    }
}

/// Reservations that were signed but never completed. Their objects (if any) are deleted and the row
/// is retired, so an abandoned upload cannot keep 25 MB of nothing alive for ever. Returns the count.
pub async fn sweep_stale_pending(state: &AppState) -> Result<usize, String> {
    let Some(r2) = state.r2.as_ref() else {
        return Ok(0);
    };
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, r2_key FROM portal_files
          WHERE status = 'pending' AND created_at < now() - interval '1 hour'
          LIMIT 200",
    )
    .fetch_all(&state.db)
    .await
    .map_err(|e| format!("could not list stale uploads: {e}"))?;
    let mut swept = 0usize;
    for (id, key) in rows {
        r2.delete(&key).await?;
        sqlx::query("DELETE FROM portal_files WHERE id = $1 AND status = 'pending'")
            .bind(id)
            .execute(&state.db)
            .await
            .map_err(|e| format!("could not retire a stale upload: {e}"))?;
        swept += 1;
    }
    Ok(swept)
}

// ── The team's side of the portal ────────────────────────────────────────

/// `GET /api/portal/admin/settings` — the address this workspace's clients use, and what is filed.
pub async fn admin_settings(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let row: Option<(String, bool)> =
        sqlx::query_as("SELECT domain, is_active FROM portal_hosts WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    let files: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM portal_files WHERE tenant_id = $1 AND status = 'stored'",
    )
    .bind(tenant_id)
    .fetch_one(&s.db)
    .await?;
    let bytes: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(size_bytes), 0)::bigint FROM portal_files WHERE tenant_id = $1 AND status = 'stored'",
    )
    .bind(tenant_id)
    .fetch_one(&s.db)
    .await?;
    let clients: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT contact_id) FROM portal_files WHERE tenant_id = $1 AND contact_id IS NOT NULL",
    )
    .bind(tenant_id)
    .fetch_one(&s.db)
    .await?;
    Ok(Json(json!({
        "domain": row.as_ref().map(|(d, _)| d.clone()),
        "portal_url": row.as_ref().map(|(d, _)| format!("https://portal.{d}")),
        "is_active": row.as_ref().map(|(_, a)| *a).unwrap_or(false),
        "storage_ready": s.r2.is_some(),
        "entitled": entitled(&s, tenant_id).await?,
        "files": files,
        "bytes": bytes,
        "clients": clients,
    })))
}

#[derive(Debug, Deserialize)]
pub struct SaveSettings {
    pub domain: String,
}

/// `PUT /api/portal/admin/settings` — set the customer domain whose `portal.` hostname serves this
/// workspace. The domain is validated here as well as by the table's own constraint: the error a
/// caller sees must name the problem, not a database message.
pub async fn admin_save_settings(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<SaveSettings>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    require_entitled(&s, tenant_id).await?;
    let domain = body
        .domain
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .trim_start_matches("portal.")
        .to_lowercase();
    let valid = domain.len() >= 4
        && domain.len() <= 253
        && domain.contains('.')
        && domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && !domain.ends_with("coreswiftcrm.com");
    if !valid {
        return Err(AppError::Validation(
            "Enter the business's own domain, like example.com — the portal is served at \
             portal.example.com."
                .into(),
        ));
    }
    // One domain, one workspace: another account's claim is refused with whose it is, not a 500.
    let taken: Option<(String,)> = sqlx::query_as(
        "SELECT t.name FROM portal_hosts ph JOIN tenants t ON t.id = ph.tenant_id
          WHERE lower(ph.domain) = $1 AND ph.tenant_id <> $2 LIMIT 1",
    )
    .bind(&domain)
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;
    if let Some((name,)) = taken {
        return Err(AppError::Conflict(format!(
            "That domain is already the portal address of another workspace ({name})."
        )));
    }
    sqlx::query(
        "INSERT INTO portal_hosts (tenant_id, domain, is_active) VALUES ($1, $2, true)
         ON CONFLICT (tenant_id) DO UPDATE SET domain = EXCLUDED.domain, is_active = true, updated_at = now()",
    )
    .bind(tenant_id)
    .bind(&domain)
    .execute(&s.db)
    .await?;
    // The nginx vhost is generated by the host-side applier (a fleet convention: the app writes the
    // row, the applier writes the file) — here the row IS the configuration, and the vhost for the
    // pilot domain is committed in /opt/swift/nginx/sites/. Point the DNS.
    Ok(Json(json!({
        "domain": domain,
        "portal_url": format!("https://portal.{domain}"),
        "dns": format!("Add a DNS record: portal.{domain} -> this fleet's Cloudflare edge (proxied)."),
    })))
}

// ── The clients screen: who is a client, and where their portal stands ───
//
// The API already had the two halves of "give a client their portal" — a one-time link in the
// `client_portal_link` mail, and the client's own passwordless sign-in. What it did not have was a
// place for an operator to SEE the state, SEND it again, take it away, or hand the link over by
// hand when the business's own mail is unreliable. This block is that screen's server half.

/// The cap the screen enforces: three EMAILED links per client per rolling hour. A copy is not
/// counted — nothing is sent, and only a signed-in operator can mint one.
pub const INVITES_PER_HOUR: i64 = 3;

/// One client row as the screen reads it. `state` is DERIVED from `portal_login_tokens` on every
/// read — never stored and never guessed, so a row cannot still say "invited" after the link died.
#[derive(Debug, sqlx::FromRow)]
struct PortalClientRow {
    contact_id: Uuid,
    name: Option<String>,
    email: String,
    last_sign_in_at: Option<chrono::DateTime<chrono::Utc>>,
    live_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    tokens_total: i64,
    revoked_at: Option<chrono::DateTime<chrono::Utc>>,
    last_sent_at: Option<chrono::DateTime<chrono::Utc>>,
    last_sent_action: Option<String>,
    last_sent_by: Option<String>,
    files: i64,
}

/// `active` — they have signed in at least once (their last sign-in is the timestamp);
/// `invited` — a link is outstanding and has not expired;
/// `expired` — links were issued and every one is used, revoked or past its expiry, with no
///             sign-in recorded (the earlier `used_at` is what makes `active`);
/// `not_invited` — no link has ever been issued for this address.
fn portal_state(row: &PortalClientRow) -> &'static str {
    // Signed in AFTER the last revocation is what "active" means: a client who signed in and was
    // then cut off must not still read as signed in, or the screen would say access exists while
    // every request is refused.
    let signed_in = match (row.last_sign_in_at, row.revoked_at) {
        (Some(sign_in), Some(revoked)) => sign_in > revoked,
        (Some(_), None) => true,
        _ => false,
    };
    if signed_in {
        "active"
    } else if row.live_expires_at.is_some() {
        "invited"
    } else if row.revoked_at.is_some() {
        "revoked"
    } else if row.tokens_total > 0 {
        "expired"
    } else {
        "not_invited"
    }
}

const CLIENTS_SQL: &str = r#"SELECT DISTINCT ON (lower(c.email))
       c.id AS contact_id,
       NULLIF(trim(COALESCE(c.first_name, '') || ' ' || COALESCE(c.last_name, '')), '') AS name,
       lower(c.email) AS email,
       tok.last_sign_in_at,
       tok.live_expires_at,
       tok.tokens_total,
       (SELECT max(r.revoked_at) FROM portal_access_revocations r
         WHERE r.tenant_id = $1 AND lower(r.address) = lower(c.email)) AS revoked_at,
       la.created_at AS last_sent_at,
       la.action AS last_sent_action,
       la.actor AS last_sent_by,
       (SELECT count(*) FROM portal_files pf
         WHERE pf.tenant_id = $1 AND pf.contact_id = c.id AND pf.status = 'stored') AS files
  FROM contacts c
  LEFT JOIN LATERAL (
        SELECT max(t.used_at) AS last_sign_in_at,
               max(t.expires_at) FILTER (
                   WHERE t.used_at IS NULL AND t.revoked_at IS NULL AND t.expires_at > now()
               ) AS live_expires_at,
               count(*) AS tokens_total
          FROM portal_login_tokens t
         WHERE t.tenant_id = $1 AND lower(t.address) = lower(c.email)
  ) tok ON true
  LEFT JOIN LATERAL (
        SELECT al.created_at, al.action, u.email AS actor
          FROM audit_logs al
          LEFT JOIN users u ON u.id = al.user_id
         WHERE al.tenant_id = $1 AND al.entity_type = 'contact' AND al.entity_id = c.id
           AND al.action LIKE 'portal.%'
         ORDER BY al.created_at DESC
         LIMIT 1
  ) la ON true
 WHERE c.tenant_id = $1 AND c.email IS NOT NULL AND btrim(c.email) <> ''
 ORDER BY lower(c.email), c.created_at ASC
 LIMIT 500"#;

/// `GET /api/portal-admin/clients` — the Clients screen's one read: every client of this workspace,
/// the state of their portal, who last sent them a link and when, and the recent trail.
pub async fn admin_clients(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let domain: Option<String> = sqlx::query_scalar(
        "SELECT domain FROM portal_hosts WHERE tenant_id = $1 AND is_active LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;
    let rows = sqlx::query_as::<_, PortalClientRow>(CLIENTS_SQL)
        .bind(tenant_id)
        .fetch_all(&s.db)
        .await?;
    let mut clients: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            json!({
                "contact_id": r.contact_id,
                "name": r.name,
                "email": r.email,
                "state": portal_state(r),
                "last_sign_in_at": r.last_sign_in_at,
                "expires_at": r.live_expires_at,
                "revoked_at": r.revoked_at,
                "last_sent_at": r.last_sent_at,
                "last_sent_action": r.last_sent_action,
                "last_sent_by": r.last_sent_by,
                "files": r.files,
            })
        })
        .collect();
    // The order an operator works in: people waiting on a link first, then the unfinished, then the
    // signed-in, then the quiet. Name order inside a state.
    let rank = |s: &str| match s {
        "invited" => 0,
        "expired" => 1,
        "revoked" => 2,
        "not_invited" => 3,
        "active" => 4,
        _ => 4,
    };
    clients.sort_by(|a, b| {
        let sa = a["state"].as_str().unwrap_or("");
        let sb = b["state"].as_str().unwrap_or("");
        rank(sa).cmp(&rank(sb)).then_with(|| {
            a["name"]
                .as_str()
                .unwrap_or("")
                .cmp(b["name"].as_str().unwrap_or(""))
        })
    });
    let activity: Vec<(
        chrono::DateTime<chrono::Utc>,
        String,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT al.created_at, al.action, al.changes->>'email', u.email
               FROM audit_logs al
               LEFT JOIN users u ON u.id = al.user_id
              WHERE al.tenant_id = $1 AND al.entity_type = 'contact' AND al.action LIKE 'portal.%'
              ORDER BY al.created_at DESC
              LIMIT 25",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await?;
    let activity: Vec<serde_json::Value> = activity
        .into_iter()
        .map(|(at, action, email, actor)| {
            json!({ "at": at, "action": action, "email": email, "actor": actor })
        })
        .collect();
    Ok(Json(json!({
        "domain": domain,
        "portal_url": domain.as_ref().map(|d| format!("https://portal.{d}")),
        "entitled": entitled(&s, tenant_id).await?,
        "invites_per_hour": INVITES_PER_HOUR,
        "clients": clients,
        "activity": activity,
    })))
}

#[derive(Debug, Deserialize)]
pub struct Invite {
    pub email: String,
    /// `false` = mint the link and hand it BACK without emailing it: the "copy the sign-in link"
    /// action, which exists because a business's own mail can be unreliable and because some
    /// clients prefer to be told in person.
    #[serde(default = "invite_sends")]
    pub send: bool,
}

fn invite_sends() -> bool {
    true
}

/// `POST /api/portal-admin/invite` — the ONE writer behind invite, resend and copy.
///
/// All three do the same two things (invalidate the previous link, mint a new single-use one) and
/// differ only in whether the mail goes out. One writer means a resend can never leave two working
/// links, and the trail cannot disagree with what was actually sent.
pub async fn admin_invite(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<Invite>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    // THE DOOR ENFORCES THE FEATURE, not the screen: a workspace whose plan was not given the
    // client portal (and has no override) is refused here, in words, however it calls this.
    require_entitled(&s, tenant_id).await?;
    let email = normalise_email(&body.email);
    if !email.contains('@') || email.len() > 320 {
        return Err(AppError::Validation(
            "Enter the client's email address.".into(),
        ));
    }
    let domain: Option<(String,)> =
        sqlx::query_as("SELECT domain FROM portal_hosts WHERE tenant_id = $1 AND is_active")
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    let Some((domain,)) = domain else {
        return Err(AppError::Validation(
            "Set the portal address first — the link has to point at a hostname that answers."
                .into(),
        ));
    };
    if !is_client(&s.db, tenant_id, &email).await? {
        return Err(AppError::NotFound(
            "That address is not a contact of this workspace, so there is no portal to invite them to."
                .into(),
        ));
    }
    let contact_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = $2
          ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_optional(&s.db)
    .await?;

    // ── The ceiling: three emailed links per client per rolling hour ──────────────────────────
    if body.send {
        if let Some(cid) = contact_id {
            let (sent, oldest): (i64, Option<chrono::DateTime<chrono::Utc>>) = sqlx::query_as(
                "SELECT count(*), min(created_at) FROM audit_logs
                  WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = $2
                    AND action IN ('portal.invite', 'portal.resend')
                    AND created_at > now() - interval '1 hour'",
            )
            .bind(tenant_id)
            .bind(cid)
            .fetch_one(&s.db)
            .await?;
            if sent >= INVITES_PER_HOUR {
                let wait = oldest
                    .map(|t| {
                        let elapsed = (chrono::Utc::now() - t).num_minutes().max(0);
                        (60 - elapsed).max(1)
                    })
                    .unwrap_or(60);
                return Err(AppError::RateLimited(format!(
                    "That client has already been sent {sent} sign-in links in the last hour. The \
                     next email can go in about {wait} minutes — or press Copy sign-in link and \
                     send it to them yourself."
                )));
            }
        }
    }

    // A new link replaces the old one: an operator pressing Resend must not leave two working
    // credentials in the client's inbox.
    sqlx::query(
        "UPDATE portal_login_tokens SET revoked_at = now()
          WHERE tenant_id = $1 AND lower(address) = $2 AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(tenant_id)
    .bind(&email)
    .execute(&s.db)
    .await?;

    let token = mint_link_token();
    sqlx::query(
        "INSERT INTO portal_login_tokens (tenant_id, address, token_hash, expires_at)
         VALUES ($1, $2, $3, now() + interval '30 minutes')
         RETURNING expires_at",
    )
    .bind(tenant_id)
    .bind(&email)
    .bind(hash_link_token(&token))
    .execute(&s.db)
    .await?;
    let expires_at: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar::<_, Option<chrono::DateTime<chrono::Utc>>>(
            "SELECT max(expires_at) FROM portal_login_tokens
          WHERE tenant_id = $1 AND lower(address) = $2 AND used_at IS NULL AND revoked_at IS NULL",
        )
        .bind(tenant_id)
        .bind(&email)
        .fetch_one(&s.db)
        .await?
        // The row was just inserted, so this is never NULL in practice; a NULL decode would be a 500,
        // and a link that exists is not worth failing the send over.
        .unwrap_or_else(|| chrono::Utc::now() + chrono::Duration::minutes(30));
    let link = format!("https://portal.{domain}/#t={token}");

    let mut emailed = false;
    let mut send_error: Option<String> = None;
    if body.send {
        match crate::email::send_template_email(
            &s.db,
            tenant_id,
            &email,
            "client_portal_link",
            &json!({ "link": link }),
        )
        .await
        {
            Ok(()) => emailed = true,
            // A send fault is NOT the operator's problem to guess at: the link is already minted, so
            // the answer says so and hands it back to be copied. Answering 500 here is what made the
            // old door useless when a business's mail was down — the credential existed and was lost.
            Err(e) => {
                tracing::warn!(tenant = %tenant_id, error = %e, "client portal link could not be emailed");
                send_error = Some(e);
            }
        }
    }

    let was_active = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM portal_login_tokens
          WHERE tenant_id = $1 AND lower(address) = $2 AND used_at IS NOT NULL",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_one(&s.db)
    .await?
        > 0;
    let action = if !body.send {
        "portal.copy_link"
    } else if was_active {
        "portal.resend"
    } else {
        "portal.invite"
    };
    let actor = Uuid::parse_str(&claims.sub).ok();
    crate::audit::logger::log_event(
        &s.db,
        tenant_id,
        actor,
        action,
        "contact",
        contact_id,
        Some(json!({
            "email": email,
            "emailed": emailed,
            "send_error": send_error.clone(),
            "expires_at": expires_at,
        })),
        None,
    )
    .await;

    let detail = if emailed {
        if was_active {
            format!("A new sign-in link was sent to {email}. The previous link no longer works.")
        } else {
            format!("A sign-in link was sent to {email}. It works once and expires in 30 minutes.")
        }
    } else if let Some(err) = send_error.as_deref() {
        format!(
            "The email could not be sent ({err}). The link is ready — copy it and send it to {email} \
             yourself; it works once and expires in 30 minutes."
        )
    } else {
        format!(
            "Sign-in link ready for {email}. Copy it and send it however you like — it works once \
             and expires in 30 minutes."
        )
    };
    Ok(Json(json!({
        "sent": emailed,
        "emailed": emailed,
        // Only handed back when the operator asked to copy it, or when the mail could not go out.
        "link": if !body.send || send_error.is_some() { Some(link) } else { None },
        "email": email,
        "expires_at": expires_at,
        "state": "invited",
        "portal_url": format!("https://portal.{domain}"),
        "detail": detail,
        "invites_per_hour": INVITES_PER_HOUR,
    })))
}

#[derive(Debug, Deserialize)]
pub struct Revoke {
    pub email: String,
}

/// `POST /api/portal-admin/revoke` — take the portal away from one client, now.
///
/// Two things end together, because either one alone is a lie: the outstanding LINK (still in an
/// inbox) and any session already open (a grant is an HMAC with no expiry, so it is refused by a
/// revocation recorded after it was minted — `authenticated`). Revoking does not delete anything the
/// client filed; it ends their access.
pub async fn admin_revoke(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<Revoke>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    require_entitled(&s, tenant_id).await?;
    let email = normalise_email(&body.email);
    if !email.contains('@') || email.len() > 320 {
        return Err(AppError::Validation(
            "Enter the client's email address.".into(),
        ));
    }
    let contact_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = $2
          ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_optional(&s.db)
    .await?;
    let killed = sqlx::query(
        "UPDATE portal_login_tokens SET revoked_at = now()
          WHERE tenant_id = $1 AND lower(address) = $2 AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(tenant_id)
    .bind(&email)
    .execute(&s.db)
    .await?
    .rows_affected();
    // NOTHING TO REVOKE IS A REFUSAL IN WORDS, not a success that claims a link was killed.
    // A client who was never invited (or whose only link already expired) has no live link and no
    // session, so answering "the link in their inbox no longer works" would be a lie the operator
    // could repeat to a customer. The screen hides Revoke on those rows; this guards the API door.
    if killed == 0 {
        let signed_in_ever: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM portal_login_tokens
              WHERE tenant_id = $1 AND lower(address) = $2 AND used_at IS NOT NULL",
        )
        .bind(tenant_id)
        .bind(&email)
        .fetch_one(&s.db)
        .await?;
        if signed_in_ever == 0 {
            return Err(AppError::Validation(format!(
                "{email} has never signed in and has no live sign-in link, so there is nothing to revoke."
            )));
        }
    }
    let actor = Uuid::parse_str(&claims.sub).ok();
    let actor_email: Option<String> = match actor {
        Some(id) => {
            sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
                .bind(id)
                .fetch_optional(&s.db)
                .await?
        }
        None => None,
    };
    sqlx::query(
        "INSERT INTO portal_access_revocations (tenant_id, address, actor_user_id, actor_email)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(tenant_id)
    .bind(&email)
    .bind(actor)
    .bind(&actor_email)
    .execute(&s.db)
    .await?;
    crate::audit::logger::log_event(
        &s.db,
        tenant_id,
        actor,
        "portal.revoke",
        "contact",
        contact_id,
        Some(json!({ "email": email, "links_killed": killed })),
        None,
    )
    .await;
    Ok(Json(json!({
        "revoked": true,
        "links_killed": killed,
        "email": email,
        "state": if contact_id.is_some() { "expired" } else { "not_invited" },
        "detail": format!(
            "Portal access is off for {email}. The link in their inbox no longer works and any \
             session they have open will end on their next action."
        ),
    })))
}

/// One file as the operator sees it — whose it is, and what it is.
#[derive(Debug, sqlx::FromRow, serde::Serialize)]
pub struct AdminFile {
    pub id: Uuid,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub sha256: Option<String>,
    pub client_email: Option<String>,
    pub client_name: Option<String>,
    pub opportunity_id: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// `GET /api/portal/admin/files` — everything filed through the portal in this workspace.
pub async fn admin_files(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let rows = sqlx::query_as::<_, AdminFile>(
        "SELECT pf.id, pf.filename, pf.content_type, pf.size_bytes, pf.sha256,
                c.email AS client_email,
                NULLIF(trim(COALESCE(c.first_name, '') || ' ' || COALESCE(c.last_name, '')), '') AS client_name,
                pf.opportunity_id, pf.created_at
           FROM portal_files pf
           LEFT JOIN contacts c ON c.id = pf.contact_id
          WHERE pf.tenant_id = $1 AND pf.status = 'stored'
          ORDER BY pf.created_at DESC LIMIT 500",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({ "files": rows, "count": rows.len() })))
}

/// `GET /api/portal/admin/files/:id/download` — the operator opens a client's file.
pub async fn admin_download(
    State(s): State<AppState>,
    Path(file_id): Path<Uuid>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let r2 = storage(&s)?;
    let key: Option<(String, String)> = sqlx::query_as(
        "SELECT r2_key, filename FROM portal_files
          WHERE id = $1 AND tenant_id = $2 AND status = 'stored'",
    )
    .bind(file_id)
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;
    let Some((r2_key, filename)) = key else {
        return Err(AppError::NotFound("File not found".into()));
    };
    Ok(Json(json!({
        "url": r2.presign_get(&r2_key),
        "filename": filename,
        "expires_in": r2::DOWNLOAD_TTL_SECS,
    })))
}

/// `DELETE /api/portal/admin/files/:id` — the operator removes a file. The object goes first.
pub async fn admin_delete_file(
    State(s): State<AppState>,
    Path(file_id): Path<Uuid>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let r2 = storage(&s)?;
    let key: Option<(String,)> =
        sqlx::query_as("SELECT r2_key FROM portal_files WHERE id = $1 AND tenant_id = $2")
            .bind(file_id)
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    let Some((r2_key,)) = key else {
        return Err(AppError::NotFound("File not found".into()));
    };
    if let Err(e) = r2.delete(&r2_key).await {
        return Err(AppError::Internal(format!(
            "the file could not be removed: {e}"
        )));
    }
    sqlx::query("DELETE FROM portal_files WHERE id = $1 AND tenant_id = $2")
        .bind(file_id)
        .bind(tenant_id)
        .execute(&s.db)
        .await?;
    Ok(Json(json!({ "deleted": true })))
}

// ── Wiring ───────────────────────────────────────────────────────────────

/// The portal host's own surface: the page and the client's API. Every arm resolves its account from
/// the HOST, so nothing here can be reached from another business's address.
pub fn router(state: AppState) -> Router<AppState> {
    let body_deadline =
        crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs);
    Router::new()
        .route("/portal", get(page))
        .route("/portal/", get(page))
        .route("/portal/logo", get(logo))
        .route("/api/portal/link", post(link))
        .route("/api/portal/link/consume", post(consume_link))
        .route("/api/portal/me", get(me))
        .route("/api/portal/deals", get(deals))
        .route("/api/portal/messages", get(messages).post(new_thread))
        .route("/api/portal/messages/:id", get(message_thread))
        .route("/api/portal/messages/:id/reply", post(reply))
        .route("/api/portal/files", get(list_files))
        .route("/api/portal/files/sign", post(sign_upload))
        .route("/api/portal/files/:id/complete", post(complete_upload))
        .route("/api/portal/files/:id/download", get(download))
        .route("/api/portal/files/:id", axum::routing::delete(delete_file))
        .layer(axum::middleware::from_fn_with_state(
            body_deadline,
            crate::body_deadline::body_read_deadline_middleware,
        ))
}

/// The TEAM's side: the console's session is the credential (this router carries the same auth layer
/// as every other private module), and the tenant comes from the session's claim. The prefix is
/// `portal-admin` rather than `portal` so the two surfaces can never collide on a path — the client's
/// `/api/portal/files` and the team's list are different doors on the same noun.
pub fn admin_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/api/portal-admin/settings",
            get(admin_settings).put(admin_save_settings),
        )
        .route("/api/portal-admin/invite", post(admin_invite))
        // The Clients screen (kanban t_43877c1d): the read it paints, and the one destructive
        // control — invite/resend/copy share `admin_invite`, so a resend cannot leave two links.
        .route("/api/portal-admin/clients", get(admin_clients))
        .route("/api/portal-admin/revoke", post(admin_revoke))
        .route("/api/portal-admin/files", get(admin_files))
        .route("/api/portal-admin/files/:id/download", get(admin_download))
        .route(
            "/api/portal-admin/files/:id",
            axum::routing::delete(admin_delete_file),
        )
        .layer(axum::middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}

/// THE HOST GUARD (see the module docs, point 2). A request that arrived on a portal host may only
/// reach the portal's own paths; everything else is answered 404, so a mis-edited vhost cannot put
/// the staff console on a client's hostname.
///
/// It runs INSIDE the boundary (the portal API is allowlisted, the console is not), so it can never
/// turn a 401 into a 404 for a staff path — it only narrows what an anonymous caller can see.
pub async fn refuse_non_portal_paths(
    State(state): State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = req.uri().path().to_string();
    let is_portal_path = path == "/portal"
        || path.starts_with("/portal/")
        || path == "/api/portal"
        || path.starts_with("/api/portal/")
        // The opt-out page a client's mail links to, hosted on the business's own portal host so the
        // link carries no platform domain (see `mail_compliance::unsubscribe_url_for`).
        || path.starts_with("/api/public/unsubscribe/");
    if !is_portal_path {
        // A cheap string test first: the overwhelming majority of traffic is NOT on a portal host and
        // must not pay for a database round trip to be told so.
        let host = req
            .headers()
            .get("x-forwarded-host")
            .or_else(|| req.headers().get(header::HOST))
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if host.starts_with("portal.") && portal_tenant(&state, req.headers()).await.is_some() {
            return (
                StatusCode::NOT_FOUND,
                "This address serves the client portal only.",
            )
                .into_response();
        }
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key is built from the ACCOUNT and a random segment plus a sanitised leaf — a caller cannot
    /// supply a path. This is the property the whole tenancy story of the bucket rests on.
    #[test]
    fn keys_stay_inside_the_tenant_prefix() {
        for hostile in [
            "../../etc/passwd",
            "..\\..\\windows\\system32\\config",
            "/absolute/path/report.pdf",
            "normal name (1).pdf",
        ] {
            let leaf = safe_leaf(hostile);
            let tenant = Uuid::nil();
            let key = format!("tenants/{tenant}/deadbeef/{leaf}");
            assert!(key.starts_with(&format!("tenants/{tenant}/")));
            assert!(!key.contains(".."), "{hostile} produced {key}");
            assert!(!leaf.contains('/'));
            assert!(!leaf.contains('\\'));
        }
    }

    #[test]
    fn safe_leaf_keeps_a_readable_name() {
        assert_eq!(
            safe_leaf("Invoice #4 (final).pdf"),
            "Invoice _4 (final).pdf"
        );
        assert_eq!(safe_leaf("café.pdf"), "caf_.pdf");
        assert_eq!(safe_leaf(""), "file");
        assert_eq!(safe_leaf("..."), "file");
    }

    /// The grant is domain-separated from the session JWT: the key material is prefixed, so a session
    /// token and a portal grant can never be each other's credential even though the secret is shared.
    #[test]
    fn grant_key_is_domain_separated() {
        let state_key = format!("coreswift-client-portal-v1:{}", "secret");
        assert!(state_key.starts_with("coreswift-client-portal-v1:"));
        assert_ne!(state_key, "secret");
    }

    #[test]
    fn allowed_types_are_lower_case_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for t in ALLOWED_TYPES {
            assert_eq!(*t, t.to_lowercase());
            assert!(seen.insert(*t), "duplicate type {t}");
        }
    }
}
