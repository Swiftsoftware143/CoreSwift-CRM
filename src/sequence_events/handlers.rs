//! `sequence_events` handlers (kanban t_cf475ea4, spec C).

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// What every door hands the one writer.
pub struct EventInput {
    pub event_name: String,
    pub contact_id: Option<Uuid>,
    pub email: Option<String>,
    pub door: &'static str,
    pub provider: Option<String>,
    pub idempotency_key: Option<String>,
    pub payload: Value,
    pub occurred_at: Option<DateTime<Utc>>,
}

pub struct EventOutcome {
    pub event_id: Uuid,
    pub duplicate: bool,
    pub handled: String,
    pub contact_id: Option<Uuid>,
}

/// The canonical names that END a sequence. A purchase is the mandatory stop every playbook carries
/// (spec B): it is enforced here, once, for every door.
pub fn is_stop_event(name: &str) -> bool {
    matches!(
        name,
        "purchase"
            | "order.completed"
            | "order.paid"
            | "checkout.completed"
            | "payment.succeeded"
            | "deal.won"
            | "subscription.cancelled"
            | "goal.completed"
    ) || name.starts_with("purchase.")
}

/// A canonical event name is a single token: letters, digits, dot, dash, underscore. Anything else is
/// a client bug and is refused by name instead of being stored as free text.
fn clean_name(raw: &str) -> Result<String, AppError> {
    let name = raw.trim().to_lowercase();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(AppError::Validation(
            "An event needs a name of 1–120 characters.".into(),
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(AppError::Validation(format!(
            "'{name}' is not a valid event name: use letters, digits, dots, dashes or underscores \
             (for example order.completed)."
        )));
    }
    Ok(name)
}

fn clean_email(raw: Option<&str>) -> Option<String> {
    raw.map(|e| e.trim().to_lowercase())
        .filter(|e| e.contains('@') && e.len() <= 320)
}

/// Write one canonical event and apply its effects. THE only writer.
pub async fn apply_event(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    input: EventInput,
) -> Result<EventOutcome, AppError> {
    let name = clean_name(&input.event_name)?;
    let email = clean_email(input.email.as_deref());

    // The person. An explicit id must belong to THIS workspace; an address is matched inside it.
    let contact: Option<(Uuid, Option<String>)> = if let Some(id) = input.contact_id {
        sqlx::query_as("SELECT id, email FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?
    } else if let Some(address) = email.as_deref() {
        sqlx::query_as(
            "SELECT id, email FROM contacts
              WHERE tenant_id = $1 AND lower(email) = lower($2)
              ORDER BY created_at LIMIT 1",
        )
        .bind(tenant_id)
        .bind(address)
        .fetch_optional(db)
        .await?
    } else {
        None
    };
    if input.contact_id.is_some() && contact.is_none() {
        return Err(AppError::NotFound(
            "That contact is not in this workspace.".into(),
        ));
    }
    let contact_id = contact.as_ref().map(|c| c.0);
    let address = email.or_else(|| contact.as_ref().and_then(|c| c.1.clone()));

    // Idempotency: a replayed call writes NOTHING and reports the row it already wrote.
    if let Some(key) = input.idempotency_key.as_deref() {
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM sequence_events
              WHERE tenant_id = $1 AND door = $2 AND idempotency_key = $3",
        )
        .bind(tenant_id)
        .bind(input.door)
        .bind(key)
        .fetch_optional(db)
        .await?;
        if let Some(event_id) = existing {
            return Ok(EventOutcome {
                event_id,
                duplicate: true,
                handled: "duplicate".into(),
                contact_id,
            });
        }
    }

    let event_id: Uuid = sqlx::query_scalar(
        "INSERT INTO sequence_events
            (tenant_id, event_name, contact_id, email, door, provider, idempotency_key,
             payload, occurred_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8, coalesce($9, now()))
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(&name)
    .bind(contact_id)
    .bind(&address)
    .bind(input.door)
    .bind(&input.provider)
    .bind(&input.idempotency_key)
    .bind(&input.payload)
    .bind(input.occurred_at)
    .fetch_one(db)
    .await?;

    let mut stopped = 0u64;
    let mut enrolled = 0usize;

    // 1. A purchase-family event ENDS every active sequence for this person.
    if is_stop_event(&name) {
        if let Some(cid) = contact_id {
            stopped = sqlx::query(
                "UPDATE email_campaign_enrollments e
                    SET status = 'stopped', stop_reason = 'purchase',
                        completed_at = now(), branch_from_step = NULL
                   FROM email_campaigns c
                  WHERE e.campaign_id = c.id
                    AND c.tenant_id = $1
                    AND e.entity_type = 'contact'
                    AND e.entity_id = $2
                    AND e.status = 'active'",
            )
            .bind(tenant_id)
            .bind(cid)
            .execute(db)
            .await?
            .rows_affected();
        }
    }

    // 2. Any active sequence whose trigger_event names this event enrols the person. A purchase
    //    therefore also starts the post-purchase sequence — after the stop, never before it.
    if let Some(cid) = contact_id {
        let campaigns: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM email_campaigns
              WHERE tenant_id = $1 AND status = 'active' AND trigger_event = $2",
        )
        .bind(tenant_id)
        .bind(&name)
        .fetch_all(db)
        .await?;
        for campaign_id in campaigns {
            if crate::campaigns::enrol::enrol_into_campaign(db, tenant_id, cid, campaign_id)
                .await
                .unwrap_or(false)
            {
                enrolled += 1;
            }
        }
    }

    let handled = if stopped > 0 {
        format!("stopped:{stopped}")
    } else if enrolled > 0 {
        format!("enrolled:{enrolled}")
    } else {
        "recorded".to_string()
    };
    sqlx::query("UPDATE sequence_events SET handled = $2 WHERE id = $1")
        .bind(event_id)
        .bind(&handled)
        .execute(db)
        .await?;

    Ok(EventOutcome {
        event_id,
        duplicate: false,
        handled,
        contact_id,
    })
}

fn outcome_json(o: EventOutcome) -> Value {
    json!({
        "event_id": o.event_id,
        "duplicate": o.duplicate,
        "handled": o.handled,
        "contact_id": o.contact_id,
    })
}

#[derive(Debug, Deserialize)]
pub struct EventRequest {
    pub event: Option<String>,
    pub event_name: Option<String>,
    pub contact_id: Option<Uuid>,
    pub email: Option<String>,
    pub payload: Option<Value>,
    pub idempotency_key: Option<String>,
    pub occurred_at: Option<DateTime<Utc>>,
}

impl EventRequest {
    fn name(&self) -> Result<String, AppError> {
        self.event
            .as_deref()
            .or(self.event_name.as_deref())
            .ok_or_else(|| AppError::Validation("An event needs a name.".into()))
            .map(|s| s.to_string())
    }
}

/// POST /api/sequence-events — the console door.
pub async fn record_console(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    headers: HeaderMap,
    Json(r): Json<EventRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let key = r.idempotency_key.clone().or_else(|| {
        headers
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.to_string())
    });
    let outcome = apply_event(
        &s.db,
        t,
        EventInput {
            event_name: r.name()?,
            contact_id: r.contact_id,
            email: r.email,
            door: "console",
            provider: None,
            idempotency_key: key,
            payload: r.payload.unwrap_or_else(|| json!({})),
            occurred_at: r.occurred_at,
        },
    )
    .await?;
    Ok(Json(outcome_json(outcome)))
}

