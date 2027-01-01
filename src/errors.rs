//! Domain error types and HTTP response helpers for the API.
//!
//! Single `AppError` enum with proper HTTP status code mapping.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

/// Framework refusals, rewritten in plain English (see the module docs for the measured reason).
pub mod rejections;

/// Domain error type for the CRM application.
/// Each variant maps to an appropriate HTTP status code via `IntoResponse`.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// 401 — Authentication required or token expired
    #[error("Authentication required")]
    Unauthorized,

    /// 401 — Bad email/password combination
    #[error("Invalid credentials")]
    InvalidCredentials,

    /// 401 — A credential check failed and the caller is owed the REASON (e.g. a wrong current
    /// password on the change-password route). Distinct from [`Unauthorized`], whose message is
    /// fixed; this one carries the caller-facing sentence verbatim (kanban t_87b857f8).
    #[error("{0}")]
    UnauthorizedReason(String),

    /// 403 — User lacks permission
    #[error("Forbidden: insufficient permissions")]
    Forbidden,

    /// 403 — The act is refused and the caller is owed the REASON (e.g. "this account was closed,
    /// so it can no longer be signed in to"). The sibling of [`UnauthorizedReason`] one status up:
    /// 401 means "your credential is bad", 403 means "we know exactly who you are and this account
    /// cannot do that" (kanban t_ae02611a — the closed-account refusals).
    #[error("{0}")]
    ForbiddenReason(String),

    #[error("Upgrade required: {0}")]
    UpgradeRequired(String),

    /// 404 — Resource not found
    #[error("Resource not found: {0}")]
    NotFound(String),

    /// 409 — Resource already exists (duplicate)
    #[error("Resource already exists: {0}")]
    Duplicate(String),

    /// 409 — Request conflicts with the current state of the resource
    /// (e.g. deleting a checklist template that still has instances).
    #[error("{0}")]
    Conflict(String),

    /// 410 — The row exists (the message says it carried this file) but its bytes were never
    /// kept, so there is nothing to download. The sentence says why, verbatim.
    #[error("{0}")]
    Gone(String),

    /// 422 — Input validation failed
    #[error("Validation error: {0}")]
    Validation(String),

    /// 400 — Bad request (malformed input)
    #[error("{0}")]
    BadRequest(String),

    /// 429 — A fair-use ceiling (not a plan limit) is reached, and the caller is owed the sentence
    /// that says which one and when it resets. Distinct from [`UpgradeRequired`]: that one is bought
    /// away, this one clears itself. The free mailbox's daily send cap is the only user today.
    #[error("{0}")]
    RateLimited(String),

    /// 429 — THE SIGN-IN ATTEMPT GUARD (kanban t_7be42aa6, `auth::attempt_guard`): too many failed
    /// sign-ins for this account or this address inside 15 minutes. The sentence is the fleet
    /// standard, word for word, and it is deliberately the SAME whether or not the address exists —
    /// an account-keyed refusal that confirmed the account would be an existence oracle. Carries the
    /// remaining time twice: in the sentence (whole minutes) and as `retry_after_seconds` + a
    /// `Retry-After` header (seconds), so a console and a script both get an honest answer.
    #[error("too many attempts")]
    TooManyAttempts { retry_after_seconds: i64 },

    /// 429 — the same ceiling on the password-recovery doors, in their OWN bucket. A separate
    /// variant only because the sentence must not tell somebody whose reset is throttled to "reset
    /// your password": the shape (429 + `Retry-After` + seconds) is identical.
    #[error("too many reset requests")]
    TooManyResetRequests { retry_after_seconds: i64 },

    /// 503 — The deployment is missing OPERATOR configuration this request needs (a phone provider,
    /// an outbound transport), so nothing was attempted. Distinct from [`Internal`]: that means THIS
    /// service is faulty, and answering 500 puts an operator's setup gap in front of a buyer as a
    /// server fault, in operator words. The fleet rule (kanban t_2ed95642, the same `telnyx_config`
    /// emptiness on the SMS path) is 503 with the caller-facing sentence carried verbatim.
    #[error("{0}")]
    ServiceUnavailable(String),

    /// 424 — An action this service performed depended on ANOTHER system and that system said no
    /// (the payment provider refused a checkout). Deliberately not 502: an edge CDN REPLACES an
    /// origin 502/504 with its own page, which hides the operator's reason from the browser that
    /// needs it (measured 2026-10-02 on missedcallrespondr). The sentence is the caller's, verbatim.
    #[error("{0}")]
    FailedDependency(String),

    /// 502 — An upstream provider (Mailgun, SMTP, …) refused or failed to send the message. The
    /// caller is owed the provider's own status and a sentence naming the fix — never a 500, which
    /// hides a credential/domain problem behind "Internal server error" (kanban t_173142cf).
    #[error("{0}")]
    ProviderRefused(String),

    /// 500 — Database error
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    /// 500 — Redis cache error
    #[error("Redis error: {0}")]
    Redis(#[from] redis::RedisError),

    /// 401 — JWT token error
    #[error("JWT error: {0}")]
    Jwt(#[from] jsonwebtoken::errors::Error),

    /// 500 — Password hashing error
    #[error("Hashing error: {0}")]
    Hash(String),

    /// 500 — Internal server error (catch-all)
    #[error("Internal server error: {0}")]
    Internal(String),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match &self {
            AppError::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "Authentication required".to_string(),
            ),
            AppError::InvalidCredentials => {
                (StatusCode::UNAUTHORIZED, "Invalid credentials".to_string())
            }
            AppError::UnauthorizedReason(msg) => (StatusCode::UNAUTHORIZED, msg.clone()),
            AppError::Forbidden => (
                StatusCode::FORBIDDEN,
                "Insufficient permissions".to_string(),
            ),
            AppError::ForbiddenReason(msg) => (StatusCode::FORBIDDEN, msg.clone()),
            AppError::UpgradeRequired(msg) => (StatusCode::PAYMENT_REQUIRED, msg.clone()),
            AppError::RateLimited(msg) => (StatusCode::TOO_MANY_REQUESTS, msg.clone()),
            AppError::TooManyAttempts {
                retry_after_seconds,
            } => (
                StatusCode::TOO_MANY_REQUESTS,
                format!(
                    "Too many attempts. Try again in {} minutes, or reset your password.",
                    minutes_from_seconds(*retry_after_seconds)
                ),
            ),
            AppError::TooManyResetRequests {
                retry_after_seconds,
            } => (
                StatusCode::TOO_MANY_REQUESTS,
                format!(
                    "Too many reset requests. Try again in {} minutes.",
                    minutes_from_seconds(*retry_after_seconds)
                ),
            ),
            AppError::NotFound(msg) => (StatusCode::NOT_FOUND, msg.clone()),
            AppError::Duplicate(msg) => (StatusCode::CONFLICT, msg.clone()),
            AppError::Conflict(msg) => (StatusCode::CONFLICT, msg.clone()),
            AppError::Gone(msg) => (StatusCode::GONE, msg.clone()),
            AppError::Validation(msg) => (StatusCode::UNPROCESSABLE_ENTITY, msg.clone()),
            AppError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg.clone()),
            AppError::ServiceUnavailable(msg) => {
                // Not a fault in this service, so it is a warning, not an error: an operator has not
                // finished setting this deployment up. The sentence is the caller's, verbatim.
                tracing::warn!("Service unavailable: {}", msg);
                (StatusCode::SERVICE_UNAVAILABLE, msg.clone())
            }
            AppError::Hash(msg) => {
                tracing::error!("Password hashing error: {}", msg);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Password hashing error".to_string(),
                )
            }
            AppError::FailedDependency(msg) => {
                // Not a fault in this service: the action depended on the payment provider and it
                // said no. 424 (not 502) so a CDN in front of us passes the sentence through.
                tracing::warn!("Dependency refused: {}", msg);
                (StatusCode::FAILED_DEPENDENCY, msg.clone())
            }
            AppError::ProviderRefused(msg) => {
                // Not a fault in this service: the message reached a real provider and it said no.
                // A warning (not an error) so a customer's mis-keyed domain does not page as a
                // server crash, and the sentence is the caller's, verbatim.
                tracing::warn!("Provider refused: {}", msg);
                (StatusCode::BAD_GATEWAY, msg.clone())
            }
            AppError::Internal(msg) => {
                tracing::error!("Internal error: {}", msg);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error".to_string(),
                )
            }
            AppError::Database(e) => {
                tracing::error!(error = %e, "Database error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Database error".to_string(),
                )
            }
            AppError::Redis(e) => {
                tracing::error!(error = %e, "Redis error");
                (StatusCode::INTERNAL_SERVER_ERROR, "Cache error".to_string())
            }
            AppError::Jwt(e) => {
                tracing::warn!(error = %e, "JWT error");
                (StatusCode::UNAUTHORIZED, "Invalid token".to_string())
            }
        };

        // The attempt guard's refusals carry the remaining time TWICE: in the sentence (whole
        // minutes, what a person reads) and as `retry_after_seconds` in the body plus a standard
        // `Retry-After` header (seconds, what a script obeys). Both come from the same number, so
        // they can never disagree.
        let retry_after = match &self {
            AppError::TooManyAttempts {
                retry_after_seconds,
            }
            | AppError::TooManyResetRequests {
                retry_after_seconds,
            } => Some(*retry_after_seconds),
            _ => None,
        };

        let mut payload = json!({
            "error": true,
            "message": message,
            "code": status.as_u16()
        });
        if let Some(seconds) = retry_after {
            payload["retry_after_seconds"] = json!(seconds.max(1));
        }

        let mut response = (status, Json(payload)).into_response();
        if let Some(seconds) = retry_after {
            // A header value, not a sentence: `Retry-After` is defined in seconds (RFC 9110 §10.2.3).
            if let Ok(value) = axum::http::HeaderValue::from_str(&seconds.max(1).to_string()) {
                response
                    .headers_mut()
                    .insert(axum::http::header::RETRY_AFTER, value);
            }
        }
        response
    }
}

