//! BOOKINGS STAY HERE; CALENDARS MIRROR THEM.
//!
//! CoreSwift is the system of record for a workspace's bookings. A connected Google Calendar is a
//! MIRROR in both directions, and that is a deliberate choice, not a shortcut:
//!
//! * **PUSH** — every booking on a connected calendar becomes one timed event (customer, position,
//!   slot, source). The event id is stored on the booking, so a reschedule PATCHes that event and a
//!   cancellation DELETEs it. It never writes a second event for the same slot.
//! * **PULL BUSY** — the calendar's own events (a dentist appointment, a school run) are copied into
//!   `booking_external_busy` and subtracted from availability, so a slot the owner is busy in
//!   elsewhere is never offered on the booking page. Cached for [`BUSY_CACHE_SECS`] so a page load
//!   does not call Google, and every blocked slot can be traced to the event that blocked it.
//! * **INTAKE** — `POST /api/external/bookings` lets a spoke (MissedCall's light booking, a phone
//!   system, any future app) create a booking with the workspace's own API key. It lands on the same
//!   calendar, the same timeline and the same contact capture as a booking-page order, is tagged
//!   with its source, and is idempotent on `external_ref` so a retry cannot double-book.
//!
//! WHY NOT THE OTHER WAY ROUND: if Google owned the truth, the same 10:00 slot could be sold twice
//! — once on the booking page, once by phone — because neither channel sees the other. Here every
//! channel writes one row, and availability is computed from that one row.

pub mod google;
pub mod intake;

use axum::{extract::State, Extension, Json};
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::HashSet;
use uuid::Uuid;

use crate::booking::models::TenantId;
use crate::errors::ApiResult;

/// How long a pulled busy list is trusted. Short on purpose: a calendar change is visible to the
/// booking page within one worker tick, and a page load never waits for Google.
pub const BUSY_CACHE_SECS: i64 = 120;
/// How far forward the mirror looks (and therefore how far busy time is enforced).
const PULL_HORIZON_DAYS: i64 = 120;
/// Bookings older than this are not pushed: a calendar mirror is a forward-looking thing.
const PUSH_LOOKBACK_DAYS: i64 = 1;
/// One tick pushes at most this many events, so a backlog cannot hold the worker forever.
const PUSH_BATCH: i64 = 200;

pub fn source_allowed(raw: &str) -> Option<&'static str> {
    match raw
        .trim()
        .to_ascii_lowercase()
        .replace(['-', ' '], "_")
        .as_str()
    {
        "booking_page" | "page" | "booking" | "web" => Some("booking_page"),
        "missed_call" | "missedcall" | "missed_call_respondr" | "missedcallrespondr" | "call" => {
            Some("missed_call")
        }
        "manual" | "console" | "operator" => Some("manual"),
        "external_api" | "api" | "spoke" | "integration" => Some("external_api"),
        _ => None,
    }
}

// ─────────────────────────────────────────────────────────────── the connection

#[derive(Debug, Clone)]
pub struct Connection {
    pub tenant_id: Uuid,
    pub calendar_id: Uuid,
    pub calendar_name: String,
    pub calendar_slug: String,
    pub timezone: String,
    pub refresh_token: String,
    pub provider_calendar_id: String,
}

/// The calendar's mirror grant, or `None` when nothing is connected.
pub async fn connection(
    db: &PgPool,
    tenant: Uuid,
    calendar_id: Uuid,
) -> Result<Option<Connection>, sqlx::Error> {
    let row: Option<(Uuid, String, String, String, Option<String>, Option<String>)> =
        sqlx::query_as(
            "SELECT tenant_id, name, slug, timezone, google_refresh_token, google_calendar_id \
           FROM booking_calendars WHERE id = $1 AND tenant_id = $2",
        )
        .bind(calendar_id)
        .bind(tenant)
        .fetch_optional(db)
        .await?;
    Ok(row.and_then(
        |(tenant_id, calendar_name, calendar_slug, timezone, token, gcal)| {
            let stored = token?;
            // Sealed at rest (t_706da9df); `open` tolerates a legacy plaintext row.
            let refresh_token = crate::secret_box::open(tenant_id, &stored);
            if refresh_token.trim().is_empty() {
                return None;
            }
            Some(Connection {
                tenant_id,
                calendar_id,
                calendar_name,
                calendar_slug,
                timezone,
                refresh_token,
                provider_calendar_id: gcal
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or_else(|| "primary".to_string()),
            })
        },
    ))
}

