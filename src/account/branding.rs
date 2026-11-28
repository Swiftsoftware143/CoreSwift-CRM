//! Email-branding HTTP surface (kanban t_feab8aff, porting t_c06a32eb).
//!
//! * `POST`/`DELETE /api/account/branding/logo` — authenticated, the CALLER'S OWN workspace. The id
//!   comes from the JWT claim (`aid`), never from the path, so there is nothing to spoof. These are
//!   the ONLY writers of `tenants.settings -> email_branding -> logo_url`.
//! * `GET /api/branding/logo/:tenant_id` — PUBLIC (see `crate::auth::route_policy`), because a MAIL
//!   CLIENT fetches the `<img src>` with no credential at all. Returns one thing: the image that
//!   workspace uploaded, keyed by an unguessable uuid; 404 when there is none.
//!
//! The accept-store-serve mechanics live in `crate::image_store` (built once, shared) and the domain
//! rules in `crate::branding`; this module only wires them to HTTP and to the caller's tenant.

use axum::{
    extract::{Extension, Path, Request, State},
    http::HeaderMap,
    response::Response,
    Json,
};
use serde_json::json;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// The jsonb path this module writes, expressed once so the statements cannot drift. Its
/// INTERMEDIATE segment is `{email_branding}`, which [`SET_LOGO_URL`] creates when missing.
const LOGO_PATH: &str = "{email_branding,logo_url}";

const UPSERT_LOGO: &str =
    "INSERT INTO tenant_logos (tenant_id, content_type, bytes, width_px, height_px, updated_at) \
     VALUES ($1, $2, $3, $4, $5, NOW()) \
     ON CONFLICT (tenant_id) DO UPDATE \
       SET content_type = EXCLUDED.content_type, \
           bytes        = EXCLUDED.bytes, \
           width_px     = EXCLUDED.width_px, \
           height_px    = EXCLUDED.height_px, \
           updated_at   = NOW()";

// `jsonb_set` only sets a path whose INTERMEDIATE keys already exist: on a workspace whose settings
// have no `email_branding` object it answers UPDATE 1 and changes nothing (measured 2026-10-20), so
// the bytes landed in `tenant_logos` while no mail ever referenced them. The outer statement
// therefore creates the intermediate object first when it is missing (or is not an object at all,
// in which case there is no branded header to preserve).
const SET_LOGO_URL: &str = "UPDATE tenants \
      SET settings = CASE \
            WHEN settings IS NULL OR jsonb_typeof(settings) = 'object' \
            THEN jsonb_set( \
                   jsonb_set( \
                     COALESCE(settings, '{}'::jsonb), \
                     '{email_branding}', \
                     CASE WHEN jsonb_typeof(settings -> 'email_branding') = 'object' \
                          THEN settings -> 'email_branding' \
                          ELSE '{}'::jsonb \
                     END, \
                     true), \
                   $1::text[], to_jsonb($2::text), true) \
            ELSE settings \
          END, \
          updated_at = NOW() \
    WHERE id = $3";

// Clearing has nothing to clear when the document is absent — creating an empty object here would
// add a settings key to a workspace that never had branding, so this arm stays a no-op instead.
const CLEAR_LOGO_URL: &str = "UPDATE tenants \
      SET settings = CASE \
            WHEN jsonb_typeof(settings) = 'object' \
             AND jsonb_typeof(settings -> 'email_branding') = 'object' \
            THEN jsonb_set(settings, $1::text[], to_jsonb(''::text), true) \
            ELSE settings \
          END, \
          updated_at = NOW() \
    WHERE id = $2";

