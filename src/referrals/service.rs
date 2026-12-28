//! Referral core (kanban t_7b2f3629): a personal link per customer, the referred contact tied to
//! the person who sent them, and the ONE reward a referrer earns when that person books or buys.
//!
//! THE RULES THIS MODULE ENFORCES, not merely documents:
//!   * **One reward per referred person.** `referral_rewards` carries a unique index on
//!     (tenant_id, referred_contact_id); the writer is an INSERT .. ON CONFLICT DO NOTHING, so a
//!     second purchase, a replayed webhook or a second deal win cannot pay twice.
//!   * **No self-referral.** A friend whose email OR phone matches the referrer's own contact is
//!     recorded as `void_self` and earns nothing — no contact is tied, no reward is written.
//!   * **One referral per referred friend.** `uq_referrals_referred_contact` (partial, non-self).
//!   * **A reward is only ever for a referral.** The reward writer is reachable ONLY from the
//!     qualification path below; the review messages never touch it (and the send gate refuses a
//!     reward sentence in a review step — see `crate::automation::actions`).
//!   * **No IncentiveSwift, no reward.** Without a connected IncentiveSwift account and a chosen
//!     campaign the referral still works end to end (link, contact, qualification) — only the
//!     reward row is not written.
//!
//! Settings live on the workspace (`tenants.settings->'referrals'`): `reward_trigger` = `books`
//! (the referred person books) or `buys` (the referred person buys), and
//! `incentiveswift_campaign_id` = the campaign picked from the workspace's own IncentiveSwift
//! campaign list.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

/// The default for what earns the reward: the referred person buys.
pub const DEFAULT_REWARD_TRIGGER: &str = "buys";
/// `trigger_config.draft_kind` on the ready-made automation this module seeds in DRAFT.
pub const DRAFT_KIND: &str = "reviews_referrals";
/// The name of the ready-made automation (one per workspace; `WHERE NOT EXISTS` on it).
pub const DRAFT_NAME: &str = "Job done — review, reminder and referral request";
/// The words a review message may never carry (the reward belongs to the referral message only).
pub const REWARD_WORDS: [&str; 3] = ["reward", "referral_reward", "incentiveswift"];

pub fn reward_trigger_or_default(raw: Option<&str>) -> String {
    match raw.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("books") => "books".to_string(),
        Some("buys") => "buys".to_string(),
        _ => DEFAULT_REWARD_TRIGGER.to_string(),
    }
}

fn digits(raw: &str) -> String {
    let d: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.len() > 10 {
        d[d.len() - 10..].to_string()
    } else {
        d
    }
}

/// A phone that can identify a person: at least 7 digits. Anything shorter is not an identity.
pub fn phone_key(raw: &str) -> Option<String> {
    let d = digits(raw);
    if d.len() >= 7 {
        Some(d)
    } else {
        None
    }
}

pub fn email_key(raw: &str) -> Option<String> {
    let e = raw.trim().to_lowercase();
    if e.is_empty() || !e.contains('@') {
        None
    } else {
        Some(e)
    }
}

fn random_code(len: usize) -> String {
    use rand::Rng;
    // No 0/O/1/l/i: a code is read off a screen and typed by a person.
    const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut rng = rand::thread_rng();
    (0..len)
        .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
        .collect()
}

/// The workspace's referral settings, with the chosen campaign RESOLVED from the workspace's own
/// IncentiveSwift list (never from anything the caller sent).
#[derive(Debug, Clone)]
pub struct Settings {
    pub reward_trigger: String,
    pub campaign_id: Option<Uuid>,
    pub campaign_name: Option<String>,
    pub campaign_url: Option<String>,
    pub incentiveswift_connected: bool,
}

impl Settings {
    pub fn has_reward(&self) -> bool {
        self.incentiveswift_connected && self.campaign_id.is_some()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "reward_trigger": self.reward_trigger,
            "incentiveswift_campaign_id": self.campaign_id,
            "incentiveswift_campaign_name": self.campaign_name,
            "incentiveswift_campaign_url": self.campaign_url,
            "incentiveswift_connected": self.incentiveswift_connected,
            "reward_ready": self.has_reward(),
        })
    }
}

