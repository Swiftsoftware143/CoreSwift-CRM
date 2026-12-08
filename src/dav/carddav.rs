//! CardDAV (RFC 6352, the bounded subset a real client walks) for CoreSwift contacts.
//!
//! # What this makes possible
//!
//! Apple Contacts, Thunderbird and Outlook can now add this workspace's contacts as an address
//! book and keep them in step: `https://app.coreswiftcrm.com/dav/`, signed in with the person's
//! CoreSwift email address plus an app password minted in **Profile → App passwords**.
//!
//! # The URL space (and why it has this shape)
//!
//! ```text
//!   /dav/                                     current-user-principal -> the principal
//!   /dav/principals/<user-id>/                addressbook-home-set  -> the home
//!   /dav/addressbooks/<user-id>/              depth 1 lists the address books
//!   /dav/addressbooks/<user-id>/contacts/     the address book (also answers "default")
//!   /dav/addressbooks/<user-id>/contacts/<uid>.vcf
//! ```
//!
//! A client discovers that chain itself, starting at `/.well-known/carddav`; nothing here needs to
//! be configured per client beyond the root URL and the app password.
//!
//! # Tenancy
//!
//! Every query is scoped by the AUTHENTICATED user's `tenant_id`, and the `<user-id>` segment must
//! be that same user's id. A path naming anybody else — another person in this workspace, another
//! workspace entirely — answers 404, so the address book cannot be used to ask "does this id
//! exist". There is one address book per workspace, which is the truthful shape: `contacts` is the
//! workspace's list, not one person's.
//!
//! # Identity and change detection
//!
//! `contacts.ical_uid` is the vCard UID (stable, minted by the database on insert — see migration
//! 245) and `contacts.etag` is a strong ETag re-stamped on every write by the same trigger. So:
//! a client that re-syncs sees an edit, not a duplicate card; `PUT` with a stale `If-Match` answers
//! 412; `DELETE` then a second `DELETE` answers 404.

use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use sqlx::{Error as SqlxError, FromRow};
use uuid::Uuid;

use crate::dav::auth::{self, DavUser};
use crate::dav::xml;
use crate::AppState;

/// Bigger than any vCard we write, small enough that a hostile body cannot hold a worker.
const MAX_BODY: usize = 1024 * 1024;

/// The one address-book name. "default" is accepted as an alias because that is the word the
/// CardDAV base in this card's design names, and a client that guessed it must not 404.
const BOOK: &str = "contacts";

/// What the DAV compliance classes are. `3` is CardDAV; `addressbook` names the resource type.
const DAV_HEADER: &str = "1, 2, 3, addressbook";

const SUPPORTED_REPORTS: &str = "<d:supported-report-set>\
     <d:supported-report><d:report><card:addressbook-multiget/></d:report></d:supported-report>\
     <d:supported-report><d:report><card:addressbook-query/></d:report></d:supported-report>\
     </d:supported-report-set>";

// ────────────────────────────────────────────────────────────────────────────────────────────────
// Entry points
// ────────────────────────────────────────────────────────────────────────────────────────────────

/// `GET /dav` — the root without its slash. A client that pastes the URL without one gets the
/// canonical one instead of a 404.
pub async fn bare_redirect() -> Response {
    redirect("/dav/")
}

/// `/dav/` — the discovery entry point.
pub async fn root(State(state): State<AppState>, req: Request) -> Response {
    handle(&state, "", req).await
}

/// `/dav/**` — everything else.
pub async fn dispatch(
    State(state): State<AppState>,
    Path(path): Path<String>,
    req: Request,
) -> Response {
    handle(&state, &path, req).await
}

async fn handle(state: &AppState, path: &str, req: Request) -> Response {
    let method = req.method().clone();
    let headers = req.headers().clone();
    let ip = auth::client_ip(&headers);
    let user = match auth::authenticate(state, &headers, ip).await {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };

    // CalDAV (kanban t_06fe2335) lives in the same tree and under the same credential, and its
    // paths are NOT contact paths. The branch must come BEFORE the CardDAV path parse: a
    // `calendars/<me>/…` path is not a valid contact path, so parsing it first answered 404 and the
    // calendar was never reached. `*path` keeps its leading slash on some axum versions, so compare
    // without it.
    let normalized = path.trim_start_matches('/');
    if normalized == "calendars" || normalized.starts_with("calendars/") {
        let depth = depth_of(&headers);
        let (_, body) = req.into_parts();
        let bytes: Bytes = match axum::body::to_bytes(body, MAX_BODY).await {
            Ok(bytes) => bytes,
            Err(_) => {
                return plain(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "That request body is larger than CoreSwift accepts for one calendar file.",
                )
            }
        };
        let text = String::from_utf8_lossy(&bytes).to_string();
        return super::caldav::dispatch(state, &user, normalized, &method, &headers, &text, depth)
            .await;
    }

    let target = match parse(path) {
        Some(target) => target,
        None => return not_found(),
    };
    // The tenancy line: a path may only name the caller. Anything else is indistinguishable from a
    // path that does not exist.
    if let Some(segment) = target.user_segment() {
        if segment != user.slug {
            return not_found();
        }
    }

    let depth = depth_of(&headers);
    let (_, body) = req.into_parts();
    let bytes: Bytes = match axum::body::to_bytes(body, MAX_BODY).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return plain(
                StatusCode::PAYLOAD_TOO_LARGE,
                "That request body is larger than CoreSwift accepts for one contact.",
            )
        }
    };
    let text = String::from_utf8_lossy(&bytes).to_string();

    match method.as_str() {
        "OPTIONS" => options_response(),
        "PROPFIND" => propfind(state, &user, target, depth, &text).await,
        "REPORT" => report(state, &user, target, &text).await,
        "GET" | "HEAD" => get_item(state, &user, target, method.as_str() == "HEAD").await,
        "PUT" => put_item(state, &user, target, &headers, &text).await,
        "POST" => post_item(state, &user, target, &text).await,
        "DELETE" => delete_item(state, &user, target).await,
        _ => {
            let mut response = plain(
                StatusCode::METHOD_NOT_ALLOWED,
                "CoreSwift answers OPTIONS, PROPFIND, REPORT, GET, PUT, POST and DELETE here.",
            );
            response.headers_mut().insert(
                header::ALLOW,
                HeaderValue::from_static("OPTIONS, GET, HEAD, PUT, POST, DELETE, PROPFIND, REPORT"),
            );
            response
        }
    }
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// The URL space
// ────────────────────────────────────────────────────────────────────────────────────────────────