/// Whole minutes for a caller-facing sentence: rounded UP, minimum 1 — "try again in 0 minutes"
/// would be a promise the clock cannot keep.
fn minutes_from_seconds(seconds: i64) -> i64 {
    let seconds = seconds.max(1);
    let whole = seconds / 60;
    let partial = i64::from(seconds % 60 != 0);
    (whole + partial).max(1)
}

/// Helper type alias for API results.
pub type ApiResult<T> = Result<T, AppError>;

/// Validates pagination parameters, returning `(page, per_page)` with defaults.
/// - `page` defaults to 1
/// - `per_page` defaults to 50, max 100
pub fn validate_pagination(page: Option<i64>, per_page: Option<i64>) -> (i64, i64) {
    let page = page.unwrap_or(1).max(1);
    let per_page = per_page.unwrap_or(50).clamp(1, 100);
    (page, per_page)
}

/// A numeric query parameter read from a `Query<serde_json::Value>` extractor.
///
/// A query string has no types: every value arrives as a JSON STRING, so `Value::as_i64()` is
/// `None` on every real request and any pager built on it silently answers page one for ever
/// (measured live 2027-01-01: `GET /api/comms/templates?per_page=5` returned 50 rows). Accept a
/// real JSON number as well, so a hand-built Value still works.
pub fn query_i64(p: &serde_json::Value, key: &str) -> Option<i64> {
    match p.get(key)? {
        serde_json::Value::Number(n) => n.as_i64(),
        serde_json::Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod pagination_query_tests {
    use super::query_i64;
    use serde_json::json;

    #[test]
    fn a_query_string_number_is_read_not_dropped() {
        // Query<Value> hands every parameter over as a JSON string
        let q = json!({"page": "2", "per_page": "5", "offset": "10", "limit": "25"});
        assert_eq!(query_i64(&q, "page"), Some(2));
        assert_eq!(query_i64(&q, "per_page"), Some(5));
        assert_eq!(query_i64(&q, "offset"), Some(10));
        assert_eq!(query_i64(&q, "limit"), Some(25));
        // a real number still works, junk and absence are None
        assert_eq!(query_i64(&json!({"page": 3}), "page"), Some(3));
        assert_eq!(query_i64(&json!({"page": "abc"}), "page"), None);
        assert_eq!(query_i64(&json!({}), "page"), None);
    }
}
