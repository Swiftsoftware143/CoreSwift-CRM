//! Send-time link rendering (kanban t_8c8bdba2).
//!
//! Every link in a queued email is rewritten, PER RECIPIENT, into a signed tracked redirect
//! (`<base>/t/<token>`). The token identifies the tenant, the contact, the exact `outbound_messages`
//! row, the destination and the tag(s) a click must apply — and carries no raw contact id.
//!
//! IT RUNS IN `providers::deliver`, THE ONE GATE EVERY EMAIL PASSES (the delivery worker, an
//! automation `send_email`, a campaign step, an inbox send), keyed by the `outbound_messages` row's
//! contact. That is deliberate: a send path cannot forget to track, and the signature/PS block that
//! the signature library appends at send time is wrapped like any other link. (It used to sit in the
//! worker only, which the automation, campaign and inbox paths never go through — kanban t_e7e0e030.)
//!
//! EXCLUSIONS ARE NON-NEGOTIABLE: unsubscribe, preference and opt-out links are never wrapped. They
//! must resolve even when tracking is broken, and a tracked unsubscribe URL would be a compliance
//! failure. Those links are also the ones the compliance footer appends AFTER this pass, so they are
//! excluded twice.
//!
//! A tracking failure NEVER fails the message: on any database/parse error the original bytes are
//! returned and a warning is logged.

use std::collections::HashMap;

use chrono::Utc;
use regex::Regex;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use super::token::{self, LinkPayload};

/// Path segments that mean "the recipient is opting out". Never tracked.
const OPT_OUT_NEEDLES: [&str; 7] = [
    "unsubscribe",
    "/opt-out",
    "/optout",
    "preferences",
    "manage-subscription",
    "list-manage",
    "email-settings",
];

/// The public base a tracked URL hangs off. `APP_DOMAIN` is the same knob the booking links use, so
/// a deployment that already points at its own apex needs no second setting.
fn public_base() -> String {
    let domain = std::env::var("APP_DOMAIN").unwrap_or_else(|_| "coreswiftcrm.com".to_string());
    let domain = domain.trim().trim_start_matches('.').trim_end_matches('.');
    format!("https://app.{domain}")
}

fn is_opt_out(url: &str) -> bool {
    let l = url.to_ascii_lowercase();
    OPT_OUT_NEEDLES.iter().any(|n| l.contains(n))
}

/// Is this destination a public booking page? (Card 19: the "Booking" link type — a click on it
/// identifies the recipient to the booking page, never by a raw id in the address.)
fn is_booking_url(url: &str) -> bool {
    let l = url.trim().to_ascii_lowercase();
    let without_scheme = l
        .strip_prefix("https://")
        .or_else(|| l.strip_prefix("http://"))
        .unwrap_or(&l);
    let (host, path) = match without_scheme.split_once('/') {
        Some((h, p)) => (h.to_string(), format!("/{p}")),
        None => (without_scheme.to_string(), String::new()),
    };
    let booking_base = std::env::var("BOOKING_PUBLIC_BASE")
        .ok()
        .map(|b| b.trim().trim_end_matches('/').to_ascii_lowercase())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "https://booking.coreswiftcrm.com".to_string());
    let base_host = booking_base
        .strip_prefix("https://")
        .or_else(|| booking_base.strip_prefix("http://"))
        .unwrap_or(&booking_base)
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();
    let on_booking_host = host == base_host || host.ends_with(".coreswiftcrm.com");
    let is_book_path = path.starts_with("/book/") || path == "/book" || path.starts_with("/b/");
    on_booking_host && is_book_path
}