enum Target {
    Root,
    Principal(String),
    Home(String),
    Book(String, String),
    Item(String, String, String),
}

impl Target {
    fn user_segment(&self) -> Option<&str> {
        match self {
            Target::Root => None,
            Target::Principal(user) | Target::Home(user) => Some(user),
            Target::Book(user, _) | Target::Item(user, _, _) => Some(user),
        }
    }
}

fn parse(path: &str) -> Option<Target> {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match segments.as_slice() {
        [] => Some(Target::Root),
        ["principals", user] => Some(Target::Principal((*user).to_string())),
        ["addressbooks", user] => Some(Target::Home((*user).to_string())),
        ["addressbooks", user, book] => {
            Some(Target::Book((*user).to_string(), (*book).to_string()))
        }
        ["addressbooks", user, book, file] => Some(Target::Item(
            (*user).to_string(),
            (*book).to_string(),
            (*file).to_string(),
        )),
        _ => None,
    }
}

fn is_book(name: &str) -> bool {
    name.eq_ignore_ascii_case(BOOK) || name.eq_ignore_ascii_case("default")
}

fn principal_href(user: &DavUser) -> String {
    format!("/dav/principals/{}/", user.slug)
}

fn home_href(user: &DavUser) -> String {
    format!("/dav/addressbooks/{}/", user.slug)
}

fn book_href(user: &DavUser) -> String {
    format!("/dav/addressbooks/{}/{}/", user.slug, BOOK)
}

fn item_href(user: &DavUser, uid: &str) -> String {
    format!("/dav/addressbooks/{}/{}/{}.vcf", user.slug, BOOK, uid)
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
        Target::Root => {
            let (found, missing) = select(root_props(user), &want);
            let body = xml::multistatus(&[xml::Entry::ok("/dav/".into(), found, missing)]);
            dav_xml(StatusCode::MULTI_STATUS, body)
        }
        Target::Principal(_) => {
            let (found, missing) = select(principal_props(user), &want);
            let body = xml::multistatus(&[xml::Entry::ok(principal_href(user), found, missing)]);
            dav_xml(StatusCode::MULTI_STATUS, body)
        }
        Target::Home(_) => {
            let mut entries = Vec::new();
            let (found, missing) = select(home_props(user), &want);
            entries.push(xml::Entry::ok(home_href(user), found, missing));
            if depth != "0" {
                match collection_ctag(state, user.tenant_id).await {
                    Ok(ctag) => {
                        let (found, missing) = select(book_props(user, &ctag), &want);
                        entries.push(xml::Entry::ok(book_href(user), found, missing));
                    }
                    Err(error) => {
                        tracing::error!("dav: the address-book ctag could not be read: {error}");
                        return server_error();
                    }
                }
            }
            dav_xml(StatusCode::MULTI_STATUS, xml::multistatus(&entries))
        }
        Target::Book(_, book) => {
            if !is_book(&book) {
                return not_found();
            }
            let ctag = match collection_ctag(state, user.tenant_id).await {
                Ok(ctag) => ctag,
                Err(error) => {
                    tracing::error!("dav: the address-book ctag could not be read: {error}");
                    return server_error();
                }
            };
            let mut entries = Vec::new();
            let (found, missing) = select(book_props(user, &ctag), &want);
            entries.push(xml::Entry::ok(book_href(user), found, missing));
            if depth != "0" {
                let contacts = match all_contacts(state, user.tenant_id).await {
                    Ok(contacts) => contacts,
                    Err(error) => {
                        tracing::error!("dav: the contact list could not be read: {error}");
                        return server_error();
                    }
                };
                for contact in &contacts {
                    let uid = contact.ical_uid.to_string();
                    let item = DavItem {
                        href: item_href(user, &uid),
                        etag: contact.etag.clone(),
                        vcard: None,
                        modified: Some(contact.updated_at),
                        length: 0,
                    };
                    let (found, missing) = select(item_props(&item), &want);
                    entries.push(xml::Entry::ok(item.href.clone(), found, missing));
                }
            }
            dav_xml(StatusCode::MULTI_STATUS, xml::multistatus(&entries))
        }
        Target::Item(_, book, file) => {
            if !is_book(&book) {
                return not_found();
            }
            let Some(stem) = file_stem(&file) else {
                return not_found();
            };
            let uid = uid_of(&stem);
            let contact = match one_contact(state, user.tenant_id, uid).await {
                Ok(Some(contact)) => contact,
                Ok(None) => return not_found(),
                Err(error) => {
                    tracing::error!("dav: the contact could not be read: {error}");
                    return server_error();
                }
            };
            let card = render_vcard(&contact);
            let item = DavItem {
                href: item_href(user, &contact.ical_uid.to_string()),
                etag: contact.etag.clone(),
                vcard: Some(card.clone()),
                modified: Some(contact.updated_at),
                length: card.len(),
            };
            let (found, missing) = select(item_props(&item), &want);
            dav_xml(
                StatusCode::MULTI_STATUS,
                xml::multistatus(&[xml::Entry::ok(item.href.clone(), found, missing)]),
            )
        }
    }
}

fn root_props(user: &DavUser) -> Vec<(&'static str, String)> {
    vec![
        (
            "resourcetype",
            "<d:resourcetype><d:collection/></d:resourcetype>".to_string(),
        ),
        ("current-user-principal", current_user_principal(user)),
        ("principal-url", current_user_principal(user)),
        ("addressbook-home-set", addressbook_home_set(user)),
        // A calendar client discovers its collection from the PRINCIPAL, so the property has to be
        // here as well as on the root (kanban t_06fe2335).
        (
            "calendar-home-set",
            crate::dav::caldav::calendar_home_set(user),
        ),
        (
            "displayname",
            "<d:displayname>CoreSwift</d:displayname>".to_string(),
        ),
    ]
}

