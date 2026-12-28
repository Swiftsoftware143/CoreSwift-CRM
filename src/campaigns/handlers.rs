use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use chrono::{TimeDelta, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::str::FromStr;
use uuid::Uuid;

use super::models::*;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::sql_json::row_json_dml;
use crate::AppState;

// ──┬─────────────────────────────────────────────
//   │ CRUD: Campaigns
//   └─────────────────────────────────────────────

/// GET /api/campaigns — List campaigns (paginated)
pub async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let status_filter = q.get("status").and_then(|v| v.as_str()).unwrap_or("");
    let page = q.get("page").and_then(|v| v.as_i64()).unwrap_or(1);
    let per_page = q.get("per_page").and_then(|v| v.as_i64()).unwrap_or(20);
    let offset = (page - 1) * per_page;

    let (campaigns, total) = if status_filter.is_empty() {
        let list = sqlx::query_as::<_, EmailCampaign>(
            "SELECT * FROM email_campaigns WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT $2 OFFSET $3"
        ).bind(tid).bind(per_page).bind(offset).fetch_all(&s.db).await?;
        let t: i64 = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM email_campaigns WHERE tenant_id = $1",
        )
        .bind(tid)
        .fetch_one(&s.db)
        .await
        .unwrap_or(0);
        (list, t)
    } else {
        let list = sqlx::query_as::<_, EmailCampaign>(
            "SELECT * FROM email_campaigns WHERE tenant_id = $1 AND status = $2 ORDER BY created_at DESC LIMIT $3 OFFSET $4"
        ).bind(tid).bind(status_filter).bind(per_page).bind(offset).fetch_all(&s.db).await?;
        let t: i64 = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM email_campaigns WHERE tenant_id = $1 AND status = $2",
        )
        .bind(tid)
        .bind(status_filter)
        .fetch_one(&s.db)
        .await
        .unwrap_or(0);
        (list, t)
    };

    Ok(Json(json!({
        "campaigns": campaigns,
        "total": total,
        "page": page,
        "per_page": per_page,
    })))
}

/// POST /api/campaigns — Create a campaign
/// Drop the NUL byte from every free-text field of a step.
///
/// Postgres cannot store a NUL in a text column, so one invisible byte pasted into a subject or a
/// body answered `500 Database error` for the whole campaign — measured live 2026-11-26 on the
/// running binary: `POST /api/campaigns {"name":"C\\u0000amp"}` answered 500 while the sibling
/// doors (contacts, companies, lists, pipelines, deals, tags) refused or stripped the same byte.
/// A NUL is invisible, so it is dropped rather than refused: refusing it gives the operator an
/// error they cannot act on.
fn clean_step(step: &mut StepDefinition) {
    step.template_name = crate::security::free_text::strip_nul(&step.template_name);
    if let Some(subject) = step.subject.as_mut() {
        *subject = crate::security::free_text::strip_nul(subject);
    }
    step.body = crate::security::free_text::strip_nul(&step.body);
}

/// The channel a step is delivered on: `email` (the default every pre-existing step keeps) or
/// `sms`. A value outside the two is refused by name before anything is written, so a typo cannot
/// silently become an email — which is exactly what "default" would do to `SMS` or `text`.
fn step_channel(raw: Option<&str>) -> Result<String, AppError> {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("email") => Ok("email".to_string()),
        Some("sms") => Ok("sms".to_string()),
        Some(other) => Err(AppError::Validation(format!(
            "channel must be 'email' or 'sms' (got '{}')",
            other.chars().take(20).collect::<String>()
        ))),
    }
}

pub async fn create(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(mut r): Json<CreateCampaignRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let uid = parse_user(&c);

    // BEFORE THE FIRST CAMPAIGN, CHOOSE THE ADDRESS (David, 2026-12-09): a campaign sends people to
    // the account's public address, so it cannot be built while that address is an unchosen
    // placeholder. Same guard on the builder door below; the console shows the sentence instead of
    // a dead button.
    crate::calendar_host::require_address(&s.db, tid).await?;

    // A campaign name is a single line rendered in a list row and a document title: NUL stripped,
    // blank refused, other control characters refused BY NAME rather than surfacing as a raw 500.
    r.name = crate::security::free_text::single_line(&r.name, "Campaign name", 200)?;
    r.description = crate::security::free_text::nul_free(r.description);
    if let Some(steps) = r.steps.as_mut() {
        for step in steps.iter_mut() {
            clean_step(step);
            step.channel = Some(step_channel(step.channel.as_deref())?);
        }
    }

    // `tags.name` is `varchar(100)` and this value is CALLER-SUPPLIED, so before this guard an
    // over-long tag reached the tag INSERT below and answered `500 Database error` — AFTER the
    // campaign row had already been committed, leaving an orphan draft behind. Validate before the
    // first write so a refusal leaves nothing, and bind the trimmed value (kanban t_4be4ae4c).
    let funnelswift_tag = match r.funnelswift_tag.as_deref() {
        Some(raw) => Some(crate::security::tag_name::normalize_or_validation(raw)?),
        None => None,
    };

    // Capacity is an entitlement (David, 2026-12-08): a creation door refuses over-limit with a
    // sentence that names the limit. Checked BEFORE the first write so a refusal leaves nothing.
    crate::templates::gate::ensure_sequence_capacity(&s.db, tid).await?;

    let campaign = sqlx::query_as::<_, EmailCampaign>(
        r#"INSERT INTO email_campaigns (id, tenant_id, name, description, status, created_by, trigger_event)
           VALUES ($1, $2, $3, $4, 'draft', $5, $6) RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(tid)
    .bind(&r.name)
    .bind(&r.description)
    .bind(uid)
    .bind(r.trigger_event.as_deref())
    .fetch_one(&s.db)
    .await?;

    // If steps provided, create them
    let mut created_steps = Vec::new();
    if let Some(steps) = &r.steps {
        for (i, step) in steps.iter().enumerate() {
            let s = sqlx::query_as::<_, CampaignStep>(
                r#"INSERT INTO email_campaign_steps (id, campaign_id, step_order, template_name, subject, body, delay_days, purpose, channel)
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING *"#
            )
            .bind(Uuid::new_v4()).bind(campaign.id).bind(i as i32 + 1)
            .bind(&step.template_name).bind(&step.subject).bind(&step.body).bind(step.delay_days)
            .bind(&step.purpose)
            .bind(step.channel.as_deref().unwrap_or("email"))
            .fetch_one(&s.db).await?;
            created_steps.push(s);
        }
    }

    // Handle FunnelSwift tag sync if requested
    let mut tag_id: Option<Uuid> = None;
    let mut funnelswift_synced = false;

    if let Some(ref tag_name) = funnelswift_tag {
        // Create tag in CRM Swift
        let tag = sqlx::query_scalar::<_, serde_json::Value>(&row_json_dml!(
            r#"INSERT INTO tags (id, tenant_id, name, color, is_active)
               VALUES ($1, $2, $3, '#3B82F6', true)
               ON CONFLICT (tenant_id, name) DO UPDATE SET is_active = true
               RETURNING id"#,
        ))
        .bind(Uuid::new_v4())
        .bind(tid)
        .bind(tag_name)
        .fetch_one(&s.db)
        .await?;
        tag_id = tag
            .get("id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::from_str(s).ok());

        // Create campaign trigger for this tag
        if let Some(tid_val) = tag_id {
            let _ = sqlx::query(
                r#"INSERT INTO email_campaign_triggers (id, campaign_id, tag_id, trigger_type)
                   VALUES ($1, $2, $3, 'tag_assigned')
                   ON CONFLICT (campaign_id, tag_id) DO NOTHING"#,
            )
            .bind(Uuid::new_v4())
            .bind(campaign.id)
            .bind(tid_val)
            .execute(&s.db)
            .await;
        }

        // Sync to FunnelSwift if enabled
        if r.funnelswift_sync.unwrap_or(false) {
            funnelswift_synced = sync_tag_to_funnelswift(&s.db, tid, tag_name, "create")
                .await
                .is_ok();
        }
    }

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "campaign": campaign,
            "steps": created_steps,
            "tag_id": tag_id,
            "funnelswift_synced": funnelswift_synced,
        })),
    ))
}

/// GET /api/campaigns/{id} — Get campaign with steps and triggers
pub async fn get(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;

    let campaign = sqlx::query_as::<_, EmailCampaign>(
        "SELECT * FROM email_campaigns WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Campaign not found".into()))?;

    let steps = sqlx::query_as::<_, CampaignStep>(
        "SELECT * FROM email_campaign_steps WHERE campaign_id = $1 ORDER BY step_order",
    )
    .bind(id)
    .fetch_all(&s.db)
    .await?;

    let triggers = sqlx::query_as::<_, CampaignTrigger>(
        "SELECT ect.* FROM email_campaign_triggers ect WHERE campaign_id = $1",
    )
    .bind(id)
    .fetch_all(&s.db)
    .await?;

    Ok(Json(json!({
        "campaign": campaign,
        "steps": steps,
        "triggers": triggers,
    })))
}

