use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::scoring::engine;
use crate::AppState;

use super::models::*;

// ── Calendar CRUD ────────────────────────────────────────────────────────

pub async fn list_calendars(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let calendars = sqlx::query_as::<_, BookingCalendar>(
        "SELECT * FROM booking_calendars WHERE tenant_id = $1 ORDER BY name",
    )
    .bind(tid)
    .fetch_all(&s.db)
    .await?;

    // Per-calendar subdomain (kanban t_d4ac5433) — one optional label per calendar, so the console
    // can show each calendar's own address (or the account path fallback).
    let mut out: Vec<serde_json::Value> = Vec::with_capacity(calendars.len());
    if !calendars.is_empty() {
        let ids: Vec<Uuid> = calendars.iter().map(|c| c.id).collect();
        let subs: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT calendar_id, subdomain FROM calendar_subdomains WHERE calendar_id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&s.db)
        .await?;
        let map: std::collections::HashMap<Uuid, String> = subs.into_iter().collect();
        // Which WORKSPACE each calendar belongs to (2026-11-23). Without this the Clone dialog could
        // only guess, and a list spanning several workspaces looked like one flat pile.
        let rows: Vec<(Uuid, Option<Uuid>, Option<String>)> = sqlx::query_as(
            "SELECT c.id, c.workspace_id, w.name \
               FROM booking_calendars c LEFT JOIN workspaces w ON w.id = c.workspace_id \
              WHERE c.tenant_id = $1",
        )
        .bind(tid)
        .fetch_all(&s.db)
        .await?;
        let ws: std::collections::HashMap<Uuid, (Option<Uuid>, Option<String>)> = rows
            .into_iter()
            .map(|(id, wid, wname)| (id, (wid, wname)))
            .collect();
        for cal in calendars {
            let mut v = serde_json::to_value(&cal).unwrap_or(serde_json::Value::Null);
            if let Some(obj) = v.as_object_mut() {
                obj.insert("subdomain".into(), json!(map.get(&cal.id)));
                let (wid, wname) = ws.get(&cal.id).cloned().unwrap_or((None, None));
                obj.insert("workspace_id".into(), json!(wid));
                obj.insert("workspace_name".into(), json!(wname));
            }
            out.push(v);
        }
    }
    Ok(Json(json!(out)))
}

/// The account owner (or an admin) alone changes where a calendar answers — the same bar the
/// calendar-host settings demand. A member can read the calendars; only an owner points one at its
/// own subdomain.
fn require_account_admin(c: &Claims) -> Result<(), AppError> {
    if c.role != "owner"
        && c.role != "account_owner"
        && c.role != "admin"
        && c.role != "agency_admin"
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct SetCalendarSubdomainRequest {
    pub subdomain: String,
}

/// `PUT /api/bookings/calendars/:slug/subdomain` — give ONE calendar its own address
/// (`<subdomain>.<app-domain>/<account>/<calendar-name>`, kanban t_d4ac5433). Uniqueness is the
/// database's call, and the cross-table rule — a calendar label must not collide with a workspace
/// label — is refused here with the same plain sentence plus a suggestion.
pub async fn set_calendar_subdomain(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(slug): Path<String>,
    Json(body): Json<SetCalendarSubdomainRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    require_account_admin(&c)?;

    let requested = body.subdomain.trim().to_lowercase();
    if requested.is_empty() {
        return Err(AppError::Validation(
            "Type the address you want to use".into(),
        ));
    }
    if !crate::calendar_host::valid_subdomain(&requested) {
        return Err(AppError::Validation(
            "A calendar address uses 3 to 63 letters, numbers and hyphens, and starts and ends with a letter or number. Example: appointments"
                .into(),
        ));
    }
    if crate::calendar_host::is_reserved(&requested) {
        return Err(AppError::Validation(format!(
            "'{requested}' is reserved for the platform. Pick a different name."
        )));
    }

    let system = crate::calendar_host::system_domain(&s);
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT bc.id, t.slug FROM booking_calendars bc \
         JOIN tenants t ON t.id = bc.tenant_id \
         WHERE bc.tenant_id = $1 AND bc.slug = $2",
    )
    .bind(tid)
    .bind(&slug)
    .fetch_optional(&s.db)
    .await?;
    let Some((calendar_id, tenant_slug)) = row else {
        return Err(AppError::NotFound("That calendar does not exist".into()));
    };

    // Cross-table: a calendar label must not collide with a workspace's address (kanban t_d4ac5433).
    let workspace_owner: Option<Uuid> =
        sqlx::query_scalar("SELECT tenant_id FROM calendar_hosts WHERE lower(subdomain) = $1")
            .bind(&requested)
            .fetch_optional(&s.db)
            .await?;
    if workspace_owner.is_some() {
        let suggestion: Option<String> = crate::calendar_host::suggest_subdomain(&s.db, &requested)
            .await
            .map(|s| format!("{s}.{system}"));
        return Err(AppError::Conflict(
            crate::calendar_host::taken_message_with_suggestion(
                &format!("{requested}.{system}"),
                suggestion.as_deref(),
            ),
        ));
    }

    let result = sqlx::query(
        r#"INSERT INTO calendar_subdomains (calendar_id, subdomain)
           VALUES ($1, $2)
           ON CONFLICT (calendar_id) DO UPDATE SET subdomain = EXCLUDED.subdomain, updated_at = now()"#,
    )
    .bind(calendar_id)
    .bind(&requested)
    .execute(&s.db)
    .await;

    if let Err(e) = result {
        if crate::calendar_host::is_unique_violation(&e) {
            let suggestion: Option<String> =
                crate::calendar_host::suggest_subdomain(&s.db, &requested)
                    .await
                    .map(|s| format!("{s}.{system}"));
            return Err(AppError::Conflict(
                crate::calendar_host::taken_message_with_suggestion(
                    &format!("{requested}.{system}"),
                    suggestion.as_deref(),
                ),
            ));
        }
        return Err(AppError::Database(e));
    }

    Ok(Json(json!({
        "slug": slug,
        "subdomain": requested,
        "url": format!("https://{requested}.{system}/{tenant_slug}/{slug}"),
    })))
}

