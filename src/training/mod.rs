//! THE TRAINING LIBRARY — this product's videos, for a signed-in, entitled account only.
//!
//! David (2026-12-03): *"training videos live in per-product PRIVATE R2 buckets, served only to
//! logged-in, entitled users."* The buckets exist and are proved private (401 through every r2.dev
//! host — see `/opt/swift/docs/training-content-buckets-2026-12-03.md`), so this module is the ONLY
//! way an object in them is ever fetched: it mints a short-lived pre-signed GET.
//!
//! # The two checks, in this order, before a byte is signed
//!
//! 1. **A live session for THIS app.** The router carries [`crate::auth::middleware::auth_middleware`],
//!    so `Claims` only exists on the request when the bearer names a live user in a live workspace
//!    (signature, expiry, logout blacklist, workspace row, user row, password-change line). The
//!    credential boundary refuses a caller with no credential at all, so an anonymous request never
//!    reaches a handler — and it is answered `401` with no link in the body.
//! 2. **Entitlement.** The `training` module-registry key, assigned per plan by the admin's
//!    Features & Plans panel. A workspace whose plan does not include it is refused `403` with a
//!    sentence saying why — never a link.
//!
//! Then, and only then, [`R2::presign`] signs ONE object for [`LINK_TTL_SECS`] (180 s, inside the
//! 60–300 s the card allows) and a `training_mint_log` row records who asked, for which object, from
//! which IP, and when the link dies. The log is the reason a leaked link is a story with an owner
//! rather than a mystery: a link fetched from twenty addresses is visible as twenty rows.
//!
//! # Why a row can never mint another product's object
//!
//! `training_videos.product` pins each catalogue row to ONE app's bucket (`coreswift` here), and
//! every query in this module filters on it, so a FunnelSwift video id answers `404` on this app
//! rather than a link. Swapping the object key inside a minted URL is refused by R2 itself: the key
//! is part of the SigV4 canonical request, so a tampered path answers `403 SignatureDoesNotMatch`.
//!
//! # Credential (TODO — David, dashboard only)
//!
//! The bucket wants its OWN scoped R2 key (`Object Read & Write`, that one bucket). Cloudflare
//! exposes no API for R2 keys, so until that key exists this module reads the account credential as
//! a documented stopgap. The variables it expects, in preference order:
//!
//! ```text
//!   R2_TRAINING_ACCESS_KEY   scoped key's Access Key ID   (falls back to R2_ACCESS_KEY_ID)
//!   R2_TRAINING_SECRET       scoped key's Secret          (falls back to R2_SECRET_ACCESS_KEY)
//!   R2_TRAINING_BUCKET       sws-training-coreswift       (default if unset)
//!   R2_TRAINING_ENDPOINT     https://<account>.r2.cloudflarestorage.com (falls back to R2_ENDPOINT)
//! ```
//!
//! When only the fallback is present a boot warning names it, so "the training bucket still rides
//! the account key" is visible in the container log instead of being a silent assumption.
//!
//! Sold content NEVER goes in `sws-engine-media`: that bucket is public through
//! `media.mcontrol.fyi`, and this module has no way to make it private.

pub mod admin;
pub mod mcp;

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    middleware,
    response::IntoResponse,
    routing::{get, post},
    Extension, Json, Router,
};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use std::sync::OnceLock;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::client_portal::r2::R2;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// Which product's library this deployment serves. Every catalogue read is pinned to it.
pub const PRODUCT: &str = "coreswift";
/// This app's own private bucket (the card's env var overrides it).
const DEFAULT_BUCKET: &str = "sws-training-coreswift";
/// How long a minted link lives. Inside the 60–300 s the card allows; short by design, because a
/// signed URL is a bearer credential.
pub const LINK_TTL_SECS: u64 = 180;
/// The module-registry key the admin assigns per plan.
const ENTITLEMENT_KEY: &str = "training";

/// The columns of the catalogue list: one row per video plus THIS user's progress.
type CatalogueRow = (Uuid, String, String, Option<String>, i32, String, i32, bool);

