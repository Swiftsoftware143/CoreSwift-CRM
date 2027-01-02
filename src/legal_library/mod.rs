//! The per-account LEGAL LIBRARY (David fleet standard, 2026-12-15; bus seq 6104).
//!
//! One account stores its legal text ONCE in `legal_documents` — campaign rules / terms, privacy
//! policy, reward terms and the contact / acknowledgement line — and every campaign, reward and
//! lead-capture form INHERITS that default. An item carries its own override only when the owner
//! explicitly overrides a document for that item (`legal_overrides`, NULL = follow the account
//! default); editing the default updates every item still pointing at it.
//!
//! Presentation:
//!   * admin and portfolio accounts get a plain LINK to ONE shared page per document kind:
//!     `/legal/<doc_key>` (never a page per campaign or per reward);
//!   * every other account opens the resolved text as a POP-UP at the point of use (the public
//!     lead-capture form), with no extra page generated per item.
//!
//! The console screen lives in `www-app/coreswift/modules/legal-library.js`; the MCP tools in
//! [`mcp`]. Reads of published text are served anonymously by [`public_router`] and by the shared
//! page ([`public_page`]); the console router accepts a session or the workspace's own `csk_` key,
//! like `agent_drafts`, so every console action is reachable by an API key and by MCP.

pub mod mcp;

use axum::extract::{Path, Query, Request, State};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Extension, Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// The document kinds every account starts with, in the order the console lists them. A new kind
/// is a free-text `doc_key` (no enum migration for a new document kind — fleet standard §1).
pub const DOC_KINDS: [(&str, &str); 11] = [
    ("campaign_rules", "Campaign rules & terms"),
    ("privacy_policy", "Privacy policy"),
    ("reward_terms", "Reward terms"),
    ("contact_terms", "Contact terms & acknowledgement"),
    ("sms_terms", "SMS terms & consent"),
    ("email_footer", "Email footer legal text"),
    ("landing_footer", "Landing page footer"),
    ("consent_banner", "Consent banner"),
    ("cookie_categories", "Cookie categories"),
    ("affiliate_disclosure", "Affiliate disclosure"),
    ("gdpr", "GDPR & data rights"),
];

/// The document whose `ack_line` sits beside the submit / claim / enter action on a public form.
pub const ACK_DOC_KEY: &str = "contact_terms";

/// The three documents a public lead-capture form points at (rules, privacy, acknowledgement).
pub const FORM_DOC_KEYS: [&str; 3] = ["campaign_rules", "privacy_policy", "contact_terms"];

/// Every consumer surface and the account document it reads BY REFERENCE. A surface stores only an
/// explicit override (`legal_surface_overrides`); otherwise it resolves the account default for its
/// document kind through the ONE resolver — never its own copy of the wording.
pub const SURFACES: [(&str, &str, &str); 10] = [
    ("campaign_terms", "campaign_rules", "Campaign terms"),
    (
        "checkout_ack",
        "contact_terms",
        "Checkout / acknowledgement line",
    ),
    ("privacy_notice", "privacy_policy", "Privacy notice"),
    ("reward_terms", "reward_terms", "Reward terms"),
    ("email_footer", "email_footer", "Email footer"),
    ("sms_legal_line", "sms_terms", "SMS legal line"),
    (
        "landing_page_footer",
        "landing_footer",
        "Landing page footer",
    ),
    ("consent_banner", "consent_banner", "Consent banner"),
    (
        "affiliate_disclosure",
        "affiliate_disclosure",
        "Affiliate disclosure",
    ),
    ("gdpr", "gdpr", "GDPR & data rights"),
];

/// Pre-populated sample legal text: the last step of the resolver chain and the starting row every
/// account gets, so no screen or send is ever blank. Owners edit the account default in place.
pub struct SampleDoc {
    pub doc_key: &'static str,
    pub title: &'static str,
    pub body: &'static str,
    pub ack_line: Option<&'static str>,
}

pub const SAMPLE_DOCS: &[SampleDoc] = &[
    SampleDoc {
        doc_key: "campaign_rules",
        title: "Campaign rules & terms",
        body: "These campaign rules explain how this offer works. By entering or taking part you agree to these rules and confirm that the information you provide is accurate. One entry per person unless stated otherwise. Incomplete, late or automated entries are not accepted. The organiser may change or end the campaign where the law allows and will post any change here. Questions about this campaign can be sent to the contact address shown on this page.",
        ack_line: None,
    },
    SampleDoc {
        doc_key: "privacy_policy",
        title: "Privacy policy",
        body: "We respect your privacy. We collect the details you give us (such as your name, email address and phone number) and information about how you use our pages so we can respond to your request, provide the service and improve it. We do not sell your personal information. We keep your details only as long as needed for these purposes or as the law requires. You can ask to see, correct or delete your information by contacting us using the details on this page.",
        ack_line: None,
    },
    SampleDoc {
        doc_key: "reward_terms",
        title: "Reward terms",
        body: "Reward terms: rewards are offered subject to availability and the programme rules shown here. Points, credits or vouchers have no cash value unless stated, cannot be transferred without permission and may expire. The programme may be changed or withdrawn where the law allows. Fraudulent or duplicate accounts are not eligible. Contact us if you have a question about a reward.",
        ack_line: None,
    },
    SampleDoc {
        doc_key: "contact_terms",
        title: "Contact terms & acknowledgement",
        body: "By submitting this form you agree that we may contact you using the details you provide to answer your request. You can ask us to stop contacting you at any time.",
        ack_line: Some("I agree to the terms and the privacy policy and consent to be contacted about this request."),
    },
    SampleDoc {
        doc_key: "sms_terms",
        title: "SMS terms & consent",
        body: "By providing your mobile number and opting in, you agree to receive text messages about your request and related updates. Message and data rates may apply. Message frequency varies. Reply STOP to opt out or HELP for help. Consent is not a condition of any purchase.",
        ack_line: None,
    },
    SampleDoc {
        doc_key: "email_footer",
        title: "Email footer legal text",
        body: "You are receiving this email because you asked us for information or because you have a relationship with us. We do not sell your personal information. If you would rather not receive these emails, use the unsubscribe link and we will stop.",
        ack_line: None,
    },
    SampleDoc {
        doc_key: "landing_footer",
        title: "Landing page footer",
        body: "We respect your privacy. Your details are used only to respond to your request and are handled as described in our privacy policy. Contact us at any time to ask a question or to have your details removed.",
        ack_line: None,
    },
    SampleDoc {
        doc_key: "consent_banner",
        title: "Consent banner",
        body: "We use cookies and similar tools to keep this site working and to understand how it is used. Choose Accept to allow all, or Reject to allow only what is needed. You can change your choice at any time. See our privacy policy for details.",
        ack_line: None,
    },
    SampleDoc {
        doc_key: "cookie_categories",
        title: "Cookie categories",
        body: "Necessary (always on)\nPreferences\nAnalytics\nMarketing",
        ack_line: None,
    },
    SampleDoc {
        doc_key: "affiliate_disclosure",
        title: "Affiliate disclosure",
        body: "Some links on this page may be affiliate links. If you buy through them we may earn a commission at no extra cost to you. Recommendations are based on our own judgement and are not influenced by payment.",
        ack_line: None,
    },
    SampleDoc {
        doc_key: "gdpr",
        title: "GDPR & data rights",
        body: "You have the right to ask what personal data we hold about you, to correct it, to ask us to delete it and to object to certain uses. You can also ask us to provide your data in a portable format. To make a request, contact us using the details on this page. You may complain to your local data protection authority.",
        ack_line: None,
    },
];

