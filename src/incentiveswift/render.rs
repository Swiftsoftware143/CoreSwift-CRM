//! Send-time resolution of the picked IncentiveSwift campaigns (kanban t_e85434ec).
//!
//! The step body stores `{{incentiveswift_campaign:<campaign_step_campaign_links.id>}}` — the
//! CAMPAIGN ID lives on the link row, never a URL (the body only names the link). At send (and at
//! preview) this module:
//!
//!   1. reads the link rows of the step;
//!   2. resolves each campaign's CURRENT name + URL from IncentiveSwift (live, else the saved list);
//!   3. refuses to send when a campaign has ENDED (paused / drafted / past its end date / gone) —
//!      the runner flags the step, pauses the enrolment and tells the operator instead of mailing
//!      a dead link;
//!   4. keeps the campaign's tracked link row's destination current (rename or URL change updates
//!      the SAME row — the tags, automation and click ledger follow);
//!   5. renders the text the recipient sees: the campaign's current name (or the operator's own
//!      words for that occurrence) linked to the campaign in HTML, and "name (URL)" in the plain
//!      text part. A text message cannot hide a URL, so the SMS body carries the name + link.

use chrono::{DateTime, Utc};
use regex::Regex;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use super::client::{self, Campaign};

/// One placeholder in the body this module owns.
pub fn token(link_id: Uuid) -> String {
    format!("{{{{incentiveswift_campaign:{link_id}}}}}")
}

fn token_regex() -> Regex {
    Regex::new(r"\{\{incentiveswift_campaign:([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})\}\}")
        .expect("the campaign-link token pattern is a literal")
}

