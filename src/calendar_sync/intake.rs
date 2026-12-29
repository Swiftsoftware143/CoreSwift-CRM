//! `POST /api/external/bookings` — the door a spoke books through.
//!
//! MissedCall's light booking, a phone system, a future app: each one holds the workspace's own API
//! key and pushes the booking it captured. The booking becomes an ordinary CoreSwift booking — same
//! calendar, same availability maths, same contact capture, same timeline — and it is tagged with
//! the source it arrived from.
//!
//! IDEMPOTENT ON `external_ref`. A spoke that times out retries; the retry must not create a second
//! booking for one phone call. The check and the create are serialised by a session advisory lock
//! keyed on (workspace, ref), and a unique index is the database's own second line of defence.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::booking::models::{NewOrder, OrderItemInput};
use crate::booking::{service, CalendarKind};
use crate::errors::{ApiResult, AppError};
use crate::AppState;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntakeCustomer {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntakeBody {
    /// The caller's own id for this booking. Required by the keyed door: it is the dedupe key.
    /// The console/MCP door mints one when it is absent (an operator has no outside reference).
    #[serde(default)]
    pub external_ref: String,
    /// booking_page | missed_call | manual | external_api (aliases accepted). Defaults to
    /// external_api, because that is what every caller of this door is.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub calendar: Option<String>,
    #[serde(default)]
    pub calendar_id: Option<Uuid>,
    #[serde(default)]
    pub resource: Option<String>,
    #[serde(default)]
    pub resource_id: Option<Uuid>,
    /// RFC 3339 (`2026-12-10T15:00:00Z`) or local wall clock (`2026-12-10 15:00`), read in the
    /// calendar's own timezone.
    pub starts_at: String,
    #[serde(default)]
    pub customer: Option<IntakeCustomer>,
    #[serde(default)]
    pub customer_name: Option<String>,
    #[serde(default)]
    pub customer_email: Option<String>,
    #[serde(default)]
    pub customer_phone: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub contact_id: Option<Uuid>,
    /// Confirm the booking immediately (default true). A spoke that books a caller's slot wants a
    /// real booking, not a 30-minute hold that expires while nobody is looking.
    #[serde(default)]
    pub confirm: Option<bool>,
    /// Free-form extras the caller wants kept with the booking (call id, recording url…).
    #[serde(default)]
    pub metadata: Option<Value>,
}

/// A phone-only booking has no address. Rather than invent a customer, it gets a RESERVED address
/// the CRM already refuses to mint a contact from (`example.invalid`) and the response says plainly
/// that no contact was captured.
fn placeholder_email(ref_id: &str) -> String {
    let local: String = ref_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(48)
        .collect();
    format!(
        "noemail+{}@example.invalid",
        if local.is_empty() { "booking" } else { &local }
    )
}

fn parse_start(raw: &str, tz: chrono_tz::Tz) -> Result<DateTime<Utc>, String> {
    let raw = raw.trim();
    if let Ok(v) = DateTime::parse_from_rfc3339(raw) {
        return Ok(v.with_timezone(&Utc));
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(raw, fmt) {
            return match tz.from_local_datetime(&naive) {
                chrono::LocalResult::Single(v) => Ok(v.with_timezone(&Utc)),
                _ => Err(
                    "that local time does not exist on this calendar's clock (daylight saving)"
                        .to_string(),
                ),
            };
        }
    }
    Err("starts_at must be an RFC 3339 time (2026-12-10T15:00:00Z) or a local time (2026-12-10 15:00)".to_string())
}

/// What a replay answers: the booking that already exists, unchanged.
async fn existing(
    db: &PgPool,
    tenant: Uuid,
    external_ref: &str,
) -> Result<Option<Value>, sqlx::Error> {
    let row: Option<(Uuid, Uuid, String, DateTime<Utc>, DateTime<Utc>, String)> = sqlx::query_as(
        "SELECT b.id, o.id, b.source, b.starts_at, b.ends_at, o.status \
           FROM booking_bookings b JOIN booking_orders o ON o.id = b.order_id \
          WHERE b.tenant_id = $1 AND b.external_ref = $2 \
          ORDER BY b.created_at LIMIT 1",
    )
    .bind(tenant)
    .bind(external_ref)
    .fetch_optional(db)
    .await?;
    Ok(row.map(
        |(booking_id, order_id, source, starts_at, ends_at, status)| {
            json!({
                "created": false,
                "duplicate": true,
                "external_ref": external_ref,
                "order_id": order_id,
                "booking_id": booking_id,
                "source": source,
                "starts_at": starts_at,
                "ends_at": ends_at,
                "status": status,
                "message": "this external_ref is already booked here — the retry created nothing",
            })
        },
    ))
}

pub async fn create_external_booking(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<IntakeBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let (tenant, _key_id) = crate::external_api::resolve_key(&state, &headers).await?;
    if body.external_ref.trim().is_empty() {
        return Err(AppError::Validation(
            "external_ref is required — it is how a retry finds this booking instead of booking twice"
                .to_string(),
        ));
    }
    let db = state.db.clone();
    let external_ref = body.external_ref.trim().to_string();
    create_for_tenant(&db, tenant, body, &external_ref).await
}

/// The ONE writer both doors use: the workspace API key (a spoke) and the console/MCP door (an
/// operator or an agent). `external_ref` is resolved by the caller; the range lock is taken here so
/// two retries of the same reference are serialised whichever door they arrive at.
pub async fn create_for_tenant(
    db: &PgPool,
    tenant: Uuid,
    body: IntakeBody,
    external_ref: &str,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if external_ref.len() > 200 {
        return Err(AppError::Validation(
            "external_ref is too long (200 characters max)".to_string(),
        ));
    }
    let source = match body.source.as_deref() {
        None => "external_api",
        Some(raw) => super::source_allowed(raw).ok_or_else(|| {
            AppError::Validation(format!(
                "source '{raw}' is not one of: booking_page, missed_call, manual, external_api"
            ))
        })?,
    };

    // Serialise retries of the SAME ref on this workspace. A session lock on a dedicated connection
    // is held for the whole handler; a second caller with the same ref waits and then sees the row.
    let lock_key = format!("booking-intake:{tenant}:{external_ref}");
    let mut lock_conn = db.acquire().await?;
    // A pooled connection can come back carrying a session advisory lock left by a panic in an
    // earlier run; advisory locks are SESSION-scoped, so one leak would wedge that reference for
    // ever. Clear whatever this session holds before taking ours (a no-op on a clean connection).
    let _ = sqlx::query("SELECT pg_advisory_unlock_all()")
        .execute(&mut *lock_conn)
        .await;
    sqlx::query("SELECT pg_advisory_lock(hashtextextended($1, 0))")
        .bind(&lock_key)
        .execute(&mut *lock_conn)
        .await?;

    let result = create_locked(db, tenant, source, external_ref, body).await;

    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtextextended($1, 0))")
        .bind(&lock_key)
        .execute(&mut *lock_conn)
        .await;
    drop(lock_conn);
    result
}

