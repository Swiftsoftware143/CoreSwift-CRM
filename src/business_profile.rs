//! THE BUSINESS PROFILE — one record per workspace, and the only place a company detail is stored.
//!
//! David, 2026-12-08 (kanban t_f88afff0): *"where do merge fields pull from — there must be one place
//! holding business name, address, phone, website, logo, etc."*
//!
//! Before this, a workspace's phone number could live in three places at once (`tenants`, the five
//! signature columns and whatever an author typed into a template) and changing it meant finding all
//! three. This module is the one record:
//!
//! * **`tenant_business_profile`** holds legal + trading name, address, phone, website, support email,
//!   the sender's name and title, the calendar link, the review link and the social handles.
//! * **The logo is not copied here.** It stays in the branding record (`tenants.branding_logo_url`),
//!   which the mailer already embeds as an inline MIME part; this module READS it and publishes it as
//!   the `business.logo_url` token. One logo, one owner, no drift. The Business Profile screen uploads
//!   through the existing branding logo endpoint.
//! * Every consumer reads it through [`load`]/[`BusinessProfile::token_map`]:
//!   `merge_tokens::build_vars` (signatures, emails, broadcasts, automations) and the AI draft prompt.
//!
//! The record is per WORKSPACE (`tenant_id` primary key), so a second workspace of the same owner has
//! its own name and number — the same rule the rest of the tenant-scoped app follows.