/// The link ids named in this body, in order, de-duplicated.
pub fn token_ids(body: &str) -> Vec<Uuid> {
    let re = token_regex();
    let mut out: Vec<Uuid> = Vec::new();
    for cap in re.captures_iter(body) {
        if let Ok(id) = Uuid::parse_str(&cap[1]) {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// One placeholder, resolved to what the recipient should see and where they should land.
#[derive(Debug, Clone)]
pub struct ResolvedLink {
    pub token: String,
    pub link_id: Uuid,
    pub campaign_id: Uuid,
    pub name: String,
    pub text: String,
    pub url: String,
}

/// A campaign that cannot be sent — the sentence the operator is told.
#[derive(Debug, Clone)]
pub struct Issue {
    pub link_id: Option<Uuid>,
    pub campaign_id: Option<Uuid>,
    pub campaign_name: String,
    pub reason: String,
    pub ended: bool,
}

#[derive(Debug, Default)]
pub struct Resolved {
    pub links: Vec<ResolvedLink>,
    pub issues: Vec<Issue>,
}

/// A hash of a destination — the same key `tracked_links.target_hash` uses.
fn hash_url(url: &str) -> String {
    let mut h = Sha256::new();
    h.update(url.trim().as_bytes());
    format!("{:x}", h.finalize())
}

/// The workspace's default click tag, DB-only (the send path has no `AppState`): its own setting,
/// else the system tag `clicked-reward`, created on the spot if the workspace has none yet.
async fn default_tag_db(db: &PgPool, tenant_id: Uuid) -> Option<Uuid> {
    let chosen: Option<Uuid> = sqlx::query_scalar(
        "SELECT default_click_tag_id FROM tenant_incentiveswift_settings WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten();
    if let Some(id) = chosen {
        let ok: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM tags WHERE id = $1 AND tenant_id = $2")
                .bind(id)
                .bind(tenant_id)
                .fetch_optional(db)
                .await
                .ok()
                .flatten();
        if ok.is_some() {
            return ok;
        }
    }
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tags WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(super::handlers::DEFAULT_CLICK_TAG)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if existing.is_some() {
        return existing;
    }
    sqlx::query_scalar(
        "INSERT INTO tags (id, tenant_id, name, is_system) VALUES ($1, $2, $3, true) \
         ON CONFLICT (tenant_id, name) DO UPDATE SET is_system = true RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(super::handlers::DEFAULT_CLICK_TAG)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// Keep the campaign's tracked link row pointing at the campaign's CURRENT URL, creating the row
/// (with the default click tag) if it is missing. The click tags + automation on an existing row
/// are never touched — that is the operator's configuration.
async fn sync_tracked_link(db: &PgPool, tenant_id: Uuid, campaign: &Campaign, url: &str) {
    let hash = hash_url(url);
    let label: String = campaign.name.chars().take(120).collect();
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tracked_links WHERE tenant_id = $1 AND incentiveswift_campaign_id = $2",
    )
    .bind(tenant_id)
    .bind(campaign.id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    match existing {
        Some(id) => {
            let _ = sqlx::query(
                "UPDATE tracked_links SET target_url = $3, \
                        target_hash = CASE WHEN EXISTS ( \
                            SELECT 1 FROM tracked_links x \
                             WHERE x.tenant_id = $1 AND x.target_hash = $4 AND x.id <> $2 \
                        ) THEN target_hash ELSE $4 END \
                  WHERE id = $2 AND tenant_id = $1",
            )
            .bind(tenant_id)
            .bind(id)
            .bind(url)
            .bind(&hash)
            .execute(db)
            .await;
        }
        None => {
            let id = Uuid::new_v4();
            let slug: String = {
                use rand::Rng;
                let charset: &[u8] =
                    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
                let mut rng = rand::thread_rng();
                (0..12)
                    .map(|_| charset[rng.gen_range(0..charset.len())] as char)
                    .collect()
            };
            let inserted: Option<Uuid> = sqlx::query_scalar(
                "INSERT INTO tracked_links \
                    (id, tenant_id, tag_id, slug, target_url, target_hash, label, link_kind, \
                     category, bot_filter, incentiveswift_campaign_id) \
                 VALUES ($1, $2, NULL, $3, $4, $5, $6, 'campaign', 'outbound', true, $7) \
                 ON CONFLICT (tenant_id, incentiveswift_campaign_id) \
                    WHERE incentiveswift_campaign_id IS NOT NULL \
                 DO UPDATE SET target_url = EXCLUDED.target_url RETURNING id",
            )
            .bind(id)
            .bind(tenant_id)
            .bind(&slug)
            .bind(url)
            .bind(&hash)
            .bind(&label)
            .bind(campaign.id)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
            if let (Some(link_id), Some(tag_id)) = (inserted, default_tag_db(db, tenant_id).await) {
                let _ = sqlx::query(
                    "INSERT INTO tracked_link_tags (tracked_link_id, tag_id, tenant_id) \
                     VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
                )
                .bind(link_id)
                .bind(tag_id)
                .bind(tenant_id)
                .execute(db)
                .await;
                let _ = sqlx::query(
                    "UPDATE tracked_links SET tag_id = COALESCE(tag_id, $2) \
                      WHERE id = $1 AND tenant_id = $3",
                )
                .bind(link_id)
                .bind(tag_id)
                .bind(tenant_id)
                .execute(db)
                .await;
            }
        }
    }
}

/// Resolve every campaign placeholder in this step's body against the workspace's own
/// IncentiveSwift account (live list, else the saved one).
pub async fn resolve_step_links(
    db: &PgPool,
    tenant_id: Uuid,
    step_id: Uuid,
    body: &str,
) -> Resolved {
    let ids = token_ids(body);
    if ids.is_empty() {
        return Resolved::default();
    }
    let rows: Vec<(Uuid, Uuid, Option<String>)> = sqlx::query_as(
        "SELECT id, incentiveswift_campaign_id, custom_text \
           FROM campaign_step_campaign_links WHERE tenant_id = $1 AND step_id = $2",
    )
    .bind(tenant_id)
    .bind(step_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let listed = match client::live_or_saved(db, tenant_id).await {
        Ok(l) => l,
        Err(_) => client::Listed {
            campaigns: Vec::new(),
            account: None,
            cached_at: None,
            stale: false,
            live_error: Some("the IncentiveSwift connection could not be read".into()),
        },
    };
    let now: DateTime<Utc> = Utc::now();
    let mut out = Resolved::default();
    for id in ids {
        let tok = token(id);
        let Some((_, campaign_id, custom_text)) = rows.iter().find(|(lid, _, _)| *lid == id) else {
            out.issues.push(Issue {
                link_id: Some(id),
                campaign_id: None,
                campaign_name: "the linked campaign".to_string(),
                reason:
                    "This message names an IncentiveSwift campaign that is no longer set up on \
                         this account. Re-pick the campaign before sending."
                        .to_string(),
                ended: false,
            });
            continue;
        };
        let Some(campaign) = listed.campaigns.iter().find(|c| c.id == *campaign_id) else {
            out.issues.push(Issue {
                link_id: Some(id),
                campaign_id: Some(*campaign_id),
                campaign_name: "the linked campaign".to_string(),
                reason: "The IncentiveSwift campaign this message links to is no longer on the \
                         connected IncentiveSwift account. The message was not sent."
                    .to_string(),
                ended: true,
            });
            continue;
        };
        if !client::is_live(campaign, now) {
            let why = if campaign.ends_at.map(|e| e <= now).unwrap_or(false) {
                "its end date has passed".to_string()
            } else {
                format!("its status is \"{}\"", campaign.status)
            };
            out.issues.push(Issue {
                link_id: Some(id),
                campaign_id: Some(campaign.id),
                campaign_name: campaign.name.clone(),
                reason: format!(
                    "The IncentiveSwift campaign \"{}\" has ended ({why}), so this message was \
                     not sent — a dead link is never mailed.",
                    campaign.name
                ),
                ended: true,
            });
            continue;
        }
        let Some(url) = campaign
            .url
            .as_deref()
            .map(str::trim)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(str::to_string)
        else {
            out.issues.push(Issue {
                link_id: Some(id),
                campaign_id: Some(campaign.id),
                campaign_name: campaign.name.clone(),
                reason: format!(
                    "The IncentiveSwift campaign \"{}\" has no public link yet, so this message \
                     was not sent.",
                    campaign.name
                ),
                ended: false,
            });
            continue;
        };
        sync_tracked_link(db, tenant_id, campaign, &url).await;
        let own = custom_text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        let text = own.unwrap_or_else(|| campaign.name.clone());
        out.links.push(ResolvedLink {
            token: tok,
            link_id: id,
            campaign_id: campaign.id,
            name: campaign.name.clone(),
            text,
            url,
        });
    }
    out
}

/// Escape for HTML text / attribute values (the body may carry operator copy).
fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The plain-text body: the campaign name (or the operator's own words) followed by the link.
/// Email: `Name (URL)`. SMS: `Name URL` — a text cannot hide a URL behind words.
pub fn apply_text(body: &str, links: &[ResolvedLink], sms: bool) -> String {
    let mut out = body.to_string();
    for l in links {
        let replacement = if sms {
            format!("{} {}", l.text, l.url)
        } else {
            format!("{} ({})", l.text, l.url)
        };
        out = out.replace(&l.token, &replacement);
    }
    out
}

/// Replace every placeholder in a plain-text body with an opaque sentinel, escaping the copy
/// around it (the same paragraph shape `campaigns::render::to_html` produces).
fn paragraphs_with_sentinels(body: &str, links: &[ResolvedLink]) -> String {
    let mut marked = body.to_string();
    for (i, l) in links.iter().enumerate() {
        marked = marked.replace(&l.token, &format!("\u{1}CM{i}\u{1}"));
    }
    let mut out = String::new();
    for para in marked.split("\n\n") {
        let trimmed = para.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.push_str("<p style=\"margin:0 0 14px\">");
        out.push_str(&esc(trimmed).replace('\n', "<br>"));
        out.push_str("</p>");
    }
    if out.is_empty() {
        out.push_str("<p></p>");
    }
    out
}

/// The HTML inner part: the operator's copy escaped into paragraphs, with each placeholder
/// replaced by a real `<a href="campaign URL">text</a>`. A body that is ALREADY markup is left as
/// markup except for the placeholder substitution (the operator wrote what they meant).
pub fn apply_html(body: &str, links: &[ResolvedLink]) -> String {
    if links.is_empty() {
        return body.to_string();
    }
    if crate::campaigns::render::looks_like_html(body) {
        let mut out = body.to_string();
        for l in links {
            let anchor = format!("<a href=\"{}\">{}</a>", esc(&l.url), esc(&l.text));
            out = out.replace(&l.token, &anchor);
        }
        return out;
    }
    let mut out = paragraphs_with_sentinels(body, links);
    for (i, l) in links.iter().enumerate() {
        let anchor = format!("<a href=\"{}\">{}</a>", esc(&l.url), esc(&l.text));
        out = out.replace(&format!("\u{1}CM{i}\u{1}"), &anchor);
    }
    out
}