/// A per-recipient signed tracked URL for ONE link, minted outside a rendered message body (the
/// SMS "send calendar link" text and anything else that composes its own short link). Same token
/// shape the email body uses, so a click is counted and tagged identically.
pub async fn signed_url_for(
    db: &PgPool,
    secret: &str,
    tenant_id: Uuid,
    contact_id: Uuid,
    msg_id: Uuid,
    url: &str,
    category: &str,
) -> Option<String> {
    let meta = link_for(db, tenant_id, url).await.ok()?;
    let base = public_base();
    let category = if !category.is_empty() {
        category.to_string()
    } else {
        meta.category.clone()
    };
    let token_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO link_tokens (id, tenant_id, tracked_link_id, contact_id, outbound_message_id) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(meta.id)
    .bind(contact_id)
    .bind(msg_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let payload = LinkPayload {
        t: tenant_id,
        c: contact_id,
        m: msg_id,
        l: meta.id,
        d: meta.destination.clone(),
        g: meta.tags.clone(),
        b: meta.label.clone(),
        k: token_id,
        z: meta.completion_tag,
        q: meta.completion_after,
        a: meta.automation_rule,
        cat: category,
        f: meta.bot_filter,
        x: 0,
    };
    Some(format!(
        "{}/t/{}",
        base,
        token::sign(secret, payload, Utc::now().timestamp())
    ))
}

/// Should this URL be wrapped at all?
fn trackable(url: &str, base: &str) -> bool {
    let t = url.trim();
    let l = t.to_ascii_lowercase();
    if !(l.starts_with("http://") || l.starts_with("https://")) {
        return false;
    }
    if is_opt_out(t) {
        return false;
    }
    // Never wrap one of our own redirects (a re-sent or quoted message).
    if l.starts_with(&format!("{base}/t/")) || l.contains("coreswiftcrm.com/t/") {
        return false;
    }
    true
}

fn hash_url(url: &str) -> String {
    let mut h = Sha256::new();
    h.update(url.trim().as_bytes());
    format!("{:x}", h.finalize())
}

fn generate_slug(length: usize) -> String {
    use rand::Rng;
    let charset: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut rng = rand::thread_rng();
    (0..length)
        .map(|_| {
            let idx = rng.gen_range(0..charset.len());
            charset[idx] as char
        })
        .collect()
}

fn label_for(url: &str) -> String {
    let s = url
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let s = s.split(['?', '#']).next().unwrap_or(s);
    let mut out = s.chars().take(120).collect::<String>();
    if out.is_empty() {
        out = "Link".to_string();
    }
    out
}

struct LinkMeta {
    id: Uuid,
    destination: String,
    tags: Vec<Uuid>,
    label: String,
    completion_tag: Option<Uuid>,
    completion_after: i32,
    automation_rule: Option<Uuid>,
    category: String,
    bot_filter: bool,
}

/// Find-or-create the ONE link row for this destination, and load what a click must do.
async fn link_for(db: &PgPool, tenant_id: Uuid, url: &str) -> Result<LinkMeta, sqlx::Error> {
    let hash = hash_url(url);
    let label = label_for(url);
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tracked_links (id, tenant_id, tag_id, slug, target_url, target_hash, label, link_kind)
           VALUES ($1, $2, NULL, $3, $4, $5, $6, 'custom')
           ON CONFLICT (tenant_id, target_hash) WHERE target_hash IS NOT NULL
           DO UPDATE SET target_url = EXCLUDED.target_url
           RETURNING id"#,
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(generate_slug(12))
    .bind(url.trim())
    .bind(&hash)
    .bind(&label)
    .fetch_one(db)
    .await?;

    // CARD 19 — the "Booking" link type: a booking-page destination is typed `booking` on first
    // sight, so the redirect knows to hand the booking page the recipient's prefill reference (and
    // the LinkClicked trigger's category filter sees it as a booking click).
    if is_booking_url(url) {
        let _ = sqlx::query(
            "UPDATE tracked_links SET category = 'booking'
              WHERE id = $1 AND tenant_id = $2 AND category = 'custom'",
        )
        .bind(id)
        .bind(tenant_id)
        .execute(db)
        .await;
    }

    // The row's own label wins over the derived one once an operator has named the link, and the
    // click behaviour (tags, completion tag, link automation) is snapshotted into the token.
    let row: Option<(
        Option<String>,
        Option<String>,
        Option<Uuid>,
        i32,
        Option<Uuid>,
        String,
        bool,
    )> = sqlx::query_as(
        "SELECT label, target_url, completion_tag_id, completion_after_clicks, automation_rule_id, \
                category, bot_filter \
           FROM tracked_links WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let (
        stored_label,
        destination,
        completion_tag,
        completion_after,
        automation_rule,
        category,
        bot_filter,
    ) = row.unwrap_or((None, None, None, 0, None, "custom".to_string(), true));
    let tags: Vec<Uuid> =
        sqlx::query_scalar("SELECT tag_id FROM tracked_link_tags WHERE tracked_link_id = $1")
            .bind(id)
            .fetch_all(db)
            .await?;

    Ok(LinkMeta {
        id,
        destination: destination.unwrap_or_else(|| url.trim().to_string()),
        tags,
        label: stored_label
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(label),
        completion_tag,
        completion_after,
        automation_rule,
        category,
        bot_filter,
    })
}

/// The workspace's own tracking host, when it has set one (tenants.settings->links->tracking_domain).
/// A host only — no scheme, no path, no whitespace — so a bad setting falls back to the fleet base.
async fn tenant_tracking_base(db: &PgPool, tenant_id: Uuid) -> Option<String> {
    let host: Option<String> = sqlx::query_scalar(
        "SELECT NULLIF(settings->'links'->>'tracking_domain', '') FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten();
    let h = host?.trim().to_ascii_lowercase();
    let ok = !h.is_empty()
        && h.len() <= 253
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':')
        && !h.starts_with('.')
        && !h.ends_with('.');
    if ok {
        Some(format!("https://{h}"))
    } else {
        tracing::warn!(tenant = %tenant_id, "ignoring an unusable tracking_domain setting");
        None
    }
}

struct Ctx<'a> {
    db: &'a PgPool,
    secret: &'a str,
    tenant_id: Uuid,
    contact_id: Uuid,
    msg_id: Uuid,
    base: String,
    now: i64,
    cache: HashMap<String, LinkMeta>,
}