/// PATCH /api/campaigns/{id} — Update campaign
pub async fn update(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(mut r): Json<UpdateCampaignRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;

    // Same hygiene as `create`: a rename must not be the way a NUL reaches the column.
    if let Some(raw) = r.name.clone() {
        r.name = Some(crate::security::free_text::single_line(
            &raw,
            "Campaign name",
            200,
        )?);
    }
    r.description = crate::security::free_text::nul_free(r.description);

    // ── STEPS IN THE SAME CALL (Giraudy CEO report, 2026-12-27) ─────────────────────────────────
    // `PATCH {steps: [{id, body}]}` used to answer 200 with the steps untouched. Each named step is
    // now checked BEFORE any write — it must be a step of THIS campaign, and the echo fields a
    // caller copied from GET must match the stored row — then applied after the campaign fields
    // save. The answer carries the updated steps so read-back shows the change.
    let step_edits: Vec<CampaignStepEdit> = r.steps.take().unwrap_or_default();
    if !step_edits.is_empty() {
        let ids: Vec<Uuid> = step_edits.iter().map(|e| e.id).collect();
        let stored: Vec<(Uuid, String, String)> = sqlx::query_as(
            "SELECT id, phase, delay_anchor FROM email_campaign_steps
              WHERE campaign_id = $1 AND id = ANY($2)",
        )
        .bind(id)
        .bind(&ids)
        .fetch_all(&s.db)
        .await?;
        for e in &step_edits {
            let found = stored.iter().find(|(sid, _, _)| *sid == e.id);
            let Some((_, phase, delay_anchor)) = found else {
                return Err(AppError::NotFound(format!(
                    "Step {} is not part of this campaign.",
                    e.id
                )));
            };
            if let Some(cid) = e.campaign_id {
                if cid != id {
                    return Err(AppError::Validation(
                        "A step's campaign_id must be this campaign.".into(),
                    ));
                }
            }
            if let Some(ph) = e.phase.as_deref() {
                if ph != phase {
                    return Err(AppError::Validation(format!(
                        "phase is not editable here (step {} is '{phase}').",
                        e.id
                    )));
                }
            }
            if let Some(da) = e.delay_anchor.as_deref() {
                if da != delay_anchor {
                    return Err(AppError::Validation(format!(
                        "delay_anchor is not editable here (step {} is '{delay_anchor}').",
                        e.id
                    )));
                }
            }
        }
    }

    // ── THE DEAL-WON TRIGGER AND ITS REVIEW LINK (kanban t_a43781bc) ────────────────────────────
    // A review sequence with no address renders an ask pointing nowhere, so the two are decided
    // together below: an empty string CLEARS the link, and the UPDATE refuses to leave a campaign
    // armed for won deals without one.
    let review_url_given = r.review_url.is_some();
    let review_url_value: Option<String> = match r.review_url.as_deref() {
        Some(raw) if raw.trim().is_empty() => None,
        Some(raw) => Some(validate_review_url(raw)?),
        None => None,
    };

    // ── THE SEQUENCE'S OWN SIGNATURE (kanban t_f88afff0) ────────────────────────────────────────
    // '' CLEARS it back to the workspace default; a named id must belong to THIS workspace, so a
    // foreign id is refused here rather than silently falling through the chain at send time.
    let signature_given = r.signature_id.is_some();
    let signature_value: Option<Uuid> = match r.signature_id.as_deref() {
        Some(raw) if raw.trim().is_empty() => None,
        Some(raw) => {
            let id = Uuid::parse_str(raw.trim())
                .map_err(|_| AppError::Validation("That is not a signature id.".into()))?;
            crate::signatures::load_one(&s.db, tid, id)
                .await?
                .ok_or_else(|| {
                    AppError::Validation(
                        "That signature is not in this workspace's library.".into(),
                    )
                })?;
            Some(id)
        }
        None => None,
    };

    // ── THE SEQUENCE'S OWN SENDER (kanban t_198daf74; David's sender ruling 2026-12-22) ────────────
    // "David Giraudy, Publisher, <Newsletter Name>" from david@<domain>, per campaign. '' CLEARS it
    // back to the workspace identity; a named address must sit on a domain THIS workspace has
    // verified (or be one of its mailboxes), so an unverified domain is a 4xx naming the domain here
    // rather than a send that cannot leave.
    let from_address_given = r.from_address.is_some();
    let from_address_value: Option<String> = match r.from_address.as_deref() {
        Some(raw) => crate::sender_identity::clean_address(&s.db, tid, raw).await?,
        None => None,
    };
    let from_name_given = r.from_name.is_some();
    let from_name_value: Option<String> = match r.from_name.as_deref() {
        Some(raw) => {
            let cleaned = crate::sender_identity::clean_name(raw)?;
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        }
        None => None,
    };

    let campaign = sqlx::query_as::<_, EmailCampaign>(
        r#"UPDATE email_campaigns SET
            name = COALESCE($1, name),
            description = COALESCE($2, description),
            status = COALESCE($3, status),
            enrol_on_deal_won = COALESCE($4, enrol_on_deal_won),
            review_url = CASE WHEN $5 THEN $6 ELSE review_url END,
            stop_on_booking = COALESCE($9, stop_on_booking),
            enrol_on_booking = COALESCE($10, enrol_on_booking),
            enrol_on_no_show = COALESCE($11, enrol_on_no_show),
            signature_id = CASE WHEN $12 THEN $13 ELSE signature_id END,
            from_address = CASE WHEN $14 THEN $15 ELSE from_address END,
            from_name = CASE WHEN $16 THEN $17 ELSE from_name END,
            updated_at = NOW()
           WHERE id = $7 AND tenant_id = $8 RETURNING *"#,
    )
    .bind(&r.name)
    .bind(&r.description)
    .bind(&r.status)
    .bind(r.enrol_on_deal_won)
    .bind(review_url_given)
    .bind(&review_url_value)
    .bind(id)
    .bind(tid)
    .bind(r.stop_on_booking)
    .bind(r.enrol_on_booking)
    .bind(r.enrol_on_no_show)
    .bind(signature_given)
    .bind(signature_value)
    .bind(from_address_given)
    .bind(&from_address_value)
    .bind(from_name_given)
    .bind(&from_name_value)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Campaign not found".into()))?;

    // Arming a campaign that cannot send, or that would point at no review page, is a switch that
    // lies: it looks on and produces nothing. Refuse it with the reason, and leave the saved state
    // NOT armed so the refusal is not merely a message.
    if campaign.enrol_on_deal_won {
        let steps: i64 =
            sqlx::query_scalar("SELECT count(*) FROM email_campaign_steps WHERE campaign_id = $1")
                .bind(id)
                .fetch_one(&s.db)
                .await?;
        if steps == 0 {
            let _ = sqlx::query(
                "UPDATE email_campaigns SET enrol_on_deal_won = false \
                  WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tid)
            .execute(&s.db)
            .await;
            return Err(AppError::Validation(
                "This campaign has no steps yet, so a won deal would enrol nobody. Add the steps \
                 first, then switch the review request on."
                    .into(),
            ));
        }
        if campaign
            .review_url
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            let _ = sqlx::query(
                "UPDATE email_campaigns SET enrol_on_deal_won = false \
                  WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tid)
            .execute(&s.db)
            .await;
            return Err(AppError::Validation(
                "A review request needs the web address where reviews are left — without it the \
                 ask points nowhere and the message would ship a dead link."
                    .into(),
            ));
        }
    }

    let mut updated_steps: Vec<CampaignStep> = Vec::with_capacity(step_edits.len());
    for e in step_edits {
        let req = UpdateStepRequest {
            template_name: e.template_name,
            subject: e.subject,
            body: e.body,
            delay_days: e.delay_days,
            step_order: e.step_order,
            channel: e.channel,
            purpose: e.purpose,
            branch_wait_hours: e.branch_wait_hours,
        };
        updated_steps.push(apply_step_update(&s.db, tid, Some(id), e.id, req).await?);
    }
    if updated_steps.is_empty() {
        return Ok(Json(json!(campaign)));
    }
    let mut out = json!(campaign);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("steps".to_string(), json!(updated_steps));
    }
    Ok(Json(out))
}

/// DELETE /api/campaigns/{id}
pub async fn delete(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let deleted = sqlx::query("DELETE FROM email_campaigns WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tid)
        .execute(&s.db)
        .await?;
    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound("Campaign not found".into()));
    }
    Ok(Json(json!({"message": "Campaign deleted"})))
}

/// POST /api/campaigns/{id}/activate
pub async fn activate(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;

    // Verify campaign has steps
    let step_count: i64 = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM email_campaign_steps WHERE campaign_id = $1",
    )
    .bind(id)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);

    if step_count == 0 {
        return Err(AppError::Validation(
            "Campaign must have at least one step before activating".into(),
        ));
    }

    // Spec E: an unresolved [AMBER …] field BLOCKS activation and names itself. Checked against the
    // STORED steps, so a body edited after install cannot slip past.
    crate::templates::gate::ensure_no_amber(&s.db, tid, id).await?;
    // The same gate for a merge field this build cannot fill: a step that still names
    // `{{booking_link}}` is refused by name here, not sent with an empty link.
    crate::templates::gate::ensure_no_unknown_tokens(&s.db, tid, id).await?;

    let campaign = sqlx::query_as::<_, EmailCampaign>(
        r#"UPDATE email_campaigns SET status = 'active', updated_at = NOW()
           WHERE id = $1 AND tenant_id = $2 RETURNING *"#,
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Campaign not found".into()))?;

    Ok(Json(json!(campaign)))
}