pub async fn settings(db: &PgPool, tenant_id: Uuid) -> Result<Settings, AppError> {
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT settings->'referrals'->>'reward_trigger', \
                settings->'referrals'->>'incentiveswift_campaign_id' \
           FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let (trigger, campaign_raw) = row.unwrap_or((None, None));
    let reward_trigger = reward_trigger_or_default(trigger.as_deref());
    let campaign_id = campaign_raw
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| Uuid::parse_str(s).ok());

    // The connected account's own list — the same source the dropdown reads.
    let connected = crate::incentiveswift::client::connection(db, tenant_id)
        .await?
        .is_some();
    let mut campaign_name = None;
    let mut campaign_url = None;
    if let Some(cid) = campaign_id {
        if connected {
            if let Ok(listed) = crate::incentiveswift::client::live_or_saved(db, tenant_id).await {
                if let Some(c) = listed.campaigns.iter().find(|c| c.id == cid) {
                    campaign_name = Some(c.name.clone());
                    campaign_url = c.url.clone();
                }
            }
        }
    }
    Ok(Settings {
        reward_trigger,
        campaign_id,
        campaign_name,
        campaign_url,
        incentiveswift_connected: connected,
    })
}

/// Save `reward_trigger` and/or the chosen IncentiveSwift campaign. A campaign id is accepted only
/// when it is one of THIS workspace's own connected IncentiveSwift campaigns.
pub async fn save_settings(
    db: &PgPool,
    tenant_id: Uuid,
    reward_trigger: Option<&str>,
    campaign: Option<&str>,
    clear_campaign: bool,
) -> Result<Settings, AppError> {
    if let Some(t) = reward_trigger {
        let t = t.trim().to_lowercase();
        if t != "books" && t != "buys" {
            return Err(AppError::Validation(
                "Choose what earns the reward: 'books' (the referred person books) or 'buys' (the \
                 referred person buys)."
                    .into(),
            ));
        }
        sqlx::query(
            "UPDATE tenants \
                SET settings = COALESCE(settings, '{}'::jsonb) \
                  || jsonb_build_object('referrals', \
                       COALESCE(settings->'referrals', '{}'::jsonb) \
                       || jsonb_build_object('reward_trigger', $2::text)) \
              WHERE id = $1",
        )
        .bind(tenant_id)
        .bind(&t)
        .execute(db)
        .await?;
    }

    // An empty / "none" campaign is the same act as clearing it.
    let clearing = clear_campaign
        || campaign
            .map(|c| c.trim().is_empty() || c.trim().eq_ignore_ascii_case("none"))
            .unwrap_or(false);
    if clearing {
        sqlx::query(
            "UPDATE tenants \
                SET settings = COALESCE(settings, '{}'::jsonb) \
                  || jsonb_build_object('referrals', \
                       COALESCE(settings->'referrals', '{}'::jsonb) \
                       || jsonb_build_object('incentiveswift_campaign_id', NULL::text)) \
              WHERE id = $1",
        )
        .bind(tenant_id)
        .execute(db)
        .await?;
    } else if let Some(raw) = campaign {
        let raw = raw.trim();
        let cid = Uuid::parse_str(raw)
            .map_err(|_| AppError::Validation("That campaign id is not a campaign.".into()))?;
        if crate::incentiveswift::client::connection(db, tenant_id)
            .await?
            .is_none()
        {
            return Err(AppError::Validation(
                "Connect IncentiveSwift first — then pick the campaign whose reward a referral \
                 earns."
                    .into(),
            ));
        }
        let listed = crate::incentiveswift::client::live_or_saved(db, tenant_id).await?;
        let found = listed.campaigns.iter().any(|c| c.id == cid);
        if !found {
            return Err(AppError::NotFound(
                "That campaign is not on this workspace's connected IncentiveSwift account.".into(),
            ));
        }
        sqlx::query(
            "UPDATE tenants \
                SET settings = COALESCE(settings, '{}'::jsonb) \
                  || jsonb_build_object('referrals', \
                       COALESCE(settings->'referrals', '{}'::jsonb) \
                       || jsonb_build_object('incentiveswift_campaign_id', $2::text)) \
              WHERE id = $1",
        )
        .bind(tenant_id)
        .bind(cid.to_string())
        .execute(db)
        .await?;
    }
    settings(db, tenant_id).await
}

