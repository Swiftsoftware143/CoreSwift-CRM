use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use rand::Rng;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use super::models::*;
use super::token::{self, LinkPayload};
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

fn is_clear_choice(raw: &str) -> bool {
    let t = raw.trim();
    t.is_empty() || t.eq_ignore_ascii_case("none")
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

// ── Link-type catalogue (link_categories) ───────────────────────────────────────────────────────

#[derive(Debug, Clone, sqlx::FromRow)]
struct CategoryRow {
    slug: String,
    label: String,
    click_tag_name: Option<String>,
    completion_tag_name: Option<String>,
    completion_after_clicks: i32,
    is_enabled: bool,
    is_system: bool,
    sort_order: i32,
}

impl CategoryRow {
    fn to_json(&self) -> serde_json::Value {
        json!({
            "slug": self.slug,
            "label": self.label,
            "click_tag_name": self.click_tag_name,
            "completion_tag_name": self.completion_tag_name,
            "completion_after_clicks": self.completion_after_clicks,
            "is_enabled": self.is_enabled,
            "is_system": self.is_system,
            "sort_order": self.sort_order,
        })
    }
}

/// Legacy kinds map onto a launch category; any other slug is passed through lower-cased and
/// validated against the catalogue (load_category refuses one that is missing or switched off, so
/// this is no longer a hard-coded whitelist of the launch eight).
fn normalize_category(raw: &str) -> String {
    let s = raw.trim().to_ascii_lowercase();
    match s.as_str() {
        "interest" => "offer".to_string(),
        "visited" => "content".to_string(),
        "" => "custom".to_string(),
        _ => s.chars().take(40).collect(),
    }
}

/// The TENANT's own copy of a link type — never the global template (migration 332). One
/// workspace switching a type on/off or renaming its default tag never changes another's.
async fn load_category(s: &AppState, tenant_id: Uuid, slug: &str) -> Result<CategoryRow, AppError> {
    let row: Option<CategoryRow> = sqlx::query_as(
        "SELECT slug, label, click_tag_name, completion_tag_name, completion_after_clicks, \
                is_enabled, is_system, sort_order \
           FROM tenant_link_categories WHERE tenant_id = $1 AND slug = $2 AND is_enabled = true",
    )
    .bind(tenant_id)
    .bind(slug)
    .fetch_optional(&s.db)
    .await?;
    row.ok_or_else(|| {
        AppError::Validation(format!(
            "Unknown link type '{slug}' — use one from the link-type list"
        ))
    })
}

/// Find-or-create the workspace's tag with this name (a category's product default), returning
/// its id. Minted `is_system = true` on insert; an existing tag — system or not — keeps whatever
/// it already was, only reactivated.
async fn ensure_tag(
    s: &AppState,
    tenant_id: Uuid,
    name: &str,
    color: &str,
) -> Result<Uuid, AppError> {
    let clean: String = name.trim().chars().take(100).collect();
    if clean.is_empty() {
        return Err(AppError::Validation("Tag name is empty".into()));
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO tags (id, tenant_id, name, color, is_active, is_system) \
         VALUES ($1, $2, $3, $4, true, true) \
         ON CONFLICT (tenant_id, name) DO UPDATE SET is_active = true RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(&clean)
    .bind(color)
    .fetch_one(&s.db)
    .await?;
    Ok(id)
}

/// Find-or-create a tag by name for the tenant, deduped by the shared normalisation key (§4 /
/// [`crate::security::tag_name::key`]) so a type-ahead field, a link's `tag_names`, or a renamed
/// catalogue default never mints a second near-duplicate spelling. The caller named this tag
/// themselves, so a freshly minted one is NOT a system tag.
pub(crate) async fn ensure_named_tag(
    s: &AppState,
    tenant_id: Uuid,
    raw_name: &str,
) -> Result<Uuid, AppError> {
    let name = crate::security::tag_name::normalize_or_validation(raw_name)?;
    if let Some(id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM tags WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&name)
    .fetch_optional(&s.db)
    .await?
    {
        return Ok(id);
    }
    let key = crate::security::tag_name::key(&name);
    let pairs: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM tags WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_all(&s.db)
            .await?;
    if let Some((id, _)) = pairs
        .into_iter()
        .find(|(_, n)| crate::security::tag_name::key(n) == key)
    {
        return Ok(id);
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO tags (id, tenant_id, name, is_system) VALUES ($1, $2, $3, false) \
         ON CONFLICT (tenant_id, name) DO UPDATE SET updated_at = now() RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(&name)
    .fetch_one(&s.db)
    .await?;
    Ok(id)
}

/// The `interest-<topic>` tag name for a `preference` link (§3): the topic lowercased with
/// spaces/underscores collapsed to `-`, capped so the name (with the `interest-` prefix) fits
/// `tags.name varchar(100)`. `None` when the topic normalises to nothing.
fn preference_tag_name(topic: &str) -> Option<String> {
    const PREFIX: &str = "interest-";
    let slug = crate::security::tag_name::key(topic);
    if slug.is_empty() {
        return None;
    }
    let max_topic_chars =
        crate::security::tag_name::MAX_TAG_NAME_CHARS.saturating_sub(PREFIX.len());
    let capped: String = slug
        .chars()
        .take(max_topic_chars)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string();
    if capped.is_empty() {
        return None;
    }
    Some(format!("{PREFIX}{capped}"))
}

async fn validate_one_tag(s: &AppState, tenant_id: Uuid, id: Uuid) -> Result<Uuid, AppError> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tags WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    found.ok_or_else(|| AppError::NotFound("tag not found on this account".into()))
}

async fn resolve_rule_choice(s: &AppState, tenant_id: Uuid, raw: &str) -> Result<Uuid, AppError> {
    let id = Uuid::parse_str(raw.trim())
        .map_err(|_| AppError::Validation("Invalid automation rule".into()))?;
    let ok: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM automation_rules WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    ok.ok_or_else(|| AppError::NotFound("automation not found on this account".into()))
}

/// What the editor asked to do to a nullable link field on an update.
enum Choice {
    Leave,
    Clear,
    Set(Uuid),
}

fn completion_choice(raw: Option<&str>) -> Result<Option<Choice>, AppError> {
    match raw {
        None => Ok(None),
        Some(v) if is_clear_choice(v) => Ok(Some(Choice::Clear)),
        Some(v) => {
            let id = Uuid::parse_str(v.trim())
                .map_err(|_| AppError::Validation("Invalid completion tag".into()))?;
            Ok(Some(Choice::Set(id)))
        }
    }
}

// ── POST /api/tracked-links ──────────────────────────────────────────────────────────────────────

/// Create (or return) the ONE tracked link for a destination.
///
/// The link editor is per-destination: a link carries a type (category), a label, the tag(s) a
/// click applies, an optional automation to start and an optional completion tag. Re-saving the
/// same destination updates the same row and its behaviour instead of minting a second row that
/// would split the click count. When no tags are chosen the category's default CLICK tag is
/// ensured on this workspace and pre-filled.
pub async fn create_tracked_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateTrackedLinkRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let target_url = validate_destination(&r.target_url)?;

    let raw_cat = r
        .category
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .or_else(|| r.link_kind.as_deref())
        .unwrap_or("custom");
    let category_slug = normalize_category(raw_cat);
    let cat = load_category(&s, tenant_id, &category_slug).await?;

    // §3: `tag_names` (found-or-created) and, for `preference`, the `interest-<topic>` tag both
    // MERGE onto the explicit `tag_ids`/`tag_id` set; any of the three present means "the caller
    // named tags", so the category's default click tag does not also pre-fill.
    let topic_tag_name = if category_slug == "preference" {
        r.topic.as_deref().and_then(preference_tag_name)
    } else {
        None
    };
    let has_tag_names = r.tag_names.as_ref().is_some_and(|v| !v.is_empty());
    let explicit_tags =
        r.tag_ids.is_some() || r.tag_id.is_some() || has_tag_names || topic_tag_name.is_some();
    let mut tags = if explicit_tags {
        valid_tags(&s, tenant_id, &requested_tags(&r)).await?
    } else if let Some(name) = cat.click_tag_name.as_deref() {
        vec![ensure_tag(&s, tenant_id, name, "#2563EB").await?]
    } else {
        Vec::new()
    };
    let mut tag_seen: std::collections::HashSet<Uuid> = tags.iter().copied().collect();
    if let Some(names) = r.tag_names.as_deref() {
        for raw in names {
            let id = ensure_named_tag(&s, tenant_id, raw).await?;
            if tag_seen.insert(id) {
                tags.push(id);
            }
        }
    }
    if let Some(name) = topic_tag_name {
        let id = ensure_named_tag(&s, tenant_id, &name).await?;
        if tag_seen.insert(id) {
            tags.push(id);
        }
    }

    let completion_tag_id = match r.completion_tag_id.as_deref() {
        Some(v) if is_clear_choice(v) => None,
        Some(v) => {
            let id = Uuid::parse_str(v.trim())
                .map_err(|_| AppError::Validation("Invalid completion tag".into()))?;
            Some(validate_one_tag(&s, tenant_id, id).await?)
        }
        None => match cat.completion_tag_name.as_deref() {
            Some(name) if !name.trim().is_empty() => {
                Some(ensure_tag(&s, tenant_id, name, "#059669").await?)
            }
            _ => None,
        },
    };

    let completion_after = if completion_tag_id.is_some() {
        r.completion_after_clicks
            .unwrap_or(cat.completion_after_clicks)
            .clamp(0, 100)
    } else {
        0
    };

    let automation_rule_id = match r.automation_rule_id.as_deref() {
        Some(v) if !is_clear_choice(v) => Some(resolve_rule_choice(&s, tenant_id, v).await?),
        _ => None,
    };

    let kind = match r
        .link_kind
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        Some(k) => k.chars().take(40).collect::<String>(),
        None => category_slug.clone(),
    };
    let label = r
        .label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| l.chars().take(120).collect::<String>());
    let bot_filter = r.bot_filter.unwrap_or(true);
    let hash = hash_url(&target_url);

    let mut tx = s.db.begin().await?;
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tracked_links
               (id, tenant_id, tag_id, slug, target_url, target_hash, label, link_kind, category,
                automation_rule_id, completion_tag_id, completion_after_clicks, bot_filter)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
           ON CONFLICT (tenant_id, target_hash) WHERE target_hash IS NOT NULL
           DO UPDATE SET target_url = EXCLUDED.target_url,
                         label = COALESCE(EXCLUDED.label, tracked_links.label),
                         link_kind = EXCLUDED.link_kind,
                         category = EXCLUDED.category,
                         automation_rule_id = EXCLUDED.automation_rule_id,
                         completion_tag_id = EXCLUDED.completion_tag_id,
                         completion_after_clicks = EXCLUDED.completion_after_clicks,
                         bot_filter = EXCLUDED.bot_filter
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
    .bind(&category_slug)
    .bind(automation_rule_id)
    .bind(completion_tag_id)
    .bind(completion_after)
    .bind(bot_filter)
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
            category: category_slug,
            automation_rule_id,
            completion_tag_id,
            completion_after_clicks: completion_after,
            bot_filter,
            slug: slug.clone(),
            target_url,
            tracking_url: format!("/track/{slug}"),
        })),
    ))
}