pub fn sample_for(doc_key: &str) -> Option<&'static SampleDoc> {
    SAMPLE_DOCS.iter().find(|s| s.doc_key == doc_key)
}

pub fn surface_doc_key(surface: &str) -> Option<&'static str> {
    SURFACES
        .iter()
        .find(|(s, _, _)| *s == surface)
        .map(|(_, k, _)| *k)
}

pub fn surface_label(surface: &str) -> String {
    SURFACES
        .iter()
        .find(|(s, _, _)| *s == surface)
        .map(|(_, _, l)| (*l).to_string())
        .unwrap_or_else(|| surface.replace('_', " "))
}

/// Validate a surface name from a URL or console field.
pub fn norm_surface(raw: &str) -> Result<String, AppError> {
    let s = raw.trim().to_ascii_lowercase().replace('-', "_");
    if surface_doc_key(&s).is_none() {
        return Err(AppError::Validation(
            "That is not a legal surface. Use one of the surfaces listed in the legal library."
                .into(),
        ));
    }
    Ok(s)
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct LegalDocument {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub doc_key: String,
    pub title: String,
    pub body: String,
    pub ack_line: Option<String>,
    pub is_published: bool,
    pub version: i32,
    pub updated_by: Option<Uuid>,
    pub updated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// One document as a surface resolves it: `item override` → `account default` → `unset`
/// (never another account's text, never a global constant in code).
#[derive(Debug, Clone, Serialize)]
pub struct ResolvedDoc {
    pub doc_key: String,
    pub label: String,
    pub title: String,
    pub body: String,
    pub ack_line: Option<String>,
    /// `"override"` | `"account_default"` | `"unset"`
    pub source: String,
    pub version: Option<i32>,
    pub is_published: bool,
}

pub fn label_for(doc_key: &str) -> String {
    DOC_KINDS
        .iter()
        .find(|(k, _)| *k == doc_key)
        .map(|(_, l)| (*l).to_string())
        .unwrap_or_else(|| doc_key.replace('_', " "))
}

/// Normalise a document key from a URL or a console field: lower-case, `-` to `_`, and the three
/// short aliases the fleet standard names. Refuses anything else rather than inventing a row.
pub fn norm_doc_key(raw: &str) -> Result<String, AppError> {
    let lowered = raw.trim().to_ascii_lowercase().replace('-', "_");
    let key = match lowered.as_str() {
        "terms" => "campaign_rules",
        "privacy" => "privacy_policy",
        other => other,
    };
    let mut chars = key.chars();
    let ok = matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && key.len() <= 64
        && key.len() >= 2
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !ok {
        return Err(AppError::Validation(
            "That is not a legal document key. Use letters, digits and underscores, for example privacy_policy.".into(),
        ));
    }
    Ok(key.to_string())
}

fn clean_field(
    raw: &str,
    max: usize,
    label: &str,
    required: bool,
) -> Result<Option<String>, AppError> {
    let t = crate::lead_capture::strip_controls(raw).trim().to_string();
    if t.is_empty() {
        if required {
            return Err(AppError::Validation(format!("{label} is required.")));
        }
        return Ok(None);
    }
    if t.chars().count() > max {
        return Err(AppError::Validation(format!(
            "{label} is too long ({max} characters maximum)."
        )));
    }
    Ok(Some(t))
}

/// Is this tenant an admin / portfolio account? It decides presentation only: a plain LINK to the
/// one shared legal page instead of a pop-up. Same authority as the deletion guard
/// (`tenant_purge::guarded_workspace`): `is_portfolio`, an owner marker, or the portfolio registry.
pub async fn is_portfolio_account(db: &PgPool, tenant_id: Uuid) -> Result<bool, AppError> {
    let row: Option<(String, String, Option<bool>)> = sqlx::query_as(
        "SELECT COALESCE(name, ''), COALESCE(slug, ''), is_portfolio FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let Some((name, slug, flag)) = row else {
        return Ok(false);
    };
    if flag.unwrap_or(false) {
        return Ok(true);
    }
    if crate::tenant_purge::protected_marker(&name, &slug).is_some() {
        return Ok(true);
    }
    // The registry is a tenant table; read it in the service scope so a customer's own request can
    // still recognise a portfolio company whose registry row hangs off the hub's workspace.
    let hit = crate::tenant_context::service(crate::tenant_purge::portfolio_registry_hit(
        db, tenant_id, &name, &slug,
    ))
    .await?;
    Ok(hit.is_some())
}

/// Resolve ONE document for one account, with an optional item-level override object.
pub async fn resolve_doc(
    db: &PgPool,
    tenant_id: Uuid,
    doc_key: &str,
    overrides: Option<&Value>,
    public_only: bool,
) -> Result<ResolvedDoc, AppError> {
    resolve_chain(db, tenant_id, None, doc_key, overrides, public_only).await
}

/// Resolve ONE consumer surface by name through THE ONE resolver:
/// `surface override -> item override -> account default -> pre-populated sample`.
pub async fn resolve_surface(
    db: &PgPool,
    tenant_id: Uuid,
    surface: &str,
    overrides: Option<&Value>,
    public_only: bool,
) -> Result<ResolvedDoc, AppError> {
    let key = surface_doc_key(surface)
        .ok_or_else(|| AppError::Validation(format!("Unknown legal surface: {surface}")))?;
    resolve_chain(db, tenant_id, Some(surface), key, overrides, public_only).await
}

/// THE ONE RESOLVER. Never another account's text and never a constant hard-coded in a consumer.
pub async fn resolve_chain(
    db: &PgPool,
    tenant_id: Uuid,
    surface: Option<&str>,
    doc_key: &str,
    overrides: Option<&Value>,
    public_only: bool,
) -> Result<ResolvedDoc, AppError> {
    let label = label_for(doc_key);
    let account: Option<LegalDocument> = if public_only {
        sqlx::query_as(
            "SELECT * FROM legal_documents
              WHERE tenant_id = $1 AND doc_key = $2 AND is_published = true",
        )
        .bind(tenant_id)
        .bind(doc_key)
        .fetch_optional(db)
        .await?
    } else {
        sqlx::query_as("SELECT * FROM legal_documents WHERE tenant_id = $1 AND doc_key = $2")
            .bind(tenant_id)
            .bind(doc_key)
            .fetch_optional(db)
            .await?
    };

    // 1. SURFACE override: stored only when a surface explicitly overrides its document.
    if let Some(s) = surface {
        let row: Option<(Option<String>, String, Option<String>)> = sqlx::query_as(
            "SELECT title, body, ack_line FROM legal_surface_overrides
              WHERE tenant_id = $1 AND surface = $2",
        )
        .bind(tenant_id)
        .bind(s)
        .fetch_optional(db)
        .await?;
        if let Some((title, body, ack)) = row {
            if !body.trim().is_empty() {
                let title = title
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| {
                        account
                            .as_ref()
                            .map(|a| a.title.trim().to_string())
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| label.clone())
                    });
                return Ok(ResolvedDoc {
                    doc_key: doc_key.to_string(),
                    label: label.clone(),
                    title,
                    body,
                    ack_line: ack.or_else(|| account.as_ref().and_then(|a| a.ack_line.clone())),
                    source: "surface_override".to_string(),
                    version: None,
                    is_published: true,
                });
            }
        }
    }

    // 2. ITEM override (one form / campaign explicitly overrides this document).
    let override_obj = overrides
        .and_then(|o| o.get(doc_key))
        .filter(|v| v.is_object());
    if let Some(o) = override_obj {
        let body = o
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !body.trim().is_empty() {
            let title = o
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    account
                        .as_ref()
                        .map(|a| a.title.trim().to_string())
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or_else(|| label.clone());
            let ack = match o.get("ack_line") {
                Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
                Some(Value::String(_)) => None,
                _ => account.as_ref().and_then(|a| a.ack_line.clone()),
            };
            return Ok(ResolvedDoc {
                doc_key: doc_key.to_string(),
                label,
                title,
                body,
                ack_line: ack,
                source: "override".to_string(),
                version: None,
                is_published: account.as_ref().map(|a| a.is_published).unwrap_or(true),
            });
        }
    }

    // 3. ACCOUNT default. An empty draft falls through to the pre-populated sample.
    if let Some(a) = account {
        if !a.body.trim().is_empty() {
            return Ok(ResolvedDoc {
                doc_key: a.doc_key,
                label: label.clone(),
                title: if a.title.trim().is_empty() {
                    label
                } else {
                    a.title
                },
                body: a.body,
                ack_line: a.ack_line,
                source: "account_default".to_string(),
                version: Some(a.version),
                is_published: a.is_published,
            });
        }
    }

    // 4. PRE-POPULATED SAMPLE — every account has usable legal text from day one.
    if let Some(s) = sample_for(doc_key) {
        return Ok(ResolvedDoc {
            doc_key: doc_key.to_string(),
            label,
            title: s.title.to_string(),
            body: s.body.to_string(),
            ack_line: s.ack_line.map(str::to_string),
            source: "sample".to_string(),
            version: None,
            is_published: true,
        });
    }

    Ok(ResolvedDoc {
        doc_key: doc_key.to_string(),
        label,
        title: String::new(),
        body: String::new(),
        ack_line: None,
        source: "unset".to_string(),
        version: None,
        is_published: false,
    })
}

