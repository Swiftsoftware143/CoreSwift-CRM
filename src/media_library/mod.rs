//! The per-account MEDIA LIBRARY (kanban t_0db3e0ed): logos, email images and avatars.
//!
//! ONE account-level store (`media_assets`, keyed by tenant) and ONE stable public address per
//! asset: `/api/public/media/<id>`. A surface (the account branding logo, the acting user's
//! avatar, an email template's image) REFERENCES that address — it never copies the bytes — so
//! replacing the image in place keeps the id and every surface already pointing at it shows the
//! new picture with no edit on each item.
//!
//! * `GET /api/public/media/:id` — anonymous read of a PUBLISHED asset only. An unpublished draft
//!   is 404 for everyone (including another account), so a draft can never leak.
//! * `/api/media-library/assets/**` — the console + workspace API-key surface (`key_or_session`):
//!   list, upload (JSON with base64 image), get, rename/publish, replace bytes, delete, use.
//! * `use` writes only the pointer: `tenants.logo_url` for `branding_logo`, `users.avatar_url`
//!   for `avatar`; `email_image` just hands back the public address to embed.
//!
//! MEDIA ISOLATION (David 2026-12-16): the bytes live in Cloudflare R2, never in Postgres and never
//! on local disk (the container holds only its release binary and `migrations/`). Every object key
//! is `<app>/<account_id>/<asset_id>.<ext>` — `coreswift/<tenant_id>/<asset_id>.<ext>` — inside the
//! app's private bucket (`sws-training-coreswift`, the bucket this app already owns). The database
//! carries METADATA + the key only. Reads are always scoped by the caller's own `tenant_id`, so an
//! asset id that belongs to another account answers 404 (never a row, never bytes, never a signed
//! link); a signed URL can only be minted from a row the caller owns.

use axum::{
    body::Body,
    extract::{Path, Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
    Extension, Json, Router,
};
use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::client_portal::r2::R2;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

pub mod mcp;

/// The most image bytes an upload may carry. The HTTP envelope this app reads is 2 MB; base64
/// inflates by a third, so the raw image ceiling leaves room for the JSON wrapper.
pub const MAX_MEDIA_BYTES: usize = 1_400_000;

/// Purpose vocabulary — what the image is for on the account. `general` is any other image.
pub const PURPOSES: [&str; 4] = ["logo", "email_image", "avatar", "general"];

/// The stable public address of an asset. No version in the path: replacing the bytes keeps the
/// same address so every surface that stored this link updates with no edit.
pub fn public_url(id: Uuid) -> String {
    format!("/api/public/media/{id}")
}

/// The console preview address (needs the workspace credential; serves drafts too).
pub fn content_url(id: Uuid, version: i32) -> String {
    format!("/api/media-library/assets/{id}/content?v={version}")
}

/// The app segment of every object key in the bucket (media isolation rule).
pub const KEY_PREFIX: &str = "coreswift";

/// The private bucket this app already owns (its training bucket). Media sits under
/// `coreswift/<account_id>/<asset_id>.<ext>` so it can never collide with training videos.
const DEFAULT_BUCKET: &str = "sws-training-coreswift";

/// The object key for one asset: `<app>/<account_id>/<asset_id>.<ext>`.
pub fn object_key(tenant_id: Uuid, asset_id: Uuid, content_type: &str) -> String {
    format!(
        "{KEY_PREFIX}/{tenant_id}/{asset_id}.{}",
        ext_of(content_type)
    )
}

fn ext_of(content_type: &str) -> &'static str {
    match content_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        _ => "webp",
    }
}

