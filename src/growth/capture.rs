//! Capture-time behaviours: enrichment (4), auto city tagging (9), lead-source attribution (10),
//! and the keyword reply triggers (3) that run when a person answers an email.
//!
//! Everything here is deterministic and derived from rows this workspace already holds — a domain,
//! a company record, the words in a reply. Nothing calls an outside service, so a capture can never
//! wait on a third party, and every value written can be explained by the row it came from.

use crate::errors::AppError;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// Free mailboxes carry no company domain: deriving a website from `gmail.com` would put a false
/// company on the record, so those are skipped rather than guessed.
const FREE_MAIL: [&str; 14] = [
    "gmail.com",
    "googlemail.com",
    "yahoo.com",
    "ymail.com",
    "aol.com",
    "hotmail.com",
    "outlook.com",
    "live.com",
    "msn.com",
    "icloud.com",
    "me.com",
    "proton.me",
    "protonmail.com",
    "mail.com",
];

/// Domain/company-name words people actually type, mapped to a plain industry label. A word that is
/// not here keeps the record's industry EMPTY — a wrong industry is worse than none, because every
/// report and every fit score reads it.
const INDUSTRY_WORDS: [(&str, &str); 26] = [
    ("dental", "Dental"),
    ("dentist", "Dental"),
    ("orthodont", "Dental"),
    ("law", "Legal"),
    ("legal", "Legal"),
    ("attorney", "Legal"),
    ("realty", "Real Estate"),
    ("realestate", "Real Estate"),
    ("realtor", "Real Estate"),
    ("propert", "Real Estate"),
    ("construct", "Construction"),
    ("builder", "Construction"),
    ("roofing", "Construction"),
    ("plumb", "Home Services"),
    ("hvac", "Home Services"),
    ("electric", "Home Services"),
    ("clinic", "Healthcare"),
    ("health", "Healthcare"),
    ("medical", "Healthcare"),
    ("insur", "Insurance"),
    ("account", "Accounting"),
    ("tax", "Accounting"),
    ("market", "Marketing"),
    ("agenc", "Marketing"),
    ("softw", "Software"),
    ("tech", "Technology"),
];

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct GrowthSettings {
    pub enrichment_enabled: bool,
    pub city_tags_enabled: bool,
    pub attribution_enabled: bool,
    pub city_tag_prefix: String,
}

impl Default for GrowthSettings {
    fn default() -> Self {
        // The migration's own defaults: a workspace that has never opened the screen behaves
        // exactly as the shipped feature does.
        Self {
            enrichment_enabled: true,
            city_tags_enabled: true,
            attribution_enabled: true,
            city_tag_prefix: "City: ".to_string(),
        }
    }
}

pub async fn settings(db: &PgPool, tenant_id: Uuid) -> Result<GrowthSettings, AppError> {
    let row = sqlx::query_as::<_, GrowthSettings>(
        "SELECT enrichment_enabled, city_tags_enabled, attribution_enabled, city_tag_prefix
         FROM growth_settings WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    Ok(row.unwrap_or_default())
}

/// A contact's own domain, or `None` for a free mailbox (and for a row with no email).
pub fn company_domain(email: Option<&str>) -> Option<String> {
    let domain = email?.rsplit_once('@')?.1.trim().to_lowercase();
    if domain.is_empty() || FREE_MAIL.contains(&domain.as_str()) || !domain.contains('.') {
        return None;
    }
    Some(domain)
}

/// The industry word that appears in `haystack`, longest word first so "realestate" wins over
/// "real". `None` when nothing recognisable appears.
pub fn industry_from_words(haystack: &str) -> Option<&'static str> {
    let lower = haystack.to_lowercase();
    INDUSTRY_WORDS
        .iter()
        .filter(|(word, _)| lower.contains(word))
        .max_by_key(|(word, _)| word.len())
        .map(|(_, label)| *label)
}