/// One video, without anyone's progress — what the link and progress arms need.
#[derive(Debug, sqlx::FromRow)]
struct Video {
    #[allow(dead_code)]
    id: Uuid,
    title: String,
    #[allow(dead_code)]
    slug: String,
    duration_seconds: i32,
    object_key: String,
}

type MintsToday = (i64,);

/// The signer, built once. Configuration comes from the environment at boot (see the module docs);
/// absent configuration is NOT a boot error — the link arm answers an honest 503 instead.
fn store() -> Option<&'static R2> {
    static STORE: OnceLock<Option<R2>> = OnceLock::new();
    STORE
        .get_or_init(|| {
            let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
            let bucket = get("R2_TRAINING_BUCKET").unwrap_or_else(|| DEFAULT_BUCKET.to_string());
            let endpoint = get("R2_TRAINING_ENDPOINT").or_else(|| get("R2_ENDPOINT"))?;
            let (access_key, secret_key, scoped) =
                match (get("R2_TRAINING_ACCESS_KEY"), get("R2_TRAINING_SECRET")) {
                    (Some(a), Some(s)) => (a, s, true),
                    _ => (
                        get("R2_ACCESS_KEY_ID")?,
                        get("R2_SECRET_ACCESS_KEY")?,
                        false,
                    ),
                };
            if !scoped {
                // TODO(David, dashboard only): create the scoped key and set
                // R2_TRAINING_ACCESS_KEY / R2_TRAINING_SECRET. Until then the training bucket
                // rides the account credential.
                tracing::warn!(
                    bucket = %bucket,
                    "training bucket is using the FALLBACK credential — create the scoped R2 key \
                     (R2_TRAINING_ACCESS_KEY / R2_TRAINING_SECRET) and restart"
                );
            }
            R2::for_bucket(&endpoint, &bucket, &access_key, &secret_key)
        })
        .as_ref()
}

/// The bucket name this deployment signs for (for the refusal sentence and for tests).
fn bucket_name() -> String {
    std::env::var("R2_TRAINING_BUCKET")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_BUCKET.to_string())
}

/// The session's account and user, or `401`. Both ids come from the SIGNED token — never from a
/// header, a path or a query parameter.
fn identity(c: &Claims) -> Result<(Uuid, Uuid), AppError> {
    let tenant = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let user = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    Ok((tenant, user))
}

/// The entitlement gate, in words: a workspace whose plan does not include the training library is
/// refused **402** and is told what unlocks it. Reuses [`crate::features::feature_gate_open`], so the
/// gate and the admin panel read the SAME registry rows and cannot drift.
///
/// 402, not 403 (2026-12-06). This is an ENTITLEMENT gate — bought away by a plan — and every other
/// entitlement gate in this app answers `AppError::UpgradeRequired` (402): support tickets, AI
/// scoring, learning-from-tickets. A 403 meant the console's own gate detector (`API.call`, which
/// keys on 402) never saw it, so the Training pane could not tell "your plan does not include this"
/// from "you are not allowed"; it fell into its generic failure arm and offered a "Try again" that
/// could never succeed. 403 stays the vocabulary of an AUTHORISATION refusal (a role that may not
/// act), which is a different question with a different fix.
async fn require_training_access(db: &PgPool, tenant_id: Uuid) -> Result<(), AppError> {
    if crate::features::feature_gate_open(db, tenant_id, ENTITLEMENT_KEY).await? {
        return Ok(());
    }
    Err(AppError::UpgradeRequired(
        "Training videos are not included in this workspace's plan, so no video link can be made. \
         Every paid plan includes the training library — upgrade the plan, or ask your operator to \
         switch training on for it."
            .to_string(),
    ))
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/videos", get(catalogue))
        .route("/:video_id/link", get(link))
        .route(
            "/:video_id/progress",
            post(record_progress).layer(axum::middleware::from_fn_with_state(
                crate::body_deadline::BodyReadDeadline::from_secs(
                    state.config.body_read_deadline_secs,
                ),
                crate::body_deadline::body_read_deadline_middleware,
            )),
        )
        // ORDER: the auth layer is applied LAST, so it runs FIRST and `Claims` is already in the
        // request extensions when a handler (or the entitlement gate inside it) looks for it.
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}

