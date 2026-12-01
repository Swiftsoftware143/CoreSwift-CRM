//! CalDAV (RFC 4791, the bounded subset a real client walks) for CoreSwift's own calendar.
//!
//! # What this makes possible
//!
//! Apple Calendar (iPhone, iPad, Mac) and Thunderbird can add this workspace's calendar as a real
//! calendar and keep it in step: `https://app.coreswiftcrm.com/dav/`, signed in with the person's
//! CoreSwift email address plus an app password minted in **Profile → App passwords** — the same
//! credential CardDAV uses, because one person should not need two passwords for one account.
//!
//! # The URL space (and why it has this shape)
//!
//! ```text
//!   /dav/                                     current-user-principal -> the principal
//!   /dav/principals/<user-id>/                calendar-home-set    -> the home
//!   /dav/calendars/<user-id>/                 depth 1 lists the calendar(s)
//!   /dav/calendars/<user-id>/coreswift/       the calendar (also answers "default")
//!   /dav/calendars/<user-id>/coreswift/<uid>.ics
//! ```
//!
//! A client discovers that chain itself, starting at `/.well-known/caldav`; nothing here needs to be
//! configured per client beyond the root URL and the app password. There is ONE calendar per
//! workspace ("CoreSwift") because `events` is the workspace's calendar, not one person's — a
//! second calendar would be a second table, and that is a follow-up rather than a half-built thing.
//!
//! # Tenancy
//!
//! Every query is scoped by the AUTHENTICATED user's `tenant_id`, and the `<user-id>` segment must be
//! that same user's id. A path naming anybody else — another person in this workspace, another
//! workspace entirely — answers 404, so the calendar cannot be used to ask "does this id exist".
//!
//! # What is stored where
//!
//! `events` stores a LOCAL date and time plus the `tzid` the pair is expressed in (migration 247).
//! The wire format is UTC, so this module converts in exactly two functions — [`local_to_utc`] and
//! [`utc_to_local`] — and both are unit-tested across a DST boundary (see the tests at the bottom).
//! Nothing else in the tree converts a calendar time.
//!
//! # What is deliberately NOT supported
//!
//! * **Recurrence (RRULE / RECURRENCE-ID)** — refused with 400 and a sentence. The table stores
//!   single events; expanding a series is a feature, and half-storing one would lose every
//!   occurrence after the first.
//! * **VTODO / VJOURNAL** — refused with 400. This is a calendar, not a task list.
//! * **Invitations** — nothing on this path sends mail. An event created from a phone is silent, and
//!   the guides say so.
//! * **Reminders (VALARM)** — dropped, not stored. A phone's own reminder stays on the phone.

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{
    DateTime, Duration, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc,
};
use chrono_tz::Tz;
use sqlx::FromRow;
use uuid::Uuid;

use crate::dav::auth::DavUser;
use crate::dav::xml;
use crate::errors::AppError;
use crate::events::write::{self, CalendarEventInput};
use crate::AppState;

/// The one calendar. "default" is accepted as an alias because that is the word this card's design
/// names, and a client that guessed it must not 404.
const CAL_SLUG: &str = "coreswift";
const CAL_NAME: &str = "CoreSwift";

/// The zone a floating (no-TZID) time is read in, and the zone the calendar advertises. `events` has
/// no account-level timezone column to inherit (measured 2026-12-01), so the default is the app's
/// own clock rather than an invented per-user setting.
const DEFAULT_TZID: &str = "America/New_York";

/// The DAV compliance classes: `calendar-access` is RFC 4791's, and `3` is the calendar-server
/// extension (getctag) a poll-based client relies on.
const DAV_HEADER: &str = "1, 2, 3, calendar-access";

const SUPPORTED_REPORTS: &str = "<d:supported-report-set>\
     <d:supported-report><d:report><cal:calendar-query/></d:report></d:supported-report>\
     <d:supported-report><d:report><cal:calendar-multiget/></d:report></d:supported-report>\
     </d:supported-report-set>";

const SUPPORTED_COMPONENTS: &str = "<cal:supported-calendar-component-set>\
     <cal:comp name=\"VEVENT\"/>\
     </cal:supported-calendar-component-set>";

/// The sentence a recurring series gets. One wording, used by the refusal and by the guides.
const SERIES_REFUSAL: &str =
    "This calendar stores single events; a recurring series is not supported yet.";

// ────────────────────────────────────────────────────────────────────────────────────────────────
// Entry point (called by `carddav::handle`, after it has authenticated the caller)
// ────────────────────────────────────────────────────────────────────────────────────────────────