#[derive(Debug, Default)]
pub struct EnrichOutcome {
    pub domain: Option<String>,
    pub website: Option<String>,
    pub industry: Option<String>,
    pub size: Option<String>,
    pub filled: Vec<String>,
    pub kept: Vec<String>,
}

/// Fill what the capture left empty, from the domain and the workspace's own company record.
///
/// The rule the card states — **never overwrite a typed value** — is enforced by asking each field
/// whether it already holds something and writing only when it does not. `kept` is returned so the
/// screen (and the proof) can show a typed value was deliberately left alone.
pub async fn enrich_contact(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<EnrichOutcome, AppError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        email: Option<String>,
        company: Option<String>,
        company_id: Option<Uuid>,
        metadata: Value,
    }
    let c = sqlx::query_as::<_, Row>(
        "SELECT email, company, company_id, COALESCE(metadata, '{}'::jsonb) AS metadata
         FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound("Contact not found".to_string()))?;

    let mut out = EnrichOutcome::default();
    let domain = company_domain(c.email.as_deref());
    out.domain = domain.clone();

    // The company row this contact points at, if any — its columns are the authoritative store for
    // industry and size, and an existing value there is a typed value too.
    #[derive(sqlx::FromRow)]
    struct Co {
        id: Uuid,
        name: String,
        website: Option<String>,
        industry: Option<String>,
        size: Option<String>,
    }
    let company = match c.company_id {
        Some(id) => {
            sqlx::query_as::<_, Co>(
                "SELECT id, name, website, industry, size FROM companies
             WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?
        }
        None => None,
    };

    // Website: the company's own value first, then the domain. A domain-derived website is only
    // offered when there is a domain and the field is empty.
    if let Some(co) = &company {
        if co
            .website
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
        {
            if let Some(d) = &domain {
                out.website = Some(format!("https://{d}"));
            }
        } else {
            out.kept.push("website (company)".to_string());
            out.website = co.website.clone();
        }
    } else if c
        .metadata
        .get("website")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        if let Some(d) = &domain {
            out.website = Some(format!("https://{d}"));
        }
    } else {
        out.kept.push("website (typed)".to_string());
    }

    // Industry: the company row if it has one, else a word in the domain or the company name.
    let industry = company
        .as_ref()
        .and_then(|co| co.industry.clone())
        .filter(|v| !v.trim().is_empty());
    if let Some(v) = industry.clone() {
        out.kept.push("industry (company)".to_string());
        out.industry = Some(v);
    } else {
        let haystack = format!(
            "{} {}",
            domain.clone().unwrap_or_default(),
            c.company.clone().unwrap_or_default()
        );
        out.industry = industry_from_words(&haystack).map(str::to_string);
    }

    // Size: ONLY from the company record. The number of people at a company cannot be derived
    // honestly from a domain, so when nothing is stored it stays empty.
    if let Some(co) = &company {
        match co.size.clone().filter(|v| !v.trim().is_empty()) {
            Some(v) => {
                out.kept.push("size (company)".to_string());
                out.size = Some(v);
            }
            None => {
                if c.metadata.get("size").and_then(Value::as_str).is_some() {
                    out.kept.push("size (typed)".to_string());
                }
            }
        }
    } else if c.metadata.get("size").and_then(Value::as_str).is_some() {
        out.kept.push("size (typed)".to_string());
    }

    // Write the contact's metadata keys that are absent, one at a time, so a typed value is never
    // replaced. `||` on jsonb is a shallow merge: the right-hand key wins, which is why only the
    // keys we decided are missing are in the object.
    let mut patch = serde_json::Map::new();
    if let Some(v) = &out.website {
        if c.metadata.get("enrich_website").is_none() && c.metadata.get("website").is_none() {
            patch.insert("enrich_website".into(), json!(v));
            out.filled.push("website".into());
        }
    }
    if let Some(v) = &out.industry {
        if c.metadata.get("enrich_industry").is_none()
            && c.metadata.get("industry").is_none()
            && industry.is_none()
        {
            patch.insert("enrich_industry".into(), json!(v));
            out.filled.push("industry".into());
        }
    }
    if let Some(v) = &out.size {
        if c.metadata.get("enrich_size").is_none() && c.metadata.get("size").is_none() {
            patch.insert("enrich_size".into(), json!(v));
            out.filled.push("size".into());
        }
    }
    if !patch.is_empty() {
        sqlx::query(
            "UPDATE contacts SET metadata = COALESCE(metadata, '{}'::jsonb) || $2::jsonb,
                                 updated_at = NOW()
             WHERE id = $1 AND tenant_id = $3",
        )
        .bind(contact_id)
        .bind(Value::Object(patch))
        .bind(tenant_id)
        .execute(db)
        .await?;
    }

    // Fill the company's own empty columns (COALESCE is the never-overwrite rule in SQL).
    if let Some(co) = &company {
        let website = if out.filled.iter().any(|f| f == "website") {
            out.website.clone()
        } else {
            None
        };
        let industry_fill = if out.filled.iter().any(|f| f == "industry") {
            out.industry.clone()
        } else {
            None
        };
        if website.is_some() || industry_fill.is_some() {
            sqlx::query(
                "UPDATE companies SET
                    website = COALESCE(NULLIF(btrim(website), ''), $2),
                    industry = COALESCE(NULLIF(btrim(industry), ''), $3),
                    updated_at = NOW()
                 WHERE id = $1 AND tenant_id = $4",
            )
            .bind(co.id)
            .bind(website)
            .bind(industry_fill)
            .bind(tenant_id)
            .execute(db)
            .await?;
        }
        let _ = &co.name;
    }

    sqlx::query(
        "INSERT INTO contact_enrichment
            (id, tenant_id, contact_id, domain, website, industry, size, source, filled, kept)
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'domain+company', $8, $9)
         ON CONFLICT (tenant_id, contact_id) DO UPDATE SET
            domain = EXCLUDED.domain, website = EXCLUDED.website,
            industry = EXCLUDED.industry, size = EXCLUDED.size,
            filled = EXCLUDED.filled, kept = EXCLUDED.kept",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(contact_id)
    .bind(out.domain.as_deref())
    .bind(out.website.as_deref())
    .bind(out.industry.as_deref())
    .bind(out.size.as_deref())
    .bind(json!(out.filled))
    .bind(json!(out.kept))
    .execute(db)
    .await?;

    Ok(out)
}