/// `DELETE /api/bookings/calendars/:slug/subdomain` — drop a calendar's own address; it answers
/// again as a path under the account subdomain. Clearing nothing is not an error.
pub async fn clear_calendar_subdomain(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(slug): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    require_account_admin(&c)?;
    let _ = sqlx::query(
        "DELETE FROM calendar_subdomains cs USING booking_calendars bc \
         WHERE cs.calendar_id = bc.id AND bc.tenant_id = $1 AND bc.slug = $2",
    )
    .bind(tid)
    .bind(&slug)
    .execute(&s.db)
    .await?;
    Ok(Json(
        json!({ "slug": slug, "subdomain": serde_json::Value::Null }),
    ))
}

pub async fn create_calendar(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<CreateCalendarRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // BEFORE THE FIRST CALENDAR, CHOOSE THE ADDRESS (David, 2026-12-09). A calendar's public link
    // hangs off the account's address, so building one while that address is still an unchosen
    // placeholder means printing a link nobody picked. The refusal names the step; the console
    // disables the button with the same sentence.
    crate::calendar_host::require_address(&s.db, tid).await?;
    // Calendar ceiling (`limit_bookings`, migration 114). The MODULE stays open on every plan — the
    // plan table says everyone can book — so the tier difference is the NUMBER of calendars a
    // workspace may own. Enforced on this ADD path only, never on a read/update/delete: a GET that
    // 402s would wedge the workspace it is meant to upsell.
    let calendars: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM booking_calendars WHERE tenant_id = $1")
            .bind(tid)
            .fetch_one(&s.db)
            .await?;
    crate::features::enforce_usage_limit(
        &s.db,
        tid,
        crate::features::BOOKINGS_LIMIT_KEY,
        "Booking calendars",
        "calendars",
        calendars,
    )
    .await?;
    let cal = sqlx::query_as::<_, BookingCalendar>(
        r#"INSERT INTO booking_calendars (tenant_id, name, slug, description, calendar_type, metadata)
           VALUES ($1, $2, $3, $4, $5, $6)
           RETURNING id, tenant_id, name, slug, description, calendar_type, metadata, is_active, created_at, updated_at"#
    )
    .bind(tid)
    .bind(&body.name)
    .bind(&body.slug)
    .bind(&body.description)
    .bind(body.calendar_type.as_deref().unwrap_or("generic"))
    .bind(body.metadata)
    .fetch_one(&s.db)
    .await?;
    Ok((StatusCode::CREATED, Json(json!(cal))))
}