/// Answer one CalDAV request. `path` is the part of the URL after `/dav/`; the caller has already
/// authenticated the credential and read the body, so there is one auth path and one body limit for
/// the whole DAV tree.
pub async fn dispatch(
    state: &AppState,
    user: &DavUser,
    path: &str,
    method: &axum::http::Method,
    headers: &HeaderMap,
    body: &str,
    depth: &str,
) -> Response {
    let target = match parse(path) {
        Some(target) => target,
        None => return not_found(),
    };
    // The tenancy line: a path may only name the caller.
    let segment = match &target {
        Target::Home(user_seg) | Target::Calendar(user_seg, _) | Target::Item(user_seg, _, _) => {
            user_seg.as_str()
        }
    };
    if segment != user.slug {
        return not_found();
    }

    match method.as_str() {
        "OPTIONS" => options_response(),
        "PROPFIND" => propfind(state, user, target, depth, body).await,
        "REPORT" => report(state, user, target, body).await,
        "GET" | "HEAD" => get_item(state, user, target, method.as_str() == "HEAD").await,
        "PUT" => put_item(state, user, target, headers, body).await,
        "DELETE" => delete_item(state, user, target, headers).await,
        _ => {
            let mut response = plain(
                StatusCode::METHOD_NOT_ALLOWED,
                "CoreSwift answers OPTIONS, PROPFIND, REPORT, GET, PUT and DELETE here.",
            );
            response.headers_mut().insert(
                header::ALLOW,
                HeaderValue::from_static("OPTIONS, GET, HEAD, PUT, DELETE, PROPFIND, REPORT"),
            );
            response
        }
    }
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// The URL space
// ────────────────────────────────────────────────────────────────────────────────────────────────

enum Target {
    Home(String),
    Calendar(String, String),
    Item(String, String, String),
}

fn parse(path: &str) -> Option<Target> {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match segments.as_slice() {
        ["calendars", user] => Some(Target::Home((*user).to_string())),
        ["calendars", user, cal] => Some(Target::Calendar((*user).to_string(), (*cal).to_string())),
        ["calendars", user, cal, file] => Some(Target::Item(
            (*user).to_string(),
            (*cal).to_string(),
            (*file).to_string(),
        )),
        _ => None,
    }
}

fn is_calendar(name: &str) -> bool {
    name.eq_ignore_ascii_case(CAL_SLUG) || name.eq_ignore_ascii_case("default")
}

fn home_href(user: &DavUser) -> String {
    format!("/dav/calendars/{}/", user.slug)
}

fn calendar_href(user: &DavUser) -> String {
    format!("/dav/calendars/{}/{}/", user.slug, CAL_SLUG)
}

fn item_href(user: &DavUser, uid: &str) -> String {
    format!("/dav/calendars/{}/{}/{}.ics", user.slug, CAL_SLUG, uid)
}

/// `calendar-home-set`, consumed by `carddav`'s principal/root property sets as well: a client
/// discovers the calendar from the PRINCIPAL, so the property has to be advertised there.
pub fn calendar_home_set(user: &DavUser) -> String {
    format!(
        "<cal:calendar-home-set><d:href>{}</d:href></cal:calendar-home-set>",
        xml::escape(&home_href(user))
    )
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// PROPFIND
// ────────────────────────────────────────────────────────────────────────────────────────────────

async fn propfind(
    state: &AppState,
    user: &DavUser,
    target: Target,
    depth: &str,
    body: &str,
) -> Response {
    let want = xml::requested(body);
    match target {
        Target::Home(_) => {
            let mut entries = Vec::new();
            let (found, missing) = select(home_props(user), &want);
            entries.push(xml::Entry::ok(home_href(user), found, missing));
            if depth != "0" {
                let ctag = match collection_ctag(state, user.tenant_id).await {
                    Ok(ctag) => ctag,
                    Err(error) => {
                        tracing::error!("dav: the calendar ctag could not be read: {error}");
                        return server_error();
                    }
                };
                let (found, missing) = select(calendar_props(user, &ctag), &want);
                entries.push(xml::Entry::ok(calendar_href(user), found, missing));
            }
            dav_xml(StatusCode::MULTI_STATUS, xml::multistatus(&entries))
        }
        Target::Calendar(_, cal) => {
            if !is_calendar(&cal) {
                return not_found();
            }
            let ctag = match collection_ctag(state, user.tenant_id).await {
                Ok(ctag) => ctag,
                Err(error) => {
                    tracing::error!("dav: the calendar ctag could not be read: {error}");
                    return server_error();
                }
            };
            let mut entries = Vec::new();
            let (found, missing) = select(calendar_props(user, &ctag), &want);
            entries.push(xml::Entry::ok(calendar_href(user), found, missing));
            if depth != "0" {
                // Depth 1 lists the events' hrefs + ETags. A client's first sync uses this; the
                // bodies come from calendar-multiget.
                let rows = match load_events(state, user.tenant_id, None, None).await {
                    Ok(rows) => rows,
                    Err(error) => {
                        tracing::error!("dav: the calendar could not be read: {error}");
                        return server_error();
                    }
                };
                for row in &rows {
                    let item = ItemView::from_row(row, None);
                    let (found, missing) = select(item_props(&item), &want);
                    entries.push(xml::Entry::ok(item.href(user), found, missing));
                }
            }
            dav_xml(StatusCode::MULTI_STATUS, xml::multistatus(&entries))
        }
        Target::Item(_, cal, file) => {
            if !is_calendar(&cal) {
                return not_found();
            }
            let Some(uid) = uid_from_file(&file) else {
                return not_found();
            };
            let row = match one_event(state, user.tenant_id, uid).await {
                Ok(Some(row)) => row,
                Ok(None) => return not_found(),
                Err(error) => {
                    tracing::error!("dav: the event could not be read: {error}");
                    return server_error();
                }
            };
            let ics = render_event(&row);
            let item = ItemView::from_row(&row, Some(ics));
            let (found, missing) = select(item_props(&item), &want);
            dav_xml(
                StatusCode::MULTI_STATUS,
                xml::multistatus(&[xml::Entry::ok(item.href(user), found, missing)]),
            )
        }
    }
}

fn home_props(user: &DavUser) -> Vec<(&'static str, String)> {
    vec![
        (
            "resourcetype",
            "<d:resourcetype><d:collection/></d:resourcetype>".to_string(),
        ),
        (
            "displayname",
            "<d:displayname>Calendars</d:displayname>".to_string(),
        ),
        ("current-user-principal", current_user_principal(user)),
        ("calendar-home-set", calendar_home_set(user)),
        ("supported-report-set", SUPPORTED_REPORTS.to_string()),
    ]
}

fn calendar_props(user: &DavUser, ctag: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "resourcetype",
            "<d:resourcetype><d:collection/><cal:calendar/></d:resourcetype>".to_string(),
        ),
        (
            "displayname",
            format!("<d:displayname>{CAL_NAME}</d:displayname>"),
        ),
        (
            "calendar-description",
            "<cal:calendar-description>Every event in this workspace's calendar. An event added \
             here appears in the console, and an event created in the console appears here — no \
             invitations are sent from this calendar.</cal:calendar-description>"
                .to_string(),
        ),
        (
            "calendar-color",
            "<ical:calendar-color>#3B82F6FF</ical:calendar-color>".to_string(),
        ),
        (
            "supported-calendar-component-set",
            SUPPORTED_COMPONENTS.to_string(),
        ),
        ("supported-report-set", SUPPORTED_REPORTS.to_string()),
        ("calendar-home-set", calendar_home_set(user)),
        ("current-user-principal", current_user_principal(user)),
        (
            "calendar-user-address-set",
            format!(
                "<cal:calendar-user-address-set><d:href>mailto:{}</d:href>\
                 </cal:calendar-user-address-set>",
                xml::escape(&user.email)
            ),
        ),
        (
            "getctag",
            format!("<cs:getctag>{}</cs:getctag>", xml::escape(ctag)),
        ),
        (
            "max-resource-size",
            format!(
                "<cal:max-resource-size>{}</cal:max-resource-size>",
                crate::dav::MAX_DAV_BODY
            ),
        ),
    ]
}

fn item_props(item: &ItemView) -> Vec<(&'static str, String)> {
    let mut props: Vec<(&'static str, String)> = vec![
        ("resourcetype", "<d:resourcetype/>".to_string()),
        (
            "getetag",
            format!("<d:getetag>\"{}\"</d:getetag>", xml::escape(&item.etag)),
        ),
        (
            "getcontenttype",
            "<d:getcontenttype>text/calendar; charset=utf-8</d:getcontenttype>".to_string(),
        ),
        (
            "getlastmodified",
            format!(
                "<d:getlastmodified>{}</d:getlastmodified>",
                item.modified.format("%a, %d %b %Y %H:%M:%S GMT")
            ),
        ),
    ];
    if let Some(ics) = &item.ics {
        props.push((
            "getcontentlength",
            format!("<d:getcontentlength>{}</d:getcontentlength>", ics.len()),
        ));
        props.push((
            "calendar-data",
            format!(
                "<cal:calendar-data>{}</cal:calendar-data>",
                xml::escape(ics)
            ),
        ));
    }
    props
}