fn principal_props(user: &DavUser) -> Vec<(&'static str, String)> {
    vec![
        (
            "resourcetype",
            "<d:resourcetype><d:principal/></d:resourcetype>".to_string(),
        ),
        (
            "displayname",
            format!("<d:displayname>{}</d:displayname>", xml::escape(&user.name)),
        ),
        ("current-user-principal", current_user_principal(user)),
        ("principal-url", current_user_principal(user)),
        ("addressbook-home-set", addressbook_home_set(user)),
        (
            "calendar-home-set",
            crate::dav::caldav::calendar_home_set(user),
        ),
    ]
}

fn home_props(user: &DavUser) -> Vec<(&'static str, String)> {
    vec![
        (
            "resourcetype",
            "<d:resourcetype><d:collection/></d:resourcetype>".to_string(),
        ),
        ("current-user-principal", current_user_principal(user)),
        ("principal-url", current_user_principal(user)),
        (
            "displayname",
            "<d:displayname>Address books</d:displayname>".to_string(),
        ),
    ]
}

fn book_props(user: &DavUser, ctag: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "resourcetype",
            "<d:resourcetype><d:collection/><card:addressbook/></d:resourcetype>".to_string(),
        ),
        (
            "displayname",
            "<d:displayname>CoreSwift Contacts</d:displayname>".to_string(),
        ),
        (
            "addressbook-description",
            "<card:addressbook-description>Every contact in this workspace. Contacts you add, \
             import or receive here appear in your address book, and a card you add on your \
             phone appears in the console.</card:addressbook-description>"
                .to_string(),
        ),
        ("current-user-principal", current_user_principal(user)),
        ("principal-url", current_user_principal(user)),
        ("addressbook-home-set", addressbook_home_set(user)),
        (
            "getctag",
            format!("<cs:getctag>{}</cs:getctag>", xml::escape(ctag)),
        ),
        ("supported-report-set", SUPPORTED_REPORTS.to_string()),
        (
            "supported-address-data",
            "<card:supported-address-data><card:address-data-type content-type=\"text/vcard\" \
             version=\"3.0\"/></card:supported-address-data>"
                .to_string(),
        ),
        (
            "max-resource-size",
            format!("<card:max-resource-size>{MAX_BODY}</card:max-resource-size>"),
        ),
    ]
}

fn item_props(item: &DavItem) -> Vec<(&'static str, String)> {
    let mut props: Vec<(&'static str, String)> = vec![
        ("resourcetype", "<d:resourcetype/>".to_string()),
        (
            "getetag",
            format!("<d:getetag>\"{}\"</d:getetag>", xml::escape(&item.etag)),
        ),
        (
            "getcontenttype",
            "<d:getcontenttype>text/vcard; charset=utf-8</d:getcontenttype>".to_string(),
        ),
    ];
    if let Some(modified) = item.modified {
        props.push((
            "getlastmodified",
            format!(
                "<d:getlastmodified>{}</d:getlastmodified>",
                modified.format("%a, %d %b %Y %H:%M:%S GMT")
            ),
        ));
    }
    if item.length > 0 {
        props.push((
            "getcontentlength",
            format!("<d:getcontentlength>{}</d:getcontentlength>", item.length),
        ));
    }
    if let Some(card) = &item.vcard {
        props.push((
            "address-data",
            format!(
                "<card:address-data>{}</card:address-data>",
                xml::escape(card)
            ),
        ));
    }
    props
}

fn current_user_principal(user: &DavUser) -> String {
    format!(
        "<d:current-user-principal><d:href>{}</d:href></d:current-user-principal>",
        xml::escape(&principal_href(user))
    )
}

fn addressbook_home_set(user: &DavUser) -> String {
    format!(
        "<card:addressbook-home-set><d:href>{}</d:href></card:addressbook-home-set>",
        xml::escape(&home_href(user))
    )
}

/// Pick the properties the caller asked for; anything it asked for that this resource has not got
/// is answered 404 in its own propstat (the RFC's way of saying "not supported here").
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
// REPORT — addressbook-multiget and addressbook-query
// ────────────────────────────────────────────────────────────────────────────────────────────────

async fn report(state: &AppState, user: &DavUser, target: Target, body: &str) -> Response {
    let book_name = match &target {
        Target::Book(_, book) => book.clone(),
        _ => return not_found(),
    };
    if !is_book(&book_name) {
        return not_found();
    }

    let lower = body.to_ascii_lowercase();
    let wants_data = lower.contains("address-data");

    let contacts = match all_contacts(state, user.tenant_id).await {
        Ok(contacts) => contacts,
        Err(error) => {
            tracing::error!("dav: the contact list could not be read: {error}");
            return server_error();
        }
    };

    let mut entries = Vec::new();
    if lower.contains("addressbook-multiget") {
        let hrefs = xml::hrefs(body);
        for href in hrefs {
            let Some(uid) = uid_from_href(&href) else {
                entries.push(xml::Entry::missing_resource(href));
                continue;
            };
            match contacts.iter().find(|c| c.ical_uid == uid) {
                Some(contact) => {
                    let card = if wants_data {
                        Some(render_vcard(contact))
                    } else {
                        None
                    };
                    let item = DavItem {
                        href: item_href(user, &contact.ical_uid.to_string()),
                        etag: contact.etag.clone(),
                        length: card.as_ref().map(|c| c.len()).unwrap_or(0),
                        vcard: card,
                        modified: Some(contact.updated_at),
                    };
                    let (found, missing) = select(item_props(&item), &None);
                    entries.push(xml::Entry::ok(item.href.clone(), found, missing));
                }
                None => entries.push(xml::Entry::missing_resource(item_href(
                    user,
                    &uid.to_string(),
                ))),
            }
        }
    } else {
        // addressbook-query: the filters a client sends (property filters, text matches) are
        // answered with the whole book. Handing back MORE cards than a filter asked for is
        // harmless — the client applies its own filter locally — while a half-implemented filter
        // is how cards silently go missing.
        for contact in &contacts {
            let card = if wants_data {
                Some(render_vcard(contact))
            } else {
                None
            };
            let item = DavItem {
                href: item_href(user, &contact.ical_uid.to_string()),
                etag: contact.etag.clone(),
                length: card.as_ref().map(|c| c.len()).unwrap_or(0),
                vcard: card,
                modified: Some(contact.updated_at),
            };
            let (found, missing) = select(item_props(&item), &None);
            entries.push(xml::Entry::ok(item.href.clone(), found, missing));
        }
    }

    dav_xml(StatusCode::MULTI_STATUS, xml::multistatus(&entries))
}

