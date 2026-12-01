//! The ONE writer for calendar rows (kanban t_06fe2335).
//!
//! `events` holds two populations: calendar events (a date, a time, a title) and the webhook /
//! activity stream (`source='private_email'`, telnyx, ingest …). This module is the single place a
//! CALENDAR row is created or changed. The console's `POST /api/events` calls it, and a CalDAV `PUT`
//! calls it too — with a source marker, never with its own INSERT. A second insert path is how the
//! two doors drift: the console would save an event the phone could not see, or the phone would save
//! one whose ETag the console never moves.
//!
//! The stamps a client depends on (`ical_uid`, `etag`, `sequence`, `last_modified`) are NOT set here.
//! They are set by the `events_calendar_stamp` trigger from migration 247, so every writer that
//! exists today — and every one written next month — is covered by the database rather than by this
//! function being the only one anybody remembers to call. This function's job is to validate the
//! shape and to name the calendar columns.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

/// Everything a calendar event is, in the app's own vocabulary (local date + time + the zone the
/// pair is expressed in). No UTC here: the conversion happens at the client edge, in
/// `src/dav/caldav.rs`, and nowhere else.
#[derive(Debug, Clone)]
pub struct CalendarEventInput {
    pub title: String,
    pub description: Option<String>,
    pub event_date: NaiveDate,
    pub start_time: Option<NaiveTime>,
    pub end_time: Option<NaiveTime>,
    pub location: Option<String>,
    /// IANA zone name. Validated by the caller that converts (CalDAV) or defaulted (console).
    pub tzid: String,
    /// Authoritative duration when the event crosses midnight (a `time` column cannot say
    /// "01:00 tomorrow"). `None` means "use end_time on the same day".
    pub duration_minutes: Option<i32>,
    pub status: Option<String>,
    pub event_type: String,
    /// `manual` for the console, `caldav` for a phone. Distinguishes the door, never the data.
    pub source: String,
    pub created_by: Option<Uuid>,
}

/// What the caller needs back to answer a client: identity, ETag and revision.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WrittenEvent {
    pub id: Uuid,
    pub ical_uid: Uuid,
    pub etag: String,
    pub sequence: i32,
    pub last_modified: DateTime<Utc>,
}

/// The shape checks both doors share. A refusal names the field in a sentence a person can act on.
pub fn validate(input: &CalendarEventInput) -> Result<(), AppError> {
    if input.title.trim().is_empty() {
        return Err(AppError::Validation("An event needs a title.".to_string()));
    }
    if input.title.chars().count() > 255 {
        return Err(AppError::Validation(
            "An event title can be at most 255 characters.".to_string(),
        ));
    }
    if let (Some(start), Some(end)) = (input.start_time, input.end_time) {
        // A time-only column cannot express "ends tomorrow", so an end at or before the start is
        // allowed ONLY when the caller also states how long the event really lasts.
        if end <= start && input.duration_minutes.is_none() {
            return Err(AppError::Validation(
                "The end time must be after the start time.".to_string(),
            ));
        }
    }
    if let Some(minutes) = input.duration_minutes {
        if minutes <= 0 || minutes > 10_080 {
            return Err(AppError::Validation(
                "An event can last from one minute to seven days.".to_string(),
            ));
        }
    }
    Ok(())
}

/// Insert one calendar row. `requested_uid` is the CalDAV file name's UID; the console passes `None`
/// and lets the trigger mint one.
pub async fn create(
    db: &PgPool,
    tenant_id: Uuid,
    requested_uid: Option<Uuid>,
    input: &CalendarEventInput,
) -> Result<WrittenEvent, AppError> {
    validate(input)?;
    let written = sqlx::query_as::<_, WrittenEvent>(
        r#"INSERT INTO events
             (id, tenant_id, title, description, event_date, start_time, end_time, location,
              event_type, status, created_by, source, payload, ical_uid, tzid, duration_minutes)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, COALESCE($10, 'scheduled'),
                   (SELECT id FROM users WHERE id = $11::uuid), $12, '{}'::jsonb, $13, $14, $15)
           RETURNING id, COALESCE(ical_uid, id) AS ical_uid, COALESCE(etag, md5(id::text)) AS etag, \
                      sequence, last_modified"#,
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(input.title.trim())
    .bind(&input.description)
    .bind(input.event_date)
    .bind(input.start_time)
    .bind(input.end_time)
    .bind(&input.location)
    .bind(&input.event_type)
    .bind(&input.status)
    .bind(input.created_by)
    .bind(&input.source)
    .bind(requested_uid)
    .bind(&input.tzid)
    .bind(input.duration_minutes)
    .fetch_one(db)
    .await
    .map_err(map_sqlx)?;
    Ok(written)
}

/// Change an existing calendar row. The trigger bumps SEQUENCE and re-stamps the ETag; this function
/// never writes them (a handler that set its own ETag would disagree with the database the moment
/// another writer touched the row).
pub async fn update(
    db: &PgPool,
    tenant_id: Uuid,
    id: Uuid,
    input: &CalendarEventInput,
) -> Result<Option<WrittenEvent>, AppError> {
    validate(input)?;
    let written = sqlx::query_as::<_, WrittenEvent>(
        r#"UPDATE events
              SET title = $3, description = $4, event_date = $5, start_time = $6, end_time = $7,
                  location = $8, status = COALESCE($9, status),
                  event_type = COALESCE(NULLIF($10, ''), event_type),
                  tzid = $11, duration_minutes = $12, updated_at = now()
            WHERE id = $1 AND tenant_id = $2 AND ical_uid IS NOT NULL
        RETURNING id, COALESCE(ical_uid, id) AS ical_uid, COALESCE(etag, md5(id::text)) AS etag, \
                      sequence, last_modified"#,
    )
    .bind(id)
    .bind(tenant_id)
    .bind(input.title.trim())
    .bind(&input.description)
    .bind(input.event_date)
    .bind(input.start_time)
    .bind(input.end_time)
    .bind(&input.location)
    .bind(&input.status)
    .bind(&input.event_type)
    .bind(&input.tzid)
    .bind(input.duration_minutes)
    .fetch_optional(db)
    .await
    .map_err(map_sqlx)?;
    Ok(written)
}

/// Remove one calendar row. Returns whether a row was actually deleted, so a second DELETE can
/// answer 404 instead of pretending.
pub async fn delete(db: &PgPool, tenant_id: Uuid, id: Uuid) -> Result<bool, AppError> {
    let deleted: Option<Uuid> = sqlx::query_scalar::<_, Uuid>(
        "DELETE FROM events WHERE id = $1 AND tenant_id = $2 AND ical_uid IS NOT NULL RETURNING id",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(map_sqlx)?;
    Ok(deleted.is_some())
}

fn map_sqlx(error: sqlx::Error) -> AppError {
    // A duplicate `(tenant_id, ical_uid)` means two writers raced for the same UID. That is a
    // conflict the client must resolve by re-reading, not a 500.
    if let sqlx::Error::Database(ref db_error) = error {
        if db_error.code().as_deref() == Some("23505") {
            return AppError::Conflict(
                "An event with that identifier already exists. Read it again and save your change."
                    .to_string(),
            );
        }
    }
    AppError::from(error)
}
