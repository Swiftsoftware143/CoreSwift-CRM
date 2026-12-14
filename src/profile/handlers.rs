//! Profile handlers — read/rename the caller's own user row, change its password, and carry the
//! caller's own profile PICTURE.
//!
//! Everything here is scoped to the TOKEN SUBJECT (`claims.sub` = users.id). No id is ever taken
//! from the request, so one tenant can never edit another's user, and a platform admin gets no
//! extra reach through these routes. The ONE anonymous read (`serve_avatar`) is keyed by the
//! unguessable user uuid and returns nothing but the picture that user uploaded — the same
//! accept-store-serve path as the tenant email logo, see [`crate::image_store`].
//!
//! Routes:
//! * `GET  /api/profile`            — the caller's own record, incl. the REAL `plan_name`
//! * `PUT  /api/profile`            — `{name?, username?, company?}`; blank name refused 4xx
//! * `PUT  /api/profile/password`   — `{current_password, new_password}`; wrong current -> 401
//! * `POST /api/profile/avatar`     — raw image bytes (magic-byte sniffed, <=2 MB), stored per user
//! * `DELETE /api/profile/avatar`   — remove the caller's own picture; initials placeholder comes back
//! * `GET  /api/avatars/:user_id`   — PUBLIC: serve the stored bytes (mounted in main.rs)

use axum::{
    extract::{Extension, Path, Request, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::handlers::{hash_password, verify_password};
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// Same floor the register flow enforces (`auth::handlers::register`), so a password that could
/// never have been created cannot be set through this route either.
const MIN_PASSWORD_LEN: usize = 8;
const MAX_NAME_LEN: usize = 100;
/// `users.username` / `users.company` are varchar(100) / varchar(255) (migration 118); refuse an
/// over-long value here so it is a clean 4xx instead of a database error surfacing as a 500.
const MAX_USERNAME_LEN: usize = 100;
const MAX_COMPANY_LEN: usize = 255;
/// `webhook::actions` creates invited users with this literal; it is not a verifiable hash.
const PLACEHOLDER_HASH: &str = "PLACEHOLDER_HASH";

#[derive(Debug, serde::Deserialize)]
pub struct UpdateProfileRequest {
    pub name: Option<String>,
    pub username: Option<String>,
    pub company: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, sqlx::FromRow)]
struct ProfileRow {
    id: Uuid,
    tenant_id: Uuid,
    name: String,
    email: String,
    role: String,
    username: Option<String>,
    company: Option<String>,
    avatar_url: Option<String>,
}

fn subject(claims: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)
}

/// The caller-facing shape of the profile record.
fn profile_json(row: &ProfileRow, plan_name: Option<String>) -> Value {
    json!({
        "id": row.id,
        "tenant_id": row.tenant_id,
        "name": row.name,
        "email": row.email,
        "role": row.role,
        "username": row.username,
        "company": row.company,
        "avatar_url": row.avatar_url,
        "plan_name": plan_name,
    })
}

/// The tenant's OWN plan name — the REAL level, never a guess.
///
/// Mirrors the resolution `GET /api/billing/subscription` already answers to this same console:
/// the tenant's `tenant_plans` row joined to its `plans` row, and the `free` plan when the tenant
/// holds no subscription row at all (a tenant with no row really is on free — that is the route's
/// own declared default, not a fallback invented here).
async fn resolve_plan_name(db: &sqlx::PgPool, tenant_id: Uuid) -> Result<Option<String>, AppError> {
    let name: Option<String> = sqlx::query_scalar(
        "SELECT p.name FROM tenant_plans tp \
         JOIN plans p ON p.id = tp.plan_id \
         WHERE tp.tenant_id = $1 \
         ORDER BY tp.created_at DESC LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    if name.is_some() {
        return Ok(name);
    }
    let free: Option<String> =
        sqlx::query_scalar("SELECT name FROM plans WHERE slug = 'free' LIMIT 1")
            .fetch_optional(db)
            .await?;
    Ok(free)
}

/// GET /api/profile — the caller's own profile, incl. the real plan name and picture URL.
pub async fn get_profile(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let id = subject(&c)?;
    let row = sqlx::query_as::<_, ProfileRow>(
        "SELECT id, tenant_id, name, email, role, username, company, avatar_url \
         FROM users WHERE id = $1 AND is_active = true",
    )
    .bind(id)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Profile not found".to_string()))?;

    let plan_name = resolve_plan_name(&s.db, row.tenant_id).await?;
    Ok(Json(profile_json(&row, plan_name)))
}