use axum::{extract::State, routing::get, Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::merge_tokens::{self, CATALOG};
use crate::AppState;

pub const MAX_NAME: usize = 160;
pub const MAX_ADDRESS: usize = 200;
pub const MAX_PHONE: usize = 60;
pub const MAX_URL: usize = 400;
pub const MAX_EMAIL: usize = 254;

/// The business record. Empty string means "not set" everywhere; [`load`] falls back to the workspace
/// name and the branding logo so a workspace that has never opened the screen still renders.
#[derive(Debug, Clone, Default, Serialize)]
pub struct BusinessProfile {
    pub tenant_id: Uuid,
    pub legal_name: String,
    pub trading_name: String,
    pub address_line1: String,
    pub address_line2: String,
    pub city: String,
    pub region: String,
    pub postal_code: String,
    pub country: String,
    pub phone: String,
    pub website: String,
    pub support_email: String,
    pub sender_name: String,
    pub sender_title: String,
    pub calendar_link: String,
    pub review_link: String,
    pub socials: Value,
    /// Where the logo is served from (from the branding record), absolute when `APP_URL` is known.
    pub logo_url: String,
    /// The workspace name, so a screen can say what it is falling back to.
    pub workspace_name: String,
}

impl BusinessProfile {
    /// The name printed to a customer: trading name, else legal name, else the workspace name.
    pub fn display_name(&self) -> String {
        for candidate in [&self.trading_name, &self.legal_name, &self.workspace_name] {
            if !candidate.trim().is_empty() {
                return candidate.trim().to_string();
            }
        }
        String::new()
    }

    /// The address as ONE line, in the order a letter is read.
    pub fn address_oneline(&self) -> String {
        let city_line = [
            self.city.trim(),
            self.region.trim(),
            self.postal_code.trim(),
        ]
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
        [
            self.address_line1.trim(),
            self.address_line2.trim(),
            city_line.as_str(),
            self.country.trim(),
        ]
        .iter()
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(", ")
    }

    fn social(&self, key: &str) -> String {
        self.socials
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    }

    /// The `business.*` / `sender.*` tokens. This is the ONLY place those keys are built.
    pub fn token_map(&self) -> Vec<(&'static str, String)> {
        vec![
            ("business.name", self.display_name()),
            ("business.legal_name", self.legal_name.trim().to_string()),
            ("business.address", self.address_oneline()),
            (
                "business.address_line1",
                self.address_line1.trim().to_string(),
            ),
            (
                "business.address_line2",
                self.address_line2.trim().to_string(),
            ),
            ("business.city", self.city.trim().to_string()),
            ("business.region", self.region.trim().to_string()),
            ("business.postal_code", self.postal_code.trim().to_string()),
            ("business.country", self.country.trim().to_string()),
            ("business.phone", self.phone.trim().to_string()),
            ("business.website", self.website.trim().to_string()),
            (
                "business.support_email",
                self.support_email.trim().to_string(),
            ),
            ("business.logo", self.logo_url.clone()),
            ("business.logo_url", self.logo_url.clone()),
            (
                "business.calendar_link",
                self.calendar_link.trim().to_string(),
            ),
            ("business.review_link", self.review_link.trim().to_string()),
            ("business.facebook", self.social("facebook")),
            ("business.instagram", self.social("instagram")),
            ("business.linkedin", self.social("linkedin")),
            ("business.x", self.social("x")),
            ("business.youtube", self.social("youtube")),
            ("business.tiktok", self.social("tiktok")),
            ("business.google_business", self.social("google_business")),
            ("sender.name", self.sender_name.trim().to_string()),
            ("sender.title", self.sender_title.trim().to_string()),
        ]
    }

    /// **Required** — what a business cannot trade without: name, street address, phone, website.
    ///
    /// David's rule (2026-12-08): onboarding must not become a form nobody finishes, so only these
    /// block. The compliance items (legal name/EIN where SMS registration is used, privacy policy URL,
    /// opt-in description) are required by the surfaces that mandate them, not by this screen.
    pub fn missing_required(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.display_name().is_empty() {
            out.push("Business name");
        }
        if self.address_line1.trim().is_empty() {
            out.push("Street address");
        }
        if self.city.trim().is_empty() {
            out.push("City");
        }
        if self.region.trim().is_empty() {
            out.push("State / region");
        }
        if self.postal_code.trim().is_empty() {
            out.push("Postal code");
        }
        if self.phone.trim().is_empty() {
            out.push("Phone");
        }
        if self.website.trim().is_empty() {
            out.push("Website");
        }
        out
    }

    /// **Optional** — everything else. A missing optional field never stops activation; its token
    /// renders empty and the signature line that carried it is dropped (see `signatures::tidy`).
    pub fn missing_optional(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.logo_url.is_empty() {
            out.push("Logo");
        }
        if self.support_email.trim().is_empty() {
            out.push("Support email");
        }
        if self.sender_name.trim().is_empty() {
            out.push("Sender name");
        }
        if self.sender_title.trim().is_empty() {
            out.push("Sender title");
        }
        if self.calendar_link.trim().is_empty() {
            out.push("Calendar link");
        }
        if self.review_link.trim().is_empty() {
            out.push("Review link");
        }
        for (key, label) in [
            ("facebook", "Facebook"),
            ("instagram", "Instagram"),
            ("linkedin", "LinkedIn"),
            ("x", "X / Twitter"),
            ("youtube", "YouTube"),
            ("tiktok", "TikTok"),
            ("google_business", "Google Business profile"),
        ] {
            if self.social(key).is_empty() {
                out.push(label);
            }
        }
        out
    }

    /// Everything still missing, required first — kept for callers that want one list.
    pub fn missing(&self) -> Vec<&'static str> {
        let mut out = self.missing_required();
        out.extend(self.missing_optional());
        out
    }
}

