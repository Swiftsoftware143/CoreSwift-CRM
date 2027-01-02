use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum BookingError {
    #[error("{0} not found")]
    NotFound(&'static str),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Conflict(String),
    /// Card 19: this calendar is not enabled for the website that is embedding it.
    #[error("{0}")]
    Forbidden(String),
    /// Card 19: the workspace's plan allows fewer calendars than it already has. 402, not 500 — the
    /// caller did nothing wrong, and the sentence says how many and what to do.
    #[error("{0}")]
    Limit(String),
    /// This booking page has no price calculator set up (kanban t_e5e36ed6). 404 with the sentence
    /// itself — a page that offers no instant price is a fact about the page, not a server fault.
    #[error("{0}")]
    NoPriceCalculator(String),
    /// The booking-page credential in the Authorization header is not valid (expired, another
    /// purpose, or the account is closed/inactive). 401 — a present-but-wrong credential must never
    /// silently fall back to the guest path (kanban t_dc73741d).
    #[error("{0}")]
    Unauthorized(String),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

pub type Result<T> = std::result::Result<T, BookingError>;

impl BookingError {
    pub fn invalid(msg: impl Into<String>) -> Self {
        Self::Invalid(msg.into())
    }
    pub fn conflict(msg: impl Into<String>) -> Self {
        Self::Conflict(msg.into())
    }
    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self::Forbidden(msg.into())
    }
}

impl IntoResponse for BookingError {
    fn into_response(self) -> Response {
        let (status, msg) = match &self {
            Self::NotFound(_) => (StatusCode::NOT_FOUND, self.to_string()),
            Self::Unauthorized(_) => (StatusCode::UNAUTHORIZED, self.to_string()),
            Self::Invalid(_) => (StatusCode::UNPROCESSABLE_ENTITY, self.to_string()),
            Self::Conflict(_) => (StatusCode::CONFLICT, self.to_string()),
            Self::Forbidden(_) => (StatusCode::FORBIDDEN, self.to_string()),
            Self::Limit(_) => (StatusCode::PAYMENT_REQUIRED, self.to_string()),
            Self::NoPriceCalculator(_) => (StatusCode::NOT_FOUND, self.to_string()),
            Self::Db(sqlx::Error::Database(e)) if e.is_unique_violation() => {
                (StatusCode::CONFLICT, "already exists".to_string())
            }
            Self::Db(e) => {
                eprintln!("[booking] database error: {e}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal error".to_string(),
                )
            }
        };
        (status, Json(json!({ "error": msg }))).into_response()
    }
}