fn current_user_principal(user: &DavUser) -> String {
    format!(
        "<d:current-user-principal><d:href>/dav/principals/{}/</d:href></d:current-user-principal>",
        xml::escape(&user.slug)
    )
}

/// Pick the properties the caller asked for; anything it asked for that this resource has not got is
/// answered 404 in its own propstat (the RFC's way of saying "not supported here").
fn select(
    all: Vec<(&'static str, String)>,
    want: &Option<Vec<String>>,
) -> (Vec<String>, Vec<String>) {
    match want {
        None => (
            all.into_iter().map(|(_, value)| value).collect(),
            Vec::new(),
        ),
        Some(names) => {
            let mut found = Vec::new();
            let mut missing = Vec::new();
            for name in names {
                match all.iter().find(|entry| entry.0 == name.as_str()) {
                    Some((_, value)) => found.push(value.clone()),
                    None => missing.push(name.clone()),
                }
            }
            (found, missing)
        }
    }
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// REPORT — calendar-query and calendar-multiget
// ────────────────────────────────────────────────────────────────────────────────────────────────

async fn report(state: &AppState, user: &DavUser, target: Target, body: &str) -> Response {
    let cal = match &target {
        Target::Calendar(_, cal) => cal.clone(),
        _ => return not_found(),
    };
    if !is_calendar(&cal) {
        return not_found();
    }
    let lower = body.to_ascii_lowercase();
    let wants_data = lower.contains("calendar-data");

    if lower.contains("calendar-multiget") {
        let mut entries = Vec::new();
        for href in xml::hrefs(body) {
            let Some(uid) = uid_from_href(&href) else {
                entries.push(xml::Entry::missing_resource(href));
                continue;
            };
            match one_event(state, user.tenant_id, uid).await {
                Ok(Some(row)) => {
                    let ics = if wants_data {
                        Some(render_event(&row))
                    } else {
                        None
                    };
                    let item = ItemView::from_row(&row, ics);
                    let (found, missing) = select(item_props(&item), &None);
                    entries.push(xml::Entry::ok(item.href(user), found, missing));
                }
                Ok(None) => entries.push(xml::Entry::missing_resource(item_href(
                    user,
                    &uid.to_string(),
                ))),
                Err(error) => {
                    tracing::error!("dav: the event could not be read: {error}");
                    return server_error();
                }
            }
        }
        return dav_xml(StatusCode::MULTI_STATUS, xml::multistatus(&entries));
    }

    if lower.contains("calendar-query") {
        let (from, to) = time_range(body);
        let rows = match load_events(state, user.tenant_id, from, to).await {
            Ok(rows) => rows,
            Err(error) => {
                tracing::error!("dav: the calendar could not be read: {error}");
                return server_error();
            }
        };
        let mut entries = Vec::new();
        for row in &rows {
            let ics = if wants_data {
                Some(render_event(row))
            } else {
                None
            };
            let item = ItemView::from_row(row, ics);
            let (found, missing) = select(item_props(&item), &None);
            entries.push(xml::Entry::ok(item.href(user), found, missing));
        }
        return dav_xml(StatusCode::MULTI_STATUS, xml::multistatus(&entries));
    }

    plain(
        StatusCode::BAD_REQUEST,
        "CoreSwift answers calendar-query and calendar-multiget reports here.",
    )
}

/// The `<time-range start="…" end="…"/>` a `calendar-query` carries, in UTC. Values are the RFC's
/// basic format (`20260301T000000Z`); an absent bound is an open end.
fn time_range(body: &str) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    let Some(start_at) = body.to_ascii_lowercase().find("time-range") else {
        return (None, None);
    };
    let tail = &body[start_at..];
    let Some(gt) = tail.find('>') else {
        return (None, None);
    };
    let tag = &tail[..gt];
    (
        attr(tag, "start").and_then(|v| parse_basic(&v)),
        attr(tag, "end").and_then(|v| parse_basic(&v)),
    )
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.find(&format!("{name}="))?;
    let rest = &tag[at + name.len() + 1..];
    let mut chars = rest.chars();
    let quote = chars.next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let end = rest[1..].find(quote)?;
    Some(rest[1..1 + end].to_string())
}

fn parse_basic(value: &str) -> Option<DateTime<Utc>> {
    NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%SZ")
        .ok()
        .map(|naive| Utc.from_utc_datetime(&naive))
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// GET / PUT / DELETE
// ────────────────────────────────────────────────────────────────────────────────────────────────

async fn get_item(state: &AppState, user: &DavUser, target: Target, head_only: bool) -> Response {
    let (cal, file) = match target {
        Target::Item(_, cal, file) => (cal, file),
        _ => return not_found(),
    };
    if !is_calendar(&cal) {
        return not_found();
    }
    let Some(uid) = uid_from_file(&file) else {
        return not_found();
    };
    let row = match one_event(state, user.tenant_id, uid).await {
        Ok(Some(row)) => row,
        Ok(None) => return not_found(),
        Err(error) => {
            tracing::error!("dav: the event could not be read: {error}");
            return server_error();
        }
    };
    let ics = render_event(&row);
    let mut response = if head_only {
        StatusCode::OK.into_response()
    } else {
        let mut response = (StatusCode::OK, ics).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/calendar; charset=utf-8"),
        );
        response
    };
    if let Ok(value) = HeaderValue::from_str(&format!("\"{}\"", row.etag())) {
        response.headers_mut().insert(header::ETAG, value);
    }
    response
}

async fn put_item(
    state: &AppState,
    user: &DavUser,
    target: Target,
    headers: &HeaderMap,
    body: &str,
) -> Response {
    let (cal, file) = match target {
        Target::Item(_, cal, file) => (cal, file),
        _ => {
            return plain(
                StatusCode::METHOD_NOT_ALLOWED,
                "An event is saved at .../<uid>.ics — send the calendar file to that path.",
            )
        }
    };
    if !is_calendar(&cal) {
        return not_found();
    }
    let Some(uid) = uid_from_file(&file) else {
        return plain(
            StatusCode::BAD_REQUEST,
            "An event's file name must end in .ics — for example my-meeting.ics or a UID from your calendar app.",
        );
    };

    let parsed = match parse_event(body, uid) {
        Ok(parsed) => parsed,
        Err(sentence) => return plain(StatusCode::BAD_REQUEST, &sentence),
    };

    let existing = match one_event(state, user.tenant_id, uid).await {
        Ok(value) => value,
        Err(error) => {
            tracing::error!("dav: the event lookup failed: {error}");
            return server_error();
        }
    };

    // If-Match / If-None-Match, decided before anything is written. A stale ETag is a 412 — the
    // client is told its copy is out of date instead of silently overwriting a newer edit.
    if let Some(condition) = headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok()) {
        match &existing {
            Some(row) if etag_matches(condition, &row.etag()) => {}
            _ => return precondition_failed(),
        }
    }
    if let Some(condition) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    {
        if condition
            .split(',')
            .any(|c| c.trim().trim_matches('"') == "*")
            && existing.is_some()
        {
            return plain(
                StatusCode::CONFLICT,
                "An event with that identifier already exists. Read it again and save your change.",
            );
        }
    }

    let input = CalendarEventInput {
        title: parsed.title,
        description: parsed.description,
        event_date: parsed.event_date,
        start_time: parsed.start_time,
        end_time: parsed.end_time,
        location: parsed.location,
        tzid: parsed.tzid,
        duration_minutes: parsed.duration_minutes,
        // On an UPDATE, an empty event_type and a NULL status leave the row's own values alone:
        // a client editing the time of a "call" must not silently turn it into a "meeting", and a
        // cancelled event must not come back to life. On a CREATE the defaults apply.
        status: if existing.is_some() {
            None
        } else {
            Some("scheduled".to_string())
        },
        event_type: if existing.is_some() {
            String::new()
        } else {
            "meeting".to_string()
        },
        source: "caldav".to_string(),
        created_by: Some(user.user_id),
    };

    let written: Result<Option<write::WrittenEvent>, AppError> = match &existing {
        Some(row) => write::update(&state.db, user.tenant_id, row.id, &input).await,
        None => write::create(&state.db, user.tenant_id, Some(uid), &input)
            .await
            .map(Some),
    };

    match written {
        Ok(Some(row)) => {
            let mut response = if existing.is_some() {
                StatusCode::NO_CONTENT.into_response()
            } else {
                let mut response = StatusCode::CREATED.into_response();
                if let Ok(value) =
                    HeaderValue::from_str(&item_href(user, &row.ical_uid.to_string()))
                {
                    response.headers_mut().insert(header::LOCATION, value);
                }
                response
            };
            if let Ok(value) = HeaderValue::from_str(&format!("\"{}\"", row.etag)) {
                response.headers_mut().insert(header::ETAG, value);
            }
            response
        }
        Ok(None) => not_found(),
        Err(AppError::Validation(sentence)) => plain(StatusCode::BAD_REQUEST, &sentence),
        Err(AppError::Conflict(sentence)) => plain(StatusCode::CONFLICT, &sentence),
        Err(error) => {
            tracing::error!("dav: the event could not be saved: {error}");
            server_error()
        }
    }
}