/// PUT /api/profile — update the caller's own profile.
///
/// `name` is required and may not be blank (4xx). `username` and `company` are OPTIONAL: an absent
/// key leaves the stored value untouched, an empty string CLEARS it (the console's Company field
/// is clearable), so a rename never silently wipes the other two fields.
///
/// FREE-TEXT HYGIENE (the house rule on every CRM write door). An invisible NUL pasted out of a
/// spreadsheet, a document or another CRM is STRIPPED, not refused: Postgres cannot store it in a
/// text column, so one invisible byte used to fail the whole statement and answer
/// `500 {"code":500,"error":true,"message":"Database error"}` with the entire profile save lost and
/// no field named. Measured live 2026-11-27 on this app's running binary (probe identity,
/// `x-swift-harness`, `credentials_emailed=false`): a clean `PUT /api/profile` answered 200 while
/// the same call with U+0000 in `name`, in `username` and in `company` answered 500 for all three.
/// A NAME is a single-line value, so any OTHER control character is refused BY NAME (a line break
/// in a name is a paste accident), while `username`/`company` keep the clear-on-empty contract.
pub async fn update_profile(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<UpdateProfileRequest>,
) -> ApiResult<impl IntoResponse> {
    let id = subject(&c)?;
    let name = crate::security::free_text::single_line(
        req.name.as_deref().unwrap_or(""),
        "name",
        MAX_NAME_LEN,
    )?;

    // Absent = leave untouched; present = write what the field says (blank clears it).
    let (username_set, username_value) = match req.username.as_deref() {
        None => (false, String::new()),
        Some(raw) => (
            true,
            crate::security::free_text::optional_line(Some(raw), "username", MAX_USERNAME_LEN)?
                .unwrap_or_default(),
        ),
    };
    let (company_set, company_value) = match req.company.as_deref() {
        None => (false, String::new()),
        Some(raw) => (
            true,
            crate::security::free_text::optional_line(Some(raw), "company", MAX_COMPANY_LEN)?
                .unwrap_or_default(),
        ),
    };

    let row = sqlx::query_as::<_, ProfileRow>(
        "UPDATE users SET \
           name = $2, \
           username = CASE WHEN $3 THEN NULLIF($4, '') ELSE username END, \
           company  = CASE WHEN $5 THEN NULLIF($6, '') ELSE company  END, \
           updated_at = NOW() \
         WHERE id = $1 AND is_active = true \
         RETURNING id, tenant_id, name, email, role, username, company, avatar_url",
    )
    .bind(id)
    .bind(&name)
    .bind(username_set)
    .bind(&username_value)
    .bind(company_set)
    .bind(&company_value)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Profile not found".to_string()))?;

    Ok(Json(
        json!({ "message": "Profile updated", "profile": profile_json(&row, None) }),
    ))
}

