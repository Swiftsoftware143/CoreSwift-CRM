use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use rand::Rng;
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::models::*;
use super::token;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn generate_slug(length: usize) -> String {
    let charset: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut rng = rand::thread_rng();
    (0..length)
        .map(|_| {
            let idx = rng.gen_range(0..charset.len());
            charset[idx] as char
        })
        .collect()
}

fn hash_url(url: &str) -> String {
    let mut h = Sha256::new();
    h.update(url.trim().as_bytes());
    format!("{:x}", h.finalize())
}

/// Every tag id the caller supplied, de-duplicated, in wire order.
fn requested_tags(r: &CreateTrackedLinkRequest) -> Vec<Uuid> {
    let mut ids = r.tag_ids.clone().unwrap_or_default();
    if let Some(one) = r.tag_id {
        ids.push(one);
    }
    let mut seen = std::collections::HashSet::new();
    ids.into_iter().filter(|id| seen.insert(*id)).collect()
}

/// Validate that every tag is this workspace's and active. Answer the list or refuse by name.
async fn valid_tags(s: &AppState, tenant_id: Uuid, ids: &[Uuid]) -> Result<Vec<Uuid>, AppError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let found: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tags WHERE tenant_id = $1 AND is_active = true AND id = ANY($2)",
    )
    .bind(tenant_id)
    .bind(ids)
    .fetch_all(&s.db)
    .await?;
    if found.len() != ids.len() {
        let missing: Vec<String> = ids
            .iter()
            .filter(|id| !found.contains(id))
            .map(|id| id.to_string())
            .collect();
        return Err(AppError::NotFound(format!(
            "tag {} not found or inactive on this account",
            missing.join(", ")
        )));
    }
    Ok(found)
}

fn validate_destination(raw: &str) -> Result<String, AppError> {
    let url = raw.trim();
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(AppError::Validation(
            "The destination must be a full http:// or https:// URL".into(),
        ));
    }
    if url.len() > 2000 {
        return Err(AppError::Validation(
            "That destination is too long (the limit is 2000 characters)".into(),
        ));
    }
    Ok(url.to_string())
}

// ── POST /api/tracked-links ──────────────────────────────────────────────────────────────────────

/// Create (or return) the ONE tracked link for a destination.
///
/// The link editor is per-destination: a link carries a label and the tag(s) a click must apply.
/// Re-saving the same destination updates the same row and its tag set instead of minting a second
/// row that would split the click count.
pub async fn create_tracked_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateTrackedLinkRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let target_url = validate_destination(&r.target_url)?;
    let tags = valid_tags(&s, tenant_id, &requested_tags(&r)).await?;
    let label = r
        .label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| l.chars().take(120).collect::<String>());
    let kind = r
        .link_kind
        .as_deref()
        .map(str::trim)
        .filter(|k| matches!(*k, "interest" | "visited" | "offer" | "custom"))
        .unwrap_or("custom")
        .to_string();
    let hash = hash_url(&target_url);

    let mut tx = s.db.begin().await?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tracked_links (id, tenant_id, tag_id, slug, target_url, target_hash, label, link_kind)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
           ON CONFLICT (tenant_id, target_hash) WHERE target_hash IS NOT NULL
           DO UPDATE SET target_url = EXCLUDED.target_url,
                         label = COALESCE(EXCLUDED.label, tracked_links.label),
                         link_kind = EXCLUDED.link_kind
           RETURNING id"#,
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(tags.first().copied())
    .bind(generate_slug(12))
    .bind(&target_url)
    .bind(&hash)
    .bind(&label)
    .bind(&kind)
    .fetch_one(&mut *tx)
    .await?;

    // Replace the tag set with exactly what was chosen (empty = count the click, tag nobody).
    sqlx::query("DELETE FROM tracked_link_tags WHERE tracked_link_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for tag in &tags {
        sqlx::query(
            "INSERT INTO tracked_link_tags (tracked_link_id, tag_id, tenant_id) VALUES ($1,$2,$3)
             ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(tag)
        .bind(tenant_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let slug: String = sqlx::query_scalar("SELECT slug FROM tracked_links WHERE id = $1")
        .bind(id)
        .fetch_one(&s.db)
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!(CreateTrackedLinkResponse {
            id,
            tag_id: tags.first().copied(),
            tag_ids: tags,
            label,
            link_kind: kind,
            slug: slug.clone(),
            target_url,
            tracking_url: format!("/track/{slug}"),
        })),
    ))
}

// ── GET /api/tracked-links ───────────────────────────────────────────────────────────────────────