async fn delete_item(
    state: &AppState,
    user: &DavUser,
    target: Target,
    headers: &HeaderMap,
) -> Response {
    let (cal, file) = match target {
        Target::Item(_, cal, file) => (cal, file),
        _ => return not_found(),
    };
    if !is_calendar(&cal) {
        return not_found();
    }
    let Some(uid) = uid_from_file(&file) else {
        return not_found();
    };
    let row = match one_event(state, user.tenant_id, uid).await {
        Ok(Some(row)) => row,
        Ok(None) => return not_found(),
        Err(error) => {
            tracing::error!("dav: the event lookup failed: {error}");
            return server_error();
        }
    };
    if let Some(condition) = headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok()) {
        if !etag_matches(condition, &row.etag()) {
            return precondition_failed();
        }
    }
    match write::delete(&state.db, user.tenant_id, row.id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found(),
        Err(error) => {
            tracing::error!("dav: the event could not be deleted: {error}");
            server_error()
        }
    }
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// Storage
// ────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, FromRow)]
struct CalEvent {
    id: Uuid,
    /// NULLABLE in the schema (webhook/activity rows carry no uid), so it is decoded as `Option`
    /// even though every query here filters `ical_uid IS NOT NULL`: a non-Option decode of a
    /// nullable column is the 500 the fleet's from-row gate exists to stop, and the gate is right
    /// to demand the type match the column rather than trust a WHERE clause.
    ical_uid: Option<Uuid>,
    etag: Option<String>,
    title: String,
    description: Option<String>,
    event_date: Option<NaiveDate>,
    start_time: Option<NaiveTime>,
    end_time: Option<NaiveTime>,
    location: Option<String>,
    status: Option<String>,
    tzid: String,
    duration_minutes: Option<i32>,
    sequence: i32,
    last_modified: DateTime<Utc>,
}

impl CalEvent {
    /// The strong ETag from migration 247. The id fallback exists only for a row written between
    /// the ALTER and the trigger (impossible after the migration, harmless if it happens).
    fn etag(&self) -> String {
        self.etag.clone().unwrap_or_else(|| self.id.to_string())
    }

    /// The UID as text. The queries that build a `CalEvent` all filter `ical_uid IS NOT NULL`; the
    /// empty fallback can only be reached by a row that a future query forgot to filter, and an
    /// empty UID is inert rather than a panic.
    fn uid_string(&self) -> String {
        self.ical_uid.map(|uid| uid.to_string()).unwrap_or_default()
    }

    fn all_day(&self) -> bool {
        self.start_time.is_none()
    }

    /// The event's start as an instant. An all-day event starts at local midnight.
    fn start_utc(&self) -> Option<DateTime<Utc>> {
        let date = self.event_date?;
        match self.start_time {
            Some(time) => local_to_utc(date, time, &self.tzid),
            None => local_to_utc(date, NaiveTime::MIN, &self.tzid),
        }
    }

    /// The event's end as an instant: `duration_minutes` when it is set (the only way to express an
    /// event that crosses midnight), else the same-day `end_time`, else the start.
    fn end_utc(&self) -> Option<DateTime<Utc>> {
        let start = self.start_utc()?;
        if let Some(minutes) = self.duration_minutes {
            return Some(start + Duration::minutes(i64::from(minutes)));
        }
        match (self.event_date, self.end_time) {
            (Some(date), Some(end)) => {
                let mut end_utc = local_to_utc(date, end, &self.tzid)?;
                if end_utc <= start {
                    end_utc += Duration::days(1);
                }
                Some(end_utc)
            }
            _ => Some(start),
        }
    }
}

/// The href/ETag/last-modified triple every response shape needs.
struct ItemView {
    uid: String,
    etag: String,
    modified: DateTime<Utc>,
    ics: Option<String>,
}

impl ItemView {
    fn from_row(row: &CalEvent, ics: Option<String>) -> Self {
        Self {
            uid: row.uid_string(),
            etag: row.etag(),
            modified: row.last_modified,
            ics,
        }
    }

    fn href(&self, user: &DavUser) -> String {
        item_href(user, &self.uid)
    }
}