/// GET /api/sequence-events — the recent-events panel.
pub async fn recent(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let rows: Vec<(
        Uuid,
        String,
        String,
        Option<String>,
        Option<Uuid>,
        Option<String>,
        Value,
        DateTime<Utc>,
        String,
    )> = sqlx::query_as(
        "SELECT e.id, e.event_name, e.door, e.provider, e.contact_id, e.email,
                e.payload, e.received_at, e.handled
           FROM sequence_events e
          WHERE e.tenant_id = $1
          ORDER BY e.received_at DESC
          LIMIT 50",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let events: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, name, door, provider, contact_id, email, payload, at, handled)| {
                json!({"id": id, "event": name, "door": door, "provider": provider,
                   "contact_id": contact_id, "email": email, "payload": payload,
                   "received_at": at, "handled": handled})
            },
        )
        .collect();

    // The counts are what proves all three doors are real, not a claim in a badge.
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT door, count(*)::bigint FROM sequence_events
          WHERE tenant_id = $1 GROUP BY door",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let mut by_door = serde_json::Map::new();
    for (door, n) in counts {
        by_door.insert(door, json!(n));
    }
    Ok(Json(json!({"events": events, "by_door": by_door})))
}

/// GET /api/sequence-events/doors — the token + the exact snippet to paste.
pub async fn doors(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let token: Option<String> =
        sqlx::query_scalar("SELECT event_ingest_token FROM tenants WHERE id = $1")
            .bind(t)
            .fetch_one(&s.db)
            .await?;
    // A workspace minted after the migration starts without a token; mint it here, once, rather than
    // refusing the screen. It is not a password: it can only WRITE an event into this workspace.
    let token = match token {
        Some(tok) => Some(tok),
        None => sqlx::query_scalar(
            "UPDATE tenants SET event_ingest_token = md5(id::text || clock_timestamp()::text)
              WHERE id = $1 AND event_ingest_token IS NULL
              RETURNING event_ingest_token",
        )
        .bind(t)
        .fetch_optional(&s.db)
        .await?
        .or(
            sqlx::query_scalar("SELECT event_ingest_token FROM tenants WHERE id = $1")
                .bind(t)
                .fetch_one(&s.db)
                .await?,
        ),
    };
    let token = token.ok_or_else(|| {
        AppError::ServiceUnavailable(
            "This workspace has no event token yet; reload the page and it will be minted.".into(),
        )
    })?;
    let base = "https://app.coreswiftcrm.com";
    Ok(Json(json!({
        "token": token,
        "snippet": format!(
            "<script src=\"{base}/api/public/sequence-events/snippet.js?t={token}\" defer></script>"
        ),
        "server": {
            "url": format!("{base}/api/v1/sequence-events"),
            "method": "POST",
            "headers": {"Authorization": "Bearer <your API key>", "Idempotency-Key": "<unique>"},
            "body": {"event": "cart.abandoned", "email": "person@example.com", "payload": {}}
        },
        "native": {
            "url": format!("{base}/api/public/sequence-events/native?t={token}"),
            "method": "POST",
            "body": {"provider": "shopify", "type": "order.completed",
                     "data": {"email": "person@example.com"}}
        }
    })))
}

