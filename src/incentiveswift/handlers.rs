//! IncentiveSwift campaign picker — the API behind the dropdown, the link box and the settings
//! screen (kanban t_e85434ec).
//!
//!   GET    /api/incentiveswift/status               — connection + the connected account's campaigns
//!   POST   /api/incentiveswift/refresh              — fetch the list live now
//!   PUT    /api/incentiveswift/settings             — the default tag a campaign click adds
//!   DELETE /api/incentiveswift/connection           — disconnect this workspace
//!   POST   /api/incentiveswift/campaign-links       — pick a campaign: find-or-create its tracked link
//!   PUT    /api/incentiveswift/campaign-links/:id   — edit that link's tag(s) + automation (the SAME
//!                                                     per-link editor write as /api/tracked-links/:id)
//!
//! A campaign-sourced link IS a tracked link (`tracked_links.incentiveswift_campaign_id`), so the
//! click tags, the automation, the per-contact signed URL and the click ledger are one model.
//! Tenancy: every campaign id is checked against THIS workspace's own connected account's list
//! (server-side) — an id from another account is a 404, never a pick.

use axum::{
    extract::{Extension, Json, Path, State},
    response::IntoResponse,
};
use chrono::{DateTime, Utc};
use rand::Rng;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::client::{self, Campaign};
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::tracked_links::handlers as links;
use crate::tracked_links::models::UpdateTrackedLinkRequest;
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

/// The named default a campaign click adds when the workspace has not chosen one.
pub const DEFAULT_CLICK_TAG: &str = "clicked-reward";

