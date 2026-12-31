//! IS THIS CALLER ALREADY OURS? — the internal lookup Spam Shield asks before it screens a call
//! (David 2026-12-31).
//!
//! Spam Shield (Missed Call Respondr) sits in front of a business's phone line and ships OFF. Before it
//! answers a call from a number it does not know, it asks CoreSwift ONE question: is this caller
//! already a contact or a lead in this workspace? If yes, the call is left alone and rings exactly
//! as it does today — a regular customer must never be treated like a stranger.
//!
//! # The door
//!
//! `POST /api/v1/internal/contact-lookup`, `x-internal-key` (the fleet's shared INTERNAL_SYNC_KEY,
//! the same secret the other `/api/internal/*` doors use; an app with no key configured authorises
//! nothing).
//!
//! ```text
//! { "tenant_id": "<CoreSwift workspace uuid>", "phone": "+1 720 555 0142" }
//! { "workspace_key": "csk_…",                 "phone": "+1 720 555 0142" }
//! ```
//!
//! Either identity works, and both name the SAME thing — the workspace:
//!
//! * `workspace_key` is the workspace's own issued key, which Missed Call Respondr already stores to push
//!   leads to `/api/external/contacts`. The workspace is whatever that key belongs to, so a sibling
//!   app that has never been told our workspace id can still ask correctly.
//! * `tenant_id` is a CoreSwift workspace id, used only when the key was not sent. A uuid that is
//!   NOT a CoreSwift workspace is refused with 400 and a sentence — never answered `known: false`,
//!   because a wrong identity that silently says "stranger" is how a real customer gets screened.
//!
//! # The answer
//!
//! `200 {"known": true}` or `200 {"known": false}` — the boolean and nothing else. No name, no
//! email, no address: the caller is deciding whether to ring a phone, and the least it can be told
//! is the least it needs.
//!
//! # What counts
//!
//! * a CONTACT of that workspace — in CoreSwift a lead IS a contact (sibling apps push leads to
//!   `/api/external/contacts`), so one table answers both halves of the question;
//! * the number is compared on its LAST 10 DIGITS, so `+1 720 555 0142`, `(720) 555-0142` and
//!   `7205550142` are the same person;
//! * an INACTIVE contact does not count (`is_active = false` is what the console's own list and
//!   search filter out — an archived contact is not somebody who should ring through);
//! * a DELETED contact does not count, because the row is gone (the Trash keeps a snapshot, not the
//!   row), and a restored one counts again;
//! * CoreSwift has no separate blocked/spam phone list — there is nothing to exclude beyond the
//!   above, and this is stated rather than implied.
//!
//! # Read-only, and quiet
//!
//! No insert, no update, no event, no activity row, no outbound message, no stored number, and no
//! API metering: the lookup does NOT stamp `last_used_at` and does NOT spend the workspace's daily
//! API ceiling. A door that runs every time a phone rings must be free.
//!
//! The query runs in the resolved workspace's own tenant scope, so row-level security is a second
//! wall behind the `tenant_id = $1` filter — a number that belongs to another workspace cannot be
//! seen even by a mistake in this file.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// A phone reduced to the 10 digits that identify a person, or None when there are not that many.
///
/// Anything shorter cannot be compared meaningfully: a 7-digit local number matches thousands of
/// people, and answering `known: true` on that would silence the screen for strangers.
pub fn last_ten_digits(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 10 {
        return None;
    }
    Some(digits[digits.len() - 10..].to_string())
}

fn key_hash(key: &str) -> String {
    let mut h = Sha256::new();
    h.update(key.as_bytes());
    hex::encode(h.finalize())
}