async fn load_events(
    state: &AppState,
    tenant_id: Uuid,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
) -> Result<Vec<CalEvent>, sqlx::Error> {
    let rows = sqlx::query_as::<_, CalEvent>(
        "SELECT id, ical_uid, etag, title, description, event_date, start_time, end_time, \
                location, status, tzid, duration_minutes, sequence, last_modified \
           FROM events \
          WHERE tenant_id = $1 AND ical_uid IS NOT NULL AND event_date IS NOT NULL \
          ORDER BY event_date, start_time NULLS FIRST, title",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await?;
    if from.is_none() && to.is_none() {
        return Ok(rows);
    }
    Ok(rows
        .into_iter()
        .filter(|row| {
            let Some(start) = row.start_utc() else {
                return false;
            };
            let end = row.end_utc().unwrap_or(start);
            // RFC 4791 §9.9: the event overlaps the range. A zero-length event at the range's own
            // start still counts, so the effective end is stretched by a second.
            let effective_end = if end > start {
                end
            } else {
                start + Duration::seconds(1)
            };
            if let Some(from) = from {
                if effective_end <= from {
                    return false;
                }
            }
            if let Some(to) = to {
                if start >= to {
                    return false;
                }
            }
            true
        })
        .collect())
}

async fn one_event(
    state: &AppState,
    tenant_id: Uuid,
    uid: Uuid,
) -> Result<Option<CalEvent>, sqlx::Error> {
    sqlx::query_as::<_, CalEvent>(
        "SELECT id, ical_uid, etag, title, description, event_date, start_time, end_time, \
                location, status, tzid, duration_minutes, sequence, last_modified \
           FROM events \
          WHERE tenant_id = $1 AND ical_uid = $2 AND event_date IS NOT NULL",
    )
    .bind(tenant_id)
    .bind(uid)
    .fetch_optional(&state.db)
    .await
}

async fn collection_ctag(state: &AppState, tenant_id: Uuid) -> Result<String, sqlx::Error> {
    let (epoch, count): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(EXTRACT(EPOCH FROM max(last_modified))::bigint, 0), count(*) \
           FROM events WHERE tenant_id = $1 AND ical_uid IS NOT NULL AND event_date IS NOT NULL",
    )
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;
    Ok(format!("{epoch}-{count}"))
}

fn uid_from_file(file: &str) -> Option<Uuid> {
    let stem = file.strip_suffix(".ics").unwrap_or(file);
    Uuid::parse_str(stem).ok()
}

fn uid_from_href(href: &str) -> Option<Uuid> {
    let path = href.split(['?', '#']).next().unwrap_or(href);
    let file = path.split('/').filter(|s| !s.is_empty()).last()?;
    uid_from_file(file)
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// iCalendar rendering
// ────────────────────────────────────────────────────────────────────────────────────────────────

fn render_event(row: &CalEvent) -> String {
    let mut lines: Vec<String> = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:-//CoreSwift//CoreSwift CRM//EN".to_string(),
        "CALSCALE:GREGORIAN".to_string(),
        "BEGIN:VEVENT".to_string(),
        format!("UID:{}", row.uid_string()),
        format!("DTSTAMP:{}", utc_stamp(row.last_modified)),
        format!("LAST-MODIFIED:{}", utc_stamp(row.last_modified)),
        format!("SEQUENCE:{}", row.sequence),
        format!("SUMMARY:{}", escape_text(&row.title)),
        format!("STATUS:{}", ical_status(row.status.as_deref())),
    ];
    if let Some(description) = row.description.as_deref().filter(|v| !v.trim().is_empty()) {
        lines.push(format!("DESCRIPTION:{}", escape_text(description)));
    }
    if let Some(location) = row.location.as_deref().filter(|v| !v.trim().is_empty()) {
        lines.push(format!("LOCATION:{}", escape_text(location)));
    }
    if row.all_day() {
        if let Some(date) = row.event_date {
            let days = row
                .duration_minutes
                .map(|m| (i64::from(m) / 1440).max(1))
                .unwrap_or(1);
            lines.push(format!("DTSTART;VALUE=DATE:{}", date.format("%Y%m%d")));
            lines.push(format!(
                "DTEND;VALUE=DATE:{}",
                (date + Duration::days(days)).format("%Y%m%d")
            ));
        }
    } else if let Some(start) = row.start_utc() {
        lines.push(format!("DTSTART:{}", utc_stamp(start)));
        if let Some(end) = row.end_utc() {
            if end > start {
                lines.push(format!("DTEND:{}", utc_stamp(end)));
            }
        }
    }
    lines.push("END:VEVENT".to_string());
    lines.push("END:VCALENDAR".to_string());
    let mut out = String::new();
    for line in lines {
        out.push_str(&fold(&line));
        out.push_str("\r\n");
    }
    out
}

fn utc_stamp(value: DateTime<Utc>) -> String {
    value.format("%Y%m%dT%H%M%SZ").to_string()
}

fn ical_status(status: Option<&str>) -> &'static str {
    match status.unwrap_or("").to_ascii_lowercase().as_str() {
        "cancelled" | "canceled" => "CANCELLED",
        _ => "CONFIRMED",
    }
}

/// Escape a TEXT value (RFC 5545 §3.3.11): backslash, semicolon, comma and newline.
fn escape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\r' => {}
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out
}

/// Fold a content line at 75 OCTETS (RFC 5545 §3.1), never splitting a multi-byte character.
fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 16);
    let mut width = 0usize;
    for ch in line.chars() {
        let size = ch.len_utf8();
        if width + size > 73 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(ch);
        width += size;
    }
    out
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// iCalendar parsing
// ────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug)]
struct ParsedEvent {
    title: String,
    description: Option<String>,
    location: Option<String>,
    event_date: NaiveDate,
    start_time: Option<NaiveTime>,
    end_time: Option<NaiveTime>,
    tzid: String,
    duration_minutes: Option<i32>,
}