/// POST /api/campaigns/{id}/pause
pub async fn pause(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;

    let campaign = sqlx::query_as::<_, EmailCampaign>(
        r#"UPDATE email_campaigns SET status = 'paused', updated_at = NOW()
           WHERE id = $1 AND tenant_id = $2 RETURNING *"#,
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Campaign not found".into()))?;

    Ok(Json(json!(campaign)))
}

// ──┬─────────────────────────────────────────────
//   │ Steps
//   └─────────────────────────────────────────────

/// POST /api/campaigns/steps — Add a step to a campaign
pub async fn add_step(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(mut r): Json<AddStepRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    r.template_name = crate::security::free_text::strip_nul(&r.template_name);
    r.subject = crate::security::free_text::nul_free(r.subject);
    r.body = crate::security::free_text::strip_nul(&r.body);

    // The route is not campaign-scoped, so the campaign must be named in the body and prove ownership.
    let owned: Option<Uuid> = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM email_campaigns WHERE id = $1 AND tenant_id = $2",
    )
    .bind(r.campaign_id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?;
    if owned.is_none() {
        return Err(AppError::NotFound("Campaign not found".into()));
    }

    // Get the max step_order for this campaign
    let max_order: i32 = sqlx::query_scalar::<_, i32>(
        "SELECT COALESCE(MAX(step_order), 0) FROM email_campaign_steps WHERE campaign_id = $1",
    )
    .bind(r.campaign_id)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);

    let order = r.step_order.unwrap_or(max_order + 1);

    // Refuse an unknown channel BEFORE the insert, so a typo is a named error and not a silent email.
    let channel = step_channel(r.channel.as_deref())?;

    let step = sqlx::query_as::<_, CampaignStep>(
        r#"INSERT INTO email_campaign_steps
             (id, campaign_id, step_order, template_name, subject, body, delay_days, purpose, branch_wait_hours, channel)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(r.campaign_id)
    .bind(order)
    .bind(&r.template_name)
    .bind(&r.subject)
    .bind(&r.body)
    .bind(r.delay_days.unwrap_or(0))
    .bind(crate::security::free_text::nul_free(r.purpose.clone()))
    .bind(r.branch_wait_hours.filter(|h| *h > 0))
    .bind(&channel)
    .fetch_one(&s.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!(step))))
}

/// The one step UPDATE every edit door shares: `PATCH /api/campaigns/steps/{step_id}`, the
/// campaign-scoped `PATCH|PUT /api/campaigns/{id}/steps/{step_id}` and the campaign PATCH's
/// `steps` array. Ownership is proved through `email_campaigns.tenant_id`; when `campaign_id` is
/// given the step must ALSO be a step of that campaign, so a step of a sibling campaign in the same
/// workspace cannot be edited through the wrong campaign's path.
async fn apply_step_update(
    db: &PgPool,
    tid: Uuid,
    campaign_id: Option<Uuid>,
    step_id: Uuid,
    mut r: UpdateStepRequest,
) -> Result<CampaignStep, AppError> {
    r.template_name = crate::security::free_text::nul_free(r.template_name);
    r.subject = crate::security::free_text::nul_free(r.subject);
    r.body = crate::security::free_text::nul_free(r.body);
    // An unknown channel is refused by name; absent leaves the step's channel untouched.
    let channel = match r.channel.as_deref() {
        Some(_) => Some(step_channel(r.channel.as_deref())?),
        None => None,
    };

    let step = sqlx::query_as::<_, CampaignStep>(
        r#"UPDATE email_campaign_steps SET
            template_name = COALESCE($1, template_name),
            subject = COALESCE($2, subject),
            body = COALESCE($3, body),
            delay_days = COALESCE($4, delay_days),
            step_order = COALESCE($5, step_order),
            branch_wait_hours = CASE
                WHEN $9::int IS NULL THEN branch_wait_hours
                WHEN $9::int <= 0 THEN NULL
                ELSE $9::int END,
            purpose = COALESCE($8, purpose),
            channel = COALESCE($10, channel)
           FROM email_campaigns
           WHERE email_campaign_steps.id = $6
             AND email_campaigns.id = email_campaign_steps.campaign_id
             AND email_campaigns.tenant_id = $7
             AND ($11::uuid IS NULL OR email_campaign_steps.campaign_id = $11)
           RETURNING email_campaign_steps.*"#,
    )
    .bind(&r.template_name)
    .bind(&r.subject)
    .bind(&r.body)
    .bind(r.delay_days)
    .bind(r.step_order)
    .bind(step_id)
    .bind(tid)
    .bind(crate::security::free_text::nul_free(r.purpose.clone()))
    .bind(r.branch_wait_hours)
    .bind(channel.as_deref())
    .bind(campaign_id)
    .fetch_optional(db)
    .await?
    .ok_or(AppError::NotFound("Campaign step not found".into()))?;

    Ok(step)
}

/// PATCH /api/campaigns/steps/{step_id}
pub async fn update_step(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(step_id): Path<Uuid>,
    Json(r): Json<UpdateStepRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let step = apply_step_update(&s.db, tid, None, step_id, r).await?;
    Ok(Json(json!(step)))
}

/// PATCH|PUT /api/campaigns/{id}/steps/{step_id} — edit one step of a named campaign.
///
/// Giraudy CEO report (2026-12-27): this is the shape every caller expected
/// (`campaigns/<id>/steps/<step_id>`) and it answered 404 because only the unscoped
/// `/campaigns/steps/{step_id}` existed. PUT is the same write as PATCH: both name the fields that
/// change and leave the rest alone. The response is the updated step, so read-back shows the change.
pub async fn update_campaign_step(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((campaign_id, step_id)): Path<(Uuid, Uuid)>,
    Json(r): Json<UpdateStepRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let step = apply_step_update(&s.db, tid, Some(campaign_id), step_id, r).await?;
    Ok(Json(json!(step)))
}

/// DELETE /api/campaigns/steps/{step_id}
pub async fn delete_step(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(step_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;

    let deleted = sqlx::query(
        "DELETE FROM email_campaign_steps USING email_campaigns
         WHERE email_campaign_steps.id = $1
           AND email_campaigns.id = email_campaign_steps.campaign_id
           AND email_campaigns.tenant_id = $2",
    )
    .bind(step_id)
    .bind(tid)
    .execute(&s.db)
    .await?;

    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound("Campaign step not found".into()));
    }

    Ok(Json(json!({"message": "Step deleted"})))
}

// ──┬─────────────────────────────────────────────
//   │ Triggers (tag -> campaign)
//   └─────────────────────────────────────────────

/// GET /api/campaigns/{id}/triggers
pub async fn list_triggers(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let triggers = sqlx::query_as::<_, CampaignTrigger>(
        "SELECT ect.* FROM email_campaign_triggers ect
         JOIN email_campaigns ec ON ec.id = ect.campaign_id
         WHERE ect.campaign_id = $1 AND ec.tenant_id = $2",
    )
    .bind(id)
    .bind(tid)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({"triggers": triggers})))
}

/// POST /api/campaigns/{id}/triggers
pub async fn add_trigger(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<AddTriggerRequest>,
) -> ApiResult<impl IntoResponse> {
    let _tid = parse_tenant(&c)?;
    let trigger = sqlx::query_as::<_, CampaignTrigger>(
        r#"INSERT INTO email_campaign_triggers (id, campaign_id, tag_id, trigger_type)
           VALUES ($1, $2, $3, $4)
           ON CONFLICT (campaign_id, tag_id) DO NOTHING
           RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(r.tag_id)
    .bind(r.trigger_type.unwrap_or("tag_assigned".into()))
    .fetch_optional(&s.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!(trigger))))
}

/// DELETE /api/campaigns/triggers/{trigger_id}
pub async fn remove_trigger(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(trigger_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let deleted = sqlx::query(
        "DELETE FROM email_campaign_triggers USING email_campaigns
         WHERE email_campaign_triggers.id = $1
           AND email_campaigns.id = email_campaign_triggers.campaign_id
           AND email_campaigns.tenant_id = $2",
    )
    .bind(trigger_id)
    .bind(tid)
    .execute(&s.db)
    .await?;

    // 404, not 403: the tenant predicate makes "another account's trigger" and "no such trigger"
    // the same fact for this caller, and a 403 would confirm another account's id (kanban t_161fffd5).
    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound("Trigger not found".into()));
    }

    Ok(Json(json!({"message": "Trigger removed"})))
}

// ──┬─────────────────────────────────────────────
//   │ Enrollments
//   └─────────────────────────────────────────────

