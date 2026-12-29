//! `ad_flow` — CARD 19: what happens to a sponsor's ad after the instructions go out.
//!
//! Three pieces that must agree with each other:
//!
//!   * **Replies arrive by email.** Every calendar has its own inbound key, so a reply address is
//!     stable per calendar and survives the After-booking form (which replaces `settings.ad_mail`
//!     whole). A message is matched to ONE booking: by the email THREAD first (the Message-Id of the
//!     instructions we sent — `outbound_messages.message_id`), then by the BOOKING NUMBER in the
//!     subject or body, then by the SENDER address. When none of those names exactly one booking the
//!     email lands in "Needs sorting" — it is never guessed onto a stranger's booking.
//!   * **The status the slot board shows**: Waiting for ad, Received, Being designed, Waiting for
//!     sponsor approval, Sponsor approved, Approved, Published (plus Sent back to sponsor).
//!   * **Approval both ways.** We approve every ad before it runs; when OUR team designs it, the
//!     sponsor approves the design too. Nothing is published automatically.
//!   * **No ad by the deadline.** The due-date reminder flags the booking and alerts the team; a
//!     person then chooses: run it on the basic details, move it to the next open date, or refund
//!     (and whether the placement opens again).

use axum::extract::{FromRequest, Multipart, Path, State};
use axum::http::header::CONTENT_TYPE;
use axum::Extension;
use axum::Json;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::ad_mail::{self, booking_number, sniff_ad_file};
use super::error::{BookingError, Result};
use super::models::TenantId;
use super::service;

const MAX_ATTACH: usize = 25 * 1024 * 1024;

/// The statuses an ad moves through, in order. `declined` sits outside the ladder (the sponsor can
/// send again and re-enter at `received`).
const LADDER: [&str; 9] = [
    "waiting_for_ad",
    "declined",
    "received",
    "design_needed",
    "being_designed",
    "waiting_for_approval",
    "sponsor_approved",
    "approved",
    "published",
];

/// The words the slot board prints for a status.
pub fn status_label(s: &str) -> &'static str {
    match s {
        "waiting_for_ad" => "Waiting for ad",
        "received" => "Received",
        "design_needed" => "Being designed",
        "being_designed" => "Being designed",
        "waiting_for_approval" => "Waiting for sponsor approval",
        "sponsor_approved" => "Sponsor approved — needs our approval",
        "approved" => "Approved",
        "published" => "Published",
        "declined" => "Sent back to sponsor",
        _ => "No ad needed",
    }
}

fn now_iso() -> String {
    Utc::now().to_rfc3339()
}

/// The url a sponsor reply is delivered to for one calendar's inbound key.
pub fn inbound_url(key: &str) -> String {
    format!(
        "https://{}/api/public/booking/ad-reply/{}",
        ad_mail::base_url(),
        key
    )
}

/// The calendar's own inbound key: minted once, kept, and never stored in `settings` (the owner's
/// After-booking form replaces `settings.ad_mail` whole).
pub async fn ensure_inbound_key(pool: &PgPool, calendar_id: Uuid) -> Result<String> {
    let existing: Option<Option<String>> =
        sqlx::query_scalar("SELECT ad_inbound_key FROM booking_calendars WHERE id = $1")
            .bind(calendar_id)
            .fetch_optional(pool)
            .await?;
    match existing {
        Some(Some(k)) if !k.trim().is_empty() => return Ok(k),
        None => return Err(BookingError::NotFound("calendar")),
        _ => {}
    }
    let fresh = format!("adr_{}", Uuid::new_v4().simple());
    let out: Option<String> = sqlx::query_scalar(
        "UPDATE booking_calendars SET ad_inbound_key = $2 \
          WHERE id = $1 AND ad_inbound_key IS NULL RETURNING ad_inbound_key",
    )
    .bind(calendar_id)
    .bind(&fresh)
    .fetch_optional(pool)
    .await?;
    match out {
        Some(k) => Ok(k),
        None => sqlx::query_scalar(
            "SELECT ad_inbound_key FROM booking_calendars WHERE id = $1 AND ad_inbound_key IS NOT NULL",
        )
        .bind(calendar_id)
        .fetch_optional(pool)
        .await?
        .ok_or(BookingError::NotFound("calendar")),
    }
}

// ── reading an ad's status off the bookings ────────────────────────────────────────────────────

fn rank(s: &str) -> usize {
    LADDER.iter().position(|x| *x == s).unwrap_or(0)
}

async fn ad_status_of(pool: &PgPool, order_id: Uuid) -> Result<String> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT DISTINCT coalesce(meta->>'ad_status','') FROM booking_bookings \
          WHERE order_id = $1 AND status <> 'cancelled'",
    )
    .bind(order_id)
    .fetch_all(pool)
    .await?;
    let mut best = String::new();
    for (s,) in rows {
        if s.is_empty() {
            continue;
        }
        if best.is_empty() || rank(&s) >= rank(&best) {
            best = s;
        }
    }
    Ok(best)
}

/// One booking's meta merged for reading flags (any active booking of the order).
async fn order_meta(pool: &PgPool, order_id: Uuid) -> Result<Value> {
    let meta: Option<Value> = sqlx::query_scalar(
        "SELECT coalesce(meta,'{}'::jsonb) FROM booking_bookings \
          WHERE order_id = $1 AND status <> 'cancelled' ORDER BY starts_at LIMIT 1",
    )
    .bind(order_id)
    .fetch_optional(pool)
    .await?;
    Ok(meta.unwrap_or_else(|| json!({})))
}

async fn merge_meta(pool: &PgPool, order_id: Uuid, patch: &Value) -> Result<u64> {
    let r = sqlx::query(
        "UPDATE booking_bookings SET meta = coalesce(meta,'{}'::jsonb) || $2 \
          WHERE order_id = $1 AND status <> 'cancelled'",
    )
    .bind(order_id)
    .bind(patch)
    .execute(pool)
    .await?;
    Ok(r.rows_affected())
}