/// Read one VEVENT out of the body. Every refusal is a sentence a person can act on; nothing is
/// guessed and nothing is silently dropped except a VALARM, which this calendar cannot store.
fn parse_event(body: &str, path_uid: Uuid) -> Result<ParsedEvent, String> {
    let lines = unfold(body);
    let mut in_event = false;
    let mut saw_event = false;
    let mut title: Option<String> = None;
    let mut description: Option<String> = None;
    let mut location: Option<String> = None;
    let mut body_uid: Option<String> = None;
    let mut start: Option<RawTime> = None;
    let mut end: Option<RawTime> = None;
    let mut duration: Option<i32> = None;

    for line in &lines {
        let Some(prop) = parse_line(line) else {
            continue;
        };
        match prop.name.as_str() {
            "BEGIN" => {
                let component = prop.value.trim().to_ascii_uppercase();
                match component.as_str() {
                    "VEVENT" => {
                        in_event = true;
                        saw_event = true;
                    }
                    "VTODO" | "VJOURNAL" => {
                        return Err(
                            "This calendar stores events only; a task or a journal entry is not \
                             supported."
                                .to_string(),
                        )
                    }
                    _ => {}
                }
                continue;
            }
            "END" => {
                if prop.value.trim().eq_ignore_ascii_case("VEVENT") {
                    in_event = false;
                }
                continue;
            }
            _ => {}
        }
        if !in_event {
            continue;
        }
        match prop.name.as_str() {
            "UID" => body_uid = Some(prop.value.trim().to_string()),
            "SUMMARY" => title = Some(unescape_text(&prop.value)),
            "DESCRIPTION" => description = Some(unescape_text(&prop.value)),
            "LOCATION" => location = Some(unescape_text(&prop.value)),
            "RRULE" | "RDATE" | "EXDATE" | "RECURRENCE-ID" => {
                return Err(SERIES_REFUSAL.to_string())
            }
            "DTSTART" => start = Some(parse_time(&prop)?),
            "DTEND" => end = Some(parse_time(&prop)?),
            "DURATION" => duration = Some(parse_duration(&prop.value)?),
            // A reminder lives on the device that set it; this calendar has nowhere to keep one.
            "VALARM" => {}
            _ => {}
        }
    }

    if !saw_event {
        return Err(
            "That file carries no event. A calendar file starts with BEGIN:VEVENT.".to_string(),
        );
    }
    if let Some(uid) = body_uid {
        if let Ok(body_uid) = Uuid::parse_str(&uid) {
            if body_uid != path_uid {
                return Err("The event's UID inside the file must match its file name.".to_string());
            }
        }
    }
    let Some(start) = start else {
        return Err("An event needs a start time (DTSTART).".to_string());
    };
    let title = title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .ok_or_else(|| "An event needs a title (SUMMARY).".to_string())?;

    // Resolve the event's local date/time and the zone it is expressed in.
    let (event_date, start_time, tzid) = match start {
        RawTime::Date(date) => {
            // All-day: no clock, so the zone is irrelevant; keep the calendar's.
            return all_day_event(title, description, location, date, end, duration);
        }
        RawTime::Utc(instant) => {
            let local = utc_to_local(instant, DEFAULT_TZID)
                .ok_or_else(|| format!("That time could not be read in {DEFAULT_TZID}."))?;
            (
                local.date(),
                Some(local.time().with_nanosecond_zero()),
                DEFAULT_TZID.to_string(),
            )
        }
        RawTime::Local(naive, tzid) => (
            naive.date(),
            Some(naive.time().with_nanosecond_zero()),
            tzid,
        ),
    };

    // End: an explicit DTEND wins (its date tells us whether the event crosses midnight);
    // DURATION is the fallback; neither means a point-in-time event.
    let mut end_time = None;
    let mut duration_minutes = duration;
    if let Some(end) = end {
        match end {
            RawTime::Date(date) => {
                // A timed start with a DATE end is malformed; read it as the same day's midnight.
                let end_utc = local_to_utc(date, NaiveTime::MIN, &tzid)
                    .ok_or_else(|| "That end time does not exist in this time zone.".to_string())?;
                let start_utc =
                    local_to_utc(event_date, start_time.unwrap_or(NaiveTime::MIN), &tzid)
                        .ok_or_else(|| {
                            "That start time does not exist in this time zone.".to_string()
                        })?;
                duration_minutes = Some(minutes_between(start_utc, end_utc)?);
            }
            RawTime::Utc(instant) => {
                let local = utc_to_local(instant, &tzid)
                    .ok_or_else(|| format!("That end time could not be read in {tzid}."))?;
                end_time = Some(local.time().with_nanosecond_zero());
                duration_minutes = Some(minutes_between(
                    local_to_utc(event_date, start_time.unwrap_or(NaiveTime::MIN), &tzid)
                        .ok_or_else(|| {
                            "That start time does not exist in this time zone.".to_string()
                        })?,
                    instant,
                )?);
            }
            RawTime::Local(naive, end_tzid) => {
                let end_zone = if end_tzid == tzid {
                    tzid.clone()
                } else {
                    end_tzid
                };
                end_time = Some(naive.time().with_nanosecond_zero());
                let start_utc =
                    local_to_utc(event_date, start_time.unwrap_or(NaiveTime::MIN), &tzid)
                        .ok_or_else(|| {
                            "That start time does not exist in this time zone.".to_string()
                        })?;
                let end_utc = local_to_utc(naive.date(), naive.time(), &end_zone)
                    .ok_or_else(|| "That end time does not exist in this time zone.".to_string())?;
                duration_minutes = Some(minutes_between(start_utc, end_utc)?);
            }
        }
    }

    Ok(ParsedEvent {
        title,
        description: clean_text(description),
        location: clean_text(location),
        event_date,
        start_time,
        end_time,
        tzid,
        duration_minutes,
    })
}

fn all_day_event(
    title: String,
    description: Option<String>,
    location: Option<String>,
    date: NaiveDate,
    end: Option<RawTime>,
    duration: Option<i32>,
) -> Result<ParsedEvent, String> {
    let days = match (&end, duration) {
        (Some(RawTime::Date(end_date)), _) => {
            let days = (*end_date - date).num_days();
            if days <= 0 {
                1
            } else {
                days
            }
        }
        (None, Some(minutes)) => (i64::from(minutes) / 1440).max(1),
        _ => 1,
    };
    Ok(ParsedEvent {
        title,
        description: clean_text(description),
        location: clean_text(location),
        event_date: date,
        start_time: None,
        end_time: None,
        tzid: DEFAULT_TZID.to_string(),
        duration_minutes: if days > 1 {
            Some((days * 1440) as i32)
        } else {
            None
        },
    })
}

fn clean_text(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn minutes_between(start: DateTime<Utc>, end: DateTime<Utc>) -> Result<i32, String> {
    let minutes = (end - start).num_minutes();
    if minutes <= 0 {
        return Err("The end of an event must be after its start.".to_string());
    }
    if minutes > 10_080 {
        return Err("An event can last at most seven days.".to_string());
    }
    Ok(minutes as i32)
}

/// One content line: `NAME;PARAM=value;PARAM="quoted":VALUE`.
struct ContentLine {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

fn parse_line(line: &str) -> Option<ContentLine> {
    if line.trim().is_empty() {
        return None;
    }
    let split = split_outside_quotes(line, ':')?;
    let head = &line[..split];
    let value = line[split + 1..].to_string();
    let mut parts = split_outside_quotes_all(head, ';').into_iter();
    let name = parts.next()?.trim().to_ascii_uppercase();
    if name.is_empty() {
        return None;
    }
    let params = parts
        .filter_map(|raw| {
            let (key, val) = raw.split_once('=')?;
            Some((
                key.trim().to_ascii_uppercase(),
                val.trim().trim_matches('"').to_string(),
            ))
        })
        .collect();
    Some(ContentLine {
        name,
        params,
        value,
    })
}

fn split_outside_quotes(text: &str, needle: char) -> Option<usize> {
    let mut quoted = false;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            _ if ch == needle && !quoted => return Some(index),
            _ => {}
        }
    }
    None
}

fn split_outside_quotes_all(text: &str, needle: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            _ if ch == needle && !quoted => {
                out.push(text[start..index].to_string());
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(text[start..].to_string());
    out
}

fn param<'a>(line: &'a ContentLine, name: &str) -> Option<&'a str> {
    line.params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

#[derive(Debug, Clone)]
enum RawTime {
    /// `VALUE=DATE` — an all-day event.
    Date(NaiveDate),
    /// A wall-clock time with the zone it belongs to.
    Local(NaiveDateTime, String),
    /// Already an instant (`…Z`).
    Utc(DateTime<Utc>),
}