/// Internal calendar creation — validated by x-internal-key header, no JWT.
pub async fn internal_create_calendar(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateCalendarRequest>,
) -> ApiResult<impl IntoResponse> {
    // Validate internal key
    let key = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    // config.rs defaults INTERNAL_SYNC_KEY to "", and an unset key would then authenticate an
    // empty x-internal-key header. Refuse when this server has no key configured (fail closed).
    if s.config.internal_sync_key.is_empty() || key != s.config.internal_sync_key {
        return Err(AppError::Unauthorized);
    }

    // tenant_id is extracted from the request body for internal endpoints
    let _tenant_id = Uuid::parse_str(
        body.metadata
            .as_ref()
            .and_then(|m| m.get("tenant_id"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                AppError::BadRequest("metadata.tenant_id required for internal creation".into())
            })?,
    )
    .map_err(|_| AppError::BadRequest("Invalid tenant_id in metadata".into()))?;

    let insert_result = sqlx::query_as::<_, BookingCalendar>(
        r#"INSERT INTO booking_calendars (tenant_id, name, slug, description, calendar_type, metadata)
           VALUES ($1, $2, $3, $4, $5, $6)
           RETURNING id, tenant_id, name, slug, description, calendar_type, metadata, is_active, created_at, updated_at"#
    )
    .bind(_tenant_id)
    .bind(&body.name)
    .bind(&body.slug)
    .bind(&body.description)
    .bind(body.calendar_type.as_deref().unwrap_or("city"))
    .bind(body.metadata)
    .fetch_one(&s.db)
    .await;

    match insert_result {
        Ok(cal) => Ok((StatusCode::CREATED, Json(json!(cal)))),
        Err(sqlx::Error::Database(ref db_err))
            if db_err.constraint() == Some("booking_calendars_tenant_id_slug_key") =>
        {
            // Calendar already exists — return success with existing calendar
            let existing = sqlx::query_as::<_, BookingCalendar>(
                "SELECT * FROM booking_calendars WHERE tenant_id = $1 AND slug = $2",
            )
            .bind(_tenant_id)
            .bind(&body.slug)
            .fetch_one(&s.db)
            .await?;
            Ok((StatusCode::OK, Json(json!(existing))))
        }
        Err(e) => Err(e.into()),
    }
}

/// Internal default slot creation — creates a default "Appointment Booking" slot
/// for a given calendar. Validated by x-internal-key header, no JWT.
/// Accepts: { tenant_id, calendar_slug, slot_name, total_slots, default_duration_days }
pub async fn internal_create_default_slot(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    // Validate internal key
    let key = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    // config.rs defaults INTERNAL_SYNC_KEY to "", and an unset key would then authenticate an
    // empty x-internal-key header. Refuse when this server has no key configured (fail closed).
    if s.config.internal_sync_key.is_empty() || key != s.config.internal_sync_key {
        return Err(AppError::Unauthorized);
    }

    let tenant_id = body
        .get("tenant_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| AppError::BadRequest("tenant_id required as UUID string".into()))?;

    let calendar_slug = body
        .get("calendar_slug")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::BadRequest("calendar_slug required".into()))?;

    let slot_name = body
        .get("slot_name")
        .and_then(|v| v.as_str())
        .unwrap_or("Appointment Booking");

    let total_slots = body
        .get("total_slots")
        .and_then(|v| v.as_i64())
        .unwrap_or(-1) as i32;

    let default_duration_days = body
        .get("default_duration_days")
        .and_then(|v| v.as_i64())
        .unwrap_or(1) as i32;

    // Find calendar by slug and tenant_id
    let cal = sqlx::query_as::<_, BookingCalendar>(
        "SELECT * FROM booking_calendars WHERE tenant_id = $1 AND slug = $2",
    )
    .bind(tenant_id)
    .bind(calendar_slug)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Calendar not found".into()))?;

    // Check if slot already exists with this name for this calendar.
    // COUNT(*) is bigint: decoding it into i32 fails at runtime ("mismatched
    // types") with no compile error, and the old `.unwrap_or(0)` swallowed that
    // failure into "no duplicate exists", so this guard never fired and every
    // call created another slot. i64 + `?` so a real DB error surfaces.
    let existing = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM calendar_slots WHERE calendar_id = $1 AND slot_name = $2",
    )
    .bind(cal.id)
    .bind(slot_name)
    .fetch_one(&s.db)
    .await?;

    if existing > 0 {
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({
                "message": "Slot already exists",
                "slot_name": slot_name,
            })),
        ));
    }

    // Get max sort_order
    let max_order: (Option<i32>,) =
        sqlx::query_as("SELECT MAX(sort_order) FROM calendar_slots WHERE calendar_id = $1")
            .bind(cal.id)
            .fetch_one(&s.db)
            .await?;

    let slot = sqlx::query_as::<_, CalendarSlot>(
        r#"INSERT INTO calendar_slots (calendar_id, slot_name, total_slots, filled_slots, default_duration_days, sort_order)
           VALUES ($1, $2, $3, 0, $4, $5)
           RETURNING *"#
    )
    .bind(cal.id)
    .bind(slot_name)
    .bind(total_slots)
    .bind(default_duration_days)
    .bind(max_order.0.unwrap_or(0) + 1)
    .fetch_one(&s.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!(slot))))
}