/// Write the pre-populated sample rows for one account where none exist (never overwrites an
/// owner's edited default). Called on the console read path and by the boot pass.
pub async fn ensure_samples(db: &PgPool, tenant_id: Uuid) -> Result<usize, sqlx::Error> {
    let mut inserted = 0usize;
    for s in SAMPLE_DOCS {
        let res = sqlx::query(
            "INSERT INTO legal_documents
                (id, tenant_id, doc_key, title, body, ack_line, is_published, version)
             VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, true, 1)
             ON CONFLICT (tenant_id, doc_key) DO NOTHING",
        )
        .bind(tenant_id)
        .bind(s.doc_key)
        .bind(s.title)
        .bind(s.body)
        .bind(s.ack_line)
        .execute(db)
        .await?;
        inserted += res.rows_affected() as usize;
    }
    Ok(inserted)
}

/// Boot pass: pre-populate sample legal text for every existing account (never a blank page).
pub async fn ensure_samples_all(db: &PgPool) -> Result<usize, sqlx::Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM tenants")
        .fetch_all(db)
        .await?;
    let mut total = 0usize;
    for id in ids {
        total += ensure_samples(db, id).await?;
    }
    Ok(total)
}

/// Everything the public lead-capture form needs: whether this account is shown links (admin /
/// portfolio) or pop-ups, the three resolved documents (published only) and the acknowledgement
/// line that renders beside the submit action.
pub struct FormLegalView {
    pub portfolio: bool,
    pub docs: Vec<ResolvedDoc>,
    pub ack_line: Option<String>,
}

pub async fn form_legal_view(
    db: &PgPool,
    tenant_id: Uuid,
    overrides: Option<&Value>,
) -> Result<FormLegalView, AppError> {
    let portfolio = is_portfolio_account(db, tenant_id).await?;
    let mut docs = Vec::new();
    for key in FORM_DOC_KEYS {
        let surface = match key {
            "campaign_rules" => "campaign_terms",
            "privacy_policy" => "privacy_notice",
            _ => "checkout_ack",
        };
        docs.push(resolve_surface(db, tenant_id, surface, overrides, true).await?);
    }
    let ack_line = docs
        .iter()
        .find(|d| d.doc_key == ACK_DOC_KEY)
        .and_then(|d| d.ack_line.clone())
        .or_else(|| {
            docs.iter()
                .find(|d| d.doc_key == "campaign_rules")
                .and_then(|d| d.ack_line.clone())
        });
    Ok(FormLegalView {
        portfolio,
        docs,
        ack_line,
    })
}

// ── console router: session OR the workspace's own csk_ key ────────────────────────────────────