/// The R2 signer for media, built once. Configuration: `R2_MEDIA_*` when set, else the app's
/// training-bucket credential (`R2_TRAINING_*`). Absent configuration is not a boot error — uploads
/// answer an honest refusal instead of writing bytes somewhere they do not belong.
pub(crate) fn store() -> Option<&'static R2> {
    use std::sync::OnceLock;
    static STORE: OnceLock<Option<R2>> = OnceLock::new();
    STORE
        .get_or_init(|| {
            let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
            let bucket = get("R2_MEDIA_BUCKET")
                .or_else(|| get("R2_TRAINING_BUCKET"))
                .unwrap_or_else(|| DEFAULT_BUCKET.to_string());
            let endpoint = get("R2_MEDIA_ENDPOINT")
                .or_else(|| get("R2_TRAINING_ENDPOINT"))
                .or_else(|| get("R2_ENDPOINT"))?;
            let access_key = get("R2_MEDIA_ACCESS_KEY")
                .or_else(|| get("R2_TRAINING_ACCESS_KEY"))
                .or_else(|| get("R2_ACCESS_KEY_ID"))?;
            let secret_key = get("R2_MEDIA_SECRET")
                .or_else(|| get("R2_TRAINING_SECRET"))
                .or_else(|| get("R2_SECRET_ACCESS_KEY"))?;
            R2::for_bucket(&endpoint, &bucket, &access_key, &secret_key)
        })
        .as_ref()
}

fn storage_unconfigured() -> AppError {
    AppError::ServiceUnavailable(
        "Image storage is not configured on this deployment; the image was not saved.".into(),
    )
}

#[derive(Debug, sqlx::FromRow)]
struct AssetRow {
    id: Uuid,
    name: String,
    purpose: String,
    content_type: String,
    byte_size: i32,
    width_px: Option<i32>,
    height_px: Option<i32>,
    is_published: bool,
    version: i32,
    r2_key: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct AssetUpload {
    pub name: Option<String>,
    pub purpose: Option<String>,
    #[serde(default)]
    pub is_published: Option<bool>,
    pub data_base64: Option<String>,
    /// Accepted and ignored: the type is always recognised from the MAGIC BYTES, never the label.
    #[serde(default)]
    pub content_type: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AssetPatch {
    pub name: Option<String>,
    pub purpose: Option<String>,
    pub is_published: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct UseBody {
    pub surface: String,
}

// ── helpers ────────────────────────────────────────────────────────────────────────────────────

fn tenant_of(claims: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)
}

/// A console session's account admin OR the workspace's own issued key — the same rule the legal
/// library uses, so every console action is reachable by the workspace API key and an MCP tool.
fn require_admin(claims: &Claims) -> Result<(), AppError> {
    if crate::auth::middleware::is_account_admin(&claims.role)
        || claims.role == "impersonated"
        || matches!(
            claims.role.as_str(),
            "workspace" | "read_write_no_delete" | "read_write"
        )
    {
        Ok(())
    } else {
        Err(AppError::ForbiddenReason(
            "Only an account admin can change the media library.".into(),
        ))
    }
}

fn clean_name(raw: &str) -> Result<String, AppError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest(
            "Give the image a name before saving it.".into(),
        ));
    }
    if name.chars().count() > 120 {
        return Err(AppError::BadRequest(
            "The image name must be 120 characters or fewer.".into(),
        ));
    }
    if name.chars().any(|c| c.is_control()) {
        return Err(AppError::BadRequest(
            "The image name cannot contain control characters.".into(),
        ));
    }
    Ok(name.to_string())
}

fn clean_purpose(raw: &str) -> Result<String, AppError> {
    let p = raw.trim().to_ascii_lowercase();
    if PURPOSES.contains(&p.as_str()) {
        Ok(p)
    } else {
        Err(AppError::BadRequest(
            "Purpose must be logo, email_image, avatar or general.".into(),
        ))
    }
}

fn duplicate_name(e: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &e {
        if db_err.is_unique_violation() {
            return AppError::Duplicate(
                "You already have an image with that name. Rename the existing image or pick another name."
                    .into(),
            );
        }
    }
    AppError::from(e)
}

fn decode_image(data: Option<&str>) -> Result<Vec<u8>, AppError> {
    let raw = data
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::BadRequest("Send the image bytes as data_base64.".into()))?;
    // A data URL (`data:image/png;base64,...`) is accepted; the payload after the comma is decoded.
    let payload = raw.split_once(',').map(|(_, b)| b).unwrap_or(raw).trim();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .map_err(|_| AppError::BadRequest("The image data is not valid base64.".into()))?;
    if bytes.is_empty() {
        return Err(AppError::BadRequest("The image file is empty.".into()));
    }
    if bytes.len() > MAX_MEDIA_BYTES {
        return Err(AppError::BadRequest(format!(
            "The image must be {} bytes or smaller (about 1.4 MB).",
            MAX_MEDIA_BYTES
        )));
    }
    Ok(bytes)
}