pub async fn get_calendar(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(slug): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let cal = sqlx::query_as::<_, BookingCalendar>(
        "SELECT * FROM booking_calendars WHERE tenant_id = $1 AND slug = $2",
    )
    .bind(tid)
    .bind(&slug)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Calendar not found".into()))?;
    Ok(Json(json!(cal)))
}

pub async fn update_calendar(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(slug): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let existing = sqlx::query_as::<_, BookingCalendar>(
        "SELECT * FROM booking_calendars WHERE tenant_id = $1 AND slug = $2",
    )
    .bind(tid)
    .bind(&slug)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Calendar not found".into()))?;

    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(&existing.name);
    let desc = body
        .get("description")
        .and_then(|v| v.as_str())
        .or(existing.description.as_deref());
    let meta = body.get("metadata").cloned().or(existing.metadata);

    let cal = sqlx::query_as::<_, BookingCalendar>(
        r#"UPDATE booking_calendars SET name = $1, description = $2, metadata = $3, updated_at = NOW()
           WHERE id = $4 RETURNING id, tenant_id, name, slug, description, calendar_type, metadata, is_active, created_at, updated_at"#
    )
    .bind(name)
    .bind(desc)
    .bind(meta)
    .bind(existing.id)
    .fetch_one(&s.db)
    .await?;
    Ok(Json(json!(cal)))
}

// ── Slot Types ───────────────────────────────────────────────────────────

pub async fn list_slots(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(slug): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let slots = sqlx::query_as::<_, CalendarSlot>(
        r#"SELECT cs.* FROM calendar_slots cs
           JOIN booking_calendars bc ON cs.calendar_id = bc.id
           WHERE bc.tenant_id = $1 AND bc.slug = $2
           ORDER BY cs.sort_order"#,
    )
    .bind(tid)
    .bind(&slug)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!(slots)))
}

pub async fn create_slot(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(slug): Path<String>,
    Json(body): Json<CreateSlotRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let cal = sqlx::query_as::<_, BookingCalendar>(
        "SELECT * FROM booking_calendars WHERE tenant_id = $1 AND slug = $2",
    )
    .bind(tid)
    .bind(&slug)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Calendar not found".into()))?;

    let max_order: (Option<i32>,) =
        sqlx::query_as("SELECT MAX(sort_order) FROM calendar_slots WHERE calendar_id = $1")
            .bind(cal.id)
            .fetch_one(&s.db)
            .await?;

    let slot = sqlx::query_as::<_, CalendarSlot>(
        r#"INSERT INTO calendar_slots (calendar_id, slot_name, total_slots, filled_slots, default_duration_days, price_override, coreswift_tag_template, coreswift_list_id, sort_order)
           VALUES ($1, $2, $3, 0, $4, $5, $6, $7, $8)
           RETURNING *"#
    )
    .bind(cal.id)
    .bind(&body.slot_name)
    .bind(body.total_slots)
    .bind(body.default_duration_days)
    .bind(body.price_override.map(|p| rust_decimal::Decimal::try_from(p).unwrap_or_default()))
    .bind(&body.coreswift_tag_template)
    .bind(body.coreswift_list_id)
    .bind(max_order.0.unwrap_or(0) + 1)
    .fetch_one(&s.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!(slot))))
}