fn bearer(req: &Request) -> Option<String> {
    req.headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// Same credential shape as `agent_drafts`: an issued `csk_` key (metered, role from the key row)
/// or a console session JWT — both end in the same `Claims`, so a handler never asks which door.
async fn key_or_session(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let token = bearer(&req).ok_or(AppError::Unauthorized)?;
    let claims = if token.starts_with("csk_") {
        let (tenant, key_id) = crate::external_api::resolve_key(&state, req.headers()).await?;
        let (user_id, role): (Option<Uuid>, String) = sqlx::query_as(
            "SELECT user_id, api_role FROM personal_api_keys WHERE id = $1 AND is_active = true",
        )
        .bind(key_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::Unauthorized)?;
        let now = Utc::now().timestamp() as usize;
        Claims {
            sub: user_id.unwrap_or(key_id).to_string(),
            aid: tenant.to_string(),
            role,
            wsid: None,
            exp: now + 120,
            iat: now,
            aud: Some("coreswift-api".into()),
            iss: Some("coreswift".into()),
            scope: None,
        }
    } else {
        crate::tenant_context::service(crate::auth::middleware::authenticate_bearer(&state, &token))
            .await?
    };
    let tenant = Uuid::parse_str(&claims.aid).ok();
    req.extensions_mut().insert(claims);
    Ok(crate::tenant_context::scope(tenant, next.run(req)).await)
}

fn tenant_of(claims: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)
}

fn require_admin(claims: &Claims) -> Result<(), AppError> {
    // A console session's account admin (all the role spellings the app carries) OR the workspace's
    // own issued key (`workspace` / `read_write_no_delete`), which is the same authority the console
    // action has — the fleet standard requires every console action to be reachable by API key and
    // MCP. A `read_only` key never reaches a write (the boundary refuses it with 403 first).
    if crate::auth::middleware::is_account_admin(&claims.role)
        || claims.role == "impersonated"
        || matches!(
            claims.role.as_str(),
            "workspace" | "read_write_no_delete" | "read_write"
        )
    {
        Ok(())
    } else {
        Err(AppError::ForbiddenReason(
            "Only an account admin can change the legal library.".into(),
        ))
    }
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/documents", get(list_documents))
        .route("/documents/:doc_key", get(get_document).put(set_document))
        .route("/surfaces", get(list_surfaces))
        .route(
            "/surfaces/:surface",
            put(set_surface_override).delete(clear_surface_override),
        )
        .route("/items/:item_kind/:item_id", get(item_documents))
        .route(
            "/items/:item_kind/:item_id/override/:doc_key",
            put(set_override).delete(clear_override),
        )
        .layer(middleware::from_fn_with_state(state, key_or_session))
}

/// GET /api/legal-library/documents — the account's library plus the kinds every account has.
pub async fn list_documents(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&claims)?;
    // Never a blank page: pre-populate samples for this account if it has none yet.
    let _ = ensure_samples(&state.db, tenant).await;
    let docs: Vec<LegalDocument> =
        sqlx::query_as("SELECT * FROM legal_documents WHERE tenant_id = $1 ORDER BY doc_key")
            .bind(tenant)
            .fetch_all(&state.db)
            .await?;
    let portfolio = is_portfolio_account(&state.db, tenant).await?;
    let mut surfaces = Vec::new();
    for (surface, doc_key, slabel) in SURFACES {
        let d = resolve_surface(&state.db, tenant, surface, None, false).await?;
        surfaces.push(json!({
            "surface": surface,
            "label": slabel,
            "doc_key": doc_key,
            "source": d.source,
            "title": d.title,
            "body": d.body,
            "ack_line": d.ack_line,
        }));
    }
    let kinds: Vec<Value> = DOC_KINDS
        .iter()
        .map(|(key, label)| {
            let doc = docs.iter().find(|d| d.doc_key == *key);
            json!({
                "doc_key": key,
                "label": label,
                "title": doc.map(|d| d.title.clone()).unwrap_or_else(|| (*label).to_string()),
                "body": doc.map(|d| d.body.clone()).unwrap_or_default(),
                "ack_line": doc.and_then(|d| d.ack_line.clone()),
                "is_published": doc.map(|d| d.is_published).unwrap_or(false),
                "version": doc.map(|d| d.version).unwrap_or(0),
                "updated_at": doc.map(|d| d.updated_at),
                "set": doc.is_some(),
            })
        })
        .collect();
    Ok(Json(json!({
        "documents": kinds,
        "surfaces": surfaces,
        "rows": docs.len(),
        "is_portfolio": portfolio,
        "presentation": if portfolio { "link" } else { "popup" },
        "shared_page_base": "/legal",
        "item_kinds": ["prequal_form", "campaign"],
    })))
}

/// GET /api/legal-library/surfaces — every consumer surface resolved through the ONE chain.
pub async fn list_surfaces(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&claims)?;
    let _ = ensure_samples(&state.db, tenant).await;
    let mut surfaces = Vec::new();
    for (surface, doc_key, slabel) in SURFACES {
        let d = resolve_surface(&state.db, tenant, surface, None, false).await?;
        surfaces.push(json!({
            "surface": surface,
            "label": slabel,
            "doc_key": doc_key,
            "source": d.source,
            "title": d.title,
            "body": d.body,
            "ack_line": d.ack_line,
        }));
    }
    Ok(Json(json!({ "surfaces": surfaces })))
}

/// PUT /api/legal-library/surfaces/:surface — an EXPLICIT override for one surface only. Absent
/// (or cleared) the surface reads the account default for its document kind.
pub async fn set_surface_override(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(raw_surface): Path<String>,
    Json(req): Json<OverrideInput>,
) -> ApiResult<Json<Value>> {
    require_admin(&claims)?;
    let tenant = tenant_of(&claims)?;
    let surface = norm_surface(&raw_surface)?;
    let doc_key = surface_doc_key(&surface).unwrap_or("");
    let body = clean_field(&req.body, 50_000, "The surface text", true)?.unwrap_or_default();
    let title = clean_field(req.title.as_deref().unwrap_or(""), 200, "The title", false)?;
    let ack = clean_field(
        req.ack_line.as_deref().unwrap_or(""),
        500,
        "The acknowledgement line",
        false,
    )?;
    let writer = Uuid::parse_str(&claims.sub).ok();
    sqlx::query(
        "INSERT INTO legal_surface_overrides
            (id, tenant_id, surface, doc_key, title, body, ack_line, updated_by)
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (tenant_id, surface) DO UPDATE SET
            doc_key = EXCLUDED.doc_key,
            title = EXCLUDED.title,
            body = EXCLUDED.body,
            ack_line = EXCLUDED.ack_line,
            updated_by = EXCLUDED.updated_by,
            updated_at = now()",
    )
    .bind(tenant)
    .bind(&surface)
    .bind(doc_key)
    .bind(title)
    .bind(body)
    .bind(ack)
    .bind(writer)
    .execute(&state.db)
    .await?;
    let doc = resolve_surface(&state.db, tenant, &surface, None, false).await?;
    Ok(Json(json!({ "surface": surface, "document": doc })))
}