async fn mark_received(
    pool: &PgPool,
    order_id: Uuid,
    words: &str,
    via: Option<&str>,
) -> Result<()> {
    let words = words.trim();
    let patch = json!({
        "ad_status": "received",
        "ad_received_at": now_iso(),
        "ad_received_via": via.unwrap_or("upload"),
        "ad_missing": false,
    });
    sqlx::query(
        "UPDATE booking_bookings SET meta = coalesce(meta,'{}'::jsonb) || $2 \
            || CASE WHEN $3 <> '' THEN jsonb_build_object('ad_words', coalesce(nullif(meta->>'ad_words',''), $3)) ELSE '{}'::jsonb END \
          WHERE order_id = $1 AND status <> 'cancelled'",
    )
    .bind(order_id)
    .bind(&patch)
    .bind(words)
    .execute(pool)
    .await?;
    Ok(())
}

// ── matching an inbound email to a booking ──────────────────────────────────────────────────────

/// The message ids a reply carries (`<abc@host>`), stripped of their angle brackets.
pub fn message_ids_in(in_reply_to: Option<&str>, references: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for src in [in_reply_to, references].into_iter().flatten() {
        for part in src.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
            let t = part.trim().trim_matches(|c| c == '<' || c == '>');
            if t.len() >= 3 && t.contains('@') && !out.iter().any(|x| x == t) {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// The one 8-hex booking number quoted in a subject or body, if exactly one appears.
pub fn find_booking_number(text: &str) -> Option<String> {
    let mut found: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in text.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_alphanumeric() {
            cur.push(ch.to_ascii_uppercase());
            continue;
        }
        if cur.len() == 8 && cur.chars().all(|c| c.is_ascii_hexdigit()) {
            if !found.contains(&cur) {
                found.push(cur.clone());
            }
        }
        cur.clear();
    }
    if found.len() == 1 {
        found.into_iter().next()
    } else {
        None
    }
}

/// `Name <a@b>` → `a@b`, lower case. The sender match and the tray's display both use this.
pub fn clean_addr(raw: &str) -> String {
    let s = raw.trim();
    let addr = if let (Some(a), Some(b)) = (s.rfind('<'), s.rfind('>')) {
        if b > a {
            &s[a + 1..b]
        } else {
            s
        }
    } else {
        s
    };
    addr.trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .to_lowercase()
}

/// Which booking this email is about, and HOW we know it. Returns (order, method) where method is
/// `thread`, `booking_number`, `sender`, or `none` (→ Needs sorting). Ambiguity is never guessed.
pub async fn match_order(
    pool: &PgPool,
    calendar_id: Uuid,
    from: &str,
    subject: &str,
    body: &str,
    in_reply_to: Option<&str>,
    references: Option<&str>,
) -> Result<(Option<Uuid>, String)> {
    // 1. the thread: a Message-Id of the instruction email we sent
    let ids = message_ids_in(in_reply_to, references);
    if !ids.is_empty() {
        let hits: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT o.id FROM booking_orders o \
               JOIN outbound_messages m ON m.id = o.ad_mail_outbound_id \
              WHERE o.calendar_id = $1 AND o.status <> 'cancelled' \
                AND btrim(coalesce(m.message_id,''), '<>') = ANY($2)",
        )
        .bind(calendar_id)
        .bind(&ids)
        .fetch_all(pool)
        .await?;
        match hits.len() {
            1 => return Ok((Some(hits[0]), "thread".to_string())),
            n if n > 1 => return Ok((None, "ambiguous_thread".to_string())),
            _ => {}
        }
    }
    // 2. the booking number quoted in the subject or body
    if let Some(num) = find_booking_number(&format!("{subject} {body}")) {
        let hits: Vec<Uuid> = sqlx::query_scalar(
            "SELECT o.id FROM booking_orders o \
              WHERE o.calendar_id = $1 AND o.status <> 'cancelled' \
                AND upper(substr(replace(o.id::text,'-',''),1,8)) = $2",
        )
        .bind(calendar_id)
        .bind(&num)
        .fetch_all(pool)
        .await?;
        match hits.len() {
            1 => return Ok((Some(hits[0]), "booking_number".to_string())),
            n if n > 1 => return Ok((None, "ambiguous_booking_number".to_string())),
            _ => {}
        }
    }
    // 3. the sender address — only when it names exactly ONE order of this calendar still
    //    expecting an ad (a repeat sponsor with two open placements is ambiguous, so it sorts by hand)
    if !from.is_empty() {
        let hits: Vec<Uuid> = sqlx::query_scalar(
            "SELECT o.id FROM booking_orders o \
              WHERE o.calendar_id = $1 AND o.status <> 'cancelled' \
                AND lower(o.customer_email) = $2 \
                AND EXISTS (SELECT 1 FROM booking_bookings b WHERE b.order_id = o.id AND b.status <> 'cancelled' \
                              AND coalesce(b.meta->>'ad_status','') IN \
                                  ('waiting_for_ad','received','design_needed','being_designed', \
                                   'waiting_for_approval','sponsor_approved','declined'))",
        )
        .bind(calendar_id)
        .bind(from)
        .fetch_all(pool)
        .await?;
        match hits.len() {
            1 => return Ok((Some(hits[0]), "sender".to_string())),
            n if n > 1 => return Ok((None, "ambiguous_sender".to_string())),
            _ => {}
        }
    }
    Ok((None, "none".to_string()))
}

// ── the inbound delivery itself ─────────────────────────────────────────────────────────────────

#[derive(Default)]
pub struct AdInbound {
    pub from: String,
    pub subject: String,
    pub body: String,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    pub attachments: Vec<ad_mail::AdFile>,
    pub refused: Vec<String>,
}

async fn reply_json(pool: &PgPool, reply_id: Uuid) -> Result<Value> {
    let row: Option<(
        Uuid,
        Option<Uuid>,
        Option<Uuid>,
        String,
        String,
        String,
        String,
        String,
        DateTime<Utc>,
    )> = sqlx::query_as(
        "SELECT id, calendar_id, order_id, from_email, subject, match_method, status, \
                coalesce(body,''), received_at \
           FROM booking_ad_replies WHERE id = $1",
    )
    .bind(reply_id)
    .fetch_optional(pool)
    .await?;
    let Some((id, calendar_id, order_id, from_email, subject, method, status, _body, received)) =
        row
    else {
        return Err(BookingError::NotFound("reply"));
    };
    let files: Vec<(String, i64)> = sqlx::query_as(
        "SELECT filename, bytes FROM booking_ad_files WHERE reply_id = $1 ORDER BY uploaded_at",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(json!({
        "reply_id": id,
        "calendar_id": calendar_id,
        "matched": order_id.is_some(),
        "order_id": order_id,
        "booking_number": order_id.map(booking_number),
        "from_email": from_email,
        "subject": subject,
        "match_method": method,
        "status": status,
        "received_at": received,
        "files": files.iter().map(|(n, b)| json!({"filename": n, "bytes": b})).collect::<Vec<_>>(),
    }))
}

/// Store one reply. Matched → the files land on that booking and its ad is RECEIVED (which also
/// stops the reminders). Unmatched → it waits in "Needs sorting" with its files.
pub async fn ingest_reply(pool: &PgPool, key: &str, mail: AdInbound) -> Result<Value> {
    let cal: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, tenant_id FROM booking_calendars WHERE ad_inbound_key = $1")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    let (calendar_id, tenant) = cal.ok_or(BookingError::NotFound("that reply address"))?;

    let from = clean_addr(&mail.from);
    if from.is_empty() {
        return Err(BookingError::invalid("the email has no sender address"));
    }
    let subject = crate::text_util::clip(mail.subject.trim(), 400).to_string();
    let body = crate::text_util::clip(mail.body.trim(), 8000).to_string();
    let mid = mail
        .message_id
        .as_deref()
        .map(|s| s.trim().trim_matches(|c| c == '<' || c == '>').to_string())
        .filter(|s| !s.is_empty());

    // The same delivery twice is ONE reply (a mail provider retries).
    if let Some(m) = mid.as_deref() {
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM booking_ad_replies WHERE tenant_id = $1 AND message_id = $2",
        )
        .bind(tenant)
        .bind(m)
        .fetch_optional(pool)
        .await?;
        if let Some(id) = existing {
            return reply_json(pool, id).await;
        }
    }

    let (order_id, method) = match_order(
        pool,
        calendar_id,
        &from,
        &subject,
        &body,
        mail.in_reply_to.as_deref(),
        mail.references.as_deref(),
    )
    .await?;

    let reply_id = Uuid::new_v4();
    let ins = sqlx::query(
        "INSERT INTO booking_ad_replies \
            (id, tenant_id, calendar_id, order_id, from_email, subject, body, message_id, \
             in_reply_to, references_hdr, match_method, status, matched_at) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11, \
                 CASE WHEN $4::uuid IS NULL THEN 'needs_sorting' ELSE 'matched' END, \
                 CASE WHEN $4::uuid IS NULL THEN NULL ELSE now() END) \
         ON CONFLICT DO NOTHING",
    )
    .bind(reply_id)
    .bind(tenant)
    .bind(calendar_id)
    .bind(order_id)
    .bind(&from)
    .bind(&subject)
    .bind(&body)
    .bind(mid.as_deref())
    .bind(mail.in_reply_to.as_deref())
    .bind(mail.references.as_deref())
    .bind(&method)
    .execute(pool)
    .await;
    if let Err(e) = ins {
        return Err(e.into());
    }
    if mid.is_some() {
        // A concurrent duplicate won the unique index — answer with the row that exists.
        let landed: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM booking_ad_replies WHERE id = $1")
                .bind(reply_id)
                .fetch_optional(pool)
                .await?;
        if landed.is_none() {
            let existing: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM booking_ad_replies WHERE tenant_id = $1 AND message_id = $2",
            )
            .bind(tenant)
            .bind(mid.as_deref())
            .fetch_optional(pool)
            .await?;
            if let Some(id) = existing {
                return reply_json(pool, id).await;
            }
        }
    }

    let mut refused: Vec<String> = mail.refused.clone();
    let mut saved = 0usize;
    for f in &mail.attachments {
        match sniff_ad_file(&f.bytes, &f.filename) {
            Some(kind) => {
                sqlx::query(
                    "INSERT INTO booking_ad_files \
                        (tenant_id, order_id, reply_id, source, message_id, filename, content_type, bytes, data) \
                     VALUES ($1,$2,$3,'email',$4,$5,$6,$7,$8)",
                )
                .bind(tenant)
                .bind(order_id)
                .bind(reply_id)
                .bind(mid.as_deref())
                .bind(&f.filename)
                .bind(kind)
                .bind(f.bytes.len() as i64)
                .bind(f.bytes.as_slice())
                .execute(pool)
                .await?;
                saved += 1;
            }
            None => refused.push(format!("{} is not a picture, a PDF or text", f.filename)),
        }
    }

    if let Some(oid) = order_id {
        // The ad arrived: RECEIVED stops the reminders (the tick only chases `waiting_for_ad`).
        mark_received(pool, oid, &body, Some("email")).await?;
    }

    let mut out = reply_json(pool, reply_id).await?;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("files_saved".to_string(), json!(saved));
        obj.insert("refused".to_string(), json!(refused));
    }
    Ok(out)
}