impl Ctx<'_> {
    async fn tracked(&mut self, url: &str) -> Option<String> {
        let key = url.trim().to_string();
        if !self.cache.contains_key(&key) {
            let meta = link_for(self.db, self.tenant_id, &key).await.ok()?;
            self.cache.insert(key.clone(), meta);
        }
        let meta = self.cache.get(&key)?;
        // The per-recipient token ledger row (migration 321). A failure to write it never stops
        // tracking: the signed payload already carries everything the redirect needs.
        let token_id = match sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO link_tokens (id, tenant_id, tracked_link_id, contact_id, outbound_message_id) \
             VALUES ($1, $2, $3, $4, $5) RETURNING id",
        )
        .bind(Uuid::new_v4())
        .bind(self.tenant_id)
        .bind(meta.id)
        .bind(self.contact_id)
        .bind(self.msg_id)
        .fetch_optional(self.db)
        .await
        {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(tenant = %self.tenant_id, link = %meta.id, error = %e,
                    "link_tokens ledger row could not be written; tracking continues");
                None
            }
        };
        let payload = LinkPayload {
            t: self.tenant_id,
            c: self.contact_id,
            m: self.msg_id,
            l: meta.id,
            d: meta.destination.clone(),
            g: meta.tags.clone(),
            b: meta.label.clone(),
            k: token_id,
            z: meta.completion_tag,
            q: meta.completion_after,
            a: meta.automation_rule,
            cat: meta.category.clone(),
            f: meta.bot_filter,
            x: 0,
        };
        Some(format!(
            "{}/t/{}",
            self.base,
            token::sign(self.secret, payload, self.now)
        ))
    }
}