/// The workspace this call is about: from the caller's stored issued key when one was sent, else
/// from a CoreSwift workspace id. A value that names no workspace is a 400 with a sentence — never
/// a silent `known: false`.
async fn resolve_workspace(s: &AppState, req: &Value) -> Result<Uuid, AppError> {
    let workspace_key = req
        .get("workspace_key")
        .or_else(|| req.get("api_key"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty());

    if let Some(key) = workspace_key {
        let hash = key_hash(key);
        let tenant: Option<Uuid> = sqlx::query_scalar(
            "SELECT k.tenant_id FROM personal_api_keys k
              WHERE k.key_hash = $1 AND k.is_active = true
                AND coalesce((SELECT (u.is_active AND u.closed_at IS NULL) FROM users u WHERE u.id = k.user_id), false)",
        )
        .bind(&hash)
        .fetch_optional(&s.db)
        .await
        .map_err(AppError::Database)?;
        return tenant.ok_or_else(|| {
            AppError::BadRequest(
                "workspace_key does not match an active key of any CoreSwift workspace.".into(),
            )
        });
    }

    let raw = req
        .get("tenant_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            AppError::BadRequest(
                "send the CoreSwift workspace: tenant_id (the workspace uuid) or workspace_key (the \
                 workspace's issued key)."
                    .into(),
            )
        })?;
    let id = Uuid::parse_str(raw)
        .map_err(|_| AppError::BadRequest("tenant_id must be a uuid.".into()))?;

    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM tenants WHERE id = $1")
        .bind(id)
        .fetch_optional(&s.db)
        .await
        .map_err(AppError::Database)?;
    exists.ok_or_else(|| {
        AppError::BadRequest(
            "tenant_id is not a CoreSwift workspace. Send the CoreSwift workspace uuid, or the \
             workspace's issued key as workspace_key."
                .into(),
        )
    })
}

/// `POST /api/v1/internal/contact-lookup` — see the module docs.
pub async fn contact_lookup(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> ApiResult<Json<Value>> {
    // THE SHARED KEY, AND FAIL CLOSED: an app with no INTERNAL_SYNC_KEY configured authorises
    // nothing (an empty configured key must never match an empty header).
    let presented = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let expected = s.config.internal_sync_key.as_str();
    if expected.is_empty() || presented != expected {
        return Err(AppError::Unauthorized);
    }

    let phone_raw = req
        .get("phone")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::BadRequest("phone is required.".into()))?;
    let last10 = last_ten_digits(phone_raw).ok_or_else(|| {
        AppError::BadRequest(
            "phone must carry at least 10 digits — a shorter number cannot be matched to a person."
                .into(),
        )
    })?;

    let tenant_id = resolve_workspace(&s, &req).await?;

    // IN THE WORKSPACE'S OWN SCOPE: row-level security is the second wall behind `tenant_id = $1`.
    // One indexed EXISTS — the expression matches idx_contacts_phone_last10 exactly.
    let known = crate::tenant_context::scope(Some(tenant_id), async {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
                 SELECT 1 FROM contacts
                  WHERE tenant_id = $1
                    AND is_active = true
                    AND phone IS NOT NULL
                    AND right(regexp_replace(phone, '[^0-9]', '', 'g'), 10) = $2
             )",
        )
        .bind(tenant_id)
        .bind(&last10)
        .fetch_one(&s.db)
        .await
    })
    .await
    .map_err(AppError::Database)?;

    // THE BOOLEAN AND NOTHING ELSE.
    Ok(Json(json!({ "known": known })))
}

#[cfg(test)]
mod tests {
    use super::last_ten_digits;

    /// THE FORMATTING MUST NOT MATTER: every way a person or a phone writes the same number
    /// reduces to the same ten digits.
    #[test]
    fn one_number_many_spellings() {
        let want = Some("7205550142".to_string());
        for spelled in [
            "+17205550142",
            "+1 720 555 0142",
            "(720) 555-0142",
            "720.555.0142",
            "1-720-555-0142",
            " 7205550142 ",
            "tel:+1-720-555-0142",
        ] {
            assert_eq!(last_ten_digits(spelled), want, "{spelled}");
        }
    }

    /// A number too short to identify one person answers None — never a guessed match, because
    /// `known: true` on a 7-digit local number would silence the screen for strangers.
    #[test]
    fn too_short_is_not_a_match() {
        assert_eq!(last_ten_digits("555-0142"), None);
        assert_eq!(last_ten_digits(""), None);
        assert_eq!(last_ten_digits("call me"), None);
    }

    /// A number with a country code in front still matches on its last ten digits.
    #[test]
    fn a_country_code_does_not_change_who_it_is() {
        assert_eq!(
            last_ten_digits("+44 20 7946 0958"),
            Some("2079460958".to_string())
        );
    }
}