// ──────────────────────────────────────────────── is the mirror trustworthy right now?

/// How old a successful pull may be before availability stops being promised on it (kanban
/// t_70fd9e01). The worker refreshes every connected calendar on its 60-second tick and the pull
/// itself caches for [`BUSY_CACHE_SECS`], so a healthy mirror's `last_pull_at` is never more than a
/// couple of minutes old. Fifteen minutes therefore means the tick died or every pull has failed for
/// a quarter of an hour — long enough for a slot to have been taken elsewhere.
pub const SYNC_STALE_MINUTES: i64 = 15;

/// What a caller may believe about this calendar's external mirror, in one object (kanban
/// t_70fd9e01).
///
/// `synced=false` does NOT mean "this calendar is broken": it means availability here cannot be
/// verified against the owner's own calendar right now — never pulled, the last pull failed, or the
/// last pull is older than [`SYNC_STALE_MINUTES`]. A caller that gets `synced=false` must warn or
/// fall back rather than promise a time. A calendar with no external calendar connected is
/// `synced=true`: there is nothing outside this app that could be missing from its busy set.
#[derive(Debug, Clone, Serialize)]
pub struct SyncState {
    pub connected: bool,
    pub synced: bool,
    pub stale: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_pull_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_pull_error: Option<String>,
    pub stale_after_minutes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The verdict, as pure arithmetic so it can be tested without a database.
///
/// Returns `(synced, stale, reason)`. `connected=false` always means "nothing to verify" — the
/// calendar's busy set is this app's own rows.
pub fn verdict(
    connected: bool,
    last_pull_at: Option<DateTime<Utc>>,
    last_pull_error: Option<&str>,
    now: DateTime<Utc>,
) -> (bool, bool, Option<String>) {
    if !connected {
        return (true, false, None);
    }
    if let Some(err) = last_pull_error.filter(|e| !e.trim().is_empty()) {
        // A recorded failure is the truth even if an older successful pull is still inside the
        // window: the busy cache was not refreshed, so anything the owner added since is missing.
        return (
            false,
            true,
            Some(format!("The connected calendar could not be read: {err}")),
        );
    }
    match last_pull_at {
        None => (
            false,
            true,
            Some(
                "The connected calendar has not been read yet, so availability cannot be verified."
                    .to_string(),
            ),
        ),
        Some(at) => {
            let age = (now - at).num_minutes();
            if age > SYNC_STALE_MINUTES {
                (
                    false,
                    true,
                    Some(format!(
                        "Calendar sync is stale: the last successful read was {age} minutes ago."
                    )),
                )
            } else {
                (true, false, None)
            }
        }
    }
}

/// Read the mirror's freshness for one calendar. Tenancy is proved by [`connection`] — it answers
/// only for a calendar the tenant owns — so a foreign calendar id can never read another workspace's
/// sync state.
pub async fn sync_state(
    db: &PgPool,
    tenant: Uuid,
    calendar_id: Uuid,
) -> Result<SyncState, sqlx::Error> {
    if connection(db, tenant, calendar_id).await?.is_none() {
        // Nothing connected: availability is computed entirely from this app's own rows, so there is
        // no outside fact that could make an offered slot wrong.
        return Ok(SyncState {
            connected: false,
            synced: true,
            stale: false,
            last_pull_at: None,
            last_pull_error: None,
            stale_after_minutes: SYNC_STALE_MINUTES,
            reason: None,
        });
    }
    let row: Option<(Option<DateTime<Utc>>, Option<String>)> = sqlx::query_as(
        "SELECT last_pull_at, last_pull_error FROM booking_calendar_sync WHERE calendar_id = $1",
    )
    .bind(calendar_id)
    .fetch_optional(db)
    .await?;
    let (last_pull_at, last_pull_error) = row.unwrap_or((None, None));
    let (synced, stale, reason) =
        verdict(true, last_pull_at, last_pull_error.as_deref(), Utc::now());
    Ok(SyncState {
        connected: true,
        synced,
        stale,
        last_pull_at,
        last_pull_error,
        stale_after_minutes: SYNC_STALE_MINUTES,
        reason,
    })
}

// ─────────────────────────────────────────────────────────────── push (CoreSwift → calendar)

#[derive(Debug, Default, Serialize)]
pub struct PushReport {
    pub created: i64,
    pub updated: i64,
    pub removed: i64,
    pub unchanged: i64,
    pub failed: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(sqlx::FromRow)]
struct SyncRow {
    id: Uuid,
    customer_name: String,
    customer_email: String,
    resource_name: String,
    source: String,
    notes: String,
    status: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    external_event_id: Option<String>,
    external_event_starts: Option<DateTime<Utc>>,
    external_event_ends: Option<DateTime<Utc>>,
}

/// Write every booking change on this calendar into the mirror. `retry_failed` is what the console's
/// "Sync now" sets: a failed push is retried on the next manual sync, never on every tick (a broken
/// grant would otherwise hammer the provider once a minute).
pub async fn push(db: &PgPool, c: &Connection, retry_failed: bool) -> PushReport {
    let mut report = PushReport::default();
    let token =
        match crate::google_calendar::access_token_for(db, c.tenant_id, &c.refresh_token).await {
            Ok(t) => t,
            Err(e) => {
                report.error = Some(e);
                return report;
            }
        };
    let (api_base, _) = google::endpoints(db, c.tenant_id).await;

    let rows: Vec<SyncRow> = match sqlx::query_as(
        r#"SELECT b.id,
                  o.customer_name,
                  o.customer_email,
                  r.name AS resource_name,
                  b.source,
                  COALESCE(o.notes, '') AS notes,
                  b.status,
                  b.starts_at,
                  b.ends_at,
                  b.external_event_id,
                  b.external_event_starts,
                  b.external_event_ends
             FROM booking_bookings b
             JOIN booking_orders o ON o.id = b.order_id
             JOIN booking_resources r ON r.id = b.resource_id
            WHERE o.calendar_id = $1
              AND o.tenant_id = $2
              AND (
                    b.status = 'cancelled'
                 OR (b.status IN ('held', 'confirmed')
                     AND b.starts_at > now() - ($3::int * interval '1 day')
                     AND (b.status = 'confirmed' OR b.hold_expires_at > now()))
              )
              AND ($4 OR b.external_sync_state <> 'failed')
              AND (b.external_event_id IS NULL
                   OR b.status = 'cancelled'
                   OR b.external_event_starts IS DISTINCT FROM b.starts_at
                   OR b.external_event_ends IS DISTINCT FROM b.ends_at)
            ORDER BY b.starts_at
            LIMIT $5"#,
    )
    .bind(c.calendar_id)
    .bind(c.tenant_id)
    .bind(PUSH_LOOKBACK_DAYS as i32)
    .bind(retry_failed)
    .bind(PUSH_BATCH)
    .fetch_all(db)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            report.error = Some(format!("could not read bookings: {e}"));
            return report;
        }
    };

    for r in rows {
        if r.status == "cancelled" {
            match &r.external_event_id {
                None => {
                    let _ = sqlx::query(
                        "UPDATE booking_bookings SET external_sync_state = 'cancelled', external_sync_error = NULL WHERE id = $1",
                    )
                    .bind(r.id)
                    .execute(db)
                    .await;
                }
                Some(event_id) => {
                    let outcome =
                        google::delete_event(&api_base, &token, &c.provider_calendar_id, event_id)
                            .await;
                    match outcome {
                        Ok(()) => {
                            report.removed += 1;
                            let _ = sqlx::query(
                                "UPDATE booking_bookings SET external_event_id = NULL, external_event_starts = NULL,
                                        external_event_ends = NULL, external_sync_state = 'cancelled',
                                        external_sync_error = NULL, external_synced_at = now() WHERE id = $1",
                            )
                            .bind(r.id)
                            .execute(db)
                            .await;
                        }
                        // Already gone in the provider: the mirror is correct, not broken.
                        Err(e) if e.starts_with("404") || e.starts_with("410") => {
                            report.removed += 1;
                            let _ = sqlx::query(
                                "UPDATE booking_bookings SET external_event_id = NULL, external_sync_state = 'cancelled',
                                        external_sync_error = NULL, external_synced_at = now() WHERE id = $1",
                            )
                            .bind(r.id)
                            .execute(db)
                            .await;
                        }
                        Err(e) => {
                            report.failed += 1;
                            record_failure(db, r.id, &e).await;
                        }
                    }
                }
            }
            continue;
        }

        let body = google::booking_event(
            &c.calendar_name,
            &r.customer_name,
            &r.customer_email,
            &r.resource_name,
            &r.source,
            &r.notes,
            r.id,
            c.calendar_id,
            r.starts_at,
            r.ends_at,
        );

        match &r.external_event_id {
            None => {
                match google::insert_event(&api_base, &token, &c.provider_calendar_id, &body).await
                {
                    Ok(event_id) => {
                        // COMPARE-AND-SET (measured: a create nudges the mirror twice — once from
                        // `create_order`, once from the intake — so two pushes can see the same
                        // booking with no event id and BOTH insert, leaving two events for one
                        // booking). Only the push that wins this guarded UPDATE keeps its event; the
                        // loser removes the one it just made, so the calendar holds exactly one.
                        let claimed = sqlx::query(
                            "UPDATE booking_bookings SET external_event_id = $2, external_event_starts = $3,
                                    external_event_ends = $4, external_synced_at = now(),
                                    external_sync_state = 'synced', external_sync_error = NULL
                              WHERE id = $1 AND external_event_id IS NULL",
                        )
                        .bind(r.id)
                        .bind(&event_id)
                        .bind(r.starts_at)
                        .bind(r.ends_at)
                        .execute(db)
                        .await
                        .map(|r| r.rows_affected())
                        .unwrap_or(0);
                        if claimed == 1 {
                            report.created += 1;
                        } else {
                            let _ = google::delete_event(
                                &api_base,
                                &token,
                                &c.provider_calendar_id,
                                &event_id,
                            )
                            .await;
                            report.unchanged += 1;
                        }
                    }
                    Err(e) => {
                        report.failed += 1;
                        record_failure(db, r.id, &e).await;
                    }
                }
            }
            Some(event_id) => {
                let moved = r.external_event_starts != Some(r.starts_at)
                    || r.external_event_ends != Some(r.ends_at);
                if !moved {
                    report.unchanged += 1;
                    continue;
                }
                match google::patch_event(
                    &api_base,
                    &token,
                    &c.provider_calendar_id,
                    event_id,
                    &body,
                )
                .await
                {
                    Ok(()) => {
                        report.updated += 1;
                        let _ = sqlx::query(
                            "UPDATE booking_bookings SET external_event_starts = $2, external_event_ends = $3,
                                    external_synced_at = now(), external_sync_state = 'synced',
                                    external_sync_error = NULL WHERE id = $1",
                        )
                        .bind(r.id)
                        .bind(r.starts_at)
                        .bind(r.ends_at)
                        .execute(db)
                        .await;
                    }
                    Err(e) => {
                        report.failed += 1;
                        record_failure(db, r.id, &e).await;
                    }
                }
            }
        }
    }

    let summary = if report.failed > 0 {
        Some(format!(
            "{} booking(s) could not be mirrored",
            report.failed
        ))
    } else {
        None
    };
    record_push(db, c, summary.as_deref()).await;
    report.error = summary;
    report
}