/// GET /api/campaigns/{id}/enrollments
pub async fn list_enrollments(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let enrollments = sqlx::query_as::<_, CampaignEnrollment>(
        "SELECT ece.* FROM email_campaign_enrollments ece
         JOIN email_campaigns ec ON ec.id = ece.campaign_id
         WHERE ece.campaign_id = $1 AND ec.tenant_id = $2
         ORDER BY ece.created_at DESC",
    )
    .bind(id)
    .bind(tid)
    .fetch_all(&s.db)
    .await?;

    // ── WHO is enrolled, in words the operator can act on ───────────────────────────────────────
    // The row carries only `entity_id`, so the console used to print "contact 1a2b3c4d" — a truncated
    // UUID nobody can act on, beside a status with no reason. One tenant-scoped query resolves the
    // people, and each row is answered with `contact_name` / `contact_email` beside the enrolment's own
    // `stop_reason`, so a stopped sequence reads "Stopped — <why>" against a person's name.
    let contact_ids: Vec<Uuid> = enrollments
        .iter()
        .filter(|e| e.entity_type == "contact")
        .map(|e| e.entity_id)
        .collect();
    let mut people: std::collections::HashMap<Uuid, (String, Option<String>)> =
        std::collections::HashMap::new();
    if !contact_ids.is_empty() {
        let rows: Vec<(Uuid, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT id, first_name, last_name, email FROM contacts
                  WHERE tenant_id = $1 AND id = ANY($2)",
        )
        .bind(tid)
        .bind(&contact_ids)
        .fetch_all(&s.db)
        .await
        .unwrap_or_default();
        for (cid, first, last, email) in rows {
            let name = format!("{} {}", first.unwrap_or_default(), last.unwrap_or_default())
                .trim()
                .to_string();
            people.insert(cid, (name, email));
        }
    }

    let items: Vec<Value> = enrollments
        .iter()
        .map(|e| {
            let (name, email) = people
                .get(&e.entity_id)
                .cloned()
                .unwrap_or((String::new(), None));
            let mut v = serde_json::to_value(e).unwrap_or_else(|_| json!({}));
            if let Some(o) = v.as_object_mut() {
                o.insert("contact_name".into(), json!(name));
                o.insert("contact_email".into(), json!(email));
            }
            v
        })
        .collect();

    Ok(Json(json!({ "enrollments": items })))
}

/// POST /api/campaigns/{id}/enroll — Enroll a contact in a campaign
pub async fn enroll_contact(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<EnrollContactRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;

    // ── THE CAMPAIGN MUST BE THIS ACCOUNT'S (measured 2026-11-20) ────────────────────────────────
    // This handler read the tenant and then never used it: a signed-in user could enrol a contact
    // into ANOTHER tenant's campaign, and the step count it returned came from that other account's
    // rows. Tenancy is decided by the campaign's own row here, not by anything the caller sends.
    let owned: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM email_campaigns WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tid)
            .fetch_optional(&s.db)
            .await?;
    if owned.is_none() {
        return Err(AppError::NotFound("Campaign".into()));
    }

    // COUNT(*) is bigint, not int4: decoding it into i32 fails at runtime and the
    // old `.unwrap_or(0)` turned that DB error into "Campaign has no steps" for
    // every enroll call.
    // Only the LADDER is enrolled by hand: a journey's booking and no-show arms are entered by their
    // own events, and counting them here would promise a sequence the manual door cannot run.
    let total_steps: i64 = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM email_campaign_steps WHERE campaign_id = $1 AND phase = 'ladder'",
    )
    .bind(id)
    .fetch_one(&s.db)
    .await?;

    if total_steps == 0 {
        return Err(AppError::Validation("Campaign has no steps".into()));
    }

    let first_step = sqlx::query_as::<_, CampaignStep>(
        "SELECT * FROM email_campaign_steps
          WHERE campaign_id = $1 AND phase = 'ladder'
          ORDER BY step_order LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&s.db)
    .await?;

    let next_send = first_step.map(|step| {
        Utc::now() + TimeDelta::try_days(step.delay_days as i64).unwrap_or(TimeDelta::zero())
    });

    let entity_type = r.entity_type.unwrap_or("contact".into());

    // ── THE PERSON, AND WHETHER THEY WANT THIS CAMPAIGN AT ALL ───────────────────────────────────
    // An address that opted out of THIS campaign cannot be enrolled into it. Without this the
    // unsubscribe page's per-campaign choice would be a note nobody reads: a customer could re-add
    // the person and the runner would send on the next tick, which is exactly the "we stopped it, then
    // it started again" experience that turns a complaint into a blocklisting.
    if entity_type == "contact" {
        // ── WHAT THIS LADDER NEEDS IN ORDER TO REACH THE PERSON (kanban t_1a2adb8e) ─────────────
        // This door used to demand an address before it had looked at a single step, so a phone-only
        // lead — a missed-call lead, a dispatcher lead, exactly the audience a text sequence is for —
        // was refused from a campaign made entirely of texts. The requirement now follows the
        // channels the LADDER actually uses: mail needs a mailbox, a text needs a number, and the
        // refusal names the one that is missing.
        let (needs_email, needs_sms): (bool, bool) = sqlx::query_as(
            "SELECT COALESCE(bool_or(channel = 'email'), false),
                    COALESCE(bool_or(channel = 'sms'), false)
               FROM email_campaign_steps
              WHERE campaign_id = $1 AND phase = 'ladder'",
        )
        .bind(id)
        .fetch_one(&s.db)
        .await?;

        let found: Option<(Option<String>, Option<String>)> =
            sqlx::query_as("SELECT email, phone FROM contacts WHERE id = $1 AND tenant_id = $2")
                .bind(r.entity_id)
                .bind(tid)
                .fetch_optional(&s.db)
                .await?;
        let Some((maybe_email, maybe_phone)) = found else {
            return Err(AppError::NotFound("Contact".into()));
        };
        let address = maybe_email.filter(|e| e.contains('@'));
        let has_phone = maybe_phone
            .as_deref()
            .map(str::trim)
            .is_some_and(|p| !p.is_empty());
        if needs_email && address.is_none() {
            return Err(AppError::Validation(
                "that contact has no email address, so a campaign cannot reach them".into(),
            ));
        }
        if needs_sms && !has_phone {
            return Err(AppError::Validation(
                "that contact has no phone number, so a text step cannot reach them".into(),
            ));
        }
        // An opt-out is recorded against an ADDRESS, so there is nothing to look up for a phone-only
        // lead; the runner applies the same address-keyed rule at send time for anyone who has one.
        if let Some(address) = address.as_deref() {
            if crate::mail_compliance::campaign_opted_out(&s.db, tid, address, id).await {
                return Err(AppError::Validation(
                    "that address has unsubscribed from this campaign — enrolling them again would \
                     restart mail they asked to stop"
                        .into(),
                ));
            }
        }
    }

    // `current_step` counts the steps ALREADY SENT, so a new enrolment starts at 0. It used to start
    // at 1 while the runner sends `current_step + 1`, which would have skipped step one entirely and
    // sent step two first.
    let enrollment = sqlx::query_as::<_, CampaignEnrollment>(
        r#"INSERT INTO email_campaign_enrollments
           (id, campaign_id, entity_type, entity_id, current_step, total_steps, status, next_send_at)
           VALUES ($1, $2, $3, $4, 0, $5, 'active', $6)
           ON CONFLICT DO NOTHING
           RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(&entity_type)
    .bind(r.entity_id)
    .bind(total_steps as i32)
    .bind(next_send)
    .fetch_optional(&s.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!(enrollment))))
}

/// PATCH /api/campaigns/enrollments/{enrollment_id}
pub async fn update_enrollment(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(enrollment_id): Path<Uuid>,
    Json(r): Json<UpdateEnrollmentRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;

    // Mark as completed if status = 'completed', set completed_at
    let enrollment = if r.status.as_deref() == Some("completed") {
        sqlx::query_as::<_, CampaignEnrollment>(
            r#"UPDATE email_campaign_enrollments SET
                status = $1, completed_at = NOW()
               FROM email_campaigns
               WHERE email_campaign_enrollments.id = $2
                 AND email_campaigns.id = email_campaign_enrollments.campaign_id
                 AND email_campaigns.tenant_id = $3
               RETURNING email_campaign_enrollments.*"#,
        )
        .bind("completed")
        .bind(enrollment_id)
        .bind(tid)
        .fetch_optional(&s.db)
        .await?
    } else {
        sqlx::query_as::<_, CampaignEnrollment>(
            r#"UPDATE email_campaign_enrollments SET status = $1
               FROM email_campaigns
               WHERE email_campaign_enrollments.id = $2
                 AND email_campaigns.id = email_campaign_enrollments.campaign_id
                 AND email_campaigns.tenant_id = $3
               RETURNING email_campaign_enrollments.*"#,
        )
        .bind(&r.status)
        .bind(enrollment_id)
        .bind(tid)
        .fetch_optional(&s.db)
        .await?
    }
    .ok_or(AppError::NotFound("Enrollment not found".into()))?;

    Ok(Json(json!(enrollment)))
}

// ──┬─────────────────────────────────────────────
//   │ Build Campaign — One-shot creation from NL
//   └─────────────────────────────────────────────