// ── the "Needs sorting" tray ────────────────────────────────────────────────────────────────────

pub async fn tray(pool: &PgPool, tenant: Uuid, calendar_id: Uuid) -> Result<Value> {
    let cal: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM booking_calendars WHERE id = $1 AND tenant_id = $2")
            .bind(calendar_id)
            .bind(tenant)
            .fetch_optional(pool)
            .await?;
    if cal.is_none() {
        return Err(BookingError::NotFound("calendar"));
    }
    let key = ensure_inbound_key(pool, calendar_id).await?;

    let rows: Vec<(Uuid, String, String, String, DateTime<Utc>, Vec<Uuid>)> = sqlx::query_as(
        "SELECT r.id, r.from_email, r.subject, r.body, r.received_at, \
                coalesce((SELECT array_agg(f.id) FROM booking_ad_files f WHERE f.reply_id = r.id), '{}') \
           FROM booking_ad_replies r \
          WHERE r.tenant_id = $1 AND r.calendar_id = $2 AND r.status = 'needs_sorting' \
          ORDER BY r.received_at DESC LIMIT 100",
    )
    .bind(tenant)
    .bind(calendar_id)
    .fetch_all(pool)
    .await?;

    let mut waiting: Vec<Value> = Vec::new();
    for (id, from_email, subject, body, received, _file_ids) in rows {
        let files: Vec<(String, i64)> = sqlx::query_as(
            "SELECT filename, bytes FROM booking_ad_files WHERE reply_id = $1 ORDER BY uploaded_at",
        )
        .bind(id)
        .fetch_all(pool)
        .await?;
        waiting.push(json!({
            "reply_id": id,
            "from_email": from_email,
            "subject": subject,
            "body_excerpt": crate::text_util::clip(&body, 400),
            "received_at": received,
            "files": files.iter().map(|(n, b)| json!({"filename": n, "bytes": b})).collect::<Vec<_>>(),
        }));
    }

    let orders: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT o.id, o.customer_name, o.customer_email, \
                coalesce((SELECT string_agg(DISTINCT coalesce(b.meta->>'ad_status',''), ',') \
                            FROM booking_bookings b WHERE b.order_id = o.id AND b.status <> 'cancelled'), '') \
           FROM booking_orders o \
          WHERE o.calendar_id = $1 AND o.tenant_id = $2 AND o.status <> 'cancelled' \
          ORDER BY o.created_at DESC LIMIT 200",
    )
    .bind(calendar_id)
    .bind(tenant)
    .fetch_all(pool)
    .await?;

    Ok(json!({
        "calendar_id": calendar_id,
        "inbound_address": inbound_url(&key),
        "needs_sorting": waiting,
        "orders": orders.iter().map(|(id, name, email, st)| json!({
            "order_id": id,
            "booking_number": booking_number(*id),
            "customer_name": name,
            "customer_email": email,
            "ad_status": st,
            "ad_label": status_label(ad_status_pick(st)),
        })).collect::<Vec<_>>(),
    }))
}