/// The personal referral link for ONE contact (get-or-create). The code is the only thing in the
/// URL; the tenant is resolved from the code, never from the caller.
pub async fn link_code(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> Result<String, AppError> {
    if let Some(code) = sqlx::query_scalar::<_, String>(
        "SELECT code FROM referral_links WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_optional(db)
    .await?
    {
        return Ok(code);
    }
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(
            "that contact is not on this account".into(),
        ));
    }
    for _ in 0..10 {
        let code = random_code(8);
        let res = sqlx::query(
            "INSERT INTO referral_links (id, tenant_id, contact_id, code) \
             VALUES (gen_random_uuid(), $1, $2, $3) \
             ON CONFLICT DO NOTHING",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .bind(&code)
        .execute(db)
        .await?;
        if res.rows_affected() == 1 {
            return Ok(code);
        }
        // The pair may have been created by a concurrent call: hand back that code.
        if let Some(existing) = sqlx::query_scalar::<_, String>(
            "SELECT code FROM referral_links WHERE tenant_id = $1 AND contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_optional(db)
        .await?
        {
            return Ok(existing);
        }
    }
    Err(AppError::Internal(
        "could not create a referral link for that contact".into(),
    ))
}

/// The full URL a customer shares: `<app>/r/<code>`.
pub fn link_url(code: &str) -> String {
    format!("{}/r/{}", crate::email::APP_URL, code)
}

pub async fn link_url_for(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<String, AppError> {
    let code = link_code(db, tenant_id, contact_id).await?;
    Ok(link_url(&code))
}

/// Same as [`link_url_for`] but never fails a send: `None` when the link cannot be made.
pub async fn link_url_for_soft(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> Option<String> {
    link_url_for(db, tenant_id, contact_id).await.ok()
}

/// Who the public page names when a friend opens a personal link.
pub struct LinkOwner {
    pub tenant_id: Uuid,
    pub referrer_contact_id: Uuid,
    pub referrer_name: String,
    pub business_name: String,
}

pub async fn link_owner(db: &PgPool, code: &str) -> Result<Option<LinkOwner>, AppError> {
    let row: Option<(Uuid, Uuid, String, String, String)> = sqlx::query_as(
        "SELECT l.tenant_id, l.contact_id, \
                COALESCE(NULLIF(btrim(COALESCE(c.first_name, '') || ' ' || COALESCE(c.last_name, '')), ''), 'Someone'), \
                COALESCE(NULLIF(btrim(t.name), ''), 'this business'), \
                COALESCE(c.email, '') \
           FROM referral_links l \
           JOIN contacts c ON c.id = l.contact_id AND c.tenant_id = l.tenant_id \
           JOIN tenants t ON t.id = l.tenant_id \
          WHERE l.code = $1",
    )
    .bind(code)
    .fetch_optional(db)
    .await?;
    Ok(row.map(
        |(tenant_id, referrer_contact_id, referrer_name, business_name, _)| LinkOwner {
            tenant_id,
            referrer_contact_id,
            referrer_name,
            business_name,
        },
    ))
}

/// What a friend submitted through a personal link.
pub struct PublicSubmit {
    pub email: String,
    pub phone: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
}

pub struct SubmitOutcome {
    pub status: &'static str,
    pub message: String,
    pub referral_id: Option<Uuid>,
}

/// A friend arrived through `code` and left their details.
///
/// Ties the contact to the referrer (`contacts.referred_by_contact_id`), writes ONE referral row,
/// and refuses to pay the referrer for referring themselves: a matching email or phone (or the
/// referrer's own contact row) is recorded as `void_self` — no contact is tied, nothing is earned.
pub async fn submit(
    db: &PgPool,
    code: &str,
    body: &PublicSubmit,
) -> Result<SubmitOutcome, AppError> {
    let owner = link_owner(db, code)
        .await?
        .ok_or_else(|| AppError::NotFound("this referral link is not valid".into()))?;
    let email = email_key(&body.email).ok_or_else(|| {
        AppError::Validation("Enter the email address of the person being referred.".into())
    })?;
    let phone_raw = body.phone.as_deref().unwrap_or("").trim().to_string();
    let phone_norm = phone_key(&phone_raw);
    let first = body
        .first_name
        .as_deref()
        .unwrap_or("")
        .trim()
        .chars()
        .take(120)
        .collect::<String>();
    let last = body
        .last_name
        .as_deref()
        .unwrap_or("")
        .trim()
        .chars()
        .take(120)
        .collect::<String>();

    // The referrer's own identity — the self-referral test.
    let referrer: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT email, phone FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(owner.referrer_contact_id)
            .bind(owner.tenant_id)
            .fetch_optional(db)
            .await?;
    let (ref_email, ref_phone) = referrer.unwrap_or((None, None));
    let same_email = ref_email
        .as_deref()
        .and_then(email_key)
        .map(|e| e == email)
        .unwrap_or(false);
    let same_phone = match (
        ref_phone.as_deref().and_then(phone_key),
        phone_norm.as_deref(),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    };

    if same_email || same_phone {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO referrals \
                (id, tenant_id, referrer_contact_id, referred_contact_id, referred_name, \
                 referred_email, referred_phone, code, status, self_referral) \
             VALUES (gen_random_uuid(), $1, $2, NULL, $3, $4, $5, $6, 'void_self', true) \
             RETURNING id",
        )
        .bind(owner.tenant_id)
        .bind(owner.referrer_contact_id)
        .bind(format!("{} {}", first, last).trim().to_string())
        .bind(&email)
        .bind(if phone_raw.is_empty() {
            None
        } else {
            Some(phone_raw.clone())
        })
        .bind(code)
        .fetch_one(db)
        .await?;
        return Ok(SubmitOutcome {
            status: "void_self",
            message: "That is the same person who sent the link, so no reward is earned.".into(),
            referral_id: Some(id),
        });
    }

    // Find or create the referred contact in the SAME workspace.
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = $2 LIMIT 1",
    )
    .bind(owner.tenant_id)
    .bind(&email)
    .fetch_optional(db)
    .await?;
    let (referred_id, created) = match existing {
        Some(id) => (id, false),
        None => {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO contacts \
                    (id, tenant_id, first_name, last_name, email, phone, source, \
                     referred_by_contact_id, metadata, created_at, updated_at) \
                 VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, 'referral', $6, '{}'::jsonb, NOW(), NOW()) \
                 RETURNING id",
            )
            .bind(owner.tenant_id)
            .bind(&first)
            .bind(&last)
            .bind(&email)
            .bind(if phone_raw.is_empty() { None } else { Some(phone_raw.clone()) })
            .bind(owner.referrer_contact_id)
            .fetch_one(db)
            .await?;
            (id, true)
        }
    };
    if !created {
        sqlx::query(
            "UPDATE contacts SET referred_by_contact_id = COALESCE(referred_by_contact_id, $3), \
                    updated_at = NOW() \
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(referred_id)
        .bind(owner.tenant_id)
        .bind(owner.referrer_contact_id)
        .execute(db)
        .await?;
    }

    // ONE referral per referred friend (the partial unique index is the guarantee).
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO referrals \
            (id, tenant_id, referrer_contact_id, referred_contact_id, referred_name, \
             referred_email, referred_phone, code, status) \
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7, 'pending') \
         ON CONFLICT DO NOTHING \
         RETURNING id",
    )
    .bind(owner.tenant_id)
    .bind(owner.referrer_contact_id)
    .bind(referred_id)
    .bind(format!("{} {}", first, last).trim().to_string())
    .bind(&email)
    .bind(if phone_raw.is_empty() {
        None
    } else {
        Some(phone_raw.clone())
    })
    .bind(code)
    .fetch_optional(db)
    .await?;

    if created {
        crate::automation::scan::contact_created(db.clone(), owner.tenant_id, referred_id);
    }

    match inserted {
        Some(id) => {
            let _ = sqlx::query(
                "INSERT INTO events (id, tenant_id, title, description, event_type, source, \
                        entity_type, entity_id, contact_id, payload, created_at) \
                 VALUES (gen_random_uuid(), $1, $2, $3, 'referral', 'referrals', 'contact', $4, $4, $5, NOW())",
            )
            .bind(owner.tenant_id)
            .bind(format!("Referred by {}", owner.referrer_name))
            .bind(format!(
                "{} joined through {}'s personal referral link.",
                email, owner.referrer_name
            ))
            .bind(referred_id)
            .bind(json!({ "referral_id": id, "referrer_contact_id": owner.referrer_contact_id }))
            .execute(db)
            .await;
            Ok(SubmitOutcome {
                status: "pending",
                message: format!("Thank you — {} will be in touch.", owner.business_name),
                referral_id: Some(id),
            })
        }
        None => Ok(SubmitOutcome {
            status: "already",
            message: "This person has already been referred.".into(),
            referral_id: None,
        }),
    }
}

