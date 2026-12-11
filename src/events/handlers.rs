use super::dispatcher;
use super::models::*;
use super::write;
use crate::auth::models::Claims;
use crate::errors::{validate_pagination, ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use chrono::{NaiveDate, NaiveTime};
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

/// POST /api/events/ingest/{source} — Receive webhook from any external service
/// Normalizes incoming events from landing pages, directories, SaaS platforms.
/// source can be anything: "landing-page", "directory", "saas-app", "n8n"
pub async fn ingest(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(source): Path<String>,
    headers: axum::http::HeaderMap,
    Json(body): Json<IngestPayload>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    if body.event_type.is_empty() {
        return Err(AppError::Validation("event_type is required".to_string()));
    }

    // Capture relevant headers for audit
    let raw_headers = json!({
        "content_type": headers.get("content-type").and_then(|v| v.to_str().ok()),
        "user_agent": headers.get("user-agent").and_then(|v| v.to_str().ok()),
        "x_forwarded_for": headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()),
    });

    // Store event
    //
    // `events.title` is NOT NULL (the table began as the calendar-events table and the webhook
    // columns were added later), so every INSERT here died on 23502 and this endpoint answered
    // 500 to every caller — which is why nothing in the fleet ever called it (kanban t_4b6f1a5c).
    // Derive the title from the payload when the producer sends one, otherwise name the event.
    let title: String = body
        .payload
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{} from {}", body.event_type, source))
        .chars()
        .take(255)
        .collect();
    let event = sqlx::query_as::<_, Event>(
        r#"INSERT INTO events (id, tenant_id, source, event_type, entity_type, entity_id, payload, raw_headers, title)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(tid)
    .bind(&source)
    .bind(&body.event_type)
    .bind(&body.entity_type)
    .bind(body.entity_id)
    .bind(&body.payload)
    .bind(raw_headers)
    .bind(&title)
    .fetch_one(&s.db)
    .await?;

    // Dispatch to automation engine (fire-and-forget)
    let db_clone = s.db.clone();
    let _eid = event.id;
    let et = event.event_type.clone();
    let ent_t = event.entity_type.clone();
    let ent_id = event.entity_id;
    let tid_clone = tid;
    let payload = event.payload.clone();
    crate::tenant_context::spawn_scoped(async move {
        dispatcher::dispatch_automation(
            &db_clone,
            tid_clone,
            &et,
            ent_t.as_deref(),
            ent_id,
            &payload,
        )
        .await;
    });

    // Deliver the same event to the tenant's registered OUTGOING webhook endpoints
    // (`webhook_endpoints` — src/integrations/webhook.rs). Same fire-and-forget shape as the
    // automation dispatch above; this was the missing caller that left the whole surface dead
    // (kanban t_ee3c086f).
    let wh_db = s.db.clone();
    let wh_event = event.event_type.clone();
    let wh_payload = event.payload.clone();
    crate::tenant_context::spawn_scoped(async move {
        crate::integrations::webhook::dispatch_webhook(&wh_db, tid_clone, &wh_event, &wh_payload)
            .await;
    });

    // Log audit
    crate::audit::logger::log_event(
        &s.db,
        tid,
        Some(Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?),
        &format!("event.ingested.{}", source),
        "event",
        Some(event.id),
        Some(json!({"event_type": body.event_type, "source": source})),
        None,
    )
    .await;

    Ok((StatusCode::CREATED, Json(json!(event))))
}

/// GET /api/events/ingest/{source} — Simple health check for webhook endpoints
pub async fn ingest_get(
    State(_s): State<AppState>,
    Path(source): Path<String>,
) -> ApiResult<impl IntoResponse> {
    Ok(Json(
        json!({"status": "ready", "source": source, "message": "Webhook endpoint active. POST events here."}),
    ))
}

/// GET /api/events — List events for tenant (filterable)
pub async fn list_events(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(p): Query<Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let (page, per_page) = validate_pagination(
        p.get("page").and_then(|v| v.as_i64()),
        p.get("per_page").and_then(|v| v.as_i64()),
    );
    let offset = (page - 1) * per_page;

    let source = p.get("source").and_then(|v| v.as_str()).unwrap_or("");
    let event_type = p.get("event_type").and_then(|v| v.as_str()).unwrap_or("");
    // `?calendar=1` is the CALENDAR list: only rows that are calendar entries (they carry an
    // `ical_uid`, stamped by migration 247). Without it the default listing is the history view and
    // carries the webhook/activity stream too, which is why the console's Calendar tab asked for a
    // filtered list instead of reading 200 activity rows as "events" (kanban t_06fe2335).
    let calendar_only = p
        .get("calendar")
        .map(|v| match v {
            Value::Bool(flag) => *flag,
            Value::String(text) => {
                let text = text.trim().to_ascii_lowercase();
                text == "1" || text == "true" || text == "yes"
            }
            Value::Number(number) => number.as_i64().unwrap_or(0) != 0,
            _ => false,
        })
        .unwrap_or(false);

    let (events, total): (Vec<Event>, i64) = if calendar_only {
        let ev = sqlx::query_as::<_, Event>(
            "SELECT * FROM events WHERE tenant_id = $1 AND ical_uid IS NOT NULL \
             ORDER BY event_date ASC NULLS LAST, start_time ASC NULLS FIRST, created_at DESC \
             LIMIT $2 OFFSET $3",
        )
        .bind(tid)
        .bind(per_page)
        .bind(offset)
        .fetch_all(&s.db)
        .await?;
        let ct = sqlx::query_scalar::<_, Option<i64>>(
            "SELECT COUNT(*) FROM events WHERE tenant_id = $1 AND ical_uid IS NOT NULL",
        )
        .bind(tid)
        .fetch_one(&s.db)
        .await?
        .unwrap_or(0);
        (ev, ct)
    } else if !source.is_empty() {
        let ev = sqlx::query_as::<_, Event>(
            "SELECT * FROM events WHERE tenant_id = $1 AND source = $2 ORDER BY created_at DESC LIMIT $3 OFFSET $4"
        ).bind(tid).bind(source).bind(per_page).bind(offset).fetch_all(&s.db).await?;
        let ct = sqlx::query_scalar::<_, Option<i64>>(
            "SELECT COUNT(*) FROM events WHERE tenant_id = $1 AND source = $2",
        )
        .bind(tid)
        .bind(source)
        .fetch_one(&s.db)
        .await?
        .unwrap_or(0);
        (ev, ct)
    } else if !event_type.is_empty() {
        let ev = sqlx::query_as::<_, Event>(
            "SELECT * FROM events WHERE tenant_id = $1 AND event_type = $2 ORDER BY created_at DESC LIMIT $3 OFFSET $4"
        ).bind(tid).bind(event_type).bind(per_page).bind(offset).fetch_all(&s.db).await?;
        let ct = sqlx::query_scalar::<_, Option<i64>>(
            "SELECT COUNT(*) FROM events WHERE tenant_id = $1 AND event_type = $2",
        )
        .bind(tid)
        .bind(event_type)
        .fetch_one(&s.db)
        .await?
        .unwrap_or(0);
        (ev, ct)
    } else {
        let ev = sqlx::query_as::<_, Event>(
            "SELECT * FROM events WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
        )
        .bind(tid)
        .bind(per_page)
        .bind(offset)
        .fetch_all(&s.db)
        .await?;
        let ct = sqlx::query_scalar::<_, Option<i64>>(
            "SELECT COUNT(*) FROM events WHERE tenant_id = $1",
        )
        .bind(tid)
        .fetch_one(&s.db)
        .await?
        .unwrap_or(0);
        (ev, ct)
    };

    Ok(Json(
        json!({"events": events, "total": total, "page": page, "per_page": per_page}),
    ))
}

/// GET /api/events/{id} — Get single event
pub async fn get_event(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let event = sqlx::query_as::<_, Event>("SELECT * FROM events WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tid)
        .fetch_optional(&s.db)
        .await?
        .ok_or(AppError::NotFound("Event not found".to_string()))?;
    Ok(Json(json!(event)))
}

/// POST /api/events — create a calendar event by hand (admin console "+ New Event").
///
/// The `events` table began as the calendar table and keeps its columns (title NOT NULL,
/// event_date, start_time/end_time, location, status). Only the webhook ingest path existed, so
/// there was no write side for the console to call and the "+ New Event" control could only toast
/// a lie. This fills the calendar columns; `source='manual'` distinguishes hand-made rows.
pub async fn create_event(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<CreateEventRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let title = body.title.trim();
    if title.is_empty() {
        return Err(AppError::Validation("title is required".to_string()));
    }
    let event_date = parse_cal_date(body.event_date.as_deref())?;
    let start_time = parse_cal_time(body.start_time.as_deref(), "start_time")?;
    let end_time = parse_cal_time(body.end_time.as_deref(), "end_time")?;
    let event_type = body
        .event_type
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("meeting")
        .to_string();
    // Resolve through `users` so a subject that is not a user id becomes NULL instead of an FK
    // violation (the same shape the private-email sender resolution uses).
    let created_by: Option<Uuid> = Uuid::parse_str(&c.sub).ok();
    // ONE WRITER (kanban t_06fe2335): a CalDAV PUT calls this same function, so a phone and this
    // console cannot save an event into different shapes. The stamp columns (ical_uid, etag,
    // sequence, last_modified) are set by migration 247's trigger, not here.
    let Some(event_date) = event_date else {
        return Err(AppError::Validation(
            "An event needs a date — it is a calendar entry.".to_string(),
        ));
    };
    let input = write::CalendarEventInput {
        title: title.to_string(),
        description: body.description.clone(),
        event_date,
        start_time,
        end_time,
        location: body.location.clone(),
        tzid: "America/New_York".to_string(),
        duration_minutes: None,
        status: Some("scheduled".to_string()),
        event_type,
        source: "manual".to_string(),
        created_by,
    };
    let written = write::create(&s.db, tid, None, &input).await?;
    // Answer with the row the console's list reads, so the shape of POST is unchanged.
    let event = sqlx::query_as::<_, Event>("SELECT * FROM events WHERE id = $1 AND tenant_id = $2")
        .bind(written.id)
        .bind(tid)
        .fetch_one(&s.db)
        .await?;
    Ok((StatusCode::CREATED, Json(json!(event))))
}

/// PATCH /api/events/{id} — correct a calendar entry from the console.
///
/// Same ONE WRITER as the create door: `write::update` is the function a phone's CalDAV PUT calls
/// too, so the two doors cannot save an event into different shapes (and the stamp columns stay the
/// trigger's business). A field the caller omits keeps its stored value; an explicit empty string
/// CLEARS a text/time field, which is what lets an operator wipe a location they no longer want.
pub async fn update_event(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateEventRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let title = body.title.trim();
    if title.is_empty() {
        return Err(AppError::Validation("title is required".to_string()));
    }
    let row = sqlx::query(
        "SELECT event_date, start_time, end_time, location, event_type, status, \
                tzid, duration_minutes, ical_uid \
           FROM events WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Event not found".to_string()))?;
    // `write::update` only touches calendar rows (those carrying an ical_uid). An event ingested
    // before the DAV trigger existed has none; give it one here so the operator can still edit it,
    // rather than refusing with a reason nobody could act on.
    if row.try_get::<Option<Uuid>, _>("ical_uid")?.is_none() {
        sqlx::query(
            "UPDATE events SET ical_uid = gen_random_uuid() \
              WHERE id = $1 AND tenant_id = $2 AND ical_uid IS NULL",
        )
        .bind(id)
        .bind(tid)
        .execute(&s.db)
        .await?;
    }
    let event_date = match parse_cal_date(body.event_date.as_deref())? {
        Some(d) => d,
        None => row
            .try_get::<Option<NaiveDate>, _>("event_date")?
            .ok_or(AppError::Validation(
                "An event needs a date — it is a calendar entry.".to_string(),
            ))?,
    };
    let start_time = match parse_cal_time(body.start_time.as_deref(), "start_time")? {
        Some(t) => Some(t),
        None => row.try_get::<Option<NaiveTime>, _>("start_time")?,
    };
    let end_time = match parse_cal_time(body.end_time.as_deref(), "end_time")? {
        Some(t) => Some(t),
        None => row.try_get::<Option<NaiveTime>, _>("end_time")?,
    };
    if let (Some(st), Some(en)) = (start_time, end_time) {
        if en < st {
            return Err(AppError::Validation(
                "End time is before start time".to_string(),
            ));
        }
    }
    let text_or_stored = |claimed: Option<&str>, stored: Option<String>| -> Option<String> {
        match claimed {
            Some(v) => {
                let t = v.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            }
            None => stored,
        }
    };
    let description = text_or_stored(
        body.description.as_deref(),
        row.try_get::<Option<String>, _>("description")
            .unwrap_or(None),
    );
    let location = text_or_stored(
        body.location.as_deref(),
        row.try_get::<Option<String>, _>("location")?,
    );
    let event_type = body
        .event_type
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| v.to_string())
        .unwrap_or(row.try_get::<String, _>("event_type")?);
    let input = write::CalendarEventInput {
        title: title.to_string(),
        description,
        event_date,
        start_time,
        end_time,
        location,
        tzid: row
            .try_get::<Option<String>, _>("tzid")?
            .unwrap_or_else(|| "America/New_York".to_string()),
        duration_minutes: row.try_get::<Option<i32>, _>("duration_minutes")?,
        status: row.try_get::<Option<String>, _>("status")?,
        event_type,
        source: "manual".to_string(),
        created_by: Uuid::parse_str(&c.sub).ok(),
    };
    let written = write::update(&s.db, tid, id, &input)
        .await?
        .ok_or(AppError::NotFound("Event not found".to_string()))?;
    let event = sqlx::query_as::<_, Event>("SELECT * FROM events WHERE id = $1 AND tenant_id = $2")
        .bind(written.id)
        .bind(tid)
        .fetch_one(&s.db)
        .await?;
    Ok(Json(json!(event)))
}