/// `POST /api/account/branding/logo` — accept an image, store it, and point the tenant's branding
/// document at it.
///
/// The URL is version-stamped (`?v=<epoch>`) so a mail client and a browser key on the bytes rather
/// than on a cached 200. `brand_name` / `brand_color` are NOT touched: one writer per field.
pub async fn upload_logo(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    headers: HeaderMap,
    request: Request,
) -> ApiResult<Json<serde_json::Value>> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // STORAGE (B206): a full account keeps accepting mail but takes no new files. Refused BEFORE the
    // bytes are read/stored, with the real numbers in the sentence.
    crate::private_email::storage::enforce_new_file_room(&s.db, tenant_id, "logo").await?;
    let (content_type, bytes) =
        crate::image_store::read_request_image(&s, &headers, request).await?;
    let source_bytes = bytes.len();

    // AUTO-SIZE (kanban t_b671a0f7): the customer uploads any PNG/JPEG/GIF/WebP and never touches a
    // setting. Decoding and resampling are CPU-bound, so they run on the blocking pool — this handler
    // shares the reactor that serves every other account's mail.
    let (bytes, width_px, height_px) =
        tokio::task::spawn_blocking(move || crate::image_store::process_logo_for_email(&bytes))
            .await
            .map_err(|e| AppError::Internal(format!("Could not process that image: {e}")))?
            .map_err(AppError::BadRequest)?;
    let byte_len = bytes.len();

    sqlx::query(UPSERT_LOGO)
        .bind(tenant_id)
        .bind(&content_type)
        .bind(&bytes)
        .bind(width_px as i32)
        .bind(height_px as i32)
        .execute(&s.db)
        .await?;

    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let logo_url = format!("/api/branding/logo/{tenant_id}?v={epoch}");

    // Only merge when the document really is an object; a row holding an array must not be replaced
    // with a branding object (the console's own settings write owns everything else in it).
    sqlx::query(SET_LOGO_URL)
        .bind(LOGO_PATH)
        .bind(&logo_url)
        .bind(tenant_id)
        .execute(&s.db)
        .await?;

    Ok(Json(json!({
        "logo_url": logo_url,
        "content_type": content_type,
        "bytes": byte_len,
        "source_bytes": source_bytes,
        "width_px": width_px,
        "height_px": height_px,
        "display_width": crate::image_store::LOGO_DISPLAY_W,
        "display_height": crate::image_store::LOGO_DISPLAY_H,
        "detail": "Logo saved. It is resized for email automatically, so it looks right in Gmail, Outlook and Apple Mail on a phone or a desktop.",
    })))
}

/// `DELETE /api/account/branding/logo` — forget the bytes and clear ONLY `logo_url`.
///
/// The brand name and colour survive, so a tenant can swap a logo without re-typing their identity.
pub async fn delete_logo(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<serde_json::Value>> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let removed = sqlx::query("DELETE FROM tenant_logos WHERE tenant_id = $1")
        .bind(tenant_id)
        .execute(&s.db)
        .await?
        .rows_affected();

    sqlx::query(CLEAR_LOGO_URL)
        .bind(LOGO_PATH)
        .bind(tenant_id)
        .execute(&s.db)
        .await?;

    Ok(Json(json!({"removed": removed > 0})))
}

