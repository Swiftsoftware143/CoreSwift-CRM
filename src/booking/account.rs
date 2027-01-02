//! THE BOOKING PAGE'S CORE-SWIFT ACCOUNT DOORS (kanban t_dc73741d, migration 398).
//!
//! David's direction (2027-01-01, card t_bba2d692): a visitor who lands on a workspace's CoreSwift
//! booking page must be able to **book signed in with their CoreSwift account**, or **create a free
//! CoreSwift account right there and continue**. The booking host proxies ONLY
//! `/api/public/booking/`, so these doors live inside the public booking tree:
//!
//!   POST /api/public/booking/account/signin   { email, password }
//!   POST /api/public/booking/account/signup   { name, email, account_name, account_slug? }
//!   GET  /api/public/booking/account/session  Authorization: Bearer <booking credential>
//!
//! What the visitor gets back is a **booking-scoped credential** — a signed JWT carrying
//! `scope = "booking"` for their own user id — NOT a console session. Sign-up keeps its fleet rule
//! (no password, no auto-login: the single-use set-password link is emailed), and sign-in's password
//! check goes through the SAME guarded path as the console (`auth::handlers::verify_signin`), so
//! this page can never become a quieter place to guess a password. `auth::middleware::verify_token`
//! refuses any token that carries a scope, so this credential opens nothing but the booking doors
//! below: `GET /account/session` and `POST /c/:slug/orders` (which links the order to that account).

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::models::{Claims, RegisterRequest, TeamMember};
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use super::error::BookingError;

/// The `scope` value on a token minted for the booking page. Never a console session.
pub const BOOKING_SCOPE: &str = "booking";
/// How long a booking-page credential stays usable. Long enough to pick a time and fill the form;
/// short enough that a forgotten tab is not a standing credential.
pub const BOOKING_TOKEN_TTL_SECS: i64 = 12 * 3600;

/// The signed-in visitor the booking page's credential names.
#[derive(Debug, Clone)]
pub struct BookingIdentity {
    pub user_id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub email: String,
}

fn unauthorized() -> BookingError {
    BookingError::Unauthorized(
        "Your CoreSwift sign-in has expired. Sign in again, or continue as a guest.".to_string(),
    )
}

/// Mint the narrow credential this page holds after a sign-in or a sign-up. The signing key is the
/// ONE the rest of the app uses (`state.config.jwt_secret`, from `JWT_SECRET`).
fn mint_booking_token(user: &TeamMember, secret: &str) -> Result<(String, i64), AppError> {
    if secret.trim().is_empty() {
        return Err(AppError::Internal(
            "Booking sign-in is not available right now.".into(),
        ));
    }
    let now = Utc::now().timestamp() as usize;
    let claims = Claims {
        sub: user.id.to_string(),
        aid: user.tenant_id.to_string(),
        role: BOOKING_SCOPE.to_string(),
        wsid: None,
        scope: Some(BOOKING_SCOPE.to_string()),
        exp: now + BOOKING_TOKEN_TTL_SECS as usize,
        iat: now,
        aud: Some("coreswift-api".to_string()),
        iss: Some("coreswift".to_string()),
    };
    let token = crate::auth::middleware::create_access_token(&claims, &secret)?;
    Ok((token, BOOKING_TOKEN_TTL_SECS))
}

/// The CoreSwift account behind a booking-page credential.
///
/// `Ok(None)` when the request carries NO Authorization header at all — the guest path, unchanged.
/// A header that IS present but is not a valid, live `scope = "booking"` credential is refused 401
/// rather than treated as a guest: a wrong credential must never silently book as somebody else.
///
/// `secret` is the app's own signing key — the handlers that hold `AppState` pass
/// `state.config.jwt_secret`; `booking::handlers::public_create_order` (a `PgPool`-stated public
/// handler) passes `service::auth_secret()`, the same env value the other public booking
/// credentials are signed and checked with.
pub async fn identity_from_headers(
    pool: &PgPool,
    headers: &HeaderMap,
    secret: &str,
) -> Result<Option<BookingIdentity>, BookingError> {
    let Some(raw) = headers.get(axum::http::header::AUTHORIZATION) else {
        return Ok(None);
    };
    if secret.trim().is_empty() {
        return Err(unauthorized());
    }
    let raw = raw.to_str().map_err(|_| unauthorized())?;
    let token = raw.strip_prefix("Bearer ").ok_or_else(unauthorized)?;
    let claims =
        crate::auth::middleware::decode_token(token, secret).map_err(|_| unauthorized())?;
    if claims.scope.as_deref() != Some(BOOKING_SCOPE) {
        return Err(unauthorized());
    }
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| unauthorized())?;
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| unauthorized())?;

    // Judged against the LIVE row, not only the signed claims: a deactivated or closed account
    // loses its booking credential at once.
    let row: Option<(String, String, Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT name, email, tenant_id, closed_at FROM users WHERE id = $1 AND is_active = true",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let Some((name, email, row_tenant, closed_at)) = row else {
        return Err(unauthorized());
    };
    if closed_at.is_some() || row_tenant != tenant_id {
        return Err(unauthorized());
    }
    let tenant_ok: Option<bool> = sqlx::query_scalar("SELECT is_active FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(pool)
        .await?;
    if tenant_ok != Some(true) {
        return Err(unauthorized());
    }
    Ok(Some(BookingIdentity {
        user_id,
        tenant_id,
        name,
        email,
    }))
}

