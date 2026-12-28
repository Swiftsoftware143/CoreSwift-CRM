use super::models::*;
use crate::audit;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

pub async fn list_categories(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(
        json!({"categories": sqlx::query_as::<_,TagCategory>("SELECT * FROM tag_categories WHERE tenant_id=$1 ORDER BY name").bind(t).fetch_all(&s.db).await?}),
    ))
}
pub async fn create_category(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateCategoryRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // A category name pasted out of a spreadsheet, an email or another CRM can carry an INVISIBLE
    // NUL byte, which Postgres cannot store in a text column: the write used to answer
    // `500 {"code":500,...,"message":"Database error"}` with nothing saved and no field named
    // (measured live 2026-11-26 on `POST /api/tags/categories`). The shared hygiene helper strips
    // the NUL, trims, refuses a blank name and any OTHER control character BY NAME, and caps the
    // value at the column's own width (`tag_categories.name` is varchar(100)) so an over-long name
    // cannot 500 either. Bind the value it returns, never the raw input.
    let name = crate::security::free_text::single_line(&r.name, "Category name", 100)?;
    let color = match r.color.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(crate::security::tag_name::color_or_validation(
                &crate::security::free_text::strip_nul(raw),
            )?)
        }
        _ => None,
    };
    let cat = sqlx::query_as::<_, TagCategory>(
        "INSERT INTO tag_categories(id,tenant_id,name,color,is_exclusive) VALUES($1,$2,$3,$4,$5) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(t)
    .bind(&name)
    .bind(&color)
    .bind(r.is_exclusive)
    .fetch_one(&s.db)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref d) = e {
            if d.constraint() == Some("idx_tag_categories_name_tenant") {
                return AppError::Duplicate(format!("Category '{}' exists", r.name));
            }
        }
        AppError::Database(e)
    })?;
    Ok((StatusCode::CREATED, Json(json!(cat))))
}
pub async fn update_category(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateCategoryRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // Same hygiene on the rename path: a NUL 500'd here too, a whitespace-only name would have been
    // stored verbatim, and an over-long name or colour reached a column that cannot hold it. A blank
    // supplied name means "leave it alone" (the COALESCE arm), matching the other rename doors.
    let name = crate::security::free_text::optional_line(r.name.as_deref(), "Category name", 100)?;
    let color = match r.color.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(crate::security::tag_name::color_or_validation(
                &crate::security::free_text::strip_nul(raw),
            )?)
        }
        _ => None,
    };
    Ok(Json(json!(sqlx::query_as::<_,TagCategory>("UPDATE tag_categories SET name=COALESCE($1,name), color=COALESCE($2,color), is_exclusive=COALESCE($5,is_exclusive) WHERE id=$3 AND tenant_id=$4 RETURNING *")
        .bind(&name).bind(&color).bind(id).bind(t).bind(r.is_exclusive).fetch_optional(&s.db).await.map_err(|e| {
            // 086 added idx_tag_categories_name_tenant, so renaming a category onto an existing
            // name in the same tenant is now a real violation on this path too.
            if let sqlx::Error::Database(ref d) = e {
                if d.constraint() == Some("idx_tag_categories_name_tenant") {
                    return AppError::Duplicate(format!("Category '{}' exists", r.name.clone().unwrap_or_default()));
                }
            }
            AppError::Database(e)
        })?.ok_or(AppError::NotFound(format!("Category {id} not found")))?)))
}
pub async fn delete_category(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    // The name, read before the row goes (see contacts::delete).
    let gone: Option<String> =
        sqlx::query_scalar("SELECT name FROM tag_categories WHERE id=$1 AND tenant_id=$2")
            .bind(id)
            .bind(t)
            .fetch_optional(&s.db)
            .await?;
    let r = sqlx::query("DELETE FROM tag_categories WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(t)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Category {id} not found")));
    }
    if let Some(name) = gone {
        audit::logger::log_event(
            &s.db,
            t,
            Some(uid),
            "tag_category.deleted",
            "tag_category",
            Some(id),
            Some(json!({"name": name})),
            None,
        )
        .await;
    }
    Ok(Json(json!({"message":"Deleted"})))
}