/// The referred friend BOOKED or BOUGHT — the moment the referrer earns the reward.
///
/// `kind` is `"books"` or `"buys"`; `evidence` names the booking/order/deal/purchase that did it.
/// Returns the reward id when a reward was written. Idempotent: the referral qualifies once
/// (`WHERE status = 'pending'`) and `referral_rewards` is unique per referred person.
pub async fn on_event(
    db: &PgPool,
    tenant_id: Uuid,
    referred_contact_id: Uuid,
    kind: &str,
    evidence: &str,
) -> Result<Option<Uuid>, AppError> {
    if kind != "books" && kind != "buys" {
        return Ok(None);
    }
    let s = settings(db, tenant_id).await?;
    if s.reward_trigger != kind {
        return Ok(None);
    }
    // The referral waiting for this friend (a self-referral is never pending and never pays).
    let pending: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, referrer_contact_id FROM referrals \
          WHERE tenant_id = $1 AND referred_contact_id = $2 AND status = 'pending' \
            AND NOT self_referral",
    )
    .bind(tenant_id)
    .bind(referred_contact_id)
    .fetch_optional(db)
    .await?;
    let Some((referral_id, _)) = pending else {
        return Ok(None);
    };

    // ONE qualification: a second booking / second purchase finds nothing left to update.
    let qualified: Option<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE referrals \
            SET status = 'qualified', qualified_via = $3, qualified_ref = $4, \
                qualified_at = NOW(), updated_at = NOW() \
          WHERE id = $1 AND tenant_id = $2 AND status = 'pending' \
         RETURNING referrer_contact_id, referred_contact_id",
    )
    .bind(referral_id)
    .bind(tenant_id)
    .bind(kind)
    .bind(evidence)
    .fetch_optional(db)
    .await?;
    let Some((referrer, referred)) = qualified else {
        return Ok(None);
    };

    // No IncentiveSwift campaign chosen -> the referral still qualified; there is no reward to
    // give. Nothing is invented.
    if !s.has_reward() {
        return Ok(None);
    }
    let campaign_id = s.campaign_id;
    let reward_id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO referral_rewards \
            (id, tenant_id, referral_id, referrer_contact_id, referred_contact_id, trigger, \
             trigger_ref, incentiveswift_campaign_id, incentiveswift_campaign_name, \
             incentiveswift_campaign_url, status) \
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7, $8, $9, 'issued') \
         ON CONFLICT (tenant_id, referred_contact_id) DO NOTHING \
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(referral_id)
    .bind(referrer)
    .bind(referred)
    .bind(kind)
    .bind(evidence)
    .bind(campaign_id)
    .bind(s.campaign_name.as_deref())
    .bind(s.campaign_url.as_deref())
    .fetch_optional(db)
    .await?;

    if let Some(rid) = reward_id {
        let campaign = s
            .campaign_name
            .clone()
            .unwrap_or_else(|| "IncentiveSwift campaign".to_string());
        let why = if kind == "books" {
            "when the person they referred booked"
        } else {
            "when the person they referred bought"
        };
        // The referrer's own card carries the reward: one timeline row, the words in plain English.
        let _ = sqlx::query(
            "INSERT INTO events (id, tenant_id, title, description, event_type, source, \
                    entity_type, entity_id, contact_id, payload, created_at) \
             VALUES (gen_random_uuid(), $1, $2, $3, 'referral_reward', 'referrals', 'contact', $4, $4, $5, NOW())",
        )
        .bind(tenant_id)
        .bind(format!("Referral reward — {campaign}"))
        .bind(format!("Earned {why}."))
        .bind(referrer)
        .bind(json!({
            "reward_id": rid,
            "referral_id": referral_id,
            "referred_contact_id": referred,
            "incentiveswift_campaign_id": campaign_id,
            "incentiveswift_campaign_name": campaign,
        }))
        .execute(db)
        .await;
    }
    Ok(reward_id)
}