async fn account_name_of(pool: &PgPool, tenant_id: Uuid) -> String {
    sqlx::query_scalar::<_, String>("SELECT name FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

#[derive(serde::Deserialize)]
pub struct SigninBody {
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub password: String,
}

/// `POST /account/signin` — sign in with an existing CoreSwift account (the same guarded password
/// check as `POST /api/auth/login`) and answer the booking-page credential + the account's own
/// name/email, so the page never asks the visitor to type them again.
pub async fn signin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SigninBody>,
) -> ApiResult<Json<Value>> {
    let email = body.email.trim().to_string();
    if email.is_empty() || body.password.is_empty() {
        return Err(AppError::Validation(
            "Enter your email and password to sign in.".to_string(),
        ));
    }
    let user =
        crate::auth::handlers::verify_signin(&state, &headers, &email, &body.password).await?;
    let (token, expires_in) = mint_booking_token(&user, &state.config.jwt_secret)?;
    let account_name = account_name_of(&state.db, user.tenant_id).await;
    Ok(Json(json!({
        "booking_token": token,
        "expires_in": expires_in,
        "name": user.name,
        "email": user.email,
        "account": { "id": user.tenant_id, "name": account_name },
    })))
}

#[derive(serde::Deserialize)]
pub struct SignupBody {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub account_name: Option<String>,
    #[serde(default)]
    pub account_slug: Option<String>,
    /// Present only so a caller that still sends one is refused in words — sign-up never takes a
    /// password (fleet rule; the shared gate refuses a non-empty value).
    #[serde(default)]
    pub password: Option<String>,
}

/// `POST /account/signup` — create a free CoreSwift account right on the booking page. Runs the ONE
/// self-serve signup path (`auth::handlers::self_serve_signup`): the operator's signup switch, the
/// named-workspace requirement, one-email-one-account, the API key mint and the single-use
/// set-password mail all apply exactly as they do on the console's sign-up door. Answers the same
/// booking-page credential so the visitor continues straight to picking a time.
pub async fn signup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SignupBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let req = RegisterRequest {
        name: body.name,
        email: body.email,
        password: body.password.unwrap_or_default(),
        account_name: body.account_name,
        account_slug: body.account_slug,
        invite_token: None,
        plan_slug: None,
        billing_cycle: None,
        industry_pack: None,
    };
    let created = crate::auth::handlers::self_serve_signup(&state, &headers, req).await?;
    // The single-use "set your password" link goes out right away: this door has no industry pack
    // to load first, and the account is already usable for finishing this booking.
    let credentials_emailed = crate::auth::handlers::issue_credentials_mail(
        &state,
        created.account.tenant_id,
        created.account.user.id,
        &created.email,
        &created.name,
    )
    .await;
    let (token, expires_in) = mint_booking_token(&created.account.user, &state.config.jwt_secret)?;
    let message = if credentials_emailed {
        "Account created. We emailed you a link to set your password — finish your booking now, and use that link any time to sign in."
    } else {
        "Account created. We could not email your password link just now — you can still finish this booking, and use Forgot password later to get back in."
    };
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "booking_token": token,
            "expires_in": expires_in,
            "name": created.name,
            "email": created.email,
            "account": {
                "id": created.account.tenant_id,
                "name": created.account.tenant_name,
                "slug": created.account.tenant_slug,
            },
            "credentials_emailed": credentials_emailed,
            "message": message,
        })),
    ))
}

/// `GET /account/session` — who the booking-page credential belongs to (the page uses it to restore
/// a still-valid sign-in after a reload). 401 when there is no valid credential.
pub async fn session(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let who = identity_from_headers(&state.db, &headers, &state.config.jwt_secret)
        .await
        .map_err(|_| AppError::Unauthorized)?
        .ok_or(AppError::Unauthorized)?;
    let account_name = account_name_of(&state.db, who.tenant_id).await;
    Ok(Json(json!({
        "name": who.name,
        "email": who.email,
        "account": { "id": who.tenant_id, "name": account_name },
    })))
}

/// The router mounted at `/api/public/booking/account`. The credential-guessing doors carry the SAME
/// per-IP auth rate limiter and body-read deadline as `auth::router`'s public group.
pub fn router(state: AppState) -> Router<AppState> {
    let body_deadline =
        crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs);
    let credentials = Router::new()
        .route("/signin", post(signin))
        .route("/signup", post(signup))
        .layer(axum::middleware::from_fn_with_state(
            state.rate_limiter.clone(),
            crate::rate_limiter::auth_rate_limit_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            body_deadline,
            crate::body_deadline::body_read_deadline_middleware,
        ));
    let session_read =
        Router::new()
            .route("/session", get(session))
            .layer(axum::middleware::from_fn_with_state(
                body_deadline,
                crate::body_deadline::body_read_deadline_middleware,
            ));
    credentials.merge(session_read)
}