/// POST /api/campaigns/build — Build a full campaign with steps and tag sync
pub async fn build_campaign(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(mut r): Json<BuildCampaignRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let uid = parse_user(&c);

    crate::calendar_host::require_address(&s.db, tid).await?;

    r.name = crate::security::free_text::single_line(&r.name, "Campaign name", 200)?;
    r.description = crate::security::free_text::nul_free(r.description);
    for step in r.steps.iter_mut() {
        clean_step(step);
        step.channel = Some(step_channel(step.channel.as_deref())?);
    }

    // Same guard as `create`: `tags.name` is varchar(100) and the tag is written AFTER the campaign
    // and its steps, so an over-long value answered 500 with the campaign already committed
    // (kanban t_4be4ae4c). Refuse before the first write and bind the trimmed value.
    let funnelswift_tag = match r.funnelswift_tag.as_deref() {
        Some(raw) => Some(crate::security::tag_name::normalize_or_validation(raw)?),
        None => None,
    };
    if r.steps.is_empty() {
        return Err(AppError::Validation(
            "At least one email step is required".into(),
        ));
    }

    // 1. Create the campaign
    let campaign = sqlx::query_as::<_, EmailCampaign>(
        r#"INSERT INTO email_campaigns (id, tenant_id, name, description, status, created_by)
           VALUES ($1, $2, $3, $4, 'draft', $5) RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(tid)
    .bind(&r.name)
    .bind(&r.description)
    .bind(uid)
    .fetch_one(&s.db)
    .await?;

    // 2. Create all steps
    let mut created_steps = Vec::new();
    for (i, step) in r.steps.iter().enumerate() {
        let s = sqlx::query_as::<_, CampaignStep>(
            r#"INSERT INTO email_campaign_steps (id, campaign_id, step_order, template_name, subject, body, delay_days, purpose, channel)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING *"#
        )
        .bind(Uuid::new_v4()).bind(campaign.id).bind(i as i32 + 1)
        .bind(&step.template_name).bind(&step.subject).bind(&step.body).bind(step.delay_days)
        .bind(&step.purpose)
        .bind(step.channel.as_deref().unwrap_or("email"))
        .fetch_one(&s.db).await?;
        created_steps.push(s);
    }

    // 3. Handle FunnelSwift tag
    let mut tag_id: Option<Uuid> = None;
    let mut funnelswift_synced = false;

    if let Some(ref tag_name) = funnelswift_tag {
        // Create or find the tag in CRM Swift
        let tag = sqlx::query_scalar::<_, serde_json::Value>(&row_json_dml!(
            r#"INSERT INTO tags (id, tenant_id, name, color, is_active)
               VALUES ($1, $2, $3, '#3B82F6', true)
               ON CONFLICT (tenant_id, name) DO UPDATE SET is_active = true
               RETURNING id, name"#,
        ))
        .bind(Uuid::new_v4())
        .bind(tid)
        .bind(tag_name)
        .fetch_one(&s.db)
        .await?;
        tag_id = tag
            .get("id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::from_str(s).ok());

        // Link tag to campaign as trigger
        if let Some(tid_val) = tag_id {
            let _ = sqlx::query(
                r#"INSERT INTO email_campaign_triggers (id, campaign_id, tag_id, trigger_type)
                   VALUES ($1, $2, $3, 'tag_assigned')
                   ON CONFLICT (campaign_id, tag_id) DO NOTHING"#,
            )
            .bind(Uuid::new_v4())
            .bind(campaign.id)
            .bind(tid_val)
            .execute(&s.db)
            .await;
        }

        // Sync to FunnelSwift if enabled
        if r.funnelswift_sync.unwrap_or(true) {
            match sync_tag_to_funnelswift(&s.db, tid, tag_name, "create").await {
                Ok(_) => funnelswift_synced = true,
                Err(e) => tracing::warn!("FunnelSwift tag sync failed: {}", e),
            }
        }
    }

    // 4. Auto-activate if steps are present and tag is set
    let _ = sqlx::query(
        r#"UPDATE email_campaigns SET status = 'active', updated_at = NOW()
           WHERE id = $1 AND status = 'draft'"#,
    )
    .bind(campaign.id)
    .execute(&s.db)
    .await;

    Ok((
        StatusCode::CREATED,
        Json(json!(BuildResult {
            campaign,
            steps: created_steps,
            tag_id,
            funnelswift_synced,
            message: format!(
                "Campaign '{}' created with {} email steps{}",
                r.name,
                r.steps.len(),
                if funnelswift_synced {
                    format!(
                        " and synced tag '{}' to FunnelSwift",
                        r.funnelswift_tag.as_deref().unwrap_or("")
                    )
                } else if r.funnelswift_tag.is_some() {
                    " (tag created locally, FunnelSwift sync pending)".into()
                } else {
                    String::new()
                }
            ),
        })),
    ))
}

// ──┬─────────────────────────────────────────────
//   │ FunnelSwift Tag Sync
//   └─────────────────────────────────────────────

/// POST /api/campaigns/sync-tag — Sync a tag to FunnelSwift
pub async fn sync_funnelswift_tag(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<SyncTagRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;

    let result = sync_tag_to_funnelswift(&s.db, tid, &r.tag_name, &r.action).await?;

    Ok(Json(json!({
        "synced": true,
        "tag_name": r.tag_name,
        "action": r.action,
        "target": result,
    })))
}

// ──┬─────────────────────────────────────────────
//   │ Internal helpers
//   └─────────────────────────────────────────────

async fn sync_tag_to_funnelswift(
    db: &PgPool,
    tenant_id: Uuid,
    tag_name: &str,
    action: &str,
) -> Result<String, AppError> {
    use crate::native_apps::connectors::funnelswift;

    // PER-TAG TOGGLE (kanban t_95b5125d): the campaign's `funnelswift_sync` is a whole-list switch.
    // This subtracts ONE tag from the push when the workspace has switched that tag off, and it
    // logs the skip so "why did this tag not arrive" has an answer on the screen.
    if !crate::growth::capture::tag_sync_allowed(db, tenant_id, "funnelswift", tag_name).await {
        log_sync(
            db,
            tenant_id,
            tag_name,
            action,
            "skipped",
            Some("this tag is switched off for FunnelSwift"),
        )
        .await;
        return Ok("skipped: this tag is switched off for FunnelSwift".into());
    }

    // Get tenant's FunnelSwift integration config
    let creds: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT integration_config->'funnelswift' FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(db)
            .await?
            .flatten();

    let credentials = match creds {
        Some(c) if c.is_object() && !c.as_object().map(|o| o.is_empty()).unwrap_or(true) => c,
        _ => {
            // Log the failed sync
            let _ = sqlx::query(
                r#"INSERT INTO tag_sync_log (id, tenant_id, source, target, tag_name, action, status, error_message)
                   VALUES ($1, $2, 'crm-swift', 'funnelswift', $3, $4, 'failed', 'No FunnelSwift integration configured')"#
            )
            .bind(Uuid::new_v4()).bind(tenant_id).bind(tag_name).bind(action)
            .execute(db).await;
            return Err(AppError::Validation("FunnelSwift not connected — go to Settings > Integrations to connect your FunnelSwift API key".into()));
        }
    };

    match action {
        "create" => {
            let payload = json!({ "name": tag_name, "color": "#3B82F6" });
            match funnelswift::push_entity(&credentials, "tag", &payload).await {
                Ok(_) => {
                    log_sync(db, tenant_id, tag_name, action, "synced", None).await;
                    Ok("funnelswift".into())
                }
                Err(e) => {
                    log_sync(db, tenant_id, tag_name, action, "failed", Some(&e)).await;
                    Err(AppError::Internal(format!(
                        "FunnelSwift sync failed: {}",
                        e
                    )))
                }
            }
        }
        "delete" => {
            // FunnelSwift uses tag name as identifier
            let mut filters = std::collections::HashMap::new();
            filters.insert("name".into(), tag_name.to_string());
            match funnelswift::pull_entity(&credentials, "tags", &filters).await {
                Ok(_tags) => {
                    log_sync(db, tenant_id, tag_name, action, "synced", None).await;
                    Ok("funnelswift".into())
                }
                Err(e) => {
                    log_sync(db, tenant_id, tag_name, action, "failed", Some(&e)).await;
                    Err(AppError::Internal(format!(
                        "FunnelSwift sync failed: {}",
                        e
                    )))
                }
            }
        }
        _ => Err(AppError::Validation(format!(
            "Unknown sync action: {}",
            action
        ))),
    }
}

async fn log_sync(
    db: &PgPool,
    tenant_id: Uuid,
    tag_name: &str,
    action: &str,
    status: &str,
    error: Option<&str>,
) {
    let _ = sqlx::query(
        r#"INSERT INTO tag_sync_log (id, tenant_id, source, target, tag_name, action, status, error_message, synced_at)
           VALUES ($1, $2, 'crm-swift', 'funnelswift', $3, $4, $5, $6, CASE WHEN $5 = 'synced' THEN NOW() ELSE NULL END)"#
    )
    .bind(Uuid::new_v4()).bind(tenant_id).bind(tag_name).bind(action).bind(status).bind(error)
    .execute(db).await;
}

// ──┬─────────────────────────────────────────────
//   │ Flawless Follow-Up — follow up on what they DID
//   └─────────────────────────────────────────────

/// Prove the campaign belongs to the caller's account, or answer the SAME 404 a missing one gives.
async fn require_campaign(db: &PgPool, tid: Uuid, campaign_id: Uuid) -> Result<(), AppError> {
    let owned: bool = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM email_campaigns WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(campaign_id)
    .bind(tid)
    .fetch_one(db)
    .await?;
    if owned {
        Ok(())
    } else {
        Err(AppError::NotFound("Campaign not found".into()))
    }
}

/// GET /api/campaigns/{id}/followup — the branch rules, the counts and the per-contact timeline.
///
/// One read, because the screen shows all three and a customer should never see counts from one
/// moment beside a timeline from another.
pub async fn followup(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    require_campaign(&s.db, tid, id).await?;
    let body = super::branch::summary(&s.db, tid, id).await?;
    Ok(Json(body))
}

/// PUT /api/campaigns/{id}/followup/branches — set (or replace) the branch rule for one step.
///
/// A branch may only point FORWARD: a target at or behind the decision step is a loop, and a loop in
/// a mail sequence is the same message arriving again and again. The whole rule is written in one
/// transaction, so a half-saved rule (a wait with no branches) can never exist.
pub async fn save_branches(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<SaveBranchesRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    require_campaign(&s.db, tid, id).await?;

    if r.wait_hours < 1 || r.wait_hours > 24 * 60 {
        return Err(AppError::Validation(
            "Wait hours must be between 1 and 1440.".into(),
        ));
    }
    if r.branches.is_empty() {
        return Err(AppError::Validation(
            "A decision step needs at least one branch.".into(),
        ));
    }

    // The step must exist in THIS campaign.
    let step_exists: bool = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM email_campaign_steps WHERE campaign_id = $1 AND step_order = $2)",
    )
    .bind(id)
    .bind(r.step_order)
    .fetch_one(&s.db)
    .await?;
    if !step_exists {
        return Err(AppError::Validation(format!(
            "Step {} does not exist in this campaign.",
            r.step_order
        )));
    }

    for b in &r.branches {
        match b.condition.as_str() {
            "clicked" | "opened" | "no_open" => {
                let Some(next) = b.next_step_order else {
                    return Err(AppError::Validation(format!(
                        "The '{}' branch needs a step to send next.",
                        b.condition
                    )));
                };
                if next <= r.step_order {
                    return Err(AppError::Validation(format!(
                        "The '{}' branch points back to step {next}. A branch may only move forward.",
                        b.condition
                    )));
                }
                let exists: bool = sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS (SELECT 1 FROM email_campaign_steps WHERE campaign_id = $1 AND step_order = $2)",
                )
                .bind(id)
                .bind(next)
                .fetch_one(&s.db)
                .await?;
                if !exists {
                    return Err(AppError::Validation(format!(
                        "The '{}' branch sends step {next}, which does not exist in this campaign.",
                        b.condition
                    )));
                }
            }
            "replied" => {
                // A reply always stops the sequence; a target here would be advice we never follow.
                if b.next_step_order.is_some() {
                    return Err(AppError::Validation(
                        "A reply stops the sequence — it cannot send another step.".into(),
                    ));
                }
            }
            other => {
                return Err(AppError::Validation(format!(
                    "'{other}' is not a branch condition. Use clicked, opened, no_open or replied."
                )))
            }
        }
    }

    let mut tx = s.db.begin().await?;
    sqlx::query(
        "UPDATE email_campaign_steps SET branch_wait_hours = $1
          WHERE campaign_id = $2 AND step_order = $3",
    )
    .bind(r.wait_hours)
    .bind(id)
    .bind(r.step_order)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM email_campaign_step_branches WHERE campaign_id = $1 AND step_order = $2",
    )
    .bind(id)
    .bind(r.step_order)
    .execute(&mut *tx)
    .await?;
    for b in &r.branches {
        sqlx::query(
            "INSERT INTO email_campaign_step_branches
                 (campaign_id, step_order, condition, next_step_order, label)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(id)
        .bind(r.step_order)
        .bind(&b.condition)
        .bind(b.next_step_order)
        .bind(&b.label)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let body = super::branch::summary(&s.db, tid, id).await?;
    Ok(Json(body))
}

/// DELETE /api/campaigns/{id}/followup/branches/{step_order} — make a step fixed-schedule again.
pub async fn clear_branches(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((id, step_order)): Path<(Uuid, i32)>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    require_campaign(&s.db, tid, id).await?;
    sqlx::query(
        "UPDATE email_campaign_steps SET branch_wait_hours = NULL
          WHERE campaign_id = $1 AND step_order = $2",
    )
    .bind(id)
    .bind(step_order)
    .execute(&s.db)
    .await?;
    sqlx::query(
        "DELETE FROM email_campaign_step_branches WHERE campaign_id = $1 AND step_order = $2",
    )
    .bind(id)
    .bind(step_order)
    .execute(&s.db)
    .await?;
    Ok(Json(
        json!({ "message": "Branch removed — this step runs on its delay again." }),
    ))
}

/// POST /api/campaigns/{id}/followup/run-now — stop waiting on the clock and decide on the next tick.
///
/// A control for the screen, not a second engine: it only brings the due time forward. The runner
/// still makes every decision, so pressing it twice cannot double-send.
pub async fn run_now(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    require_campaign(&s.db, tid, id).await?;
    let moved = sqlx::query(
        "UPDATE email_campaign_enrollments
            SET next_send_at = now()
          WHERE campaign_id = $1 AND status = 'active' AND branch_from_step IS NOT NULL",
    )
    .bind(id)
    .execute(&s.db)
    .await?;
    // Also run this campaign's silence rule now, so "did not open within N hours" can be seen
    // working without waiting for the ten-minute pass. Idempotent: the enrolment writer refuses a
    // second row for the same contact.
    let silent = super::branch::scan_silence_for_campaign(&s.db, tid, id)
        .await
        .unwrap_or(0);
    Ok(Json(json!({
        "decisions_due": moved.rows_affected(),
        "silence_enrolled": silent,
        "message": "Any contact waiting on what they did will be decided on the runner's next pass."
    })))
}

// ──┬─────────────────────────────────────────────
//   │ Engagement triggers — an open/click/reply/silence starts a campaign
//   └─────────────────────────────────────────────

const ENGAGEMENT_TYPES: [&str; 4] = ["opened", "clicked", "replied", "no_open_within"];

/// GET /api/campaigns/{id}/engagement-triggers
pub async fn list_engagement_triggers(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    require_campaign(&s.db, tid, id).await?;
    let rows = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            Option<String>,
            Option<i32>,
            bool,
            chrono::DateTime<chrono::Utc>,
        ),
    >(
        "SELECT id, trigger_type, link_contains, wait_hours, is_active, created_at
           FROM email_campaign_engagement_triggers
          WHERE campaign_id = $1 AND tenant_id = $2
          ORDER BY created_at",
    )
    .bind(id)
    .bind(tid)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({
        "triggers": rows.into_iter().map(|(id, trigger_type, link_contains, wait_hours, is_active, created_at)| json!({
            "id": id,
            "trigger_type": trigger_type,
            "link_contains": link_contains,
            "wait_hours": wait_hours,
            "is_active": is_active,
            "created_at": created_at,
        })).collect::<Vec<_>>()
    })))
}

