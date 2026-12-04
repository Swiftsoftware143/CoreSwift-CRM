//! THE OPERATOR'S TRAINING CATALOGUE — list the bucket, turn an object into a catalogue row.
//!
//! Why this exists (kanban t_98a8cc86): the customer catalogue (`super`) is content, and content
//! only exists once a row names an object. The first rows would otherwise have to be written by
//! hand with `psql`, and a hand-written `object_key` is exactly the field that is easy to get
//! wrong (bucket name in the key, a leading slash, a typo) — the mistake then surfaces as a 404
//! for a paying customer. So the operator screen reads the bucket itself (`R2::list_prefix`), shows
//! which objects are already catalogued and which are not, and writes the row from the object's REAL
//! key.
//!
//! Every route here is platform-admin only (the same authority the Modules & Plans panel uses) and
//! takes the product from this deployment, never from the caller. There is no delete: a video is
//! retired with `is_published = false`, so a customer's progress and the mint log keep their rows.
//!
//! The bucket is empty by design until David uploads the course. An empty listing is answered as an
//! empty list with the operator sentence that says so — never an error, and never a fabricated row.

use axum::{
    extract::{Path, State},
    middleware,
    routing::{get, patch, post},
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::{bucket_name, store, PRODUCT};
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// A permission gate that reads the DATABASE row behind the token, exactly like Modules & Plans.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/objects", get(list_objects))
        .route("/videos", post(create_video))
        .route("/videos/:id", patch(update_video))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::platform_admin::require_platform_admin_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}

/// One catalogue row, as the operator screen reads it.
type CatalogueEntry = (Uuid, String, String, Option<String>, i32, String, i32, bool);

/// Only these become catalogue rows. A thumbnail, a caption file or a `.DS_Store` in the bucket is
/// listed but never offered — a customer cannot watch it.
fn is_video_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [".mp4", ".webm", ".mov", ".m4v"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// The key as the signer expects it: no bucket name, no leading slash, no whitespace padding.
fn clean_object_key(raw: &str) -> Result<String, AppError> {
    let key = raw.trim().trim_start_matches('/');
    if key.is_empty() {
        return Err(AppError::BadRequest(
            "Pick an object from the bucket; object_key is empty.".to_string(),
        ));
    }
    let bucket = bucket_name();
    if key.starts_with(&format!("{bucket}/")) || key == bucket {
        return Err(AppError::BadRequest(format!(
            "object_key is the object's own key INSIDE {bucket}; leave the bucket name out."
        )));
    }
    if key.contains("://") {
        return Err(AppError::BadRequest(
            "object_key is a key, not a URL.".to_string(),
        ));
    }
    Ok(key.to_string())
}

/// A stable, human web address for the row: the file's stem, slugified. Uniqueness is resolved by
/// `unique_slug`, which asks the database — never assumed.
fn slug_base(object_key: &str) -> String {
    let stem = object_key.rsplit('/').next().unwrap_or(object_key);
    let stem = stem.rsplit_once('.').map(|(s, _)| s).unwrap_or(stem);
    let mut out = String::new();
    let mut last_dash = false;
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "video".to_string()
    } else {
        out.chars().take(80).collect()
    }
}

/// The first free `<base>`, `<base>-2`, … for this product.
async fn unique_slug(db: &PgPool, base: &str) -> Result<String, AppError> {
    for n in 1..=200u32 {
        let candidate = if n == 1 {
            base.to_string()
        } else {
            format!("{base}-{n}")
        };
        let taken: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM training_videos WHERE product = $1 AND slug = $2")
                .bind(PRODUCT)
                .bind(&candidate)
                .fetch_optional(db)
                .await?;
        if taken.is_none() {
            return Ok(candidate);
        }
    }
    Err(AppError::Validation(format!(
        "There are already 200 catalogue entries whose address starts with '{base}'; rename the file."
    )))
}