/// Recognise the image by its MAGIC BYTES and read its dimensions on the blocking pool.
async fn check_image(bytes: Vec<u8>) -> Result<(String, i32, i32), AppError> {
    let kind = crate::image_store::sniff(&bytes)
        .ok_or_else(|| AppError::BadRequest("Upload a PNG, JPEG, GIF or WebP image.".into()))?;
    let dims = tokio::task::spawn_blocking(move || -> Result<(i32, i32), String> {
        use image::ImageReader;
        use std::io::Cursor;
        let mut reader = ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|e| format!("could not read that image: {e}"))?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        let (w, h) = reader
            .into_dimensions()
            .map_err(|e| format!("could not read that image: {e}"))?;
        if w == 0 || h == 0 {
            return Err("that image has no pixels".into());
        }
        Ok((w as i32, h as i32))
    })
    .await
    .map_err(|e| AppError::Internal(format!("Could not check that image: {e}")))?
    .map_err(AppError::BadRequest)?;
    Ok((kind.to_string(), dims.0, dims.1))
}

async fn acting_user_id(state: &AppState, tenant: Uuid, claims: &Claims) -> Option<Uuid> {
    if let Ok(uid) = Uuid::parse_str(&claims.sub) {
        let exists: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM users WHERE id = $1 AND tenant_id = $2")
                .bind(uid)
                .bind(tenant)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten();
        if exists.is_some() {
            return exists;
        }
    }
    sqlx::query_scalar(
        "SELECT id FROM users WHERE tenant_id = $1 AND is_active = true \
         ORDER BY (role = 'owner') DESC, created_at ASC LIMIT 1",
    )
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
}

async fn surface_urls(
    state: &AppState,
    tenant: Uuid,
    actor: Option<Uuid>,
) -> Result<(String, String), AppError> {
    let logo_url: String = sqlx::query_scalar(
        "SELECT COALESCE(NULLIF(btrim(logo_url), ''), '') FROM tenants WHERE id = $1",
    )
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?
    .unwrap_or_default();
    let avatar_url: String = match actor {
        Some(uid) => sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(btrim(avatar_url), ''), '') FROM users WHERE id = $1 AND tenant_id = $2",
        )
        .bind(uid)
        .bind(tenant)
        .fetch_optional(&state.db)
        .await?
        .unwrap_or_default(),
        None => String::new(),
    };
    Ok((logo_url, avatar_url))
}

fn asset_json(row: &AssetRow, logo_url: &str, avatar_url: &str) -> Value {
    let url = public_url(row.id);
    let used_as_logo = !logo_url.is_empty() && logo_url == url;
    let used_as_avatar = !avatar_url.is_empty() && avatar_url == url;
    let mut used_as: Vec<&str> = Vec::new();
    if used_as_logo {
        used_as.push("branding_logo");
    }
    if used_as_avatar {
        used_as.push("avatar");
    }
    json!({
        "id": row.id,
        "name": row.name,
        "purpose": row.purpose,
        "content_type": row.content_type,
        "byte_size": row.byte_size,
        "width_px": row.width_px,
        "height_px": row.height_px,
        "is_published": row.is_published,
        "version": row.version,
        "r2_key": row.r2_key,
        "signed_url": store().map(|r2| r2.presign_get(&row.r2_key)),
        "signed_url_expires_in": store().map(|_| crate::client_portal::r2::DOWNLOAD_TTL_SECS),
        "created_at": row.created_at,
        "updated_at": row.updated_at,
        "public_url": if row.is_published { Value::String(url.clone()) } else { Value::Null },
        "content_url": content_url(row.id, row.version),
        "used_as_logo": used_as_logo,
        "used_as_avatar": used_as_avatar,
        "used_as": used_as,
    })
}

