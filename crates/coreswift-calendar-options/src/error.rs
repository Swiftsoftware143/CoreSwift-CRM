//! One error type for the whole add-on. Validation messages that CoreSwift already returns
//! ("starts_at is required", "slot_id is required", "start_date and end_date are required")
//! are kept word for word so existing clients see no change.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum CalError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    NotFound(String),
    /// The time, slot or staff member was taken (double-booking protection said no).
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("a valid API key or sign-in is required")]
    Unauthorized,
    #[error("too many requests for this API key, try again in a moment")]
    RateLimited,
    #[error("the {0} feature is switched off")]
    FeatureOff(&'static str),
    /// Something inside CoreSwift's own code failed.
    #[error("host error: {0}")]
    Host(String),
    #[error("storage error: {0}")]
    Store(String),
}

pub type Result<T> = std::result::Result<T, CalError>;

impl CalError {
    pub fn bad(msg: impl Into<String>) -> Self {
        CalError::BadRequest(msg.into())
    }
    pub fn not_found(msg: impl Into<String>) -> Self {
        CalError::NotFound(msg.into())
    }
    pub fn conflict(msg: impl Into<String>) -> Self {
        CalError::Conflict(msg.into())
    }
    pub fn store(e: impl std::fmt::Display) -> Self {
        CalError::Store(e.to_string())
    }

    pub fn status(&self) -> StatusCode {
        match self {
            CalError::BadRequest(_) => StatusCode::UNPROCESSABLE_ENTITY,
            CalError::NotFound(_) => StatusCode::NOT_FOUND,
            CalError::Conflict(_) => StatusCode::CONFLICT,
            CalError::Forbidden(_) | CalError::FeatureOff(_) => StatusCode::FORBIDDEN,
            CalError::Unauthorized => StatusCode::UNAUTHORIZED,
            CalError::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            CalError::Host(_) | CalError::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            CalError::BadRequest(_) => "invalid_request",
            CalError::NotFound(_) => "not_found",
            CalError::Conflict(_) => "conflict",
            CalError::Forbidden(_) => "forbidden",
            CalError::FeatureOff(_) => "feature_off",
            CalError::Unauthorized => "unauthorized",
            CalError::RateLimited => "rate_limited",
            CalError::Host(_) | CalError::Store(_) => "internal_error",
        }
    }
}

impl IntoResponse for CalError {
    fn into_response(self) -> Response {
        let status = self.status();
        // Internal details go to the log, not to the caller.
        let message = match &self {
            CalError::Host(e) | CalError::Store(e) => {
                tracing::error!(error = %e, "calendar options internal error");
                "something went wrong, please try again".to_string()
            }
            other => other.to_string(),
        };
        (
            status,
            Json(json!({ "error": message, "code": self.code() })),
        )
            .into_response()
    }
}