/// `GET /api/v1/admin/training/objects` — the bucket, the catalogue, and which object each row
/// names. When storage is not configured the read still answers: `configured: false` plus the
/// sentence saying why, so the screen can explain instead of showing an empty list as if it were
/// the whole truth.
pub async fn list_objects(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let rows: Vec<CatalogueEntry> = sqlx::query_as(
        "SELECT id, slug, title, description, duration_seconds, object_key, sort_order, is_published \
           FROM training_videos WHERE product = $1 ORDER BY sort_order ASC, title ASC",
    )
    .bind(PRODUCT)
    .fetch_all(&s.db)
    .await?;

    let catalogue: Vec<serde_json::Value> = rows
        .iter()
        .map(
            |(id, slug, title, description, duration, key, sort, published)| {
                json!({
                    "id": id,
                    "slug": slug,
                    "title": title,
                    "description": description,
                    "duration_seconds": duration,
                    "object_key": key,
                    "sort_order": sort,
                    "is_published": published,
                })
            },
        )
        .collect();

    let Some(store) = store() else {
        return Ok(Json(json!({
            "product": PRODUCT,
            "bucket": bucket_name(),
            "configured": false,
            "objects": [],
            "catalogue": catalogue,
            "notice": format!(
                "Training video storage is not configured on this deployment ({} has no credential), \
                 so the bucket cannot be listed.",
                bucket_name()
            ),
        })));
    };

    let objects = match store.list_prefix("").await {
        Ok(list) => list,
        Err(e) => {
            return Ok(Json(json!({
                "product": PRODUCT,
                "bucket": bucket_name(),
                "configured": true,
                "objects": [],
                "catalogue": catalogue,
                "notice": format!("The bucket could not be listed: {e}"),
            })));
        }
    };

    let listed: Vec<serde_json::Value> = objects
        .iter()
        .map(|o| {
            let key = o.key.clone();
            let catalogued = catalogue
                .iter()
                .find(|row| row["object_key"].as_str() == Some(key.as_str()))
                .cloned();
            json!({
                "key": key,
                "size_bytes": o.size_bytes,
                "is_video": is_video_key(&key),
                "catalogue": catalogued,
            })
        })
        .collect();

    // A catalogue row whose object is NOT in the bucket is the one state that must be visible: the
    // customer's list would show it and the play would fail. Name it rather than let it hide.
    let keys: Vec<&str> = objects.iter().map(|o| o.key.as_str()).collect();
    let missing: Vec<serde_json::Value> = catalogue
        .iter()
        .filter(|row| {
            row["object_key"]
                .as_str()
                .map(|k| !keys.contains(&k))
                .unwrap_or(true)
        })
        .map(|row| {
            json!({
                "id": row["id"],
                "title": row["title"],
                "object_key": row["object_key"],
                "is_published": row["is_published"],
            })
        })
        .collect();

    Ok(Json(json!({
        "product": PRODUCT,
        "bucket": bucket_name(),
        "configured": true,
        "objects": listed,
        "catalogue": catalogue,
        "missing_objects": missing,
        "notice": if objects.is_empty() {
            format!(
                "The bucket {} is empty. Upload the course files (one .mp4 per lesson) and refresh this \
                 screen; each object can then be added with one press.",
                bucket_name()
            )
        } else {
            String::new()
        },
    })))
}

#[derive(Debug, Deserialize)]
pub struct CreateBody {
    pub object_key: String,
    pub title: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub duration_seconds: Option<i32>,
    #[serde(default)]
    pub sort_order: Option<i32>,
}

/// `POST /api/v1/admin/training/videos` — one catalogue row for ONE object that is really in the
/// bucket. The key is verified against a fresh listing, so a phantom row cannot be created.
pub async fn create_video(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<CreateBody>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let object_key = clean_object_key(&body.object_key)?;
    if !is_video_key(&object_key) {
        return Err(AppError::BadRequest(
            "Only video files (.mp4, .webm, .mov, .m4v) can become training videos.".to_string(),
        ));
    }

    let store = store().ok_or_else(|| {
        AppError::ServiceUnavailable(format!(
            "Training video storage is not configured on this deployment ({} has no credential), \
             so the bucket cannot be checked.",
            bucket_name()
        ))
    })?;
    let objects = store.list_prefix("").await.map_err(|e| {
        AppError::ServiceUnavailable(format!("The bucket could not be listed: {e}"))
    })?;
    if !objects.iter().any(|o| o.key == object_key) {
        return Err(AppError::BadRequest(format!(
            "'{object_key}' is not in {} — upload the file first, then add it.",
            bucket_name()
        )));
    }

    let existing: Option<(Uuid,)> =
        sqlx::query_as("SELECT id FROM training_videos WHERE product = $1 AND object_key = $2")
            .bind(PRODUCT)
            .bind(&object_key)
            .fetch_optional(&s.db)
            .await?;
    if let Some((id,)) = existing {
        return Ok(Json(json!({
            "already_catalogued": true,
            "id": id,
            "object_key": object_key,
            "message": "That object is already in the catalogue.",
        })));
    }

    let title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            // A readable default from the file name: `01-getting-started.mp4` -> `01 getting started`.
            let stem = object_key
                .rsplit('/')
                .next()
                .unwrap_or(&object_key)
                .rsplit_once('.')
                .map(|(s, _)| s)
                .unwrap_or(&object_key);
            stem.replace(['-', '_'], " ")
        });
    let duration = body.duration_seconds.unwrap_or(0);
    if !(0..=86_400).contains(&duration) {
        return Err(AppError::Validation(
            "duration_seconds must be between 0 and 86400 (24 hours).".to_string(),
        ));
    }
    let sort_order = match body.sort_order {
        Some(n) => n,
        None => {
            let (max,): (Option<i32>,) =
                sqlx::query_as("SELECT MAX(sort_order) FROM training_videos WHERE product = $1")
                    .bind(PRODUCT)
                    .fetch_one(&s.db)
                    .await?;
            max.unwrap_or(0) + 10
        }
    };
    let slug = unique_slug(&s.db, &slug_base(&object_key)).await?;

    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO training_videos \
             (product, slug, title, description, duration_seconds, object_key, sort_order, is_published) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, true) RETURNING id",
    )
    .bind(PRODUCT)
    .bind(&slug)
    .bind(&title)
    .bind(body.description.as_deref())
    .bind(duration)
    .bind(&object_key)
    .bind(sort_order)
    .fetch_one(&s.db)
    .await?;

    Ok(Json(json!({
        "id": id,
        "slug": slug,
        "title": title,
        "duration_seconds": duration,
        "object_key": object_key,
        "sort_order": sort_order,
        "is_published": true,
    })))
}