async fn record_failure(db: &PgPool, booking_id: Uuid, err: &str) {
    let short: String = err.chars().take(300).collect();
    let _ = sqlx::query(
        "UPDATE booking_bookings SET external_sync_state = 'failed', external_sync_error = $2 WHERE id = $1",
    )
    .bind(booking_id)
    .bind(short)
    .execute(db)
    .await;
}

// ─────────────────────────────────────────────────────────────── pull (calendar → busy)

#[derive(Debug, Default, Serialize)]
pub struct PullReport {
    pub cached: bool,
    pub events: i64,
    pub busy: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_pull_at: Option<DateTime<Utc>>,
}

/// Read the calendar's own events into the busy cache. Busy time CoreSwift itself pushed is skipped
/// by event id, so a booking never blocks its own slot twice.
pub async fn pull(db: &PgPool, c: &Connection, force: bool) -> PullReport {
    let state_row: Option<(Option<DateTime<Utc>>, Option<String>, i32)> = sqlx::query_as(
        "SELECT last_pull_at, last_pull_error, external_event_count \
           FROM booking_calendar_sync WHERE calendar_id = $1",
    )
    .bind(c.calendar_id)
    .fetch_optional(db)
    .await
    .unwrap_or(None);

    if !force {
        if let Some((Some(last), _, event_count)) = &state_row {
            if (Utc::now() - *last).num_seconds() < BUSY_CACHE_SECS {
                return PullReport {
                    cached: true,
                    events: *event_count as i64,
                    busy: count_busy(db, c.calendar_id).await,
                    last_pull_at: Some(*last),
                    error: None,
                };
            }
        }
    }

    let token =
        match crate::google_calendar::access_token_for(db, c.tenant_id, &c.refresh_token).await {
            Ok(t) => t,
            Err(e) => {
                record_pull(db, c, None, Some(&e), 0).await;
                return PullReport {
                    error: Some(e),
                    ..Default::default()
                };
            }
        };
    let (api_base, _) = google::endpoints(db, c.tenant_id).await;
    let now = Utc::now();
    let events = match google::list_events(
        &api_base,
        &token,
        &c.provider_calendar_id,
        now - Duration::days(7),
        now + Duration::days(PULL_HORIZON_DAYS),
    )
    .await
    {
        Ok(events) => events,
        Err(e) => {
            record_pull(db, c, None, Some(&e), 0).await;
            return PullReport {
                error: Some(e),
                ..Default::default()
            };
        }
    };

    // Events WE wrote are not "busy elsewhere": the booking itself already blocks that slot.
    let ours: HashSet<String> = sqlx::query_scalar(
        "SELECT external_event_id FROM booking_bookings \
          WHERE tenant_id = $1 AND external_event_id IS NOT NULL",
    )
    .bind(c.tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect();

    let tz = c
        .timezone
        .parse::<chrono_tz::Tz>()
        .unwrap_or(chrono_tz::UTC);

    let mut parsed: Vec<(String, String, DateTime<Utc>, DateTime<Utc>, bool)> = Vec::new();
    for e in &events {
        if e.status.as_deref() == Some("cancelled") {
            continue;
        }
        if e.transparency.as_deref() == Some("transparent") {
            continue;
        }
        if ours.contains(&e.id) {
            continue;
        }
        let (Some(start), Some(end)) = (e.start.as_ref(), e.end.as_ref()) else {
            continue;
        };
        let (s, s_all_day) = match (start.date_time.as_deref(), start.date.as_deref()) {
            (Some(dt), _) => match DateTime::parse_from_rfc3339(dt) {
                Ok(v) => (v.with_timezone(&Utc), false),
                Err(_) => continue,
            },
            (None, Some(d)) => match NaiveDate::parse_from_str(d, "%Y-%m-%d") {
                Ok(day) => match tz.from_local_datetime(&day.and_hms_opt(0, 0, 0).unwrap()) {
                    chrono::LocalResult::Single(v) => (v.with_timezone(&Utc), true),
                    _ => continue,
                },
                Err(_) => continue,
            },
            _ => continue,
        };
        let e_utc = match (end.date_time.as_deref(), end.date.as_deref()) {
            (Some(dt), _) => match DateTime::parse_from_rfc3339(dt) {
                Ok(v) => v.with_timezone(&Utc),
                Err(_) => continue,
            },
            (None, Some(d)) => match NaiveDate::parse_from_str(d, "%Y-%m-%d") {
                Ok(day) => match tz.from_local_datetime(&day.and_hms_opt(0, 0, 0).unwrap()) {
                    chrono::LocalResult::Single(v) => v.with_timezone(&Utc),
                    _ => continue,
                },
                Err(_) => continue,
            },
            _ => continue,
        };
        if e_utc <= s || e_utc <= now - Duration::days(1) {
            continue;
        }
        parsed.push((
            e.id.clone(),
            e.summary.clone().unwrap_or_default(),
            s,
            e_utc,
            s_all_day,
        ));
    }

    let mut tx = match db.begin().await {
        Ok(tx) => tx,
        Err(e) => {
            return PullReport {
                error: Some(format!("{e}")),
                ..Default::default()
            };
        }
    };
    let _ = sqlx::query("DELETE FROM booking_external_busy WHERE calendar_id = $1")
        .bind(c.calendar_id)
        .execute(&mut *tx)
        .await;
    for (id, summary, starts, ends, all_day) in &parsed {
        let _ = sqlx::query(
            "INSERT INTO booking_external_busy \
                (tenant_id, calendar_id, provider, provider_event_id, summary, starts_at, ends_at, all_day, fetched_at) \
             VALUES ($1, $2, 'google', $3, $4, $5, $6, $7, now()) \
             ON CONFLICT (calendar_id, provider_event_id) DO UPDATE \
                SET summary = EXCLUDED.summary, starts_at = EXCLUDED.starts_at, \
                    ends_at = EXCLUDED.ends_at, all_day = EXCLUDED.all_day, fetched_at = now()",
        )
        .bind(c.tenant_id)
        .bind(c.calendar_id)
        .bind(id)
        .bind(summary)
        .bind(starts)
        .bind(ends)
        .bind(all_day)
        .execute(&mut *tx)
        .await;
    }
    let _ = tx.commit().await;

    record_pull(db, c, Some(Utc::now()), None, parsed.len() as i32).await;

    PullReport {
        cached: false,
        events: parsed.len() as i64,
        busy: parsed.len() as i64,
        error: None,
        last_pull_at: Some(Utc::now()),
    }
}

async fn count_busy(db: &PgPool, calendar_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*)::bigint FROM booking_external_busy WHERE calendar_id = $1")
        .bind(calendar_id)
        .fetch_one(db)
        .await
        .unwrap_or(0)
}