/// POST /api/campaigns/{id}/engagement-triggers
pub async fn add_engagement_trigger(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<CreateEngagementTriggerRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    require_campaign(&s.db, tid, id).await?;

    if !ENGAGEMENT_TYPES.contains(&r.trigger_type.as_str()) {
        return Err(AppError::Validation(format!(
            "'{}' is not an engagement trigger. Use opened, clicked, replied or no_open_within.",
            r.trigger_type
        )));
    }
    let link = match r.trigger_type.as_str() {
        "clicked" => r
            .link_contains
            .map(|s| crate::security::free_text::strip_nul(&s).trim().to_string())
            .filter(|s| !s.is_empty()),
        _ => None,
    };
    let wait = if r.trigger_type == "no_open_within" {
        let h = r.wait_hours.unwrap_or(24);
        if !(1..=24 * 60).contains(&h) {
            return Err(AppError::Validation(
                "Wait hours must be between 1 and 1440.".into(),
            ));
        }
        Some(h)
    } else {
        None
    };

    // The campaign must be able to send: enrolling into a campaign with no steps is a no-op that
    // looks like a rule and does nothing.
    let steps: i64 =
        sqlx::query_scalar("SELECT count(*) FROM email_campaign_steps WHERE campaign_id = $1")
            .bind(id)
            .fetch_one(&s.db)
            .await?;
    if steps == 0 {
        return Err(AppError::Validation(
            "This campaign has no steps yet, so an engagement trigger would enrol nobody.".into(),
        ));
    }

    let trigger_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO email_campaign_engagement_triggers
             (tenant_id, campaign_id, trigger_type, link_contains, wait_hours)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT DO NOTHING
         RETURNING id",
    )
    .bind(tid)
    .bind(id)
    .bind(&r.trigger_type)
    .bind(&link)
    .bind(wait)
    .fetch_optional(&s.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": trigger_id,
            "message": if trigger_id.is_some() {
                "Trigger added."
            } else {
                "That trigger is already on this campaign."
            }
        })),
    ))
}

/// DELETE /api/campaigns/engagement-triggers/{trigger_id}
pub async fn remove_engagement_trigger(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(trigger_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let deleted = sqlx::query(
        "DELETE FROM email_campaign_engagement_triggers
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(trigger_id)
    .bind(tid)
    .execute(&s.db)
    .await?;
    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound("Trigger not found".into()));
    }
    Ok(Json(json!({ "message": "Trigger removed" })))
}

// ──┬─────────────────────────────────────────────
//   │ A WON DEAL ASKS FOR A REVIEW (kanban t_a43781bc)
//   └─────────────────────────────────────────────

/// The review address must be a real web destination: a space or a bare "trustpilot" is not
/// something a mail client can open, and a button that goes nowhere is worse than no sequence.
fn validate_review_url(raw: &str) -> Result<String, AppError> {
    let url = crate::security::free_text::strip_nul(raw)
        .trim()
        .to_string();
    if url.is_empty() {
        return Err(AppError::Validation(
            "A review request needs the web address where reviews are left.".into(),
        ));
    }
    if url.len() > 500 {
        return Err(AppError::Validation(
            "That review address is too long (500 characters maximum).".into(),
        ));
    }
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err(AppError::Validation(
            "The review address must start with https:// — paste the full web address of the page \
             where customers leave a review."
                .into(),
        ));
    }
    if url.chars().any(char::is_whitespace) {
        return Err(AppError::Validation(
            "The review address contains a space — paste the address exactly as the browser shows it."
                .into(),
        ));
    }
    Ok(url)
}