#[derive(Debug, Deserialize)]
pub struct UpdateBody {
    pub title: Option<String>,
    pub description: Option<String>,
    pub duration_seconds: Option<i32>,
    pub sort_order: Option<i32>,
    pub is_published: Option<bool>,
}

/// `PATCH /api/v1/admin/training/videos/:id` — the parts of a row an operator owns. The object key
/// is deliberately NOT editable: changing it would silently re-point a video a customer already has
/// progress on. Add the new object instead and retire the old row.
pub async fn update_video(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<UpdateBody>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub).await?;

    let id = Uuid::parse_str(&id)
        .map_err(|_| AppError::BadRequest("video id must be a uuid".to_string()))?;
    let row: Option<CatalogueEntry> = sqlx::query_as(
        "SELECT id, slug, title, description, duration_seconds, object_key, sort_order, is_published \
           FROM training_videos WHERE id = $1 AND product = $2",
    )
    .bind(id)
    .bind(PRODUCT)
    .fetch_optional(&s.db)
    .await?;
    let Some((_, slug, title, description, duration, object_key, sort_order, published)) = row
    else {
        return Err(AppError::NotFound(
            "That video is not in this product's training library.".to_string(),
        ));
    };

    let title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .unwrap_or(title);
    let description = body.description.or(description);
    let duration = body.duration_seconds.unwrap_or(duration);
    if !(0..=86_400).contains(&duration) {
        return Err(AppError::Validation(
            "duration_seconds must be between 0 and 86400 (24 hours).".to_string(),
        ));
    }
    let sort_order = body.sort_order.unwrap_or(sort_order);
    let published = body.is_published.unwrap_or(published);

    sqlx::query(
        "UPDATE training_videos \
            SET title = $3, description = $4, duration_seconds = $5, sort_order = $6, is_published = $7 \
          WHERE id = $1 AND product = $2",
    )
    .bind(id)
    .bind(PRODUCT)
    .bind(&title)
    .bind(&description)
    .bind(duration)
    .bind(sort_order)
    .bind(published)
    .execute(&s.db)
    .await?;

    Ok(Json(json!({
        "id": id,
        "slug": slug,
        "title": title,
        "description": description,
        "duration_seconds": duration,
        "object_key": object_key,
        "sort_order": sort_order,
        "is_published": published,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_becomes_a_stable_slug() {
        assert_eq!(
            slug_base("coreswift/01-Getting Started.mp4"),
            "01-getting-started"
        );
        assert_eq!(slug_base("core_swift_101.m4v"), "core-swift-101");
        assert_eq!(
            slug_base(".mp4"),
            "video",
            "a bare extension still names a row"
        );
    }

    #[test]
    fn only_video_files_are_offered() {
        assert!(is_video_key("coreswift/lesson-1.MP4"));
        assert!(is_video_key("a/b/c.webm"));
        assert!(!is_video_key("coreswift/poster.jpg"));
        assert!(!is_video_key("coreswift/.DS_Store"));
    }

    #[test]
    fn the_key_is_never_the_bucket_or_a_url() {
        assert_eq!(
            clean_object_key(" /coreswift/one.mp4 ").unwrap(),
            "coreswift/one.mp4"
        );
        assert!(
            clean_object_key("sws-training-coreswift/coreswift/one.mp4").is_err(),
            "the bucket name must not be part of the key"
        );
        assert!(clean_object_key("https://example.com/one.mp4").is_err());
        assert!(clean_object_key("   ").is_err());
    }
}
