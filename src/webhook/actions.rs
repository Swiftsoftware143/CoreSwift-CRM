//! Webhook action router — maps action strings to actual database queries
//!
//! Each action corresponds to one or more CRM Swift features.
//! This is the glue that lets n8n and Hermes call any
//! endpoint through a single webhook.

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::sql_json::{row_json, row_json_dml};

/// Why a webhook action failed, and what the CALLER may do about it.
///
/// One `String` used to answer every failure with HTTP 400 (`webhook::handlers`), so an
/// automation caller could not tell `native.connect` refusing an operator-only app (a
/// PERMANENT decision) from a payload it had malformed (its own bug, fixable) — n8n retried
/// the permission refusal for ever and a monitor could not tell a designed refusal from a
/// dead action. The two classes are now distinct: a refusal is 403, a bad request is 400.
/// Anything the caller cannot repair by changing the request keeps its old status, so no
/// existing caller's behaviour changes except for the permission refusals.
#[derive(Debug)]
pub enum ActionError {
    /// The request is wrong: unknown action, missing field, failed connection test.
    BadRequest(String),
    /// The caller may not perform this action at all — access level, ownership, plan gate.
    /// Retrying the identical request can never succeed; the caller must change WHAT it asks.
    Forbidden(String),
}

impl ActionError {
    pub fn status(&self) -> u16 {
        match self {
            ActionError::BadRequest(_) => 400,
            ActionError::Forbidden(_) => 403,
        }
    }
    /// False for both: neither a malformed request nor a refusal is fixed by repeating it.
    pub fn retryable(&self) -> bool {
        false
    }
    pub fn message(&self) -> &str {
        match self {
            ActionError::BadRequest(m) | ActionError::Forbidden(m) => m,
        }
    }
}

impl From<String> for ActionError {
    fn from(m: String) -> Self {
        ActionError::BadRequest(m)
    }
}
impl From<&str> for ActionError {
    fn from(m: &str) -> Self {
        ActionError::BadRequest(m.to_string())
    }
}