/// Read the ONE business record for a workspace.
///
/// Never fails the caller: a workspace that has not filled the form in gets a record whose name falls
/// back to the workspace name and whose logo falls back to the branding logo, so every token still
/// renders something true instead of an error page.
pub async fn load(db: &PgPool, tenant_id: Uuid) -> BusinessProfile {
    let workspace_name: String = sqlx::query_scalar("SELECT name FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();

    let logo_url = crate::branding::load(db, tenant_id)
        .await
        .and_then(|b| b.resolve_logo_url(crate::email::APP_URL))
        .unwrap_or_default();

    let row = sqlx::query(
        "SELECT legal_name, trading_name, address_line1, address_line2, city, region,
                postal_code, country, phone, website, support_email, sender_name, sender_title,
                calendar_link, review_link, socials
           FROM tenant_business_profile
          WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await;

    let mut profile = BusinessProfile {
        tenant_id,
        logo_url,
        workspace_name,
        socials: json!({}),
        ..Default::default()
    };

    if let Ok(Some(r)) = row {
        let s = |k: &str| -> String { r.try_get::<String, _>(k).unwrap_or_default() };
        profile.legal_name = s("legal_name");
        profile.trading_name = s("trading_name");
        profile.address_line1 = s("address_line1");
        profile.address_line2 = s("address_line2");
        profile.city = s("city");
        profile.region = s("region");
        profile.postal_code = s("postal_code");
        profile.country = s("country");
        profile.phone = s("phone");
        profile.website = s("website");
        profile.support_email = s("support_email");
        profile.sender_name = s("sender_name");
        profile.sender_title = s("sender_title");
        profile.calendar_link = s("calendar_link");
        profile.review_link = s("review_link");
        profile.socials = r
            .try_get::<Value, _>("socials")
            .unwrap_or_else(|_| json!({}));
    }

    // A workspace that has set a company PHONE nowhere but has one on its legacy signature is not
    // asked to type it twice: the existing value is the record's value until it is changed here.
    if profile.phone.trim().is_empty() {
        if let Ok(Some(p)) = sqlx::query_scalar::<_, String>(
            "SELECT phone FROM tenant_email_signatures WHERE tenant_id = $1",
        )
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        {
            profile.phone = p;
        }
    }
    if profile.trading_name.trim().is_empty() && profile.legal_name.trim().is_empty() {
        // Nothing typed: the display name is the workspace name (already in `workspace_name`), and the
        // sender name is whatever the legacy signature carried.
        if profile.sender_name.trim().is_empty() {
            if let Ok(Some(n)) = sqlx::query_scalar::<_, String>(
                "SELECT full_name FROM tenant_email_signatures WHERE tenant_id = $1",
            )
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            {
                if !n.trim().is_empty() {
                    profile.sender_name = n;
                }
            }
        }
        if profile.sender_title.trim().is_empty() {
            if let Ok(Some(t)) = sqlx::query_scalar::<_, String>(
                "SELECT job_title FROM tenant_email_signatures WHERE tenant_id = $1",
            )
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            {
                if !t.trim().is_empty() {
                    profile.sender_title = t;
                }
            }
        }
    }

    profile
}

// ── Endpoints ────────────────────────────────────────────────────────────────────────────────────

/// `GET /api/business-profile` — the record, the token catalogue, and what is still missing.
pub async fn get_profile(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let profile = load(&s.db, tenant_id).await;
    let missing = profile.missing();
    let missing_required = profile.missing_required();
    let missing_optional = profile.missing_optional();
    Ok(Json(json!({
        "profile": profile,
        "missing_required": missing_required,
        "missing_optional": missing_optional,
        "required_complete": profile.missing_required().is_empty(),
        "has_record": !profile.legal_name.trim().is_empty()
            || !profile.trading_name.trim().is_empty()
            || !profile.phone.trim().is_empty()
            || !profile.address_oneline().is_empty(),
        "display_name": profile.display_name(),
        "address_oneline": profile.address_oneline(),
        "missing": missing,
        "complete": missing.is_empty(),
        "tokens": CATALOG,
        "note": "This one record is what every signature, email, broadcast, automation and AI draft reads for company, address, phone, website and logo.",
    })))
}

/// The fields the form sends. `None` = "leave as stored"; `Some("")` = "clear it".
#[derive(Debug, Deserialize)]
pub struct BusinessProfileBody {
    #[serde(default)]
    pub legal_name: Option<String>,
    #[serde(default)]
    pub trading_name: Option<String>,
    #[serde(default)]
    pub address_line1: Option<String>,
    #[serde(default)]
    pub address_line2: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub postal_code: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub support_email: Option<String>,
    #[serde(default)]
    pub sender_name: Option<String>,
    #[serde(default)]
    pub sender_title: Option<String>,
    #[serde(default)]
    pub calendar_link: Option<String>,
    #[serde(default)]
    pub review_link: Option<String>,
    /// A flat map of social handles/URLs: facebook, instagram, linkedin, x, youtube. `{}` clears.
    #[serde(default)]
    pub socials: Option<Value>,
}

fn clean(value: Option<String>, max: usize, label: &str) -> Result<Option<String>, AppError> {
    let Some(v) = value else { return Ok(None) };
    let v = v.replace(['\r', '\n', '\t'], " ").trim().to_string();
    if v.chars().count() > max {
        return Err(AppError::Validation(format!(
            "{label} is too long — {max} characters is the maximum."
        )));
    }
    Ok(Some(v))
}

fn clean_email(value: Option<String>) -> Result<Option<String>, AppError> {
    let Some(v) = clean(value, MAX_EMAIL, "Support email")? else {
        return Ok(None);
    };
    if v.is_empty() {
        return Ok(Some(v));
    }
    let mut parts = v.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(AppError::Validation(
            "The support email needs to be an address like support@yourbusiness.com.".into(),
        ));
    };
    if local.is_empty() || !domain.contains('.') || v.contains(char::is_whitespace) {
        return Err(AppError::Validation(
            "The support email needs to be an address like support@yourbusiness.com.".into(),
        ));
    }
    Ok(Some(v))
}

/// `PUT /api/business-profile` — the ONLY writer of the record.
pub async fn put_profile(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<BusinessProfileBody>,
) -> ApiResult<Json<Value>> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let named_nothing = req.legal_name.is_none()
        && req.trading_name.is_none()
        && req.address_line1.is_none()
        && req.address_line2.is_none()
        && req.city.is_none()
        && req.region.is_none()
        && req.postal_code.is_none()
        && req.country.is_none()
        && req.phone.is_none()
        && req.website.is_none()
        && req.support_email.is_none()
        && req.sender_name.is_none()
        && req.sender_title.is_none()
        && req.calendar_link.is_none()
        && req.review_link.is_none()
        && req.socials.is_none();
    if named_nothing {
        return Err(AppError::Validation(
            "Send at least one field to save — an empty request would not change anything.".into(),
        ));
    }

    let legal_name = clean(req.legal_name, MAX_NAME, "Legal name")?;
    let trading_name = clean(req.trading_name, MAX_NAME, "Business name")?;
    let address_line1 = clean(req.address_line1, MAX_ADDRESS, "Address line 1")?;
    let address_line2 = clean(req.address_line2, MAX_ADDRESS, "Address line 2")?;
    let city = clean(req.city, MAX_ADDRESS, "City")?;
    let region = clean(req.region, MAX_ADDRESS, "State or region")?;
    let postal_code = clean(req.postal_code, 30, "Postal code")?;
    let country = clean(req.country, MAX_ADDRESS, "Country")?;
    let phone = clean(req.phone, MAX_PHONE, "Phone")?;
    let website = clean(req.website, MAX_URL, "Website")?;
    let support_email = clean_email(req.support_email)?;
    let sender_name = clean(req.sender_name, MAX_NAME, "Sender name")?;
    let sender_title = clean(req.sender_title, MAX_NAME, "Sender title")?;
    let calendar_link = clean(req.calendar_link, MAX_URL, "Calendar link")?;
    let review_link = clean(req.review_link, MAX_URL, "Review link")?;

    // Socials: only the five we publish, only strings, trimmed. Anything else is dropped rather than
    // stored as a shape no token could read.
    let socials = match req.socials {
        None => None,
        Some(Value::Object(map)) => {
            let mut out = serde_json::Map::new();
            for key in [
                "facebook",
                "instagram",
                "linkedin",
                "x",
                "youtube",
                "tiktok",
                "google_business",
            ] {
                if let Some(v) = map.get(key).and_then(|v| v.as_str()) {
                    let v = v.trim();
                    if !v.is_empty() {
                        if v.chars().count() > MAX_URL {
                            return Err(AppError::Validation(format!(
                                "The {key} link is too long."
                            )));
                        }
                        out.insert(key.to_string(), json!(v));
                    }
                }
            }
            Some(Value::Object(out))
        }
        Some(_) => return Err(AppError::Validation(
            "Social profiles must be sent as a set of links, e.g. {\"linkedin\": \"https://…\"}."
                .into(),
        )),
    };

    sqlx::query(
        "INSERT INTO tenant_business_profile
             (tenant_id, legal_name, trading_name, address_line1, address_line2, city, region,
              postal_code, country, phone, website, support_email, sender_name, sender_title,
              calendar_link, review_link, socials, updated_at)
         VALUES ($1, COALESCE($2,''), COALESCE($3,''), COALESCE($4,''), COALESCE($5,''),
                 COALESCE($6,''), COALESCE($7,''), COALESCE($8,''), COALESCE($9,''),
                 COALESCE($10,''), COALESCE($11,''), COALESCE($12,''), COALESCE($13,''),
                 COALESCE($14,''), COALESCE($15,''), COALESCE($16,''),
                 COALESCE($17, '{}'::jsonb), NOW())
         ON CONFLICT (tenant_id) DO UPDATE
           SET legal_name    = COALESCE($2,  tenant_business_profile.legal_name),
               trading_name  = COALESCE($3,  tenant_business_profile.trading_name),
               address_line1 = COALESCE($4,  tenant_business_profile.address_line1),
               address_line2 = COALESCE($5,  tenant_business_profile.address_line2),
               city          = COALESCE($6,  tenant_business_profile.city),
               region        = COALESCE($7,  tenant_business_profile.region),
               postal_code   = COALESCE($8,  tenant_business_profile.postal_code),
               country       = COALESCE($9,  tenant_business_profile.country),
               phone         = COALESCE($10, tenant_business_profile.phone),
               website       = COALESCE($11, tenant_business_profile.website),
               support_email = COALESCE($12, tenant_business_profile.support_email),
               sender_name   = COALESCE($13, tenant_business_profile.sender_name),
               sender_title  = COALESCE($14, tenant_business_profile.sender_title),
               calendar_link = COALESCE($15, tenant_business_profile.calendar_link),
               review_link   = COALESCE($16, tenant_business_profile.review_link),
               socials       = COALESCE($17, tenant_business_profile.socials),
               updated_at    = NOW()",
    )
    .bind(tenant_id)
    .bind(&legal_name)
    .bind(&trading_name)
    .bind(&address_line1)
    .bind(&address_line2)
    .bind(&city)
    .bind(&region)
    .bind(&postal_code)
    .bind(&country)
    .bind(&phone)
    .bind(&website)
    .bind(&support_email)
    .bind(&sender_name)
    .bind(&sender_title)
    .bind(&calendar_link)
    .bind(&review_link)
    .bind(&socials)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;

    let profile = load(&s.db, tenant_id).await;
    let missing = profile.missing();
    Ok(Json(json!({
        "saved": true,
        "profile": profile,
        "display_name": profile.display_name(),
        "address_oneline": profile.address_oneline(),
        "missing": missing,
        "detail": "Saved. Every signature, email, broadcast and automation now reads this record.",
    })))
}