#[derive(Debug, Deserialize)]
pub struct DoorTestRequest {
    pub door: String,
}

/// POST /api/sequence-events/test — the per-door test button. Writes a REAL event through the same
/// writer, with no contact, so it enrols and stops nothing; the panel then shows it under that door.
pub async fn test_door(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<DoorTestRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let door = match r.door.as_str() {
        "snippet" => "snippet",
        "native" => "native",
        "server" => "server",
        _ => {
            return Err(AppError::Validation(
                "The door must be snippet, native or server.".into(),
            ))
        }
    };
    let outcome = apply_event(
        &s.db,
        t,
        EventInput {
            event_name: "sequence_event.test".into(),
            contact_id: None,
            email: None,
            door,
            provider: None,
            idempotency_key: None,
            payload: json!({"test": true, "door": door}),
            occurred_at: None,
        },
    )
    .await?;
    Ok(Json(outcome_json(outcome)))
}

// ── public doors ─────────────────────────────────────────────────────────────────────────────

async fn tenant_for_token(s: &AppState, token: &str) -> Result<Uuid, AppError> {
    let t: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tenants WHERE event_ingest_token = $1 AND is_active IS NOT FALSE",
    )
    .bind(token)
    .fetch_optional(&s.db)
    .await?;
    t.ok_or(AppError::Unauthorized)
}

#[derive(Debug, Deserialize)]
pub struct PublicQuery {
    pub t: Option<String>,
}

/// POST /api/public/sequence-events/snippet?t=…
pub async fn record_snippet(
    State(s): State<AppState>,
    Query(q): Query<PublicQuery>,
    Json(r): Json<EventRequest>,
) -> ApiResult<impl IntoResponse> {
    let token =
        q.t.filter(|v| !v.is_empty())
            .ok_or(AppError::Unauthorized)?;
    let t = tenant_for_token(&s, &token).await?;
    let outcome = apply_event(
        &s.db,
        t,
        EventInput {
            event_name: r.name()?,
            contact_id: r.contact_id,
            email: r.email,
            door: "snippet",
            provider: None,
            idempotency_key: r.idempotency_key,
            payload: r.payload.unwrap_or_else(|| json!({})),
            occurred_at: r.occurred_at,
        },
    )
    .await?;
    Ok(Json(outcome_json(outcome)))
}