pub async fn list_tracked_links(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;

    let links = sqlx::query_as::<_, TrackedLink>(
        "SELECT * FROM tracked_links WHERE tenant_id=$1 ORDER BY created_at DESC",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await?;

    let mut results: Vec<serde_json::Value> = Vec::new();
    for link in &links {
        let (click_count, last_click): (i64, Option<DateTime<Utc>>) = sqlx::query_as(
            "SELECT COUNT(*), MAX(clicked_at) FROM link_clicks WHERE tracked_link_id=$1",
        )
        .bind(link.id)
        .fetch_one(&s.db)
        .await
        .unwrap_or((0, None));

        let tags: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(
            "SELECT t.id, t.name, t.color FROM tracked_link_tags lt
               JOIN tags t ON t.id = lt.tag_id
              WHERE lt.tracked_link_id = $1 ORDER BY t.name",
        )
        .bind(link.id)
        .fetch_all(&s.db)
        .await
        .unwrap_or_default();

        results.push(json!({
            "id": link.id,
            "tenant_id": link.tenant_id,
            "slug": link.slug,
            "target_url": link.target_url,
            "label": link.label,
            "link_kind": link.link_kind,
            "created_at": link.created_at,
            "click_count": click_count,
            "last_clicked_at": last_click,
            "tag_id": tags.first().map(|t| t.0),
            "tag_name": tags.first().map(|t| t.1.clone()),
            "tag_color": tags.first().and_then(|t| t.2.clone()),
            "tags": tags.iter().map(|(id, name, color)| json!({
                "id": id, "name": name, "color": color
            })).collect::<Vec<_>>(),
        }));
    }

    Ok(Json(json!({"links": results})))
}

// ── PUT /api/tracked-links/:id — the per-link editor ─────────────────────────────────────────────

pub async fn update_tracked_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateTrackedLinkRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tracked_links WHERE id=$1 AND tenant_id=$2")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Tracked link {id} not found")));
    }

    let destination = match r.target_url.as_deref() {
        Some(raw) => Some(validate_destination(raw)?),
        None => None,
    };
    let label = r
        .label
        .as_deref()
        .map(str::trim)
        .map(|l| l.chars().take(120).collect::<String>());
    let kind = r
        .link_kind
        .as_deref()
        .map(str::trim)
        .filter(|k| matches!(*k, "interest" | "visited" | "offer" | "custom"))
        .map(str::to_string);
    let tags = match r.tag_ids.as_ref() {
        Some(ids) => Some(valid_tags(&s, tenant_id, ids).await?),
        None => None,
    };

    let mut tx = s.db.begin().await?;
    if let Some(dest) = &destination {
        sqlx::query(
            "UPDATE tracked_links SET target_url=$1, target_hash=$2 WHERE id=$3 AND tenant_id=$4",
        )
        .bind(dest)
        .bind(hash_url(dest))
        .bind(id)
        .bind(tenant_id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("UPDATE tracked_links SET label=COALESCE($1,label), link_kind=COALESCE($2,link_kind) WHERE id=$3 AND tenant_id=$4")
        .bind(&label)
        .bind(&kind)
        .bind(id)
        .bind(tenant_id)
        .execute(&mut *tx)
        .await?;
    if let Some(ids) = &tags {
        sqlx::query("DELETE FROM tracked_link_tags WHERE tracked_link_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for tag in ids {
            sqlx::query(
                "INSERT INTO tracked_link_tags (tracked_link_id, tag_id, tenant_id) VALUES ($1,$2,$3)
                 ON CONFLICT DO NOTHING",
            )
            .bind(id)
            .bind(tag)
            .bind(tenant_id)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;

    Ok(Json(json!({"message": "Saved", "id": id})))
}

// ── DELETE /api/tracked-links/:id ────────────────────────────────────────────────────────────────

pub async fn delete_tracked_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;

    let r = sqlx::query("DELETE FROM tracked_links WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(tenant_id)
        .execute(&s.db)
        .await?;

    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Tracked link {id} not found")));
    }

    Ok(Json(json!({"message":"Deleted"})))
}

// ── GET /track/:slug — legacy hand-shared redirect ───────────────────────────────────────────────

/// Records the click when a contact id is supplied, then redirects. Kept for links already handed
/// out; new mail uses the signed `/t/<token>` route.
pub async fn redirect_tracked_link(
    State(s): State<AppState>,
    Path(slug): Path<String>,
    Query(params): Query<serde_json::Value>,
) -> Result<impl IntoResponse, AppError> {
    let link = sqlx::query_as::<_, TrackedLink>("SELECT * FROM tracked_links WHERE slug=$1")
        .bind(&slug)
        .fetch_optional(&s.db)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Tracked link not found: {}", slug)))?;

    if let Some(contact_id_str) = params.get("contact_id").and_then(|v| v.as_str()) {
        if let Ok(contact_id) = Uuid::parse_str(contact_id_str) {
            let _ = sqlx::query(
                "INSERT INTO link_clicks(id, tracked_link_id, contact_id, tenant_id)
                 VALUES($1, $2, $3, $4)",
            )
            .bind(Uuid::new_v4())
            .bind(link.id)
            .bind(contact_id)
            .bind(link.tenant_id)
            .execute(&s.db)
            .await;

            let list_db = s.db.clone();
            let list_tenant = link.tenant_id;
            crate::tenant_context::spawn_scoped(async move {
                crate::lists::evaluator::refresh_dynamic_lists(&list_db, list_tenant).await;
            });
            let score_db = s.db.clone();
            let score_tenant = link.tenant_id;
            crate::tenant_context::spawn_scoped(async move {
                if let Err(e) = crate::scoring::engine::calculate_score(
                    &score_db,
                    score_tenant,
                    contact_id,
                    "link_clicked",
                )
                .await
                {
                    tracing::warn!(error = %e, "a tracked-link click could not update the contact's score");
                }
            });
        }
    }

    let uri: Uri = link
        .target_url
        .parse()
        .map_err(|_| AppError::BadRequest("Invalid target URL".into()))?;
    Ok(axum::response::Redirect::to(uri.to_string().as_str()))
}

// ── GET /t/:token — the signed, per-recipient redirect ───────────────────────────────────────────

fn ua_hash(headers: &HeaderMap, tenant_id: Uuid) -> String {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let mut h = Sha256::new();
    h.update(tenant_id.as_bytes());
    h.update(ua.as_bytes());
    format!("{:x}", h.finalize())
}

/// A browser click on a link from a real message.
///
/// ONE transaction writes the click AND applies the configured tag(s); the tag fan-out (automation
/// rules, campaigns, lists, score) runs only for a tag that was NEWLY applied, so a second click on
/// the same link records a click and changes nothing else. The visitor is then 302'd to the
/// destination snapshotted in the token — tracking failures never trap them on an error page.
pub async fn redirect_signed(
    State(s): State<AppState>,
    Path(raw_token): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = Utc::now().timestamp();
    let Some(payload) = token::verify(&s.config.jwt_secret, &raw_token, now) else {
        return (StatusCode::NOT_FOUND, "This link is no longer valid.").into_response();
    };

    // Record and tag in one write. A failure here (the link or the contact was deleted since the
    // message went out) must still send the visitor where the message promised.
    let mut applied: Vec<Uuid> = Vec::new();
    if let Ok(mut tx) = s.db.begin().await {
        let inserted = sqlx::query(
            r#"INSERT INTO link_clicks
                   (id, tracked_link_id, contact_id, tenant_id, clicked_at,
                    outbound_message_id, user_agent_hash, destination)
               VALUES ($1,$2,$3,$4,now(),$5,$6,$7)"#,
        )
        .bind(Uuid::new_v4())
        .bind(payload.l)
        .bind(payload.c)
        .bind(payload.t)
        .bind(payload.m)
        .bind(ua_hash(&headers, payload.t))
        .bind(&payload.d)
        .execute(&mut *tx)
        .await;

        match inserted {
            Ok(_) => {
                if !payload.g.is_empty() {
                    // One statement, tenant-scoped: a tag that is not this workspace's cannot be
                    // applied (and a forged token cannot exist — the payload is signed).
                    let rows: Vec<Uuid> = sqlx::query_scalar(
                        r#"INSERT INTO tag_assignments
                               (id, tag_id, entity_type, entity_id, tenant_id, assigned_by)
                           SELECT gen_random_uuid(), t.id, 'contact', $1, $2, NULL
                             FROM tags t
                            WHERE t.id = ANY($3) AND t.tenant_id = $2
                           ON CONFLICT DO NOTHING
                           RETURNING tag_id"#,
                    )
                    .bind(payload.c)
                    .bind(payload.t)
                    .bind(&payload.g)
                    .fetch_all(&mut *tx)
                    .await
                    .unwrap_or_default();
                    applied = rows;
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, link = %payload.l, "tracked click could not be recorded; redirecting anyway");
            }
        }
        if let Err(e) = tx.commit().await {
            tracing::warn!(error = %e, "tracked click transaction did not commit");
            applied.clear();
        }
    }

    // The fan-out, for tags that were NEWLY applied only.
    for tag_id in &applied {
        crate::automation::engine::fire_tag_trigger(
            &s.db, payload.t, "contact", payload.c, *tag_id, "TagAdded",
        )
        .await;
    }

    if !applied.is_empty() {
        // The same two consumers the hand-shared redirect feeds: dynamic lists and lead score.
        let list_db = s.db.clone();
        let list_tenant = payload.t;
        crate::tenant_context::spawn_scoped(async move {
            crate::lists::evaluator::refresh_dynamic_lists(&list_db, list_tenant).await;
        });
        let score_db = s.db.clone();
        let score_tenant = payload.t;
        let contact = payload.c;
        crate::tenant_context::spawn_scoped(async move {
            if let Err(e) = crate::scoring::engine::calculate_score(
                &score_db,
                score_tenant,
                contact,
                "link_clicked",
            )
            .await
            {
                tracing::warn!(error = %e, "a tracked-link click could not update the contact's score");
            }
        });
    }

    if let Ok(uri) = payload.d.parse::<Uri>() {
        // 302 Found: a real navigation, and the destination is never cached.
        (StatusCode::FOUND, [(header::LOCATION, uri.to_string())]).into_response()
    } else {
        (StatusCode::NOT_FOUND, "This link's destination is invalid.").into_response()
    }
}