/// Route a webhook action to the correct handler.
/// Returns (status_code, response_body_json).
pub async fn route_action(
    db: &PgPool,
    tenant_id: Uuid,
    action: &str,
    params: Option<&serde_json::Value>,
    data: Option<&serde_json::Value>,
) -> Result<(i32, serde_json::Value), ActionError> {
    let start = std::time::Instant::now();

    let result = match action {
        // ── Contacts ──
        "contacts.list" => {
            let limit = params
                .and_then(|p| p.get("limit").and_then(|v| v.as_i64()))
                .unwrap_or(50);
            let offset = params
                .and_then(|p| p.get("offset").and_then(|v| v.as_i64()))
                .unwrap_or(0);
            // Aggregate to ONE json column. Selecting 8 columns into a 1-tuple cannot
            // decode ("mismatched types") — this endpoint returned 400 for every tenant.
            let row = sqlx::query_as::<_, (serde_json::Value,)>(
                "SELECT COALESCE(json_agg(t), '[]'::json) FROM (SELECT id, first_name, last_name, email, phone, company_id, score, created_at FROM contacts WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT $2 OFFSET $3) t"
            )
            .bind(tenant_id).bind(limit as i32).bind(offset as i32)
            .fetch_one(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            let total = row.0.as_array().map(|a| a.len()).unwrap_or(0);
            Ok((200, json!({"contacts": row.0, "total": total})))
        }
        "contacts.create" => {
            let body = data.ok_or("data required")?;
            let id = Uuid::new_v4();
            let first = body
                .get("first_name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let last = body.get("last_name").and_then(|v| v.as_str()).unwrap_or("");
            let email = body.get("email").and_then(|v| v.as_str()).unwrap_or("");
            let phone = body.get("phone").and_then(|v| v.as_str());
            // WARM-ELIGIBILITY (kanban t_651d821d, G4): a webhook action creates a contact from an
            // outside system. The consent layer answers before the row exists (shadow: log only).
            let gate_email = if email.trim().is_empty() {
                None
            } else {
                Some(email)
            };
            if let Some(sentence) = crate::consent_layer::warm_gate(
                db,
                tenant_id,
                gate_email,
                phone,
                "webhook-contacts-create",
            )
            .await
            {
                return Err(ActionError::Forbidden(sentence));
            }
            sqlx::query(
                "INSERT INTO contacts (id, tenant_id, first_name, last_name, email, phone) VALUES ($1, $2, $3, $4, $5, $6)"
            )
            .bind(id).bind(tenant_id).bind(first).bind(last).bind(email).bind(phone)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            // An automation/webhook created this person (kanban t_7da77ddf): the channel is `API`
            // unless the action's body names one in the source vocabulary.
            let channel = body.get("source").and_then(|v| v.as_str()).unwrap_or("API");
            if let Err(e) = crate::contacts::source::record(db, tenant_id, id, channel).await {
                tracing::warn!(error = %e, "webhook action source could not be recorded");
            }
            Ok((201, json!({"id": id, "created": true})))
        }
        "contacts.get" => {
            let id = params
                .and_then(|p| p.get("id").and_then(|v| v.as_str()))
                .ok_or("contact id required")?;
            let uid = Uuid::parse_str(id).map_err(|_| "invalid uuid".to_string())?;
            let contact = sqlx::query_scalar::<_, serde_json::Value>(&row_json!(
                "SELECT * FROM contacts WHERE id = $1 AND tenant_id = $2",
            ))
            .bind(uid)
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            .map_err(|e| format!("DB error: {}", e))?
            .ok_or("contact not found".to_string())?;
            Ok((200, contact))
        }
        // Same contract as the app's own `PUT /api/contacts/:id` (src/contacts/handlers.rs::update):
        // same field set, same blank-vs-omitted normalisation (NULL = not mentioned -> keep,
        // blank = clear -> NULL, because idx_contacts_tenant_email is a UNIQUE ... WHERE email IS
        // NOT NULL partial index), same company/duplicate guards. Allow-listed for every tenant
        // while route_action() had no arm for it (t_e041e281).
        "contacts.update" => {
            let body = data.ok_or("data required")?;
            let id = body
                .get("id")
                .and_then(|v| v.as_str())
                .or_else(|| params.and_then(|p| p.get("id").and_then(|v| v.as_str())))
                .ok_or("contact id required")?;
            let cid = Uuid::parse_str(id).map_err(|_| "invalid uuid".to_string())?;

            let s = |k: &str| body.get(k).and_then(|v| v.as_str());
            let email = s("email");
            let phone = s("phone");
            let first_name = s("first_name");
            let last_name = s("last_name");
            let job_title = s("title");
            let gender = s("gender");
            let address_line1 = s("address_line1");
            let address_line2 = s("address_line2");
            let city = s("city");
            let state = s("state");
            let postal_code = s("postal_code");
            let country = s("country");
            let notes = s("notes");
            let company = s("company");
            let is_active = body.get("is_active").and_then(|v| v.as_bool());
            let company_id = match body.get("company_id").and_then(|v| v.as_str()) {
                Some(v) => Some(Uuid::parse_str(v).map_err(|_| "invalid company_id".to_string())?),
                None => None,
            };

            // A company that is not this tenant's must not be re-pointed at (404, not a FK 500
            // and not a silently stored dangling reference) — same gate as the route.
            if let Some(co) = company_id {
                let ok = crate::contacts::company_of_tenant(db, co, tenant_id)
                    .await
                    .map_err(|e| format!("DB error: {}", e))?;
                if !ok {
                    return Ok((
                        404,
                        json!({"updated": false,
                               "error": format!("Company {} not found for this tenant", co)}),
                    ));
                }
            }

            let dup: i64 = match email {
                Some(e) if !e.is_empty() => sqlx::query_scalar(
                    "SELECT COUNT(*) FROM contacts WHERE tenant_id = $1 AND email = $2 AND id <> $3",
                )
                .bind(tenant_id)
                .bind(e)
                .bind(cid)
                .fetch_one(db)
                .await
                .map_err(|e| format!("DB error: {}", e))?,
                _ => 0,
            };
            if dup > 0 {
                return Ok((
                    409,
                    json!({"updated": false,
                           "error": "Another contact with this email already exists"}),
                ));
            }

            let contact = sqlx::query_scalar::<_, serde_json::Value>(&row_json_dml!(
                r#"UPDATE contacts SET
                    email = CASE WHEN $1 IS NULL THEN email ELSE NULLIF(btrim($1), '') END,
                    phone = CASE WHEN $2 IS NULL THEN phone ELSE NULLIF(btrim($2), '') END,
                    first_name = COALESCE($3, first_name),
                    last_name = COALESCE($4, last_name),
                    title = COALESCE($5, title),
                    company_id = COALESCE($6, company_id),
                    gender = COALESCE($7, gender),
                    address_line1 = COALESCE($8, address_line1),
                    address_line2 = COALESCE($9, address_line2),
                    city = COALESCE($10, city),
                    state = COALESCE($11, state),
                    postal_code = COALESCE($12, postal_code),
                    country = COALESCE($13, country),
                    notes = COALESCE($14, notes),
                    company = CASE WHEN $15 IS NULL THEN company ELSE NULLIF(btrim($15), '') END,
                    is_active = COALESCE($16, is_active),
                    updated_at = NOW()
                   WHERE id = $17 AND tenant_id = $18
                   RETURNING *"#,
            ))
            .bind(email)
            .bind(phone)
            .bind(first_name)
            .bind(last_name)
            .bind(job_title)
            .bind(company_id)
            .bind(gender)
            .bind(address_line1)
            .bind(address_line2)
            .bind(city)
            .bind(state)
            .bind(postal_code)
            .bind(country)
            .bind(notes)
            .bind(company)
            .bind(is_active)
            .bind(cid)
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            .map_err(|e| format!("DB error: {}", e))?;

            match contact {
                Some(c) => Ok((200, json!({"updated": true, "contact": c}))),
                None => Ok((404, json!({"updated": false, "error": "contact not found"}))),
            }
        }

        // ── Tags ──
        "tags.list" => {
            let tags = sqlx::query_scalar::<_, serde_json::Value>(&row_json!(
                "SELECT id, name, color, category_id FROM tags WHERE tenant_id = $1 ORDER BY name",
            ))
            .bind(tenant_id)
            .fetch_all(db)
            .await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"tags": tags})))
        }
        "tags.assign" => {
            let body = data.ok_or("data required")?;
            let contact_id = body
                .get("contact_id")
                .and_then(|v| v.as_str())
                .ok_or("contact_id required")?;
            let tag_id = body
                .get("tag_id")
                .and_then(|v| v.as_str())
                .ok_or("tag_id required")?;
            let cid = Uuid::parse_str(contact_id).map_err(|_| "invalid contact_id".to_string())?;
            let tid = Uuid::parse_str(tag_id).map_err(|_| "invalid tag_id".to_string())?;
            let res = sqlx::query(
                "INSERT INTO tag_assignments (id, tenant_id, entity_type, entity_id, tag_id) VALUES ($1, $2, 'contact', $3, $4) ON CONFLICT DO NOTHING"
            )
            .bind(Uuid::new_v4()).bind(tenant_id).bind(cid).bind(tid)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            // A TagAdded event is a tag assignment coming INTO EXISTENCE, so the fan-out is gated on
            // the row actually being inserted. `ON CONFLICT DO NOTHING` makes a repeat assign a
            // silent no-op, and the app's own route answers 409 Duplicate on that same repeat and
            // fires nothing (src/tags/handlers.rs::assign_tag) — the response body here is left
            // byte-identical. Before this, a tag assigned through a tenant's webhook token fired no
            // TagAdded rule at all while both routes and tags.unassign did (kanban t_4e820d00).
            if res.rows_affected() > 0 {
                crate::automation::engine::fire_tag_trigger(
                    db, tenant_id, "contact", cid, tid, "TagAdded",
                )
                .await;
            }
            Ok((200, json!({"assigned": true})))
        }
        // Inverse of tags.assign above — the app's own route is `DELETE /api/tags/assign/:id`
        // (src/tags/handlers.rs::unassign_tag, documented in public/guide.html). Allow-listed for
        // every tenant while route_action() had no arm for it (t_e041e281).
        "tags.unassign" => {
            let body = data.ok_or("data required")?;
            let g = |k: &str| {
                body.get(k)
                    .and_then(|v| v.as_str())
                    .or_else(|| params.and_then(|p| p.get(k).and_then(|v| v.as_str())))
            };
            let contact_id = g("contact_id").ok_or("contact_id required")?;
            let tag_id = g("tag_id").ok_or("tag_id required")?;
            let cid = Uuid::parse_str(contact_id).map_err(|_| "invalid contact_id".to_string())?;
            let tid = Uuid::parse_str(tag_id).map_err(|_| "invalid tag_id".to_string())?;
            let res = sqlx::query(
                "DELETE FROM tag_assignments WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = $2 AND tag_id = $3"
            )
            .bind(tenant_id).bind(cid).bind(tid)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            if res.rows_affected() == 0 {
                Ok((
                    404,
                    json!({"unassigned": false, "error": "no such tag assignment"}),
                ))
            } else {
                // Same automation fan-out as the app's own unassign route, so a removal driven
                // through the webhook behaves like one made in the UI.
                crate::automation::engine::fire_tag_trigger(
                    db,
                    tenant_id,
                    "contact",
                    cid,
                    tid,
                    "TagRemoved",
                )
                .await;
                Ok((200, json!({"unassigned": true})))
            }
        }

        // ── Lists ──
        "lists.list" => {
            let lists = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, name, list_type, created_at FROM lists WHERE tenant_id = $1 ORDER BY name")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"lists": lists})))
        }
        "lists.members" => {
            let list_id = params
                .and_then(|p| p.get("id").and_then(|v| v.as_str()))
                .ok_or("list id required")?;
            let lid = Uuid::parse_str(list_id).map_err(|_| "invalid uuid".to_string())?;
            let members = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT c.id, c.first_name, c.last_name, c.email FROM list_members lm JOIN contacts c ON c.id = lm.contact_id WHERE lm.list_id = $1 AND lm.tenant_id = $2")
            )
            .bind(lid).bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"members": members})))
        }

        // ── Pipelines & Opportunities ──
        "pipelines.list" => {
            let pipelines = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT p.id, p.name, COALESCE((SELECT json_agg(json_build_object('id', ps.id, 'name', ps.name, 'color', ps.color, 'position', ps.position, 'probability', ps.probability) ORDER BY ps.position) FROM pipeline_stages ps WHERE ps.pipeline_id = p.id), '[]'::json) AS stages FROM pipelines p WHERE p.tenant_id = $1 ORDER BY p.name")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"pipelines": pipelines})))
        }
        "pipelines.opportunities" => {
            let pipeline_id = params
                .and_then(|p| p.get("pipeline_id").and_then(|v| v.as_str()))
                .ok_or("pipeline_id required")?;
            let pid = Uuid::parse_str(pipeline_id).map_err(|_| "invalid uuid".to_string())?;
            let opportunities = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT o.id, o.name, o.value, o.stage_id, ps.name as stage_name, o.contact_id, o.created_at FROM opportunities o JOIN pipeline_stages ps ON ps.id = o.stage_id WHERE o.pipeline_id = $1 AND o.tenant_id = $2 ORDER BY o.created_at DESC")
            )
            .bind(pid).bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"opportunities": opportunities})))
        }

        // ── Communications ──
        "comms.send" => {
            let body = data.ok_or("data required")?;
            let channel = body
                .get("channel")
                .and_then(|v| v.as_str())
                .unwrap_or("email");
            let to = body
                .get("to")
                .and_then(|v| v.as_str())
                .ok_or("to required")?;
            let subject = body.get("subject").and_then(|v| v.as_str());
            let body_text = body
                .get("body")
                .and_then(|v| v.as_str())
                .ok_or("body required")?;
            let msg_id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO outbound_messages (id, tenant_id, channel, to_address, subject, body) VALUES ($1, $2, $3, $4, $5, $6)"
            )
            .bind(msg_id).bind(tenant_id).bind(channel).bind(to).bind(subject).bind(body_text)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((201, json!({"message_id": msg_id, "queued": true})))
        }
        // Read side of the template store the app serves at `GET /api/comms/templates`
        // (src/communications/handlers.rs::list_templates over message_templates; the admin SPA
        // reads that same route). Allow-listed for every tenant while route_action() had no arm
        // for it (t_e041e281).
        "comms.templates" => {
            let limit = params
                .and_then(|p| p.get("limit").and_then(|v| v.as_i64()))
                .unwrap_or(50);
            let offset = params
                .and_then(|p| p.get("offset").and_then(|v| v.as_i64()))
                .unwrap_or(0);
            let templates = sqlx::query_scalar::<_, serde_json::Value>(&row_json!(
                "SELECT id, name, channel, subject, body, variables, created_at FROM message_templates WHERE tenant_id = $1 ORDER BY name LIMIT $2 OFFSET $3"
            ))
            .bind(tenant_id).bind(limit as i32).bind(offset as i32)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            let total = templates.len();
            Ok((200, json!({"templates": templates, "total": total})))
        }

        // ── Events ──
        "events.ingest" => {
            let body = data.ok_or("data required")?;
            let source = body
                .get("source")
                .and_then(|v| v.as_str())
                .unwrap_or("webhook");
            let event_type = body
                .get("event_type")
                .and_then(|v| v.as_str())
                .ok_or("event_type required")?;
            let payload = body.get("payload").cloned().unwrap_or(json!({}));
            // `events.title` is NOT NULL and this INSERT omitted it, so the statement died on 23502
            // and this action answered 400 for every caller (measured live 2026-09-25, t_2cc3384f).
            // Same derivation as the event-ingest route (src/events/handlers.rs, t_4b6f1a5c).
            let title: String = payload
                .get("title")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("{} from {}", event_type, source))
                .chars()
                .take(255)
                .collect();
            sqlx::query(
                "INSERT INTO events (id, tenant_id, source, event_type, payload, title) VALUES ($1, $2, $3, $4, $5, $6)"
            )
            .bind(Uuid::new_v4()).bind(tenant_id).bind(source).bind(event_type).bind(payload).bind(&title)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((201, json!({"ingested": true, "title": title})))
        }

        // ── AI ──
        "ai.assess" => {
            let contact_id = params
                .and_then(|p| p.get("contact_id").and_then(|v| v.as_str()))
                .ok_or("contact_id required")?;
            let cid = Uuid::parse_str(contact_id).map_err(|_| "invalid uuid".to_string())?;
            // Return basic score info from DB (full AI assessment requires LLM call)
            let score = sqlx::query_scalar::<_, serde_json::Value>(&row_json!(
                "SELECT * FROM scores WHERE contact_id = $1 AND tenant_id = $2",
            ))
            .bind(cid)
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"churn_assessment": score})))
        }
        // AI-compose a follow-up for one contact — the app's own `POST /api/ai/message`
        // (src/ai/handlers.rs::compose_message), which now delegates to `compose_for_contact`,
        // so route and webhook answer from ONE implementation. Uses the tenant's own BYOK
        // provider keys when set and the deterministic local composer otherwise (no platform
        // key is spent). Allow-listed for every tenant while route_action() had no arm for it.
        "ai.compose" => {
            let body = data.or(params).ok_or("data required")?;
            let contact_id = body
                .get("contact_id")
                .and_then(|v| v.as_str())
                .ok_or("contact_id required")?;
            let cid = Uuid::parse_str(contact_id).map_err(|_| "invalid contact_id".to_string())?;
            let context = body
                .get("context")
                .and_then(|v| v.as_str())
                .unwrap_or("retention");
            let channel = body
                .get("channel")
                .and_then(|v| v.as_str())
                .unwrap_or("email");
            let tone = body.get("tone").and_then(|v| v.as_str());
            match crate::ai::handlers::compose_for_contact(
                db, tenant_id, cid, context, channel, tone,
            )
            .await
            {
                Ok(v) => Ok((200, v)),
                Err(e) => Err(ActionError::BadRequest(e.to_string())),
            }
        }
        // Segmentation / campaign recommendation — the app's own `POST /api/ai/recommend`
        // (src/ai/handlers.rs::recommend -> ai::engine::recommend_campaign). That engine is pure
        // SQL over contacts/account_health, so this arm makes no LLM call. Allow-listed for every
        // tenant while route_action() had no arm for it (t_e041e281).
        "ai.recommend" => {
            let goal = data
                .and_then(|d| d.get("campaign_goal").and_then(|v| v.as_str()))
                .or_else(|| params.and_then(|p| p.get("campaign_goal").and_then(|v| v.as_str())))
                .unwrap_or("retention");
            let rec = crate::ai::engine::recommend_campaign(db, tenant_id, goal).await;
            Ok((200, json!(rec)))
        }

        // ── Native Apps ──
        // DECISION (kanban t_2e9b14bd): this arm may only claim `connected` after a test it
        // actually ran — the same rule `native_apps::handlers::connect_app` follows. It used
        // to write `status = 'connected'` with no `last_test_*` at all ("just store the
        // connection intent"), so an automation caller could make the Integration Center
        // show an app as connected and never-tested at the same time, and because the row
        // then existed the tenant's next real connect took the UPDATE arm (the claim was
        // never corrected in between). The alternative — recording intent as a
        // non-connected status — was rejected: `integration_center::overview` reports
        // `connected: (ac.id IS NOT NULL)`, so an untested row would still paint as
        // connected on the hub. Testing first is the only shape where the badge is earned.
        "native.connect" => {
            let body = data.ok_or("data required")?;
            let app_slug = body
                .get("app_slug")
                .and_then(|v| v.as_str())
                .ok_or("app_slug required")?;
            // ACCESS LEVEL FIRST (kanban t_0db782c6): this token names a TENANT, never a person
            // — `automation_webhooks` has no author column — so it carries no role and this arm
            // passes `is_person_admin = false` to the shared rule. An admin-only connector
            // (`adaswift`, `multi-directory`) is platform-operator tooling driven with a
            // platform-held bearer token, so it is refused here BEFORE the connection test: a
            // tenant token must not even make the platform send that credential anywhere. The
            // SPA door (native_apps::handlers::connect_app) calls the same function with the
            // signed-in role and is where an account admin connects these apps. Why this side is
            // the one refused is written on `connectors::connect_refusal`.
            let app = crate::native_apps::connectors::NATIVE_APPS
                .iter()
                .find(|a| a.slug == app_slug)
                .ok_or_else(|| format!("App '{}' not found", app_slug))?;
            if let Some(reason) = crate::native_apps::connectors::connect_refusal(app, false) {
                return Err(ActionError::Forbidden(reason));
            }
            let plaintext = body.get("credentials").ok_or("credentials required")?;
            // Test with the caller's own plaintext, BEFORE anything is stored, and refuse
            // with the same sentence `connect_app` uses so both doors answer alike.
            let (test_ok, test_msg, _latency) =
                crate::native_apps::connectors::test_connection(app_slug, plaintext).await;
            if !test_ok {
                return Err(format!("Connection test failed: {}", test_msg).into());
            }
            // SEAL before storing: this is the SECOND writer of `app_connections.credentials`
            // (the other is `native_apps::handlers::connect_app`), and a credential at rest is
            // sealed on EVERY door or the guard refuses the write (kanban t_a1ada5ef).
            let credentials =
                crate::native_apps::credentials::seal_for_storage(tenant_id, plaintext)
                    .map_err(|e| format!("credentials: {}", e))?;
            // The verdict written here is the one the test just returned ($5), never a
            // literal — `status = 'connected'` and `last_test_ok` therefore cannot disagree.
            sqlx::query(
                "INSERT INTO app_connections (id, tenant_id, app_slug, credentials, status, last_test_at, last_test_ok, error_message) VALUES ($1, $2, $3, $4, 'connected', NOW(), $5, NULL) ON CONFLICT (tenant_id, app_slug) DO UPDATE SET credentials = $4, status = 'connected', last_test_at = NOW(), last_test_ok = $5, error_message = NULL, updated_at = NOW()"
            )
            .bind(Uuid::new_v4()).bind(tenant_id).bind(app_slug).bind(credentials).bind(test_ok)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((
                200,
                json!({"connected": true, "app": app_slug, "last_test_ok": test_ok, "test_result": test_msg}),
            ))
        }
        "native.sync.push" => {
            let body = data.ok_or("data required")?;
            let app_slug = body
                .get("app_slug")
                .and_then(|v| v.as_str())
                .ok_or("app_slug required")?;
            let entity_type = body
                .get("entity_type")
                .and_then(|v| v.as_str())
                .ok_or("entity_type required")?;
            let payload = body.get("payload").ok_or("payload required")?;
            let log_id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO app_sync_logs (id, tenant_id, app_slug, direction, entity_type, status, records_processed, completed_at) VALUES ($1, $2, $3, 'push', $4, 'completed', 1, NOW())"
            )
            .bind(log_id).bind(tenant_id).bind(app_slug).bind(entity_type)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((
                200,
                json!({"sync_id": log_id, "pushed": true, "data": payload}),
            ))
        }
        "native.sync.pull" => {
            let body = data.ok_or("data required")?;
            let app_slug = body
                .get("app_slug")
                .and_then(|v| v.as_str())
                .ok_or("app_slug required")?;
            let entity_type = body
                .get("entity_type")
                .and_then(|v| v.as_str())
                .ok_or("entity_type required")?;
            let log_id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO app_sync_logs (id, tenant_id, app_slug, direction, entity_type, status, records_processed, completed_at) VALUES ($1, $2, $3, 'pull', $4, 'completed', 0, NOW())"
            )
            .bind(log_id).bind(tenant_id).bind(app_slug).bind(entity_type)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"sync_id": log_id, "pull_requested": true})))
        }

        // ── Billing ──
        "billing.plans" => {
            let plans = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, name, slug, description, price_monthly, price_yearly, features, sort_order FROM plans WHERE is_active = true ORDER BY sort_order")
            )
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"plans": plans})))
        }
        "billing.credits" => {
            let credits = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT COALESCE(tp.credit_balance, 0) AS credits_remaining, GREATEST(COALESCE(tp.lifetime_credits, 0) - COALESCE(tp.credit_balance, 0), 0) AS credits_used, COALESCE(p.name, 'free') AS plan_name FROM tenant_plans tp LEFT JOIN plans p ON p.id = tp.plan_id WHERE tp.tenant_id = $1")
            )
            .bind(tenant_id)
            .fetch_optional(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"credits": credits})))
        }

        // ── Automation ──
        "automation.list" => {
            let rules = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, name, trigger_type, action_type, is_active, created_at FROM automation_rules WHERE tenant_id = $1 ORDER BY name")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"automation_rules": rules})))
        }

        // ═══════════════════════════════════════════
        // Directory — Multi-Directory App webhooks
        // ═══════════════════════════════════════════

        // directory.listings — List business listings with filters
        "directory.listings" => {
            let limit = params
                .and_then(|p| p.get("limit").and_then(|v| v.as_i64()))
                .unwrap_or(50);
            let offset = params
                .and_then(|p| p.get("offset").and_then(|v| v.as_i64()))
                .unwrap_or(0);
            let unit = params.and_then(|p| p.get("unit").and_then(|v| v.as_str()));
            let state_filter = params.and_then(|p| p.get("state").and_then(|v| v.as_str()));

            // The statement is ONE of FOUR compile-time literals, chosen by which optional filters
            // are present — never assembled from request data (gate rule 5d / class 14, kanban
            // t_a4cb4ba7; ADASwift's features.rs fix, t_472d6089 §2, is the worked example). The
            // text of each arm is byte-identical to what the old `push_str` builder produced for
            // that combination, so the placeholder numbering and the bind list are unchanged.
            //
            // `listing_base!` / `listing_count_base!` carry the shared prefix ONCE, as literals, so
            // the four arms cannot drift apart.
            macro_rules! listing_base {
                () => {
                    "SELECT bp.id, bp.business_name, bp.unit, bp.current_state, bp.subscription_active, \
                     bp.last_activity_at, bp.created_at, u.email, u.phone, u.first_name, u.last_name FROM business_profiles bp JOIN users u ON u.id = bp.user_id WHERE u.tenant_id = $1"
                };
            }
            macro_rules! listing_count_base {
                () => {
                    "SELECT COUNT(*) as cnt FROM business_profiles bp JOIN users u ON u.id = bp.user_id WHERE u.tenant_id = $1"
                };
            }

            let (sql, count_sql): (&'static str, &'static str) = match (unit, state_filter) {
                (None, None) => (
                    row_json!(concat!(
                        listing_base!(),
                        " ORDER BY bp.last_activity_at DESC NULLS LAST LIMIT $2 OFFSET $3"
                    )),
                    listing_count_base!(),
                ),
                (Some(_), None) => (
                    row_json!(concat!(
                        listing_base!(),
                        " AND bp.unit = $2::business_unit",
                        " ORDER BY bp.last_activity_at DESC NULLS LAST LIMIT $3 OFFSET $4"
                    )),
                    concat!(listing_count_base!(), " AND bp.unit = $2::business_unit"),
                ),
                (None, Some(_)) => (
                    row_json!(concat!(
                        listing_base!(),
                        " AND bp.current_state = $2::user_state",
                        " ORDER BY bp.last_activity_at DESC NULLS LAST LIMIT $3 OFFSET $4"
                    )),
                    concat!(
                        listing_count_base!(),
                        " AND bp.current_state = $2::user_state"
                    ),
                ),
                (Some(_), Some(_)) => (
                    row_json!(concat!(
                        listing_base!(),
                        " AND bp.unit = $2::business_unit",
                        " AND bp.current_state = $3::user_state",
                        " ORDER BY bp.last_activity_at DESC NULLS LAST LIMIT $4 OFFSET $5"
                    )),
                    concat!(
                        listing_count_base!(),
                        " AND bp.unit = $2::business_unit",
                        " AND bp.current_state = $3::user_state"
                    ),
                ),
            };

            let mut binds: Vec<String> = vec![];
            if let Some(u) = unit {
                binds.push(u.to_string());
            }
            if let Some(s) = state_filter {
                binds.push(s.to_string());
            }

            let mut query = sqlx::query_scalar::<_, serde_json::Value>(sql).bind(tenant_id);
            for b in &binds {
                query = query.bind(b);
            }
            query = query.bind(limit as i32).bind(offset as i32);

            let listings = query
                .fetch_all(db)
                .await
                .map_err(|e| format!("DB error: {}", e))?;

            // Also return total count — the same filter binds feed it.
            let mut total_q = sqlx::query_as::<_, (i64,)>(count_sql).bind(tenant_id);
            for b in &binds {
                total_q = total_q.bind(b.clone());
            }
            let total = total_q
                .fetch_one(db)
                .await
                .map_err(|e| format!("DB error: {}", e))?;

            Ok((
                200,
                json!({
                    "listings": listings,
                    "total": total.0,
                    "limit": limit,
                    "offset": offset
                }),
            ))
        }

        // directory.listings.create — Create a new business listing
        "directory.listings.create" => {
            let body = data.ok_or("data required")?;
            let business_name = body
                .get("business_name")
                .and_then(|v| v.as_str())
                .ok_or("business_name required")?;
            let unit = body
                .get("unit")
                .and_then(|v| v.as_str())
                .unwrap_or("directory");
            let user_id_str = body
                .get("user_id")
                .and_then(|v| v.as_str())
                .ok_or("user_id required")?;

            let user_id =
                Uuid::parse_str(user_id_str).map_err(|_| "invalid user_id".to_string())?;
            let profile_id = Uuid::new_v4();
            let state = body
                .get("current_state")
                .and_then(|v| v.as_str())
                .unwrap_or("lead_captured");

            // `unit`/`current_state` are Postgres ENUMs (business_unit / user_state): binding text
            // without a cast made this action answer 400
            // ("column \"unit\" is of type business_unit but expression is of type text") for every
            // caller, measured live 2026-09-25. `tenant_id` is bound too: the webhook token IS the
            // tenant, and without it the row cannot be reached by the FK's ON DELETE CASCADE
            // (business_profiles.user_id has no foreign key at all), so retiring the workspace left
            // the profile behind as an unreachable row (t_9dc0eb64).
            sqlx::query(
                "INSERT INTO business_profiles (id, tenant_id, user_id, business_name, unit, current_state) \
                 VALUES ($1, $2, $3, $4, $5::business_unit, $6::user_state)"
            )
            .bind(profile_id).bind(tenant_id).bind(user_id).bind(business_name).bind(unit).bind(state)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            // Log the creation event
            let _ = sqlx::query(
                "INSERT INTO event_logs (id, business_profile_id, event_name, metadata) VALUES ($1, $2, $3, $4)"
            )
            .bind(Uuid::new_v4())
            .bind(profile_id)
            .bind("directory.listing.created")
            .bind(json!({"business_name": business_name, "unit": unit}))
            .execute(db).await;

            Ok((
                201,
                json!({"id": profile_id, "business_name": business_name, "created": true}),
            ))
        }

        // directory.listings.get — Get listing details
        "directory.listings.get" => {
            let id = params
                .and_then(|p| p.get("id").and_then(|v| v.as_str()))
                .ok_or("listing id (business_profile_id) required")?;
            let profile_id = Uuid::parse_str(id).map_err(|_| "invalid uuid".to_string())?;

            let listing = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT bp.*, u.email, u.phone, u.first_name, u.last_name, u.name as user_name FROM business_profiles bp JOIN users u ON u.id = bp.user_id WHERE bp.id = $1 AND u.tenant_id = $2")
            )
            .bind(profile_id).bind(tenant_id)
            .fetch_optional(db).await
            .map_err(|e| format!("DB error: {}", e))?
            .ok_or("listing not found".to_string())?;

            // Also grab recent event logs
            let events = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, event_name, metadata, created_at FROM event_logs WHERE business_profile_id = $1 ORDER BY created_at DESC LIMIT 20")
            )
            .bind(profile_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            Ok((
                200,
                json!({
                    "listing": listing,
                    "recent_events": events
                }),
            ))
        }

        // directory.listings.update — Update a listing
        "directory.listings.update" => {
            let body = data.ok_or("data required")?;
            let id = params
                .and_then(|p| p.get("id").and_then(|v| v.as_str()))
                .or_else(|| body.get("id").and_then(|v| v.as_str()))
                .ok_or("listing id required")?;
            let profile_id = Uuid::parse_str(id).map_err(|_| "invalid uuid".to_string())?;

            // The statement is a COMPILE-TIME literal. Each updatable column is bound at a fixed
            // slot and wrapped in `COALESCE($n, col)`, so a NULL bind means "leave this column
            // alone" — the meaning a partial body already had. Binds are always supplied, in a fixed
            // order (`COALESCE` does not care how many fields the request carries). That replaces a
            // SET list assembled from the request: a query must not be BUILT at run time (gate
            // rule 5d / class 14, kanban t_a4cb4ba7). `current_state` is the `user_state` ENUM and
            // needs its cast (measured live 2026-09-25, t_2cc3384f).
            let name = body.get("business_name").and_then(|v| v.as_str());
            let state = body.get("current_state").and_then(|v| v.as_str());
            let sub = body.get("subscription_active").and_then(|v| v.as_bool());

            // `stripe_customer_id` — RETIRED (decision, kanban t_b842b6a3). It is NOT a field of a
            // business profile and this action does not store it. WHY IT CANNOT BE STORED:
            // `business_profiles` has no such column in the LIVE database (information_schema, 19
            // columns; `\d` agrees) and `migrations/023`'s `CREATE TABLE IF NOT EXISTS` declares one
            // that can never come into existence, because `migrations/000_baseline_live_schema.sql`
            // creates the table first WITHOUT it — so the declaration and the schema disagree and
            // every caller that passed this field got SQLSTATE 42703
            // (`column "stripe_customer_id" ... does not exist`). The field was inherited scaffolding
            // of the multi-directory (ZaarHub) template: there the value has a real home with readers
            // and writers (multi_directory.directory_tiers.stripe_customer_id,
            // src/handlers/monetization.rs), and CoreSwift already DROPPED the 13 inherited,
            // never-read copies of that schema in migration 095 (t_d3e0bab6) — including
            // `business_subscriptions`, the per-listing subscription table. Nothing in this crate
            // reads or writes a business-profile Stripe customer id (this action was its only
            // mention), and no Stripe path could supply one: the checkout and both provider webhooks
            // were RETIRED 2026-09-25 (t_0fe500d4) and the live DB has no stripe customer column at
            // all outside `slot_bookings`. Adding the column (the other arm) would create write-only
            // data with no reader. The refusal keeps the STATUS every such caller already saw (400)
            // and changes only the message — a raw 42703 becomes the decided answer. A JSON `null` is
            // not a value and stays ignored, exactly as the old `as_str()` read treated it.
            if body
                .get("stripe_customer_id")
                .and_then(|v| v.as_str())
                .is_some()
            {
                return Err(
                    "stripe_customer_id is not a field of a business profile: this action stores \
                     business_name, current_state and subscription_active only"
                        .to_string()
                        .into(),
                );
            }

            // Nothing to do — the same refusal the old builder answered with an empty SET list.
            if name.is_none() && state.is_none() && sub.is_none() {
                return Err("no fields to update".to_string().into());
            }

            const UPDATE_LISTING: &str = "UPDATE business_profiles SET \
                 business_name = COALESCE($1::text, business_name), \
                 current_state = COALESCE($2::user_state, current_state), \
                 subscription_active = COALESCE($3::boolean, subscription_active), \
                 updated_at = NOW() \
                 WHERE id = $4";

            sqlx::query(UPDATE_LISTING)
                .bind(name)
                .bind(state)
                .bind(sub)
                .bind(profile_id)
                .execute(db)
                .await
                .map_err(|e| format!("DB error: {}", e))?;

            // Log the update event. The payload names the columns the caller supplied, in the order
            // the old builder listed them. `stripe_customer_id` can never appear here: it is refused
            // above (see its comment), so no successful call can carry it.
            let mut updated_fields: Vec<&str> = vec![];
            if name.is_some() {
                updated_fields.push("business_name");
            }
            if state.is_some() {
                updated_fields.push("current_state");
            }
            if sub.is_some() {
                updated_fields.push("subscription_active");
            }
            let _ = sqlx::query(
                "INSERT INTO event_logs (id, business_profile_id, event_name, metadata) VALUES ($1, $2, $3, $4)"
            )
            .bind(Uuid::new_v4())
            .bind(profile_id)
            .bind("directory.listing.updated")
            .bind(json!({"updated_fields": updated_fields}))
            .execute(db).await;

            Ok((200, json!({"id": profile_id, "updated": true})))
        }

        // directory.reviews — Pull reviews for a listing
        "directory.reviews" => {
            let id = params
                .and_then(|p| p.get("id").and_then(|v| v.as_str()))
                .ok_or("listing id (business_profile_id) required")?;
            let profile_id = Uuid::parse_str(id).map_err(|_| "invalid uuid".to_string())?;

            // Reviews are stored as event_logs with event_name = 'review.*'
            let reviews = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, event_name, metadata, created_at FROM event_logs WHERE business_profile_id = $1 AND event_name LIKE 'review.%' ORDER BY created_at DESC LIMIT 50")
            )
            .bind(profile_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            // Also look for any review-like metadata in the listing's prepopulated_data
            let prepopulated = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT data, preview_link, source_url FROM prepopulated_data  WHERE entity_id = $1 AND entity_type = 'business_profile' AND data ->> 'review' IS NOT NULL  ORDER BY created_at DESC LIMIT 10")
            )
            .bind(profile_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            Ok((
                200,
                json!({
                    "reviews": reviews,
                    "external_reviews": prepopulated,
                    "total_reviews": reviews.len()
                }),
            ))
        }

        // directory.followups — Check followup status for a listing
        "directory.followups" => {
            let id = params
                .and_then(|p| p.get("id").and_then(|v| v.as_str()))
                .ok_or("listing id (business_profile_id) required")?;
            let profile_id = Uuid::parse_str(id).map_err(|_| "invalid uuid".to_string())?;

            let pending = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, scheduled_for, channel, template_slug, created_at FROM followup_queue  WHERE business_profile_id = $1 AND is_executed = false AND is_cancelled = false  ORDER BY scheduled_for ASC")
            )
            .bind(profile_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            let executed = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, scheduled_for, channel, template_slug, executed_at, created_at FROM followup_queue  WHERE business_profile_id = $1 AND is_executed = true  ORDER BY executed_at DESC NULLS LAST LIMIT 50")
            )
            .bind(profile_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            // Also pull checklist progress if any
            let checklist = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT ci.id, ct.name as template_name, ci.current_stage, ci.completed, ci.started_at, ci.completed_at  FROM checklist_instances ci  JOIN checklist_templates ct ON ct.id = ci.template_id  WHERE ci.tenant_id = $1 AND ci.entity_id = $2  ORDER BY ci.created_at DESC LIMIT 5")
            )
            .bind(tenant_id).bind(profile_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            Ok((
                200,
                json!({
                    "pending_followups": pending,
                    "executed_followups": executed,
                    "checklist_instances": checklist
                }),
            ))
        }

        // directory.analytics — Get directory analytics
        "directory.analytics" => {
            let unit = params.and_then(|p| p.get("unit").and_then(|v| v.as_str()));

            // Total listings by state (summary)
            let state_breakdown = if let Some(u) = unit {
                // `bp.unit` is the `business_unit` ENUM: comparing it to a bare text bind answers
                // `operator does not exist: business_unit = text`, so this action 400'd for every
                // caller that passed a unit (measured live 2026-09-25, t_2cc3384f).
                sqlx::query_scalar::<_, serde_json::Value>(
                    &row_json!("SELECT current_state, COUNT(*) as count FROM business_profiles bp  JOIN users u2 ON u2.id = bp.user_id  WHERE u2.tenant_id = $1 AND bp.unit = $2::business_unit  GROUP BY current_state ORDER BY count DESC")
                )
                .bind(tenant_id).bind(u)
                .fetch_all(db).await
            } else {
                sqlx::query_scalar::<_, serde_json::Value>(
                    &row_json!("SELECT bp.current_state, COUNT(*) as count FROM business_profiles bp  JOIN users u2 ON u2.id = bp.user_id  WHERE u2.tenant_id = $1  GROUP BY bp.current_state ORDER BY count DESC")
                )
                .bind(tenant_id)
                .fetch_all(db).await
            }.map_err(|e| format!("DB error: {}", e))?;

            // Listings by unit
            let unit_breakdown = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT bp.unit, COUNT(*) as count FROM business_profiles bp  JOIN users u2 ON u2.id = bp.user_id  WHERE u2.tenant_id = $1  GROUP BY bp.unit ORDER BY count DESC")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            // Recent event volume (last 30 days)
            let event_volume = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT el.event_name, DATE(el.created_at) as day, COUNT(*) as count  FROM event_logs el  JOIN business_profiles bp ON bp.id = el.business_profile_id  JOIN users u2 ON u2.id = bp.user_id  WHERE u2.tenant_id = $1 AND el.created_at > NOW() - INTERVAL '30 days'  GROUP BY el.event_name, DATE(el.created_at)  ORDER BY day DESC, count DESC LIMIT 100")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            // Followup queue stats
            let followup_stats = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT  COUNT(*) FILTER (WHERE is_executed = false AND is_cancelled = false) as pending,  COUNT(*) FILTER (WHERE is_executed = true) as executed,  COUNT(*) FILTER (WHERE is_cancelled = true) as cancelled  FROM followup_queue fq  JOIN business_profiles bp ON bp.id = fq.business_profile_id  JOIN users u2 ON u2.id = bp.user_id  WHERE u2.tenant_id = $1")
            )
            .bind(tenant_id)
            .fetch_one(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            // Subscription stats
            let subscription_stats = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT subscription_active, COUNT(*) as count FROM business_profiles bp  JOIN users u2 ON u2.id = bp.user_id  WHERE u2.tenant_id = $1  GROUP BY subscription_active")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            Ok((
                200,
                json!({
                    "state_breakdown": state_breakdown,
                    "unit_breakdown": unit_breakdown,
                    "event_volume_30d": event_volume,
                    "followup_stats": followup_stats,
                    "subscription_stats": subscription_stats
                }),
            ))
        }

        // directory.health — Check directory system health
        "directory.health" => {
            // 1. Total profiles
            let total_profiles: (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM business_profiles bp  JOIN users u2 ON u2.id = bp.user_id WHERE u2.tenant_id = $1"
            )
            .bind(tenant_id)
            .fetch_one(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            // 2. Event logs count (recent 24h)
            let events_24h: (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM event_logs el  JOIN business_profiles bp ON bp.id = el.business_profile_id  JOIN users u2 ON u2.id = bp.user_id  WHERE u2.tenant_id = $1 AND el.created_at > NOW() - INTERVAL '24 hours'"
            )
            .bind(tenant_id)
            .fetch_one(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            // 3. Pending followups (stale checks)
            let stale_followups: (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM followup_queue fq  JOIN business_profiles bp ON bp.id = fq.business_profile_id  JOIN users u2 ON u2.id = bp.user_id  WHERE u2.tenant_id = $1 AND fq.is_executed = false AND fq.is_cancelled = false AND fq.scheduled_for < NOW() - INTERVAL '1 hour'"
            )
            .bind(tenant_id)
            .fetch_one(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            // 4. Profiles stuck in 'lead_captured' for > 7 days
            let stuck_leads: (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM business_profiles bp  JOIN users u2 ON u2.id = bp.user_id  WHERE u2.tenant_id = $1 AND bp.current_state = 'lead_captured' AND bp.created_at < NOW() - INTERVAL '7 days'"
            )
            .bind(tenant_id)
            .fetch_one(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            // 5. Recent errors logged as events
            let recent_errors = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT el.id, el.event_name, el.metadata, el.created_at FROM event_logs el  JOIN business_profiles bp ON bp.id = el.business_profile_id  JOIN users u2 ON u2.id = bp.user_id  WHERE u2.tenant_id = $1 AND el.event_name LIKE 'error.%'  ORDER BY el.created_at DESC LIMIT 20")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;

            Ok((
                200,
                json!({
                    "status": "ok",
                    "total_profiles": total_profiles.0,
                    "events_24h": events_24h.0,
                    "stale_followups": stale_followups.0,
                    "stuck_leads_7d": stuck_leads.0,
                    "recent_errors": recent_errors,
                    "tables": ["business_profiles", "event_logs", "followup_queue"]
                }),
            ))
        }

        // ── Tenant Management (for FunnelSwift auto-provisioning) ──
        "tenants.create" => {
            let body = data.ok_or("data required: name, email")?;
            let name = body
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or("name required")?;
            // ── Address boundary (kanban t_9252c512) ────────────────────────────────────────
            // Normalise + validate BEFORE the tenants/users INSERTs below. Both arms that reach
            // this line mint a login identity for someone else (a provisioned owner, an invited
            // teammate); the Err arm of this route already answers 400 with the same text, so a
            // caller that sends something that is not an address gets an `email: …` 4xx instead
            // of an account no mail can ever reach.
            let email = body
                .get("email")
                .and_then(|v| v.as_str())
                .ok_or("email required")?;
            let email = crate::security::email_addr::normalize(email)?;

            // ── ONE EMAIL = ONE ACCOUNT (David 2026-12-06, kanban t_3fc9a11a) ────────────────
            // This arm mints a login from an automation call, so it is a real signup door. An
            // address that already holds an account is refused with the same sentence every other
            // door answers with, BEFORE the tenant row is written — otherwise the INSERT below hits
            // `idx_users_email_lower` and the caller gets "Failed to create user: …".
            if sqlx::query_scalar::<_, String>(
                "SELECT email FROM users WHERE lower(email) = lower($1) LIMIT 1",
            )
            .bind(&email)
            .fetch_optional(db)
            .await
            .map_err(|e| format!("DB error: {}", e))?
            .is_some()
            {
                return Err(ActionError::BadRequest(
                    crate::auth::signup::account_exists_refusal(),
                ));
            }

            // Create tenant
            let slug = format!(
                "{}-{}",
                name.to_lowercase().replace(' ', "-"),
                &Uuid::new_v4().to_string()[..8]
            );
            // ONE unit (plan §6 rule 5, kanban t_a68c7658): workspace + owner login + plan row + key
            // commit together, so a failure past the tenant INSERT cannot leave a workspace with no
            // owner (or, after this card, one with no key).
            let new_tid = Uuid::new_v4();
            let mut tx = db.begin().await.map_err(|e| format!("DB error: {}", e))?;
            sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)")
                .bind(new_tid)
                .bind(name)
                .bind(&slug)
                .execute(&mut *tx)
                .await
                .map_err(|e| format!("Failed to create tenant: {}", e))?;

            // Create owner user with an UNKNOWABLE placeholder hash — never a mailed or known
            // password (David, 2026-12-14; fleet rule bus seq 5597). The single-use set-password
            // link is minted and mailed after the commit, exactly like a signup.
            let uid = Uuid::new_v4();
            let pw_hash = crate::auth::handlers::hash_password(
                &crate::auth::account_claim::unknown_password(),
            )
            .map_err(|e| format!("Hash error: {}", e))?;

            sqlx::query(
                "INSERT INTO users (id, tenant_id, email, password_hash, name, role) VALUES ($1, $2, $3, $4, $5, 'account_owner')"
            )
            .bind(uid).bind(new_tid).bind(&email).bind(&pw_hash).bind(name)
            .execute(&mut *tx).await
            .map_err(|e| {
                // A racing call cannot be stopped by the pre-check; the index is the backstop and it
                // must still answer in the one-email-one-account words (kanban t_3fc9a11a).
                if let sqlx::Error::Database(ref dbe) = e {
                    if matches!(
                        dbe.constraint(),
                        Some("users_email_key")
                            | Some("idx_users_tenant_email")
                            | Some("idx_users_email_lower")
                    ) {
                        return crate::auth::signup::account_exists_refusal();
                    }
                }
                format!("Failed to create user: {}", e)
            })?;

            // Assign free plan
            let plan =
                sqlx::query_scalar::<_, Uuid>("SELECT id FROM plans WHERE slug = 'free' LIMIT 1")
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(|e| format!("DB error: {}", e))?;

            if let Some(plan_id) = plan {
                let _ = sqlx::query(
                    r#"INSERT INTO tenant_plans
                           (id, tenant_id, plan_id, status, billing_cycle,
                            current_period_starts_at, current_period_ends_at)
                       SELECT $1, $2, p.id, 'active', 'monthly', NOW(),
                              NOW() + CASE WHEN p.price_monthly = 0
                                           THEN INTERVAL '100 years' ELSE INTERVAL '1 month' END
                         FROM plans p WHERE p.id = $3
                       ON CONFLICT (tenant_id) DO NOTHING"#,
                )
                .bind(Uuid::new_v4())
                .bind(new_tid)
                .bind(plan_id)
                .execute(&mut *tx)
                .await;
            }

            // The account's own key, in the SAME transaction (plan §6 rule 5): this arm provisions a
            // real login for a real workspace, so it must never land keyless.
            crate::personal_api_keys::mint_account_key(&mut tx, new_tid, Some(uid), name)
                .await
                .map_err(|e| format!("Failed to mint the account key: {}", e))?;
            tx.commit().await.map_err(|e| format!("DB error: {}", e))?;

            // The single-use set-password link (ONE minter: auth::account_claim::issue).
            let credentials_emailed =
                crate::auth::account_claim::issue(db, new_tid, uid, &email, name).await;

            Ok((
                201,
                json!({
                    "tenant_id": new_tid,
                    "user_id": uid,
                    "slug": slug,
                    "email": email,
                    "user_created": true,
                    "plan": "free",
                    "credentials_emailed": credentials_emailed,
                    "auto_webhook_token": true
                }),
            ))
        }

        // ── Webhook Token Management ──
        "webhooks.generate" => {
            let token = Uuid::new_v4().to_string();
            let action_list: Vec<String> = vec![]; // start with empty; token can be updated later
            let wh_id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO automation_webhooks (id, tenant_id, name, webhook_token, allowed_actions, is_active) VALUES ($1, $2, $3, $4, $5, true)"
            )
            .bind(wh_id).bind(tenant_id).bind("Webhook token").bind(&token).bind(&action_list)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((
                201,
                json!({"id": wh_id, "webhook_token": token, "allowed_actions": action_list, "created": true}),
            ))
        }
        "webhooks.revoke" => {
            let body = data.ok_or("data required")?;
            if let Some(wid) = body.get("webhook_id").and_then(|v| v.as_str()) {
                let uid = Uuid::parse_str(wid).map_err(|_| "invalid webhook_id".to_string())?;
                sqlx::query(
                    "UPDATE automation_webhooks SET is_active = false, updated_at = NOW() WHERE id = $1 AND tenant_id = $2"
                )
                .bind(uid).bind(tenant_id)
                .execute(db).await
                .map_err(|e| format!("DB error: {}", e))?;
            } else if let Some(tok) = body.get("token").and_then(|v| v.as_str()) {
                sqlx::query(
                    "UPDATE automation_webhooks SET is_active = false, updated_at = NOW() WHERE webhook_token = $1 AND tenant_id = $2"
                )
                .bind(tok).bind(tenant_id)
                .execute(db).await
                .map_err(|e| format!("DB error: {}", e))?;
            } else {
                return Err("webhook_id or token required".to_string().into());
            }
            Ok((200, json!({"revoked": true})))
        }
        "webhooks.list" => {
            let webhooks = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, name,\n  CONCAT(LEFT(webhook_token, 4), REPEAT('*', GREATEST(0, LENGTH(webhook_token) - 8)), RIGHT(webhook_token, 4)) as masked_token,\n  allowed_actions, created_at, last_used_at, is_active\n FROM automation_webhooks WHERE tenant_id = $1 ORDER BY created_at DESC")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"webhooks": webhooks})))
        }

        // ── Pipeline Stages ──
        "pipelines.stages" => {
            let pipeline_id = params
                .and_then(|p| p.get("pipeline_id").and_then(|v| v.as_str()))
                .ok_or("pipeline_id required")?;
            let pid = Uuid::parse_str(pipeline_id).map_err(|_| "invalid uuid".to_string())?;
            let stages = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, pipeline_id, name, position, color, created_at FROM pipeline_stages WHERE pipeline_id = $1 ORDER BY position")
            )
            .bind(pid)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"stages": stages})))
        }
        "pipelines.create_stage" => {
            let body = data.ok_or("data required")?;
            let pipeline_id = body
                .get("pipeline_id")
                .and_then(|v| v.as_str())
                .ok_or("pipeline_id required")?;
            let name = body
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or("name required")?;
            let sort_order = body.get("sort_order").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let color = body
                .get("color")
                .and_then(|v| v.as_str())
                .unwrap_or("#CCCCCC");
            let pid =
                Uuid::parse_str(pipeline_id).map_err(|_| "invalid pipeline_id".to_string())?;
            let stage_id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO pipeline_stages (id, pipeline_id, name, position, color) VALUES ($1, $2, $3, $4, $5)"
            )
            .bind(stage_id).bind(pid).bind(name).bind(sort_order).bind(color)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((201, json!({"id": stage_id, "created": true})))
        }

        // ── Users ──
        "users.invite" => {
            let body = data.ok_or("data required")?;
            // ── ONE SEAT WRITER (kanban t_5f314e9a) ─────────────────────────────────────────
            // This arm used to write its own `users` row with `password_hash = 'PLACEHOLDER_HASH'`
            // — a seat that existed and NOBODY could ever sign into: no password existed and no
            // mail was sent, so the invited person was stuck at a login they could not pass. It now
            // calls the SAME writer the console's invite uses (address boundary, seat ceiling,
            // generated password, hashed once, credentials mail), so the two doors cannot drift
            // into one that mails a password and one that only claims a person was invited.
            let email = body
                .get("email")
                .and_then(|v| v.as_str())
                .ok_or("email required")?;
            let name = body
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or("name required")?;
            let role = body
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("member");
            let invited =
                crate::auth::team::mint_member(db, tenant_id, None, email, Some(name), Some(role))
                    .await
                    .map_err(|e| e.to_string())?;
            Ok((
                201,
                json!({
                    "id": invited.user_id,
                    "email": invited.email,
                    "name": invited.name,
                    "role": invited.role,
                    "user_created": true,
                    "invited": true,
                    // `false` = the seat is real but no credentials mail was queued (probe class
                    // or a mail outage). The caller can then tell the person out of band instead
                    // of assuming a password is on its way.
                    "password_emailed": invited.mail_sent,
                }),
            ))
        }
        "users.list" => {
            let users = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, email, name, role, is_active, created_at FROM users WHERE tenant_id = $1 ORDER BY created_at")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"users": users})))
        }

        // ── Tenants ──
        "tenants.settings" => {
            let tenant = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, name, slug, NULL::text AS plan, NULL::uuid AS plan_id FROM tenants WHERE id = $1")
            )
            .bind(tenant_id)
            .fetch_optional(db).await
            .map_err(|e| format!("DB error: {}", e))?
            .ok_or("tenant not found".to_string())?;
            let webhook_count: (i64,) =
                sqlx::query_as("SELECT COUNT(*) FROM automation_webhooks WHERE tenant_id = $1")
                    .bind(tenant_id)
                    .fetch_one(db)
                    .await
                    .map_err(|e| format!("DB error: {}", e))?;
            let plan_info = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT p.id as plan_id, p.name, p.slug, p.price_monthly, p.price_yearly, tp.status, tp.billing_cycle\n FROM tenant_plans tp JOIN plans p ON p.id = tp.plan_id WHERE tp.tenant_id = $1")
            )
            .bind(tenant_id)
            .fetch_optional(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((
                200,
                json!({
                    "account": tenant,
                    "webhook_token_count": webhook_count.0,
                    "plan": plan_info
                }),
            ))
        }

        // ── Scoring ──
        "scoring.calculate" => {
            let body = data.ok_or("data required")?;
            let contact_id = body
                .get("contact_id")
                .and_then(|v| v.as_str())
                .ok_or("contact_id required")?;
            let cid = Uuid::parse_str(contact_id).map_err(|_| "invalid contact_id".to_string())?;
            // Read contact fields for scoring
            let contact = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT id, first_name, last_name, email, phone, company_id, score FROM contacts WHERE id = $1 AND tenant_id = $2")
            )
            .bind(cid).bind(tenant_id)
            .fetch_optional(db).await
            .map_err(|e| format!("DB error: {}", e))?
            .ok_or("contact not found".to_string())?;
            // Simple scoring: base 50 + 10 if has email + 10 if has phone + 10 if has company_id + 20 if existing score > 0
            let has_email = contact
                .get("email")
                .and_then(|v| v.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            let has_phone = contact
                .get("phone")
                .and_then(|v| v.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            let has_company = contact
                .get("company_id")
                .and_then(|v| v.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            let existing_score = contact.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let mut score: i32 = 50;
            if has_email {
                score += 10;
            }
            if has_phone {
                score += 10;
            }
            if has_company {
                score += 10;
            }
            if existing_score > 0.0 {
                score += 20;
            }
            sqlx::query(
                "UPDATE contacts SET score = $1, updated_at = NOW() WHERE id = $2 AND tenant_id = $3"
            )
            .bind(score).bind(cid).bind(tenant_id)
            .execute(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((
                200,
                json!({"contact_id": cid, "score": score, "calculated": true}),
            ))
        }

        // ── Analytics ──
        "analytics.contacts" => {
            let total: (i64,) =
                sqlx::query_as("SELECT COUNT(*) FROM contacts WHERE tenant_id = $1")
                    .bind(tenant_id)
                    .fetch_one(db)
                    .await
                    .map_err(|e| format!("DB error: {}", e))?;
            // Contacts by tag. The reverse join must be contact-scoped AND the contact must still exist:
            // `tag_assignments.entity_id` is polymorphic with no FK, so a deleted contact's assignment
            // would otherwise be reported here as a member (kanban t_7a54cc6a).
            let by_tag = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT t.id, t.name, COUNT(ta.entity_id) as count\n FROM tags t\n LEFT JOIN tag_assignments ta ON ta.tag_id = t.id AND ta.entity_type = 'contact'\n   AND EXISTS (SELECT 1 FROM contacts c WHERE c.id = ta.entity_id AND c.tenant_id = ta.tenant_id)\n WHERE t.tenant_id = $1\n GROUP BY t.id, t.name ORDER BY count DESC")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            // Contacts created over the last 30 days, grouped by day
            let by_day = sqlx::query_scalar::<_, serde_json::Value>(
                &row_json!("SELECT DATE(created_at) as day, COUNT(*) as count\n FROM contacts\n WHERE tenant_id = $1 AND created_at > NOW() - INTERVAL '30 days'\n GROUP BY DATE(created_at) ORDER BY day")
            )
            .bind(tenant_id)
            .fetch_all(db).await
            .map_err(|e| format!("DB error: {}", e))?;
            Ok((
                200,
                json!({
                    "total_contacts": total.0,
                    "by_tag": by_tag,
                    "created_over_time_30d": by_day
                }),
            ))
        }

        // ── Audit ──
        "audit.log" => {
            let limit = params
                .and_then(|p| p.get("limit").and_then(|v| v.as_i64()))
                .unwrap_or(50);
            let entity_filter = params.and_then(|p| p.get("entity_type").and_then(|v| v.as_str()));
            let entries = if let Some(entity_type) = entity_filter {
                sqlx::query_scalar::<_, serde_json::Value>(
                    &row_json!("SELECT id, entity_type, entity_id, action, user_id, changes, created_at\n FROM audit_logs\n WHERE tenant_id = $1 AND entity_type = $2\n ORDER BY created_at DESC LIMIT $3")
                )
                .bind(tenant_id).bind(entity_type).bind(limit as i32)
                .fetch_all(db).await
            } else {
                sqlx::query_scalar::<_, serde_json::Value>(
                    &row_json!("SELECT id, entity_type, entity_id, action, user_id, changes, created_at\n FROM audit_logs\n WHERE tenant_id = $1\n ORDER BY created_at DESC LIMIT $2")
                )
                .bind(tenant_id).bind(limit as i32)
                .fetch_all(db).await
            }.map_err(|e| format!("DB error: {}", e))?;
            Ok((200, json!({"audit_log": entries})))
        }

        // ── Search ──
        "search.query" => {
            let q = params
                .and_then(|p| p.get("q").and_then(|v| v.as_str()))
                .ok_or("search term 'q' required")?;
            let allowed = ["contacts", "tags", "lists"];
            let entities_param = params.and_then(|p| p.get("entities").and_then(|v| v.as_array()));
            let entities: Vec<&str> = if let Some(arr) = entities_param {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .filter(|e| allowed.contains(e))
                    .collect()
            } else {
                allowed.to_vec()
            };
            let pattern = format!("%{}%", q);
            let mut results = serde_json::Map::new();
            if entities.contains(&"contacts") {
                let contacts = sqlx::query_scalar::<_, serde_json::Value>(
                    &row_json!("SELECT id, first_name, last_name, email, phone, score FROM contacts\n WHERE tenant_id = $1 AND (email ILIKE $2 OR first_name ILIKE $2 OR last_name ILIKE $2 OR CONCAT(first_name, ' ', last_name) ILIKE $2)\n LIMIT 20")
                )
                .bind(tenant_id).bind(&pattern)
                .fetch_all(db).await
                .map_err(|e| format!("DB error: {}", e))?;
                results.insert("contacts".to_string(), json!(contacts));
            }
            if entities.contains(&"tags") {
                let tags = sqlx::query_scalar::<_, serde_json::Value>(
                    &row_json!("SELECT id, name, color FROM tags WHERE tenant_id = $1 AND name ILIKE $2 LIMIT 20")
                )
                .bind(tenant_id).bind(&pattern)
                .fetch_all(db).await
                .map_err(|e| format!("DB error: {}", e))?;
                results.insert("tags".to_string(), json!(tags));
            }
            if entities.contains(&"lists") {
                let lists = sqlx::query_scalar::<_, serde_json::Value>(
                    &row_json!("SELECT id, name, list_type FROM lists WHERE tenant_id = $1 AND name ILIKE $2 LIMIT 20")
                )
                .bind(tenant_id).bind(&pattern)
                .fetch_all(db).await
                .map_err(|e| format!("DB error: {}", e))?;
                results.insert("lists".to_string(), json!(lists));
            }
            Ok((200, json!({"results": results, "query": q})))
        }

        _ => Err(format!("Unknown action: {}", action).into()),
    };

    let elapsed = start.elapsed().as_millis() as i64;

    match result {
        Ok((status, data)) => Ok((status, {
            let mut d = data;
            if let Some(obj) = d.as_object_mut() {
                obj.insert("elapsed_ms".to_string(), json!(elapsed));
            }
            d
        })),
        Err(e) => Err(e),
    }
}