/// DELETE /api/events/{id} — remove a calendar entry from the console.
///
/// Tenant-scoped by the WHERE clause, so another workspace's id answers 404 exactly like a missing
/// one. Any queued "If-Not-Then" action bound to this event is removed with it: the row those actions
/// fire against is gone, so keeping them would be a queue of triggers for an event that no longer
/// exists (the FK is NO ACTION, so it must be cleared in the same transaction anyway).
pub async fn delete_event(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let mut tx = s.db.begin().await?;
    sqlx::query("DELETE FROM delayed_actions WHERE tenant_id = $1 AND trigger_event_id = $2")
        .bind(tid)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let deleted = sqlx::query("DELETE FROM events WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tid)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound("Event not found".to_string()));
    }
    Ok(StatusCode::NO_CONTENT)
}

fn parse_cal_date(v: Option<&str>) -> Result<Option<NaiveDate>, AppError> {
    match v.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .map(Some)
            .map_err(|_| AppError::Validation("event_date must be YYYY-MM-DD".to_string())),
    }
}

fn parse_cal_time(v: Option<&str>, field: &str) -> Result<Option<NaiveTime>, AppError> {
    match v.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => NaiveTime::parse_from_str(s, "%H:%M")
            .or_else(|_| NaiveTime::parse_from_str(s, "%H:%M:%S"))
            .map(Some)
            .map_err(|_| AppError::Validation(format!("{field} must be HH:MM"))),
    }
}