/// Best-effort qualification hook: resolves the tenant when the caller did not carry one and
/// never fails the caller's write.
pub async fn on_event_for_contact(db: &PgPool, contact_id: Uuid, kind: &str, evidence: &str) {
    let tenant: Option<Uuid> = sqlx::query_scalar("SELECT tenant_id FROM contacts WHERE id = $1")
        .bind(contact_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
    if let Some(t) = tenant {
        if let Err(e) = on_event(db, t, contact_id, kind, evidence).await {
            tracing::warn!(contact = %contact_id, kind, error = %e,
                "the referral qualification for this event could not be written");
        }
    }
}

// ── THE READY-MADE AUTOMATION (DRAFT) ──────────────────────────────────────────────────────────

/// The three steps: review request after 1 day, one reminder after 4 days, referral request after
/// 7 days. The review steps carry NO reward and NO referral link; the referral step is a separate
/// message with the customer's own link and (only when a reward is configured) the reward sentence.
pub fn draft_steps() -> Value {
    json!([
        {
            "anchor": "trigger",
            "offset_minutes": 1440,
            "role": "review",
            "subject": "How did we do, {{contact.first_name}}?",
            "body": "Hi {{contact.first_name}},\n\nThank you for choosing {{business.name}}. Would you mind leaving a quick review? It really helps.\n\n{{business.review_link}}\n\n— {{sender.name}}"
        },
        {
            "anchor": "trigger",
            "offset_minutes": 5760,
            "role": "review_reminder",
            "subject": "A gentle reminder about your review",
            "body": "Hi {{contact.first_name}},\n\nJust a reminder — if you have a minute, a short review of {{business.name}} would mean a lot.\n\n{{business.review_link}}\n\n— {{sender.name}}"
        },
        {
            "anchor": "trigger",
            "offset_minutes": 10080,
            "role": "referral",
            "subject": "Know someone who could use us?",
            "body": "Hi {{contact.first_name}},\n\nThank you again for choosing {{business.name}}. If you know someone who would benefit from what we do, here is your personal link to share:\n{{contact.referral_link}}\n{{referral_reward}}\n\n— {{sender.name}}"
        }
    ])
}

/// Does this text offer a reward? (Any of [`REWARD_WORDS`], case-insensitive.)
pub fn mentions_reward(text: &str) -> bool {
    let low = text.to_lowercase();
    REWARD_WORDS.iter().any(|w| low.contains(w))
}

/// The send gate: a REVIEW message may never mention a reward. Returns the refusal sentence.
pub fn review_reward_refusal(subject: &str, body: &str) -> Option<String> {
    if mentions_reward(subject) || mentions_reward(body) {
        Some(
            "A review message may not mention a reward — rewards are for referrals only, in the \
             separate referral message."
                .to_string(),
        )
    } else {
        None
    }
}

/// Create the workspace's ready-made automation in DRAFT (is_active = false) if it has none.
/// `WHERE NOT EXISTS` on the draft marker: re-running never duplicates it and never overwrites a
/// rule the customer has already activated or edited.
pub async fn ensure_draft_automation(db: &PgPool, tenant_id: Uuid) -> Result<Uuid, sqlx::Error> {
    let mut conn = db.acquire().await?;
    ensure_draft_automation_conn(&mut conn, tenant_id).await
}

/// The same seed on an open connection (the signup transaction writes a new workspace's draft in
/// the SAME transaction as the mint).
pub async fn ensure_draft_automation_conn(
    conn: &mut sqlx::PgConnection,
    tenant_id: Uuid,
) -> Result<Uuid, sqlx::Error> {
    if let Some(id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM automation_rules \
          WHERE tenant_id = $1 AND trigger_config->>'draft_kind' = $2 \
          ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(DRAFT_KIND)
    .fetch_optional(&mut *conn)
    .await?
    {
        return Ok(id);
    }
    let steps = draft_steps();
    let snapshot = json!({
        "type": "job-done-reviews",
        "name": DRAFT_NAME,
        "group": "service",
        "counts_toward_cap": true,
        "sending_hours": crate::automation::presets::default_hours(),
        "stop_rules": [],
        "steps": steps,
        "starts_when": {"trigger_type": "JobDone", "label": "Job marked done"},
        "send_schedule_text": "Review after 1 day, one reminder after 4 days, referral request after 7 days",
        "legal_required": false,
        "snapshot_at": chrono::Utc::now(),
    });
    let trigger_config = json!({
        "draft_kind": DRAFT_KIND,
        "draft": true,
    });
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO automation_rules \
            (id, tenant_id, name, description, trigger_type, trigger_config, action_type, \
             action_config, is_active, automation_type, automation_group, counts_toward_cap, \
             sending_hours, preset_snapshot, stop_rules, created_at, updated_at) \
         SELECT gen_random_uuid(), $1::uuid, $2::varchar, $3::text, 'JobDone'::varchar, \
                $4::jsonb, 'send_email'::varchar, '{}'::jsonb, false, 'job-done-reviews'::text, \
                'service'::text, true, $5::jsonb, $6::jsonb, '[]'::jsonb, NOW(), NOW() \
          WHERE NOT EXISTS ( \
                SELECT 1 FROM automation_rules \
                 WHERE tenant_id = $1::uuid AND trigger_config->>'draft_kind' = $7::text) \
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(DRAFT_NAME)
    .bind(
        "Ready-made and turned OFF: review request after 1 day, one reminder after 4 days, then a \
         referral request with the customer's own link after 7 days. Turn it on when you are ready \
         — nothing is sent until you do.",
    )
    .bind(&trigger_config)
    .bind(crate::automation::presets::default_hours())
    .bind(&snapshot)
    .bind(DRAFT_KIND)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| sqlx::Error::Protocol("the draft automation could not be created".into()))?;
    Ok(id)
}

/// Boot pass: every workspace that exists gets the ready-made automation in DRAFT. Idempotent, and
/// one workspace's failure never stops the rest (a draft cannot break an account).
pub async fn ensure_draft_for_all_tenants(db: &PgPool) -> Result<usize, sqlx::Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM tenants")
        .fetch_all(db)
        .await?;
    let mut n = 0usize;
    for id in ids {
        match ensure_draft_automation(db, id).await {
            Ok(_) => n += 1,
            Err(e) => tracing::warn!(tenant = %id, error = %e,
                "the ready-made Job done automation could not be seeded for this workspace"),
        }
    }
    Ok(n)
}

