//! Profile → App passwords (kanban t_c335f8fa).
//!
//! The credentials a DAV client presents. A person mints one here, is shown it ONCE, and pastes it
//! into Apple Contacts / Thunderbird / Outlook together with their CoreSwift email address. The
//! plaintext is never stored and no route returns it again — only the label, when it was made, when
//! it last worked, and whether it has been revoked.
//!
//! These are SESSION routes (`/api/dav/app-passwords`), behind the console's auth middleware: minting
//! a password that can read the whole address book is exactly the kind of act an API key must not be
//! able to perform, so it is the same door as every other console control.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// The address a client is configured with. It is the ROOT of the DAV tree: every client discovers
/// the principal and the address book from it, so there is nothing else to paste.
pub const SERVER_URL: &str = "https://app.coreswiftcrm.com/dav/";

/// How many live app passwords one person may hold. A ceiling exists so a loop in a client (or a
/// person clicking twice) cannot fill the table; it is not a plan limit.
const MAX_ACTIVE: i64 = 10;

#[derive(Serialize, FromRow)]
pub struct AppPasswordRow {
    pub id: Uuid,
    pub label: String,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// GET /api/dav/app-passwords — this person's app passwords, newest first, plus the address and the
/// user name to paste into the client.
pub async fn list(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let (user_id, tenant_id) = scope(&claims)?;
    let rows = sqlx::query_as::<_, AppPasswordRow>(
        "SELECT id, label, last_used_at, revoked_at, created_at \
           FROM dav_app_passwords \
          WHERE user_id = $1 AND tenant_id = $2 \
          ORDER BY created_at DESC",
    )
    .bind(user_id)
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await?;

    let username = sqlx::query_scalar::<_, String>("SELECT email FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?
        .unwrap_or_default();

    Ok(Json(json!({
        "passwords": rows,
        "server_url": SERVER_URL,
        // The same credential, the other surface: Apple Calendar and Thunderbird take a calendar
        // address, and it is one paste. Shown here so the panel names both doors without a second
        // credential card (kanban t_06fe2335).
        "calendar_url": format!("{SERVER_URL}calendars/{user_id}/"),
        "username": username,
    })))
}

#[derive(Deserialize)]
pub struct CreateRequest {
    pub label: Option<String>,
}

/// POST /api/dav/app-passwords — mint one. The response is the ONLY place the password exists in
/// plaintext; the row keeps the argon2 hash.
pub async fn create(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(request): Json<CreateRequest>,
) -> ApiResult<impl IntoResponse> {
    let (user_id, tenant_id) = scope(&claims)?;

    let label = request.label.unwrap_or_default().trim().to_string();
    if label.is_empty() {
        return Err(AppError::BadRequest(
            "Give this app password a name so you can recognise it later — for example \
             \"iPhone Contacts\"."
                .into(),
        ));
    }
    if label.chars().count() > 100 {
        return Err(AppError::BadRequest(
            "That name is longer than 100 characters — shorten it.".into(),
        ));
    }

    let active = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM dav_app_passwords WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user_id)
    .fetch_one(&state.db)
    .await?;
    if active >= MAX_ACTIVE {
        return Err(AppError::BadRequest(format!(
            "You already have {MAX_ACTIVE} app passwords. Revoke one you no longer use, then add \
             this one."
        )));
    }

    let password = generate_password();
    let password_hash = crate::auth::handlers::hash_password(&password)?;
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO dav_app_passwords (id, user_id, tenant_id, label, password_hash) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(user_id)
    .bind(tenant_id)
    .bind(&label)
    .bind(&password_hash)
    .execute(&state.db)
    .await?;

    let username = sqlx::query_scalar::<_, String>("SELECT email FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?
        .unwrap_or_default();

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "label": label,
            "password": password,
            "server_url": SERVER_URL,
            "username": username,
            "shown_once": true,
        })),
    ))
}

/// DELETE /api/dav/app-passwords/:id — revoke. Answers 404 for a password that is not the caller's,
/// so the route cannot be used to probe another person's rows.
pub async fn revoke(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let (user_id, tenant_id) = scope(&claims)?;
    let result = sqlx::query(
        "UPDATE dav_app_passwords SET revoked_at = NOW() \
          WHERE id = $1 AND user_id = $2 AND tenant_id = $3 AND revoked_at IS NULL",
    )
    .bind(id)
    .bind(user_id)
    .bind(tenant_id)
    .execute(&state.db)
    .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "That app password is not here — it may already have been revoked.".into(),
        ));
    }
    Ok(Json(json!({ "revoked": true })))
}

fn scope(claims: &Claims) -> ApiResult<(Uuid, Uuid)> {
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    Ok((user_id, tenant_id))
}

/// 24 characters from an alphabet with no look-alike pairs (no `l`, `1`, `I`, `O`, `0`), because a
/// person reads this off a screen and types it into a phone.
fn generate_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(bytes.len());
    for byte in bytes {
        out.push(ALPHABET[(byte as usize) % ALPHABET.len()] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_generated_password_is_long_and_has_no_look_alike_characters() {
        let password = generate_password();
        assert_eq!(password.chars().count(), 24);
        for ch in password.chars() {
            assert!(
                !matches!(ch, 'l' | '1' | 'I' | 'O' | '0'),
                "look-alike {ch} in {password}"
            );
            assert!(ch.is_ascii_alphanumeric(), "unexpected {ch}");
        }
        assert_ne!(generate_password(), generate_password());
    }
}