/// The bytes of a PUBLISHED asset referenced by its stable `/api/public/media/<id>` address, for a
/// surface that already stored the pointer (`tenants.logo_url`, `/portal/logo`). `None` when the
/// address is not one of ours or the asset is unpublished / belongs to another account.
pub async fn published_bytes_by_url(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    url: &str,
) -> Option<(String, Vec<u8>)> {
    let trimmed = url.trim();
    let rest = trimmed.strip_prefix("/api/public/media/")?;
    let id_part = rest.split(['?', '/']).next().unwrap_or("").trim();
    let id = Uuid::parse_str(id_part).ok()?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT content_type, r2_key FROM media_assets \
         WHERE id = $1 AND tenant_id = $2 AND is_published = true",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let (content_type, r2_key) = row?;
    let bytes = store()?.get(&r2_key).await.ok()?;
    Some((content_type, bytes))
}

// ── console router: session OR the workspace's own csk_ key ────────────────────────────────────

fn bearer(req: &Request) -> Option<String> {
    req.headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

async fn key_or_session(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let token = bearer(&req).ok_or(AppError::Unauthorized)?;
    let claims = if token.starts_with("csk_") {
        let (tenant, key_id) = crate::external_api::resolve_key(&state, req.headers()).await?;
        let (user_id, role): (Option<Uuid>, String) = sqlx::query_as(
            "SELECT user_id, api_role FROM personal_api_keys WHERE id = $1 AND is_active = true",
        )
        .bind(key_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::Unauthorized)?;
        let now = Utc::now().timestamp() as usize;
        Claims {
            sub: user_id.unwrap_or(key_id).to_string(),
            aid: tenant.to_string(),
            role,
            wsid: None,
            exp: now + 120,
            iat: now,
            aud: Some("coreswift-api".into()),
            iss: Some("coreswift".into()),
            scope: None,
        }
    } else {
        crate::tenant_context::service(crate::auth::middleware::authenticate_bearer(&state, &token))
            .await?
    };
    let tenant = Uuid::parse_str(&claims.aid).ok();
    req.extensions_mut().insert(claims);
    Ok(crate::tenant_context::scope(tenant, next.run(req)).await)
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/assets", get(list_assets).post(create_asset))
        .route(
            "/assets/:id",
            get(get_asset).patch(patch_asset).delete(delete_asset),
        )
        .route(
            "/assets/:id/content",
            get(get_asset_content).put(replace_asset_content),
        )
        .route("/assets/:id/use", post(use_asset))
        .route("/assets/:id/signed-url", get(signed_asset_url))
        .layer(middleware::from_fn_with_state(state, key_or_session))
}

// ── handlers ───────────────────────────────────────────────────────────────────────────────────

/// `GET /api/media-library/assets` — this account's images (metadata only, no bytes).
pub async fn list_assets(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&claims)?;
    let rows: Vec<AssetRow> = sqlx::query_as(
        "SELECT id, name, purpose, content_type, byte_size, width_px, height_px, is_published, version, r2_key, created_at, updated_at FROM media_assets WHERE tenant_id = $1 \
         ORDER BY created_at DESC, name ASC",
    )
    .bind(tenant)
    .fetch_all(&state.db)
    .await?;
    let actor = acting_user_id(&state, tenant, &claims).await;
    let (logo_url, avatar_url) = surface_urls(&state, tenant, actor).await?;
    let assets: Vec<Value> = rows
        .iter()
        .map(|r| asset_json(r, &logo_url, &avatar_url))
        .collect();
    Ok(Json(json!({
        "assets": assets,
        "count": assets.len(),
        "surfaces": {
            "branding_logo_url": if logo_url.is_empty() { Value::Null } else { Value::String(logo_url) },
            "avatar_url": if avatar_url.is_empty() { Value::Null } else { Value::String(avatar_url) },
        },
        "max_bytes": MAX_MEDIA_BYTES,
    })))
}