fn uid_from_href(href: &str) -> Option<Uuid> {
    let path = href.split(['?', '#']).next().unwrap_or(href);
    let file = path.split('/').filter(|s| !s.is_empty()).last()?;
    file_stem(file).map(|stem| uid_of(&stem))
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// GET / PUT / POST / DELETE
// ────────────────────────────────────────────────────────────────────────────────────────────────

async fn get_item(state: &AppState, user: &DavUser, target: Target, head_only: bool) -> Response {
    let (book, file) = match target {
        Target::Item(_, book, file) => (book, file),
        _ => return not_found(),
    };
    if !is_book(&book) {
        return not_found();
    }
    let Some(stem) = file_stem(&file) else {
        return not_found();
    };
    let uid = uid_of(&stem);
    let contact = match one_contact(state, user.tenant_id, uid).await {
        Ok(Some(contact)) => contact,
        Ok(None) => return not_found(),
        Err(error) => {
            tracing::error!("dav: the contact could not be read: {error}");
            return server_error();
        }
    };
    let card = render_vcard(&contact);
    let mut response = if head_only {
        StatusCode::OK.into_response()
    } else {
        let mut response = (StatusCode::OK, card).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/vcard; charset=utf-8"),
        );
        response
    };
    if let Ok(value) = HeaderValue::from_str(&format!("\"{}\"", contact.etag)) {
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
    let (book, file) = match target {
        Target::Item(_, book, file) => (book, file),
        _ => {
            return plain(
                StatusCode::METHOD_NOT_ALLOWED,
                "A contact is saved at .../<uid>.vcf — send the vCard to that path.",
            )
        }
    };
    if !is_book(&book) {
        return not_found();
    }
    let Some(stem) = file_stem(&file) else {
        return plain(
            StatusCode::BAD_REQUEST,
            "A contact's file name must end in .vcf — for example 3f2b1c9e.vcf.",
        );
    };
    let uid = uid_of(&stem);

    let fields = match parse_vcard(body) {
        Ok(fields) => fields,
        Err(sentence) => return plain(StatusCode::BAD_REQUEST, &sentence),
    };

    let existing = match existing_row(state, user.tenant_id, uid).await {
        Ok(value) => value,
        Err(error) => {
            tracing::error!("dav: the contact lookup failed: {error}");
            return server_error();
        }
    };

    // If-Match / If-None-Match, decided before anything is written. A stale ETag is a 412 — the
    // client is told its copy is out of date instead of silently overwriting a newer edit.
    if let Some(condition) = headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok()) {
        match &existing {
            Some((_, etag)) if etag_matches(condition, etag) => {}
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
            return precondition_failed();
        }
    }

    let updating = existing.is_some();
    let result = match &existing {
        Some((id, _)) => {
            sqlx::query_scalar::<_, String>(
                "UPDATE contacts SET first_name = $3, last_name = $4, \
                    email = NULLIF(btrim($5), ''), phone = NULLIF(btrim($6), ''), \
                    company = NULLIF(btrim($7), ''), title = NULLIF(btrim($8), ''), \
                    notes = NULLIF(btrim($9), ''), city = NULLIF(btrim($10), ''), \
                    state = NULLIF(btrim($11), ''), country = NULLIF(btrim($12), ''), \
                    updated_at = NOW() \
                  WHERE id = $1 AND tenant_id = $2 \
                 RETURNING COALESCE(etag, md5(id::text)) AS etag",
            )
            .bind(id)
            .bind(user.tenant_id)
            .bind(&fields.first_name)
            .bind(&fields.last_name)
            .bind(&fields.email)
            .bind(&fields.phone)
            .bind(&fields.company)
            .bind(&fields.title)
            .bind(&fields.note)
            .bind(&fields.city)
            .bind(&fields.state)
            .bind(&fields.country)
            .fetch_one(&state.db)
            .await
        }
        None => {
            // The row id is kept, so the source vocabulary can be recorded against it after the
            // insert (kanban t_7da77ddf): a phone synced over CardDAV is an IMPORT.
            let new_id = Uuid::new_v4();
            let inserted = sqlx::query_scalar::<_, String>(
                "INSERT INTO contacts (id, tenant_id, first_name, last_name, email, phone, \
                    company, title, notes, city, state, country, ical_uid, source, metadata) \
                 VALUES ($1, $2, $3, $4, NULLIF(btrim($5), ''), NULLIF(btrim($6), ''), \
                    NULLIF(btrim($7), ''), NULLIF(btrim($8), ''), NULLIF(btrim($9), ''), \
                    NULLIF(btrim($10), ''), NULLIF(btrim($11), ''), NULLIF(btrim($12), ''), \
                    $13, NULL, jsonb_build_object('received_via', 'carddav')) \
                 RETURNING COALESCE(etag, md5(id::text)) AS etag",
            )
            .bind(new_id)
            .bind(user.tenant_id)
            .bind(&fields.first_name)
            .bind(&fields.last_name)
            .bind(&fields.email)
            .bind(&fields.phone)
            .bind(&fields.company)
            .bind(&fields.title)
            .bind(&fields.note)
            .bind(&fields.city)
            .bind(&fields.state)
            .bind(&fields.country)
            .bind(uid)
            .fetch_one(&state.db)
            .await;
            if inserted.is_ok() {
                if let Err(e) =
                    crate::contacts::source::record(&state.db, user.tenant_id, new_id, "Import")
                        .await
                {
                    tracing::warn!(error = %e, "carddav source could not be recorded");
                }
            }
            inserted
        }
    };

    match result {
        Ok(etag) => {
            if updating {
                let mut response = StatusCode::NO_CONTENT.into_response();
                if let Ok(value) = HeaderValue::from_str(&format!("\"{etag}\"")) {
                    response.headers_mut().insert(header::ETAG, value);
                }
                response
            } else {
                created(user, uid, &etag)
            }
        }
        Err(error) => write_failure(error),
    }
}