/// `GET /api/training/videos` — this product's catalogue for THIS user, with their progress.
///
/// No URLs are minted here, deliberately: the catalogue is a read, and a screen that showed twenty
/// links would write twenty mint-log rows for a page nobody watched. A link is minted LAZILY when
/// the user opens one video (`GET /api/training/:video_id/link`).
pub async fn catalogue(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, user_id) = identity(&c)?;
    require_training_access(&s.db, tenant_id).await?;

    let rows: Vec<CatalogueRow> = sqlx::query_as(
        "SELECT v.id, v.slug, v.title, v.description, v.duration_seconds, v.object_key, \
                COALESCE(p.position_seconds, 0) AS position_seconds, \
                COALESCE(p.completed, false) AS completed \
           FROM training_videos v \
           LEFT JOIN training_progress p ON p.video_id = v.id AND p.user_id = $2 \
          WHERE v.product = $1 AND v.is_published \
          ORDER BY v.sort_order ASC, v.title ASC",
    )
    .bind(PRODUCT)
    .bind(user_id)
    .fetch_all(&s.db)
    .await?;

    let videos: Vec<_> = rows
        .into_iter()
        .map(
            |(id, slug, title, description, duration_seconds, _key, position, completed)| {
                json!({
                    "id": id,
                    "slug": slug,
                    "title": title,
                    "description": description,
                    "duration_seconds": duration_seconds,
                    "position_seconds": position,
                    "completed": completed,
                    // The PATH the client asks for a link on — never the signed URL itself.
                    "link_path": format!("/api/training/{id}/link"),
                })
            },
        )
        .collect();

    Ok(Json(json!({
        "product": PRODUCT,
        "videos": videos,
    })))
}

/// One catalogue row, pinned to THIS product.
async fn load_video(db: &PgPool, video_id: Uuid) -> Result<Video, AppError> {
    sqlx::query_as::<_, Video>(
        "SELECT id, title, slug, duration_seconds, object_key \
           FROM training_videos \
          WHERE id = $1 AND product = $2 AND is_published",
    )
    .bind(video_id)
    .bind(PRODUCT)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| {
        AppError::NotFound("That video is not part of this product's training library.".to_string())
    })
}

/// `GET /api/training/:video_id/link` — mint a short-lived pre-signed GET for ONE object.
pub async fn link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(video_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, user_id) = identity(&c)?;
    // Entitlement FIRST: a workspace that does not buy training learns that, whatever id it asks for.
    require_training_access(&s.db, tenant_id).await?;

    let video_id = Uuid::parse_str(&video_id)
        .map_err(|_| AppError::BadRequest("video_id must be a uuid".to_string()))?;
    let video = load_video(&s.db, video_id).await?;
    let (title, object_key) = (video.title, video.object_key);

    let store = store().ok_or_else(|| {
        AppError::ServiceUnavailable(format!(
            "Training video storage is not configured on this deployment ({} has no credential), \
             so no link can be made.",
            bucket_name()
        ))
    })?;

    let ip = crate::rate_limiter::client_ip_from_headers(&headers);
    let minted_at = Utc::now();
    let expires_at = minted_at + Duration::seconds(LINK_TTL_SECS as i64);
    let url = store.presign("GET", &object_key, LINK_TTL_SECS);

    // ONE row per successful mint. The TTL is what makes a leaked link a bounded event, and this row
    // is what makes it attributable.
    sqlx::query(
        "INSERT INTO training_mint_log \
             (tenant_id, user_id, product, video_id, object_key, ip, minted_at, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6::inet, $7, $8)",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(PRODUCT)
    .bind(video_id)
    .bind(&object_key)
    .bind(ip.to_string())
    .bind(minted_at)
    .bind(expires_at)
    .execute(&s.db)
    .await?;

    Ok(Json(json!({
        "video_id": video_id,
        "title": title,
        "url": url,
        "expires_in": LINK_TTL_SECS,
        "expires_at": expires_at.to_rfc3339(),
    })))
}

