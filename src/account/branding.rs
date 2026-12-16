//! Branding HTTP surface — ONE page per workspace, ONE store (`tenants` columns).
//!
//! * `GET /api/account/branding` — everything the branding screen shows, from the canonical columns:
//!   business name, logo, accent colour, support/portal name, email from-name, the signature and the
//!   portal address. One round trip, so the screen cannot show two halves that disagree.
//! * `PUT /api/account/branding` — the ONLY writer of `branding_name` / `brand_support_name` /
//!   `brand_email_from` / `accent_color`. Validated in `crate::branding`, so a colour that is not
//!   `#rrggbb` — the exact `red;background:url(x)` class the portal once rendered — is refused with
//!   a sentence, not stored.
//! * `POST`/`DELETE /api/account/branding/logo` — the ONLY writers of `tenants.logo_url`. The id
//!   comes from the JWT claim (`aid`), never from the path, so there is nothing to spoof.
//! * `GET /api/branding/logo/:tenant_id` — PUBLIC (see `crate::auth::route_policy`), because a MAIL
//!   CLIENT fetches the `<img src>` with no credential at all. Returns one thing: the image that
//!   workspace uploaded, keyed by an unguessable uuid; 404 when there is none.
//!
//! The previous store — `tenants.settings -> email_branding` — is GONE (migration 234) and this
//! module no longer writes it. `account::handlers::update_settings` refuses the key outright, so a
//! stale panel posting it cannot recreate a second writable copy.
//!
//! The accept-store-serve mechanics live in `crate::image_store` (built once, shared) and the domain
//! rules in `crate::branding`; this module only wires them to HTTP and to the caller's tenant.