// ── GET /api/tracked-links/catalog ──────────────────────────────────────────────────────────────

/// The link-type picker's source of truth: THIS workspace's own catalogue (migration 332). Seeds
/// the tenant on the spot (`ensure_for_tenant`) so an account that somehow has no rows yet still
/// sees the launch set instead of an empty picker.
pub async fn link_catalog(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<CatalogQuery>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    crate::tracked_links::system_tags::ensure_for_tenant(&s.db, tenant_id).await?;
    let include_disabled = q.include_disabled.unwrap_or(false);
    let rows: Vec<CategoryRow> = sqlx::query_as(
        "SELECT slug, label, click_tag_name, completion_tag_name, completion_after_clicks, \
                is_enabled, is_system, sort_order \
           FROM tenant_link_categories WHERE tenant_id = $1 AND (is_enabled = true OR $2) \
           ORDER BY sort_order, label",
    )
    .bind(tenant_id)
    .bind(include_disabled)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({
        "categories": rows.iter().map(CategoryRow::to_json).collect::<Vec<_>>()
    })))
}

/// Query for the catalogue endpoint. `include_disabled=1` is what the Link types card reads;
/// the link-type picker omits it and sees only the enabled rows.
#[derive(Debug, Default, serde::Deserialize)]
pub struct CatalogQuery {
    #[serde(default)]
    pub include_disabled: Option<bool>,
}

// ── PATCH /api/tracked-links/catalog/:slug — edit the TENANT's own link type ───────────────────

/// What the Link types card asked to change. Every field is optional: absent = leave it alone;
/// `click_tag_name`/`completion_tag_name` of `""` clears it (counts clicks, tags nobody).
#[derive(Debug, Default, serde::Deserialize)]
pub struct LinkCategoryPatch {
    #[serde(default)]
    pub is_enabled: Option<bool>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub click_tag_name: Option<String>,
    #[serde(default)]
    pub completion_tag_name: Option<String>,
    #[serde(default)]
    pub completion_after_clicks: Option<i32>,
}