/// Find or create the workspace's tag for a city and attach it to the contact, once.
pub async fn apply_city_tag(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    prefix: &str,
) -> Result<Option<String>, AppError> {
    let city: Option<String> = sqlx::query_scalar(
        "SELECT NULLIF(btrim(city), '') FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?
    .flatten();
    let Some(city) = city else { return Ok(None) };
    // A postal code or a street number in the city column is not a city: refuse to mint a tag from
    // something that has no letters in it, and keep the row's own text as typed.
    if !city.chars().any(|c| c.is_alphabetic()) {
        return Ok(None);
    }
    let name = format!("{prefix}{city}");

    let tag_id: Uuid = match sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM tags WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&name)
    .fetch_optional(db)
    .await?
    {
        Some(id) => id,
        None => {
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO tags (id, tenant_id, name, color, description, is_active)
             VALUES ($1, $2, $3, '#64748b', 'Added automatically from the captured address', true)
             RETURNING id",
            )
            .bind(Uuid::new_v4())
            .bind(tenant_id)
            .bind(&name)
            .fetch_one(db)
            .await?
        }
    };

    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM tag_assignments
                       WHERE tag_id = $1 AND entity_type = 'contact' AND entity_id = $2
                         AND tenant_id = $3)",
    )
    .bind(tag_id)
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_one(db)
    .await?;
    if !exists {
        sqlx::query(
            "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id)
             VALUES ($1, $2, 'contact', $3, $4)",
        )
        .bind(Uuid::new_v4())
        .bind(tag_id)
        .bind(contact_id)
        .bind(tenant_id)
        .execute(db)
        .await?;
    }
    Ok(Some(name))
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Attribution {
    pub utm_source: Option<String>,
    pub utm_medium: Option<String>,
    pub utm_campaign: Option<String>,
    pub utm_term: Option<String>,
    pub utm_content: Option<String>,
    pub landing_url: Option<String>,
    pub referrer: Option<String>,
    pub click_id: Option<String>,
}