pub async fn list_tags(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let tags = sqlx::query_as::<_, Tag>(
        "SELECT * FROM tags WHERE tenant_id=$1 AND is_active=true ORDER BY name",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;

    // Fetch contact counts via tag_assignments, COUNTING ONLY ASSIGNMENTS WHOSE CONTACT STILL EXISTS.
    //
    // `tag_assignments.entity_id` is polymorphic (entity_type + entity_id) and therefore has no FK to
    // `contacts`, so deleting a contact left its assignment behind forever and this count reported the
    // leftovers as members: on 2026-11-26 "Quote Request" showed 90 members where 1 contact existed
    // (139 of 157 assignment rows pointed at a deleted contact — kanban t_7a54cc6a). The join is the
    // truth: an assignment that resolves to no contact is not a member.
    // The three count queries below used to swallow their error into an empty map (0 next to every
    // tag) with no log line; they now log and still fall back, so the tab keeps rendering
    // (t_5d7f823e — same silent class as the decode swallows).
    let contact_rows = sqlx::query("SELECT ta.tag_id, COUNT(*)::int8 FROM tag_assignments ta JOIN contacts c ON c.id=ta.entity_id AND c.tenant_id=ta.tenant_id WHERE ta.tenant_id=$1 AND ta.entity_type='contact' GROUP BY ta.tag_id")
        .bind(t).fetch_all(&s.db).await
        .map_err(|e| tracing::error!(tenant = %t, error = %e, "list_tags: contact-count query failed — contact counts render as 0"))
        .unwrap_or_default();

    // Fetch workflow counts: search JSONB trigger_config/action_config for tag_id references
    // Checks both 'tag_ids' array and 'tag_id' single value
    let workflow_rows = sqlx::query(
        "SELECT t.id, (SELECT COUNT(*)::int8 FROM automation_rules a WHERE a.tenant_id=$1 AND a.is_active=true AND (a.trigger_config->'tag_ids' ? t.id::text OR a.trigger_config->>'tag_id' = t.id::text OR a.action_config->'tag_ids' ? t.id::text OR a.action_config->>'tag_id' = t.id::text))::int8 FROM tags t WHERE t.tenant_id=$1 AND t.is_active=true"
    ).bind(t).fetch_all(&s.db).await
        .map_err(|e| tracing::error!(tenant = %t, error = %e, "list_tags: workflow-count query failed — workflow counts render as 0"))
        .unwrap_or_default();

    // Fetch integration counts: search JSONB config for tag_id references
    let integration_rows = sqlx::query(
        "SELECT t.id, (SELECT COUNT(*)::int8 FROM integrations i WHERE i.tenant_id=$1 AND i.is_active=true AND (i.config->'tag_ids' ? t.id::text))::int8 FROM tags t WHERE t.tenant_id=$1 AND t.is_active=true"
    ).bind(t).fetch_all(&s.db).await
        .map_err(|e| tracing::error!(tenant = %t, error = %e, "list_tags: integration-count query failed — integration counts render as 0"))
        .unwrap_or_default();

    // Build maps
    let mut contact_counts = std::collections::HashMap::new();
    for row in contact_rows {
        if let Ok(id) = row.try_get::<Uuid, _>(0) {
            let c: i64 = row.get(1);
            contact_counts.insert(id, c);
        }
    }
    let mut workflow_counts = std::collections::HashMap::new();
    for row in workflow_rows {
        if let Ok(id) = row.try_get::<Uuid, _>(0) {
            let c: i64 = row.get(1);
            workflow_counts.insert(id, c);
        }
    }
    let mut integration_counts = std::collections::HashMap::new();
    for row in integration_rows {
        if let Ok(id) = row.try_get::<Uuid, _>(0) {
            let c: i64 = row.get(1);
            integration_counts.insert(id, c);
        }
    }

    let result: Vec<TagWithCounts> = tags
        .into_iter()
        .map(|tag| TagWithCounts {
            id: tag.id,
            tenant_id: tag.tenant_id,
            category_id: tag.category_id,
            name: tag.name,
            color: tag.color,
            parent_id: tag.parent_id,
            is_active: tag.is_active,
            is_system: tag.is_system,
            created_at: tag.created_at,
            updated_at: tag.updated_at,
            contact_count: *contact_counts.get(&tag.id).unwrap_or(&0),
            workflow_count: *workflow_counts.get(&tag.id).unwrap_or(&0),
            integration_count: *integration_counts.get(&tag.id).unwrap_or(&0),
        })
        .collect();

    Ok(Json(json!(result)))
}
pub async fn create_tag(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateTagRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // `tags.name` is varchar(100) and `tags.color` varchar(7); neither was checked, so an over-long
    // value reached the INSERT and answered `500 Database error` — measured live 2026-10-17 on this
    // route (101-char name, 8-char colour). Refuse before the write and bind the trimmed value
    // (kanban t_4be4ae4c).
    let name = crate::security::tag_name::normalize_or_validation(&r.name)?;
    // `Churned` is an alias of `Dead` (kanban t_7da77ddf): a console that still offers the old word
    // must not mint a second lifecycle spelling.
    let name = crate::tags::canonical_name(&name);
    let color = match r.color.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(crate::security::tag_name::color_or_validation(raw)?)
        }
        _ => None,
    };
    // IDEMPOTENT BY NAME (David, 2026-12-08 — kanban t_21b29b36): a CEO building its workspace's
    // vocabulary over the API/MCP re-runs the same script, and a 409 for a tag that already exists
    // made that script unable to finish. A tag is identified by its name inside a workspace, so the
    // SECOND call answers the SAME row (200) instead of minting a duplicate or refusing. The unique
    // index still decides under a race: the conflict arm below re-reads and answers that row.
    if let Some(existing) = sqlx::query_as::<_, Tag>(
        "SELECT * FROM tags WHERE tenant_id=$1 AND lower(name)=lower($2) LIMIT 1",
    )
    .bind(t)
    .bind(&name)
    .fetch_optional(&s.db)
    .await?
    {
        return Ok((StatusCode::OK, Json(json!(existing))));
    }
    // NO SECOND NEAR-DUPLICATE: the exact lookup above misses "Takes Surveys" vs "takes_surveys"
    // vs "takes-surveys", which a type-ahead tag field and a link-type default can each mint
    // separately. Resolve by the shared normalisation key before falling through to the insert,
    // and answer the existing row instead of a near-duplicate.
    let key = crate::security::tag_name::key(&name);
    let tenant_tag_names: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM tags WHERE tenant_id=$1")
            .bind(t)
            .fetch_all(&s.db)
            .await?;
    if let Some((id, _)) = tenant_tag_names
        .into_iter()
        .find(|(_, n)| crate::security::tag_name::key(n) == key)
    {
        let existing = sqlx::query_as::<_, Tag>("SELECT * FROM tags WHERE id=$1")
            .bind(id)
            .fetch_one(&s.db)
            .await?;
        return Ok((StatusCode::OK, Json(json!(existing))));
    }
    let tag = sqlx::query_as::<_,Tag>("INSERT INTO tags(id,tenant_id,category_id,name,color,parent_id) VALUES($1,$2,$3,$4,$5,$6) RETURNING *")
        .bind(Uuid::new_v4()).bind(t).bind(r.category_id).bind(&name).bind(&color).bind(r.parent_id).fetch_one(&s.db).await.map_err(|e| {
            if let sqlx::Error::Database(ref d) = e { if d.constraint() == Some("idx_tags_name_tenant") { return AppError::Duplicate(format!("Tag '{}' exists", name)); } }
            AppError::Database(e)
        })?;
    Ok((StatusCode::CREATED, Json(json!(tag))))
}

