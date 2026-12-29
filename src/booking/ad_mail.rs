//! `ad_mail` — CARD 19: what a sponsor is asked to send after paying for a placement.
//!
//! The calendar's own "After booking" settings decide the wording, the address ads go to, how many
//! days before the issue the ad is due, and HOW a sponsor may send it: by email, by the private
//! upload form, or both ("email or upload form" is the default). The instruction email changes to
//! match that choice — an "email only" calendar never shows a form link, and a "form only" calendar
//! carries no reply instructions.
//!
//! The private link is one long random code per ORDER: it opens only that booking, needs no login,
//! and can be turned off. Files are stored in the database (the same decision `image_store` and the
//! media library made), sniffed by their bytes, never by the name they were sent with.

use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// One file a sponsor sends. The bytes are the truth; `content_type` is what the BYTES are.
pub struct AdFile {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

fn fmt_day(at: DateTime<Utc>, tz: chrono_tz::Tz) -> String {
    at.with_timezone(&tz).format("%a, %b %-d").to_string()
}

/// The booking number a sponsor can quote: the first eight characters of the order id, upper case.
pub fn booking_number(order_id: Uuid) -> String {
    let hex = order_id.simple().to_string();
    hex.chars().take(8).collect::<String>().to_uppercase()
}

fn str_of(cfg: &Value, key: &str) -> String {
    cfg.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

/// "How to send it" — the one line that must never contradict the calendar's choice.
fn how_block(mode: &str, ads_email: &str, link: &str, number: &str) -> String {
    match mode {
        "email" => format!(
            "Reply to this email with your files, or write to {ads_email}. Please keep booking number {number} in the subject."
        ),
        "form" => format!("Use this form: {link}"),
        _ => format!(
            "Send it either way:\n- Reply to this email with your files, or\n- Use this form: {link}"
        ),
    }
}

/// Compose the instruction email. Pure: no database, no clock beyond the caller's dates.
pub fn compose(
    cfg: &Value,
    customer_name: &str,
    order_id: Uuid,
    calendar_name: &str,
    tz: chrono_tz::Tz,
    lines: &[(String, DateTime<Utc>, String)],
    link: &str,
) -> (String, String) {
    let mode = match str_of(cfg, "mode").as_str() {
        "email" => "email",
        "form" => "form",
        _ => "both",
    };
    let ads_email = str_of(cfg, "to");
    let due_days = cfg
        .get("due_days")
        .and_then(|v| v.as_i64())
        .unwrap_or(2)
        .clamp(0, 60);
    let number = booking_number(order_id);
    let first_name = customer_name
        .split_whitespace()
        .next()
        .unwrap_or("there")
        .to_string();
    let slot = lines
        .first()
        .map(|l| l.0.clone())
        .unwrap_or_else(|| "sponsor".to_string());
    let date = lines.first().map(|l| fmt_day(l.1, tz)).unwrap_or_default();
    let due = lines
        .first()
        .map(|l| l.1 - Duration::days(due_days))
        .map(|d| fmt_day(d, tz))
        .unwrap_or_default();
    let what_to_send = lines
        .iter()
        .map(|(name, at, need)| format!("- {} on {}: {}", name, fmt_day(*at, tz), need))
        .collect::<Vec<_>>()
        .join("\n");

    let subject_tpl = {
        let s = str_of(cfg, "subject");
        if s.is_empty() {
            "What to send for your [Slot] ad, booking [Booking number]".to_string()
        } else {
            s
        }
    };
    let body_tpl = {
        let b = str_of(cfg, "body");
        if b.is_empty() {
            let mut t = String::new();
            t.push_str("Hi [First name],\n\n");
            t.push_str("Thank you! Your [Slot] spot on [Date] is confirmed.\n\n");
            t.push_str("Here is what we need by [Due date]:\n[What to send]\n\n");
            t.push_str("[How to send it]\n\n");
            t.push_str("No design? No problem. Send your logo, your web link and a sentence or two about your offer. We'll put the ad together and send it to you to approve.\n\n");
            t.push_str("[Your business]");
            t
        } else {
            b
        }
    };

    let how = how_block(mode, &ads_email, link, &number);
    let fill = |text: &str| -> String {
        text.replace("[First name]", &first_name)
            .replace("[Slot]", &slot)
            .replace("[Date]", &date)
            .replace("[Due date]", &due)
            .replace("[What to send]", &what_to_send)
            .replace("[How to send it]", &how)
            .replace("[Ad email]", &ads_email)
            .replace("[Booking number]", &number)
            .replace("[Your business]", calendar_name)
    };
    (fill(&subject_tpl), fill(&body_tpl))
}

/// The calendar's ad-mail settings, or None when this calendar does not ask for an ad at all.
pub async fn config(pool: &PgPool, calendar_id: Uuid) -> Option<(String, Value)> {
    let row: Option<(String, Value)> = sqlx::query_as(
        "SELECT kind::text, coalesce(settings->'ad_mail', '{}'::jsonb) FROM booking_calendars WHERE id = $1",
    )
    .bind(calendar_id)
    .fetch_optional(pool)
    .await
    .ok()?;
    let (kind, cfg) = row?;
    if kind != "inventory" {
        return None;
    }
    let mode = str_of(&cfg, "mode");
    if mode.is_empty() {
        return None;
    }
    Some((mode, cfg))
}

/// The private code for an order, minted once and kept.
pub async fn token_for(pool: &PgPool, order_id: Uuid) -> Option<String> {
    let existing: Option<Option<String>> =
        sqlx::query_scalar("SELECT ad_form_token FROM booking_orders WHERE id = $1")
            .bind(order_id)
            .fetch_optional(pool)
            .await
            .ok()?;
    if let Some(Some(tok)) = existing {
        return Some(tok);
    }
    let fresh: String = sqlx::query_scalar(
        "UPDATE booking_orders SET ad_form_token = coalesce(ad_form_token, $2) WHERE id = $1 RETURNING ad_form_token",
    )
    .bind(order_id)
    .bind(format!("ad_{}", Uuid::new_v4().simple()))
    .fetch_optional(pool)
    .await
    .ok()??;
    Some(fresh)
}

/// The lines a sponsor's ad covers: position name, when it runs, and what to send for it.
pub async fn lines_of(pool: &PgPool, order_id: Uuid) -> Vec<(String, DateTime<Utc>, String)> {
    sqlx::query_as(
        "SELECT r.name, b.starts_at,
                coalesce(nullif(r.metadata->>'need',''), nullif(r.description,''), 'your logo, your words and your web link')
           FROM booking_bookings b JOIN booking_resources r ON r.id = b.resource_id
          WHERE b.order_id = $1 AND b.status <> 'cancelled' ORDER BY b.starts_at",
    )
    .bind(order_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

pub fn base_url() -> String {
    std::env::var("APP_DOMAIN")
        .or_else(|_| std::env::var("BOOKING_PUBLIC_HOST"))
        .unwrap_or_else(|_| "coreswiftcrm.com".to_string())
}

/// Send the ad instructions for a confirmed order, and mark every booking "waiting for ad".
pub async fn send_for_order(pool: &PgPool, tenant_id: Uuid, order_id: Uuid) {
    let Some((calendar_id, to_email, customer_name, tz_name, calendar_name)): Option<(
        Uuid,
        String,
        String,
        String,
        String,
    )> = sqlx::query_as(
        "SELECT o.calendar_id, o.customer_email, o.customer_name, c.timezone, c.name
           FROM booking_orders o JOIN booking_calendars c ON c.id = o.calendar_id
          WHERE o.id = $1",
    )
    .bind(order_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten() else {
        return;
    };

    let Some((mode, cfg)) = config(pool, calendar_id).await else {
        return;
    };
    let lines = lines_of(pool, order_id).await;
    if lines.is_empty() {
        return;
    }
    let link = match token_for(pool, order_id).await {
        Some(tok) => format!("https://{}/api/public/booking/ad/{}", base_url(), tok),
        None => String::new(),
    };
    if (mode == "form" || mode == "both") && link.is_empty() {
        tracing::warn!(order = %order_id, "booking ad mail: no private link could be minted");
        return;
    }
    let tz: chrono_tz::Tz = tz_name.parse().unwrap_or(chrono_tz::UTC);
    let (subject, body) = compose(
        &cfg,
        &customer_name,
        order_id,
        &calendar_name,
        tz,
        &lines,
        &link,
    );

    let outbound_id = match crate::email::send_plain_email_tracked(
        pool, tenant_id, &to_email, &subject, &body,
    )
    .await
    {
        Ok(id) => id,
        Err(e) => {
            tracing::warn!(order = %order_id, error = %e, "booking ad mail: could not be queued");
            return;
        }
    };
    // REMEMBER WHAT THE INSTRUCTIONS WENT OUT AS (card 19): a reply is matched to this booking by
    // the email THREAD first, so the order keeps the queued message id
    // (`outbound_messages.message_id` becomes the provider's Message-Id once it is sent).
    let _ = sqlx::query("UPDATE booking_orders SET ad_mail_outbound_id = $2 WHERE id = $1")
        .bind(order_id)
        .bind(outbound_id)
        .execute(pool)
        .await;
    // The calendar's own reply address (minted once) — replies arrive there.
    let _ = super::ad_flow::ensure_inbound_key(pool, calendar_id).await;
    // Every booking on this order now waits for its ad; the slot board reads this.
    let _ = sqlx::query(
        "UPDATE booking_bookings SET meta = coalesce(meta, '{}'::jsonb) || jsonb_build_object('ad_status', 'waiting_for_ad')
          WHERE order_id = $1 AND status <> 'cancelled'",
    )
    .bind(order_id)
    .execute(pool)
    .await;
    tracing::info!(order = %order_id, mode = %mode, "booking ad instructions queued");
}

/// What the private page shows: this order's positions, dates and what to send. Never prices,
/// never anyone else's booking.
pub async fn page_data(pool: &PgPool, token: &str) -> Option<Value> {
    let row: Option<(Uuid, Uuid, String, String, Option<String>)> = sqlx::query_as(
        "SELECT o.id, c.tenant_id, o.customer_name, c.timezone, (SELECT string_agg(distinct (b.meta->>'ad_status'), ',')
            FROM booking_bookings b WHERE b.order_id = o.id)
           FROM booking_orders o JOIN booking_calendars c ON c.id = o.calendar_id
          WHERE o.ad_form_token = $1",
    )
    .bind(token)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let (order_id, _tenant, customer_name, tz_name, status) = row?;
    let tz: chrono_tz::Tz = tz_name.parse().unwrap_or(chrono_tz::UTC);
    let lines = lines_of(pool, order_id).await;
    let files: Vec<(String, i64, String)> = sqlx::query_as(
        "SELECT filename, bytes, coalesce(source,'upload') FROM booking_ad_files WHERE order_id = $1 ORDER BY uploaded_at DESC",
    )
    .bind(order_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let status_s = status.clone().unwrap_or_default();
    let can_upload = !status_s
        .split(',')
        .any(|x| matches!(x.trim(), "approved" | "published"));
    // CARD 19 — our team designed it, so the SPONSOR approves it here before it can run.
    let needs_approval = status_s
        .split(',')
        .any(|x| x.trim() == "waiting_for_approval");
    Some(json!({
        "booking_number": booking_number(order_id),
        "name": customer_name,
        "status": status_s,
        "status_label": super::ad_flow::status_label(
            super::ad_flow::ad_status_pick(&status_s)
        ),
        "needs_approval": needs_approval,
        "can_upload": can_upload,
        "lines": lines.iter().map(|(n, at, need)| json!({ "slot": n, "date": fmt_day(*at, tz), "what_to_send": need })).collect::<Vec<_>>(),
        "files": files.iter().map(|(n, b, src)| json!({ "filename": n, "bytes": b, "source": src })).collect::<Vec<_>>(),
    }))
}

/// Sniff the real type. A renamed program file is refused even when its name ends in .jpg.
pub fn sniff_ad_file(bytes: &[u8], filename: &str) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"%PDF") {
        return Some("application/pdf");
    }
    // Plain text: no NUL bytes and it reads as UTF-8. The NAME never decides.
    if !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() && filename.len() < 200 {
        return Some("text/plain");
    }
    None
}

/// CARD 19 — THE REMINDERS. If nothing has arrived, the sponsor is emailed 2 days before the ad is
/// due and again on the due date, and then a call task is raised; the moment the ad arrives
/// (`ad_status` leaves `waiting_for_ad`) nothing more is sent. Service messages: not a sales cadence.
///
/// Called once per reminder tick, beside the booking reminders. The two flags live on the booking's
/// own meta so a restart or a second instance cannot send the same reminder twice.
pub async fn run_ad_reminders(pool: &PgPool) -> usize {
    type Row = (
        Uuid,
        Uuid,
        String,
        String,
        Value,
        String,
        DateTime<Utc>,
        bool,
        bool,
    );
    let rows: Vec<Row> = match sqlx::query_as(
        "SELECT o.id, c.tenant_id, o.customer_email, o.customer_name,
                coalesce(c.settings->'ad_mail','{}'::jsonb), c.timezone,
                min(b.starts_at),
                coalesce(bool_or(b.meta ? 'ad_rem2'), false),
                coalesce(bool_or(b.meta ? 'ad_remdue'), false)
           FROM booking_orders o
           JOIN booking_calendars c ON c.id = o.calendar_id
           JOIN booking_bookings b ON b.order_id = o.id AND b.status <> 'cancelled'
          WHERE o.status = 'confirmed' AND c.kind = 'inventory'
          GROUP BY o.id, c.tenant_id, o.customer_email, o.customer_name, c.settings, c.timezone
         HAVING coalesce(max(b.meta->>'ad_status'), '') = 'waiting_for_ad'",
    )
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "ad reminders: could not read waiting bookings");
            return 0;
        }
    };

