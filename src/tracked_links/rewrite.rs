//! Send-time link rendering (kanban t_8c8bdba2).
//!
//! Every link in a queued email is rewritten, PER RECIPIENT, into a signed tracked redirect
//! (`<base>/t/<token>`). The token identifies the tenant, the contact, the exact `outbound_messages`
//! row, the destination and the tag(s) a click must apply — and carries no raw contact id.
//!
//! IT RUNS IN THE DELIVERY WORKER, on the way out, for every queued email (broadcast, campaign step,
//! automation message, one-off communication). That is deliberate: it is the ONE place every email
//! passes through, so a new send path cannot forget to track, and the signature/PS block that the
//! signature library appends at send time is wrapped like any other link.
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

/// Rewrite the `href` of every anchor in an HTML document. Anything that is not an http(s) link, or
/// is an opt-out link, keeps its exact bytes.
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
    Some(out)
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
}