impl Attribution {
    pub fn from_metadata(metadata: &Value) -> Self {
        let get = |k: &str| {
            metadata
                .get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        Self {
            utm_source: get("utm_source"),
            utm_medium: get("utm_medium"),
            utm_campaign: get("utm_campaign"),
            utm_term: get("utm_term"),
            utm_content: get("utm_content"),
            landing_url: get("landing_url"),
            referrer: get("referrer"),
            click_id: get("click_id"),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.utm_source.is_none()
            && self.utm_medium.is_none()
            && self.utm_campaign.is_none()
            && self.utm_term.is_none()
            && self.utm_content.is_none()
            && self.landing_url.is_none()
            && self.referrer.is_none()
            && self.click_id.is_none()
    }
}

/// Store the campaign/click that produced a lead. One row per contact: a second capture for the
/// same person updates the attribution rather than stacking a second answer.
pub async fn record_attribution(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    a: &Attribution,
) -> Result<(), AppError> {
    if a.is_empty() {
        return Ok(());
    }
    // The contact must belong to this workspace; a foreign id answers not_found instead of writing
    // a row into somebody else's account.
    let owned: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM contacts WHERE id=$1 AND tenant_id=$2)")
            .bind(contact_id)
            .bind(tenant_id)
            .fetch_one(db)
            .await?;
    if !owned {
        return Err(AppError::NotFound("Contact not found".to_string()));
    }
    sqlx::query(
        "INSERT INTO contact_attribution
            (id, tenant_id, contact_id, utm_source, utm_medium, utm_campaign, utm_term,
             utm_content, landing_url, referrer, click_id)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
         ON CONFLICT (tenant_id, contact_id) DO UPDATE SET
            utm_source = COALESCE(EXCLUDED.utm_source, contact_attribution.utm_source),
            utm_medium = COALESCE(EXCLUDED.utm_medium, contact_attribution.utm_medium),
            utm_campaign = COALESCE(EXCLUDED.utm_campaign, contact_attribution.utm_campaign),
            utm_term = COALESCE(EXCLUDED.utm_term, contact_attribution.utm_term),
            utm_content = COALESCE(EXCLUDED.utm_content, contact_attribution.utm_content),
            landing_url = COALESCE(EXCLUDED.landing_url, contact_attribution.landing_url),
            referrer = COALESCE(EXCLUDED.referrer, contact_attribution.referrer),
            click_id = COALESCE(EXCLUDED.click_id, contact_attribution.click_id)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(contact_id)
    .bind(a.utm_source.as_deref())
    .bind(a.utm_medium.as_deref())
    .bind(a.utm_campaign.as_deref())
    .bind(a.utm_term.as_deref())
    .bind(a.utm_content.as_deref())
    .bind(a.landing_url.as_deref())
    .bind(a.referrer.as_deref())
    .bind(a.click_id.as_deref())
    .execute(db)
    .await?;
    Ok(())
}

/// THE capture hook: one call from the contact-create door, so enrichment, the city tag and the
/// attribution cannot be forgotten by a caller. A failure is logged and never fails the create —
/// the contact is the contract, these are side effects.
pub async fn after_contact_captured(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) {
    let cfg = match settings(db, tenant_id).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(tenant = %tenant_id, error = %e, "growth settings unreadable; capture hooks skipped");
            return;
        }
    };
    if cfg.enrichment_enabled {
        if let Err(e) = enrich_contact(db, tenant_id, contact_id).await {
            tracing::warn!(tenant = %tenant_id, contact = %contact_id, error = %e,
                "lead enrichment failed; the contact was saved");
        }
    }
    if cfg.city_tags_enabled {
        if let Err(e) = apply_city_tag(db, tenant_id, contact_id, &cfg.city_tag_prefix).await {
            tracing::warn!(tenant = %tenant_id, contact = %contact_id, error = %e,
                "city tagging failed; the contact was saved");
        }
    }
    if cfg.attribution_enabled {
        let metadata: Value = sqlx::query_scalar(
            "SELECT COALESCE(metadata, '{}'::jsonb) FROM contacts WHERE id=$1 AND tenant_id=$2",
        )
        .bind(contact_id)
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({}));
        let a = Attribution::from_metadata(&metadata);
        if let Err(e) = record_attribution(db, tenant_id, contact_id, &a).await {
            tracing::warn!(tenant = %tenant_id, contact = %contact_id, error = %e,
                "lead-source attribution failed; the contact was saved");
        }
    }
}