/// The workspace's default click tag for campaign links: its own setting, else the system tag
/// `clicked-reward` (found or created, so the very first campaign pick has a real tag to apply).
pub async fn default_click_tag(s: &AppState, tenant_id: Uuid) -> Result<(Uuid, String), AppError> {
    let chosen: Option<Uuid> = sqlx::query_scalar(
        "SELECT default_click_tag_id FROM tenant_incentiveswift_settings WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?
    .flatten();
    if let Some(id) = chosen {
        if let Some(name) = sqlx::query_scalar::<_, String>(
            "SELECT name FROM tags WHERE id = $1 AND tenant_id = $2 AND is_active = true",
        )
        .bind(id)
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await?
        {
            return Ok((id, name));
        }
    }
    let id = links::ensure_named_tag(s, tenant_id, DEFAULT_CLICK_TAG).await?;
    let _ = sqlx::query("UPDATE tags SET is_system = true WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_id)
        .execute(&s.db)
        .await;
    let name = sqlx::query_scalar::<_, String>("SELECT name FROM tags WHERE id = $1")
        .bind(id)
        .fetch_optional(&s.db)
        .await?
        .unwrap_or_else(|| DEFAULT_CLICK_TAG.to_string());
    Ok((id, name))
}

/// The link box for one campaign-sourced tracked link: what the side panel renders.
fn box_json(
    link_id: Uuid,
    campaign_id: Uuid,
    campaign: Option<&Campaign>,
    target_url: &str,
    label: Option<&str>,
    tag_ids: &[Uuid],
    tags: &[(Uuid, String)],
    automation_rule_id: Option<Uuid>,
) -> Value {
    json!({
        "link_id": link_id,
        "campaign_id": campaign_id,
        "campaign": campaign.map(|c| json!({
            "id": c.id, "name": c.name, "url": c.url, "status": c.status, "ends_at": c.ends_at,
        })),
        "target_url": target_url,
        "label": label,
        "tag_ids": tag_ids,
        "tags": tags.iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>(),
        "automation_rule_id": automation_rule_id,
    })
}

/// Read the link box of one tracked link this workspace owns (and that is campaign-sourced).
pub async fn link_box(s: &AppState, tenant_id: Uuid, link_id: Uuid) -> Result<Value, AppError> {
    let row: Option<(Uuid, String, Option<String>, Option<Uuid>)> = sqlx::query_as(
        "SELECT incentiveswift_campaign_id, target_url, label, automation_rule_id \
           FROM tracked_links WHERE id = $1 AND tenant_id = $2 \
            AND incentiveswift_campaign_id IS NOT NULL",
    )
    .bind(link_id)
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;
    let Some((campaign_id, target_url, label, automation)) = row else {
        return Err(AppError::NotFound(
            "That IncentiveSwift campaign link is not on this account.".into(),
        ));
    };
    let tags: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT t.id, t.name FROM tracked_link_tags l JOIN tags t ON t.id = l.tag_id \
          WHERE l.tracked_link_id = $1 AND l.tenant_id = $2 ORDER BY t.name",
    )
    .bind(link_id)
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await?;
    let tag_ids: Vec<Uuid> = tags.iter().map(|(id, _)| *id).collect();
    let listed = client::live_or_saved(&s.db, tenant_id).await?;
    let campaign = listed.campaigns.iter().find(|c| c.id == campaign_id);
    Ok(box_json(
        link_id,
        campaign_id,
        campaign,
        &target_url,
        label.as_deref(),
        &tag_ids,
        &tags,
        automation,
    ))
}

/// Find-or-create the ONE tracked link for this workspace's IncentiveSwift campaign, and make sure
/// a click adds the default tag. Returns the link id + the link box.
pub async fn ensure_campaign_link(
    s: &AppState,
    tenant_id: Uuid,
    campaign: &Campaign,
) -> Result<Value, AppError> {
    let url = campaign
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .ok_or_else(|| {
            AppError::Validation(format!(
                "The IncentiveSwift campaign '{}' has no public link yet, so it cannot be sent.",
                campaign.name
            ))
        })?
        .to_string();
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tracked_links \
          WHERE tenant_id = $1 AND incentiveswift_campaign_id = $2",
    )
    .bind(tenant_id)
    .bind(campaign.id)
    .fetch_optional(&s.db)
    .await?;

    let link_id = match existing {
        Some(id) => {
            // Keep the row's destination current (a rename/slug change in IncentiveSwift).
            let hash = hash_url(&url);
            let _ = sqlx::query(
                "UPDATE tracked_links SET target_url = $3, \
                        target_hash = CASE WHEN EXISTS ( \
                            SELECT 1 FROM tracked_links x \
                             WHERE x.tenant_id = $1 AND x.target_hash = $4 AND x.id <> $2 \
                        ) THEN target_hash ELSE $4 END \
                  WHERE id = $2 AND tenant_id = $1",
            )
            .bind(tenant_id)
            .bind(id)
            .bind(&url)
            .bind(&hash)
            .execute(&s.db)
            .await;
            id
        }
        None => {
            let id = Uuid::new_v4();
            let label: String = campaign.name.chars().take(120).collect();
            let hash = hash_url(&url);
            let inserted: Option<Uuid> = sqlx::query_scalar(
                "INSERT INTO tracked_links \
                    (id, tenant_id, tag_id, slug, target_url, target_hash, label, link_kind, \
                     category, bot_filter, incentiveswift_campaign_id) \
                 VALUES ($1, $2, NULL, $3, $4, $5, $6, 'campaign', 'outbound', true, $7) \
                 ON CONFLICT (tenant_id, incentiveswift_campaign_id) \
                    WHERE incentiveswift_campaign_id IS NOT NULL \
                 DO UPDATE SET target_url = EXCLUDED.target_url \
                 RETURNING id",
            )
            .bind(id)
            .bind(tenant_id)
            .bind(generate_slug(12))
            .bind(&url)
            .bind(&hash)
            .bind(&label)
            .bind(campaign.id)
            .fetch_optional(&s.db)
            .await?;
            inserted.unwrap_or(id)
        }
    };

    // First pick: the link carries the workspace's default click tag, so a click tags somebody even
    // before the operator opens the link box. An existing link keeps whatever the operator chose.
    let has_tags: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tracked_link_tags WHERE tracked_link_id = $1")
            .bind(link_id)
            .fetch_one(&s.db)
            .await?;
    if has_tags == 0 {
        let (tag_id, _) = default_click_tag(s, tenant_id).await?;
        sqlx::query(
            "INSERT INTO tracked_link_tags (tracked_link_id, tag_id, tenant_id) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING",
        )
        .bind(link_id)
        .bind(tag_id)
        .bind(tenant_id)
        .execute(&s.db)
        .await?;
        let _ = sqlx::query(
            "UPDATE tracked_links SET tag_id = COALESCE(tag_id, $2) WHERE id = $1 AND tenant_id = $3",
        )
        .bind(link_id)
        .bind(tag_id)
        .bind(tenant_id)
        .execute(&s.db)
        .await;
    }
    link_box(s, tenant_id, link_id).await
}