/// `GET /api/account/branding/preview-body` — the email this workspace's branding produces, rendered
/// and returned, NOT sent (kanban t_c5bec49c).
///
/// The console's Preview card used to draw its own copy of `Branding::header_html` in JavaScript, so
/// it could describe a header the mailer never emits — and it could not prove that an UPLOADED logo
/// reached the body, because nothing read the result back. This answers with the bytes the real send
/// path produces (template selection, merge fields and the branded header included), so the pane has
/// no second implementation to drift from.
///
/// Nothing is mailed, and the recipient fields describe the CALLER — read from their own row, never
/// from the request — so this cannot be used as a relay. The row is looked up by `sub` alone: the
/// OPERATOR console reaches this arm with an IMPERSONATION token, where `sub` is the operator and
/// `aid` the workspace being viewed, so a tenant-filtered lookup answered 404 "No such user" on the
/// only path the operator console uses it from (measured 2026-10-31, kanban t_873461ee). The branding
/// is still rendered for `aid` — the token's own workspace — and no other tenant datum is read.
pub async fn preview_body(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<serde_json::Value>> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let user_id = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;

    let row: Option<(String, String)> =
        sqlx::query_as("SELECT email, name FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&s.db)
            .await?;
    let (to, name) = row.unwrap_or_default();
    let name = if name.trim().is_empty() {
        "there".to_string()
    } else {
        name
    };

    let rendered = crate::email::render_branding_preview(&s.db, tenant_id, name.trim(), to.trim())
        .await
        .map_err(AppError::Internal)?;

    Ok(Json(json!({
        "sent": false,
        "to": to,
        "subject": rendered.subject,
        "html": rendered.html,
        "text": rendered.text,
        "branded": rendered.branded,
        "logo_is_own": rendered.own_logo,
    })))
}

/// `POST /api/account/branding/preview` — mail the CALLER a sample of their OWN branded mail
/// (kanban t_90845bc1).
///
/// `GET …/preview-body` shows the pane what the mailer produces, but only a real inbox can prove
/// what a customer's client renders — so this mails that same message to the signed-in operator.
///
/// There is NO body extractor and NO recipient field anywhere in this arm: the address is read from
/// the caller's own `users` row, so it can never be pointed at a third party and cannot be a relay.
/// Reserved test domains (`example.invalid` and friends) answer 200 `{sent:false}` with the fleet's
/// sentence — never a 4xx and never a false "sent" — because nothing was queued. Queueing (not a
/// synchronous SMTP call) is CoreSwift's own delivery path: `outbound_messages` + `src/worker.rs`.
pub async fn preview_email(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<serde_json::Value>> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let user_id = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;

    let row: Option<(String, String)> =
        sqlx::query_as("SELECT email, name FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&s.db)
            .await?;
    let (to, name) = row.unwrap_or_default();
    let to = to.trim().to_string();
    if to.is_empty() {
        return Err(AppError::BadRequest(
            "This account has no email address to send the preview to".into(),
        ));
    }
    if let Some(domain) = crate::communications::providers::reserved_domain(&to) {
        return Ok(Json(json!({
            "sent": false,
            "to": to,
            "detail": format!(
                "'{domain}' is a reserved test address, so it cannot receive mail — no preview was sent."
            ),
        })));
    }

    let name = if name.trim().is_empty() {
        "there".to_string()
    } else {
        name.trim().to_string()
    };

    match crate::email::send_branding_preview_email(&s.db, tenant_id, &to, &name).await {
        Ok(()) => {
            let branded = crate::branding::load(&s.db, tenant_id).await.is_some();
            Ok(Json(json!({
                "sent": true,
                "to": to,
                "branded": branded,
                "detail": if branded {
                    "Preview sent to your own address, with your logo and brand name at the top."
                } else {
                    "Preview sent to your own address. Nothing is branded yet, so it carries the CoreSwift CRM header — set a name or a logo, save, and send it again."
                },
            })))
        }
        Err(detail) => Ok(Json(json!({ "sent": false, "to": to, "detail": detail }))),
    }
}

/// `GET /api/branding/logo/:tenant_id` — PUBLIC: serve the stored bytes, or 404.
///
/// Deliberately reads nothing else: no name, no colour, no existence of the tenant beyond whether a
/// logo row exists. The tenant id is an unguessable uuid.
pub async fn serve_logo(
    State(s): State<AppState>,
    Path(tenant_id): Path<Uuid>,
) -> ApiResult<Response> {
    let row: Option<(String, Vec<u8>)> =
        sqlx::query_as("SELECT content_type, bytes FROM tenant_logos WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    match row {
        Some((content_type, bytes)) => crate::image_store::image_response(content_type, bytes),
        None => Err(AppError::NotFound("No logo for this account".into())),
    }
}