/// DELETE /api/legal-library/surfaces/:surface — the surface follows the account default again.
pub async fn clear_surface_override(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(raw_surface): Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&claims)?;
    let tenant = tenant_of(&claims)?;
    let surface = norm_surface(&raw_surface)?;
    sqlx::query("DELETE FROM legal_surface_overrides WHERE tenant_id = $1 AND surface = $2")
        .bind(tenant)
        .bind(&surface)
        .execute(&state.db)
        .await?;
    let doc = resolve_surface(&state.db, tenant, &surface, None, false).await?;
    Ok(Json(json!({ "surface": surface, "document": doc })))
}

/// GET /api/legal-library/documents/:doc_key — one account default (even if not published yet).
pub async fn get_document(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(doc_key): Path<String>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&claims)?;
    let key = norm_doc_key(&doc_key)?;
    let resolved = resolve_doc(&state.db, tenant, &key, None, false).await?;
    Ok(Json(json!({ "document": resolved })))
}

#[derive(Debug, Deserialize)]
pub struct DocumentInput {
    pub title: Option<String>,
    pub body: Option<String>,
    pub ack_line: Option<String>,
    pub is_published: Option<bool>,
}

/// PUT /api/legal-library/documents/:doc_key — write the account default ONCE. A single UPDATE on
/// one row, so every item still pointing at it reflects the change immediately.
pub async fn set_document(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(doc_key): Path<String>,
    Json(req): Json<DocumentInput>,
) -> ApiResult<Json<Value>> {
    require_admin(&claims)?;
    let tenant = tenant_of(&claims)?;
    let key = norm_doc_key(&doc_key)?;
    let writer = Uuid::parse_str(&claims.sub).ok();
    let body = clean_field(
        req.body.as_deref().unwrap_or(""),
        50_000,
        "The legal text",
        true,
    )?
    .unwrap_or_default();
    let title = match req.title.as_deref() {
        Some(t) => clean_field(t, 200, "The title", false)?.unwrap_or_else(|| label_for(&key)),
        None => label_for(&key),
    };
    let ack_line = match req.ack_line.as_deref() {
        Some(a) => clean_field(a, 500, "The acknowledgement line", false)?,
        None => None,
    };
    let published = req.is_published.unwrap_or(true);
    let doc: LegalDocument = sqlx::query_as(
        "INSERT INTO legal_documents
            (id, tenant_id, doc_key, title, body, ack_line, is_published, updated_by)
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (tenant_id, doc_key) DO UPDATE SET
            title = EXCLUDED.title,
            body = EXCLUDED.body,
            ack_line = EXCLUDED.ack_line,
            is_published = EXCLUDED.is_published,
            version = legal_documents.version + 1,
            updated_by = EXCLUDED.updated_by,
            updated_at = now()
         RETURNING *",
    )
    .bind(tenant)
    .bind(&key)
    .bind(&title)
    .bind(&body)
    .bind(&ack_line)
    .bind(published)
    .bind(writer)
    .fetch_one(&state.db)
    .await?;
    Ok(Json(json!({ "document": doc })))
}

fn item_table(kind: &str) -> Result<&'static str, AppError> {
    match kind {
        "prequal_form" => Ok("prequal_forms"),
        "campaign" => Ok("email_campaigns"),
        _ => Err(AppError::Validation(
            "That is not a kind of item that carries legal terms. Use prequal_form or campaign."
                .into(),
        )),
    }
}