pub fn ad_status_pick(joined: &str) -> &str {
    let mut best = "";
    for part in joined.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if best.is_empty() || rank(p) >= rank(best) {
            best = p;
        }
    }
    best
}

/// A person says which booking an unsorted reply belongs to. This is the ONLY path from the tray to
/// a booking — the app never guesses on its own.
pub async fn assign_reply(
    pool: &PgPool,
    tenant: Uuid,
    reply_id: Uuid,
    order_id: Uuid,
    actor: &str,
) -> Result<Value> {
    let reply: Option<(Uuid, String, String)> = sqlx::query_as(
        "SELECT calendar_id, status, coalesce(order_id::text,'') FROM booking_ad_replies \
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(reply_id)
    .bind(tenant)
    .fetch_optional(pool)
    .await?;
    let Some((calendar_id, status, cur_order)) = reply else {
        return Err(BookingError::NotFound("reply"));
    };
    if status == "dismissed" {
        return Err(BookingError::conflict("this reply was dismissed"));
    }
    if status == "matched" && !cur_order.is_empty() && cur_order != order_id.to_string() {
        return Err(BookingError::conflict(
            "this reply is already on another booking",
        ));
    }
    let ok: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM booking_orders WHERE id = $1 AND tenant_id = $2 AND calendar_id = $3 \
            AND status <> 'cancelled'",
    )
    .bind(order_id)
    .bind(tenant)
    .bind(calendar_id)
    .fetch_optional(pool)
    .await?;
    if ok.is_none() {
        return Err(BookingError::NotFound("that booking on this calendar"));
    }

    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE booking_ad_files SET order_id = $2 WHERE reply_id = $1")
        .bind(reply_id)
        .bind(order_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE booking_ad_replies SET order_id = $2, status = 'matched', match_method = 'manual', \
                matched_at = now(), matched_by = $3 WHERE id = $1",
    )
    .bind(reply_id)
    .bind(order_id)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let body: String = sqlx::query_scalar("SELECT body FROM booking_ad_replies WHERE id = $1")
        .bind(reply_id)
        .fetch_optional(pool)
        .await?
        .unwrap_or_default();
    mark_received(pool, order_id, &body, Some("email")).await?;

    Ok(json!({
        "reply_id": reply_id,
        "order_id": order_id,
        "booking_number": booking_number(order_id),
        "status": "matched",
        "ad_status": "received",
        "ad_label": status_label("received"),
    }))
}

/// Throw an unsorted reply away (it is not a sponsor's ad). Its unrouted files go with it.
pub async fn dismiss_reply(
    pool: &PgPool,
    tenant: Uuid,
    reply_id: Uuid,
    actor: &str,
) -> Result<Value> {
    let r = sqlx::query(
        "UPDATE booking_ad_replies SET status = 'dismissed', matched_by = $3 \
          WHERE id = $1 AND tenant_id = $2 AND status = 'needs_sorting'",
    )
    .bind(reply_id)
    .bind(tenant)
    .bind(actor)
    .execute(pool)
    .await?;
    if r.rows_affected() == 0 {
        return Err(BookingError::NotFound("that unsorted reply"));
    }
    sqlx::query("DELETE FROM booking_ad_files WHERE reply_id = $1 AND order_id IS NULL")
        .bind(reply_id)
        .execute(pool)
        .await?;
    Ok(json!({"reply_id": reply_id, "status": "dismissed"}))
}

// ── the operator's decisions on one ad ──────────────────────────────────────────────────────────

async fn order_in_tenant(
    pool: &PgPool,
    tenant: Uuid,
    order_id: Uuid,
) -> Result<(String, Uuid, String, String, Uuid)> {
    let row: Option<(String, Uuid, String, String)> = sqlx::query_as(
        "SELECT status, calendar_id, customer_email, customer_name \
           FROM booking_orders WHERE id = $1 AND tenant_id = $2",
    )
    .bind(order_id)
    .bind(tenant)
    .fetch_optional(pool)
    .await?;
    let (status, calendar_id, email, name) = row.ok_or(BookingError::NotFound("order"))?;
    Ok((status, calendar_id, email, name, tenant))
}