async fn post_item(state: &AppState, user: &DavUser, target: Target, body: &str) -> Response {
    let book_name = match target {
        Target::Book(_, book) => book,
        _ => {
            return plain(
                StatusCode::METHOD_NOT_ALLOWED,
                "A new contact is posted to the address book itself, not to a card's path.",
            )
        }
    };
    if !is_book(&book_name) {
        return not_found();
    }
    let fields = match parse_vcard(body) {
        Ok(fields) => fields,
        Err(sentence) => return plain(StatusCode::BAD_REQUEST, &sentence),
    };
    let uid = match fields.uid.as_deref().and_then(|u| Uuid::parse_str(u).ok()) {
        Some(uid) => uid,
        None => Uuid::new_v4(),
    };
    match sqlx::query_scalar::<_, String>(
        "INSERT INTO contacts (id, tenant_id, first_name, last_name, email, phone, company, \
            title, notes, city, state, country, ical_uid, source, metadata) \
         VALUES ($1, $2, $3, $4, NULLIF(btrim($5), ''), NULLIF(btrim($6), ''), \
            NULLIF(btrim($7), ''), NULLIF(btrim($8), ''), NULLIF(btrim($9), ''), \
            NULLIF(btrim($10), ''), NULLIF(btrim($11), ''), NULLIF(btrim($12), ''), \
            $13, NULL, jsonb_build_object('received_via', 'carddav')) \
         RETURNING COALESCE(etag, md5(id::text)) AS etag",
    )
    .bind(Uuid::new_v4())
    .bind(user.tenant_id)
    .bind(&fields.first_name)
    .bind(&fields.last_name)
    .bind(&fields.email)
    .bind(&fields.phone)
    .bind(&fields.company)
    .bind(&fields.title)
    .bind(&fields.note)
    .bind(&fields.city)
    .bind(&fields.state)
    .bind(&fields.country)
    .bind(uid)
    .fetch_one(&state.db)
    .await
    {
        Ok(etag) => {
            // A contact a phone PUSHED over CardDAV is an IMPORT (kanban t_7da77ddf).
            if let Err(e) =
                crate::contacts::source::record(&state.db, user.tenant_id, uid, "Import").await
            {
                tracing::warn!(error = %e, "carddav source could not be recorded");
            }
            created(user, uid, &etag)
        }
        Err(error) => write_failure(error),
    }
}

