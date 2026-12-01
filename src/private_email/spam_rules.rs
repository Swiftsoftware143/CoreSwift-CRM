//! Account-level anti-spam rules (kanban t_c38041bf, David 2026-12-01).
//!
//! The provider layer already files what it scores as spam and refuses machine mail a contact
//! row; what a customer could not do was tell the app about a sender it does not know. This module
//! is the ONE place that answers "what does this account want to happen to mail from this sender",
//! and [`evaluate`] is called exactly once per inbound delivery — there is no second copy in the
//! ticket path.
//!
//! Precedence, in this order:
//!   1. `allow_sender` / `allow_domain` — beats the provider's spam verdict AND any block rule;
//!   2. `block_sender` / `block_domain` — the message is STORED in Spam exactly as the
//!      provider-spam arm stores it (no contact, no ticket, no auto-reply). Nothing is dropped.
//!   3. no rule — the provider's own verdict stands.
//!
//! Tenant comes from the session only, and the writes are owner/admin, matching the mail
//! infrastructure routes they sit beside. A member may read the list.

use axum::{
    extract::{Path, State},
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::middleware::require_account_admin_for;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// The four rule arms, in one place so the CHECK in the migration and the API cannot drift.
pub const KINDS: [&str; 4] = [
    "block_sender",
    "block_domain",
    "allow_sender",
    "allow_domain",
];

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SpamRuleRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub kind: String,
    pub value: String,
    pub note: Option<String>,
    pub is_active: bool,
    pub created_by: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSpamRuleRequest {
    pub kind: String,
    pub value: String,
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSpamRuleRequest {
    pub is_active: Option<bool>,
    pub note: Option<String>,
}

/// What this account wants done with a delivery from this sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Keep it out of Spam even when the provider flagged it.
    Allow,
    /// File it in Spam exactly as the provider-spam arm does.
    Block(&'static str),
    /// No rule — the provider's verdict stands.
    Provider,
}

/// Sender and domain are compared lowercased and trimmed, on both sides (the migration's trigger
/// normalises the stored value; this normalises the arriving one).
pub fn normalise(value: &str) -> String {
    value.trim().to_lowercase()
}

fn domain_of(sender: &str) -> Option<String> {
    sender
        .rsplit_once('@')
        .map(|(_, d)| d.trim().to_lowercase())
        .filter(|d| !d.is_empty())
}

/// The one verdict function. Called once per delivery, before the message is stored, because the
/// folder the row lands in is decided at insert time.
pub async fn evaluate(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    from_address: &str,
) -> Result<Verdict, AppError> {
    let sender = normalise(from_address);
    if sender.is_empty() {
        return Ok(Verdict::Provider);
    }
    let domain = domain_of(&sender);

    // One query for both arms: the sender arm matches the exact address, the domain arm the bare
    // domain after the `@`. A block on "example.com" therefore catches every sender on it, which is
    // what the screen says it does.
    let kinds: Vec<(String,)> = sqlx::query_as(
        "SELECT kind FROM private_email_spam_rules
          WHERE tenant_id = $1
            AND is_active
            AND (
                (kind IN ('allow_sender', 'block_sender') AND value = $2)
                OR (kind IN ('allow_domain', 'block_domain') AND value = $3)
            )",
    )
    .bind(tenant_id)
    .bind(&sender)
    .bind(domain.as_deref().unwrap_or(""))
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;

    // Allow wins over everything. A customer who rescued a good sender must not keep losing mail
    // because a block typed months earlier also matches.
    if kinds.iter().any(|(k,)| k.starts_with("allow_")) {
        return Ok(Verdict::Allow);
    }
    if kinds.iter().any(|(k,)| k == "block_sender") {
        return Ok(Verdict::Block("block_sender"));
    }
    if kinds.iter().any(|(k,)| k == "block_domain") {
        return Ok(Verdict::Block("block_domain"));
    }
    Ok(Verdict::Provider)
}

fn account(claims: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)
}

/// `GET /api/private-email/spam-rules` — the account's own rules. A member may read.
pub async fn list_rules(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Json<serde_json::Value>> {
    let tenant_id = account(&claims)?;
    let rows = sqlx::query_as::<_, SpamRuleRow>(
        "SELECT id, tenant_id, kind, value, note, is_active, created_by, created_at, updated_at
           FROM private_email_spam_rules
          WHERE tenant_id = $1
          ORDER BY created_at DESC, kind, value",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;
    Ok(Json(serde_json::json!({ "rules": rows })))
}

/// `POST /api/private-email/spam-rules` — owner/admin only.
///
/// Idempotent by design: adding a rule that already exists re-activates it (and replaces the note
/// when one is given) instead of answering a duplicate error. That is the behaviour the screen
/// promises — pressing "Block sender" twice cannot fail.
pub async fn create_rule(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<CreateSpamRuleRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    require_account_admin_for(&claims, "block or allow a sender")?;
    let tenant_id = account(&claims)?;
    let created_by = Uuid::parse_str(&claims.sub).ok();

    let kind = req.kind.trim().to_lowercase();
    if !KINDS.contains(&kind.as_str()) {
        return Err(AppError::BadRequest(format!(
            "a spam rule must be one of {}",
            KINDS.join(", ")
        )));
    }
    let value = normalise(&req.value);
    if value.is_empty() {
        return Err(AppError::BadRequest(
            "a spam rule needs a sender address or a domain".to_string(),
        ));
    }
    let is_sender = kind.ends_with("_sender");
    if is_sender && !value.contains('@') {
        return Err(AppError::BadRequest(
            "a sender rule needs a full email address, for example bob@example.com".to_string(),
        ));
    }
    if !is_sender && value.contains('@') {
        return Err(AppError::BadRequest(
            "a domain rule needs the domain only, for example example.com".to_string(),
        ));
    }

    let note = req.note.as_deref().map(str::trim).filter(|n| !n.is_empty());

    let row = sqlx::query_as::<_, SpamRuleRow>(
        "INSERT INTO private_email_spam_rules (tenant_id, kind, value, note, is_active, created_by)
         VALUES ($1, $2, $3, $4, true, $5)
         ON CONFLICT (tenant_id, kind, value)
         DO UPDATE SET is_active = true,
                       note = COALESCE(EXCLUDED.note, private_email_spam_rules.note),
                       updated_at = NOW()
         RETURNING id, tenant_id, kind, value, note, is_active, created_by, created_at, updated_at",
    )
    .bind(tenant_id)
    .bind(&kind)
    .bind(&value)
    .bind(note)
    .bind(created_by)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;

    tracing::info!(
        tenant = %tenant_id,
        kind = %row.kind,
        value = %row.value,
        "spam rule saved"
    );
    Ok(Json(serde_json::json!({ "rule": row })))
}

/// `PATCH /api/private-email/spam-rules/:id` — switch a rule off/on or change its note.
/// The value and kind are not editable: a different sender is a different rule, so the screen
/// removes and adds, and this route cannot turn one rule into another behind the screen's back.
pub async fn update_rule(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateSpamRuleRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    require_account_admin_for(&claims, "change a spam rule")?;
    let tenant_id = account(&claims)?;
    let note = req.note.as_deref().map(str::trim).filter(|n| !n.is_empty());

    let row = sqlx::query_as::<_, SpamRuleRow>(
        "UPDATE private_email_spam_rules
            SET is_active = COALESCE($3, is_active),
                note = COALESCE($4, note),
                updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2
          RETURNING id, tenant_id, kind, value, note, is_active, created_by, created_at, updated_at",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(req.is_active)
    .bind(note)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::NotFound("Spam rule not found on this account".to_string()))?;

    Ok(Json(serde_json::json!({ "rule": row })))
}

/// `DELETE /api/private-email/spam-rules/:id` — the account's own rule only. The next delivery
/// after this behaves exactly as it did before any rule existed.
pub async fn delete_rule(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<serde_json::Value>> {
    require_account_admin_for(&claims, "remove a spam rule")?;
    let tenant_id = account(&claims)?;
    let deleted = sqlx::query_scalar::<_, Uuid>(
        "DELETE FROM private_email_spam_rules WHERE id = $1 AND tenant_id = $2 RETURNING id",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::NotFound("Spam rule not found on this account".to_string()))?;

    tracing::info!(tenant = %tenant_id, rule = %deleted, "spam rule removed");
    Ok(Json(serde_json::json!({ "deleted": deleted })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalise_trims_and_lowercases() {
        assert_eq!(normalise("  Bob@Example.COM \n"), "bob@example.com");
    }

    #[test]
    fn domain_is_taken_from_the_last_at() {
        assert_eq!(
            domain_of("bob@mail.example.com").as_deref(),
            Some("mail.example.com")
        );
        assert_eq!(domain_of("not-an-address"), None);
    }
}