/// Edit this workspace's own link type (migration 332). Never writes the global template
/// (`link_categories`) — only the caller's `tenant_link_categories` row, so one workspace renaming
/// a default tag or switching a type off can never affect another workspace.
pub async fn set_link_category(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(slug): Path<String>,
    Json(r): Json<LinkCategoryPatch>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let slug = normalize_category(&slug);

    crate::tracked_links::system_tags::ensure_for_tenant(&s.db, tenant_id).await?;
    let exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tenant_link_categories WHERE tenant_id = $1 AND slug = $2",
    )
    .bind(tenant_id)
    .bind(&slug)
    .fetch_optional(&s.db)
    .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Unknown link type '{slug}'")));
    }

    if let Some(v) = r.is_enabled {
        sqlx::query(
            "UPDATE tenant_link_categories SET is_enabled = $1 WHERE tenant_id = $2 AND slug = $3",
        )
        .bind(v)
        .bind(tenant_id)
        .bind(&slug)
        .execute(&s.db)
        .await?;
    }
    if let Some(raw) = r.label.as_deref() {
        let label = crate::security::tag_name::normalize_capped(raw, 120, "label")
            .map_err(AppError::Validation)?;
        sqlx::query(
            "UPDATE tenant_link_categories SET label = $1 WHERE tenant_id = $2 AND slug = $3",
        )
        .bind(&label)
        .bind(tenant_id)
        .bind(&slug)
        .execute(&s.db)
        .await?;
    }
    let mut click_tag_id: Option<Uuid> = None;
    if let Some(raw) = r.click_tag_name.as_deref() {
        if raw.trim().is_empty() {
            sqlx::query(
                "UPDATE tenant_link_categories SET click_tag_name = NULL WHERE tenant_id = $1 AND slug = $2",
            )
            .bind(tenant_id)
            .bind(&slug)
            .execute(&s.db)
            .await?;
        } else {
            let name = crate::security::tag_name::normalize_or_validation(raw)?;
            let id = ensure_named_tag(&s, tenant_id, &name).await?;
            sqlx::query(
                "UPDATE tenant_link_categories SET click_tag_name = $1 WHERE tenant_id = $2 AND slug = $3",
            )
            .bind(&name)
            .bind(tenant_id)
            .bind(&slug)
            .execute(&s.db)
            .await?;
            click_tag_id = Some(id);
        }
    }
    let mut completion_tag_id: Option<Uuid> = None;
    if let Some(raw) = r.completion_tag_name.as_deref() {
        if raw.trim().is_empty() {
            sqlx::query(
                "UPDATE tenant_link_categories SET completion_tag_name = NULL, completion_after_clicks = 0 \
                  WHERE tenant_id = $1 AND slug = $2",
            )
            .bind(tenant_id)
            .bind(&slug)
            .execute(&s.db)
            .await?;
        } else {
            let name = crate::security::tag_name::normalize_or_validation(raw)?;
            let id = ensure_named_tag(&s, tenant_id, &name).await?;
            sqlx::query(
                "UPDATE tenant_link_categories SET completion_tag_name = $1 WHERE tenant_id = $2 AND slug = $3",
            )
            .bind(&name)
            .bind(tenant_id)
            .bind(&slug)
            .execute(&s.db)
            .await?;
            completion_tag_id = Some(id);
        }
    }
    if let Some(v) = r.completion_after_clicks {
        sqlx::query(
            "UPDATE tenant_link_categories SET completion_after_clicks = $1 WHERE tenant_id = $2 AND slug = $3",
        )
        .bind(v.clamp(0, 100))
        .bind(tenant_id)
        .bind(&slug)
        .execute(&s.db)
        .await?;
    }

    let row: CategoryRow = sqlx::query_as(
        "SELECT slug, label, click_tag_name, completion_tag_name, completion_after_clicks, \
                is_enabled, is_system, sort_order \
           FROM tenant_link_categories WHERE tenant_id = $1 AND slug = $2",
    )
    .bind(tenant_id)
    .bind(&slug)
    .fetch_one(&s.db)
    .await?;

    let mut category = row.to_json();
    if let Some(id) = click_tag_id {
        category["click_tag_id"] = json!(id);
    }
    if let Some(id) = completion_tag_id {
        category["completion_tag_id"] = json!(id);
    }
    Ok(Json(json!({"category": category})))
}

// ── POST /api/tracked-links/catalog — add a tenant's own custom link type ──────────────────────

#[derive(Debug, serde::Deserialize)]
pub struct CreateLinkCategoryRequest {
    pub label: String,
    #[serde(default)]
    pub click_tag_name: Option<String>,
    #[serde(default)]
    pub slug: Option<String>,
}

/// `label` normalised to a slug: lowercase, non-alphanumeric runs collapsed to `-`, capped to 40
/// characters. Reuses the tag dedupe key's collapsing rule — it is the same "one separator" shape.
fn slugify_label(label: &str) -> String {
    crate::security::tag_name::key(label)
        .chars()
        .take(40)
        .collect()
}