/// POST /api/campaigns/review-request — build "ask, wait, remind once" in one call.
///
/// It writes the SAME rows a manual build would (a campaign, two steps, the deal-won trigger), so
/// there is no second kind of sequence in the product: the runner, the reply-stop and the per-campaign
/// opt-out all apply because nothing here bypasses them.
pub async fn review_request(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateReviewRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let uid = parse_user(&c);

    let review_url = validate_review_url(&r.review_url)?;

    let wait_days = r.wait_days.unwrap_or(3);
    if !(1..=30).contains(&wait_days) {
        return Err(AppError::Validation(
            "Wait days must be between 1 and 30 — it is the gap before the single reminder.".into(),
        ));
    }

    let name = match r.name.as_deref() {
        Some(raw) => crate::security::free_text::single_line(raw, "Campaign name", 200)?,
        None => "Review request".to_string(),
    };

    let ask_subject = match r.ask_subject.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            crate::security::free_text::single_line(raw, "Ask subject", 200)?
        }
        _ => "{{first_name}}, how did we do?".to_string(),
    };
    let ask_body = match r.ask_body.as_deref() {
        Some(raw) if !raw.trim().is_empty() => crate::security::free_text::strip_nul(raw),
        _ => "Hi {{first_name}},\n\n\
              Thank you for choosing {{brand_name}} — it was a pleasure working with you.\n\n\
              If you have a minute, a short review would help other people decide whether we are the \
              right fit:\n\n{{review_link}}\n\n\
              Thank you,\n{{brand_name}}"
            .to_string(),
    };
    let reminder_subject = match r.reminder_subject.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            crate::security::free_text::single_line(raw, "Reminder subject", 200)?
        }
        _ => "A quick reminder from {{brand_name}}".to_string(),
    };
    let reminder_body = match r.reminder_body.as_deref() {
        Some(raw) if !raw.trim().is_empty() => crate::security::free_text::strip_nul(raw),
        _ => "Hi {{first_name}},\n\n\
              A quick nudge in case my last note got buried — if you have a spare minute, a review \
              is genuinely useful to a small business like ours.\n\n{{review_link}}\n\n\
              Thanks again,\n{{brand_name}}\n\n\
              If you would rather not receive this again, use the unsubscribe link at the bottom of \
              this message and it stops."
            .to_string(),
    };

    let campaign_id = Uuid::new_v4();
    let mut tx = s.db.begin().await?;

    let campaign = sqlx::query_as::<_, EmailCampaign>(
        r#"INSERT INTO email_campaigns
             (id, tenant_id, name, description, status, created_by, enrol_on_deal_won, review_url)
           VALUES ($1, $2, $3, $4, 'active', $5, true, $6)
           RETURNING *"#,
    )
    .bind(campaign_id)
    .bind(tid)
    .bind(&name)
    .bind("Ask for a review after a won deal — one ask, one reminder, and a reply stops it.")
    .bind(uid)
    .bind(&review_url)
    .fetch_one(&mut *tx)
    .await?;

    // Step 1 sends on the day the deal is won; step 2 is the single reminder after `wait_days`.
    let steps = [
        (
            1i32,
            "review-request-ask",
            ask_subject.as_str(),
            ask_body.as_str(),
            0i32,
            "Ask for the review — one warm sentence and the review link.",
        ),
        (
            2i32,
            "review-request-reminder",
            reminder_subject.as_str(),
            reminder_body.as_str(),
            wait_days,
            "One reminder for a customer who has not reviewed yet.",
        ),
    ];
    let mut created_steps = Vec::new();
    for (order, template_name, subject, body, delay, purpose) in steps {
        let step = sqlx::query_as::<_, CampaignStep>(
            r#"INSERT INTO email_campaign_steps
                 (id, campaign_id, step_order, template_name, subject, body, delay_days, purpose)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *"#,
        )
        .bind(Uuid::new_v4())
        .bind(campaign_id)
        .bind(order)
        .bind(template_name)
        .bind(subject)
        .bind(body)
        .bind(delay)
        .bind(purpose)
        .fetch_one(&mut *tx)
        .await?;
        created_steps.push(step);
    }

    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "campaign": campaign,
            "steps": created_steps,
            "enrol_on_deal_won": true,
            "review_url": review_url,
            "message": "Ready. Every contact whose deal you close as won is asked once; a reply stops \
                        it, and a single reminder follows after the wait.",
        })),
    ))
}

#[derive(Debug, serde::Deserialize)]
pub struct PreviewQuery {
    /// Which step to render (1 = the ask, 2 = the reminder). Defaults to 1.
    pub step: Option<i32>,
    /// Whose merge fields to bind. Omitted = the workspace's most recent contact with an address,
    /// so an operator can look before a single deal is closed.
    pub contact_id: Option<Uuid>,
}

/// GET /api/campaigns/{id}/preview — the message the runner WOULD send, rendered by the runner's own
/// renderer (`campaigns::render`), with the compliance footer the mail gate appends.
///
/// This exists because "what will they get?" has to be answerable before anybody's deal is closed.
/// It is a read: nothing is queued, nothing is sent, no enrolment row is written.
pub async fn preview(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Query(q): Query<PreviewQuery>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    require_campaign(&s.db, tid, id).await?;

    let step_order = q.step.unwrap_or(1);
    let contact_id = match q.contact_id {
        Some(cid) => cid,
        None => sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM contacts
              WHERE tenant_id = $1 AND email IS NOT NULL AND email <> ''
              ORDER BY created_at DESC LIMIT 1",
        )
        .bind(tid)
        .fetch_optional(&s.db)
        .await?
        .ok_or(AppError::Validation(
            "There is nobody to preview the message for yet — add a contact first.".into(),
        ))?,
    };

    let rendered = super::render::render_step(&s.db, tid, id, step_order, contact_id)
        .await?
        .ok_or(AppError::NotFound(
            "That step, or that contact, is not on this campaign.".into(),
        ))?;

    // The footer is not part of the template: `deliver` appends it at send time from the workspace's
    // compliance gate. Rendering it here too is what makes the preview the mail and not a mock-up.
    let to = sqlx::query_scalar::<_, Option<String>>(
        "SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .flatten()
    .unwrap_or_default();
    let gate =
        crate::mail_compliance::gate(&s.db, tid, &to, crate::mail_compliance::CLASS_BULK).await;

    let mut text = rendered.text;
    let mut html = rendered.html;
    if !gate.footer_text.is_empty() {
        text.push_str(&gate.footer_text);
        html.push_str(&gate.footer_html);
    }

    // ── THE SENDER THIS PREVIEW WOULD LEAVE AS (kanban t_198daf74) ────────────────────────────────
    // The mailer resolves the From identity at send from the campaign's own choice, else the workspace
    // identity (the automation lane's `noreply@mg.<main domain>` under the workspace display name).
    // The preview reports the SAME two answers, from the same row and the same helper, so a screen
    // cannot show one sender and the inbox receive another.
    let (camp_from_address, camp_from_name): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT from_address, from_name FROM email_campaigns WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .unwrap_or((None, None));
    let username_from_name = sqlx::query_scalar::<_, Option<String>>(
        "SELECT settings->'communications'->>'from_name' FROM tenants WHERE id = $1",
    )
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .flatten()
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
    let branding_from_name = crate::branding::identity(&s.db, tid).await.email_from;
    let campaign_named = camp_from_address.is_some() || camp_from_name.is_some();
    let effective_from = match &camp_from_address {
        Some(a) => a.clone(),
        None => match crate::communications::providers::account_automation_domain(&s.db, tid).await
        {
            Some(dom) => format!("noreply@{dom}"),
            None => String::new(),
        },
    };
    let effective_from_name = match &camp_from_name {
        Some(n) => Some(n.clone()),
        None => username_from_name
            .clone()
            .or_else(|| Some(branding_from_name).filter(|n| !n.trim().is_empty())),
    };
    let domain_ok = match camp_from_address
        .as_deref()
        .and_then(crate::sender_identity::address_domain)
    {
        Some(d) => Some(crate::sender_identity::domain_verified(&s.db, tid, &d).await),
        None => None,
    };

    Ok(Json(json!({
        "step_order": rendered.step_order,
        "subject": rendered.subject,
        "text": text,
        "html": html,
        "brand_name": rendered.brand_name,
        "logo_url": rendered.logo_url,
        "review_link": rendered.review_link,
        "contact_id": contact_id,
        "would_be_blocked": gate.blocked.is_some(),
        "blocked_reason": gate.blocked,
        "sender": {
            "from_address": camp_from_address,
            "from_name": camp_from_name,
            "source": if campaign_named { "campaign" } else { "workspace" },
            "effective_from": effective_from,
            "effective_from_name": effective_from_name,
            "domain_verified": domain_ok,
        },
    })))
}

fn parse_tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::from_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn parse_user(c: &Claims) -> Option<Uuid> {
    Uuid::from_str(&c.sub).ok()
}

// ── IncentiveSwift campaigns picked into a step (kanban t_e85434ec) ───────────────────────────
//
// A picked campaign is stored as ONE row in `campaign_step_campaign_links` (the campaign ID, never
// a URL) plus the placeholder `{{incentiveswift_campaign:<row id>}}` in the step body. The link
// behaviour (click tag(s), automation) is the SAME tracked-link row `/api/incentiveswift/campaign-links`
// edits — one link model.