pub async fn ad_action(
    pool: &PgPool,
    tenant: Uuid,
    order_id: Uuid,
    action: &str,
    note: &str,
    actor: &str,
) -> Result<Value> {
    let (ostatus, calendar_id, email, name, _t) = order_in_tenant(pool, tenant, order_id).await?;
    if ostatus == "cancelled" {
        return Err(BookingError::conflict("this booking was cancelled"));
    }
    let status = ad_status_of(pool, order_id).await?;
    let meta = order_meta(pool, order_id).await?;
    let note = crate::text_util::clip(note.trim(), 1000).to_string();
    let mut emailed = false;
    let new_status: String;

    match action {
        "being_designed" => {
            if matches!(status.as_str(), "approved" | "published") {
                return Err(BookingError::conflict(
                    "this ad is already approved — start a new ad only after the sponsor sends changes",
                ));
            }
            new_status = "being_designed".to_string();
            merge_meta(
                pool,
                order_id,
                &json!({
                    "ad_status": new_status,
                    "ad_design_by_us": true,
                    "ad_design_started_at": now_iso(),
                    "ad_missing": false,
                }),
            )
            .await?;
        }
        "send_to_sponsor" => {
            if !matches!(status.as_str(), "being_designed" | "design_needed") {
                return Err(BookingError::conflict(
                    "mark the ad as being designed first — the sponsor approves the design our team made",
                ));
            }
            if let Some(tok) = ad_mail::token_for(pool, order_id).await {
                let link = format!("https://{}/api/public/booking/ad/{}", ad_mail::base_url(), tok);
                let number = booking_number(order_id);
                let subject = format!("Please approve your ad — booking {number}");
                let body = format!(
                    "Hi {},\n\nWe have put your ad together. Please open this link and press \
                     Approve if it is right, or tell us what to change:\n{link}\n\n{}\n",
                    name.split_whitespace().next().unwrap_or("there"),
                    if note.is_empty() {
                        String::new()
                    } else {
                        format!("A note from our team: {note}\n")
                    }
                );
                if crate::email::send_plain_email(pool, tenant, &email, &subject, &body)
                    .await
                    .is_ok()
                {
                    emailed = true;
                }
            }
            new_status = "waiting_for_approval".to_string();
            merge_meta(
                pool,
                order_id,
                &json!({
                    "ad_status": new_status,
                    "ad_design_by_us": true,
                    "ad_approval_sent_at": now_iso(),
                    "ad_approval_note": note,
                    "ad_missing": false,
                }),
            )
            .await?;
        }
        "approve" => {
            let by_us = meta
                .get("ad_design_by_us")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let sponsor_ok = meta.get("ad_sponsor_approved_at").is_some();
            if by_us && !sponsor_ok {
                return Err(BookingError::conflict(
                    "our team designed this ad, so the sponsor has to approve it first",
                ));
            }
            if matches!(status.as_str(), "approved" | "published") {
                return Err(BookingError::conflict("this ad is already approved"));
            }
            if !matches!(status.as_str(), "received" | "sponsor_approved") {
                return Err(BookingError::conflict(format!(
                    "this ad cannot be approved yet — it is: {}",
                    status_label(&status)
                )));
            }
            new_status = "approved".to_string();
            merge_meta(
                pool,
                order_id,
                &json!({
                    "ad_status": new_status,
                    "ad_approved_at": now_iso(),
                    "ad_approved_by": actor,
                    "ad_approved_note": note,
                    "ad_missing": false,
                }),
            )
            .await?;
        }
        "decline" => {
            if matches!(status.as_str(), "approved" | "published") {
                return Err(BookingError::conflict(
                    "this ad is already approved — it cannot be sent back",
                ));
            }
            new_status = "declined".to_string();
            merge_meta(
                pool,
                order_id,
                &json!({
                    "ad_status": new_status,
                    "ad_declined_at": now_iso(),
                    "ad_declined_by": actor,
                    "ad_declined_note": note,
                }),
            )
            .await?;
            if !note.is_empty() {
                if let Some(tok) = ad_mail::token_for(pool, order_id).await {
                    let link =
                        format!("https://{}/api/public/booking/ad/{}", ad_mail::base_url(), tok);
                    let number = booking_number(order_id);
                    let subject = format!("Your ad needs a small change — booking {number}");
                    let body = format!(
                        "Hi {},\n\nThank you for sending your ad. Before it runs, please change \
                         this:\n\n{note}\n\nSend the new version here: {link}\n",
                        name.split_whitespace().next().unwrap_or("there")
                    );
                    emailed = crate::email::send_plain_email(pool, tenant, &email, &subject, &body)
                        .await
                        .is_ok();
                }
            }
        }
        "published" => {
            if status != "approved" {
                return Err(BookingError::conflict(
                    "approve the ad before marking it published",
                ));
            }
            new_status = "published".to_string();
            merge_meta(
                pool,
                order_id,
                &json!({"ad_status": new_status, "ad_published_at": now_iso()}),
            )
            .await?;
        }
        other => {
            return Err(BookingError::invalid(format!(
                "unknown action '{other}' — use being_designed, send_to_sponsor, approve, decline or published"
            )))
        }
    }
    let _ = calendar_id;

    Ok(json!({
        "order_id": order_id,
        "booking_number": booking_number(order_id),
        "status": new_status,
        "label": status_label(&new_status),
        "emailed": emailed,
    }))
}