// ── 3. keyword reply triggers ────────────────────────────────────────────────────────────────

#[derive(Debug, sqlx::FromRow)]
pub struct Trigger {
    pub id: Uuid,
    pub keyword: String,
    pub tag_id: Option<Uuid>,
    pub stage_id: Option<Uuid>,
    pub reply_subject: Option<String>,
    pub reply_body: Option<String>,
}

/// Queue one email on the account's automation lane — the SAME row shape and lane the automation
/// action uses (`automation_domain`, status `queued`), so the worker's one delivery pass sends it
/// and a message this module queues is indistinguishable from an automation's.
pub async fn queue_mail(
    db: &PgPool,
    tenant_id: Uuid,
    to: &str,
    subject: &str,
    body: &str,
) -> Result<Uuid, AppError> {
    let id = Uuid::new_v4();
    let automation_domain = crate::communications::providers::account_main_domain(db, tenant_id)
        .await
        .map(|base| crate::communications::providers::automation_subdomain(&base));
    sqlx::query(
        "INSERT INTO outbound_messages
            (id, tenant_id, channel, to_address, subject, body, status, automation_domain)
         VALUES ($1, $2, 'email', $3, $4, $5, 'queued', $6)",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(to)
    .bind(subject)
    .bind(body)
    .bind(automation_domain.as_deref())
    .execute(db)
    .await?;
    Ok(id)
}

/// Match `text` against the workspace's active triggers and apply each match.
///
/// Returns one entry per trigger that fired, naming what it did — the console's Test button and the
/// inbound-mail hook both call this, so a person can see exactly what a reply would do before it
/// happens for real.
pub async fn fire_triggers(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    text: &str,
) -> Result<Vec<Value>, AppError> {
    let rows = sqlx::query_as::<_, Trigger>(
        "SELECT id, keyword, tag_id, stage_id, reply_subject, reply_body
         FROM keyword_triggers
         WHERE tenant_id = $1 AND is_active = true
         ORDER BY length(keyword) DESC, keyword ASC",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await?;

    let lower = text.to_lowercase();
    let mut fired = Vec::new();
    for t in rows {
        if !lower.contains(&t.keyword.to_lowercase()) {
            continue;
        }
        let mut did = Vec::new();
        if let Some(tag_id) = t.tag_id {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM tag_assignments WHERE tag_id=$1
                               AND entity_type='contact' AND entity_id=$2 AND tenant_id=$3)",
            )
            .bind(tag_id)
            .bind(contact_id)
            .bind(tenant_id)
            .fetch_one(db)
            .await?;
            if !exists {
                sqlx::query(
                    "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id)
                     VALUES ($1, $2, 'contact', $3, $4)",
                )
                .bind(Uuid::new_v4())
                .bind(tag_id)
                .bind(contact_id)
                .bind(tenant_id)
                .execute(db)
                .await?;
            }
            did.push(json!({"tag_id": tag_id}));
        }
        if let Some(stage_id) = t.stage_id {
            // The contact's newest open deal moves; a contact with no open deal is left alone
            // rather than given a deal nobody asked for.
            let opp: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM opportunities
                 WHERE tenant_id = $1 AND contact_id = $2 AND NOT is_won AND NOT is_lost
                 ORDER BY created_at DESC LIMIT 1",
            )
            .bind(tenant_id)
            .bind(contact_id)
            .fetch_optional(db)
            .await?;
            if let Some(opp_id) = opp {
                let r = sqlx::query(
                    "UPDATE opportunities SET stage_id = $1, stage_entered_at = NOW(),
                                              last_activity_at = NOW(), updated_at = NOW()
                     WHERE id = $2 AND tenant_id = $3",
                )
                .bind(stage_id)
                .bind(opp_id)
                .bind(tenant_id)
                .execute(db)
                .await?;
                if r.rows_affected() > 0 {
                    sqlx::query(
                        "INSERT INTO opportunity_stage_history (id, opportunity_id, to_stage_id)
                         VALUES ($1, $2, $3)",
                    )
                    .bind(Uuid::new_v4())
                    .bind(opp_id)
                    .bind(stage_id)
                    .execute(db)
                    .await?;
                    did.push(json!({"stage_id": stage_id, "opportunity_id": opp_id}));
                }
            }
        }
        if let Some(body) = t.reply_body.as_deref().filter(|b| !b.trim().is_empty()) {
            let to: Option<String> =
                sqlx::query_scalar("SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2")
                    .bind(contact_id)
                    .bind(tenant_id)
                    .fetch_optional(db)
                    .await?
                    .flatten();
            if let Some(to) = to.filter(|e| e.contains('@')) {
                let subject = t
                    .reply_subject
                    .clone()
                    .unwrap_or_else(|| "Here is the sample you asked for".to_string());
                let msg_id = queue_mail(db, tenant_id, &to, &subject, body).await?;
                did.push(json!({"reply_queued": msg_id, "to": to}));
            }
        }
        sqlx::query(
            "UPDATE keyword_triggers SET times_fired = times_fired + 1,
                                         last_fired_at = NOW(), updated_at = NOW()
             WHERE id = $1 AND tenant_id = $2",
        )
        .bind(t.id)
        .bind(tenant_id)
        .execute(db)
        .await?;
        fired.push(json!({"id": t.id, "keyword": t.keyword, "did": did}));
    }
    Ok(fired)
}