/// The step must belong to the caller's workspace; answers its campaign id.
async fn step_owned(s: &AppState, tid: Uuid, step_id: Uuid) -> Result<Uuid, AppError> {
    let campaign_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT campaign_id FROM email_campaign_steps WHERE id = $1 AND tenant_id = $2",
    )
    .bind(step_id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?;
    campaign_id.ok_or_else(|| AppError::NotFound("Campaign step not found".into()))
}

fn step_link_json(
    row: (Uuid, Uuid, Option<String>),
    campaign: Option<&crate::incentiveswift::client::Campaign>,
    link: Option<Value>,
) -> Value {
    let (id, campaign_id, custom_text) = row;
    json!({
        "id": id,
        "token": crate::incentiveswift::render::token(id),
        "campaign_id": campaign_id,
        "custom_text": custom_text,
        "campaign": campaign.map(|c| json!({
            "id": c.id, "name": c.name, "url": c.url, "status": c.status, "ends_at": c.ends_at,
            "ended": !crate::incentiveswift::client::is_live(c, Utc::now()),
        })),
        "link": link,
    })
}

/// GET /api/campaigns/steps/:step_id/campaign-links — every campaign link of one step, with the
/// current campaign name/URL and its link box.
pub async fn list_step_campaign_links(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(step_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let campaign_id = step_owned(&s, tid, step_id).await?;
    let campaign_name: String =
        sqlx::query_scalar("SELECT name FROM email_campaigns WHERE id = $1 AND tenant_id = $2")
            .bind(campaign_id)
            .bind(tid)
            .fetch_optional(&s.db)
            .await?
            .unwrap_or_default();
    let rows: Vec<(Uuid, Uuid, Option<String>)> = sqlx::query_as(
        "SELECT id, incentiveswift_campaign_id, custom_text \
           FROM campaign_step_campaign_links \
          WHERE tenant_id = $1 AND step_id = $2 ORDER BY created_at ASC",
    )
    .bind(tid)
    .bind(step_id)
    .fetch_all(&s.db)
    .await?;
    let listed = crate::incentiveswift::client::live_or_saved(&s.db, tid).await?;
    let now = Utc::now();
    let mut out = Vec::new();
    for (id, cid, _custom) in rows {
        let campaign = listed.campaigns.iter().find(|x| x.id == cid);
        let link = match sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM tracked_links WHERE tenant_id = $1 AND incentiveswift_campaign_id = $2",
        )
        .bind(tid)
        .bind(cid)
        .fetch_optional(&s.db)
        .await?
        {
            Some(link_id) => crate::incentiveswift::handlers::link_box(&s, tid, link_id)
                .await
                .ok(),
            None => None,
        };
        let mut row = step_link_json((id, cid, None), campaign, link);
        let custom: Option<String> = sqlx::query_scalar(
            "SELECT custom_text FROM campaign_step_campaign_links WHERE id = $1 AND tenant_id = $2",
        )
        .bind(id)
        .bind(tid)
        .fetch_optional(&s.db)
        .await?
        .flatten();
        row["custom_text"] = json!(custom);
        // The words the email shows: the operator's own text, else the campaign's CURRENT name.
        row["text"] = json!(custom
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .or_else(|| campaign.map(|x| x.name.clone()))
            .unwrap_or_default());
        let _ = now;
        out.push(row);
    }
    Ok(Json(json!({
        "campaign_name": campaign_name,
        "links": out,
        "stale": listed.stale,
        "cached_at": listed.cached_at,
        "live_error": listed.live_error,
    })))
}

#[derive(Debug, Deserialize)]
pub struct AddStepCampaignLink {
    pub campaign_id: String,
    #[serde(default)]
    pub custom_text: Option<String>,
}

/// POST /api/campaigns/steps/:step_id/campaign-links — pick a campaign into this step.
pub async fn add_step_campaign_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(step_id): Path<Uuid>,
    Json(r): Json<AddStepCampaignLink>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    step_owned(&s, tid, step_id).await?;
    let campaign_id = Uuid::parse_str(r.campaign_id.trim())
        .map_err(|_| AppError::Validation("That campaign id is not a campaign.".into()))?;
    if crate::incentiveswift::client::connection(&s.db, tid)
        .await?
        .is_none()
    {
        return Err(AppError::Validation(
            "Connect IncentiveSwift first — only a connected account's campaigns can be picked."
                .into(),
        ));
    }
    // THE TENANCY CHECK: the campaign must be one of THIS workspace's own connected account's.
    let listed = crate::incentiveswift::client::live_or_saved(&s.db, tid).await?;
    let Some(campaign) = listed.campaigns.iter().find(|x| x.id == campaign_id) else {
        return Err(AppError::NotFound(
            "That campaign is not one of this account's IncentiveSwift campaigns.".into(),
        ));
    };
    if !crate::incentiveswift::client::is_live(campaign, Utc::now()) {
        return Err(AppError::Validation(format!(
            "The IncentiveSwift campaign '{}' has ended, so it cannot be added to a message.",
            campaign.name
        )));
    }
    let custom: Option<String> = r
        .custom_text
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| t.chars().take(200).collect());
    let link_row: (Uuid, Uuid, Option<String>) = sqlx::query_as(
        "INSERT INTO campaign_step_campaign_links \
            (id, tenant_id, step_id, incentiveswift_campaign_id, custom_text) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id, incentiveswift_campaign_id, custom_text",
    )
    .bind(Uuid::new_v4())
    .bind(tid)
    .bind(step_id)
    .bind(campaign.id)
    .bind(&custom)
    .fetch_one(&s.db)
    .await?;
    let link_box = crate::incentiveswift::handlers::ensure_campaign_link(&s, tid, campaign).await?;
    let mut out = step_link_json(link_row, Some(campaign), Some(link_box));
    out["text"] = json!(out["custom_text"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| campaign.name.clone()));
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct UpdateStepCampaignLink {
    #[serde(default)]
    pub custom_text: Option<String>,
    #[serde(default)]
    pub tag_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    pub tag_names: Option<Vec<String>>,
    #[serde(default)]
    pub automation_rule_id: Option<String>,
}

/// PATCH|PUT /api/campaigns/campaign-links/:id — edit the words shown + the link box (tag(s),
/// automation). The link box write goes through the SAME `update_link_core` as every tracked link.
pub async fn update_step_campaign_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateStepCampaignLink>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let row: Option<(Uuid, Uuid, Option<String>)> = sqlx::query_as(
        "SELECT id, incentiveswift_campaign_id, custom_text \
           FROM campaign_step_campaign_links WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?;
    let Some((id, campaign_id, old_custom)) = row else {
        return Err(AppError::NotFound("Campaign link not found".into()));
    };
    let mut custom = old_custom;
    if let Some(raw) = r.custom_text.as_deref() {
        let t = raw.trim();
        custom = if t.is_empty() {
            None
        } else {
            Some(t.chars().take(200).collect())
        };
        sqlx::query(
            "UPDATE campaign_step_campaign_links SET custom_text = $2 WHERE id = $1 AND tenant_id = $3",
        )
        .bind(id)
        .bind(&custom)
        .bind(tid)
        .execute(&s.db)
        .await?;
    }
    let wants_link_edit =
        r.tag_ids.is_some() || r.tag_names.is_some() || r.automation_rule_id.is_some();
    let mut link_box: Option<Value> = None;
    if wants_link_edit {
        let link_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM tracked_links WHERE tenant_id = $1 AND incentiveswift_campaign_id = $2",
        )
        .bind(tid)
        .bind(campaign_id)
        .fetch_optional(&s.db)
        .await?;
        let Some(link_id) = link_id else {
            return Err(AppError::NotFound(
                "The campaign's link is not set up yet — pick the campaign again.".into(),
            ));
        };
        let req = crate::tracked_links::models::UpdateTrackedLinkRequest {
            target_url: None,
            label: None,
            link_kind: None,
            tag_ids: r.tag_ids,
            tag_names: r.tag_names,
            topic: None,
            category: None,
            automation_rule_id: r.automation_rule_id,
            completion_tag_id: None,
            completion_after_clicks: None,
            bot_filter: None,
        };
        crate::tracked_links::handlers::update_link_core(&s, tid, link_id, req).await?;
        link_box = crate::incentiveswift::handlers::link_box(&s, tid, link_id)
            .await
            .ok();
    } else if let Some(link_id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM tracked_links WHERE tenant_id = $1 AND incentiveswift_campaign_id = $2",
    )
    .bind(tid)
    .bind(campaign_id)
    .fetch_optional(&s.db)
    .await?
    {
        link_box = crate::incentiveswift::handlers::link_box(&s, tid, link_id)
            .await
            .ok();
    }
    let listed = crate::incentiveswift::client::live_or_saved(&s.db, tid).await?;
    let campaign = listed.campaigns.iter().find(|x| x.id == campaign_id);
    let mut out = step_link_json((id, campaign_id, custom.clone()), campaign, link_box);
    out["text"] = json!(custom
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .or_else(|| campaign.map(|x| x.name.clone()))
        .unwrap_or_default());
    Ok(Json(out))
}

/// DELETE /api/campaigns/campaign-links/:id — remove one picked campaign from the step (the
/// tracked link row stays, so its clicks and tags are kept).
pub async fn delete_step_campaign_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = parse_tenant(&c)?;
    let done =
        sqlx::query("DELETE FROM campaign_step_campaign_links WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tid)
            .execute(&s.db)
            .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::NotFound("Campaign link not found".into()));
    }
    Ok(Json(json!({"message": "Removed", "id": id})))
}