/// Load one item's override object, proving it belongs to this workspace. `Ok((exists, object))`.
async fn load_item_overrides(
    db: &PgPool,
    tenant: Uuid,
    kind: &str,
    id: Uuid,
) -> Result<Option<Value>, AppError> {
    let row: Option<Option<Value>> = match kind {
        "prequal_form" => {
            sqlx::query_scalar(
                "SELECT legal_overrides FROM prequal_forms WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tenant)
            .fetch_optional(db)
            .await?
        }
        "campaign" => {
            sqlx::query_scalar(
                "SELECT legal_overrides FROM email_campaigns WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tenant)
            .fetch_optional(db)
            .await?
        }
        _ => return Err(AppError::Validation(
            "That is not a kind of item that carries legal terms. Use prequal_form or campaign."
                .into(),
        )),
    };
    Ok(row.map(|o| o.unwrap_or_else(|| Value::Object(Map::new()))))
}

/// GET /api/legal-library/items/:item_kind/:item_id — the item's resolved documents (override else
/// account default) with which source each came from.
pub async fn item_documents(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((kind, raw_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&claims)?;
    let id = Uuid::parse_str(raw_id.trim())
        .map_err(|_| AppError::Validation("That is not an item id.".into()))?;
    item_table(&kind)?;
    let overrides = load_item_overrides(&state.db, tenant, &kind, id)
        .await?
        .ok_or_else(|| AppError::NotFound("Item not found".into()))?;
    let mut documents = Vec::new();
    for (key, _) in DOC_KINDS {
        documents.push(resolve_doc(&state.db, tenant, key, Some(&overrides), false).await?);
    }
    Ok(Json(json!({
        "item_kind": kind,
        "item_id": id,
        "has_override": !overrides.as_object().map(|o| o.is_empty()).unwrap_or(true),
        "overrides": overrides,
        "documents": documents,
    })))
}

#[derive(Debug, Deserialize)]
pub struct OverrideInput {
    pub title: Option<String>,
    pub body: String,
    pub ack_line: Option<String>,
}

/// PUT /api/legal-library/items/:item_kind/:item_id/override/:doc_key — override ONE document for
/// ONE item. The inherited value is never copied here; the column holds the override only.
pub async fn set_override(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((kind, raw_id, raw_key)): Path<(String, String, String)>,
    Json(req): Json<OverrideInput>,
) -> ApiResult<Json<Value>> {
    require_admin(&claims)?;
    let tenant = tenant_of(&claims)?;
    let id = Uuid::parse_str(raw_id.trim())
        .map_err(|_| AppError::Validation("That is not an item id.".into()))?;
    let key = norm_doc_key(&raw_key)?;
    let body = clean_field(&req.body, 50_000, "The override text", true)?.unwrap_or_default();
    let mut obj = Map::new();
    obj.insert("body".to_string(), Value::String(body));
    if let Some(t) = req.title.as_deref() {
        if let Some(clean) = clean_field(t, 200, "The title", false)? {
            obj.insert("title".to_string(), Value::String(clean));
        }
    }
    if let Some(a) = req.ack_line.as_deref() {
        match clean_field(a, 500, "The acknowledgement line", false)? {
            Some(clean) => {
                obj.insert("ack_line".to_string(), Value::String(clean));
            }
            None => {
                obj.insert("ack_line".to_string(), Value::String(String::new()));
            }
        }
    }
    let sql = match kind.as_str() {
        "prequal_form" => {
            "UPDATE prequal_forms
                SET legal_overrides = jsonb_set(
                        COALESCE(legal_overrides, '{}'::jsonb),
                        ARRAY[$1]::text[],
                        $2::jsonb,
                        true
                    ),
                    updated_at = now()
              WHERE id = $3 AND tenant_id = $4
             RETURNING legal_overrides"
        }
        "campaign" => {
            "UPDATE email_campaigns
                SET legal_overrides = jsonb_set(
                        COALESCE(legal_overrides, '{}'::jsonb),
                        ARRAY[$1]::text[],
                        $2::jsonb,
                        true
                    ),
                    updated_at = now()
              WHERE id = $3 AND tenant_id = $4
             RETURNING legal_overrides"
        }
        _ => return Err(AppError::Validation(
            "That is not a kind of item that carries legal terms. Use prequal_form or campaign."
                .into(),
        )),
    };
    let overrides: Option<Option<Value>> = sqlx::query_scalar(sql)
        .bind(&key)
        .bind(Value::Object(obj).to_string())
        .bind(id)
        .bind(tenant)
        .fetch_optional(&state.db)
        .await?;
    let Some(overrides) = overrides else {
        return Err(AppError::NotFound("Item not found".into()));
    };
    let overrides = overrides.unwrap_or_else(|| Value::Object(Map::new()));
    let resolved = resolve_doc(&state.db, tenant, &key, Some(&overrides), false).await?;
    Ok(Json(
        json!({ "document": resolved, "overrides": overrides }),
    ))
}

/// DELETE /api/legal-library/items/:item_kind/:item_id/override/:doc_key — return the item to the
/// account default (the column returns to NULL when no override remains).
pub async fn clear_override(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((kind, raw_id, raw_key)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    require_admin(&claims)?;
    let tenant = tenant_of(&claims)?;
    let id = Uuid::parse_str(raw_id.trim())
        .map_err(|_| AppError::Validation("That is not an item id.".into()))?;
    let key = norm_doc_key(&raw_key)?;
    let sql = match kind.as_str() {
        "prequal_form" => {
            "UPDATE prequal_forms
                SET legal_overrides = NULLIF(legal_overrides - $1, '{}'::jsonb),
                    updated_at = now()
              WHERE id = $2 AND tenant_id = $3
             RETURNING legal_overrides"
        }
        "campaign" => {
            "UPDATE email_campaigns
                SET legal_overrides = NULLIF(legal_overrides - $1, '{}'::jsonb),
                    updated_at = now()
              WHERE id = $2 AND tenant_id = $3
             RETURNING legal_overrides"
        }
        _ => return Err(AppError::Validation(
            "That is not a kind of item that carries legal terms. Use prequal_form or campaign."
                .into(),
        )),
    };
    let overrides: Option<Option<Value>> = sqlx::query_scalar(sql)
        .bind(&key)
        .bind(id)
        .bind(tenant)
        .fetch_optional(&state.db)
        .await?;
    let Some(overrides) = overrides else {
        return Err(AppError::NotFound("Item not found".into()));
    };
    let resolved = resolve_doc(&state.db, tenant, &key, overrides.as_ref(), false).await?;
    Ok(Json(json!({
        "document": resolved,
        "overrides": overrides.unwrap_or(Value::Null),
    })))
}

// ── public read + the ONE shared page per document kind ───────────────────────────────────────

/// GET /api/public/legal/resolve/:doc_key — the resolved published legal for one item, by public
/// form slug or campaign id (or by account id). Never returns an unpublished document or another
/// account's draft. Tells the caller whether this account is shown a link or a pop-up.
pub async fn public_resolve(
    State(state): State<AppState>,
    Path(raw_key): Path<String>,
    Query(q): Query<ResolveQuery>,
) -> ApiResult<Json<Value>> {
    let key = norm_doc_key(&raw_key)?;
    let (tenant, overrides) = resolve_target(&state.db, &q).await?;
    let doc = resolve_doc(&state.db, tenant, &key, overrides.as_ref(), true).await?;
    if doc.body.trim().is_empty() {
        return Err(AppError::NotFound(
            "No published legal text is available for this item.".into(),
        ));
    }
    let portfolio = is_portfolio_account(&state.db, tenant)
        .await
        .unwrap_or(false);
    Ok(Json(json!({
        "document": doc,
        "presentation": if portfolio { "link" } else { "popup" },
        "shared_page_path": format!("/legal/{}?account={}", key, tenant),
    })))
}

/// GET /api/public/legal/surface/:surface — the resolved published text for ONE consumer surface
/// (campaign_terms, checkout_ack, email_footer, sms_legal_line, landing_page_footer, consent_banner,
/// reward_terms, affiliate_disclosure), by public form slug or campaign id (or account id).
pub async fn public_surface(
    State(state): State<AppState>,
    Path(raw_surface): Path<String>,
    Query(q): Query<ResolveQuery>,
) -> ApiResult<Json<Value>> {
    let surface = norm_surface(&raw_surface)?;
    let (tenant, overrides) = resolve_target(&state.db, &q).await?;
    let doc = resolve_surface(&state.db, tenant, &surface, overrides.as_ref(), true).await?;
    if doc.body.trim().is_empty() {
        return Err(AppError::NotFound(
            "No published legal text is available for this surface.".into(),
        ));
    }
    let portfolio = is_portfolio_account(&state.db, tenant)
        .await
        .unwrap_or(false);
    Ok(Json(json!({
        "surface": surface,
        "document": doc,
        "presentation": if portfolio { "link" } else { "popup" },
        "shared_page_path": format!("/legal/{}?account={}", doc.doc_key, tenant),
    })))
}

#[derive(Debug, Deserialize)]
pub struct ResolveQuery {
    pub form: Option<String>,
    pub campaign: Option<Uuid>,
    pub account: Option<Uuid>,
}

async fn resolve_target(db: &PgPool, q: &ResolveQuery) -> Result<(Uuid, Option<Value>), AppError> {
    if let Some(slug) = q.form.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let row: Option<(Uuid, Option<Value>)> = sqlx::query_as(
            "SELECT tenant_id, legal_overrides FROM prequal_forms
              WHERE lower(slug) = lower($1) AND is_active = true",
        )
        .bind(slug)
        .fetch_optional(db)
        .await?;
        let (tenant, overrides) =
            row.ok_or_else(|| AppError::NotFound("This form does not exist.".into()))?;
        return Ok((tenant, overrides));
    }
    if let Some(campaign) = q.campaign {
        let row: Option<(Uuid, Option<Value>)> =
            sqlx::query_as("SELECT tenant_id, legal_overrides FROM email_campaigns WHERE id = $1")
                .bind(campaign)
                .fetch_optional(db)
                .await?;
        let (tenant, overrides) =
            row.ok_or_else(|| AppError::NotFound("This campaign does not exist.".into()))?;
        return Ok((tenant, overrides));
    }
    if let Some(account) = q.account {
        let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM tenants WHERE id = $1")
            .bind(account)
            .fetch_optional(db)
            .await?;
        if let Some(id) = exists {
            return Ok((id, None));
        }
    }
    Err(AppError::Validation(
        "Name a form (?form=slug), a campaign (?campaign=id) or an account (?account=id).".into(),
    ))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The document view's HTML escaping kept safe inside a <script> literal.
fn script_json(v: &Value) -> String {
    v.to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    pub account: Option<Uuid>,
    pub form: Option<String>,
}

/// GET /legal/:doc_key — ONE shared page per document kind for the whole app (never a page per
/// campaign or per reward). A plain LINK for admin / portfolio accounts points here.
pub async fn public_page(
    State(state): State<AppState>,
    Path(raw_key): Path<String>,
    Query(q): Query<PageQuery>,
) -> Result<Response, AppError> {
    let key = norm_doc_key(&raw_key)?;
    let (tenant, overrides) =
        if let Some(form) = q.form.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let row: Option<(Uuid, Option<Value>)> = sqlx::query_as(
                "SELECT tenant_id, legal_overrides FROM prequal_forms
              WHERE lower(slug) = lower($1) AND is_active = true",
            )
            .bind(form)
            .fetch_optional(&state.db)
            .await?;
            row.ok_or_else(|| AppError::NotFound("This legal page does not exist.".into()))?
        } else if let Some(account) = q.account {
            let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM tenants WHERE id = $1")
                .bind(account)
                .fetch_optional(&state.db)
                .await?;
            let id = exists
                .ok_or_else(|| AppError::NotFound("This legal page does not exist.".into()))?;
            (id, None)
        } else {
            let owner: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM tenants
              WHERE slug = 'swiftsoftware' OR lower(coalesce(name, '')) LIKE '%swiftsoftware%'
              ORDER BY (slug = 'swiftsoftware') DESC, created_at ASC LIMIT 1",
            )
            .fetch_optional(&state.db)
            .await?;
            let id = match owner {
            Some(id) => id,
            None => sqlx::query_scalar(
                "SELECT id FROM tenants WHERE is_portfolio = true ORDER BY created_at ASC LIMIT 1",
            )
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| AppError::NotFound("This legal page does not exist.".into()))?,
        };
            (id, None)
        };
    let doc = resolve_doc(&state.db, tenant, &key, overrides.as_ref(), true).await?;
    let body = if doc.body.trim().is_empty() {
        // An empty override falls back to the account default (published).
        resolve_doc(&state.db, tenant, &key, None, true).await?
    } else {
        doc
    };
    if body.body.trim().is_empty() {
        return Err(AppError::NotFound(
            "This legal page has not been published yet.".into(),
        ));
    }
    let ack = body
        .ack_line
        .as_deref()
        .map(|a| format!("<p class=\"ack\">{}</p>", esc(a)))
        .unwrap_or_default();
    let html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="robots" content="noindex">
<title>{title} — CoreSwift CRM</title>
<style>
body{{font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#f6f7fb;margin:0;padding:32px 16px;color:#111827}}
article{{max-width:760px;margin:0 auto;background:#fff;border:1px solid #e5e7eb;border-radius:14px;padding:28px}}
h1{{font-size:22px;margin:0 0 6px}}
.meta{{color:#6b7280;font-size:13px;margin:0 0 20px}}
.text{{white-space:pre-wrap;font-size:15px;line-height:1.6}}
.ack{{margin-top:24px;padding-top:16px;border-top:1px solid #e5e7eb;font-size:13px;color:#4b5563}}
</style></head><body><article>
<h1>{title}</h1>
<p class="meta">Version {version} · updated {updated}</p>
<div class="text">{text}</div>
{ack}
</article></body></html>"#,
        title = esc(&body.title),
        version = body.version.unwrap_or(1),
        updated = Utc::now().format("%Y-%m-%d"),
        text = esc(&body.body),
        ack = ack,
    );
    Ok(Html(html).into_response())
}

// ── the public router (mounted at /api/public/legal) ───────────────────────────────────────────

pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/resolve/:doc_key", get(public_resolve))
        .route("/surface/:surface", get(public_surface))
}

/// The landing-page footer for a public form: the resolved `landing_page_footer` surface plus the
/// `affiliate_disclosure` surface, read through the ONE resolver at request time.
pub async fn landing_footer_html(
    db: &PgPool,
    tenant_id: Uuid,
    overrides: Option<&Value>,
) -> Result<String, AppError> {
    let footer = resolve_surface(db, tenant_id, "landing_page_footer", overrides, true).await?;
    let aff = resolve_surface(db, tenant_id, "affiliate_disclosure", overrides, true).await?;
    let mut parts = Vec::new();
    if !footer.body.trim().is_empty() {
        parts.push(format!("<p>{}</p>", esc(footer.body.trim())));
    }
    if !aff.body.trim().is_empty() {
        parts.push(format!(
            "<p class=\"affiliate-disclosure\">{}</p>",
            esc(aff.body.trim())
        ));
    }
    if parts.is_empty() {
        return Ok(String::new());
    }
    Ok(format!(
        "<div class=\"landing-footer\" style=\"margin-top:14px;font-size:12px;color:#6b7280;line-height:1.5\">{}</div>",
        parts.join("")
    ))
}

/// The consent banner for a public page: the resolved `consent_banner` surface at request time.
pub async fn consent_banner_html(
    db: &PgPool,
    tenant_id: Uuid,
    overrides: Option<&Value>,
) -> Result<String, AppError> {
    let d = resolve_surface(db, tenant_id, "consent_banner", overrides, true).await?;
    if d.body.trim().is_empty() {
        return Ok(String::new());
    }
    // Cookie settings live under Legal with the banner text (David fleet rule 2026-12-15): the
    // account's own cookie categories are read through the same resolver and printed in the banner
    // — one category per line, editable per account, never a value hard-coded in this template.
    let cats = resolve_doc(db, tenant_id, "cookie_categories", overrides, true).await?;
    let cats_html: String = cats
        .body
        .lines()
        .map(|l| esc(l.trim()))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" &middot; ");
    let cats_line = if cats_html.is_empty() {
        String::new()
    } else {
        format!(
            "<div id=\"csConsentCategories\" style=\"max-width:720px;width:100%;text-align:center;opacity:.85\">Cookie categories: {}</div>",
            cats_html
        )
    };
    Ok(format!(
        r#"<div id="csConsentBanner" role="region" aria-label="Cookie consent" style="position:fixed;left:0;right:0;bottom:0;background:#111827;color:#fff;padding:14px 16px;font-size:13px;line-height:1.5;z-index:60;display:flex;gap:12px;flex-wrap:wrap;align-items:center;justify-content:center"><span style="max-width:720px">{}</span>{}<button type="button" id="csConsentAccept" style="width:auto;margin:0;padding:8px 14px;border-radius:8px;background:#4f46e5;color:#fff;border:0;font-weight:600;cursor:pointer">Accept</button><button type="button" id="csConsentReject" style="width:auto;margin:0;padding:8px 14px;border-radius:8px;background:#374151;color:#fff;border:0;font-weight:600;cursor:pointer">Reject</button></div><script>(function(){{var KEY='cs_consent_banner';var b=document.getElementById('csConsentBanner');if(localStorage.getItem(KEY)){{b.style.display='none';}}function done(v){{localStorage.setItem(KEY,v);b.style.display='none';}}document.getElementById('csConsentAccept').addEventListener('click',function(){{done('accepted');}});document.getElementById('csConsentReject').addEventListener('click',function(){{done('rejected');}});}})();</script>"#,
        esc(d.body.trim()),
        cats_line
    ))
}

/// Render the legal footer used by a public form: a LINK to the shared page for admin/portfolio
/// accounts, a POP-UP at the point of use for every other account. Returns `(html, script)`.
pub fn form_legal_html(view: &FormLegalView, slug: &str) -> (String, String) {
    let docs: Vec<&ResolvedDoc> = view
        .docs
        .iter()
        .filter(|d| !d.body.trim().is_empty())
        .collect();
    if docs.is_empty() && view.ack_line.is_none() {
        return (String::new(), String::new());
    }
    let label_for_key = |k: &str| match k {
        "campaign_rules" => "Rules",
        "privacy_policy" => "Privacy",
        _ => "Contact terms",
    };
    let ack = view
        .ack_line
        .as_deref()
        .map(|a| format!("<div class=\"ack\" id=\"legalAck\">{}</div>", esc(a)))
        .unwrap_or_default();
    if view.portfolio {
        let links: Vec<String> = docs
            .iter()
            .map(|d| {
                format!(
                    "<a class=\"legal-link\" href=\"/legal/{}?form={}\" target=\"_blank\" rel=\"noopener\">{}</a>",
                    esc(&d.doc_key),
                    esc(slug),
                    esc(label_for_key(&d.doc_key))
                )
            })
            .collect();
        let footer = if links.is_empty() {
            String::new()
        } else {
            format!("<div class=\"legal-footer\">{}</div>", links.join(" · "))
        };
        return (format!("{ack}{footer}"), String::new());
    }
    // Non-portfolio account: the legal text opens as a POP-UP right here (no new page).
    let buttons: Vec<String> = docs
        .iter()
        .map(|d| {
            format!(
                "<button type=\"button\" class=\"legal-link\" onclick=\"csLegalOpen('{}')\">{}</button>",
                esc(&d.doc_key),
                esc(label_for_key(&d.doc_key))
            )
        })
        .collect();
    let mut map = Map::new();
    for d in &docs {
        map.insert(
            d.doc_key.clone(),
            json!({"title": if d.title.trim().is_empty() { label_for_key(&d.doc_key) } else { &d.title }, "body": d.body}),
        );
    }
    let data = script_json(&Value::Object(map));
    let footer = if buttons.is_empty() {
        String::new()
    } else {
        format!("<div class=\"legal-footer\">{}</div>", buttons.join(" "))
    };
    let modal = r#"<div id="csLegalModal" role="dialog" aria-modal="true" aria-labelledby="csLegalTitle" style="display:none;position:fixed;inset:0;background:rgba(17,24,39,.55);z-index:50;padding:24px;overflow:auto"><div style="max-width:640px;margin:40px auto;background:#fff;border-radius:14px;padding:24px;box-shadow:0 20px 50px rgba(0,0,0,.25)"><div style="display:flex;justify-content:space-between;align-items:center;gap:12px"><h2 id="csLegalTitle" style="margin:0;font-size:19px"></h2><button type="button" id="csLegalClose" aria-label="Close" style="width:auto;margin:0;padding:6px 10px;background:#f3f4f6;color:#111827">Close</button></div><div id="csLegalBody" style="white-space:pre-wrap;font-size:14px;line-height:1.6;margin-top:14px"></div></div></div>"#;
    let script = format!(
        r#"<script>
(function(){{
  var LEGAL = {data};
  window.csLegalOpen = function(key){{
    var d = LEGAL[key]; if(!d) return;
    document.getElementById('csLegalTitle').textContent = d.title;
    document.getElementById('csLegalBody').textContent = d.body;
    var m = document.getElementById('csLegalModal');
    m.style.display = 'block';
    m.setAttribute('data-open', key);
  }};
  function closeLegal(){{ var m = document.getElementById('csLegalModal'); m.style.display = 'none'; m.removeAttribute('data-open'); }}
  window.csLegalClose = closeLegal;
  document.getElementById('csLegalClose').addEventListener('click', closeLegal);
  document.getElementById('csLegalModal').addEventListener('click', function(ev){{ if(ev.target === this) closeLegal(); }});
  document.addEventListener('keydown', function(ev){{ if(ev.key === 'Escape') closeLegal(); }});
}})();
</script>"#
    );
    (format!("{ack}{footer}{modal}"), script)
}