/// `GET /api/business-profile/tokens` — the catalogue on its own (used by the signature editor and
/// the AI-draft screen).
pub async fn tokens() -> ApiResult<Json<Value>> {
    Ok(Json(json!({
        "tokens": CATALOG,
        "groups": ["Contact", "Business Profile", "Branding logo", "The record", "Platform"],
        "syntax": "{{token}} — double braces, e.g. {{business.phone}}",
        "legacy": merge_tokens::LEGACY,
        "hint": "An unknown token prints its fallback (usually nothing) and is listed as unresolved.",
    })))
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", get(get_profile).put(put_profile))
        .route("/tokens", get(tokens))
        .layer(axum::middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> BusinessProfile {
        BusinessProfile {
            tenant_id: Uuid::nil(),
            trading_name: "Giraudy Capital".into(),
            address_line1: "1 Brickell Ave".into(),
            city: "Miami".into(),
            region: "FL".into(),
            postal_code: "33131".into(),
            phone: "+1 305 555 0100".into(),
            ..Default::default()
        }
    }

    #[test]
    fn display_name_prefers_trading_then_legal_then_workspace() {
        let mut p = sample();
        assert_eq!(p.display_name(), "Giraudy Capital");
        p.trading_name = String::new();
        p.legal_name = "Giraudy Capital LLC".into();
        assert_eq!(p.display_name(), "Giraudy Capital LLC");
        p.legal_name = String::new();
        p.workspace_name = "Acme".into();
        assert_eq!(p.display_name(), "Acme");
    }

    #[test]
    fn the_address_reads_as_one_line() {
        assert_eq!(
            sample().address_oneline(),
            "1 Brickell Ave, Miami, FL, 33131"
        );
    }

    #[test]
    fn the_phone_token_reads_the_record() {
        let map = sample().token_map();
        let phone = map
            .iter()
            .find(|(k, _)| *k == "business.phone")
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_eq!(phone, "+1 305 555 0100");
    }

    #[test]
    fn a_record_with_no_name_or_phone_is_reported_missing() {
        let missing = BusinessProfile::default().missing();
        assert!(missing.contains(&"Business name"));
        assert!(missing.contains(&"Phone"));
    }
}