// ====== Delayed Action Engine (If-Not-Then) ======

/// GET /api/events/delayed — the If-Not-Then queue, with what actually HAPPENED to each row.
///
/// A row is `executed = true` the moment its condition was EVALUATED — not when its action worked.
/// Measured 2026-12-11 on this fleet's own fixture: a CreateTask action whose condition was met ran,
/// failed inside `automation::actions::execute_action`, and was recorded `executed = true` with the
/// CONDITION's reason ("no reply from this contact since the trigger") and no error anywhere. The
/// console then showed it as "executed", so a follow-up task that was never created looked done, and
/// the failure survived only in a tracing line that had already rotated away.
///
/// So every row now carries a derived `state` (`pending` | `executed` | `failed` | `skipped` |
/// `cancelled`) plus `reason` and `error` lifted out of `result`, and the response separates the
/// counts: `pending_total` is the work still coming, `failed_total` is the work that did not happen.
pub async fn list_delayed(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(p): Query<Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let (page, per_page) = validate_pagination(
        p.get("page").and_then(|v| v.as_i64()),
        p.get("per_page").and_then(|v| v.as_i64()),
    );
    let offset = (page - 1) * per_page;

    let actions = sqlx::query_as::<_, DelayedAction>(
        "SELECT * FROM delayed_actions WHERE tenant_id = $1 AND cancelled = false ORDER BY execute_at ASC LIMIT $2 OFFSET $3"
    ).bind(tid).bind(per_page).bind(offset).fetch_all(&s.db).await?;

    let total: i64 = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT COUNT(*) FROM delayed_actions WHERE tenant_id = $1 AND cancelled = false",
    )
    .bind(tid)
    .fetch_one(&s.db)
    .await?
    .unwrap_or(0);

    let pending_total: i64 = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT COUNT(*) FROM delayed_actions \
          WHERE tenant_id = $1 AND cancelled = false AND executed = false",
    )
    .bind(tid)
    .fetch_one(&s.db)
    .await?
    .unwrap_or(0);

    // A failed row is one that RAN and whose action did not happen. The dispatcher records the
    // failure in `result.error`; before 2026-12-11 it recorded nothing, so the arm also counts the
    // older shape (`result.executed = false` with no error) as failed rather than executed — on the
    // evidence of that shape meaning exactly "the action did not run".
    let failed_total: i64 = sqlx::query_scalar::<_, Option<i64>>(
        r#"SELECT COUNT(*) FROM delayed_actions
            WHERE tenant_id = $1 AND cancelled = false AND executed = true
              AND (COALESCE(result->>'error', '') <> ''
                   OR COALESCE(result->>'executed', 'true') = 'false')"#,
    )
    .bind(tid)
    .fetch_one(&s.db)
    .await?
    .unwrap_or(0);

    let rows: Vec<Value> = actions
        .iter()
        .map(|a| {
            let reason = a
                .result
                .as_ref()
                .and_then(|r| r.get("reason"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let error = a
                .result
                .as_ref()
                .and_then(|r| r.get("error"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let action_ran = a
                .result
                .as_ref()
                .and_then(|r| r.get("executed"))
                .and_then(|v| v.as_bool());
            let state = if a.cancelled {
                "cancelled"
            } else if !a.executed {
                "pending"
            } else if error.is_some() || action_ran == Some(false) {
                // Ran, and the action did not happen: a failed follow-up must never read as done.
                "failed"
            } else if action_ran == Some(true) {
                "executed"
            } else {
                // Evaluated, condition not met (e.g. the contact replied) or the rule was paused:
                // nothing was attempted, which is a skip, not a delivery.
                "skipped"
            };
            let mut v = json!(a);
            if let Some(obj) = v.as_object_mut() {
                obj.insert("state".into(), json!(state));
                obj.insert("reason".into(), json!(reason));
                obj.insert("error".into(), json!(error));
            }
            v
        })
        .collect();

    Ok(Json(json!({
        "delayed_actions": rows,
        "total": total,
        "pending_total": pending_total,
        "failed_total": failed_total,
        "page": page,
        "per_page": per_page,
    })))
}

/// POST /api/events/delayed — Schedule an "If-Not-Then" delayed action
pub async fn schedule_delayed(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<ScheduleDelayedRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    if !["timeout", "no_event", "no_action", "no_reply"].contains(&r.condition_type.as_str()) {
        return Err(AppError::Validation(
            "condition_type must be 'timeout', 'no_event', 'no_action', or 'no_reply'".to_string(),
        ));
    }

    let execute_at = chrono::DateTime::parse_from_rfc3339(&r.execute_at)
        .map_err(|e| AppError::Validation(format!("Invalid execute_at timestamp: {}", e)))?
        .with_timezone(&chrono::Utc);

    if execute_at < chrono::Utc::now() {
        return Err(AppError::Validation(
            "execute_at must be in the future".to_string(),
        ));
    }

    let action = sqlx::query_as::<_, DelayedAction>(
        r#"INSERT INTO delayed_actions (id, tenant_id, trigger_event_id, condition_type, condition_config, action_type, action_config, execute_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *"#
    )
    .bind(Uuid::new_v4()).bind(tid).bind(r.trigger_event_id)
    .bind(&r.condition_type).bind(&r.condition_config)
    .bind(&r.action_type).bind(&r.action_config).bind(execute_at)
    .fetch_one(&s.db).await?;

    // Schedule evaluation via the delay engine (fire-and-forget)
    let db_clone = s.db.clone();
    let da_id = action.id;
    let da_exec = action.execute_at;
    crate::tenant_context::spawn_scoped(async move {
        let wait_ms = (da_exec - chrono::Utc::now()).num_milliseconds().max(0) as u64;
        tokio::time::sleep(tokio::time::Duration::from_millis(wait_ms)).await;
        dispatcher::evaluate_delayed_action(&db_clone, da_id).await;
    });

    Ok((StatusCode::CREATED, Json(json!(action))))
}

/// DELETE /api/events/delayed/{id} — Cancel a delayed action
pub async fn cancel_delayed(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    sqlx::query("UPDATE delayed_actions SET cancelled = true, updated_at = NOW() WHERE id = $1 AND tenant_id = $2")
        .bind(id).bind(tid)
        .execute(&s.db).await?;
    Ok(Json(json!({"message": "Delayed action cancelled"})))
}