/// Every blocked window in `[from, to)`, with the event that blocked it — the console's "why is this
/// slot missing" answer.
pub async fn busy_windows(
    db: &PgPool,
    calendar_id: Uuid,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Vec<BusyWindow> {
    sqlx::query_as::<_, BusyWindow>(
        "SELECT provider_event_id, summary, starts_at, ends_at, all_day \
           FROM booking_external_busy \
          WHERE calendar_id = $1 AND ends_at > $2 AND starts_at < $3 \
          ORDER BY starts_at",
    )
    .bind(calendar_id)
    .bind(from)
    .bind(to)
    .fetch_all(db)
    .await
    .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct BusyWindow {
    pub provider_event_id: String,
    pub summary: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub all_day: bool,
}

/// The busy rows availability must subtract, as `(start, end)` pairs.
pub async fn busy_between(
    pool: &PgPool,
    calendar_id: Uuid,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Vec<(DateTime<Utc>, DateTime<Utc>)> {
    sqlx::query_as(
        "SELECT starts_at, ends_at FROM booking_external_busy \
          WHERE calendar_id = $1 AND ends_at > $2 AND starts_at < $3",
    )
    .bind(calendar_id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

// ─────────────────────────────────────────────────────────────── tick + nudge

/// The background tick: push what changed, then refresh the busy cache when it has aged out.
pub async fn run_tick(db: &PgPool) {
    let calendars: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, tenant_id FROM booking_calendars \
          WHERE google_refresh_token IS NOT NULL AND is_active ORDER BY id LIMIT 200",
    )
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for (calendar_id, tenant_id) in calendars {
        let Ok(Some(conn)) = connection(db, tenant_id, calendar_id).await else {
            continue;
        };
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM booking_bookings b JOIN booking_orders o ON o.id = b.order_id \
              WHERE o.calendar_id = $1 AND (b.external_sync_state = 'pending' \
                OR (b.status = 'cancelled' AND b.external_event_id IS NOT NULL))",
        )
        .bind(calendar_id)
        .fetch_one(db)
        .await
        .unwrap_or(0);
        if pending > 0 {
            let report = push(db, &conn, false).await;
            if report.failed > 0 {
                tracing::warn!(calendar = %calendar_id, failed = report.failed, "booking mirror push had failures");
            }
        }
        let report = pull(db, &conn, false).await;
        if let Some(err) = report.error {
            tracing::warn!(calendar = %calendar_id, error = %err, "booking mirror pull failed");
        }
    }
}

/// Push/pull this calendar right after a booking changed, so the mirror is current within a second
/// instead of within a tick. Best effort by design: a booking must never fail because Google is down.
pub fn nudge(db: PgPool, tenant: Uuid, calendar_id: Uuid) {
    crate::tenant_context::spawn_scoped(async move {
        let Ok(Some(conn)) = connection(&db, tenant, calendar_id).await else {
            return;
        };
        let _ = push(&db, &conn, false).await;
        let _ = pull(&db, &conn, false).await;
    });
}

/// Replace the pull half of the sync row. `at = None` records a FAILURE (the error is kept and the
/// last good pull time is left alone); `Some` records a successful pull and its event count.
async fn record_pull(
    db: &PgPool,
    c: &Connection,
    at: Option<DateTime<Utc>>,
    error: Option<&str>,
    count: i32,
) {
    let _ = sqlx::query(
        "INSERT INTO booking_calendar_sync \
            (calendar_id, tenant_id, provider, last_pull_at, last_pull_error, external_event_count, updated_at) \
         VALUES ($1, $2, 'google', $3, $4, $5, now()) \
         ON CONFLICT (calendar_id) DO UPDATE SET \
            last_pull_at = COALESCE($3, booking_calendar_sync.last_pull_at), \
            last_pull_error = $4, \
            external_event_count = CASE WHEN $3::timestamptz IS NOT NULL THEN $5 \
                                        ELSE booking_calendar_sync.external_event_count END, \
            updated_at = now()",
    )
    .bind(c.calendar_id)
    .bind(c.tenant_id)
    .bind(at)
    .bind(error)
    .bind(count)
    .execute(db)
    .await;
}

async fn record_push(db: &PgPool, c: &Connection, error: Option<&str>) {
    let _ = sqlx::query(
        "INSERT INTO booking_calendar_sync \
            (calendar_id, tenant_id, provider, last_push_at, last_push_error, updated_at) \
         VALUES ($1, $2, 'google', now(), $3, now()) \
         ON CONFLICT (calendar_id) DO UPDATE SET \
            last_push_at = now(), last_push_error = $3, updated_at = now()",
    )
    .bind(c.calendar_id)
    .bind(c.tenant_id)
    .bind(error)
    .execute(db)
    .await;
}

// ─────────────────────────────────────────────────────────────── console door
//
// `GET  /api/booking/calendars/:id/external-calendar` — what the mirror is doing, what it is busy
//      with, and every blocked window with the event that blocked it.
// `POST /api/booking/calendars/:id/external-calendar` — sync now (push + pull, force).

#[derive(Debug, Deserialize)]
pub struct MirrorQuery {
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
}

pub async fn get_external_calendar(
    State(db): State<PgPool>,
    Extension(t): Extension<TenantId>,
    axum::extract::Path(calendar_id): axum::extract::Path<Uuid>,
    axum::extract::Query(q): axum::extract::Query<MirrorQuery>,
) -> ApiResult<Json<Value>> {
    let from = q.from;
    let to = q.to;
    Ok(Json(mirror_status(&db, t.0, calendar_id, from, to).await?))
}

/// What the mirror is doing — shared by the console door and the MCP tool, so an agent reads exactly
/// what the screen reads.
pub async fn mirror_status(
    db: &PgPool,
    tenant: Uuid,
    calendar_id: Uuid,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> ApiResult<Value> {
    let cal = crate::booking::service::calendar_for_tenant(
        &mut *db.acquire().await?,
        calendar_id,
        tenant,
    )
    .await
    .map_err(|e| crate::errors::AppError::NotFound(e.to_string()))?;
    let connected = connection(db, tenant, calendar_id).await?.is_some();
    let sync: Option<(
        Option<DateTime<Utc>>,
        Option<String>,
        Option<DateTime<Utc>>,
        Option<String>,
        i32,
    )> = sqlx::query_as(
        "SELECT last_pull_at, last_pull_error, last_push_at, last_push_error, external_event_count \
           FROM booking_calendar_sync WHERE calendar_id = $1",
    )
    .bind(calendar_id)
    .fetch_optional(db)
    .await?;

    let today = Utc::now().date_naive();
    let from = from.unwrap_or(today);
    let to = to.unwrap_or(today + Duration::days(7));
    let from_utc = from
        .and_hms_opt(0, 0, 0)
        .map(|d| Utc.from_utc_datetime(&d))
        .unwrap_or_else(Utc::now);
    let to_utc = to
        .and_hms_opt(0, 0, 0)
        .map(|d| Utc.from_utc_datetime(&d))
        .unwrap_or_else(Utc::now);
    let busy = busy_windows(db, calendar_id, from_utc, to_utc).await;

    let sources: Vec<(String, i64)> = sqlx::query_as(
        "SELECT b.source, count(*)::bigint FROM booking_bookings b \
           JOIN booking_orders o ON o.id = b.order_id \
          WHERE o.calendar_id = $1 AND b.status <> 'cancelled' GROUP BY b.source ORDER BY 2 DESC",
    )
    .bind(calendar_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();

    Ok(json!({
        "calendar_id": calendar_id,
        "calendar": cal.name,
        "slug": cal.slug,
        "connected": connected,
        "provider": if connected { "google" } else { "" },
        "busy_cache_seconds": BUSY_CACHE_SECS,
        "sync": match sync {
            Some((pull_at, pull_err, push_at, push_err, count)) => json!({
                "last_pull_at": pull_at,
                "last_pull_error": pull_err,
                "last_push_at": push_at,
                "last_push_error": push_err,
                "external_event_count": count,
            }),
            None => json!({ "last_pull_at": null, "last_pull_error": null, "last_push_at": null,
                            "last_push_error": null, "external_event_count": 0 }),
        },
        "busy": busy,
        "busy_count": busy.len(),
        "from": from.to_string(),
        "to": to.to_string(),
        "sources": sources.into_iter()
            .map(|(s, n)| json!({ "source": s, "label": google::source_label(&s), "count": n }))
            .collect::<Vec<_>>(),
    }))
}

pub async fn post_external_calendar(
    State(db): State<PgPool>,
    Extension(t): Extension<TenantId>,
    axum::extract::Path(calendar_id): axum::extract::Path<Uuid>,
) -> ApiResult<Json<Value>> {
    Ok(Json(sync_now(&db, t.0, calendar_id).await?))
}

/// "Sync now": push everything pending (retrying failures once) and refresh the busy cache.
pub async fn sync_now(db: &PgPool, tenant: Uuid, calendar_id: Uuid) -> ApiResult<Value> {
    crate::booking::service::calendar_for_tenant(&mut *db.acquire().await?, calendar_id, tenant)
        .await
        .map_err(|e| crate::errors::AppError::NotFound(e.to_string()))?;
    let conn = connection(db, tenant, calendar_id).await?.ok_or_else(|| {
        crate::errors::AppError::BadRequest(
            "This calendar has no connected calendar yet — connect Google Calendar first."
                .to_string(),
        )
    })?;
    let push_report = push(db, &conn, true).await;
    let pull_report = pull(db, &conn, true).await;
    Ok(json!({
        "ok": push_report.error.is_none() && pull_report.error.is_none(),
        "push": push_report,
        "pull": pull_report,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_calendar_with_nothing_connected_is_never_reported_unsynced() {
        // Nothing outside the app to miss: the offered times are the app's own rows.
        let (synced, stale, reason) = verdict(false, None, Some("old failure"), Utc::now());
        assert!(synced);
        assert!(!stale);
        assert!(reason.is_none());
    }

    #[test]
    fn a_connected_calendar_never_pulled_or_failed_is_unsynced_with_its_reason() {
        let now = Utc.with_ymd_and_hms(2026, 12, 9, 12, 0, 0).unwrap();
        let (synced, stale, reason) = verdict(true, None, None, now);
        assert!(!synced && stale);
        assert!(reason.unwrap().contains("has not been read yet"));

        let (synced, stale, reason) =
            verdict(true, Some(now), Some("invalid_grant: token expired"), now);
        assert!(!synced && stale);
        assert!(reason.unwrap().contains("invalid_grant"));
    }

    #[test]
    fn a_fresh_pull_is_trusted_and_an_old_one_is_not() {
        let now = Utc.with_ymd_and_hms(2026, 12, 9, 12, 0, 0).unwrap();
        let fresh = now - Duration::minutes(SYNC_STALE_MINUTES);
        let (synced, stale, _) = verdict(true, Some(fresh), None, now);
        assert!(
            synced && !stale,
            "a pull exactly at the window is still trusted"
        );

        let old = now - Duration::minutes(SYNC_STALE_MINUTES + 1);
        let (synced, stale, reason) = verdict(true, Some(old), None, now);
        assert!(!synced && stale);
        assert!(reason.unwrap().contains("stale"));
    }

    #[test]
    fn the_source_vocabulary_is_closed_and_aliases_resolve() {
        assert_eq!(source_allowed("missed_call"), Some("missed_call"));
        assert_eq!(source_allowed("missedcallrespondr"), Some("missed_call"));
        assert_eq!(source_allowed("Missed-Call"), Some("missed_call"));
        assert_eq!(source_allowed("booking page"), Some("booking_page"));
        assert_eq!(source_allowed("manual"), Some("manual"));
        assert_eq!(source_allowed("api"), Some("external_api"));
        assert_eq!(source_allowed("telepathy"), None);
    }
}