async fn delete_item(state: &AppState, user: &DavUser, target: Target) -> Response {
    let (book, file) = match target {
        Target::Item(_, book, file) => (book, file),
        _ => return not_found(),
    };
    if !is_book(&book) {
        return not_found();
    }
    let Some(stem) = file_stem(&file) else {
        return not_found();
    };
    let uid = uid_of(&stem);
    match sqlx::query_scalar::<_, Uuid>(
        "DELETE FROM contacts WHERE tenant_id = $1 AND ical_uid = $2 RETURNING id",
    )
    .bind(user.tenant_id)
    .bind(uid)
    .fetch_optional(&state.db)
    .await
    {
        Ok(Some(_)) => StatusCode::NO_CONTENT.into_response(),
        Ok(None) => not_found(),
        Err(error) => {
            tracing::error!("dav: the contact could not be deleted: {error}");
            server_error()
        }
    }
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// Storage
// ────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, FromRow)]
struct DavContact {
    first_name: String,
    last_name: String,
    email: Option<String>,
    phone: Option<String>,
    company: Option<String>,
    title: Option<String>,
    notes: Option<String>,
    city: Option<String>,
    state: Option<String>,
    country: Option<String>,
    ical_uid: Uuid,
    etag: String,
    updated_at: DateTime<Utc>,
}

async fn all_contacts(state: &AppState, tenant_id: Uuid) -> Result<Vec<DavContact>, SqlxError> {
    sqlx::query_as::<_, DavContact>(
        "SELECT first_name, last_name, email, phone, company, \
                COALESCE(title, job_title) AS title, notes, city, state, country, \
                ical_uid, COALESCE(etag, md5(id::text)) AS etag, updated_at \
           FROM contacts \
          WHERE tenant_id = $1 AND COALESCE(is_active, true) \
          ORDER BY updated_at DESC, ical_uid",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
}

async fn one_contact(
    state: &AppState,
    tenant_id: Uuid,
    uid: Uuid,
) -> Result<Option<DavContact>, SqlxError> {
    sqlx::query_as::<_, DavContact>(
        "SELECT first_name, last_name, email, phone, company, \
                COALESCE(title, job_title) AS title, notes, city, state, country, \
                ical_uid, COALESCE(etag, md5(id::text)) AS etag, updated_at \
           FROM contacts \
          WHERE tenant_id = $1 AND ical_uid = $2 AND COALESCE(is_active, true)",
    )
    .bind(tenant_id)
    .bind(uid)
    .fetch_optional(&state.db)
    .await
}

async fn existing_row(
    state: &AppState,
    tenant_id: Uuid,
    uid: Uuid,
) -> Result<Option<(Uuid, String)>, SqlxError> {
    sqlx::query_as::<_, (Uuid, String)>(
        "SELECT id, COALESCE(etag, md5(id::text)) FROM contacts \
          WHERE tenant_id = $1 AND ical_uid = $2",
    )
    .bind(tenant_id)
    .bind(uid)
    .fetch_optional(&state.db)
    .await
}

/// A token that changes whenever anything in the book changes. `max(updated_at)` alone is not
/// enough — two writes in the same microsecond, or a writer that touches a row without moving that
/// column, would leave the ctag still — so the newest ETag is folded in as well.
async fn collection_ctag(state: &AppState, tenant_id: Uuid) -> Result<String, SqlxError> {
    sqlx::query_scalar::<_, String>(
        "SELECT md5(COALESCE(count(*)::text, '0') || ':' || \
                    COALESCE(max(updated_at)::text, '') || ':' || COALESCE(max(etag), '')) \
           FROM contacts WHERE tenant_id = $1 AND COALESCE(is_active, true)",
    )
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await
}

/// The `.vcf` file name's stem, if this is a card at all.
fn file_stem(file: &str) -> Option<String> {
    if !file.to_ascii_lowercase().ends_with(".vcf") {
        return None;
    }
    let stem = &file[..file.len() - 4];
    if stem.is_empty() {
        return None;
    }
    Some(stem.to_string())
}

/// The uid a card's file name stands for. A name we minted is already a uuid; a client that
/// invents its own file name gets a stable mapping instead of a new contact on every sync.
fn uid_of(stem: &str) -> Uuid {
    if let Ok(uid) = Uuid::parse_str(stem) {
        return uid;
    }
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(stem.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    // Version 8: "name-based, custom" in RFC 9562 terms — deterministic, and not pretending to be
    // a random v4 id.
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// vCard
// ────────────────────────────────────────────────────────────────────────────────────────────────

struct DavItem {
    href: String,
    etag: String,
    vcard: Option<String>,
    modified: Option<DateTime<Utc>>,
    length: usize,
}

/// Render one contact as a vCard 3.0 — the version Apple Contacts, Thunderbird and Outlook all
/// read. `FN` is always present and never empty: a contact with no name at all is labelled by the
/// local part of its email address (or its phone number, or "Contact"), because a card whose FN is
/// blank is dropped or shown as an untitled blob by several clients.
fn render_vcard(contact: &DavContact) -> String {
    let mut lines: Vec<String> = vec![
        "BEGIN:VCARD".to_string(),
        "VERSION:3.0".to_string(),
        format!("UID:{}", contact.ical_uid),
        format!("FN:{}", vescape(&full_name(contact))),
        format!(
            "N:{};{};;;",
            vescape(contact.last_name.trim()),
            vescape(contact.first_name.trim())
        ),
    ];
    if let Some(email) = contact
        .email
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        lines.push(format!("EMAIL;TYPE=INTERNET:{}", vescape(email)));
    }
    if let Some(phone) = contact
        .phone
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        lines.push(format!("TEL;TYPE=VOICE:{}", vescape(phone)));
    }
    if let Some(company) = contact
        .company
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        lines.push(format!("ORG:{}", vescape(company)));
    }
    if let Some(title) = contact
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        lines.push(format!("TITLE:{}", vescape(title)));
    }
    let city = contact.city.as_deref().unwrap_or("").trim();
    let state_name = contact.state.as_deref().unwrap_or("").trim();
    let country = contact.country.as_deref().unwrap_or("").trim();
    if !city.is_empty() || !state_name.is_empty() || !country.is_empty() {
        lines.push(format!(
            "ADR;TYPE=WORK:;;{};{};;{};{}",
            vescape(city),
            vescape(state_name),
            vescape(country),
            ""
        ));
    }
    if let Some(notes) = contact
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        lines.push(format!("NOTE:{}", vescape(notes)));
    }
    lines.push(format!(
        "REV:{}",
        contact.updated_at.format("%Y%m%dT%H%M%SZ")
    ));
    lines.push("END:VCARD".to_string());
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    out
}

fn full_name(contact: &DavContact) -> String {
    let first = contact.first_name.trim();
    let last = contact.last_name.trim();
    if !first.is_empty() && !last.is_empty() {
        return format!("{first} {last}");
    }
    if !first.is_empty() {
        return first.to_string();
    }
    if !last.is_empty() {
        return last.to_string();
    }
    if let Some(local) = contact
        .email
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .and_then(|e| e.split('@').next())
        .map(str::trim)
        .filter(|local| !local.is_empty())
    {
        return local.to_string();
    }
    if let Some(phone) = contact
        .phone
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        return phone.to_string();
    }
    "Contact".to_string()
}

fn vescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            _ => out.push(ch),
        }
    }
    out
}

/// What a card says, once parsed. Every field is optional except the two the database requires;
/// an unparsable body is refused with a plain sentence rather than a 500.
#[derive(Default)]
struct VCardFields {
    first_name: String,
    last_name: String,
    email: Option<String>,
    phone: Option<String>,
    company: Option<String>,
    title: Option<String>,
    note: Option<String>,
    city: Option<String>,
    state: Option<String>,
    country: Option<String>,
    uid: Option<String>,
}