/// What still points at a tag, by NAME, in the words an operator reads (kanban t_21b29b36).
///
/// A tag is not free to delete while something is wired to it: `email_campaign_triggers.tag_id` is
/// `ON DELETE CASCADE`, so a delete would silently unhook a sequence, and an automation rule names
/// its tag inside JSON — a delete would leave a rule that can never fire. The refusal names the
/// thing that references it, because "in use" without the name is a dead end for the caller.
async fn tag_references(
    db: &sqlx::PgPool,
    tenant: Uuid,
    tag_id: Uuid,
) -> Result<Vec<String>, AppError> {
    let tag_key = tag_id.to_string();
    let mut refs: Vec<String> = Vec::new();
    // Automation rules: the engine's own test for "this rule listens for this tag" (trigger_config
    // `tag_id`/`tag_ids`) plus the action side, which can also add or remove a tag by id.
    let rules = sqlx::query_scalar::<_, String>(
        "SELECT name FROM automation_rules
          WHERE tenant_id = $1
            AND (trigger_config->>'tag_id' = $2
                 OR COALESCE(trigger_config->'tag_ids', '[]'::jsonb) @> jsonb_build_array($2::text)
                 OR action_config->>'tag_id' = $2
                 OR COALESCE(action_config->'tag_ids', '[]'::jsonb) @> jsonb_build_array($2::text))
          ORDER BY name",
    )
    .bind(tenant)
    .bind(&tag_key)
    .fetch_all(db)
    .await?;
    for name in rules {
        refs.push(format!("automation rule \"{name}\""));
    }
    let sequences = sqlx::query_scalar::<_, String>(
        "SELECT c.name FROM email_campaign_triggers tr
           JOIN email_campaigns c ON c.id = tr.campaign_id
          WHERE tr.tag_id = $1 AND c.tenant_id = $2
          ORDER BY c.name",
    )
    .bind(tag_id)
    .bind(tenant)
    .fetch_all(db)
    .await?;
    for name in sequences {
        refs.push(format!("email sequence \"{name}\""));
    }
    // Stage automations and integration tag mappings are `ON DELETE CASCADE` too: a delete would
    // silently unhook a pipeline rule or a third-party mapping, so they are references like the rest.
    let stages: i64 =
        sqlx::query_scalar("SELECT count(*) FROM deal_stage_automations WHERE tag_id=$1")
            .bind(tag_id)
            .fetch_one(db)
            .await?;
    if stages > 0 {
        refs.push(format!("{stages} deal-stage automation(s)"));
    }
    let mappings: i64 = sqlx::query_scalar("SELECT count(*) FROM tag_mappings WHERE tag_id=$1")
        .bind(tag_id)
        .fetch_one(db)
        .await?;
    if mappings > 0 {
        refs.push(format!("{mappings} integration tag mapping(s)"));
    }
    Ok(refs)
}
pub async fn get_tag(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(json!(sqlx::query_as::<_, Tag>(
        "SELECT * FROM tags WHERE id=$1 AND tenant_id=$2"
    )
    .bind(id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound(format!("Tag {id} not found")))?)))
}
/// What hangs off one tag (kanban t_5d521221).
///
/// The Tags screen lists categories and badges, so "what happens when this tag lands?" used to
/// need two other screens: the Automations screen filtered by trigger and tag, then every campaign
/// opened to find the ones whose trigger names the tag. This route answers it in one read.
///
/// Scope is the CALLER'S tenant, on both halves: the tag itself is fetched with `tenant_id = $2`
/// (a foreign id is a 404, never a peek), the rules are filtered on `tenant_id`, and the sequences
/// join `email_campaigns` and test its `tenant_id` — the trigger row alone carries no tenant.
///
/// Which rules count is deliberately the engine's own test (see `automation::engine`): the
/// `TagAdded`/`TagRemoved` trigger types plus their dotted aliases, and a `trigger_config` that
/// names the tag as `tag_id` or inside `tag_ids`. A rule that the engine would NOT fire for this
/// tag is wrong to show here — this screen must not promise an automation that can never run.
pub async fn get_tag_attached(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let tag = sqlx::query_as::<_, Tag>("SELECT * FROM tags WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(t)
        .fetch_optional(&s.db)
        .await?
        .ok_or(AppError::NotFound(format!("Tag {id} not found")))?;

    // The tag id is compared as TEXT because `trigger_config` is JSON: the values the console and
    // the API wrote there are strings, and a cast on the column would defeat any index.
    let tag_key = id.to_string();
    let rules = sqlx::query_as::<_, TagAttachedRule>(
        "SELECT id, name, trigger_type, action_type, is_active, execution_count, last_executed_at
           FROM automation_rules
          WHERE tenant_id = $1
            AND trigger_type IN ('TagAdded','tag.assigned','TagRemoved','tag.unassigned')
            AND (trigger_config->>'tag_id' = $2
                 OR COALESCE(trigger_config->'tag_ids', '[]'::jsonb) @> jsonb_build_array($2::text))
          ORDER BY is_active DESC, name",
    )
    .bind(t)
    .bind(&tag_key)
    .fetch_all(&s.db)
    .await?;

    let sequences = sqlx::query_as::<_, TagAttachedSequence>(
        "SELECT c.id, c.name, c.status, (c.status = 'active') AS is_active, tr.trigger_type,
                (SELECT count(*) FROM email_campaign_enrollments e
                  WHERE e.campaign_id = c.id AND e.status = 'active') AS active_enrolments,
                (SELECT min(e.next_send_at) FROM email_campaign_enrollments e
                  WHERE e.campaign_id = c.id AND e.status = 'active'
                    AND e.next_send_at IS NOT NULL) AS next_send_at
           FROM email_campaign_triggers tr
           JOIN email_campaigns c ON c.id = tr.campaign_id
          WHERE tr.tag_id = $1 AND tr.trigger_type = 'tag_assigned' AND c.tenant_id = $2
          ORDER BY c.name",
    )
    .bind(id)
    .bind(t)
    .fetch_all(&s.db)
    .await?;

    Ok(Json(json!({
        "tag": tag,
        "rules": rules,
        "sequences": sequences,
    })))
}

pub async fn update_tag(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateTagRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    // Same guard on rename/recolour: an over-long value used to 500 here too, and a whitespace-only
    // name would have been stored verbatim (kanban t_4be4ae4c).
    let name = match r.name.as_deref() {
        Some(raw) => Some(crate::security::tag_name::normalize_or_validation(raw)?),
        None => None,
    };
    let color = match r.color.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(crate::security::tag_name::color_or_validation(raw)?)
        }
        _ => None,
    };
    let tag = sqlx::query_as::<_,Tag>("UPDATE tags SET name=COALESCE($1,name), category_id=COALESCE($2,category_id), color=COALESCE($3,color), parent_id=COALESCE($4,parent_id), is_active=COALESCE($5,is_active), updated_at=NOW() WHERE id=$6 AND tenant_id=$7 RETURNING *")
        .bind(&name).bind(r.category_id).bind(&color).bind(r.parent_id).bind(r.is_active).bind(id).bind(t).fetch_optional(&s.db).await?.ok_or(AppError::NotFound(format!("Tag {id} not found")))?;
    audit::logger::log_event(
        &s.db,
        t,
        Some(uid),
        "tag.updated",
        "tag",
        Some(id),
        Some(json!({"updated": true})),
        None,
    )
    .await;
    Ok(Json(json!(tag)))
}
pub async fn delete_tag(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    // Refuse while something is wired to this tag, naming it (kanban t_21b29b36). Before this the
    // delete cascaded `email_campaign_triggers` away and left automation rules pointing at nothing:
    // the caller was told "Deleted" and a sequence quietly stopped enrolling anyone.
    let refs = tag_references(&s.db, t, id).await?;
    if !refs.is_empty() {
        return Err(AppError::Conflict(format!(
            "this tag is still used by {}: remove it there first, then delete the tag",
            refs.join(", ")
        )));
    }
    // The name, read before the row goes (see contacts::delete).
    let gone: Option<String> =
        sqlx::query_scalar("SELECT name FROM tags WHERE id=$1 AND tenant_id=$2")
            .bind(id)
            .bind(t)
            .fetch_optional(&s.db)
            .await?;
    let r = sqlx::query("DELETE FROM tags WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(t)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Tag {id} not found")));
    }
    if let Some(name) = gone {
        audit::logger::log_event(
            &s.db,
            t,
            Some(uid),
            "tag.deleted",
            "tag",
            Some(id),
            Some(json!({"name": name})),
            None,
        )
        .await;
    }
    Ok(Json(json!({"message":"Deleted"})))
}