/// `POST /api/media-library/assets` — upload one image (JSON: name, purpose, is_published,
/// data_base64). Stores the ORIGINAL bytes and sniffs the type from the magic bytes.
pub async fn create_asset(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<AssetUpload>,
) -> ApiResult<Json<Value>> {
    require_admin(&claims)?;
    let tenant = tenant_of(&claims)?;
    let name = clean_name(body.name.as_deref().unwrap_or(""))?;
    let purpose = clean_purpose(body.purpose.as_deref().unwrap_or("general"))?;
    let is_published = body.is_published.unwrap_or(false);
    let bytes = decode_image(body.data_base64.as_deref())?;
    let byte_size = bytes.len() as i32;
    let (content_type, width_px, height_px) = check_image(bytes.clone()).await?;
    let actor = acting_user_id(&state, tenant, &claims).await;
    let r2 = store().ok_or_else(storage_unconfigured)?;
    let asset_id = Uuid::new_v4();
    let r2_key = object_key(tenant, asset_id, &content_type);

    // Bytes first: a row only exists once the bucket holds the object.
    r2.put(&r2_key, &bytes, &content_type)
        .await
        .map_err(|e| AppError::ProviderRefused(format!("Image storage refused the upload: {e}")))?;

    let insert = sqlx::query_as::<_, AssetRow>(
        "INSERT INTO media_assets \
           (id, tenant_id, name, purpose, content_type, r2_key, byte_size, width_px, height_px, \
            is_published, created_by, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11) \
         RETURNING id, name, purpose, content_type, byte_size, width_px, height_px, is_published, version, r2_key, created_at, updated_at"
    )
    .bind(asset_id)
    .bind(tenant)
    .bind(&name)
    .bind(&purpose)
    .bind(&content_type)
    .bind(&r2_key)
    .bind(byte_size)
    .bind(width_px)
    .bind(height_px)
    .bind(is_published)
    .bind(actor)
    .fetch_one(&state.db)
    .await;

    let row = match insert {
        Ok(row) => row,
        Err(e) => {
            // No orphaned object: the row is the record of the upload; without it, drop the bytes.
            let _ = r2.delete(&r2_key).await;
            return Err(duplicate_name(e));
        }
    };

    let (logo_url, avatar_url) = surface_urls(&state, tenant, actor).await?;
    Ok(Json(json!({
        "asset": asset_json(&row, &logo_url, &avatar_url),
        "detail": if row.is_published {
            "Image saved and published. Its link works on public pages and in email."
        } else {
            "Image saved as a draft. Publish it when the link should work on public pages and in email."
        },
    })))
}

/// `GET /api/media-library/assets/:id` — one image's metadata.
pub async fn get_asset(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&claims)?;
    let row: Option<AssetRow> = sqlx::query_as(
        "SELECT id, name, purpose, content_type, byte_size, width_px, height_px, is_published, version, r2_key, created_at, updated_at FROM media_assets WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?;
    let row =
        row.ok_or_else(|| AppError::NotFound("No image with that id in this account.".into()))?;
    let actor = acting_user_id(&state, tenant, &claims).await;
    let (logo_url, avatar_url) = surface_urls(&state, tenant, actor).await?;
    Ok(Json(
        json!({ "asset": asset_json(&row, &logo_url, &avatar_url) }),
    ))
}