/// Our team attaches the ad it made (the sponsor then approves it on their private page).
pub async fn add_design_file(
    pool: &PgPool,
    tenant: Uuid,
    order_id: Uuid,
    filename: &str,
    bytes: &[u8],
) -> Result<Value> {
    let (ostatus, _cal, _email, _name, _t) = order_in_tenant(pool, tenant, order_id).await?;
    if ostatus == "cancelled" {
        return Err(BookingError::conflict("this booking was cancelled"));
    }
    if bytes.len() > MAX_ATTACH {
        return Err(BookingError::invalid(format!(
            "{filename} is larger than 25 MB"
        )));
    }
    let Some(kind) = sniff_ad_file(bytes, filename) else {
        return Err(BookingError::invalid(format!(
            "{filename} is not a picture, a PDF or text"
        )));
    };
    let status = ad_status_of(pool, order_id).await?;
    if matches!(status.as_str(), "approved" | "published") {
        return Err(BookingError::conflict("this ad is already approved"));
    }
    sqlx::query(
        "INSERT INTO booking_ad_files \
            (tenant_id, order_id, source, filename, content_type, bytes, data) \
         VALUES ($1,$2,'design',$3,$4,$5,$6)",
    )
    .bind(tenant)
    .bind(order_id)
    .bind(filename)
    .bind(kind)
    .bind(bytes.len() as i64)
    .bind(bytes)
    .execute(pool)
    .await?;
    merge_meta(
        pool,
        order_id,
        &json!({
            "ad_status": "being_designed",
            "ad_design_by_us": true,
            "ad_missing": false,
        }),
    )
    .await?;
    Ok(
        json!({"order_id": order_id, "file": filename, "status": "being_designed", "label": status_label("being_designed")}),
    )
}

/// The sponsor's own answer to a design our team made: approve it, or say what to change.
pub async fn sponsor_decision(
    pool: &PgPool,
    token: &str,
    approve: bool,
    note: &str,
) -> Result<Value> {
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT o.id, c.tenant_id FROM booking_orders o JOIN booking_calendars c ON c.id = o.calendar_id \
          WHERE o.ad_form_token = $1",
    )
    .bind(token)
    .fetch_optional(pool)
    .await?;
    let (order_id, tenant) = row.ok_or(BookingError::NotFound("booking"))?;
    let _ = tenant;
    let status = ad_status_of(pool, order_id).await?;
    if status != "waiting_for_approval" {
        return Err(BookingError::conflict(format!(
            "there is no design waiting for your approval right now (it is: {})",
            status_label(&status)
        )));
    }
    let note = crate::text_util::clip(note.trim(), 1000).to_string();
    let new_status = if approve {
        "sponsor_approved"
    } else {
        "being_designed"
    };
    let patch = if approve {
        json!({"ad_status": new_status, "ad_sponsor_approved_at": now_iso(), "ad_sponsor_note": note})
    } else {
        json!({"ad_status": new_status, "ad_sponsor_note": note, "ad_sponsor_change_at": now_iso()})
    };
    merge_meta(pool, order_id, &patch).await?;
    Ok(json!({
        "order_id": order_id,
        "status": new_status,
        "label": status_label(new_status),
        "approved": approve,
    }))
}

/// NO AD BY THE DEADLINE — the three choices a person makes (card 19):
///   * `basic_details` — run it on what we have (business name, web link, their words);
///   * `next_date` — move the booking to the next open date and start the ad clock again;
///   * `refund` — record the refund request and, when asked, open the placement again.
pub async fn missing_choice(
    pool: &PgPool,
    tenant: Uuid,
    order_id: Uuid,
    choice: &str,
    release_spot: bool,
    actor: &str,
) -> Result<Value> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT status, manage_token FROM booking_orders WHERE id = $1 AND tenant_id = $2",
    )
    .bind(order_id)
    .bind(tenant)
    .fetch_optional(pool)
    .await?;
    let (ostatus, manage_token) = row.ok_or(BookingError::NotFound("order"))?;
    if ostatus == "cancelled" {
        return Err(BookingError::conflict("this booking was cancelled"));
    }
    let status = ad_status_of(pool, order_id).await?;
    if status != "waiting_for_ad" {
        return Err(BookingError::conflict(format!(
            "only a booking still waiting for its ad needs this choice (it is: {})",
            status_label(&status)
        )));
    }
    let mut out = json!({"order_id": order_id, "choice": choice});
    match choice {
        "basic_details" => {
            merge_meta(
                pool,
                order_id,
                &json!({
                    "ad_status": "approved",
                    "ad_use_basic_details": true,
                    "ad_approved_at": now_iso(),
                    "ad_approved_by": actor,
                    "ad_missing": false,
                    "ad_missing_choice": "basic_details",
                }),
            )
            .await?;
            out["status"] = json!("approved");
            out["label"] = json!(status_label("approved"));
        }
        "next_date" => {
            let b: Option<(Uuid, Uuid, DateTime<Utc>)> = sqlx::query_as(
                "SELECT id, resource_id, starts_at FROM booking_bookings \
                  WHERE order_id = $1 AND status <> 'cancelled' ORDER BY starts_at LIMIT 1",
            )
            .bind(order_id)
            .fetch_optional(pool)
            .await?;
            let (booking_id, resource_id, starts) =
                b.ok_or_else(|| BookingError::conflict("this booking has no open date to move"))?;
            let next: Option<Uuid> = sqlx::query_scalar(
                "SELECT s.id FROM booking_slots s \
                  WHERE s.resource_id = $1 AND s.status = 'open' AND s.starts_at > $2 \
                    AND s.capacity > COALESCE((SELECT SUM(b.quantity) FROM booking_bookings b \
                          WHERE b.slot_id = s.id \
                            AND (b.status = 'confirmed' \
                                 OR (b.status = 'held' AND b.hold_expires_at > now()))), 0) \
                  ORDER BY s.starts_at LIMIT 1",
            )
            .bind(resource_id)
            .bind(starts)
            .fetch_optional(pool)
            .await?;
            let slot_id = next.ok_or_else(|| {
                BookingError::conflict(
                    "no open date after this one — add dates to the calendar or pick another choice",
                )
            })?;
            service::manage_reschedule(pool, &manage_token, booking_id, Some(slot_id), None, None)
                .await?;
            // A new date is a new ad deadline: clear the old flags so the reminders run again.
            sqlx::query(
                "UPDATE booking_bookings SET meta = \
                    (coalesce(meta,'{}'::jsonb) - 'ad_rem2' - 'ad_remdue' - 'ad_missing' - 'ad_missing_alerted') \
                    || $2 WHERE order_id = $1 AND status <> 'cancelled'",
            )
            .bind(order_id)
            .bind(json!({
                "ad_status": "waiting_for_ad",
                "ad_missing_choice": "next_date",
                "ad_moved_at": now_iso(),
                "ad_moved_by": actor,
            }))
            .execute(pool)
            .await?;
            out["status"] = json!("waiting_for_ad");
            out["label"] = json!(status_label("waiting_for_ad"));
        }
        "refund" => {
            merge_meta(
                pool,
                order_id,
                &json!({
                    "ad_missing_choice": "refund",
                    "ad_refund_requested_at": now_iso(),
                    "ad_refund_by": actor,
                    "ad_refund_release_spot": release_spot,
                    "ad_missing": false,
                }),
            )
            .await?;
            if release_spot {
                service::cancel_order(pool, order_id, Some(tenant)).await?;
            }
            out["status"] = json!("refund");
            out["label"] = json!(if release_spot {
                "Refund requested — placement is open again"
            } else {
                "Refund requested — placement still held"
            });
        }
        other => {
            return Err(BookingError::invalid(format!(
                "unknown choice '{other}' — use basic_details, next_date or refund"
            )))
        }
    }
    Ok(out)
}