async fn create_locked(
    db: &PgPool,
    tenant: Uuid,
    source: &'static str,
    external_ref: &str,
    body: IntakeBody,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if let Some(hit) = existing(db, tenant, external_ref).await? {
        return Ok((StatusCode::OK, Json(hit)));
    }

    // ── the calendar ──
    let calendar_id = match (body.calendar_id, body.calendar.as_deref()) {
        (Some(id), _) => id,
        (None, Some(raw)) => {
            let raw = raw.trim();
            match Uuid::parse_str(raw) {
                Ok(id) => id,
                Err(_) => sqlx::query_scalar::<_, Uuid>(
                    "SELECT id FROM booking_calendars WHERE slug = $1 AND tenant_id = $2 AND is_active",
                )
                .bind(raw)
                .bind(tenant)
                .fetch_optional(db)
                .await?
                .ok_or_else(|| {
                    AppError::NotFound(format!("no booking calendar with the address '{raw}' on this workspace"))
                })?,
            }
        }
        (None, None) => {
            return Err(AppError::Validation(
                "calendar is required: send calendar_id, or the calendar's slug in `calendar`"
                    .to_string(),
            ))
        }
    };
    let mut conn = db.acquire().await?;
    let cal = service::calendar_for_tenant(&mut conn, calendar_id, tenant)
        .await
        .map_err(|e| AppError::NotFound(e.to_string()))?;
    // ── the position ──
    let resource_id: Uuid = match (body.resource_id, body.resource.as_deref()) {
        (Some(id), _) => id,
        (None, Some(name)) => sqlx::query_scalar(
            "SELECT id FROM booking_resources \
              WHERE calendar_id = $1 AND lower(name) = lower($2) AND active \
              ORDER BY sort_order LIMIT 1",
        )
        .bind(calendar_id)
        .bind(name.trim())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "this calendar has no open position called '{}'",
                name.trim()
            ))
        })?,
        (None, None) => sqlx::query_scalar(
            "SELECT id FROM booking_resources WHERE calendar_id = $1 AND active \
              ORDER BY sort_order LIMIT 2",
        )
        .bind(calendar_id)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| {
            AppError::Validation(
                "this calendar has no open position — create one before pushing bookings to it"
                    .to_string(),
            )
        })?,
    };
    drop(conn);

    // ── the time ──
    let tz: chrono_tz::Tz = cal.timezone.parse().unwrap_or(chrono_tz::UTC);
    let starts_at = parse_start(&body.starts_at, tz).map_err(AppError::Validation)?;
    if starts_at < Utc::now() {
        return Err(AppError::Validation(
            "starts_at is in the past — a booking is a future slot".to_string(),
        ));
    }

    // ── who ──
    let (name, email_in, phone) = match body.customer {
        Some(c) => (
            c.name.or(body.customer_name).unwrap_or_default(),
            c.email.or(body.customer_email),
            c.phone.or(body.customer_phone),
        ),
        None => (
            body.customer_name.unwrap_or_default(),
            body.customer_email,
            body.customer_phone,
        ),
    };
    let name = name.trim().to_string();
    let name = if name.is_empty() {
        "Caller".to_string()
    } else {
        name
    };
    let email_supplied = email_in
        .as_deref()
        .map(str::trim)
        .filter(|e| e.contains('@') && e.split('@').nth(1).is_some_and(|d| d.contains('.')))
        .map(|e| e.to_lowercase());
    let email = email_supplied
        .clone()
        .unwrap_or_else(|| placeholder_email(external_ref));

    let mut notes = body.notes.unwrap_or_default().trim().to_string();
    if let Some(p) = phone.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        notes = format!("{notes}\nPhone: {p}").trim().to_string();
    }
    if let Some(meta) = &body.metadata {
        notes = format!("{notes}\n{}", meta).trim().to_string();
    }

    // A range calendar books dates, not a clock time; anything else takes the clock start.
    let (starts_field, start_date, end_date) = match cal.kind {
        CalendarKind::DateRange => (
            None,
            Some(starts_at.date_naive()),
            Some(starts_at.date_naive() + chrono::Duration::days(1)),
        ),
        _ => (Some(starts_at), None, None),
    };

    let created = service::create_order(
        db,
        &cal,
        NewOrder {
            customer_name: name.clone(),
            customer_email: email.clone(),
            contact_id: body.contact_id,
            company: None,
            notes: if notes.is_empty() { None } else { Some(notes) },
            phone,
            sms_opt_in: None,
            tracking_url: None,
            answers: None,
            pickup_zip: None,
            dropoff_zip: None,
            repeat_every: None,
            repeat_count: None,
            items: vec![OrderItemInput {
                resource_id,
                slot_id: None,
                starts_at: starts_field,
                start_date,
                end_date,
                quantity: Some(1),
                meta: Some(json!({
                    "arrived_via": source,
                    "external_ref": external_ref,
                })),
            }],
        },
    )
    .await
    .map_err(|e| match e {
        crate::booking::BookingError::Invalid(msg) => {
            // "that time is not offered" is the one refusal a caller can act on: it means the slot
            // is closed by hours, by another booking, or by the owner's own calendar.
            AppError::Validation(msg)
        }
        crate::booking::BookingError::Conflict(msg) => AppError::Conflict(msg),
        crate::booking::BookingError::NotFound(what) => {
            AppError::NotFound(format!("{what} not found on this calendar"))
        }
        other => AppError::BadRequest(other.to_string()),
    })?;

    // The source and the caller's own reference are written on the SAME row the public page writes,
    // so attribution reads one column rather than guessing from a payload.
    let updated = sqlx::query(
        "UPDATE booking_bookings SET tenant_id = $2, source = $3, external_ref = $4 WHERE order_id = $1",
    )
    .bind(created.order.id)
    .bind(tenant)
    .bind(source)
    .bind(external_ref)
    .execute(db)
    .await;
    if let Err(e) = updated {
        // The unique index fired: another row already owns this ref. The advisory lock makes this
        // unreachable, so treat it as a genuine conflict and say so instead of leaving a second
        // booking behind.
        let _ = service::cancel_order(db, created.order.id, Some(tenant)).await;
        if let Some(hit) = existing(db, tenant, external_ref).await? {
            return Ok((StatusCode::OK, Json(hit)));
        }
        return Err(AppError::Conflict(format!(
            "that external_ref was booked a moment ago and could not be reconciled: {e}"
        )));
    }

    let confirm = body.confirm.unwrap_or(true);
    let final_order = if confirm {
        service::confirm_order(db, created.order.id, Some(tenant), None)
            .await
            .map_err(|e| AppError::BadRequest(e.to_string()))?
    } else {
        created
    };

    // The mirror is updated right away; a failure there never fails the booking.
    super::nudge(db.clone(), tenant, calendar_id);

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "created": true,
            "duplicate": false,
            "external_ref": external_ref,
            "source": source,
            "source_label": super::google::source_label(source),
            "order_id": final_order.order.id,
            "status": final_order.order.status,
            "calendar": { "id": calendar_id, "name": cal.name, "slug": cal.slug },
            "bookings": final_order.bookings.iter().map(|b| json!({
                "id": b.id,
                "starts_at": b.starts_at,
                "ends_at": b.ends_at,
                "status": b.status,
                "source": source,
            })).collect::<Vec<_>>(),
            "contact_captured": email_supplied.is_some() && final_order.order.contact_id.is_some(),
            "contact_note": if email_supplied.is_none() {
                "no email was sent, so no CRM contact was created; send customer.email to capture one"
            } else {
                ""
            },
        })),
    ))
}