/// `PATCH /api/media-library/assets/:id` — rename, change the purpose, publish or unpublish.
pub async fn patch_asset(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<AssetPatch>,
) -> ApiResult<Json<Value>> {
    require_admin(&claims)?;
    let tenant = tenant_of(&claims)?;
    let cur: Option<AssetRow> = sqlx::query_as(
        "SELECT id, name, purpose, content_type, byte_size, width_px, height_px, is_published, version, r2_key, created_at, updated_at FROM media_assets WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?;
    let cur =
        cur.ok_or_else(|| AppError::NotFound("No image with that id in this account.".into()))?;
    if body.name.is_none() && body.purpose.is_none() && body.is_published.is_none() {
        return Err(AppError::BadRequest(
            "Send a new name, purpose or Published flag.".into(),
        ));
    }
    let name = match body.name.as_deref() {
        Some(n) => clean_name(n)?,
        None => cur.name.clone(),
    };
    let purpose = match body.purpose.as_deref() {
        Some(p) => clean_purpose(p)?,
        None => cur.purpose.clone(),
    };
    let is_published = body.is_published.unwrap_or(cur.is_published);
    let actor = acting_user_id(&state, tenant, &claims).await;
    let row: AssetRow = sqlx::query_as(
        "UPDATE media_assets SET name = $3, purpose = $4, is_published = $5, \
                updated_by = $6, updated_at = NOW() \
         WHERE id = $1 AND tenant_id = $2 RETURNING id, name, purpose, content_type, byte_size, width_px, height_px, is_published, version, r2_key, created_at, updated_at"
    )
    .bind(id)
    .bind(tenant)
    .bind(&name)
    .bind(&purpose)
    .bind(is_published)
    .bind(actor)
    .fetch_one(&state.db)
    .await
    .map_err(duplicate_name)?;
    let (logo_url, avatar_url) = surface_urls(&state, tenant, actor).await?;
    Ok(Json(json!({
        "asset": asset_json(&row, &logo_url, &avatar_url),
        "detail": "Image updated.",
    })))
}

/// `PUT /api/media-library/assets/:id/content` — replace the bytes IN PLACE. The id and public
/// address stay the same, so every surface already pointing at the asset shows the new picture.
pub async fn replace_asset_content(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<AssetUpload>,
) -> ApiResult<Json<Value>> {
    require_admin(&claims)?;
    let tenant = tenant_of(&claims)?;
    let cur: Option<(String,)> =
        sqlx::query_as("SELECT r2_key FROM media_assets WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(&state.db)
            .await?;
    let Some((old_key,)) = cur else {
        return Err(AppError::NotFound(
            "No image with that id in this account.".into(),
        ));
    };
    let bytes = decode_image(body.data_base64.as_deref())?;
    let byte_size = bytes.len() as i32;
    let (content_type, width_px, height_px) = check_image(bytes.clone()).await?;
    let actor = acting_user_id(&state, tenant, &claims).await;
    let r2 = store().ok_or_else(storage_unconfigured)?;
    let r2_key = object_key(tenant, id, &content_type);

    // New bytes go to the bucket first; the row then names the new key.
    r2.put(&r2_key, &bytes, &content_type)
        .await
        .map_err(|e| AppError::ProviderRefused(format!("Image storage refused the upload: {e}")))?;

    let updated = sqlx::query_as::<_, AssetRow>(
        "UPDATE media_assets SET content_type = $3, r2_key = $4, byte_size = $5, \
                width_px = $6, height_px = $7, version = version + 1, \
                updated_by = $8, updated_at = NOW() \
         WHERE id = $1 AND tenant_id = $2 RETURNING id, name, purpose, content_type, byte_size, width_px, height_px, is_published, version, r2_key, created_at, updated_at"
    )
    .bind(id)
    .bind(tenant)
    .bind(&content_type)
    .bind(&r2_key)
    .bind(byte_size)
    .bind(width_px)
    .bind(height_px)
    .bind(actor)
    .fetch_one(&state.db)
    .await;

    let row = match updated {
        Ok(row) => row,
        Err(e) => {
            // The old row still names the OLD key; drop the new object so nothing is orphaned.
            if r2_key != old_key {
                let _ = r2.delete(&r2_key).await;
            }
            return Err(e.into());
        }
    };
    if r2_key != old_key {
        // The extension changed (the key carries it); the old object is no longer referenced.
        if let Err(e) = r2.delete(&old_key).await {
            tracing::warn!(key = %old_key, error = %e, "old media object could not be deleted");
        }
    }
    let (logo_url, avatar_url) = surface_urls(&state, tenant, actor).await?;
    Ok(Json(json!({
        "asset": asset_json(&row, &logo_url, &avatar_url),
        "detail": "Image replaced. Every page, email and avatar that uses its link now shows the new picture.",
    })))
}

/// `GET /api/media-library/assets/:id/content` — the account's own bytes for the console preview
/// (drafts included; scoped to the caller's account).
pub async fn get_asset_content(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let tenant = tenant_of(&claims)?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT content_type, r2_key FROM media_assets WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?;
    let (content_type, r2_key) =
        row.ok_or_else(|| AppError::NotFound("No image with that id in this account.".into()))?;
    let r2 = store().ok_or_else(storage_unconfigured)?;
    let bytes = r2
        .get(&r2_key)
        .await
        .map_err(|e| AppError::ProviderRefused(format!("Image storage could not read it: {e}")))?;
    let mut resp = crate::image_store::image_response(content_type, bytes)?;
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    Ok(resp)
}

/// `DELETE /api/media-library/assets/:id` — remove the image and clear any surface pointer that
/// still names its address.
pub async fn delete_asset(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    require_admin(&claims)?;
    let tenant = tenant_of(&claims)?;
    let row: Option<AssetRow> = sqlx::query_as(
        "SELECT id, name, purpose, content_type, byte_size, width_px, height_px, is_published, version, r2_key, created_at, updated_at FROM media_assets WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?;
    let row =
        row.ok_or_else(|| AppError::NotFound("No image with that id in this account.".into()))?;
    let url = public_url(row.id);
    sqlx::query(
        "UPDATE tenants SET logo_url = NULL, updated_at = NOW() WHERE id = $1 AND logo_url = $2",
    )
    .bind(tenant)
    .bind(&url)
    .execute(&state.db)
    .await?;
    sqlx::query("UPDATE users SET avatar_url = NULL, updated_at = NOW() WHERE tenant_id = $1 AND avatar_url = $2")
        .bind(tenant)
        .bind(&url)
        .execute(&state.db)
        .await?;
    let removed = sqlx::query("DELETE FROM media_assets WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&state.db)
        .await?
        .rows_affected();
    if removed > 0 {
        // Row gone => the object is unreachable; delete its bytes from the bucket too.
        if let Some(r2) = store() {
            r2.delete(&row.r2_key).await.map_err(|e| {
                AppError::ProviderRefused(format!("Image storage refused the delete: {e}"))
            })?;
        }
    }
    Ok(Json(json!({
        "deleted": removed > 0,
        "id": id,
        "r2_key": row.r2_key,
        "detail": if removed > 0 { "Image deleted. Any surface that used its link no longer shows it." } else { "No image with that id in this account." },
    })))
}

/// `POST /api/media-library/assets/:id/use` — point a surface at this asset. The asset must be
/// published first, because a logo or avatar is fetched without a credential.
pub async fn use_asset(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<UseBody>,
) -> ApiResult<Json<Value>> {
    require_admin(&claims)?;
    let tenant = tenant_of(&claims)?;
    let surface = body.surface.trim().to_ascii_lowercase();
    if !matches!(surface.as_str(), "branding_logo" | "avatar" | "email_image") {
        return Err(AppError::BadRequest(
            "Surface must be branding_logo, avatar or email_image.".into(),
        ));
    }
    let row: Option<AssetRow> = sqlx::query_as(
        "SELECT id, name, purpose, content_type, byte_size, width_px, height_px, is_published, version, r2_key, created_at, updated_at FROM media_assets WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?;
    let row =
        row.ok_or_else(|| AppError::NotFound("No image with that id in this account.".into()))?;
    if !row.is_published {
        return Err(AppError::BadRequest(
            "Publish this image first so its link works on public pages and in email.".into(),
        ));
    }
    let url = public_url(row.id);
    let detail = match surface.as_str() {
        "branding_logo" => {
            sqlx::query("UPDATE tenants SET logo_url = $1, updated_at = NOW() WHERE id = $2")
                .bind(&url)
                .bind(tenant)
                .execute(&state.db)
                .await?;
            "Account logo now uses this image. Replacing the image updates the logo everywhere."
        }
        "avatar" => {
            let Some(uid) = acting_user_id(&state, tenant, &claims).await else {
                return Err(AppError::BadRequest(
                    "No active person on this account can carry a profile picture.".into(),
                ));
            };
            sqlx::query("UPDATE users SET avatar_url = $1, updated_at = NOW() WHERE id = $2 AND tenant_id = $3")
                .bind(&url)
                .bind(uid)
                .bind(tenant)
                .execute(&state.db)
                .await?;
            "Your profile picture now uses this image. Replacing the image updates it everywhere."
        }
        _ => "Use this link as an image in email templates and pages.",
    };
    let actor = acting_user_id(&state, tenant, &claims).await;
    let (logo_url, avatar_url) = surface_urls(&state, tenant, actor).await?;
    Ok(Json(json!({
        "surface": surface,
        "url": url,
        "asset": asset_json(&row, &logo_url, &avatar_url),
        "detail": detail,
    })))
}

// ── the public read (mounted at /api/public/media) ──────────────────────────────────────────────

/// `GET /api/media-library/assets/:id/signed-url` — a short-lived signed GET URL for one of the
/// caller's OWN assets. The row is looked up with the caller's tenant in the WHERE clause, so
/// another account's asset id answers 404 and never a link. The key is then checked to start with
/// the caller's own account prefix before anything is signed.
pub async fn signed_asset_url(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&claims)?;
    let row: Option<(String,)> =
        sqlx::query_as("SELECT r2_key FROM media_assets WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(&state.db)
            .await?;
    let (r2_key,) =
        row.ok_or_else(|| AppError::NotFound("No image with that id in this account.".into()))?;
    let own_prefix = format!("{KEY_PREFIX}/{tenant}/");
    if !r2_key.starts_with(&own_prefix) {
        return Err(AppError::ForbiddenReason(
            "That image is not stored under this account's own prefix.".into(),
        ));
    }
    let r2 = store().ok_or_else(storage_unconfigured)?;
    Ok(Json(json!({
        "id": id,
        "r2_key": r2_key,
        "signed_url": r2.presign_get(&r2_key),
        "expires_in": crate::client_portal::r2::DOWNLOAD_TTL_SECS,
    })))
}

/// `GET /api/public/media/:id` — serve a PUBLISHED asset's bytes to anyone; a draft (or another
/// account's asset that is not published) answers 404 and nothing else.
pub async fn public_asset(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT content_type, r2_key FROM media_assets WHERE id = $1 AND is_published = true",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let (content_type, r2_key) =
        row.ok_or_else(|| AppError::NotFound("No published image with that id.".into()))?;
    let r2 = store().ok_or_else(storage_unconfigured)?;
    let bytes = r2
        .get(&r2_key)
        .await
        .map_err(|e| AppError::ProviderRefused(format!("Image storage could not read it: {e}")))?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "public, max-age=300")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(bytes))
        .map_err(|e| AppError::Internal(format!("Could not build the image response: {e}")))
}

pub fn public_router() -> Router<AppState> {
    Router::new().route("/:id", axum::routing::get(public_asset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purpose_vocabulary_is_closed() {
        assert_eq!(clean_purpose("logo").unwrap(), "logo");
        assert_eq!(clean_purpose(" Email_Image ").unwrap(), "email_image");
        assert!(clean_purpose("rewards").is_err());
    }

    #[test]
    fn a_name_is_trimmed_and_bounded() {
        assert_eq!(clean_name("  Logo  ").unwrap(), "Logo");
        assert!(clean_name("   ").is_err());
        assert!(clean_name(&"a".repeat(121)).is_err());
    }

    #[test]
    fn public_url_is_stable_per_id() {
        let id = Uuid::from_u128(0);
        assert_eq!(public_url(id), format!("/api/public/media/{id}"));
    }

    #[test]
    fn media_keys_live_under_the_callers_account_prefix() {
        let tenant = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let asset = Uuid::from_u128(3);
        assert_eq!(
            object_key(tenant, asset, "image/png"),
            format!("coreswift/{tenant}/{asset}.png")
        );
        assert!(
            object_key(tenant, asset, "image/jpeg").starts_with(&format!("coreswift/{tenant}/"))
        );
        // Two accounts can never collide on the same key.
        assert_ne!(
            object_key(tenant, asset, "image/png"),
            object_key(other, asset, "image/png")
        );
    }
}