/// The due-date reminder found nothing: flag the booking on the slot board and alert the team once.
/// Returns true when a fresh alert was queued.
pub async fn flag_missing(pool: &PgPool, tenant: Uuid, order_id: Uuid) -> bool {
    let meta = match order_meta(pool, order_id).await {
        Ok(m) => m,
        Err(_) => return false,
    };
    if meta.get("ad_missing_alerted").and_then(|v| v.as_bool()) == Some(true) {
        return false;
    }
    let _ = merge_meta(
        pool,
        order_id,
        &json!({"ad_missing": true, "ad_missing_alerted": true, "ad_missing_at": now_iso()}),
    )
    .await;
    let row: Option<(String, String, Uuid, Value)> = sqlx::query_as(
        "SELECT o.customer_name, o.customer_email, o.calendar_id, coalesce(c.settings->'ad_mail','{}'::jsonb) \
           FROM booking_orders o JOIN booking_calendars c ON c.id = o.calendar_id WHERE o.id = $1",
    )
    .bind(order_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let Some((name, _email, calendar_id, cfg)) = row else {
        return false;
    };
    let mut recips: Vec<String> = sqlx::query_scalar(
        "SELECT email FROM booking_notify_emails WHERE calendar_id = $1 AND is_active",
    )
    .bind(calendar_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    if recips.is_empty() {
        if let Some(to) = cfg.get("to").and_then(|v| v.as_str()) {
            if !to.trim().is_empty() {
                recips.push(to.trim().to_string());
            }
        }
    }
    let number = booking_number(order_id);
    let subject = format!("No ad yet for booking {number} — choose what to do");
    let body = format!(
        "The ad for {name} (booking {number}) was due today and nothing has arrived.\n\n\
         Open the calendar's Slot board and pick one:\n\
         - run it on the basic details (business name, web link, their words),\n\
         - move the booking to the next open date, or\n\
         - refund it (and choose whether the placement opens again).\n"
    );
    let mut sent = false;
    for to in recips {
        if crate::email::send_plain_email(pool, tenant, &to, &subject, &body)
            .await
            .is_ok()
        {
            sent = true;
        }
    }
    sent
}

// ── HTTP handlers ───────────────────────────────────────────────────────────────────────────────

pub async fn get_tray(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(calendar_id): Path<Uuid>,
) -> Result<Json<Value>> {
    Ok(Json(tray(&pool, t.0, calendar_id).await?))
}

pub async fn post_assign(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(reply_id): Path<Uuid>,
    Extension(claims): Extension<crate::auth::models::Claims>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let order_id = body
        .get("order_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| {
            BookingError::invalid("say which booking this reply belongs to (order_id)")
        })?;
    Ok(Json(
        assign_reply(&pool, t.0, reply_id, order_id, &claims.sub).await?,
    ))
}

pub async fn post_dismiss(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(reply_id): Path<Uuid>,
    Extension(claims): Extension<crate::auth::models::Claims>,
) -> Result<Json<Value>> {
    Ok(Json(
        dismiss_reply(&pool, t.0, reply_id, &claims.sub).await?,
    ))
}

pub async fn post_ad_action(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(order_id): Path<Uuid>,
    Extension(claims): Extension<crate::auth::models::Claims>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let action = body
        .get("action")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BookingError::invalid("say what to do (action)"))?;
    let note = body.get("note").and_then(|v| v.as_str()).unwrap_or("");
    Ok(Json(
        ad_action(&pool, t.0, order_id, action, note, &claims.sub).await?,
    ))
}

pub async fn post_missing_choice(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(order_id): Path<Uuid>,
    Extension(claims): Extension<crate::auth::models::Claims>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let choice = body
        .get("choice")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BookingError::invalid("say what to do (choice)"))?;
    let release = body
        .get("release_spot")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Ok(Json(
        missing_choice(&pool, t.0, order_id, choice, release, &claims.sub).await?,
    ))
}

pub async fn post_design_file(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(order_id): Path<Uuid>,
    mut multipart: Multipart,
) -> Result<Json<Value>> {
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| BookingError::invalid(format!("the file could not be read: {e}")))?
    {
        if let Some(filename) = field.file_name().map(|s| s.to_string()) {
            let bytes = field
                .bytes()
                .await
                .map_err(|e| BookingError::invalid(format!("the file could not be read: {e}")))?;
            return Ok(Json(
                add_design_file(&pool, t.0, order_id, &filename, bytes.as_ref()).await?,
            ));
        }
    }
    Err(BookingError::invalid("add the design as a file"))
}

/// `POST /api/public/booking/ad-reply/:key` — a mail provider hands us one reply.
///
/// The key in the path is the credential (one calendar only, unguessable, never shown to a buyer).
/// Accepts Mailgun's multipart/form post, a plain URL-encoded form, or JSON with base64 files.
pub async fn public_ad_reply(
    State(pool): State<PgPool>,
    Path(key): Path<String>,
    req: axum::extract::Request,
) -> Result<Json<Value>> {
    let ct = req
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let mail = if ct.starts_with("multipart/form-data") {
        read_multipart(req).await?
    } else {
        let bytes = axum::body::to_bytes(req.into_body(), 40 * 1024 * 1024)
            .await
            .map_err(|e| BookingError::invalid(format!("the message could not be read: {e}")))?;
        if ct.starts_with("application/json") {
            read_json(&bytes)?
        } else {
            read_form(&bytes)?
        }
    };
    Ok(Json(ingest_reply(&pool, &key, mail).await?))
}