fn campaign_json(c: &Campaign, now: DateTime<Utc>) -> Value {
    json!({
        "id": c.id,
        "name": c.name,
        "url": c.url,
        "status": c.status,
        "ends_at": c.ends_at,
        "ended": !client::is_live(c, now),
    })
}

async fn status_body(s: &AppState, tenant_id: Uuid) -> Result<Value, AppError> {
    let conn = client::connection(&s.db, tenant_id).await?;
    if conn.is_none() {
        return Ok(json!({
            "connected": false,
            "account": null,
            "base_url": null,
            "default_click_tag": null,
            "campaigns": [],
            "active_count": 0,
            "total_count": 0,
            "cached_at": null,
            "stale": false,
            "live_error": null,
        }));
    }
    let base_url = client::connected_base_url(&s.db, tenant_id).await;
    let listed = client::live_or_saved(&s.db, tenant_id).await?;
    let now = Utc::now();
    let active: Vec<Value> = listed
        .campaigns
        .iter()
        .filter(|c| client::is_live(c, now))
        .map(|c| campaign_json(c, now))
        .collect();
    let default_tag = default_click_tag(s, tenant_id).await?;
    Ok(json!({
        "connected": true,
        "account": listed.account.as_ref().map(|a| json!({"id": a.id, "name": a.name})),
        "base_url": base_url,
        "default_click_tag": {"id": default_tag.0, "name": default_tag.1},
        "campaigns": active,
        "active_count": active.len(),
        "total_count": listed.campaigns.len(),
        "all_campaigns": listed.campaigns.iter().map(|c| campaign_json(c, now)).collect::<Vec<_>>(),
        "cached_at": listed.cached_at,
        "stale": listed.stale,
        "live_error": listed.live_error,
    }))
}

// ── GET /api/incentiveswift/status ──────────────────────────────────────────────────────────────

pub async fn status(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    Ok(Json(status_body(&s, tenant_id).await?))
}

// ── POST /api/incentiveswift/refresh ────────────────────────────────────────────────────────────

pub async fn refresh(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    Ok(Json(status_body(&s, tenant_id).await?))
}

// ── PUT /api/incentiveswift/settings ────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct SettingsRequest {
    /// Empty string / "none" = back to the default tag; a uuid = that tag; omitted = leave.
    #[serde(default)]
    pub default_click_tag_id: Option<String>,
    /// A tag name (found or created) instead of an id.
    #[serde(default)]
    pub default_click_tag_name: Option<String>,
}