#[derive(Debug, Deserialize)]
pub struct ProgressBody {
    pub position_seconds: i64,
    #[serde(default)]
    pub completed: Option<bool>,
}

/// `POST /api/training/:video_id/progress` — the user's watch position for one video.
///
/// Listed progress that nothing can write would be a number frozen at zero forever, so the same
/// card's "progress" is real: this upserts the caller's own row, tenant- and user-scoped, and keeps
/// the FURTHEST point reached (rewinding does not erase that the video was watched).
pub async fn record_progress(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(video_id): Path<String>,
    Json(body): Json<ProgressBody>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, user_id) = identity(&c)?;
    require_training_access(&s.db, tenant_id).await?;

    let video_id = Uuid::parse_str(&video_id)
        .map_err(|_| AppError::BadRequest("video_id must be a uuid".to_string()))?;
    let video = load_video(&s.db, video_id).await?;
    let duration = i64::from(video.duration_seconds);
    if body.position_seconds < 0 {
        return Err(AppError::Validation(
            "position_seconds cannot be negative".to_string(),
        ));
    }
    // A position past the video's own length is a client bug; clamp it so the catalogue can never
    // report 400 %.
    let position = if duration > 0 {
        body.position_seconds.min(duration)
    } else {
        body.position_seconds
    };

    sqlx::query(
        "INSERT INTO training_progress \
             (tenant_id, user_id, video_id, position_seconds, completed) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (user_id, video_id) DO UPDATE \
            SET position_seconds = GREATEST(training_progress.position_seconds, EXCLUDED.position_seconds), \
                completed = training_progress.completed OR EXCLUDED.completed, \
                tenant_id = EXCLUDED.tenant_id, \
                updated_at = now()",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(video_id)
    .bind(position as i32)
    .bind(body.completed.unwrap_or(false))
    .execute(&s.db)
    .await?;

    Ok(Json(json!({
        "video_id": video_id,
        "position_seconds": position,
        "completed": body.completed.unwrap_or(false),
    })))
}

/// How many links this ACCOUNT has minted in the last 24 hours — the number the console readout
/// uses. Exposed for the proof script and for any later screen; not a route on its own.
pub async fn mints_in_last_day(db: &PgPool, tenant_id: Uuid) -> Result<i64, AppError> {
    let (n,): MintsToday = sqlx::query_as(
        "SELECT COUNT(*) FROM training_mint_log \
          WHERE tenant_id = $1 AND minted_at > now() - interval '24 hours'",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The signed URL carries the EXACT object, the exact bucket, and a TTL inside the card's range.
    #[test]
    fn a_minted_url_names_one_object_for_a_short_ttl() {
        let r2 = R2::for_bucket(
            "https://b55f9b8b50f78480dacdb49d8d82c72c.r2.cloudflarestorage.com",
            DEFAULT_BUCKET,
            "probe-key-id",
            "probe-secret",
        )
        .expect("a complete configuration builds a signer");
        let url = r2.presign("GET", "coreswift/01-getting-started.mp4", LINK_TTL_SECS);
        assert!(
            url.starts_with(
                "https://b55f9b8b50f78480dacdb49d8d82c72c.r2.cloudflarestorage.com/sws-training-coreswift/"
            ),
            "the URL must point at THIS product's private bucket: {url}"
        );
        assert!(
            url.contains("/coreswift/01-getting-started.mp4?"),
            "the object key must be in the path: {url}"
        );
        assert!(
            url.contains(&format!("X-Amz-Expires={LINK_TTL_SECS}")),
            "the TTL must be the one this module promises: {url}"
        );
        assert!(
            !DEFAULT_BUCKET.contains("engine-media"),
            "sold content never lives in the public marketing bucket"
        );
        assert!(
            (60..=300).contains(&LINK_TTL_SECS),
            "TTL outside the card's 60–300 s"
        );
    }
}