pub async fn update_slot(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((slug, slot_id)): Path<(String, Uuid)>,
    Json(body): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let _existing = sqlx::query_as::<_, CalendarSlot>(
        r#"SELECT cs.* FROM calendar_slots cs
           JOIN booking_calendars bc ON cs.calendar_id = bc.id
           WHERE bc.tenant_id = $1 AND bc.slug = $2 AND cs.id = $3"#,
    )
    .bind(tid)
    .bind(&slug)
    .bind(slot_id)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Slot not found".into()))?;

    let slot = sqlx::query_as::<_, CalendarSlot>(
        r#"UPDATE calendar_slots SET
            slot_name = COALESCE($1, slot_name),
            total_slots = COALESCE($2, total_slots),
            default_duration_days = COALESCE($3, default_duration_days),
            price_override = COALESCE($4, price_override),
            coreswift_tag_template = COALESCE($5, coreswift_tag_template),
            updated_at = NOW()
           WHERE id = $6 RETURNING *"#,
    )
    .bind(body.get("slot_name").and_then(|v| v.as_str()))
    .bind(
        body.get("total_slots")
            .and_then(|v| v.as_i64())
            .map(|v| v as i32),
    )
    .bind(
        body.get("default_duration_days")
            .and_then(|v| v.as_i64())
            .map(|v| v as i32),
    )
    .bind(
        body.get("price_override")
            .and_then(|v| v.as_f64())
            .map(|v| rust_decimal::Decimal::try_from(v).unwrap_or_default()),
    )
    .bind(body.get("coreswift_tag_template").and_then(|v| v.as_str()))
    .bind(slot_id)
    .fetch_one(&s.db)
    .await?;

    Ok(Json(json!(slot)))
}

pub async fn delete_slot(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((slug, slot_id)): Path<(String, Uuid)>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let result = sqlx::query(
        r#"DELETE FROM calendar_slots cs USING booking_calendars bc
           WHERE cs.calendar_id = bc.id AND bc.tenant_id = $1 AND bc.slug = $2 AND cs.id = $3"#,
    )
    .bind(tid)
    .bind(&slug)
    .bind(slot_id)
    .execute(&s.db)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Slot not found".into()));
    }
    Ok(Json(json!({"message": "Slot deleted"})))
}

// ── Questions & Availability ─────────────────────────────────────────────

pub async fn get_questions(
    State(_s): State<AppState>,
    Extension(_c): Extension<Claims>,
    Path(_slug): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let questions = BookingQuestionsResponse {
        questions: vec![
            BookingQuestion {
                key: "business_name".into(),
                label: "Business Name".into(),
                r#type: "text".into(),
                required: true,
                options: None,
            },
            BookingQuestion {
                key: "contact_name".into(),
                label: "Your Name".into(),
                r#type: "text".into(),
                required: true,
                options: None,
            },
            BookingQuestion {
                key: "contact_email".into(),
                label: "Email Address".into(),
                r#type: "email".into(),
                required: true,
                options: None,
            },
            BookingQuestion {
                key: "contact_phone".into(),
                label: "Phone Number".into(),
                r#type: "tel".into(),
                required: false,
                options: None,
            },
            BookingQuestion {
                key: "website".into(),
                label: "Business Website".into(),
                r#type: "url".into(),
                required: false,
                options: None,
            },
            BookingQuestion {
                key: "description".into(),
                label: "Tell us about your business / ad copy".into(),
                r#type: "textarea".into(),
                required: true,
                options: None,
            },
            BookingQuestion {
                key: "target_audience".into(),
                label: "Target Audience".into(),
                r#type: "text".into(),
                required: false,
                options: None,
            },
            BookingQuestion {
                key: "call_booking".into(),
                label: "Would you like a sales call to discuss details?".into(),
                r#type: "select".into(),
                required: false,
                options: Some(vec![
                    "No, proceed with booking".into(),
                    "Yes, call me back".into(),
                    "Email me instead".into(),
                ]),
            },
        ],
    };
    Ok(Json(json!(questions)))
}

#[derive(Deserialize)]
pub struct AvailableQuery {
    pub start: Option<String>,
    pub end: Option<String>,
}

pub async fn get_available(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(slug): Path<String>,
    Query(_query): Query<AvailableQuery>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let slots = sqlx::query_as::<_, CalendarSlot>(
        r#"SELECT cs.* FROM calendar_slots cs
           JOIN booking_calendars bc ON cs.calendar_id = bc.id
           WHERE bc.tenant_id = $1 AND bc.slug = $2 AND cs.is_active = true
           ORDER BY cs.sort_order"#,
    )
    .bind(tid)
    .bind(&slug)
    .fetch_all(&s.db)
    .await?;

    Ok(Json(json!(slots)))
}