/// Decode the few HTML entities that can appear inside a URL written in an escaped text node
/// (`&amp;` is the common one: the plain-text body was escaped with `&` → `&amp;`). `&amp;` goes
/// LAST so an already-escaped `&amp;lt;` does not collapse into `<`.
fn decode_html_entities(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Re-escape a URL for an HTML attribute value.
fn escape_html_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Does this lowercased tag start with exactly `<name` (then a delimiter), so `<area>` is not `<a`?
fn starts_tag(low: &str, name: &str) -> bool {
    let Some(rest) = low.strip_prefix('<').and_then(|s| s.strip_prefix(name)) else {
        return false;
    };
    rest.is_empty()
        || matches!(
            rest.as_bytes()[0],
            b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/'
        )
}

/// Wrap bare `http(s)://` URLs that sit in HTML TEXT (not in an attribute) into tracked anchors.
///
/// Why (kanban t_e7e0e030): a plain-text body that gets a signature appended becomes an HTML body
/// (`<div …>{escaped}</div>{signature}`), and a URL the operator typed stays a bare string there —
/// no `href` for the pass above to rewrite. Measured live on an automation email: the message went
/// out with the raw destination and the click would have been untracked and untagged. Anchors the
/// template already has are left alone, and text inside `<a>`, `<script>` and `<style>` is skipped
/// so nothing is wrapped twice.
async fn linkify_text_nodes(ctx: &mut Ctx<'_>, html: &str) -> Option<String> {
    let tag_re = Regex::new(r"<[^>]*>").ok()?;
    let url_re = Regex::new(r#"https?://[^\s<>"']+"#).ok()?;

    // Tag / text segments in document order.
    let mut segments: Vec<(bool, usize, usize)> = Vec::new();
    let mut cursor = 0usize;
    for m in tag_re.find_iter(html) {
        if m.start() > cursor {
            segments.push((false, cursor, m.start()));
        }
        segments.push((true, m.start(), m.end()));
        cursor = m.end();
    }
    if cursor < html.len() {
        segments.push((false, cursor, html.len()));
    }

    let mut out = String::with_capacity(html.len() + 512);
    // The closing tag of the element whose text must be left alone (`<a>`, `<script>`, `<style>`).
    let mut skip: Option<&'static str> = None;

    for (is_tag, start, end) in segments {
        let seg = &html[start..end];
        if is_tag {
            let low = seg.to_ascii_lowercase();
            match skip {
                Some(close) => {
                    if low.starts_with(close) {
                        skip = None;
                    }
                }
                None => {
                    for name in ["a", "script", "style"] {
                        if starts_tag(&low, name) {
                            skip = Some(match name {
                                "a" => "</a>",
                                "script" => "</script>",
                                _ => "</style>",
                            });
                            break;
                        }
                    }
                }
            }
            out.push_str(seg);
            continue;
        }
        if skip.is_some() {
            out.push_str(seg);
            continue;
        }
        // A text node: wrap each bare URL (trailing sentence punctuation stays outside the link).
        let mut last = 0usize;
        for m in url_re.find_iter(seg) {
            let raw = m.as_str();
            let mut cut = raw.len();
            while cut > 0 {
                if matches!(
                    raw.as_bytes()[cut - 1],
                    b'.' | b',' | b';' | b':' | b'!' | b'?' | b')' | b']'
                ) {
                    cut -= 1;
                } else {
                    break;
                }
            }
            let shown = &raw[..cut];
            let trailing = &raw[cut..];
            let url = decode_html_entities(shown);
            out.push_str(&seg[last..m.start()]);
            if trackable(&url, &ctx.base) {
                match ctx.tracked(&url).await {
                    Some(tracked) => {
                        out.push_str("<a href=\"");
                        out.push_str(&escape_html_attr(&tracked));
                        out.push_str("\">");
                        out.push_str(shown);
                        out.push_str("</a>");
                        out.push_str(trailing);
                    }
                    None => out.push_str(raw),
                }
            } else {
                out.push_str(raw);
            }
            last = m.end();
        }
        out.push_str(&seg[last..]);
    }
    Some(out)
}

/// Rewrite the `href` of every anchor in an HTML document, then any bare URL left in the text.
/// Anything that is not an http(s) link, or is an opt-out link, keeps its exact bytes.
async fn rewrite_html(ctx: &mut Ctx<'_>, html: &str) -> Option<String> {
    let re = Regex::new(r#"(?i)(href\s*=\s*)("([^"]*)"|'([^']*)')"#).ok()?;
    let mut out = String::with_capacity(html.len() + 256);
    let mut last = 0usize;
    for cap in re.captures_iter(html) {
        let m = cap.get(0)?;
        let quote = if cap.get(3).is_some() { '"' } else { '\'' };
        let url = cap
            .get(3)
            .or_else(|| cap.get(4))
            .map(|m| m.as_str())
            .unwrap_or("");
        out.push_str(&html[last..m.start()]);
        if trackable(url, &ctx.base) {
            match ctx.tracked(url).await {
                Some(tracked) => {
                    out.push_str(&cap[1]);
                    out.push(quote);
                    out.push_str(&tracked);
                    out.push(quote);
                }
                None => out.push_str(m.as_str()),
            }
        } else {
            out.push_str(m.as_str());
        }
        last = m.end();
    }
    out.push_str(&html[last..]);
    linkify_text_nodes(ctx, &out).await
}

/// Rewrite bare URLs in a plain-text body. Trailing punctuation is left in place so the sentence
/// still reads correctly.
async fn rewrite_text(ctx: &mut Ctx<'_>, text: &str) -> Option<String> {
    let re = Regex::new(r#"https?://[^\s<>"']+"#).ok()?;
    let mut out = String::with_capacity(text.len() + 256);
    let mut last = 0usize;
    for m in re.find_iter(text) {
        let raw = m.as_str();
        // Do not swallow a sentence's full stop or a closing bracket.
        let mut end = raw.len();
        while end > 0 {
            let c = raw.as_bytes()[end - 1];
            if matches!(c, b'.' | b',' | b';' | b':' | b'!' | b'?' | b')' | b']') {
                end -= 1;
            } else {
                break;
            }
        }
        let url = &raw[..end];
        let tail = &raw[end..];
        out.push_str(&text[last..m.start()]);
        if trackable(url, &ctx.base) {
            match ctx.tracked(url).await {
                Some(tracked) => {
                    out.push_str(&tracked);
                    out.push_str(tail);
                }
                None => out.push_str(raw),
            }
        } else {
            out.push_str(raw);
        }
        last = m.end();
    }
    out.push_str(&text[last..]);
    Some(out)
}

/// Mint ONE signed, per-recipient tracked URL for a destination (kanban t_e85434ec).
///
/// The email gate (`providers::deliver`) rewrites every link in a mail; a TEXT message never passes
/// that rewrite, so the campaign runner calls THIS to put the campaign's short tracked link into
/// the SMS body — the same token, the same link row, the same click→tag→automation arm.
pub async fn mint_for_recipient(
    db: &PgPool,
    secret: &str,
    tenant_id: Uuid,
    contact_id: Uuid,
    msg_id: Uuid,
    url: &str,
) -> Option<String> {
    let mut ctx = Ctx {
        db,
        secret,
        tenant_id,
        contact_id,
        msg_id,
        base: tenant_tracking_base(db, tenant_id)
            .await
            .unwrap_or_else(public_base),
        now: Utc::now().timestamp(),
        cache: HashMap::new(),
    };
    ctx.tracked(url).await
}

/// Rewrite one queued message for one recipient. Returns the body (and the optional separate HTML
/// part) to deliver. On ANY failure the caller's bytes come back unchanged.
pub async fn wrap_for_recipient(
    db: &PgPool,
    secret: &str,
    tenant_id: Uuid,
    contact_id: Uuid,
    msg_id: Uuid,
    body: &str,
    is_html: bool,
    html: Option<&str>,
) -> (String, Option<String>) {
    let mut ctx = Ctx {
        db,
        secret,
        tenant_id,
        contact_id,
        msg_id,
        base: tenant_tracking_base(db, tenant_id)
            .await
            .unwrap_or_else(public_base),
        now: Utc::now().timestamp(),
        cache: HashMap::new(),
    };

    let new_body = if is_html {
        rewrite_html(&mut ctx, body).await
    } else {
        rewrite_text(&mut ctx, body).await
    };
    let new_html = match html {
        Some(h) => rewrite_html(&mut ctx, h).await,
        None => None,
    };

    match new_body {
        Some(b) => (b, new_html.or_else(|| html.map(str::to_string))),
        None => {
            tracing::warn!(msg = %msg_id, "tracked-link rewrite failed; sending the original bytes");
            (body.to_string(), html.map(str::to_string))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_out_links_are_never_wrapped() {
        let base = "https://app.example.test";
        assert!(!trackable("https://app.example.test/unsubscribe?x=1", base));
        assert!(!trackable("https://mail.example.test/preferences", base));
        assert!(!trackable("https://example.test/opt-out", base));
        assert!(!trackable("mailto:hello@example.test", base));
        assert!(!trackable("#anchor", base));
        assert!(trackable("https://instagram.com/missedcallresponder", base));
        assert!(trackable("https://missedcallrespondr.com", base));
        assert!(!trackable("https://app.example.test/t/abc.def", base));
    }

    #[test]
    fn the_label_is_readable() {
        assert_eq!(
            label_for("https://www.instagram.com/acme/?hl=en"),
            "www.instagram.com/acme/"
        );
    }

    #[test]
    fn escaped_url_entities_decode_for_the_destination() {
        assert_eq!(
            decode_html_entities("https://x.test/a?b=1&amp;c=2"),
            "https://x.test/a?b=1&c=2"
        );
        // &amp; is decoded last, so an escaped literal entity survives.
        assert_eq!(decode_html_entities("&amp;lt;"), "&lt;");
        assert_eq!(
            escape_html_attr("https://a.test/x?a=1"),
            "https://a.test/x?a=1"
        );
        assert_eq!(
            escape_html_attr("https://a.test/x?a=1&b=\"2\""),
            "https://a.test/x?a=1&amp;b=&quot;2&quot;"
        );
    }

    #[test]
    fn tag_name_matching_is_exact() {
        assert!(starts_tag("<a href=\"x\">", "a"));
        assert!(starts_tag("<a>", "a"));
        assert!(starts_tag("<script>", "script"));
        assert!(!starts_tag("<area>", "a"));
        assert!(!starts_tag("</a>", "a"));
        assert!(!starts_tag("<div>", "a"));
    }
}