use axum::{
    extract::{Extension, Path, Query, Request, State},
    http::HeaderMap,
    response::Response,
    Json,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

const UPSERT_LOGO: &str =
    "INSERT INTO tenant_logos (tenant_id, content_type, bytes, width_px, height_px, updated_at) \
     VALUES ($1, $2, $3, $4, $5, NOW()) \
     ON CONFLICT (tenant_id) DO UPDATE \
       SET content_type = EXCLUDED.content_type, \
           bytes        = EXCLUDED.bytes, \
           width_px     = EXCLUDED.width_px, \
           height_px    = EXCLUDED.height_px, \
           updated_at   = NOW()";

/// The logo pointer is a COLUMN now (migration 234). It used to be a jsonb path, and `jsonb_set`
/// answering UPDATE 1 while changing nothing (an absent intermediate key, measured 2026-10-20) is
/// exactly the class of silent no-op a column cannot have.
const SET_LOGO_URL: &str = "UPDATE tenants SET logo_url = $1, updated_at = NOW() WHERE id = $2";

/// Clearing writes NULL, so "no logo" is a fact a reader can test, not an empty string.
const CLEAR_LOGO_URL: &str = "UPDATE tenants SET logo_url = NULL, updated_at = NOW() WHERE id = $1";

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
    let (source_content_type, bytes) =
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
    // The stored BYTES are always PNG (process_logo_for_email re-encodes), so the stored TYPE is
    // PNG too — binding the sniffed type of the original bytes labelled a JPEG upload's PNG bytes
    // as `image/jpeg`, and that wrong type reached both the public serve route and the inline
    // signature part of every outbound mail. See image_store::LOGO_STORED_CONTENT_TYPE.
    let content_type = crate::image_store::LOGO_STORED_CONTENT_TYPE;

    sqlx::query(UPSERT_LOGO)
        .bind(tenant_id)
        .bind(content_type)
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

    // ONLY the pointer moves: the name and colour are owned by `save_branding` (one writer per
    // field). The column cannot silently no-op the way the old jsonb path could.
    sqlx::query(SET_LOGO_URL)
        .bind(&logo_url)
        .bind(tenant_id)
        .execute(&s.db)
        .await?;

    Ok(Json(json!({
        "logo_url": logo_url,
        "content_type": content_type,
        "source_content_type": source_content_type,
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
        .bind(tenant_id)
        .execute(&s.db)
        .await?;

    Ok(Json(json!({"removed": removed > 0})))
}

/// `GET /api/account/branding` — everything the ONE branding screen shows, in one round trip.
///
/// Reads the canonical columns plus the two stores that are EDITED here but not copied here (the
/// signature row and the portal address), so the screen cannot show a name from one store and a
/// colour from another. `where_it_shows` is the screen's own list of surfaces, served from the same
/// place as the data so the guide and the UI cannot drift word for word.
pub async fn get_branding(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(preview): Query<StylePreviewQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let identity = crate::branding::identity(&s.db, tenant_id).await;
    let workspace_style: Value =
        sqlx::query_scalar("SELECT COALESCE(brand_style, '{}'::jsonb) FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?
            .unwrap_or_else(|| json!({}));
    // What the page will paint with the values SAVED right now. A preview request (?base=...) resolves
    // the same generator over the operator's unsaved choices, so the console's swatches and the public
    // page cannot disagree — the server is the one implementation of the contrast rules.
    let saved_spec =
        crate::branding::style_spec(&identity.primary_color, &workspace_style, &json!({}));
    let saved_style = crate::branding::palette::resolve(&saved_spec);
    let preview_style = preview.base.as_deref().map(|base| {
        let mut spec = saved_spec.clone();
        spec.base = base.trim().to_string();
        if let Some(v) = preview
            .scheme
            .as_deref()
            .and_then(crate::branding::palette::Scheme::parse)
        {
            spec.scheme = v;
        }
        if let Some(v) = preview.gradient {
            spec.gradient = v;
        }
        if let Some(v) = preview
            .pattern
            .as_deref()
            .and_then(crate::branding::palette::Pattern::parse)
        {
            spec.pattern = v;
        }
        crate::branding::palette::resolve(&spec)
    });

    let signature: Option<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT full_name, job_title, company, phone, line
           FROM tenant_email_signatures WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;
    let signature = signature.map(|(full_name, job_title, company, phone, line)| {
        json!({
            "full_name": full_name,
            "job_title": job_title,
            "company": company,
            "phone": phone,
            "line": line,
        })
    });

    // The portal address lives in `portal_hosts` (one row per workspace; it also drives the vhost).
    let portal: Option<(String,)> =
        sqlx::query_as("SELECT domain FROM portal_hosts WHERE tenant_id = $1 AND is_active")
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    let portal = portal.map(|(domain,)| {
        json!({
            "domain": domain,
            "url": format!("https://portal.{domain}"),
        })
    });

    // Is the portal SOLD to this workspace? The screen says so in words instead of hiding the field,
    // so an operator sees why the address card is inert. Same resolution as the door's gate.
    let portal_entitled = crate::features::feature_gate_open(&s.db, tenant_id, "client_portal")
        .await
        .unwrap_or(false);

    Ok(Json(json!({
        "brand_name": identity.name,
        "support_name": identity.support_name,
        "email_from": identity.email_from,
        "brand_color": identity.color,
        "primary_color": identity.primary_color,
        "logo_url": identity.logo_url,
        "unbranded": identity.unbranded,
        "style": saved_style,
        "preview": preview_style,
        // The operator's raw choices, so the form re-opens on exactly what is stored.
        "scheme": workspace_style.get("scheme").and_then(Value::as_str).unwrap_or("monochromatic"),
        "gradient": workspace_style.get("gradient").and_then(Value::as_bool).unwrap_or(false),
        "pattern": workspace_style.get("pattern").and_then(Value::as_str).unwrap_or("none"),
        "signature": signature,
        "portal": portal,
        "portal_entitled": portal_entitled,
        "where_it_shows": [
            "the client portal sign-in page (logo, name and colour)",
            "every page inside the client portal",
            "the public booking page",
            "the customer support portal",
            "every transactional email's header and footer",
            "the signature under every message you send"
        ],
        // NOT invoices: this app renders no invoice document (the client portal's invoices are a
        // later scope), so there is nothing for a colour to paint. Listing a surface that does not
        // exist would be the same overclaim the copy card removed elsewhere.
    })))
}

/// The console's unsaved-preview query on `GET /api/account/branding`. Read-only: it resolves the
/// same palette generator over these values and writes nothing.
#[derive(Debug, Default, serde::Deserialize)]
pub struct StylePreviewQuery {
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub scheme: Option<String>,
    #[serde(default)]
    pub gradient: Option<bool>,
    #[serde(default)]
    pub pattern: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct BrandingWrite {
    #[serde(default)]
    pub brand_name: Option<String>,
    #[serde(default)]
    pub support_name: Option<String>,
    #[serde(default)]
    pub email_from: Option<String>,
    #[serde(default)]
    pub brand_color: Option<String>,
    /// The ONE base/button colour (tenants.primary_color). `brand_color` above stays the email/portal
    /// highlight (`accent_color`), so existing callers keep their meaning.
    #[serde(default)]
    pub primary_color: Option<String>,
    /// The three treatments of the style system; absent leaves the stored choice alone.
    #[serde(default)]
    pub scheme: Option<String>,
    #[serde(default)]
    pub gradient: Option<bool>,
    #[serde(default)]
    pub pattern: Option<String>,
}

/// `PUT /api/account/branding` — the ONE writer of the branding columns.
///
/// An ABSENT field is left alone; an EMPTY string clears it (NULL, so "not set" is a fact). The whole
/// payload is validated before anything is written, so a bad colour cannot half-save a screen.
pub async fn save_branding(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<BrandingWrite>,
) -> ApiResult<Json<serde_json::Value>> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let raw = json!({
        "brand_name": body.brand_name,
        "support_name": body.support_name,
        "email_from": body.email_from,
        "brand_color": body.brand_color,
        "primary_color": body.primary_color,
    });
    crate::branding::validate_write(&raw).map_err(AppError::BadRequest)?;
    // THE COLOUR MUST CARRY A LABEL (David, 2026-12-05). A mid-tone that neither white nor ink can
    // read is refused HERE, in words, instead of being saved and repaired behind the operator's back:
    // the page would otherwise show a button that is not the colour they picked.
    if let Some(c) = body
        .primary_color
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        if crate::branding::palette::readable_label(c).is_none() {
            let ratio = crate::branding::palette::contrast_ratio(c, "#ffffff")
                .max(crate::branding::palette::contrast_ratio(c, "#0f172a"));
            return Err(AppError::BadRequest(format!(
                "That colour cannot carry readable text: the best label reaches only {ratio:.1}:1 \
                 (4.5:1 is the minimum). Pick a darker or lighter shade of the same colour."
            )));
        }
    }
    // The scheme model and the texture are enums, not free text.
    let scheme = body
        .scheme
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            crate::branding::palette::Scheme::parse(s)
                .map(|v| match v {
                    crate::branding::palette::Scheme::Monochromatic => "monochromatic",
                    crate::branding::palette::Scheme::Analogous => "analogous",
                })
                .ok_or_else(|| {
                    AppError::BadRequest(
                        "The scheme model must be 'monochromatic' or 'analogous'.".to_string(),
                    )
                })
        })
        .transpose()?;
    let pattern = body
        .pattern
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            crate::branding::palette::Pattern::parse(s)
                .map(|v| match v {
                    crate::branding::palette::Pattern::None => "none",
                    crate::branding::palette::Pattern::Dots => "dots",
                    crate::branding::palette::Pattern::Grid => "grid",
                    crate::branding::palette::Pattern::Diagonal => "diagonal",
                })
                .ok_or_else(|| {
                    AppError::BadRequest(
                        "The texture must be one of: none, dots, grid, diagonal.".to_string(),
                    )
                })
        })
        .transpose()?;
    let primary_color = body
        .primary_color
        .as_ref()
        .map(|c| c.trim().to_lowercase())
        .filter(|c| !c.is_empty());
    let mut style_patch = serde_json::Map::new();
    if let Some(v) = scheme {
        style_patch.insert("scheme".into(), json!(v));
    }
    if let Some(v) = body.gradient {
        style_patch.insert("gradient".into(), json!(v));
    }
    if let Some(v) = pattern {
        style_patch.insert("pattern".into(), json!(v));
    }
    let has_style = !style_patch.is_empty();
    let style_patch = Value::Object(style_patch);

    let clean = |v: &Option<String>| -> Option<String> {
        v.as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let brand_name = clean(&body.brand_name);
    let support_name = clean(&body.support_name);
    let email_from = clean(&body.email_from);
    let brand_color = clean(&body.brand_color).map(|c| c.to_lowercase());
    // "Did the caller send this field at all?" An OMITTED field is left alone; a field sent as an
    // empty string is CLEARED (written NULL). Without the flag the two are indistinguishable, and a
    // colour-only save would wipe the name the screen did not post.
    let has = |v: &Option<String>| v.is_some();

    sqlx::query(
        "UPDATE tenants SET \
            branding_name      = CASE WHEN $1 THEN $2 ELSE branding_name      END, \
            brand_support_name = CASE WHEN $3 THEN $4 ELSE brand_support_name END, \
            brand_email_from   = CASE WHEN $5 THEN $6 ELSE brand_email_from   END, \
            accent_color       = CASE WHEN $7 THEN $8 ELSE accent_color       END, \
            primary_color      = CASE WHEN $9 THEN $10 ELSE primary_color      END, \
            brand_style        = CASE WHEN $11 THEN (COALESCE(brand_style, '{}'::jsonb) || $12::jsonb) ELSE brand_style END, \
            updated_at         = NOW() \
          WHERE id = $13",
    )
    .bind(has(&body.brand_name))
    .bind(&brand_name)
    .bind(has(&body.support_name))
    .bind(&support_name)
    .bind(has(&body.email_from))
    .bind(&email_from)
    .bind(has(&body.brand_color))
    .bind(&brand_color)
    .bind(body.primary_color.is_some())
    .bind(&primary_color)
    .bind(has_style)
    .bind(&style_patch)
    .bind(tenant_id)
    .execute(&s.db)
    .await?;

    let identity = crate::branding::identity(&s.db, tenant_id).await;
    let workspace_style: Value =
        sqlx::query_scalar("SELECT COALESCE(brand_style, '{}'::jsonb) FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?
            .unwrap_or_else(|| json!({}));
    let style = crate::branding::palette::resolve(&crate::branding::style_spec(
        &identity.primary_color,
        &workspace_style,
        &json!({}),
    ));

    // The saved-message must describe surfaces this workspace ACTUALLY has.
    //
    // Two overclaims were live here until 2026-12-02 (measured on the deployed binary: the PUT
    // answer said "The portal sign-in page, the portal, the booking page, emails and invoices all
    // read this one record"):
    //   * `invoices` — this app renders no invoice document at all, which `get_branding`'s own
    //     `where_it_shows` list already says in words; promising a surface that does not exist is
    //     the same overclaim the copy card removed elsewhere.
    //   * `the portal` — a workspace whose plan does not include the client portal
    //     (`feature_gate_open(.., "client_portal")` false) was still told its branding appeared on
    //     a portal it cannot open.
    let portal_entitled = crate::features::feature_gate_open(&s.db, tenant_id, "client_portal")
        .await
        .unwrap_or(false);
    let detail = if portal_entitled {
        "Branding saved. The client portal sign-in page, every page inside the portal, the public \
         booking page and every email you send all read this one record."
    } else {
        "Branding saved. The public booking page and every email you send read this one record. \
         The client portal is not included in this workspace's plan."
    };

    Ok(Json(json!({
        "saved": true,
        "brand_name": identity.name,
        "support_name": identity.support_name,
        "email_from": identity.email_from,
        "brand_color": identity.color,
        "primary_color": identity.primary_color,
        "logo_url": identity.logo_url,
        "style": style,
        "portal_entitled": portal_entitled,
        "detail": detail,
    })))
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
    // A media-library asset pointed at as the account logo is served from THAT store: the pointer
    // in tenants.logo_url references the asset, so replacing its bytes updates this URL too.
    let logo_url: String = sqlx::query_scalar(
        "SELECT COALESCE(NULLIF(btrim(logo_url), ''), '') FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?
    .unwrap_or_default();
    if logo_url.starts_with("/api/public/media/") {
        if let Some((content_type, bytes)) =
            crate::media_library::published_bytes_by_url(&s.db, tenant_id, &logo_url).await
        {
            return crate::image_store::image_response(content_type, bytes);
        }
    }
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
