//! Plain-English rejections — rewrite axum's own extractor refusals into the app's error shape.
//!
//! MEASURED 2026-11-30 (this file's reason to exist): the public booking read answered an anonymous
//! GET with `Failed to deserialize query string: missing field \`from\`` as `text/plain` — the
//! framework's own sentence, straight to a stranger's screen (and a browser's fetch() cannot even
//! parse it as JSON). The same class fired from `/api/contacts/search` (missing `q`), from
//! `/api/data-mapping/schema` (missing `app`) and from any `/api/tags/<not-a-uuid>` (Rust's uuid
//! parser text). Nothing in the app was wrong; the REFUSAL was in the wrong language.
//!
//! WHAT THIS CHANGES, AND WHAT IT MUST NOT:
//! * Only answers that axum itself produced are touched: status 400/413/415/422 AND a `text/plain`
//!   content type. Every handler in this app answers JSON (`AppError` -> `{error,message,code}`), so
//!   an app-authored refusal can never be mistaken for a framework one.
//! * The recognised families are mapped to a sentence; an UNRECOGNISED `text/plain` refusal is passed
//!   through untouched. Guessing at text this layer does not know would hide a real message, which is
//!   worse than the leak it fixes.
//! * The status is preserved (a 422 stays 422), the body becomes the app's own shape, and the
//!   framework's words are logged at debug level so an operator can still read the cause.

use axum::{
    body::{to_bytes, Body},
    extract::Request,
    http::{header, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;

/// The largest refusal body this layer will read. axum's extractor rejections are one short line;
/// the cap only exists so a streaming or huge response can never be buffered here.
const MAX_REJECTION_BODY: usize = 8 * 1024;

/// The caller-facing sentence for one of axum's refusal families, with the status it keeps.
///
/// `None` = not a family this layer knows, so the response is left exactly as it was.
fn sentence_for(status: StatusCode, raw: &str) -> Option<&'static str> {
    // 413 — the body was larger than the door allows. The upload screens say their own limit, so this
    // sentence only has to say that the file was the problem, not the form.
    if status == StatusCode::PAYLOAD_TOO_LARGE {
        return Some("That file is too large to upload here. Try a smaller one.");
    }
    // 415 / 422 — the body arrived in a shape this route cannot read.
    if status == StatusCode::UNSUPPORTED_MEDIA_TYPE {
        return Some(
            "We could not read that request. Please try again from the screen you were using.",
        );
    }
    if raw.starts_with("Failed to deserialize the JSON body")
        || raw.contains("Failed to parse the request body as JSON")
    {
        return Some(
            "We could not read that request. Please check what you filled in and try again.",
        );
    }
    if raw.starts_with("Failed to deserialize query string") {
        return Some("That request was missing a detail it needs. Please go back and try again.");
    }
    if raw.starts_with("Failed to deserialize path")
        || raw.starts_with("Invalid URL")
        || raw.contains("UUID parsing failed")
    {
        return Some("That link is not valid. Open the item again from your list.");
    }
    if raw.contains("Request body did not contain valid UTF-8") {
        return Some("We could not read that request. Please try again.");
    }
    None
}

/// Middleware: rewrite an axum extractor refusal into the app's own JSON error shape.
pub async fn plain_english_rejections(req: Request, next: Next) -> Response {
    let res = next.run(req).await;
    let status = res.status();
    if !matches!(
        status,
        StatusCode::BAD_REQUEST
            | StatusCode::PAYLOAD_TOO_LARGE
            | StatusCode::UNSUPPORTED_MEDIA_TYPE
            | StatusCode::UNPROCESSABLE_ENTITY
    ) {
        return res;
    }
    // An app-authored refusal is JSON and must pass through untouched. Only `text/plain` is ours to
    // rewrite.
    let is_text_plain = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.trim_start()
                .to_ascii_lowercase()
                .starts_with("text/plain")
        })
        .unwrap_or(false);
    if !is_text_plain {
        return res;
    }

    let (parts, body) = res.into_parts();
    let bytes = match to_bytes(body, MAX_REJECTION_BODY).await {
        Ok(b) => b,
        // Could not read it (too big, or the stream failed): leave the response exactly as it was.
        Err(_) => return Response::from_parts(parts, Body::empty()),
    };
    let raw = String::from_utf8_lossy(&bytes).trim().to_string();
    let Some(message) = sentence_for(status, &raw) else {
        // Unrecognised: put the original answer back, byte for byte.
        return Response::from_parts(parts, Body::from(bytes));
    };
    tracing::debug!(status = status.as_u16(), raw = %raw, "framework refusal rewritten in plain English");

    let body = json!({ "error": true, "message": message, "code": status.as_u16() });
    (status, axum::Json(body)).into_response()
}