/// The inbound-mail hook. Only a genuine, new, human message reaches this (the receiver's own
/// machine-mail filter runs first), and a failure is logged — the message is already stored.
pub async fn on_inbound(db: &PgPool, tenant_id: Uuid, contact_id: Uuid, subject: &str, body: &str) {
    let text = format!("{subject}\n{body}");
    match fire_triggers(db, tenant_id, contact_id, &text).await {
        Ok(fired) if !fired.is_empty() => tracing::info!(
            tenant = %tenant_id, contact = %contact_id, triggers = fired.len(),
            "keyword reply trigger fired"
        ),
        Ok(_) => {}
        Err(e) => tracing::warn!(
            tenant = %tenant_id, contact = %contact_id, error = %e,
            "keyword reply triggers could not be evaluated; the message was stored"
        ),
    }
}

/// 8. Per-tag sync: is this tag allowed to push to `app`?
///
/// No row means YES — the whole-list switch a workspace already has keeps behaving exactly as it did,
/// and a toggle only ever subtracts one tag from the push.
pub async fn tag_sync_allowed(db: &PgPool, tenant_id: Uuid, app: &str, tag_name: &str) -> bool {
    match sqlx::query_scalar::<_, bool>(
        "SELECT enabled FROM tag_sync_toggles
         WHERE tenant_id = $1 AND app = $2 AND lower(tag_name) = lower($3)",
    )
    .bind(tenant_id)
    .bind(app)
    .bind(tag_name)
    .fetch_optional(db)
    .await
    {
        Ok(row) => row.unwrap_or(true),
        Err(e) => {
            tracing::warn!(tenant = %tenant_id, error = %e,
                "tag sync toggle unreadable; the tag is pushed as before");
            true
        }
    }
}