/// The draft rule id for this workspace if it still exists (None when the operator deleted it).
pub async fn draft_rule(
    db: &PgPool,
    tenant_id: Uuid,
) -> Result<Option<(Uuid, bool, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(is_active, false), name FROM automation_rules \
          WHERE tenant_id = $1 AND trigger_config->>'draft_kind' = $2 \
          ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(DRAFT_KIND)
    .fetch_optional(db)
    .await
}

/// Turn the ready-made automation ON (or back to draft). One switch; the rule's own screen still
/// edits it the same way.
pub async fn set_draft_active(
    db: &PgPool,
    tenant_id: Uuid,
    active: bool,
) -> Result<(Uuid, bool), AppError> {
    let id = ensure_draft_automation(db, tenant_id).await?;
    sqlx::query(
        "UPDATE automation_rules SET is_active = $3, updated_at = NOW() \
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(active)
    .execute(db)
    .await?;
    if !active {
        // Pausing a rule cancels what it still had waiting (the same rule the rule screen uses).
        let _ = crate::automation::handlers::cancel_pending_for_rule(db, tenant_id, id).await;
    }
    Ok((id, active))
}

// ── READ: the screen's one payload ─────────────────────────────────────────────────────────────

pub struct ListLimits {
    pub limit: i64,
}

pub async fn list(db: &PgPool, tenant_id: Uuid, limit: i64) -> Result<Value, AppError> {
    let limit = limit.clamp(1, 200);
    let s = settings(db, tenant_id).await?;

    let rows = sqlx::query(
        "SELECT r.id, r.status, r.self_referral, r.qualified_via, r.qualified_ref, r.qualified_at, \
                r.created_at, r.referred_name, r.referred_email, r.referred_phone, r.code, \
                r.referrer_contact_id, r.referred_contact_id, \
                COALESCE(NULLIF(btrim(COALESCE(rc.first_name, '') || ' ' || COALESCE(rc.last_name, '')), ''), 'A customer') AS referrer_name, \
                COALESCE(NULLIF(btrim(COALESCE(dc.first_name, '') || ' ' || COALESCE(dc.last_name, '')), ''), '') AS referred_contact_name, \
                rw.id AS reward_id, rw.incentiveswift_campaign_name, rw.incentiveswift_campaign_id, \
                rw.created_at AS reward_at \
           FROM referrals r \
           JOIN contacts rc ON rc.id = r.referrer_contact_id AND rc.tenant_id = r.tenant_id \
           LEFT JOIN contacts dc ON dc.id = r.referred_contact_id AND dc.tenant_id = r.tenant_id \
           LEFT JOIN referral_rewards rw ON rw.referral_id = r.id AND rw.tenant_id = r.tenant_id \
          WHERE r.tenant_id = $1 \
          ORDER BY r.created_at DESC LIMIT $2",
    )
    .bind(tenant_id)
    .bind(limit)
    .fetch_all(db)
    .await?;

    use sqlx::Row;
    let mut referrals = Vec::with_capacity(rows.len());
    for r in &rows {
        let status: String = r.get("status");
        let self_ref: bool = r.get("self_referral");
        let qualified_via: Option<String> = r.get("qualified_via");
        let reward_id: Option<Uuid> = r.get("reward_id");
        let campaign: Option<String> = r.get("incentiveswift_campaign_name");
        let sentence = if self_ref {
            "The referrer used their own link — no reward.".to_string()
        } else if reward_id.is_some() {
            format!(
                "Reward earned — {}",
                campaign
                    .clone()
                    .unwrap_or_else(|| "IncentiveSwift campaign".to_string())
            )
        } else if status == "qualified" {
            match qualified_via.as_deref() {
                Some("books") => "Qualified — they booked. No reward is set up on this workspace.",
                _ => "Qualified — they bought. No reward is set up on this workspace.",
            }
            .to_string()
        } else {
            "Waiting — the reward is earned when they book or buy.".to_string()
        };
        referrals.push(json!({
            "id": r.get::<Uuid, _>("id"),
            "status": status,
            "self_referral": self_ref,
            "referrer_contact_id": r.get::<Uuid, _>("referrer_contact_id"),
            "referrer_name": r.get::<String, _>("referrer_name"),
            "referred_contact_id": r.get::<Option<Uuid>, _>("referred_contact_id"),
            "referred_name": r.get::<Option<String>, _>("referred_contact_name"),
            "referred_email": r.get::<Option<String>, _>("referred_email"),
            "qualified_via": qualified_via,
            "qualified_ref": r.get::<Option<String>, _>("qualified_ref"),
            "qualified_at": r.get::<Option<chrono::DateTime<chrono::Utc>>, _>("qualified_at"),
            "reward_id": reward_id,
            "reward_campaign": campaign,
            "reward_at": r.get::<Option<chrono::DateTime<chrono::Utc>>, _>("reward_at"),
            "sentence": sentence,
            "created_at": r.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
        }));
    }

    let counts: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT \
            (SELECT COUNT(*) FROM referrals WHERE tenant_id = $1 AND status = 'pending' AND NOT self_referral), \
            (SELECT COUNT(*) FROM referrals WHERE tenant_id = $1 AND status = 'qualified' AND NOT self_referral), \
            (SELECT COUNT(*) FROM referrals WHERE tenant_id = $1 AND self_referral), \
            (SELECT COUNT(*) FROM referral_rewards WHERE tenant_id = $1)",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await?;

    let draft = draft_rule(db, tenant_id).await?;
    let (draft_id, draft_active) = match draft {
        Some((id, active, _)) => (Some(id), active),
        None => (None, false),
    };

    Ok(json!({
        "settings": s.to_json(),
        "counts": {
            "pending": counts.0,
            "qualified": counts.1,
            "self_referrals": counts.2,
            "rewards": counts.3,
        },
        "referrals": referrals,
        "automation": {
            "id": draft_id,
            "name": DRAFT_NAME,
            "active": draft_active,
            "schedule": "Review after 1 day · reminder after 4 days · referral request after 7 days",
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_gate_refuses_a_reward_sentence_in_a_review_message() {
        let refusal = review_reward_refusal(
            "How did we do?",
            "Leave us a review and you will get a reward!",
        );
        assert!(
            refusal.is_some(),
            "a review message offering a reward must be refused"
        );
        let refusal2 = review_reward_refusal(
            "A quick favour",
            "Share what you think: {{referral_reward}}",
        );
        assert!(
            refusal2.is_some(),
            "the referral reward token in a review message is refused"
        );
    }

    #[test]
    fn review_gate_allows_a_plain_review_message() {
        assert!(review_reward_refusal(
            "How did we do, {{contact.first_name}}?",
            "Would you mind leaving a quick review? {{business.review_link}}"
        )
        .is_none());
    }

    #[test]
    fn draft_review_steps_never_mention_a_reward_and_the_referral_step_is_separate() {
        let steps = draft_steps();
        let arr = steps.as_array().expect("steps array");
        assert_eq!(arr.len(), 3);
        for s in &arr[0..2] {
            let text = format!(
                "{} {}",
                s.get("subject").and_then(|v| v.as_str()).unwrap_or(""),
                s.get("body").and_then(|v| v.as_str()).unwrap_or("")
            );
            assert!(
                !mentions_reward(&text),
                "a review step mentions a reward: {text}"
            );
            assert!(!text.contains("referral_link"));
        }
        let referral = &arr[2];
        let body = referral.get("body").and_then(|v| v.as_str()).unwrap_or("");
        assert!(body.contains("{{contact.referral_link}}"));
        assert_eq!(
            referral.get("role").and_then(|v| v.as_str()),
            Some("referral")
        );
        assert_eq!(
            arr[0].get("offset_minutes").and_then(|v| v.as_i64()),
            Some(1440)
        );
        assert_eq!(
            arr[1].get("offset_minutes").and_then(|v| v.as_i64()),
            Some(5760)
        );
        assert_eq!(
            arr[2].get("offset_minutes").and_then(|v| v.as_i64()),
            Some(10080)
        );
    }

    #[test]
    fn reward_trigger_defaults_to_buys_and_accepts_only_books_or_buys() {
        assert_eq!(reward_trigger_or_default(None), "buys");
        assert_eq!(reward_trigger_or_default(Some("BOOKS")), "books");
        assert_eq!(reward_trigger_or_default(Some("nonsense")), "buys");
    }

    #[test]
    fn phone_and_email_keys_identify_a_person_for_the_self_referral_check() {
        assert_eq!(
            phone_key("+1 (305) 555-0171").as_deref(),
            Some("3055550171")
        );
        assert_eq!(phone_key("123").as_deref(), None);
        assert_eq!(
            email_key("  Friend@Example.com ").as_deref(),
            Some("friend@example.com")
        );
        assert_eq!(email_key("not-an-email").as_deref(), None);
    }
}