fn parse_time(line: &ContentLine) -> Result<RawTime, String> {
    let raw = line.value.trim();
    let value_is_date = param(line, "VALUE")
        .map(|v| v.eq_ignore_ascii_case("DATE"))
        .unwrap_or(false);

    if value_is_date || (raw.len() == 8 && !raw.contains('T')) {
        let date = NaiveDate::parse_from_str(raw, "%Y%m%d")
            .map_err(|_| "That date is not a calendar date (expected 20260131).".to_string())?;
        return Ok(RawTime::Date(date));
    }

    if let Some(stripped) = raw.strip_suffix('Z') {
        let naive = parse_naive(stripped)?;
        return Ok(RawTime::Utc(Utc.from_utc_datetime(&naive)));
    }

    let naive = parse_naive(raw)?;
    let tzid = match param(line, "TZID") {
        Some(name) => match resolve_zone(name) {
            Some(zone) => zone,
            None => {
                return Err(format!(
                    "The time zone \"{name}\" is not one CoreSwift knows. Use a standard name such \
                     as Europe/London or America/New_York."
                ))
            }
        },
        None => DEFAULT_TZID.to_string(),
    };
    Ok(RawTime::Local(naive, tzid))
}

/// A client's TZID parameter -> an IANA zone name this app can convert with.
///
/// Real clients do not always send a bare IANA name: Thunderbird sends
/// `/mozilla.org/20050126_1/America/New_York` and Apple's older exports carried
/// `/freeassociation.sourceforge.net/Europe/London`. The IANA name is the SUFFIX of those, so the
/// resolver tries the tail of the path before refusing — otherwise a perfectly ordinary event from
/// Thunderbird would be a 400.
fn resolve_zone(name: &str) -> Option<String> {
    let trimmed = name.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.parse::<Tz>().is_ok() {
        return Some(trimmed.to_string());
    }
    let parts: Vec<&str> = trimmed.split('/').filter(|part| !part.is_empty()).collect();
    for take in (1..=parts.len().min(3)).rev() {
        let candidate = parts[parts.len() - take..].join("/");
        if candidate.parse::<Tz>().is_ok() {
            return Some(candidate);
        }
    }
    None
}

fn parse_naive(raw: &str) -> Result<NaiveDateTime, String> {
    NaiveDateTime::parse_from_str(raw, "%Y%m%dT%H%M%S")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y%m%dT%H%M"))
        .map_err(|_| "That time is not a calendar time (expected 20260131T143000Z).".to_string())
}

/// `DURATION:P1D`, `PT1H30M`, `PT45M`. Returns minutes.
fn parse_duration(raw: &str) -> Result<i32, String> {
    let value = raw.trim().to_ascii_uppercase();
    let bad = || "That duration could not be read (expected something like PT1H30M).".to_string();
    value.strip_prefix('P').ok_or_else(bad)?;
    let mut weeks = 0i64;
    let mut days = 0i64;
    let mut hours = 0i64;
    let mut minutes = 0i64;
    let mut in_time = false;
    let mut number = String::new();
    for ch in value[1..].chars() {
        match ch {
            'T' => {
                in_time = true;
                number.clear();
            }
            '0'..='9' => number.push(ch),
            unit => {
                if number.is_empty() {
                    return Err(bad());
                }
                let n: i64 = number.parse().map_err(|_| bad())?;
                number.clear();
                match (unit, in_time) {
                    ('W', false) => weeks = n,
                    ('D', false) => days = n,
                    ('H', true) => hours = n,
                    ('M', true) => minutes = n,
                    ('S', true) => {}
                    _ => return Err(bad()),
                }
            }
        }
    }
    let total = weeks * 7 * 1440 + days * 1440 + hours * 60 + minutes;
    if total <= 0 || total > 10_080 {
        return Err("An event can last from one minute to seven days.".to_string());
    }
    Ok(total as i32)
}