fn parse_vcard(raw: &str) -> Result<VCardFields, String> {
    if raw.trim().is_empty() {
        return Err("The request body is empty — send a vCard (BEGIN:VCARD ... END:VCARD).".into());
    }
    let mut lines: Vec<String> = Vec::new();
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(previous) = lines.last_mut() {
                previous.push_str(&line[1..]);
            }
        } else {
            lines.push(line.to_string());
        }
    }
    let upper: Vec<String> = lines.iter().map(|l| l.to_ascii_uppercase()).collect();
    if !upper.iter().any(|l| l == "BEGIN:VCARD") || !upper.iter().any(|l| l == "END:VCARD") {
        return Err(
            "That is not a vCard — it must start with BEGIN:VCARD and end with END:VCARD.".into(),
        );
    }

    let mut fields = VCardFields::default();
    let mut version: Option<String> = None;
    let mut formatted_name: Option<String> = None;

    for line in &lines {
        let Some((head, value)) = line.split_once(':') else {
            continue;
        };
        let name = head
            .split(';')
            .next()
            .unwrap_or(head)
            .trim()
            .to_ascii_uppercase();
        let value = value.trim();
        match name.as_str() {
            "VERSION" => version = Some(value.to_string()),
            "UID" => {
                if !value.is_empty() {
                    fields.uid = Some(value.to_string());
                }
            }
            "FN" => {
                let text = unescape_vcard(value).trim().to_string();
                if !text.is_empty() {
                    formatted_name = Some(text);
                }
            }
            "N" => {
                let parts = split_unescaped(value, ';');
                if let Some(family) = parts.first() {
                    fields.last_name = unescape_vcard(family).trim().to_string();
                }
                if let Some(given) = parts.get(1) {
                    fields.first_name = unescape_vcard(given).trim().to_string();
                }
            }
            "EMAIL" => {
                let text = unescape_vcard(value).trim().to_string();
                if !text.is_empty() && fields.email.is_none() {
                    fields.email = Some(text);
                }
            }
            "TEL" => {
                let text = unescape_vcard(value)
                    .trim()
                    .trim_start_matches("tel:")
                    .to_string();
                if !text.is_empty() && fields.phone.is_none() {
                    fields.phone = Some(text);
                }
            }
            "ORG" => {
                let text = split_unescaped(value, ';')
                    .first()
                    .map(|part| unescape_vcard(part))
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if !text.is_empty() {
                    fields.company = Some(text);
                }
            }
            "TITLE" => {
                let text = unescape_vcard(value).trim().to_string();
                if !text.is_empty() {
                    fields.title = Some(text);
                }
            }
            "NOTE" => {
                let text = unescape_vcard(value).trim().to_string();
                if !text.is_empty() {
                    fields.note = Some(text);
                }
            }
            "ADR" => {
                let parts: Vec<String> = split_unescaped(value, ';')
                    .iter()
                    .map(|part| unescape_vcard(part).trim().to_string())
                    .collect();
                if let Some(city) = parts.get(3).filter(|p| !p.is_empty()) {
                    fields.city = Some(city.clone());
                }
                if let Some(state) = parts.get(4).filter(|p| !p.is_empty()) {
                    fields.state = Some(state.clone());
                }
                if let Some(country) = parts.get(6).filter(|p| !p.is_empty()) {
                    fields.country = Some(country.clone());
                }
            }
            _ => {}
        }
    }

    match version.as_deref() {
        Some("2.1") | Some("3.0") | Some("4.0") => {}
        Some(other) => {
            return Err(format!(
                "This vCard says version {other}; CoreSwift reads 2.1, 3.0 and 4.0."
            ))
        }
        None => {
            return Err(
                "That is not a vCard — it has no VERSION line between BEGIN:VCARD and END:VCARD."
                    .into(),
            )
        }
    }

    // A card with no N still needs a name: fall back to FN, and if that is all one word, treat it
    // as the first name so the console's two name columns are both meaningful.
    if fields.first_name.is_empty() && fields.last_name.is_empty() {
        if let Some(name) = formatted_name {
            let mut words: Vec<&str> = name.split_whitespace().collect();
            if words.len() > 1 {
                fields.last_name = words.pop().unwrap_or("").to_string();
                fields.first_name = words.join(" ");
            } else {
                fields.first_name = words.first().copied().unwrap_or("").to_string();
            }
        }
    }

    if fields.first_name.is_empty()
        && fields.last_name.is_empty()
        && fields.email.is_none()
        && fields.phone.is_none()
    {
        return Err(
            "That vCard carries no name, email address or phone number, so there is nothing to \
             save."
                .into(),
        );
    }

    Ok(fields)
}

/// Split on `sep` but not on an escaped `\;`.
fn split_unescaped(value: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            current.push('\\');
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            c if c == sep => {
                parts.push(std::mem::take(&mut current));
            }
            c => current.push(c),
        }
    }
    parts.push(current);
    parts
}

fn unescape_vcard(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') | Some('N') => out.push('\n'),
            Some('\\') => out.push('\\'),
            Some(';') => out.push(';'),
            Some(',') => out.push(','),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// Responses
// ────────────────────────────────────────────────────────────────────────────────────────────────

fn depth_of(headers: &HeaderMap) -> &'static str {
    let value = headers
        .get("depth")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_ascii_lowercase());
    match value.as_deref() {
        Some("0") => "0",
        Some("infinity") => "infinity",
        _ => "1",
    }
}

fn etag_matches(condition: &str, etag: &str) -> bool {
    condition.split(',').any(|candidate| {
        let candidate = candidate.trim();
        let candidate = candidate.strip_prefix("W/").unwrap_or(candidate);
        let candidate = candidate.trim_matches('"');
        candidate == "*" || candidate == etag
    })
}