/// A workspace's own custom link type (migration 332, `is_system = false`). The slug defaults to
/// a normalised form of the label; an existing slug on this tenant is a 409, not a silent merge —
/// two different custom types should not collide under one slug.
pub async fn create_link_category(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateLinkCategoryRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let label = crate::security::tag_name::normalize_capped(&r.label, 120, "label")
        .map_err(AppError::Validation)?;
    let slug = match r.slug.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(raw) => normalize_category(raw),
        None => slugify_label(&label),
    };
    if slug.is_empty() {
        return Err(AppError::Validation(
            "Could not derive a link-type slug from that label — name it differently".into(),
        ));
    }

    crate::tracked_links::system_tags::ensure_for_tenant(&s.db, tenant_id).await?;
    let taken: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tenant_link_categories WHERE tenant_id = $1 AND slug = $2",
    )
    .bind(tenant_id)
    .bind(&slug)
    .fetch_optional(&s.db)
    .await?;
    if taken.is_some() {
        return Err(AppError::Duplicate(format!(
            "A link type with the slug '{slug}' already exists on this account."
        )));
    }

    let click_tag_id = match r
        .click_tag_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(raw) => Some(ensure_named_tag(&s, tenant_id, raw).await?),
        None => None,
    };
    let click_tag_name = match r.click_tag_name.as_deref().map(str::trim) {
        Some(v) if !v.is_empty() => Some(crate::security::tag_name::normalize_or_validation(v)?),
        _ => None,
    };

    let max_sort: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sort_order), 0) FROM tenant_link_categories WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_one(&s.db)
    .await?;

    sqlx::query(
        "INSERT INTO tenant_link_categories \
            (id, tenant_id, slug, label, click_tag_name, is_enabled, is_system, sort_order) \
         VALUES ($1, $2, $3, $4, $5, true, false, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(&slug)
    .bind(&label)
    .bind(&click_tag_name)
    .bind(max_sort + 10)
    .execute(&s.db)
    .await?;

    let row: CategoryRow = sqlx::query_as(
        "SELECT slug, label, click_tag_name, completion_tag_name, completion_after_clicks, \
                is_enabled, is_system, sort_order \
           FROM tenant_link_categories WHERE tenant_id = $1 AND slug = $2",
    )
    .bind(tenant_id)
    .bind(&slug)
    .fetch_one(&s.db)
    .await?;

    let mut category = row.to_json();
    if let Some(id) = click_tag_id {
        category["click_tag_id"] = json!(id);
    }
    Ok((StatusCode::CREATED, Json(json!({"category": category}))))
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
        // Real clicks only for the headline number; scanner clicks are reported separately so an
        // operator can see them without them inflating the count.
        let (click_count, bot_click_count, people_count, completed_count, last_click): (
            i64,
            i64,
            i64,
            i64,
            Option<DateTime<Utc>>,
        ) = sqlx::query_as(
            "SELECT COUNT(*) FILTER (WHERE is_bot = false)::bigint, \
                    COUNT(*) FILTER (WHERE is_bot = true)::bigint, \
                    COUNT(DISTINCT contact_id) FILTER (WHERE is_bot = false)::bigint, \
                    COUNT(DISTINCT contact_id) FILTER (WHERE completed_at IS NOT NULL)::bigint, \
                    MAX(clicked_at) FILTER (WHERE is_bot = false) \
               FROM link_clicks WHERE tracked_link_id=$1 AND tenant_id=$2",
        )
        .bind(link.id)
        .bind(tenant_id)
        .fetch_one(&s.db)
        .await
        .unwrap_or((0, 0, 0, 0, None));

        let tags: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(
            "SELECT t.id, t.name, t.color FROM tracked_link_tags lt
               JOIN tags t ON t.id = lt.tag_id
              WHERE lt.tracked_link_id = $1 ORDER BY t.name",
        )
        .bind(link.id)
        .fetch_all(&s.db)
        .await
        .unwrap_or_default();

        let automation_rule_name: Option<String> = match link.automation_rule_id {
            Some(rid) => sqlx::query_scalar(
                "SELECT name FROM automation_rules WHERE id = $1 AND tenant_id = $2",
            )
            .bind(rid)
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await
            .ok()
            .flatten(),
            None => None,
        };
        let completion_tag_name: Option<String> = match link.completion_tag_id {
            Some(tid) => {
                sqlx::query_scalar("SELECT name FROM tags WHERE id = $1 AND tenant_id = $2")
                    .bind(tid)
                    .bind(tenant_id)
                    .fetch_optional(&s.db)
                    .await
                    .ok()
                    .flatten()
            }
            None => None,
        };

        results.push(json!({
            "id": link.id,
            "tenant_id": link.tenant_id,
            "slug": link.slug,
            "target_url": link.target_url,
            "label": link.label,
            "link_kind": link.link_kind,
            "category": link.category,
            "automation_rule_id": link.automation_rule_id,
            "automation_rule_name": automation_rule_name,
            "completion_tag_id": link.completion_tag_id,
            "completion_tag_name": completion_tag_name,
            "completion_after_clicks": link.completion_after_clicks,
            "bot_filter": link.bot_filter,
            "created_at": link.created_at,
            "click_count": click_count,
            "bot_click_count": bot_click_count,
            "people_count": people_count,
            "completed_count": completed_count,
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

// ── GET /api/tracked-links/:id/clicks — the people behind a click count ─────────────────────────

pub async fn list_link_clicks(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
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
    let rows: Vec<(Uuid, String, Option<String>, i64, Option<DateTime<Utc>>, bool)> =
        sqlx::query_as(
            "SELECT c.id, \
                    COALESCE(NULLIF(btrim(COALESCE(c.first_name,''::text) || ' ' || \
                                             COALESCE(c.last_name,''::text)), ''), c.email::text, 'Unnamed'), \
                    c.email, \
                    COUNT(*)::bigint, \
                    MAX(lc.clicked_at), \
                    COALESCE(bool_or(lc.completed_at IS NOT NULL), false) \
               FROM link_clicks lc \
               JOIN contacts c ON c.id = lc.contact_id AND c.tenant_id = lc.tenant_id \
              WHERE lc.tracked_link_id = $1 AND lc.tenant_id = $2 AND lc.is_bot = false \
              GROUP BY c.id, c.first_name, c.last_name, c.email \
              ORDER BY MAX(lc.clicked_at) DESC LIMIT 500",
        )
        .bind(id)
        .bind(tenant_id)
        .fetch_all(&s.db)
        .await?;
    let bot_clicks: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM link_clicks WHERE tracked_link_id=$1 AND tenant_id=$2 AND is_bot=true",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);

    Ok(Json(json!({
        "link_id": id,
        "bot_clicks": bot_clicks,
        "contacts": rows.iter().map(|(cid, name, email, clicks, last, completed)| json!({
            "contact_id": cid,
            "name": name,
            "email": email,
            "clicks": clicks,
            "last_clicked_at": last,
            "completed": completed,
        })).collect::<Vec<_>>()
    })))
}

// ── GET /api/tracked-links/contact/:contact_id/activity — the contact record's link panel ──────

pub async fn contact_link_activity(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!(
            "Contact {contact_id} not found"
        )));
    }
    let links: Vec<(
        Uuid,
        String,
        String,
        String,
        i64,
        Option<DateTime<Utc>>,
        bool,
    )> = sqlx::query_as(
        "SELECT tl.id, \
                COALESCE(NULLIF(tl.label, ''), tl.target_url), \
                tl.category, tl.target_url, \
                COUNT(*)::bigint, MAX(lc.clicked_at), \
                COALESCE(bool_or(lc.completed_at IS NOT NULL), false) \
           FROM link_clicks lc \
           JOIN tracked_links tl ON tl.id = lc.tracked_link_id AND tl.tenant_id = lc.tenant_id \
          WHERE lc.tenant_id = $1 AND lc.contact_id = $2 AND lc.is_bot = false \
          GROUP BY tl.id, tl.label, tl.category, tl.target_url \
          ORDER BY MAX(lc.clicked_at) DESC LIMIT 100",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(&s.db)
    .await?;

    let automations: Vec<(
        Uuid,
        String,
        String,
        DateTime<Utc>,
        Option<DateTime<Utc>>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT ae.rule_id, ar.name, ae.entered_via, ae.entered_at, ae.exited_at, \
                ae.exit_reason, \
                COALESCE(NULLIF(tl.label, ''), tl.target_url) \
           FROM automation_entries ae \
           JOIN automation_rules ar ON ar.id = ae.rule_id AND ar.tenant_id = ae.tenant_id \
           LEFT JOIN tracked_links tl ON tl.id = ae.source_tracked_link_id \
                AND tl.tenant_id = ae.tenant_id \
          WHERE ae.tenant_id = $1 AND ae.contact_id = $2 \
          ORDER BY ae.entered_at DESC LIMIT 100",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(&s.db)
    .await?;

    // THE ONE TIMELINE (kanban t_65f5eed1): click -> completion -> click tag replaced -> automation
    // entered (with its reason and its time), oldest first. The click row is never deleted by a
    // completion — `completed_at` is set on it — so the click stays here as history.
    let clicks: Vec<(
        Uuid,
        String,
        String,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT lc.id, COALESCE(NULLIF(tl.label, ''), tl.target_url), tl.category, \
                lc.clicked_at, lc.completed_at, lc.completion_source \
           FROM link_clicks lc \
           JOIN tracked_links tl ON tl.id = lc.tracked_link_id AND tl.tenant_id = lc.tenant_id \
          WHERE lc.tenant_id = $1 AND lc.contact_id = $2 AND lc.is_bot = false \
          ORDER BY lc.clicked_at DESC LIMIT 100",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(&s.db)
    .await?;

    let replaced: Vec<(DateTime<Utc>, String, Option<String>, Option<String>, Option<String>)> =
        sqlx::query_as(
            "SELECT created_at, title, payload->>'link', \
                    (SELECT string_agg(e->>'name', ', ') FROM jsonb_array_elements(payload->'removed') e), \
                    payload->'superseded_by'->>'name' \
               FROM events \
              WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = $2 \
                AND event_type = 'link_tag_superseded' \
              ORDER BY created_at DESC LIMIT 50",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_all(&s.db)
        .await?;

    let mut timeline: Vec<serde_json::Value> = Vec::new();
    for (id, label, category, clicked_at, completed_at, source) in &clicks {
        if let Some(at) = clicked_at {
            timeline.push(json!({
                "id": id,
                "kind": "click",
                "at": at.to_rfc3339(),
                "label": label,
                "category": category,
                "detail": format!("Link clicked ({category})"),
            }));
        }
        if let Some(done) = completed_at {
            let why = match source.as_deref() {
                Some("submission") => "Completion reported (submission)".to_string(),
                Some("threshold") => "Completion reached at the click threshold".to_string(),
                _ => "Completed".to_string(),
            };
            timeline.push(json!({
                "id": id,
                "kind": "completion",
                "at": done.to_rfc3339(),
                "label": label,
                "category": category,
                "detail": why,
            }));
        }
    }
    for (at, _title, link, removed_names, superseded) in &replaced {
        let gone = removed_names
            .clone()
            .unwrap_or_else(|| "the click tag".to_string());
        let now_tag = superseded
            .clone()
            .unwrap_or_else(|| "the completion tag".to_string());
        timeline.push(json!({
            "kind": "tag_replaced",
            "at": at.to_rfc3339(),
            "label": now_tag,
            "detail": format!(
                "{gone} removed — {now_tag} replaces it{}",
                link.as_deref()
                    .map(|l| format!(" ({l})"))
                    .unwrap_or_default()
            ),
            "removed": gone,
            "superseded_by": now_tag,
        }));
    }
    for (rule_id, name, via, entered_at, exited_at, exit_reason, link) in &automations {
        let reason = match via.as_str() {
            "link" => match link.as_deref() {
                Some(l) => format!("Link clicked ({l})"),
                None => "Link clicked".to_string(),
            },
            "action" => "Another automation".to_string(),
            "trigger" => "Trigger".to_string(),
            "preset_trigger" => "Preset trigger".to_string(),
            other => other.to_string(),
        };
        timeline.push(json!({
            "id": rule_id,
            "kind": "automation",
            "at": entered_at.to_rfc3339(),
            "label": name,
            "detail": reason,
            "exited_at": exited_at.map(|e| e.to_rfc3339()),
            "exit_reason": exit_reason,
        }));
    }
    timeline.sort_by(|a, b| {
        let at = |v: &serde_json::Value| {
            v.get("at")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string()
        };
        at(a).cmp(&at(b))
    });

    Ok(Json(json!({
        "contact_id": contact_id,
        "links_clicked": links.iter().map(|(lid, label, category, url, clicks, last, completed)| json!({
            "tracked_link_id": lid,
            "label": label,
            "category": category,
            "target_url": url,
            "clicks": clicks,
            "last_clicked_at": last,
            "completed": completed,
        })).collect::<Vec<_>>(),
        "automations": automations.iter().map(|(rule_id, name, via, entered_at, exited_at, exit_reason, link)| json!({
            "rule_id": rule_id,
            "name": name,
            "entered_via": via,
            "entered_at": entered_at,
            "exited_at": exited_at,
            "exit_reason": exit_reason,
            "link": link,
        })).collect::<Vec<_>>(),
        "timeline": timeline,
    })))
}

// ── PUT /api/tracked-links/:id — the per-link editor ─────────────────────────────────────────────

pub async fn update_tracked_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateTrackedLinkRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = tenant_of(&c)?;
    update_link_core(&s, tenant_id, id, r).await?;
    Ok(Json(json!({"message": "Saved", "id": id})))
}

/// The ONE per-link editor write (kanban t_8a0575be), shared with every other door that edits a
/// tracked link's behaviour — the IncentiveSwift campaign link box calls THIS, so a campaign link
/// and a hand-made link are the same row with the same rules (kanban t_e85434ec).
pub async fn update_link_core(
    s: &AppState,
    tenant_id: Uuid,
    id: Uuid,
    r: UpdateTrackedLinkRequest,
) -> Result<(), AppError> {
    let current_category: Option<String> =
        sqlx::query_scalar("SELECT category FROM tracked_links WHERE id=$1 AND tenant_id=$2")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await?;
    let Some(current_category) = current_category else {
        return Err(AppError::NotFound(format!("Tracked link {id} not found")));
    };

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
        .filter(|k| !k.is_empty())
        .map(|k| k.chars().take(40).collect::<String>());
    let category = match r
        .category
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(raw) => {
            let slug = normalize_category(raw);
            load_category(&s, tenant_id, &slug).await?;
            Some(slug)
        }
        None => None,
    };
    let resolved_category = category.as_deref().unwrap_or(&current_category);

    // §3: the same tag_ids / tag_names / interest-<topic> merge as create — a full replace of the
    // link's tag set when ANY of the three is present, otherwise `None` (leave unchanged).
    let topic_tag_name = if resolved_category == "preference" {
        r.topic.as_deref().and_then(preference_tag_name)
    } else {
        None
    };
    let has_tag_names = r.tag_names.as_ref().is_some_and(|v| !v.is_empty());
    let tags = if r.tag_ids.is_some() || has_tag_names || topic_tag_name.is_some() {
        let mut ids = valid_tags(&s, tenant_id, r.tag_ids.as_deref().unwrap_or(&[])).await?;
        let mut seen: std::collections::HashSet<Uuid> = ids.iter().copied().collect();
        if let Some(names) = r.tag_names.as_deref() {
            for raw in names {
                let tid = ensure_named_tag(&s, tenant_id, raw).await?;
                if seen.insert(tid) {
                    ids.push(tid);
                }
            }
        }
        if let Some(name) = topic_tag_name {
            let tid = ensure_named_tag(&s, tenant_id, &name).await?;
            if seen.insert(tid) {
                ids.push(tid);
            }
        }
        Some(ids)
    } else {
        None
    };
    let completion_req = completion_choice(r.completion_tag_id.as_deref())?;
    let completion_choice = match completion_req {
        None | Some(Choice::Leave) => Choice::Leave,
        Some(Choice::Clear) => Choice::Clear,
        Some(Choice::Set(tid)) => Choice::Set(validate_one_tag(&s, tenant_id, tid).await?),
    };
    let automation = match r.automation_rule_id.as_deref() {
        None => Choice::Leave,
        Some(v) if is_clear_choice(v) => Choice::Clear,
        Some(v) => Choice::Set(resolve_rule_choice(&s, tenant_id, v).await?),
    };
    let completion_after = r.completion_after_clicks.map(|v| v.clamp(0, 100));

    let mut tx = s.db.begin().await?;
    sqlx::query(
        "UPDATE tracked_links SET \
            target_url = COALESCE($1, target_url), \
            target_hash = COALESCE($2, target_hash), \
            label = COALESCE($3, label), \
            link_kind = COALESCE($4, link_kind), \
            category = COALESCE($5, category), \
            completion_after_clicks = COALESCE($6, completion_after_clicks), \
            bot_filter = COALESCE($7, bot_filter) \
          WHERE id = $8 AND tenant_id = $9",
    )
    .bind(&destination)
    .bind(destination.as_deref().map(hash_url))
    .bind(&label)
    .bind(&kind)
    .bind(&category)
    .bind(completion_after)
    .bind(r.bot_filter)
    .bind(id)
    .bind(tenant_id)
    .execute(&mut *tx)
    .await?;

    match automation {
        Choice::Leave => {}
        Choice::Clear => {
            sqlx::query(
                "UPDATE tracked_links SET automation_rule_id = NULL WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tenant_id)
            .execute(&mut *tx)
            .await?;
        }
        Choice::Set(rid) => {
            sqlx::query(
                "UPDATE tracked_links SET automation_rule_id = $1 WHERE id = $2 AND tenant_id = $3",
            )
            .bind(rid)
            .bind(id)
            .bind(tenant_id)
            .execute(&mut *tx)
            .await?;
        }
    }
    match completion_choice {
        Choice::Leave => {}
        Choice::Clear => {
            sqlx::query(
                "UPDATE tracked_links SET completion_tag_id = NULL, completion_after_clicks = 0 \
                  WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tenant_id)
            .execute(&mut *tx)
            .await?;
        }
        Choice::Set(tag_id) => {
            sqlx::query(
                "UPDATE tracked_links SET completion_tag_id = $1 WHERE id = $2 AND tenant_id = $3",
            )
            .bind(tag_id)
            .bind(id)
            .bind(tenant_id)
            .execute(&mut *tx)
            .await?;
        }
    }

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

    Ok(())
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
            let day = chrono::Utc::now().format("%Y-%m-%d").to_string();
            let dedupe = format!("click:{}:{}:{}", contact_id, link.id, day);
            crate::tenant_context::spawn_scoped(async move {
                if let Err(e) = crate::scoring::engine::calculate_score_event(
                    &score_db,
                    score_tenant,
                    contact_id,
                    crate::scoring::engine::ScoreEvent {
                        event_type: "link_clicked",
                        reason: None,
                        dedupe: Some(dedupe),
                    },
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

// ── GET /t/:token — the signed, per-recipient redirect (fast path) ───────────────────────────────

fn ua_string(headers: &HeaderMap) -> String {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .chars()
        .take(512)
        .collect()
}

fn ua_hash_from(ua: &str, tenant_id: Uuid) -> String {
    let mut h = Sha256::new();
    h.update(tenant_id.as_bytes());
    h.update(ua.as_bytes());
    format!("{:x}", h.finalize())
}

/// Known bots, link-scanners, prefetchers and command-line clients. A click from one of these is
/// LOGGED as a filtered click and never tags a contact, starts an automation or scores a lead
/// (kanban t_30de16b1). An empty user agent (raw curl / headless probe) counts as a scanner.
fn is_scanner_ua(ua: &str) -> bool {
    let u = ua.trim().to_ascii_lowercase();
    if u.is_empty() {
        return true;
    }
    const NEEDLES: &[&str] = &[
        "bot",
        "crawler",
        "spider",
        "slurp",
        "curl/",
        "wget",
        "python-requests",
        "python-urllib",
        "go-http-client",
        "httpclient",
        "headless",
        "phantomjs",
        "puppeteer",
        "playwright",
        "lighthouse",
        "ahrefs",
        "semrush",
        "mj12",
        "barracuda",
        "proofpoint",
        "mimecast",
        "safelinks",
        "urlscan",
        "virustotal",
        "google-inspectiontool",
        "facebookexternalhit",
        "slackbot",
        "telegrambot",
        "discordbot",
        "skypeuripreview",
        "whatsapp",
        "bingpreview",
        "googleimageproxy",
    ];
    NEEDLES.iter().any(|n| u.contains(n))
}

/// Apply the completion tag (idempotent) and fan out only when it was NEWLY assigned.
/// The completion SCORE (+15 "Campaign completed") rides the same "newly assigned" edge, keyed
/// `complete:<contact>:<link>`, so it fires ONCE per completed link however many ways the
/// completion is signalled (thank-you redirect, click threshold, a second submission).
///
/// ONE TAG LANDS, THE OTHER GOES (kanban t_65f5eed1). The completion rule owns one idea — "they
/// clicked" becomes "they finished" — so in the SAME transaction that the completion tag lands, the
/// link's OWN click tag is removed from the contact. Only the click tag THIS completion supersedes:
///   * the candidates are the link's own click set (the token's snapshot merged with the tags the
///     link applies today), never a tag another category or link put on the contact;
///   * a candidate that another tracked link this contact really clicked ALSO grants is kept — that
///     grant was not this completion's to take away;
///   * the completion tag itself is never removed, and a link with no click tag removes nothing;
///   * the removal is recorded on the contact's timeline as a `link_tag_superseded` event (what
///     went, what replaced it, which link and which completion signal); the click row stays in
///     `link_clicks` as history — completion only sets `completed_at` on it.
async fn apply_completion_tag(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    tag_id: Uuid,
    tracked_link_id: Uuid,
    click_tags: &[Uuid],
    completion_source: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    let mut tx = db.begin().await?;
    let row: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id, assigned_by) \
         SELECT gen_random_uuid(), t.id, 'contact', $1, $2, NULL \
           FROM tags t WHERE t.id = $3 AND t.tenant_id = $2 \
         ON CONFLICT DO NOTHING RETURNING tag_id",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .bind(tag_id)
    .fetch_optional(&mut *tx)
    .await?;

    // The click tags this completion supersedes — the link's own click set only.
    let mut candidates: Vec<Uuid> = click_tags.to_vec();
    let own_now: Vec<Uuid> = sqlx::query_scalar(
        "SELECT tag_id FROM tracked_link_tags WHERE tracked_link_id = $1 AND tenant_id = $2",
    )
    .bind(tracked_link_id)
    .bind(tenant_id)
    .fetch_all(&mut *tx)
    .await?;
    for t in own_now {
        if !candidates.contains(&t) {
            candidates.push(t);
        }
    }
    candidates.sort();
    candidates.dedup();
    candidates.retain(|t| *t != tag_id);

    let mut removed: Vec<(Uuid, String)> = Vec::new();
    for cand in candidates {
        // Did ANOTHER tracked link this contact really clicked also grant this same tag on click?
        // Then the tag was not this completion's to take away.
        let other_grant: bool = sqlx::query_scalar(
            "SELECT EXISTS( \
                SELECT 1 FROM tracked_link_tags lt \
                  JOIN link_clicks lc ON lc.tracked_link_id = lt.tracked_link_id \
                   AND lc.tenant_id = lt.tenant_id \
                 WHERE lt.tenant_id = $1 AND lt.tag_id = $2 AND lt.tracked_link_id <> $4 \
                   AND lc.contact_id = $3 AND lc.is_bot = false)",
        )
        .bind(tenant_id)
        .bind(cand)
        .bind(contact_id)
        .bind(tracked_link_id)
        .fetch_one(&mut *tx)
        .await?;
        if other_grant {
            continue;
        }
        let gone: Option<String> = sqlx::query_scalar(
            "DELETE FROM tag_assignments ta \
              USING tags t \
              WHERE ta.tag_id = t.id AND ta.tenant_id = $1 AND ta.entity_type = 'contact' \
                AND ta.entity_id = $2 AND ta.tag_id = $3 \
             RETURNING t.name",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .bind(cand)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(name) = gone {
            removed.push((cand, name));
        }
    }

    if !removed.is_empty() {
        let done_name: String =
            sqlx::query_scalar("SELECT name FROM tags WHERE id = $1 AND tenant_id = $2")
                .bind(tag_id)
                .bind(tenant_id)
                .fetch_optional(&mut *tx)
                .await?
                .unwrap_or_else(|| "completion tag".to_string());
        let link_label: String = sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(label, ''), target_url) FROM tracked_links \
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(tracked_link_id)
        .bind(tenant_id)
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or_else(|| "tracked link".to_string());
        let gone_names = removed
            .iter()
            .map(|(_, n)| n.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let title: String =
            format!("Completion replaced the click tag: {gone_names} → {done_name}")
                .chars()
                .take(255)
                .collect();
        let payload = json!({
            "tracked_link_id": tracked_link_id,
            "link": link_label,
            "removed": removed
                .iter()
                .map(|(id, name)| json!({ "id": id, "name": name }))
                .collect::<Vec<_>>(),
            "superseded_by": { "id": tag_id, "name": done_name },
            "completion_source": completion_source,
        });
        sqlx::query(
            "INSERT INTO events (id, tenant_id, title, source, event_type, entity_type, \
                                 entity_id, contact_id, payload, created_at) \
             VALUES (gen_random_uuid(), $1, $2, 'tracked_links', 'link_tag_superseded', \
                     'contact', $3, $3, $4, now())",
        )
        .bind(tenant_id)
        .bind(&title)
        .bind(contact_id)
        .bind(&payload)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    if let Some(tid) = row {
        crate::automation::engine::fire_tag_trigger(
            db, tenant_id, "contact", contact_id, tid, "TagAdded",
        )
        .await;
        let dedupe = format!("complete:{}:{}", contact_id, tracked_link_id);
        if let Err(e) = crate::scoring::engine::calculate_score_event(
            db,
            tenant_id,
            contact_id,
            crate::scoring::engine::ScoreEvent {
                event_type: "campaign_completed",
                reason: None,
                dedupe: Some(dedupe),
            },
        )
        .await
        {
            tracing::warn!(error = %e, "a completed campaign could not update the contact's score");
        }
    }
    Ok(row)
}

/// The click as a TOUCH (kanban t_5595cd40): which campaign, automation and step the message
/// belonged to, and the UTM values the destination itself carried. Read once, at the click, and
/// stored ON the row, so a sale credited to it can name all three without re-deriving anything.
struct TouchCtx {
    campaign_id: Option<Uuid>,
    campaign_name: Option<String>,
    automation_rule_id: Option<Uuid>,
    automation_name: Option<String>,
    step_index: Option<i32>,
    step_label: Option<String>,
    utm_source: Option<String>,
    utm_medium: Option<String>,
    utm_campaign: Option<String>,
    utm_term: Option<String>,
    utm_content: Option<String>,
}

async fn touch_context(db: &PgPool, tenant_id: Uuid, msg_id: Uuid, destination: &str) -> TouchCtx {
    let mut ctx = TouchCtx {
        campaign_id: None,
        campaign_name: None,
        automation_rule_id: None,
        automation_name: None,
        step_index: None,
        step_label: None,
        utm_source: None,
        utm_medium: None,
        utm_campaign: None,
        utm_term: None,
        utm_content: None,
    };
    // The UTM values the destination itself carries (a campaign URL written with utm_* parameters).
    if let Ok(u) = url::Url::parse(destination) {
        for (k, v) in u.query_pairs() {
            let v = v.trim().to_string();
            if v.is_empty() {
                continue;
            }
            match k.to_ascii_lowercase().as_str() {
                "utm_source" => ctx.utm_source = Some(v),
                "utm_medium" => ctx.utm_medium = Some(v),
                "utm_campaign" => ctx.utm_campaign = Some(v),
                "utm_term" => ctx.utm_term = Some(v),
                "utm_content" => ctx.utm_content = Some(v),
                _ => {}
            }
        }
    }
    // Which campaign / automation the message belonged to. Campaign steps are 1-based
    // (email_campaign_steps.step_order); automation preset steps are 0-based (step_index) and are
    // stored 1-based here so one "Step N" means the same thing on every touch.
    let row: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT template_data->>'campaign_id', template_data->>'campaign_name', template_data->>'step_order',
                template_data->>'automation_rule_id', template_data->>'automation_name', template_data->>'step_index'
           FROM outbound_messages WHERE id = $1 AND tenant_id = $2",
    )
    .bind(msg_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if let Some((camp_id, camp_name, step_order, auto_id, auto_name, step_index)) = row {
        ctx.campaign_id = camp_id.and_then(|s| Uuid::parse_str(&s).ok());
        ctx.campaign_name = camp_name.filter(|s| !s.trim().is_empty());
        ctx.automation_rule_id = auto_id.and_then(|s| Uuid::parse_str(&s).ok());
        ctx.automation_name = auto_name.filter(|s| !s.trim().is_empty());
        if let Some(n) = step_order.and_then(|s| s.trim().parse::<i32>().ok()) {
            ctx.step_index = Some(n);
            ctx.step_label = Some(format!("Step {n}"));
        } else if let Some(n) = step_index.and_then(|s| s.trim().parse::<i32>().ok()) {
            ctx.step_index = Some(n + 1);
            ctx.step_label = Some(format!("Step {}", n + 1));
        }
    }
    ctx
}

/// Background click processing — runs AFTER the 302 has been sent, in the token's tenant scope.
async fn process_click(db: PgPool, p: LinkPayload, ua: String, ua_h: String) {
    // 1. Bot / scanner filter. Filtered clicks are recorded (so the guard is visible) and stop here.
    let scanner = is_scanner_ua(&ua);
    let mut is_bot = p.f && scanner;
    let mut reason: Option<&'static str> = if is_bot {
        Some(if ua.trim().is_empty() {
            "missing_user_agent"
        } else {
            "scanner_user_agent"
        })
    } else {
        None
    };
    if p.f && !is_bot {
        // A scanner opens many links within seconds. Three distinct links in 15 seconds means the
        // email was crawled — treat THIS click as a scanner click, not a decision.
        let recent: i64 = sqlx::query_scalar(
            "SELECT COUNT(DISTINCT tracked_link_id) FROM link_clicks \
              WHERE tenant_id = $1 AND contact_id = $2 AND outbound_message_id = $3 \
                AND is_bot = false AND clicked_at > now() - interval '15 seconds' \
                AND tracked_link_id <> $4",
        )
        .bind(p.t)
        .bind(p.c)
        .bind(p.m)
        .bind(p.l)
        .fetch_one(&db)
        .await
        .unwrap_or(0);
        if recent >= 2 {
            is_bot = true;
            reason = Some("link_burst");
        }
    }

    let click_id = Uuid::new_v4();
    let touch = touch_context(&db, p.t, p.m, &p.d).await;
    let ins = sqlx::query(
        "INSERT INTO link_clicks \
            (id, tracked_link_id, contact_id, tenant_id, clicked_at, outbound_message_id, \
             user_agent_hash, destination, token_id, is_bot, filtered_reason, \
             campaign_id, campaign_name, automation_rule_id, automation_name, step_index, step_label, \
             utm_source, utm_medium, utm_campaign, utm_term, utm_content) \
         VALUES ($1, $2, $3, $4, now(), $5, $6, $7, $8, $9, $10, \
                 $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21)",
    )
    .bind(click_id)
    .bind(p.l)
    .bind(p.c)
    .bind(p.t)
    .bind(p.m)
    .bind(&ua_h)
    .bind(&p.d)
    .bind(p.k)
    .bind(is_bot)
    .bind(reason)
    .bind(touch.campaign_id)
    .bind(touch.campaign_name.as_deref())
    .bind(touch.automation_rule_id)
    .bind(touch.automation_name.as_deref())
    .bind(touch.step_index)
    .bind(touch.step_label.as_deref())
    .bind(touch.utm_source.as_deref())
    .bind(touch.utm_medium.as_deref())
    .bind(touch.utm_campaign.as_deref())
    .bind(touch.utm_term.as_deref())
    .bind(touch.utm_content.as_deref())
    .execute(&db)
    .await;
    if let Err(e) = ins {
        tracing::warn!(error = %e, link = %p.l, "tracked click could not be recorded");
        return;
    }
    if is_bot {
        tracing::info!(tenant = %p.t, link = %p.l, reason = ?reason,
            "tracked click filtered as a bot/scanner (no tag, no automation)");
        return;
    }

    // 2. Apply the click tags; fan out TagAdded (automations, campaigns) for NEW assignments only.
    //    A click that arrives AFTER this link already completed must not put the click tag back
    //    (kanban t_65f5eed1): the completion superseded it — one tag lands, the other goes — so
    //    the two can never coexist, in either order. Only THIS link's own click tags are held
    //    back; another link's or another category's tags are untouched.
    let mut click_tags: Vec<Uuid> = p.g.clone();
    if let Some(z) = p.z {
        let already_done: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tag_assignments \
              WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = $2 AND tag_id = $3)",
        )
        .bind(p.t)
        .bind(p.c)
        .bind(z)
        .fetch_one(&db)
        .await
        .unwrap_or(false);
        if already_done {
            click_tags.clear();
        }
    }
    let mut applied: Vec<Uuid> = Vec::new();
    if !click_tags.is_empty() {
        match sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id, assigned_by) \
             SELECT gen_random_uuid(), t.id, 'contact', $1, $2, NULL \
               FROM tags t WHERE t.id = ANY($3) AND t.tenant_id = $2 \
             ON CONFLICT DO NOTHING RETURNING tag_id",
        )
        .bind(p.c)
        .bind(p.t)
        .bind(&click_tags)
        .fetch_all(&db)
        .await
        {
            Ok(rows) => applied = rows,
            Err(e) => {
                tracing::warn!(error = %e, link = %p.l, "click tags could not be applied")
            }
        }
    }
    for tag_id in &applied {
        crate::automation::engine::fire_tag_trigger(&db, p.t, "contact", p.c, *tag_id, "TagAdded")
            .await;
    }

    // 3. Clicked vs completed: the completion tag is NOT applied on an ordinary click. It lands on a
    //    completion signal, or — when the link carries a threshold of 2+ — once this contact has
    //    really clicked the survey link that many times.
    if let Some(z) = p.z {
        if p.q >= 2 {
            let already: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM link_clicks \
                  WHERE tenant_id = $1 AND tracked_link_id = $2 AND contact_id = $3 \
                    AND completed_at IS NOT NULL)",
            )
            .bind(p.t)
            .bind(p.l)
            .bind(p.c)
            .fetch_one(&db)
            .await
            .unwrap_or(false);
            if !already {
                let cnt: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM link_clicks \
                      WHERE tenant_id = $1 AND tracked_link_id = $2 AND contact_id = $3 \
                        AND is_bot = false",
                )
                .bind(p.t)
                .bind(p.l)
                .bind(p.c)
                .fetch_one(&db)
                .await
                .unwrap_or(0);
                if cnt >= p.q as i64 {
                    let marked = sqlx::query(
                        "UPDATE link_clicks SET completed_at = now(), completion_source = 'threshold' \
                          WHERE id = $1 AND completed_at IS NULL",
                    )
                    .bind(click_id)
                    .execute(&db)
                    .await
                    .map(|r| r.rows_affected())
                    .unwrap_or(0);
                    if marked > 0 {
                        if let Err(e) =
                            apply_completion_tag(&db, p.t, p.c, z, p.l, &p.g, "threshold").await
                        {
                            tracing::warn!(error = %e, "completion tag could not be applied at threshold");
                        }
                    }
                }
            }
        }
    }

    // 4. The link's own automation (optional), then any LinkClicked automation rules. Both go through
    //    the automation_entries re-entry ledger, so a click cannot spin a loop.
    if let Some(rule_id) = p.a {
        if let Err(e) =
            crate::automation::engine::start_automation(&db, p.t, rule_id, p.c, Some(p.l), "link")
                .await
        {
            tracing::warn!(rule = %rule_id, error = %e, "a link's own automation failed to start");
        }
    }
    crate::automation::engine::fire_link_clicked_trigger(&db, p.t, p.c, p.l, &p.cat).await;
    // THE CANVAS HEARS THE CLICK (Card 22, INSTALL.md step 5): the link's id and destination.
    crate::canvas_host::fire_link_clicked(p.t, p.c, p.l, Some(p.d.clone())).await;

    // 5. Lead score and dynamic lists keep their existing consumers.
    //    ONE score per click per contact per link per day (the dedupe key), and the event is the
    //    link's own category: survey/quiz → survey_click, pricing → pricing_click, else link_clicked.
    //    Bot/scanner clicks already returned above, so they never reach this line.
    let click_event = crate::scoring::models::click_event_for_category(&p.cat);
    let day = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let dedupe = format!("click:{}:{}:{}", p.c, p.l, day);
    if let Err(e) = crate::scoring::engine::calculate_score_event(
        &db,
        p.t,
        p.c,
        crate::scoring::engine::ScoreEvent {
            event_type: click_event,
            reason: None,
            dedupe: Some(dedupe),
        },
    )
    .await
    {
        tracing::warn!(error = %e, "a tracked-link click could not update the contact's score");
    }
    crate::lists::evaluator::refresh_dynamic_lists(&db, p.t).await;
}

/// A browser click on a link from a real message.
///
/// The 302 is answered IMMEDIATELY from the verified signed payload; the click row, tag fan-out,
/// completion threshold and automation triggers are queued on a background task in the token's own
/// tenant scope (kanban t_30de16b1: open the page fast, tag in the background). A tracking failure
/// never traps the visitor on an error page.
pub async fn redirect_signed(
    State(s): State<AppState>,
    Path(raw_token): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = Utc::now().timestamp();
    let Some(payload) = token::verify(&s.config.jwt_secret, &raw_token, now) else {
        return (StatusCode::NOT_FOUND, "This link is no longer valid.").into_response();
    };
    let destination = payload.d.clone();
    // CARD 19 — PREFILL FROM A BOOKING LINK (kanban t_506b5608): a click on a "Booking" link
    // identifies the recipient to the booking page with an opaque signed reference — never a name,
    // email or id in the address. The page trades it for just those two fields at
    // `/api/public/booking/ref/:ref`.
    let destination = if payload.cat == "booking" {
        let rf = crate::booking::service::sign_booking_ref_with(
            &s.config.jwt_secret,
            payload.t,
            payload.c,
        );
        if rf.is_empty() {
            destination
        } else if destination.contains('#') {
            let (before, frag) = destination.split_once('#').unwrap_or((&destination, ""));
            let sep = if before.contains('?') { '&' } else { '?' };
            format!("{before}{sep}ref={rf}#{frag}")
        } else if destination.contains('?') {
            format!("{destination}&ref={rf}")
        } else {
            format!("{destination}?ref={rf}")
        }
    } else {
        destination
    };
    let ua = ua_string(&headers);
    let ua_h = ua_hash_from(&ua, payload.t);
    let db = s.db.clone();
    let tenant = payload.t;
    tokio::spawn(crate::tenant_context::scope(Some(tenant), async move {
        process_click(db, payload, ua, ua_h).await;
    }));

    if let Ok(uri) = destination.parse::<Uri>() {
        // 302 Found: a real navigation, and the destination is never cached.
        (StatusCode::FOUND, [(header::LOCATION, uri.to_string())]).into_response()
    } else {
        (StatusCode::NOT_FOUND, "This link's destination is invalid.").into_response()
    }
}

// ── /t/:token/complete — the completion signal (clicked vs completed) ────────────────────────────

async fn record_completion(db: &PgPool, p: &LinkPayload, tag_id: Uuid) -> bool {
    let _ = sqlx::query(
        "UPDATE link_clicks SET completed_at = now(), completion_source = 'submission' \
          WHERE id = (SELECT id FROM link_clicks \
                       WHERE tenant_id = $1 AND tracked_link_id = $2 AND contact_id = $3 \
                         AND is_bot = false ORDER BY clicked_at DESC LIMIT 1) \
            AND completed_at IS NULL",
    )
    .bind(p.t)
    .bind(p.l)
    .bind(p.c)
    .execute(db)
    .await;
    let applied = match apply_completion_tag(db, p.t, p.c, tag_id, p.l, &p.g, "submission").await {
        Ok(v) => v.is_some(),
        Err(e) => {
            tracing::warn!(error = %e, link = %p.l, "completion tag could not be applied");
            false
        }
    };
    if applied {
        crate::lists::evaluator::refresh_dynamic_lists(db, p.t).await;
    }
    applied
}

/// GET /t/:token/complete — a survey tool's thank-you redirect (or the customer's own completion
/// URL). Records the completion for this recipient, then forwards to the destination.
pub async fn redirect_signed_complete(
    State(s): State<AppState>,
    Path(raw_token): Path<String>,
) -> Response {
    let now = Utc::now().timestamp();
    let Some(payload) = token::verify(&s.config.jwt_secret, &raw_token, now) else {
        return (StatusCode::NOT_FOUND, "This link is no longer valid.").into_response();
    };
    if let Some(tag_id) = payload.z {
        let db = s.db.clone();
        let p = payload.clone();
        let _ = crate::tenant_context::scope(Some(p.t), async move {
            record_completion(&db, &p, tag_id).await;
        })
        .await;
    }
    match payload.d.parse::<Uri>() {
        Ok(uri) => (StatusCode::FOUND, [(header::LOCATION, uri.to_string())]).into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "This link's destination is invalid.").into_response(),
    }
}

/// POST /t/:token/complete — the same signal for a survey platform that calls a webhook-style URL.
pub async fn post_signed_complete(
    State(s): State<AppState>,
    Path(raw_token): Path<String>,
) -> Response {
    let now = Utc::now().timestamp();
    let Some(payload) = token::verify(&s.config.jwt_secret, &raw_token, now) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "invalid token"})),
        )
            .into_response();
    };
    let Some(tag_id) = payload.z else {
        return (
            StatusCode::OK,
            Json(json!({"recorded": false, "reason": "this link has no completion tag"})),
        )
            .into_response();
    };
    let db = s.db.clone();
    let p = payload.clone();
    let recorded = crate::tenant_context::scope(Some(p.t), async move {
        record_completion(&db, &p, tag_id).await
    })
    .await;
    (StatusCode::OK, Json(json!({"recorded": recorded}))).into_response()
}