// ── Public (no-auth) endpoints for embedded booking widgets ──────────────

#[derive(Deserialize)]
pub struct PublicTenantQuery {
    pub tenant: Option<String>,
}

pub async fn public_questions(Query(_q): Query<PublicTenantQuery>) -> ApiResult<impl IntoResponse> {
    let questions = BookingQuestionsResponse {
        questions: vec![
            BookingQuestion {
                key: "business_name".into(),
                label: "Business Name".into(),
                r#type: "text".into(),
                required: true,
                options: None,
            },
            BookingQuestion {
                key: "contact_name".into(),
                label: "Your Name".into(),
                r#type: "text".into(),
                required: true,
                options: None,
            },
            BookingQuestion {
                key: "contact_email".into(),
                label: "Email Address".into(),
                r#type: "email".into(),
                required: true,
                options: None,
            },
            BookingQuestion {
                key: "contact_phone".into(),
                label: "Phone Number".into(),
                r#type: "tel".into(),
                required: false,
                options: None,
            },
            BookingQuestion {
                key: "website".into(),
                label: "Business Website".into(),
                r#type: "url".into(),
                required: false,
                options: None,
            },
            BookingQuestion {
                key: "description".into(),
                label: "Tell us about your business / ad copy".into(),
                r#type: "textarea".into(),
                required: true,
                options: None,
            },
            BookingQuestion {
                key: "target_audience".into(),
                label: "Target Audience".into(),
                r#type: "text".into(),
                required: false,
                options: None,
            },
            BookingQuestion {
                key: "call_booking".into(),
                label: "Would you like a sales call to discuss details?".into(),
                r#type: "select".into(),
                required: false,
                options: Some(vec![
                    "No, proceed with booking".into(),
                    "Yes, call me back".into(),
                    "Email me instead".into(),
                ]),
            },
        ],
    };
    Ok(Json(json!(questions)))
}

