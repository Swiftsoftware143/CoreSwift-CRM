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

/// The field name axum named in its own refusal, when it named one.
///
/// axum's own text is `Failed to deserialize query string: missing field \`from\``, or
/// `Failed to deserialize the JSON body into the target type: missing field \`email\` at line 1 …`.
/// The name is a schema identifier the route already publishes (it is exactly the field a caller
/// must send), so naming it back is help, never a leak. Only the FIRST marker is read: that is the
/// detail the caller has to supply to get past the door.
fn missing_field(raw: &str) -> Option<&str> {
    const MARK: &str = "missing field `";
    let at = raw.find(MARK)? + MARK.len();
    let rest = &raw[at..];
    let end = rest.find('`')?;
    let name = &rest[..end];
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(name)
}

/// The caller-facing sentence for one of axum's refusal families, with the status it keeps.
///
/// `None` = not a family this layer knows, so the response is left exactly as it was.
fn sentence_for(status: StatusCode, raw: &str) -> Option<String> {
    // 413 — the body was larger than the door allows. The upload screens say their own limit, so this
    // sentence only has to say that the file was the problem, not the form.
    if status == StatusCode::PAYLOAD_TOO_LARGE {
        return Some("That file is too large to upload here. Try a smaller one.".to_string());
    }
    // 415 / 422 — the body arrived in a shape this route cannot read.
    if status == StatusCode::UNSUPPORTED_MEDIA_TYPE {
        return Some(
            "We could not read that request. Please try again from the screen you were using."
                .to_string(),
        );
    }
    if raw.starts_with("Failed to deserialize the JSON body")
        || raw.contains("Failed to parse the request body as JSON")
    {
        // A missing FIELD is the one JSON refusal the caller can act on by name; every other JSON
        // refusal stays the general sentence (naming a type mismatch would describe our structs).
        return Some(match missing_field(raw) {
            Some(field) => format!("This request is missing a required field: {field}."),
            None => {
                "We could not read that request. Please check what you filled in and try again."
                    .to_string()
            }
        });
    }
    if raw.starts_with("Failed to deserialize query string") {
        // The public booking read is the caller most likely to see this one (it needs `from` and
        // `to`), and until 2026-12-03 it could only say "a detail it needs". axum names the field,
        // so the answer does too.
        return Some(match missing_field(raw) {
            Some(field) => format!("That request is missing a required detail: {field}."),
            None => "That request was missing a detail it needs. Please go back and try again."
                .to_string(),
        });
    }
    if raw.starts_with("Failed to deserialize path")
        || raw.starts_with("Invalid URL")
        || raw.contains("UUID parsing failed")
    {
        return Some("That link is not valid. Open the item again from your list.".to_string());
    }
    if raw.contains("Request body did not contain valid UTF-8") {
        return Some("We could not read that request. Please try again.".to_string());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_field_reads_axum_own_words() {
        assert_eq!(
            missing_field("Failed to deserialize query string: missing field `from`"),
            Some("from")
        );
        assert_eq!(
            missing_field(
                "Failed to deserialize the JSON body into the target type: missing field `email` \
                 at line 1 column 40"
            ),
            Some("email")
        );
        // Nothing named, or something that is not a field identifier: no guess.
        assert_eq!(missing_field("Failed to deserialize query string"), None);
        assert_eq!(missing_field("missing field ``"), None);
        assert_eq!(missing_field("missing field `a b`"), None);
    }

    #[test]
    fn query_refusal_names_the_detail_and_keeps_the_generic_fallback() {
        let named = sentence_for(
            StatusCode::BAD_REQUEST,
            "Failed to deserialize query string: missing field `to`",
        );
        assert_eq!(
            named.as_deref(),
            Some("That request is missing a required detail: to.")
        );
        let generic = sentence_for(
            StatusCode::BAD_REQUEST,
            "Failed to deserialize query string: invalid digit found in string",
        );
        assert_eq!(
            generic.as_deref(),
            Some("That request was missing a detail it needs. Please go back and try again.")
        );
    }

    #[test]
    fn json_refusal_names_a_missing_field_and_does_not_name_a_type_mismatch() {
        let named = sentence_for(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Failed to deserialize the JSON body into the target type: missing field `name` at \
             line 1 column 2",
        );
        assert_eq!(
            named.as_deref(),
            Some("This request is missing a required field: name.")
        );
        let type_mismatch = sentence_for(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Failed to deserialize the JSON body into the target type: invalid type: integer \
             `7`, expected a string at line 1 column 12",
        );
        assert_eq!(
            type_mismatch.as_deref(),
            Some("We could not read that request. Please check what you filled in and try again.")
        );
    }
}