pub async fn update_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<SettingsRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    if client::connection(&s.db, tenant_id).await?.is_none() {
        return Err(AppError::Validation(
            "Connect IncentiveSwift first, then choose the tag a click adds.".into(),
        ));
    }
    let mut chosen: Option<Uuid> = None;
    if let Some(raw) = r.default_click_tag_id.as_deref() {
        let t = raw.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("none") {
            sqlx::query(
                "INSERT INTO tenant_incentiveswift_settings (tenant_id, default_click_tag_id) \
                 VALUES ($1, NULL) \
                 ON CONFLICT (tenant_id) DO UPDATE SET default_click_tag_id = NULL, updated_at = now()",
            )
            .bind(tenant_id)
            .execute(&s.db)
            .await?;
        } else {
            let id = Uuid::parse_str(t)
                .map_err(|_| AppError::Validation("That tag id is not a tag.".into()))?;
            let ok: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM tags WHERE id = $1 AND tenant_id = $2")
                    .bind(id)
                    .bind(tenant_id)
                    .fetch_optional(&s.db)
                    .await?;
            chosen =
                Some(ok.ok_or_else(|| {
                    AppError::NotFound("That tag is not on this account.".into())
                })?);
        }
    }
    if let Some(name) = r.default_click_tag_name.as_deref() {
        let t = name.trim();
        if !t.is_empty() {
            chosen = Some(links::ensure_named_tag(&s, tenant_id, t).await?);
        }
    }
    if let Some(tag_id) = chosen {
        sqlx::query(
            "INSERT INTO tenant_incentiveswift_settings (tenant_id, default_click_tag_id) \
             VALUES ($1, $2) \
             ON CONFLICT (tenant_id) DO UPDATE SET default_click_tag_id = $2, updated_at = now()",
        )
        .bind(tenant_id)
        .bind(tag_id)
        .execute(&s.db)
        .await?;
    }
    let (tag_id, tag_name) = default_click_tag(&s, tenant_id).await?;
    Ok(Json(json!({
        "message": "Saved",
        "default_click_tag": {"id": tag_id, "name": tag_name},
    })))
}

// ── DELETE /api/incentiveswift/connection ───────────────────────────────────────────────────────

pub async fn disconnect(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    sqlx::query("DELETE FROM app_connections WHERE tenant_id = $1 AND app_slug = 'incentiveswift'")
        .bind(tenant_id)
        .execute(&s.db)
        .await?;
    let _ = sqlx::query(
        "UPDATE tenant_incentiveswift_settings \
            SET campaigns_cache = '{}'::jsonb, campaigns_cached_at = NULL, \
                last_sync_error = NULL, updated_at = now() \
          WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .execute(&s.db)
    .await;
    Ok(Json(
        json!({"message": "IncentiveSwift disconnected", "connected": false}),
    ))
}

// ── POST /api/incentiveswift/campaign-links ─────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct PickCampaignRequest {
    pub campaign_id: String,
}

pub async fn pick_campaign_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<PickCampaignRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let campaign_id = Uuid::parse_str(r.campaign_id.trim())
        .map_err(|_| AppError::Validation("That campaign id is not a campaign.".into()))?;
    if client::connection(&s.db, tenant_id).await?.is_none() {
        return Err(AppError::Validation(
            "Connect IncentiveSwift first — only a connected account's campaigns can be picked."
                .into(),
        ));
    }
    // THE TENANCY CHECK: the campaign must be in THIS workspace's own connected account's list.
    let listed = client::live_or_saved(&s.db, tenant_id).await?;
    let Some(campaign) = listed.campaigns.iter().find(|x| x.id == campaign_id) else {
        return Err(AppError::NotFound(
            "That campaign is not one of this account's IncentiveSwift campaigns.".into(),
        ));
    };
    if !client::is_live(campaign, Utc::now()) {
        return Err(AppError::Validation(format!(
            "The IncentiveSwift campaign '{}' has ended, so it cannot be added to a message.",
            campaign.name
        )));
    }
    let body = ensure_campaign_link(&s, tenant_id, campaign).await?;
    Ok(Json(body))
}

// ── PUT /api/incentiveswift/campaign-links/:link_id ─────────────────────────────────────────────

pub async fn update_campaign_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(link_id): Path<Uuid>,
    Json(r): Json<UpdateTrackedLinkRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let is_campaign: Option<Uuid> = sqlx::query_scalar(
        "SELECT incentiveswift_campaign_id FROM tracked_links \
          WHERE id = $1 AND tenant_id = $2 AND incentiveswift_campaign_id IS NOT NULL",
    )
    .bind(link_id)
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;
    if is_campaign.is_none() {
        return Err(AppError::NotFound(
            "That IncentiveSwift campaign link is not on this account.".into(),
        ));
    }
    // THE SAME per-link editor write as PUT /api/tracked-links/:id — one link model.
    links::update_link_core(&s, tenant_id, link_id, r).await?;
    Ok(Json(link_box(&s, tenant_id, link_id).await?))
}