/// `POST /api/public/booking/ad/:token/decision` — the sponsor approves the design (or asks for a
/// change) on their own private page. Form post from that page, or JSON.
pub async fn public_ad_decision(
    State(pool): State<PgPool>,
    Path(token): Path<String>,
    req: axum::extract::Request,
) -> Result<Json<Value>> {
    let pairs = read_pairs(req).await?;
    let truthy = |v: &str| {
        matches!(
            v.trim().to_lowercase().as_str(),
            "1" | "true" | "yes" | "on" | "approve"
        )
    };
    let approve = pairs
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("approve") && truthy(v));
    let decline = pairs
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("decline") && truthy(v));
    let note = pairs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("note"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    if !approve && !decline {
        return Err(BookingError::invalid("say approve=1 or decline=1"));
    }
    Ok(Json(
        sponsor_decision(&pool, &token, approve && !decline, &note).await?,
    ))
}

fn read_json(bytes: &[u8]) -> Result<AdInbound> {
    let v: Value = serde_json::from_slice(bytes)
        .map_err(|e| BookingError::invalid(format!("the message is not valid JSON: {e}")))?;
    let s =
        |k: &str| -> Option<String> { v.get(k).and_then(|x| x.as_str()).map(|x| x.to_string()) };
    let mut mail = AdInbound {
        from: s("from").or_else(|| s("sender")).unwrap_or_default(),
        subject: s("subject").unwrap_or_default(),
        body: s("body")
            .or_else(|| s("body-plain"))
            .or_else(|| s("text"))
            .unwrap_or_default(),
        message_id: s("message_id").or_else(|| s("message-id")),
        in_reply_to: s("in_reply_to").or_else(|| s("in-reply-to")),
        references: s("references"),
        ..Default::default()
    };
    if let Some(list) = v.get("attachments").and_then(|x| x.as_array()) {
        for a in list {
            let filename = a
                .get("filename")
                .and_then(|x| x.as_str())
                .unwrap_or("attachment")
                .to_string();
            let b64 = a
                .get("content_base64")
                .or_else(|| a.get("content"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            match base64::engine::general_purpose::STANDARD.decode(b64) {
                Ok(bytes) if bytes.len() <= MAX_ATTACH => mail.attachments.push(ad_mail::AdFile {
                    filename,
                    content_type: String::new(),
                    bytes,
                }),
                Ok(_) => mail
                    .refused
                    .push(format!("{filename} is larger than 25 MB")),
                Err(_) => mail
                    .refused
                    .push(format!("{filename} could not be decoded")),
            }
        }
    }
    Ok(mail)
}

fn form_pairs(bytes: &[u8]) -> Result<Vec<(String, String)>> {
    serde_urlencoded::from_bytes::<Vec<(String, String)>>(bytes)
        .map_err(|e| BookingError::invalid(format!("the message could not be read: {e}")))
}

fn read_form(bytes: &[u8]) -> Result<AdInbound> {
    let pairs = form_pairs(bytes)?;
    let mut mail = AdInbound::default();
    for (k, v) in pairs {
        match k.to_lowercase().as_str() {
            "from" | "sender" => mail.from = v,
            "subject" => mail.subject = v,
            "body-plain" | "stripped-text" | "text" | "body" => {
                if mail.body.is_empty() {
                    mail.body = v;
                }
            }
            "message-id" | "message_id" => mail.message_id = Some(v),
            "in-reply-to" | "in_reply_to" => mail.in_reply_to = Some(v),
            "references" => mail.references = Some(v),
            _ => {}
        }
    }
    Ok(mail)
}

async fn read_multipart(req: axum::extract::Request) -> Result<AdInbound> {
    let mut mp = Multipart::from_request(req, &())
        .await
        .map_err(|e| BookingError::invalid(format!("the message could not be read: {e}")))?;
    let mut mail = AdInbound::default();
    while let Some(field) = mp
        .next_field()
        .await
        .map_err(|e| BookingError::invalid(format!("the message could not be read: {e}")))?
    {
        let name = field.name().unwrap_or("").to_lowercase();
        if let Some(fname) = field.file_name().map(|s| s.to_string()) {
            let bytes = field.bytes().await.map_err(|e| {
                BookingError::invalid(format!("an attachment could not be read: {e}"))
            })?;
            if bytes.len() > MAX_ATTACH {
                mail.refused.push(format!("{fname} is larger than 25 MB"));
                continue;
            }
            mail.attachments.push(ad_mail::AdFile {
                filename: fname,
                content_type: String::new(),
                bytes: bytes.to_vec(),
            });
            continue;
        }
        let text = field.text().await.unwrap_or_default();
        match name.as_str() {
            "from" | "sender" => mail.from = text,
            "subject" => mail.subject = text,
            "body-plain" | "stripped-text" | "text" | "body" => {
                if mail.body.is_empty() {
                    mail.body = text;
                }
            }
            "message-id" | "message_id" => mail.message_id = Some(text),
            "in-reply-to" | "in_reply_to" => mail.in_reply_to = Some(text),
            "references" => mail.references = Some(text),
            _ => {}
        }
    }
    Ok(mail)
}

async fn read_pairs(req: axum::extract::Request) -> Result<Vec<(String, String)>> {
    let ct = req
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024)
        .await
        .map_err(|e| BookingError::invalid(format!("the answer could not be read: {e}")))?;
    if ct.starts_with("application/json") {
        let v: Value = serde_json::from_slice(&bytes)
            .map_err(|e| BookingError::invalid(format!("the answer is not valid JSON: {e}")))?;
        let mut out = Vec::new();
        if let Some(obj) = v.as_object() {
            for (k, val) in obj {
                let s = match val {
                    Value::String(s) => s.clone(),
                    Value::Bool(b) => b.to_string(),
                    other => other.to_string(),
                };
                out.push((k.clone(), s));
            }
        }
        Ok(out)
    } else {
        form_pairs(&bytes)
    }
}