fn redirect(location: &str) -> Response {
    let mut response = StatusCode::MOVED_PERMANENTLY.into_response();
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

fn created(user: &DavUser, uid: Uuid, etag: &str) -> Response {
    let mut response = StatusCode::CREATED.into_response();
    if let Ok(value) = HeaderValue::from_str(&item_href(user, &uid.to_string())) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    if let Ok(value) = HeaderValue::from_str(&format!("\"{etag}\"")) {
        response.headers_mut().insert(header::ETAG, value);
    }
    response
}

fn options_response() -> Response {
    let mut response = StatusCode::OK.into_response();
    response.headers_mut().insert(
        header::ALLOW,
        HeaderValue::from_static("OPTIONS, GET, HEAD, PUT, POST, DELETE, PROPFIND, REPORT"),
    );
    response.headers_mut().insert(
        HeaderName::from_static("dav"),
        HeaderValue::from_static(DAV_HEADER),
    );
    response.headers_mut().insert(
        HeaderName::from_static("ms-author-via"),
        HeaderValue::from_static("DAV"),
    );
    response
}

fn dav_xml(status: StatusCode, body: String) -> Response {
    let mut response = (status, body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    response.headers_mut().insert(
        HeaderName::from_static("dav"),
        HeaderValue::from_static(DAV_HEADER),
    );
    response
}

fn plain(status: StatusCode, message: &str) -> Response {
    (status, message.to_string()).into_response()
}

fn not_found() -> Response {
    plain(
        StatusCode::NOT_FOUND,
        "No such contact or address book here.",
    )
}

fn precondition_failed() -> Response {
    plain(
        StatusCode::PRECONDITION_FAILED,
        "That contact has changed since you read it — fetch it again and re-send your edit.",
    )
}

fn server_error() -> Response {
    plain(
        StatusCode::INTERNAL_SERVER_ERROR,
        "CoreSwift could not read the contacts just now. Please try again.",
    )
}

fn write_failure(error: SqlxError) -> Response {
    if let Some(database) = error.as_database_error() {
        if database.code().as_deref() == Some("23505") {
            return plain(
                StatusCode::CONFLICT,
                "Another contact in this workspace already uses that email address. Edit that one \
                 instead of adding a second.",
            );
        }
    }
    tracing::error!("dav: the contact could not be saved: {error}");
    plain(
        StatusCode::INTERNAL_SERVER_ERROR,
        "CoreSwift could not save that contact just now. Please try again.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(first: &str, last: &str, email: Option<&str>) -> DavContact {
        DavContact {
            first_name: first.to_string(),
            last_name: last.to_string(),
            email: email.map(str::to_string),
            phone: None,
            company: None,
            title: None,
            notes: None,
            city: None,
            state: None,
            country: None,
            ical_uid: Uuid::from_u128(9),
            etag: "abc123".to_string(),
            updated_at: chrono::TimeZone::timestamp_opt(&Utc, 1_700_000_000, 0)
                .single()
                .unwrap_or_else(Utc::now),
        }
    }

    #[test]
    fn a_card_with_no_last_name_still_has_a_valid_formatted_name() {
        let card = render_vcard(&contact("Ada", "", None));
        assert!(card.contains("\r\nFN:Ada\r\n"), "{card}");
        assert!(card.contains("\r\nN:;Ada;;;\r\n"), "{card}");
    }

    #[test]
    fn a_card_with_no_name_at_all_uses_the_email_local_part() {
        let card = render_vcard(&contact("", "", Some("david@example.com")));
        assert!(card.contains("\r\nFN:david\r\n"), "{card}");
    }

    #[test]
    fn a_card_with_nothing_at_all_is_still_a_valid_vcard() {
        let card = render_vcard(&contact("", "", None));
        assert!(card.contains("\r\nFN:Contact\r\n"), "{card}");
        assert!(card.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\n"));
        assert!(card.ends_with("END:VCARD\r\n"));
    }

    #[test]
    fn a_rendered_card_round_trips_through_the_parser() {
        let mut original = contact("Ada", "Lovelace", Some("ada@example.com"));
        original.phone = Some("+1 555 0100".to_string());
        original.company = Some("Analytical Engines; Ltd".to_string());
        original.title = Some("Countess, Mathematician".to_string());
        let card = render_vcard(&original);
        let parsed = parse_vcard(&card).expect("parses");
        assert_eq!(parsed.first_name, "Ada");
        assert_eq!(parsed.last_name, "Lovelace");
        assert_eq!(parsed.email.as_deref(), Some("ada@example.com"));
        assert_eq!(parsed.phone.as_deref(), Some("+1 555 0100"));
        assert_eq!(parsed.company.as_deref(), Some("Analytical Engines; Ltd"));
        assert_eq!(parsed.title.as_deref(), Some("Countess, Mathematician"));
    }

    #[test]
    fn an_unparsable_body_is_refused_with_a_sentence_not_a_panic() {
        assert!(parse_vcard("hello").is_err());
        assert!(parse_vcard("BEGIN:VCARD\r\nEND:VCARD\r\n").is_err());
        assert!(parse_vcard("BEGIN:VCARD\r\nVERSION:9.9\r\nFN:X\r\nEND:VCARD").is_err());
        assert!(parse_vcard("").is_err());
        // A vCard with no identifying content is refused rather than saved as a blank row.
        assert!(parse_vcard("BEGIN:VCARD\r\nVERSION:3.0\r\nEND:VCARD\r\n").is_err());
        // Saved cards never carry a 500: the message is a plain sentence.
        let err = parse_vcard("nonsense").err().unwrap_or_default();
        assert!(err.contains("vCard"), "{err}");
    }

    #[test]
    fn a_name_only_card_takes_the_given_name_from_fn() {
        let parsed = parse_vcard(
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Grace Brewster Hopper\r\nEMAIL:g@example.com\r\nEND:VCARD\r\n",
        )
        .expect("parses");
        assert_eq!(parsed.first_name, "Grace Brewster");
        assert_eq!(parsed.last_name, "Hopper");
    }

    #[test]
    fn etag_matching_accepts_the_shapes_clients_send() {
        assert!(etag_matches("\"abc123\"", "abc123"));
        assert!(etag_matches("W/\"abc123\"", "abc123"));
        assert!(etag_matches("\"stale\", \"abc123\"", "abc123"));
        assert!(!etag_matches("\"stale\"", "abc123"));
        assert!(!etag_matches("", "abc123"));
    }

    #[test]
    fn the_path_space_is_the_documented_one() {
        assert!(matches!(parse(""), Some(Target::Root)));
        assert!(matches!(parse("principals/u1/"), Some(Target::Principal(ref u)) if u == "u1"));
        assert!(matches!(parse("addressbooks/u1"), Some(Target::Home(ref u)) if u == "u1"));
        assert!(
            matches!(parse("addressbooks/u1/contacts/"), Some(Target::Book(ref u, ref b)) if u == "u1" && b == "contacts")
        );
        assert!(
            matches!(parse("addressbooks/u1/contacts/x.vcf"), Some(Target::Item(_, _, ref f)) if f == "x.vcf")
        );
        assert!(parse("nonsense/path").is_none());
    }

    #[test]
    fn a_file_name_we_minted_maps_to_its_own_uid() {
        let uid = Uuid::from_u128(42);
        assert_eq!(uid_of(&uid.to_string()), uid);
        // Any other name is mapped deterministically, so a repeated sync is idempotent.
        let first = uid_of("my-card");
        assert_eq!(first, uid_of("my-card"));
        assert_ne!(first, uid_of("my-other-card"));
        assert!(file_stem("no-extension").is_none());
        assert!(file_stem(".vcf").is_none());
    }
}