pub async fn public_available(
    State(s): State<AppState>,
    Path(tenant_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let slots = sqlx::query_as::<_, CalendarSlot>(
        r#"SELECT cs.* FROM calendar_slots cs
           JOIN booking_calendars bc ON cs.calendar_id = bc.id
           WHERE bc.tenant_id = $1 AND bc.is_active = true AND cs.is_active = true
           ORDER BY bc.name, cs.sort_order"#,
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await?;

    Ok(Json(json!(slots)))
}

pub async fn public_create_booking(
    State(s): State<AppState>,
    Json(body): Json<CreateBookingRequest>,
) -> ApiResult<impl IntoResponse> {
    // LEGACY ARM — kept because the directory app (ZaarHub) posts here with a calendar slug and no
    // workspace. It resolves the calendar by slug GLOBALLY, which is only unambiguous because slugs
    // are unique per workspace, not fleet-wide; the hosted-calendar door below
    // (`create_booking_for_tenant`) is the tenant-scoped one, resolved from the request's Host, and
    // is what the hosted page uses. Moving this arm to a required workspace field would break that
    // external caller, so it stays as it is and the scoped door is the one to extend.
    let cal = sqlx::query_as::<_, BookingCalendar>(
        "SELECT * FROM booking_calendars WHERE slug = $1 AND is_active = true",
    )
    .bind(&body.calendar_slug)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Calendar not found".into()))?;

    let tenant_id = cal.tenant_id;
    let (booking, slot_position, tag) = insert_booking(&s.db, tenant_id, cal, body).await?;

    Ok(Json(json!({
        "booking_id": booking.id,
        "status": "active",
        "slot_position": slot_position,
        "start_date": booking.start_date.to_string(),
        "end_date": booking.end_date.to_string(),
        "tag": tag
    })))
}

/// Book a slot on a calendar that belongs to an EXPLICITLY resolved workspace — the hosted calendar
/// address arm (kanban t_8457bfef). The workspace comes from the request's `Host` header, so a
/// booking can never be written into a workspace the caller did not reach by its own address, and
/// the calendar is looked up by `(tenant_id, slug)` so two workspaces that happen to share a
/// calendar slug cannot book into each other.
pub async fn create_booking_for_tenant(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    body: CreateBookingRequest,
) -> Result<(SlotBooking, i32, Option<String>), AppError> {
    let cal = sqlx::query_as::<_, BookingCalendar>(
        "SELECT * FROM booking_calendars WHERE tenant_id = $1 AND slug = $2 AND is_active = true",
    )
    .bind(tenant_id)
    .bind(&body.calendar_slug)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound("Calendar not found".into()))?;
    insert_booking(db, tenant_id, cal, body).await
}

/// The one booking WRITER both public doors call: slot resolution, capacity check, the row, the
/// capacity increment, the scoring event and the round-robin hand-off. Extracted so the two doors
/// cannot drift into two different booking rules.
async fn insert_booking(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    cal: BookingCalendar,
    body: CreateBookingRequest,
) -> Result<(SlotBooking, i32, Option<String>), AppError> {
    // ── THE FLEET LEAD-CAPTURE CONTRACT (David, 2026-12-07) ───────────────────────────────────────
    // ONE booking writer serves both public doors (the legacy slug arm and the Host-scoped hosted
    // page), so the rule lives HERE and every caller answers the same 422 sentence:
    // `/opt/swift/docs/lead-capture-contract.md`. Before this, a hosted booking accepted
    // `contains('@')` and five characters, and no phone was ever looked at.
    let mut body = body;
    body.contact_email = crate::lead_capture::email("Email", &body.contact_email)?;
    if let Some(p) = body
        .contact_phone
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        body.contact_phone = crate::lead_capture::phone("Phone", p)?;
    } else {
        body.contact_phone = None;
    }
    if let Some(n) = body
        .contact_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        body.contact_name = Some(crate::lead_capture::person_name("Name", n)?);
    }
    // This door's own form asks for the business name and marks it required (a directory enquiry
    // needs to name the business). A blank one is refused in the same voice; a present one obeys the
    // contract's length and control-character rule.
    body.business_name =
        crate::lead_capture::business_name(&body.business_name)?.ok_or_else(|| {
            AppError::Validation("Business name: Please enter your business name.".into())
        })?;

    // Look up slot — by ID if provided, otherwise use slot_name or default to listed
    let slot = if let Some(slot_id) = body.slot_id {
        sqlx::query_as::<_, CalendarSlot>(
            "SELECT * FROM calendar_slots WHERE id = $1 AND calendar_id = $2 AND is_active = true",
        )
        .bind(slot_id)
        .bind(cal.id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| AppError::NotFound("Slot type not found".into()))?
    } else {
        // Try to find by slot_name if provided, else first known slot
        let slot_name = body.slot_name.as_deref().unwrap_or("Featured Listing");
        sqlx::query_as::<_, CalendarSlot>(
            "SELECT * FROM calendar_slots WHERE slot_name = $1 AND calendar_id = $2 AND is_active = true"
        )
        .bind(slot_name)
        .bind(cal.id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Slot '{}' not available for this calendar", slot_name)))?
    };

    if slot.total_slots != -1 && slot.filled_slots >= slot.total_slots {
        return Err(AppError::Validation("No slots available".into()));
    }

    // ── A PRICED SLOT IS NOT FREE (kanban B220, 2026-11-21) ────────────────────────────────────────
    // `calendar_slots.price_override` and `booking_resources.price_cents` both exist and the console
    // sells "individually priced positions", but NOTHING in this app ever took a payment: the booking
    // was created `active`, `price_paid` stayed null and the customer got the slot for nothing. A
    // priced slot is now REFUSED, in the open, while this deployment has no payment provider to charge
    // through — a refusal that costs a sale is honest; giving the product away while the calendar says
    // it costs money is not, and it teaches the buyer that the price is decorative.
    let price_cents: Option<i64> = sqlx::query_scalar::<_, Option<rust_decimal::Decimal>>(
        "SELECT price_override FROM calendar_slots WHERE id = $1",
    )
    .bind(slot.id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    .flatten()
    .map(|d| {
        (d * rust_decimal::Decimal::from(100))
            .round()
            .to_string()
            .parse::<i64>()
            .unwrap_or(0)
    });

    if let Some(cents) = price_cents.filter(|c| *c > 0) {
        let amount = format!("{}.{:02}", cents / 100, cents % 100);
        return Err(AppError::Validation(format!(
            "This slot is priced at {amount} and card payments are not set up for this business yet, so \
             it cannot be booked — nothing was reserved and nothing was charged. The business can take \
             bookings for free slots until payments are switched on."
        )));
    }

    let start_date = chrono::NaiveDate::parse_from_str(&body.start_date, "%Y-%m-%d")
        .map_err(|_| AppError::Validation("Invalid start_date format (YYYY-MM-DD)".into()))?;
    let days = body.duration_days.unwrap_or(slot.default_duration_days);
    let end_date = start_date + chrono::Duration::days(days as i64);

    let max_pos: (Option<i32>,) = sqlx::query_as(
        "SELECT MAX(slot_position) FROM slot_bookings WHERE calendar_id = $1 AND slot_id = $2 AND status = 'active'"
    )
    .bind(cal.id)
    .bind(slot.id)
    .fetch_one(db)
    .await?;
    let slot_position = max_pos.0.unwrap_or(0) + 1;

    let mut meta = serde_json::Map::new();
    meta.insert("website".into(), json!(body.website));
    meta.insert("description".into(), json!(body.description));
    meta.insert("target_audience".into(), json!(body.target_audience));
    meta.insert("call_booking".into(), json!(body.call_booking));
    meta.insert("contact_name".into(), json!(body.contact_name));
    meta.insert("source".into(), json!("directory_booking"));

    let booking = sqlx::query_as::<_, SlotBooking>(
        r#"INSERT INTO slot_bookings (tenant_id, calendar_id, slot_id, business_name, contact_name, contact_email, contact_phone,
            website, description, target_audience, call_booking, start_date, end_date, slot_position, status, metadata)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, 'active', $15)
           RETURNING *"#
    )
    .bind(tenant_id)
    .bind(cal.id)
    .bind(slot.id)
    .bind(&body.business_name)
    .bind(&body.contact_name)
    .bind(&body.contact_email)
    .bind(&body.contact_phone)
    .bind(&body.website)
    .bind(&body.description)
    .bind(&body.target_audience)
    .bind(&body.call_booking)
    .bind(start_date)
    .bind(end_date)
    .bind(slot_position)
    .bind(serde_json::Value::Object(meta))
    .fetch_one(db)
    .await?;

    // Free booking — increment filled_slots immediately (no payment step)
    sqlx::query("UPDATE calendar_slots SET filled_slots = filled_slots + 1 WHERE id = $1")
        .bind(slot.id)
        .execute(db)
        .await?;

    // Fire scoring event: booking completed → +50 points
    if let Some(cid) = booking.contact_id {
        let _ = engine::calculate_score(db, tenant_id, cid, "booking_completed").await;
    }

    // Round-robin assignment: fire-and-forget so booking response is not delayed
    if let Some(team_id) =
        crate::round_robin::engine::find_team_for_calendar(db, booking.calendar_id).await
    {
        let db: sqlx::PgPool = (*db).clone();
        crate::tenant_context::spawn_scoped(async move {
            if let Err(e) = crate::round_robin::engine::assign_lead(
                &db,
                team_id,
                Some(booking.id),
                booking.contact_id,
            )
            .await
            {
                tracing::error!("round-robin assignment failed: {}", e);
            }
        });
    }

    let tag = slot.coreswift_tag_template.as_ref().map(|t| {
        t.replace(
            "{city}",
            cal.metadata
                .as_ref()
                .and_then(|m| m.get("city_slug"))
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        )
    });

    Ok((booking, slot_position, tag))
}