/// GET /api/public/sequence-events/snippet.js?t=…
///
/// A tiny loader: any element with `data-cs-event` sends a click event with its own attributes.
/// It never reads the page, never sets a cookie, and every payload field is explicit.
pub async fn snippet_js(Query(q): Query<PublicQuery>) -> Response {
    let token = q.t.unwrap_or_default();
    let body = format!(
        r#"/* CoreSwift event snippet — one click/behaviour reporter. */
(function(){{
  var T={tok};
  function send(name, data){{
    try {{
      var body=JSON.stringify({{event:name,payload:data||{{}},
        email:(data&&data.email)||undefined,
        contact_id:(data&&data.contact_id)||undefined}});
      var url='/api/public/sequence-events/snippet?t='+encodeURIComponent(T);
      if(navigator.sendBeacon){{ navigator.sendBeacon(url, new Blob([body],{{type:'application/json'}})); }}
      else {{ fetch(url,{{method:'POST',headers:{{'Content-Type':'application/json'}},body:body,keepalive:true}}); }}
    }} catch(e) {{}}
  }}
  document.addEventListener('click', function(ev){{
    var el=ev.target&&ev.target.closest?ev.target.closest('[data-cs-event]'):null;
    if(!el) return;
    send(el.getAttribute('data-cs-event'), {{
      label: el.getAttribute('data-cs-label')||undefined,
      contact_id: el.getAttribute('data-cs-contact')||undefined,
      email: el.getAttribute('data-cs-email')||undefined,
      page: location.pathname
    }});
  }}, true);
  window.coreswiftEvent=send;
}})();
"#,
        tok = serde_json::to_string(&token).unwrap_or_else(|_| "\"\"".to_string())
    );
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "public, max-age=300"),
        ],
        body,
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
pub struct NativeRequest {
    pub provider: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub event: Option<String>,
    pub data: Option<Value>,
}

/// Map a provider's own event name onto the canonical vocabulary.
fn canonical_native(kind: &str) -> String {
    let k = kind.trim().to_lowercase();
    match k.as_str() {
        "order.completed"
        | "order.paid"
        | "checkout.session.completed"
        | "payment_intent.succeeded"
        | "payment.succeeded"
        | "purchase" => "purchase".into(),
        "cart.abandoned" | "checkout.abandoned" => "cart.abandoned".into(),
        "signup" | "customer.created" | "user.created" => "signup.completed".into(),
        "message.replied" | "email.replied" => "reply".into(),
        "appointment.booked" | "booking.created" => "appointment.booked".into(),
        other => other.to_string(),
    }
}

/// POST /api/public/sequence-events/native?t=…
pub async fn record_native(
    State(s): State<AppState>,
    Query(q): Query<PublicQuery>,
    Json(r): Json<NativeRequest>,
) -> ApiResult<impl IntoResponse> {
    let token =
        q.t.filter(|v| !v.is_empty())
            .ok_or(AppError::Unauthorized)?;
    let t = tenant_for_token(&s, &token).await?;
    let kind = r
        .event
        .or(r.kind)
        .ok_or_else(|| AppError::Validation("An integration event needs a type.".into()))?;
    let name = canonical_native(&kind);
    let data = r.data.unwrap_or_else(|| json!({}));
    let email = data
        .get("email")
        .and_then(|v| v.as_str())
        .map(|v| v.to_string())
        .or_else(|| {
            data.get("customer")
                .and_then(|c| c.get("email"))
                .and_then(|v| v.as_str())
                .map(|v| v.to_string())
        });
    let outcome = apply_event(
        &s.db,
        t,
        EventInput {
            event_name: name,
            contact_id: None,
            email,
            door: "native",
            provider: r.provider,
            idempotency_key: None,
            payload: data,
            occurred_at: None,
        },
    )
    .await?;
    Ok(Json(outcome_json(outcome)))
}