pub async fn assign_tag(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<AssignTagRequest>,
) -> ApiResult<impl IntoResponse> {
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let valid = ["contact", "company", "opportunity"];
    if !valid.contains(&r.entity_type.as_str()) {
        return Err(AppError::Validation("Invalid entity_type".into()));
    }
    let tag = sqlx::query_as::<_, Tag>("SELECT * FROM tags WHERE id=$1 AND tenant_id=$2")
        .bind(r.tag_id)
        .bind(t)
        .fetch_optional(&s.db)
        .await?
        .ok_or(AppError::NotFound(format!("Tag {} not found", r.tag_id)))?;
    // THE ENTITY MUST BELONG TO THIS WORKSPACE (kanban t_21b29b36). `entity_id` is polymorphic and
    // unfk'd, so without this read a key for workspace A could attach its tag to a contact id it
    // merely guessed in workspace B — the row would then surface in B's console. One scoped read per
    // entity type, refused as a 404 (a foreign id is indistinguishable from a missing one).
    let owned: Option<Uuid> = match r.entity_type.as_str() {
        "contact" => sqlx::query_scalar("SELECT id FROM contacts WHERE id=$1 AND tenant_id=$2"),
        "company" => sqlx::query_scalar("SELECT id FROM companies WHERE id=$1 AND tenant_id=$2"),
        _ => sqlx::query_scalar("SELECT id FROM opportunities WHERE id=$1 AND tenant_id=$2"),
    }
    .bind(r.entity_id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?;
    if owned.is_none() {
        return Err(AppError::NotFound(format!(
            "{} {} not found",
            r.entity_type, r.entity_id
        )));
    }
    // THE TEMPERATURE RULE (kanban t_6eb0d9fc): one temperature tag per record and the hottest
    // wins — assigning "warm" to a contact already marked "hot" is refused with a sentence instead
    // of a silent no-op (the database trigger from migration 309 skips the row). Applying a hotter
    // tag drops the cooler ones in the same write.
    if super::temperature::is_temperature(&tag.name) {
        let assigned =
            super::temperature::assigned_names(&s.db, t, &r.entity_type, r.entity_id).await?;
        if let Some(hotter) = super::temperature::hotter_present(&assigned, &tag.name) {
            return Err(super::temperature::cooler_refusal(
                &r.entity_type,
                hotter,
                &tag.name,
            ));
        }
    }
    // IDEMPOTENT (kanban t_21b29b36): assigning a tag twice is one assignment, and the caller is
    // answered the row that exists instead of a 409 it cannot act on.
    let insert = sqlx::query_as::<_,TagAssignment>("INSERT INTO tag_assignments(id,tag_id,entity_type,entity_id,tenant_id,assigned_by) VALUES($1,$2,$3,$4,$5,$6) RETURNING *")
        .bind(Uuid::new_v4()).bind(r.tag_id).bind(&r.entity_type).bind(r.entity_id).bind(t).bind(uid)
        .fetch_one(&s.db).await;
    let (a, created) = match insert {
        Ok(row) => (row, true),
        Err(sqlx::Error::Database(ref d))
            if d.constraint()
                == Some("tag_assignments_tag_id_entity_type_entity_id_tenant_id_key") =>
        {
            let existing = sqlx::query_as::<_, TagAssignment>(
                "SELECT * FROM tag_assignments WHERE tag_id=$1 AND entity_type=$2 AND entity_id=$3 AND tenant_id=$4",
            )
            .bind(r.tag_id)
            .bind(&r.entity_type)
            .bind(r.entity_id)
            .bind(t)
            .fetch_one(&s.db)
            .await?;
            (existing, false)
        }
        Err(e) => return Err(AppError::Database(e)),
    };
    if created {
        crate::automation::engine::fire_tag_trigger(
            &s.db,
            t,
            &r.entity_type,
            r.entity_id,
            r.tag_id,
            "TagAdded",
        )
        .await;
        Ok((StatusCode::CREATED, Json(json!(a))))
    } else {
        Ok((StatusCode::OK, Json(json!(a))))
    }
}
pub async fn unassign_tag(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let a = sqlx::query_as::<_, TagAssignment>(
        "SELECT * FROM tag_assignments WHERE id=$1 AND tenant_id=$2",
    )
    .bind(id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound(format!("Assignment {id} not found")))?;
    sqlx::query("DELETE FROM tag_assignments WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(t)
        .execute(&s.db)
        .await?;
    crate::automation::engine::fire_tag_trigger(
        &s.db,
        t,
        &a.entity_type,
        a.entity_id,
        a.tag_id,
        "TagRemoved",
    )
    .await;
    Ok(Json(json!({"message":"Unassigned"})))
}
pub async fn get_entity_tags(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((et, eid)): Path<(String, Uuid)>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let tags = sqlx::query_as::<_,Tag>("SELECT t.* FROM tags t JOIN tag_assignments ta ON t.id=ta.tag_id WHERE ta.entity_type=$1 AND ta.entity_id=$2 AND ta.tenant_id=$3 AND t.is_active=true")
        .bind(&et).bind(eid).bind(t).fetch_all(&s.db).await?;
    // `assignments` carries the tag_assignments ROW ID. DELETE /api/tags/assign/:id deletes an
    // assignment, not a tag, and a tag row cannot express that id (one tag can be assigned to
    // many entities). Without this the unassign route is unreachable from any UI: it was
    // registered and callerless (kanban t_4b6f1a5c). `tags` is unchanged for existing consumers.
    let assignments = sqlx::query_as::<_,TagAssignment>("SELECT * FROM tag_assignments WHERE entity_type=$1 AND entity_id=$2 AND tenant_id=$3 ORDER BY assigned_at DESC")
        .bind(&et).bind(eid).bind(t).fetch_all(&s.db).await?;
    Ok(Json(json!({"tags": tags, "assignments": assignments})))
}