    let mut sent = 0usize;
    let today_utc = Utc::now();
    for (order_id, tenant_id, email, name, cfg, tz_name, first_at, rem2, remdue) in rows {
        if !cfg.is_object() || str_of(&cfg, "mode").is_empty() {
            continue;
        }
        let due_days = cfg
            .get("due_days")
            .and_then(|v| v.as_i64())
            .unwrap_or(2)
            .clamp(0, 60);
        let tz: chrono_tz::Tz = tz_name.parse().unwrap_or(chrono_tz::UTC);
        let due = first_at - Duration::days(due_days);
        let today = today_utc.with_timezone(&tz).date_naive();
        let due_day = due.with_timezone(&tz).date_naive();
        let two_days_out = due_day - Duration::days(2);
        let stage = if !remdue && today >= due_day {
            Some(("ad_remdue", "Your ad is due today"))
        } else if !rem2 && today >= two_days_out && today < due_day {
            Some(("ad_rem2", "Your ad is due in 2 days"))
        } else {
            None
        };
        let Some((flag, heading)) = stage else {
            continue;
        };
        let lines = lines_of(pool, order_id).await;
        let number = booking_number(order_id);
        let slot = lines
            .first()
            .map(|l| l.0.clone())
            .unwrap_or_else(|| "sponsor".to_string());
        let when = lines.first().map(|l| fmt_day(l.1, tz)).unwrap_or_default();
        let need = lines
            .iter()
            .map(|(n, _, w)| format!("- {n}: {w}"))
            .collect::<Vec<_>>()
            .join("\n");
        let ads_email = str_of(&cfg, "to");
        let link = token_for(pool, order_id)
            .await
            .map(|t| format!("https://{}/api/public/booking/ad/{}", base_url(), t))
            .unwrap_or_default();
        let how = how_block(
            match str_of(&cfg, "mode").as_str() {
                "email" => "email",
                "form" => "form",
                _ => "both",
            },
            &ads_email,
            &link,
            &number,
        );
        let first_name = name
            .split_whitespace()
            .next()
            .unwrap_or("there")
            .to_string();
        let subject = format!("{heading}: {slot} for {when} (booking {number})");
        let body = format!(
            "Hi {first_name},\n\nWe haven't received your ad yet for {slot} on {when}.\n\nWhat we need:\n{need}\n\n{how}\n",
        );
        match crate::email::send_plain_email(pool, tenant_id, &email, &subject, &body).await {
            Ok(()) => {
                let _ = sqlx::query(
                    "UPDATE booking_bookings SET meta = coalesce(meta,'{}'::jsonb) || jsonb_build_object($2::text, true) WHERE order_id = $1 AND status <> 'cancelled'",
                )
                .bind(order_id)
                .bind(flag)
                .execute(pool)
                .await;
                // CARD 19 — the due-date reminder went out and nothing has arrived: flag the
                // booking on the slot board and alert the team, so a person can choose (run it on
                // the basic details, move to the next open date, or refund).
                if flag == "ad_remdue" {
                    let _ = super::ad_flow::flag_missing(pool, tenant_id, order_id).await;
                }
                sent += 1;
            }
            Err(e) => {
                tracing::warn!(order = %order_id, error = %e, "ad reminder could not be queued")
            }
        }
    }
    sent
}