/// PUT /api/profile/password — change the caller's own password.
///
/// The current password is required and verified against the stored argon2 hash: a stolen session
/// token must not be enough to lock the real owner out of the account. A WRONG password answers
/// 401 "Current password is incorrect" (the sentence the form shows); it does not say whether the
/// account exists. A too-short or unchanged new password is a 422.
pub async fn change_password(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<ChangePasswordRequest>,
) -> ApiResult<impl IntoResponse> {
    let id = subject(&c)?;

    if req.new_password.chars().count() < MIN_PASSWORD_LEN {
        return Err(AppError::Validation(format!(
            "Password must be at least {} characters",
            MIN_PASSWORD_LEN
        )));
    }
    if req.new_password == req.current_password {
        return Err(AppError::Validation(
            "New password must be different from the current password".to_string(),
        ));
    }

    let stored: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1 AND is_active = true")
            .bind(id)
            .fetch_optional(&s.db)
            .await?;
    let stored = stored.ok_or(AppError::Unauthorized)?;

    // Invited-but-never-registered users carry a literal placeholder; refusing beats accepting a
    // "current password" that is really the placeholder text.
    if stored == PLACEHOLDER_HASH {
        return Err(AppError::BadRequest(
            "This account has no password set yet — finish the invite flow first.".to_string(),
        ));
    }

    if !verify_password(&req.current_password, &stored)? {
        return Err(AppError::UnauthorizedReason(
            "Current password is incorrect".to_string(),
        ));
    }

    let new_hash = hash_password(&req.new_password)?;
    // `password_undelivered = false` (kanban t_d841df4f): a customer who changes their own password
    // obviously has one they can use, so the "choose your own password" door has nothing left to set.
    sqlx::query(
        "UPDATE users SET password_hash = $2, password_changed_at = NOW(), \
         password_set_at = NOW(), password_undelivered = false, updated_at = NOW() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(&new_hash)
    .execute(&s.db)
    .await?;

    Ok(Json(json!({ "message": "Password updated" })))
}

/// POST /api/profile/avatar — accept the caller's own picture, store it, and point
/// `users.avatar_url` at the user-scoped serve URL.
///
/// The URL is version-stamped (`?v=<epoch>`) so a browser keys on the bytes rather than on a
/// cached 200. One writer per field: this touches only `user_avatars` and `users.avatar_url`.
pub async fn upload_avatar(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    headers: HeaderMap,
    request: Request,
) -> ApiResult<Json<Value>> {
    let id = subject(&c)?;
    // STORAGE (B206): the same file door rule as the workspace logo — a full account takes no new
    // files, while its mail keeps arriving and nothing is deleted.
    if let Ok(tenant_id) = Uuid::parse_str(&c.aid) {
        crate::private_email::storage::enforce_new_file_room(&s.db, tenant_id, "picture").await?;
    }
    let (source_content_type, bytes) =
        crate::image_store::read_request_image(&s, &headers, request).await?;
    let source_bytes = bytes.len();
    // NORMALISE (2026-12-06): the picture is DRAWN at 72 px on this screen and smaller in the
    // header chip, so there is no reason to keep the multi-megabyte camera original the picker
    // sent. Fit it inside `image_store::AVATAR_STORE_PX` and re-encode as PNG, the same pipeline
    // the workspace logo already uses — so any client (browser, phone, API) gets the same result
    // and the stored bytes and declared type always agree. An animated GIF keeps its original
    // bytes: the decoder returns only the first frame, and losing the animation would be a
    // regression for a customer who chose one.
    let (content_type, bytes) = if source_content_type == "image/gif" {
        (source_content_type.to_string(), bytes)
    } else {
        let (png, _w, _h) =
            tokio::task::spawn_blocking(move || crate::image_store::process_avatar(&bytes))
                .await
                .map_err(|e| AppError::Internal(format!("Could not process that picture: {e}")))?
                .map_err(|detail| {
                    AppError::BadRequest(format!("That picture could not be read: {detail}"))
                })?;
        ("image/png".to_string(), png)
    };
    let byte_len = bytes.len();

    sqlx::query(
        "INSERT INTO user_avatars (user_id, content_type, bytes, updated_at) \
         VALUES ($1, $2, $3, NOW()) \
         ON CONFLICT (user_id) DO UPDATE SET \
           content_type = EXCLUDED.content_type, \
           bytes = EXCLUDED.bytes, \
           updated_at = NOW()",
    )
    .bind(id)
    .bind(&content_type)
    .bind(&bytes)
    .execute(&s.db)
    .await?;

    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let avatar_url = format!("/api/avatars/{id}?v={epoch}");

    sqlx::query("UPDATE users SET avatar_url = $2, updated_at = NOW() WHERE id = $1")
        .bind(id)
        .bind(&avatar_url)
        .execute(&s.db)
        .await?;

    Ok(Json(json!({
        "avatar_url": avatar_url,
        "content_type": content_type,
        "bytes": byte_len,
        // The picture as the caller sent it, so a console can tell "we shrank it" from "it was
        // already small" without reading the byte counts.
        "source_bytes": source_bytes,
        "source_content_type": source_content_type,
    })))
}

/// `DELETE /api/profile/avatar` — remove the caller's OWN profile picture.
///
/// The upload twin only ever REPLACES the row (`ON CONFLICT (user_id) DO UPDATE`), so before this
/// route existed a picture could be swapped for another one but never taken down: a customer who
/// wanted their initial-letter placeholder back had no way to ask, and the Profile screen could
/// only offer "choose a file". Every other app in the fleet carries this DELETE twin for the same
/// reason, so this closes the parity gap (kanban t_d6991cd1).
///
/// It writes the SESSION's own user — there is no path id to spoof, the same rule `upload_avatar`
/// follows — and is idempotent: `removed` reports whether a row was actually there, so calling it
/// on an account with no picture answers 200 rather than inventing a 404 for a state that is
/// already what the caller asked for. `avatar_url` comes back empty so the console can repaint
/// from the response instead of re-reading `GET /api/profile`.
///
/// TWO places carry the picture and both must be cleared in ONE transaction: the BYTES in
/// `user_avatars` (what `serve_avatar` streams) and the POINTER on `users.avatar_url` (what
/// `get_profile` hands the console, and what the Profile screen and the header chip key their
/// picture/placeholder off). The upload writes both; a delete that cleared only the bytes would
/// leave `GET /api/profile` still returning a URL that 404s, so the screen would keep painting a
/// picture that is gone — the pointer shape's own trap, measured live on FunnelSwift before its
/// transaction was added.
pub async fn delete_avatar(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let id = subject(&c)?;

    let mut tx = s.db.begin().await?;
    let removed = sqlx::query("DELETE FROM user_avatars WHERE user_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    sqlx::query("UPDATE users SET avatar_url = NULL, updated_at = NOW() WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    Ok(Json(json!({
        "status": "ok",
        "removed": removed,
        "avatar_url": "",
    })))
}

/// `GET /api/avatars/:user_id` — PUBLIC: serve the stored bytes, or 404.
///
/// Deliberately reads nothing else: no name, no email, no existence of the user beyond whether a
/// picture row exists. The user id is an unguessable uuid. Mounted OUTSIDE the auth middleware in
/// main.rs because an `<img src>` carries no bearer token (see auth::route_policy [PUBLIC_ROUTES]).
pub async fn serve_avatar(
    State(s): State<AppState>,
    Path(user_id): Path<Uuid>,
) -> ApiResult<Response> {
    let row: Option<(String, Vec<u8>)> =
        sqlx::query_as("SELECT content_type, bytes FROM user_avatars WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(&s.db)
            .await?;
    match row {
        Some((content_type, bytes)) => crate::image_store::image_response(content_type, bytes),
        None => Err(AppError::NotFound(
            "No profile picture for this user".into(),
        )),
    }
}