// ── Payment / Checkout ───────────────────────────────────────────────────

// (retired) create_checkout — see the note on the route in `bookings::mod`. Kept out of the tree
// rather than left dead: an endpoint no writer can feed and no screen can offer is not a feature.

pub async fn list_bookings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let bookings = sqlx::query_as::<_, SlotBooking>(
        "SELECT * FROM slot_bookings WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(tid)
    .fetch_all(&s.db)
    .await?;

    Ok(Json(json!(bookings)))
}

pub async fn get_booking(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let booking = sqlx::query_as::<_, SlotBooking>(
        "SELECT * FROM slot_bookings WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Booking not found".into()))?;

    Ok(Json(json!(booking)))
}

pub async fn cancel_booking(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let booking = sqlx::query_as::<_, SlotBooking>(
        "UPDATE slot_bookings SET status = 'cancelled', updated_at = NOW() WHERE id = $1 AND tenant_id = $2 RETURNING *"
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Booking not found".into()))?;

    sqlx::query(
        "UPDATE calendar_slots SET filled_slots = GREATEST(filled_slots - 1, 0) WHERE id = $1",
    )
    .bind(booking.slot_id)
    .execute(&s.db)
    .await?;

    Ok(Json(json!({"success": true, "status": "cancelled"})))
}