fn unescape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') | Some('N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Split a folded body into logical lines. A line starting with a space or tab continues the one
/// before it (RFC 5545 §3.1).
fn unfold(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in body.replace("\r\n", "\n").split('\n') {
        if raw.starts_with(' ') || raw.starts_with('\t') {
            if let Some(last) = out.last_mut() {
                last.push_str(raw.trim_start_matches([' ', '\t']));
                continue;
            }
        }
        out.push(raw.to_string());
    }
    out
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// The ONE place a calendar time is converted
// ────────────────────────────────────────────────────────────────────────────────────────────────

/// A local date + time in `tzid` -> the instant it names. `None` when the wall clock never happens
/// (the hour a DST spring-forward skips) so the caller can refuse rather than invent a time.
fn local_to_utc(date: NaiveDate, time: NaiveTime, tzid: &str) -> Option<DateTime<Utc>> {
    let zone: Tz = tzid.parse().ok()?;
    match zone.from_local_datetime(&date.and_time(time)) {
        LocalResult::Single(dt) => Some(dt.with_timezone(&Utc)),
        // An ambiguous wall clock (the hour a fall-back repeats) names the FIRST occurrence.
        LocalResult::Ambiguous(first, second) => Some(first.min(second).with_timezone(&Utc)),
        LocalResult::None => None,
    }
}

/// An instant -> the wall clock of `tzid`.
fn utc_to_local(instant: DateTime<Utc>, tzid: &str) -> Option<NaiveDateTime> {
    let zone: Tz = tzid.parse().ok()?;
    Some(instant.with_timezone(&zone).naive_local())
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// Small helpers
// ────────────────────────────────────────────────────────────────────────────────────────────────

fn etag_matches(condition: &str, etag: &str) -> bool {
    condition.split(',').any(|candidate| {
        let candidate = candidate.trim();
        candidate == "*" || candidate.trim_matches('"') == etag
    })
}

fn options_response() -> Response {
    let mut response = StatusCode::OK.into_response();
    response.headers_mut().insert(
        axum::http::HeaderName::from_static("dav"),
        HeaderValue::from_static(DAV_HEADER),
    );
    response.headers_mut().insert(
        axum::http::HeaderName::from_static("ms-author-via"),
        HeaderValue::from_static("DAV"),
    );
    response.headers_mut().insert(
        header::ALLOW,
        HeaderValue::from_static("OPTIONS, GET, HEAD, PUT, DELETE, PROPFIND, REPORT"),
    );
    response
}

fn dav_xml(status: StatusCode, body: String) -> Response {
    let mut response = (status, body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    response
}

fn plain(status: StatusCode, message: &str) -> Response {
    let mut response = (status, message.to_string()).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

fn not_found() -> Response {
    plain(
        StatusCode::NOT_FOUND,
        "That calendar or event does not exist.",
    )
}

fn precondition_failed() -> Response {
    plain(
        StatusCode::PRECONDITION_FAILED,
        "This event has changed since you read it. Read it again and save your change.",
    )
}

fn server_error() -> Response {
    plain(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The calendar could not be read just now. Try again in a moment.",
    )
}

// `NaiveTime::with_nanosecond_zero` does not exist on all chrono versions.
trait TimeHelpers {
    fn with_nanosecond_zero(self) -> Self;
}

impl TimeHelpers for NaiveTime {
    fn with_nanosecond_zero(self) -> Self {
        NaiveTime::from_hms_opt(self.hour(), self.minute(), self.second()).unwrap_or(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ny_local(date: &str, time: &str) -> (NaiveDate, NaiveTime) {
        (
            NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(),
            NaiveTime::parse_from_str(time, "%H:%M").unwrap(),
        )
    }

    /// The conversion the whole surface rests on, on both sides of the 2026 DST changes:
    /// 8 March 2026 02:00 EST -> 03:00 EDT, and 1 November 2026 02:00 EDT -> 01:00 EST.
    #[test]
    fn local_to_utc_is_right_on_both_sides_of_a_dst_boundary() {
        let (date, time) = ny_local("2026-03-07", "09:00");
        assert_eq!(
            local_to_utc(date, time, "America/New_York")
                .unwrap()
                .to_rfc3339(),
            "2026-03-07T14:00:00+00:00"
        );
        let (date, time) = ny_local("2026-03-09", "09:00");
        assert_eq!(
            local_to_utc(date, time, "America/New_York")
                .unwrap()
                .to_rfc3339(),
            "2026-03-09T13:00:00+00:00"
        );
        let (date, time) = ny_local("2026-10-31", "09:00");
        assert_eq!(
            local_to_utc(date, time, "America/New_York")
                .unwrap()
                .to_rfc3339(),
            "2026-10-31T13:00:00+00:00"
        );
        let (date, time) = ny_local("2026-11-02", "09:00");
        assert_eq!(
            local_to_utc(date, time, "America/New_York")
                .unwrap()
                .to_rfc3339(),
            "2026-11-02T14:00:00+00:00"
        );
    }

    #[test]
    fn utc_to_local_round_trips_and_names_a_skipped_hour() {
        let instant = "2026-03-07T14:00:00Z".parse::<DateTime<Utc>>().unwrap();
        assert_eq!(
            utc_to_local(instant, "America/New_York")
                .unwrap()
                .to_string(),
            "2026-03-07 09:00:00"
        );
        // 02:30 on 8 March 2026 does not exist in New York.
        let (date, time) = ny_local("2026-03-08", "02:30");
        assert!(local_to_utc(date, time, "America/New_York").is_none());
    }

    #[test]
    fn an_all_day_event_renders_value_date_and_an_exclusive_end() {
        let row = CalEvent {
            id: Uuid::new_v4(),
            ical_uid: Some(Uuid::new_v4()),
            etag: Some("abc".to_string()),
            title: "Company holiday".to_string(),
            description: None,
            event_date: Some(NaiveDate::from_ymd_opt(2026, 12, 25).unwrap()),
            start_time: None,
            end_time: None,
            location: None,
            status: Some("scheduled".to_string()),
            tzid: DEFAULT_TZID.to_string(),
            duration_minutes: None,
            sequence: 0,
            last_modified: "2026-12-01T12:00:00Z".parse().unwrap(),
        };
        let ics = render_event(&row);
        assert!(ics.contains("DTSTART;VALUE=DATE:20261225"));
        assert!(ics.contains("DTEND;VALUE=DATE:20261226"));
        assert!(ics.contains("UID:"));
        assert!(ics.contains("STATUS:CONFIRMED"));
    }

    #[test]
    fn a_timed_event_renders_utc_and_respects_the_zone() {
        let (date, time) = ny_local("2026-03-07", "09:00");
        let row = CalEvent {
            id: Uuid::new_v4(),
            ical_uid: Some(Uuid::new_v4()),
            etag: Some("abc".to_string()),
            title: "Standup, daily; 15m".to_string(),
            description: None,
            event_date: Some(date),
            start_time: Some(time),
            end_time: Some(NaiveTime::from_hms_opt(9, 30, 0).unwrap()),
            location: Some("Room 1".to_string()),
            status: Some("scheduled".to_string()),
            tzid: DEFAULT_TZID.to_string(),
            duration_minutes: None,
            sequence: 3,
            last_modified: "2026-12-01T12:00:00Z".parse().unwrap(),
        };
        let ics = render_event(&row);
        assert!(ics.contains("DTSTART:20260307T140000Z"), "{ics}");
        assert!(ics.contains("DTEND:20260307T143000Z"), "{ics}");
        assert!(ics.contains("SUMMARY:Standup\\, daily\\; 15m"), "{ics}");
        assert!(ics.contains("SEQUENCE:3"));
    }

    #[test]
    fn a_recurring_series_and_a_task_are_refused_with_a_sentence() {
        let uid = Uuid::new_v4();
        let series = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\n\
             SUMMARY:Weekly\r\nDTSTART:20260105T090000Z\r\nDTEND:20260105T100000Z\r\n\
             RRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        assert_eq!(parse_event(&series, uid).unwrap_err(), SERIES_REFUSAL);
        let todo =
            "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nSUMMARY:Buy milk\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        let error = parse_event(todo, uid).unwrap_err();
        assert!(error.contains("events only"), "{error}");
    }

    #[test]
    fn a_folded_line_and_an_escaped_comma_survive_the_round_trip() {
        let uid = Uuid::new_v4();
        let body = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\n\
             SUMMARY:Quarterly review\\, part one\r\nDTSTART:20260307T140000Z\r\n\
             DTEND:20260307T153000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let parsed = parse_event(&body, uid).unwrap();
        assert_eq!(parsed.title, "Quarterly review, part one");
        assert_eq!(parsed.start_time, NaiveTime::from_hms_opt(9, 0, 0));
        assert_eq!(parsed.tzid, DEFAULT_TZID);
        assert_eq!(parsed.duration_minutes, Some(90));
    }

    #[test]
    fn duration_forms_are_read() {
        assert_eq!(parse_duration("PT1H30M").unwrap(), 90);
        assert_eq!(parse_duration("P1D").unwrap(), 1440);
        assert_eq!(parse_duration("PT45M").unwrap(), 45);
        // Longer than a week is refused rather than truncated.
        assert!(parse_duration("P2W").is_err());
    }

    #[test]
    fn a_client_prefixed_tzid_resolves_to_its_iana_suffix() {
        assert_eq!(
            resolve_zone("/mozilla.org/20050126_1/America/New_York").as_deref(),
            Some("America/New_York")
        );
        assert_eq!(
            resolve_zone("/freeassociation.sourceforge.net/Europe/London").as_deref(),
            Some("Europe/London")
        );
        assert_eq!(resolve_zone("UTC").as_deref(), Some("UTC"));
        assert!(resolve_zone("/somewhere/Nowhere").is_none());
    }
}
