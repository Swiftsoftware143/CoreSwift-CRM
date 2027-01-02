//! External API — HUB CONTRACT for the lead-capture spokes. Read this before writing a spoke.
//!
//! CoreSwift is the CRM hub and the single home for every lead. Data flows DOWNWARD: a
//! capture app (spoke) pushes the leads it captured INTO this tenant's CoreSwift account.
//! There is no symmetric two-way requirement, and nothing here trusts the caller for
//! identity.
//!
//! ## Auth
//!     Authorization: Bearer csk_<hex>
//! The tenant mints the key in its own Integration Center: `POST /api/personal-api-keys`
//! (returns the secret once), `GET /api/personal-api-keys` (prefixes only),
//! `POST /api/personal-api-keys/:id/rotate`, `DELETE /api/personal-api-keys/:id` revokes.
//! The key hash resolves the tenant — a `tenant_id` / `aid` field in the body is IGNORED,
//! never trusted. Missing or unknown key → 401.
//!
//! ## Metering (t_4ca3ecd7)
//! Every request that resolves a key is counted in `api_call_usage` for the tenant's UTC day and
//! refused with **402** once the plan's `limit_api_calls_per_day` ceiling is reached. This is the
//! ONLY surface that counter covers — the console's own JWT routes are not metered, so a workspace
//! at its daily ceiling keeps working. Both endpoints below are metered (an api call is an api
//! call), which is what makes a client that re-pushes the same lead visible.
//!
//! ## Base URL (spoke resolution order — never hardcode-only)
//!   1. `provider_keys.base_url` for provider `coreswift` (tenant override)
//!   2. `integration_provider_presets.base_url` where key = 'coreswift'
//!   3. default `https://coreswiftcrm.com`
//!
//! ## Endpoints (mounted at /api/external)
//!     GET  /api/external/lists     → { items, total, has_more, returned, lists }  (paginated)
//!     GET  /api/external/contacts  → { items, total, has_more, returned, contacts } (paginated, tags inline)
//!     POST /api/external/contacts  → 201 { id, source_app, list_assigned, tags_applied, auto_created_fields }
//!     POST /api/external/companies → 200 { id, created: false, ... } (existing) / 201 { id, created: true, ... }
//!          THE COMPANY WRITER (kanban t_f5b95f1b). Find-or-create the tenant's company by
//!          lower(name) OR by bare domain (normalized; derived from `website` when no `domain` is
//!          sent). Body: name (required — `company`/`company_name` accepted), website, domain,
//!          phone, email, industry, size, city, state, country, address_line1, address_line2,
//!          postal_code, notes, description, source_app. An existing row gets ONLY its EMPTY
//!          fields filled — a curated value is never overwritten. Creates no contact: the spoke
//!          upserts that through `/contacts`. A repeat push leaves ONE companies row.
//!     GET  /api/external/contact-fields → { fields:[{key,label,type,custom}], total } — the field
//!          mapper's right-hand column: the five standard contact keys plus this workspace's ACTIVE
//!          `contact_custom_fields`. Read-only; the tenant comes from the key, so no workspace is ever
//!          shown another's custom fields. (kanban t_8a337e7b, the IncentiveSwift quiz mapper.)
//!     GET  /api/external/tags      → { tags:[{name,color}], total } — this workspace's tag names, for
//!          the same mapper's tag pills. Read-only, key-scoped, archived tags excluded.
//!     GET  /api/external/whoami    → { tenant_id, name, slug, key_id } — WHICH workspace this key
//!          belongs to (kanban t_7006ae48). A spoke holds the workspace's own key but not its
//!          CoreSwift tenant uuid, and must not use the shared-key lookup to translate it; this
//!          answers from the key itself and can only name the caller's own workspace. Read-only.
//!
//! ## Paging contract (kanban t_56f9f06e, measured by giraudy-ceo 2026-12-03)
//!   Every collection on this surface takes `limit` (1..=500, default 100) and `offset`
//!   (`skip` accepted as an alias). The envelope always carries `items` (the page), `total`
//!   (the workspace's whole count, key-scoped), `has_more` (is there a page after this one)
//!   and `returned` (the page size), plus the collection's legacy key (`contacts` / `lists`)
//!   so a client written against the old shape keeps reading. ONE code path pages every
//!   collection: `offset += returned` until `has_more` is false.
//!   Contact records carry `tags` (tag NAMES) and `list_ids` inline, so a key can verify what
//!   it pushed — the console's /api/tags/entity/... read-back stays closed to keys.
//!
//! ## DEAL WRITER (David, 2026-11-20 — kanban t_2df68850)
//!     GET   /api/external/deals                            → { deals, returned, total } (key-scoped)
//!     POST  /api/external/deals                            → 201 created / 200 updated
//!     PATCH /api/external/deals/:external_ref/stage        → { stage_id | stage: "<name>" }
//!     POST  /api/external/deals/:external_ref/status       → { status: open|won|lost, lost_reason? }
//!
//! **`external_ref` is required on every deal push and it is the dedupe key.** One ref = one
//! deal in the workspace: the first push creates, every later push with the same ref updates
//! that deal and answers `"created": false`. The uniqueness is a database index
//! (`uq_opportunities_tenant_external_ref`), so it holds even when two pushes race. XRide
//! Dispatch sends its quote id here, which is what makes "an unbooked quote becomes a deal, and
//! a re-send updates the same deal" true rather than hoped for.
//!
//! Field mapping for `POST /api/external/deals`:
//!   `external_ref` (required) · `title` or `name` · `value` · `currency` (3-letter; defaults to
//!   the WORKSPACE currency, never to USD — a workspace with no currency is refused and told to
//!   choose one) · `exchange_rate` (stored with the deal, stamped `rate_date`, so a past period
//!   never moves) · `probability` (0-100; otherwise the stage's own default) ·
//!   `expected_close_date` (YYYY-MM-DD) · `pipeline_id`/`pipeline` (name) · `stage_id`/`stage`
//!   (name) · `contact_id`/`contact_email`+`contact_name` · `company_id`/`company_name` ·
//!   `owner_id`/`owner_email` · `source` · `notes` · `status` · `lost_reason` ·
//!   `custom_fields` (object — each key is a per-workspace field, auto-provisioned on first use) ·
//!   `metadata` (jsonb) · `collaborator_ids`.
//! A workspace with no pipeline gets one created on the first push ("Sales Pipeline", six
//! stages), so a brand-new account can accept its first quote without a human in the loop.
//!
//! ## POST /api/external/contacts — field mapping
//!   Built-in keys map straight to contact columns: email, phone, first_name, last_name,
//!   company, title / job_title, gender, city, state, country, postal_code,
//!   address_line1, address_line2, notes, source.
//!   Reserved keys, never stored as data points: `list_id` (uuid, optional),
//!   `tags` (array of strings), `fields` (object of extra data points), `source_app`.
//!   Every other key — top level or inside `fields` — is auto-provisioned as a per-tenant
//!   custom field (`contact_custom_fields`, stamped with the source app) and its value is
//!   stored on the contact.
//!
//! ## Source attribution (required — this is how the hub reports "leads by capture app")
//!   `source_app` must be the spoke's canonical slug:
//!     adaswift · funnelswift · incentiveswift · workflowswift · missedcallrespondr ·
//!     multidirectory · funnel-swift-mobile
//!   Aliases (`missedcall_responder`, `multi-directory`, `IncentiveSwift`, …) are
//!   normalized — see `crate::integration_center::normalize_source_app`.
//!   The hub writes `contacts.metadata.source_app` (first touch — preserved when the same
//!   lead is pushed again) and `contacts.metadata.last_source_app` (every push), plus
//!   `contacts.source = <slug>` on first arrival unless the body set an explicit `source`.
//!   ONE exception (kanban t_538195c3): an address that is a fleet HARNESS identity
//!   (`probe-x@…`, `realcustomer-<unix-ts>@swiftsoftware.com`, anything on the reserved class)
//!   is labelled `contacts.source = 'probe'` on every push, so a customer's pipeline count is
//!   never inflated by probe traffic. The ADDRESS alone decides; the pushed name never does, and
//!   `metadata.source_app` still records the spoke that sent it.
//!   Both the column and the metadata are therefore first-touch, so "leads by capture app"
//!   never moves a lead from the app that found it to the app that re-sent it. An
//!   unrecognized slug is kept verbatim rather than dropped, so it still shows in reporting.
//!
//! ## Idempotency & errors
//!   Upsert key: the `(tenant_id, email)` unique index — re-pushing a lead updates it.
//!   Without an email every push inserts. 400 when the body is not an object or carries
//!   none of first_name / email / phone. 401 on a missing or unknown key.
//!
//! ```text
//! curl -X POST https://coreswiftcrm.com/api/external/contacts \
//!   -H 'Authorization: Bearer csk_…' -H 'Content-Type: application/json' \
//!   -d '{"email":"lead@example.com","first_name":"Ada","source_app":"funnelswift",
//!        "list_id":"<optional uuid>","tags":["kinetic"],"fields":{"plan":"pro"}}'
//! ```

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use crate::errors::{ApiResult, AppError};
use crate::AppState;

fn key_hash(key: &str) -> String {
    let mut h = Sha256::new();
    h.update(key.as_bytes());
    hex::encode(h.finalize())
}
/// Coerce any JSON scalar (string/number/bool) to its string form.
/// Returns None for null/object/array (nothing to store as a text field value).
fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Resolve a personal API key -> (tenant_id). Returns Unauthorized on failure, and **402** once the
/// tenant's `limit_api_calls_per_day` ceiling has been reached for the current UTC day.
pub(crate) async fn resolve_key(
    s: &AppState,
    headers: &HeaderMap,
) -> Result<(Uuid, Uuid), AppError> {
    let key = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or(AppError::Unauthorized)?;

    let hash = key_hash(&key);
    let row = sqlx::query(
        "SELECT k.id, k.tenant_id FROM personal_api_keys k \
          WHERE k.key_hash = $1 AND k.is_active = true \
            AND coalesce((SELECT (u.is_active AND u.closed_at IS NULL) FROM users u WHERE u.id = k.user_id), false)",
    )
    .bind(&hash)
    .fetch_optional(&s.db)
    .await
    .map_err(AppError::Database)?
    .ok_or(AppError::Unauthorized)?;

    let key_id: Uuid = row.get("id");
    let tenant_id: Uuid = row.get("tenant_id");

    // Update last_used_at (best-effort)
    let _ = sqlx::query("UPDATE personal_api_keys SET last_used_at = NOW() WHERE id = $1")
        .bind(key_id)
        .execute(&s.db)
        .await;

    // Meter the call — the daily ceiling is checked HERE, on the api-key surface only, so a
    // workspace at its limit keeps its console (see src/features.rs::meter_api_call).
    crate::features::meter_api_call(&s.db, tenant_id, "API call").await?;

    Ok((tenant_id, key_id))
}

/// The `api_role` an issued key carries — read WITHOUT metering and WITHOUT stamping `last_used_at`.
///
/// The global boundary ([`crate::auth::boundary::require_credential`]) calls this to refuse a
/// `read_only` key on a write method before any handler runs (kanban t_ce51cf34). It must not call
/// [`resolve_key`]: that function meters the call and stamps `last_used_at`, and the handler still
/// calls it for the tenant — two meters for one request would halve every tenant's daily ceiling.
///
/// `None` means "not an active issued key" (unknown hash, revoked row, or a bearer that is not a
/// key at all). A database error also answers `None` and cannot widen anything: the handler's own
/// [`resolve_key`] is the authority for turning a key into a tenant and fails closed on the same
/// outage.
pub(crate) async fn issued_key_role(s: &AppState, key: &str) -> Option<String> {
    let hash = key_hash(key);
    sqlx::query_scalar::<_, String>(
        "SELECT api_role FROM personal_api_keys WHERE key_hash = $1 AND is_active = true",
    )
    .bind(&hash)
    .fetch_optional(&s.db)
    .await
    .ok()
    .flatten()
}

/// The TENANT an issued key belongs to, read WITHOUT metering and WITHOUT stamping `last_used_at`.
///
/// The request's database scope (`src/auth/db_scope.rs`) needs the tenant BEFORE any handler runs,
/// and it must not consume the tenant's daily call allowance or touch the key row: the handler's
/// own [`resolve_key`] remains the one metered resolution per request. `None` = not an active key
/// (unknown hash, revoked row, or a bearer that is not a key at all); a database error also answers
/// `None`, which fails CLOSED.
pub(crate) async fn peek_key_tenant(s: &AppState, key: &str) -> Option<Uuid> {
    let hash = key_hash(key);
    sqlx::query_scalar::<_, Uuid>(
        "SELECT tenant_id FROM personal_api_keys WHERE key_hash = $1 AND is_active = true",
    )
    .bind(&hash)
    .fetch_optional(&s.db)
    .await
    .ok()
    .flatten()
}

/// Known built-in contact columns we can map directly (lowercase key -> column).
const BUILTIN_FIELDS: &[&str] = &[
    "email",
    "phone",
    "first_name",
    "last_name",
    "company",
    "title",
    "job_title",
    "gender",
    "city",
    "state",
    "country",
    "postal_code",
    "address_line1",
    "address_line2",
    "notes",
    "source",
];

fn is_builtin(key: &str) -> bool {
    BUILTIN_FIELDS.contains(&key)
}

/// Infer a custom-field type from a JSON value.
fn infer_type(v: &Value) -> &'static str {
    match v {
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::String(s) => {
            // date heuristic
            if s.len() == 10
                && s.as_bytes().get(4) == Some(&b'-')
                && s.as_bytes().get(7) == Some(&b'-')
            {
                "date"
            } else if s.starts_with("http://") || s.starts_with("https://") {
                "url"
            } else {
                "text"
            }
        }
        _ => "text",
    }
}

pub(crate) fn normalize_key(label: &str) -> String {
    let mut out = String::new();
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch == ' ' || ch == '-' || ch == '_' {
            // Underscores are preserved: a caller identifies a data point by its own key
            // (`visitor_intent`), and dropping the underscore turned that into `visitorintent`,
            // so the stored key no longer matched the key the sender would send again — every
            // re-push minted a duplicate field with the same label.
            out.push('_');
        }
    }
    if out.is_empty() {
        "field".to_string()
    } else {
        out
    }
}

/// Auto-provision a custom field for a tenant if it doesn't exist; return its id.
pub(crate) async fn ensure_field(
    s: &AppState,
    tenant_id: Uuid,
    key: &str,
    label: &str,
    field_type: &str,
    source_app: &str,
) -> Result<Uuid, AppError> {
    // Try existing
    let existing = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM contact_custom_fields WHERE tenant_id = $1 AND key = $2",
    )
    .bind(tenant_id)
    .bind(key)
    .fetch_optional(&s.db)
    .await
    .map_err(AppError::Database)?;

    if let Some(id) = existing {
        return Ok(id);
    }

    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO contact_custom_fields (id, tenant_id, key, label, field_type, source_app)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (tenant_id, key) DO NOTHING",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(key)
    .bind(label)
    .bind(field_type)
    .bind(source_app)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;

    // If a conflict happened (race), re-fetch
    let id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM contact_custom_fields WHERE tenant_id = $1 AND key = $2",
    )
    .bind(tenant_id)
    .bind(key)
    .fetch_one(&s.db)
    .await
    .map_err(AppError::Database)?;

    Ok(id)
}

/// Is this pushed identity a fleet harness probe rather than a customer? Address-only: the pushed
/// NAME is never consulted, so a real contact called "Probe Farm" is still a customer.
pub(crate) fn probe_identity(email: Option<&str>) -> bool {
    email
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .is_some_and(crate::security::probe_addr::probe_contact_addr)
}

pub(crate) async fn upsert_contact(
    s: &AppState,
    tenant_id: Uuid,
    builtin: &std::collections::HashMap<String, String>,
    source_app: &str,
    source_raw: &str,
) -> Result<Uuid, AppError> {
    let email = builtin.get("email").cloned().filter(|e| !e.is_empty());
    let first_name = builtin.get("first_name").cloned().unwrap_or_default();
    let last_name = builtin.get("last_name").cloned().unwrap_or_default();
    let phone = builtin.get("phone").cloned();
    let company = builtin.get("company").cloned();
    let title = builtin
        .get("title")
        .cloned()
        .or_else(|| builtin.get("job_title").cloned());
    let city = builtin.get("city").cloned();
    let state = builtin.get("state").cloned();
    let country = builtin.get("country").cloned();
    let notes = builtin.get("notes").cloned();
    let source = builtin.get("source").cloned();
    // ── THE FLEET LEAD-CAPTURE CONTRACT (David, 2026-12-07) ─────────────────────────────────────
    // This is the HUB'S INGEST: every sibling app's captured lead arrives through this one writer.
    // The contract therefore lives here, so every spoke door — present and future — is refused with
    // the identical 422 sentence for a malformed address, a phone with letters, an over-long name or
    // a business name past its bound. Before this, a push stored whatever it was handed: a lead with
    // `name@example` became a contact nothing could ever mail.
    let email = match email.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(e) => Some(crate::lead_capture::email("Email", e)?),
        None => None,
    };
    let phone = match phone.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(p) => crate::lead_capture::phone("Phone", p)?,
        None => None,
    };
    let first_name = if first_name.trim().is_empty() {
        String::new()
    } else {
        crate::lead_capture::person_name("First name", &first_name)?
    };
    let last_name = if last_name.trim().is_empty() {
        String::new()
    } else {
        crate::lead_capture::person_name("Last name", &last_name)?
    };
    let company = match company.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(c) => crate::lead_capture::business_name(c)?,
        None => None,
    };
    // A harness probe is labelled at the HUB (kanban t_538195c3): the ADASwift operator tenant is
    // the SAME tenant every real ADASwift signup arrives through, so excluding it would drop real
    // leads, and blocking the push at the spoke would remove the end-to-end proof of the push
    // path. Tag the row instead — one rule for every spoke, present and future.
    let probe = probe_identity(email.as_deref());

    if first_name.is_empty() && email.is_none() && phone.is_none() {
        return Err(AppError::BadRequest(
            "At least one of first_name, email, or phone is required".into(),
        ));
    }

    // Upsert by (tenant_id, email) when email present; otherwise insert new.
    // Case-insensitive since 2026-12-08: the values above are already the contract's form
    // (`lead_capture::email` lower-cases), but a row written before that carries whatever case the
    // person typed, and an exact `=` let the SAME lead be inserted twice from two sibling apps —
    // one pushing "John@Acme.com", the other "john@acme.com".
    if let Some(em) = &email {
        let existing = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2)",
        )
        .bind(tenant_id)
        .bind(em)
        .fetch_optional(&s.db)
        .await
        .map_err(AppError::Database)?;

        if let Some(id) = existing {
            sqlx::query(
                "UPDATE contacts SET
                    first_name = COALESCE(NULLIF($3,''), first_name),
                    last_name  = COALESCE(NULLIF($4,''), last_name),
                    phone      = COALESCE($5, phone),
                    company    = COALESCE($6, company),
                    title      = COALESCE($7, title),
                    city       = COALESCE($8, city),
                    state      = COALESCE($9, state),
                    country    = COALESCE($10, country),
                    notes      = COALESCE($11, notes),
                    -- Attribution is first-touch on BOTH paths so the plain column and
                    -- the leads-by-capture-app rollup cannot disagree: the source app
                    -- that found the lead keeps it, and every later push only moves
                    -- metadata.last_source_app. A HARNESS PROBE is the one exception and it
                    -- wins every time ($15), so a repeat push of a probe row stays 'probe'
                    -- instead of settling on the spoke slug.
                    source     = CASE WHEN $15::bool THEN 'probe'
                                      ELSE COALESCE(NULLIF(source, ''), NULLIF($12, '')) END,
                    metadata   = COALESCE(metadata, '{}'::jsonb)
                                 || jsonb_build_object('last_source_app', $13::text, 'source_raw', $14::text)
                                 || CASE WHEN COALESCE(metadata, '{}'::jsonb) ? 'source_app'
                                         THEN '{}'::jsonb
                                         ELSE jsonb_build_object('source_app', $13::text) END,
                    updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(id)
            .bind(tenant_id)
            .bind(&first_name)
            .bind(&last_name)
            .bind(&phone)
            .bind(&company)
            .bind(&title)
            .bind(&city)
            .bind(&state)
            .bind(&country)
            .bind(&notes)
            // The bare channel label, never the tag spelling (kanban t_6c5be527): the column is
            // the vocabulary value, the `Source: <Label>` tag is applied by `record_lead_capture`.
            .bind(crate::contacts::source::label(
                source.as_deref().unwrap_or("Web-to-Lead"),
            ))
            .bind(source_app)
            .bind(source_raw)
            .bind(probe)
            .execute(&s.db)
            .await
            .map_err(AppError::Database)?;
            // THE CHANNEL, into the tenant the KEY resolved (kanban t_7da77ddf): a lead a sibling
            // captured on a client's behalf lands, tagged `Source: <Label>` and a Prospect, in THAT
            // workspace — never in the admin workspace. `source` is the body's own channel when it
            // sent one; a spoke that names no channel captured the person on the web.
            crate::contacts::source::record_lead_capture(
                &s.db,
                tenant_id,
                id,
                source.as_deref().unwrap_or("Web-to-Lead"),
            )
            .await?;
            return Ok(id);
        }
    }

    // New contact (the existing-row UPDATE arm above already returned).
    //
    // NO `limit_max_contacts` guard here, deliberately (kanban t_e2364c41). This route is NOT a
    // tenant-facing add: it is the hub's SPOKE INGEST. Its own module doc (top of this file) calls it
    // the hub contract for the lead-capture spokes, and six sibling apps push the leads they already
    // captured into it — FunnelSwift (`src/coreswift.rs::push_lead_to_coreswift`, via `spawn_lead_push`),
    // ADASwift, WorkflowSwift, IncentiveSwift, MissedCall Respondr and Multi-Directory. Those pushes are
    // fire-and-forget: FunnelSwift's is a `tokio::spawn` whose only failure handling is a
    // `tracing::warn!` — no retry, no queue — so a 402 here does not upsell, it silently DROPS a lead
    // the sibling already captured and nobody is told. A captured lead is therefore never refused
    // (kanban t_3e3965fc, "capture over the ceiling"): the row lands, the workspace's count may pass
    // its ceiling, and `GET /api/auth/me/usage` (`contacts_limit` / `contacts_over_limit`) plus the
    // console readout tell the workspace it is over. The hard ceiling stays on the paths where the
    // workspace's OWN user adds a contact — `POST /api/contacts` and the CSV import. This arm was
    // wired as a hard stop by t_f49e4299 as "a tenant (or its own API key) ADDS a contact"; measuring
    // the callers (and the app's own admin guide) showed that classification was wrong.
    //
    // The UPDATE arm above stays ungated too: a re-delivered lead must keep resolving to its row
    // rather than start 402ing (t_f49e4299).
    //
    // WARM-ELIGIBILITY (kanban t_651d821d, G4): a lead another app pushed is still a contact from
    // another system, so the consent layer answers before the row exists. Inert when this account
    // has no consent credential; log-only in shadow; in enforce a NO refuses the row with a
    // plain-English sentence and nothing is written.
    let door = format!("hub-ingest:{source_app}");
    if let Some(sentence) =
        crate::consent_layer::warm_gate(&s.db, tenant_id, email.as_deref(), phone.as_deref(), &door)
            .await
    {
        return Err(AppError::ForbiddenReason(sentence));
    }
    let id = Uuid::new_v4();
    // The pipeline-facing label. A probe row is 'probe' from the first push; every other lead keeps
    // the spoke slug exactly as before (the handler already defaulted `source` to it).
    // The column carries the ONE vocabulary label, never the caller's raw string and never the tag
    // spelling (kanban t_7da77ddf, t_6c5be527): the spoken alias "Facebook page" is stored as
    // "Facebook", and the tag applied below is `Source: Facebook`. A probe row keeps its own label
    // so probe traffic stays countable.
    let insert_source = if probe {
        Some("probe".to_string())
    } else {
        crate::contacts::source::label(source.as_deref().unwrap_or("Web-to-Lead"))
            .map(|l| l.to_string())
    };
    let attribution = json!({
        "source_app": source_app,
        "source_raw": source_raw,
        "received_via": "external_api",
    });
    sqlx::query(
        "INSERT INTO contacts (id, tenant_id, first_name, last_name, email, phone, company, title, city, state, country, notes, source, metadata)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(&first_name)
    .bind(&last_name)
    .bind(&email)
    .bind(&phone)
    .bind(&company)
    .bind(&title)
    .bind(&city)
    .bind(&state)
    .bind(&country)
    .bind(&notes)
    .bind(&insert_source)
    .bind(&attribution)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;

    // A hub lead intake is a NEW LEAD (kanban t_990c386e): tell the automation engine before
    // returning, so an "instant follow-up" rule can queue its first step. The UPDATE arm above
    // (re-delivered lead) deliberately does not fire — the event is creation, not arrival.
    crate::automation::scan::contact_created(s.db.clone(), tenant_id, id);

    // CAPTURE-TIME GROWTH BEHAVIOURS (kanban t_95b5125d): this is the door five spoke apps push
    // their leads through, so it is the capture that enrichment, city tagging and attribution must
    // run on. Only empty fields are filled; a value the spoke typed is left alone.
    crate::growth::capture::after_contact_captured(&s.db, tenant_id, id).await;

    // THE CHANNEL (kanban t_7da77ddf): normalised `Source: <Label>` tag + `contacts.source`, and a
    // Prospect marker on a card that is not a customer, in the workspace the key resolved to.
    crate::contacts::source::record_lead_capture(
        &s.db,
        tenant_id,
        id,
        source.as_deref().unwrap_or("Web-to-Lead"),
    )
    .await?;

    Ok(id)
}

pub(crate) async fn assign_list_membership(
    s: &AppState,
    tenant_id: Uuid,
    contact_id: Uuid,
    list_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO list_members (id, list_id, contact_id, tenant_id, added_manually)
         VALUES ($1, $2, $3, $4, false)
         ON CONFLICT (list_id, contact_id) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(list_id)
    .bind(contact_id)
    .bind(tenant_id)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;
    Ok(())
}

pub(crate) async fn apply_tags(
    s: &AppState,
    tenant_id: Uuid,
    contact_id: Uuid,
    tags: &[String],
) -> Result<(), AppError> {
    // The shared temperature vocabulary (kanban t_6eb0d9fc): a workspace that has never been
    // seeded gets the canonical hot/warm rows before a pushed temperature tag lands, so the
    // tag carries its standard colour and joins the exclusive "Lead Temperature" group.
    if tags
        .iter()
        .any(|t| crate::tags::temperature::is_temperature(t))
    {
        if let Err(e) = crate::tags::temperature::seed_for_tenant(&s.db, tenant_id).await {
            tracing::warn!(tenant = %tenant_id, error = %e,
                "default temperature tags could not be seeded before a tag push");
        }
    }
    for raw in tags {
        if raw.trim().is_empty() {
            continue;
        }
        // `tags.name` is varchar(100): an over-long pushed tag used to answer the caller the raw
        // 500 from this INSERT. Refuse it with the field named (kanban t_4be4ae4c).
        let name = crate::security::tag_name::normalize_or_validation(raw)?;
        // The retired temperature word (David, 2026-12-20): a pushed "cold" is not a temperature —
        // a contact that is not tagged hot is simply warm — so it is ignored here instead of being
        // minted as a tag row.
        if name.eq_ignore_ascii_case("cold") {
            continue;
        }
        // THE TEMPERATURE RULE (kanban t_6eb0d9fc, mirror of FunnelSwift
        // `enforce_temperature_exclusivity`): the hottest tag wins — a warm tag can never cool a
        // hot contact. Migration 309's trigger skips the row from the database; checking first
        // means this door does not even try, and the `TagAdded` fan-out stays quiet.
        if crate::tags::temperature::is_temperature(&name) {
            let assigned =
                crate::tags::temperature::assigned_names(&s.db, tenant_id, "contact", contact_id)
                    .await
                    .map_err(AppError::Database)?;
            if let Some(hotter) = crate::tags::temperature::hotter_present(&assigned, &name) {
                tracing::debug!(tenant = %tenant_id, incoming = %name, hotter = %hotter,
                    "temperature rule: a hotter tag is already assigned; the cooler one was not applied");
                continue;
            }
        }
        // Reuse an existing tag that differs only in case or surrounding space.
        //
        // `idx_tags_name_tenant` is unique on the EXACT name, so without this lookup "Palm Bay",
        // "palm bay" and "PALM BAY" become three different tags on the same account — the
        // duplicate-tag failure mode a directory-driven flow invites, because the spelling comes
        // from whatever form sent it. Matching case-insensitively keeps the FIRST spelling on
        // record and never mints a second row for the same word.
        //
        // AND THE SAME WORD SPLIT DIFFERENTLY (`Takes Surveys` vs `takes-surveys`, kanban
        // t_90910371): the spoke's campaign name is typed with spaces while the operator's own tag
        // is a slug, so the case-only lookup minted a SECOND tag and the campaign trigger wired to
        // the operator's tag never fired on the pushed completion. `find_by_name_key` resolves both
        // spellings to the ONE tag the account already has.
        let existing: Option<Uuid> = crate::tags::find_by_name_key(&s.db, tenant_id, &name)
            .await
            .map_err(AppError::Database)?;

        let tag_id: Uuid = match existing {
            Some(id) => id,
            None => sqlx::query_scalar(
                "INSERT INTO tags (id, tenant_id, name)
                 VALUES ($1, $2, $3)
                 ON CONFLICT (tenant_id, name) DO UPDATE SET name = EXCLUDED.name
                 RETURNING id",
            )
            .bind(Uuid::new_v4())
            .bind(tenant_id)
            .bind(&name)
            .fetch_one(&s.db)
            .await
            .map_err(AppError::Database)?,
        };

        // Assign to contact. The statement is `ON CONFLICT DO NOTHING`, so re-pushing the same
        // lead for an already-tagged contact writes no row. `TagAdded` means a row came into
        // existence, therefore it is gated on `rows_affected()` — a no-op push must not re-fire
        // the tenant's automation (kanban t_56dddec2; same semantics as POST /api/tags/assign,
        // which answers 409 Duplicate on the repeat).
        let assigned = sqlx::query(
            "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id)
             VALUES ($1, $2, 'contact', $3, $4)
             ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(tag_id)
        .bind(contact_id)
        .bind(tenant_id)
        .execute(&s.db)
        .await
        .map_err(AppError::Database)?;
        if assigned.rows_affected() > 0 {
            // The hub's lead intake is a tenant-facing tag assignment like any other surface, so
            // it fans out. Before this line, a spoke could push a lead with `tags: ["hot"]` and
            // the tenant's `TagAdded` rule never fired — the same defect the webhook arm had.
            crate::automation::engine::fire_tag_trigger(
                &s.db, tenant_id, "contact", contact_id, tag_id, "TagAdded",
            )
            .await;
        }
    }
    Ok(())
}

pub(crate) async fn set_field_value(
    s: &AppState,
    contact_id: Uuid,
    field_id: Uuid,
    value: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO contact_field_values (id, contact_id, field_id, value)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (contact_id, field_id) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(Uuid::new_v4())
    .bind(contact_id)
    .bind(field_id)
    .bind(value)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;
    Ok(())
}

// ---------------- Handlers ----------------

/// The paging window for every collection on the key surface: `limit` (1..=500, default 100)
/// and `offset` (`skip` accepted as an alias, floored at 0). One helper so contacts and lists
/// page the same way through one client code path.
fn page_window(q: &std::collections::HashMap<String, String>) -> (i64, i64) {
    let limit: i64 = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(100)
        .clamp(1, 500);
    let offset: i64 = q
        .get("offset")
        .or_else(|| q.get("skip"))
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0)
        .max(0);
    (limit, offset)
}

/// GET /api/external/lists — list the tenant's lists.
/// GET /api/external/contacts — the READ arm for contacts on the issued-key surface.
///
/// Measured defect this closes (2026-11-27): with a valid, full-access key, GET /api/external/contacts
/// answered 405 - contacts were WRITABLE by a key and not READABLE by one, so the Giraudy CEO could not
/// verify a contact count in an account he controls, whatever key he held. `/lists` could be read and
/// `/contacts` could not, which is the shape of an oversight, not a policy.
///
/// Pagination completed 2026-12-03 (kanban t_56f9f06e, measured by giraudy-ceo): `limit` worked but
/// `offset`/`skip` were ignored, so every page repeated the first one, there was no `has_more`, and the
/// envelope did not match `/api/external/lists`. Reading a page past the first was impossible and the
/// spec's one-code-path envelope was not there. Now: `limit` + `offset` (alias `skip`), ordered
/// `created_at DESC, id DESC` so a page boundary is stable, and the envelope `{ items, total,
/// has_more, returned }` with the legacy `contacts` key kept for existing readers.
///
/// Tags are inline on each contact (tag NAMES) and so are `list_ids`: a key can now prove that the
/// `tags` it sent on create were applied, without widening the console's closed
/// `/api/tags/entity/...` read-back (open item C2).
pub async fn external_list_contacts(
    State(s): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;
    let (limit, offset) = page_window(&q);

    // SEARCH (David 2026-12-31): a sibling app asks "is this person already here?" before it writes
    // a contact — Swift Agent Hub's CRM sync searches by email, then by phone. Before this, the
    // key-facing contact list could only be paged through, so a hub had to read the whole workspace
    // or guess. `search` (also accepted as `q`) matches an email, a name, or a phone — the phone
    // compared on its LAST 10 DIGITS, exactly like the call-screening lookup — and `email` / `phone`
    // are exact-field filters for a caller that already knows which it has. Empty = no filter, so
    // every existing caller behaves identically.
    let search = q
        .get("search")
        .or_else(|| q.get("q"))
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    let exact_email = q
        .get("email")
        .map(|v| v.trim().to_lowercase())
        .unwrap_or_default();
    let exact_phone: String = q
        .get("phone")
        .map(|v| v.chars().filter(|c| c.is_ascii_digit()).collect::<String>())
        .map(|d| {
            if d.len() >= 10 {
                d[d.len() - 10..].to_string()
            } else {
                String::new()
            }
        })
        .unwrap_or_default();

    let rows = sqlx::query(
        "SELECT id, email, first_name, last_name, phone, company, job_title, city, state,
                country, source, score, score_category, is_active, last_contacted_at,
                notes, created_at, updated_at
           FROM contacts
          WHERE tenant_id = $1
            AND ($4 = '' OR email ILIKE '%' || $4 || '%'
                 OR first_name ILIKE '%' || $4 || '%' OR last_name ILIKE '%' || $4 || '%'
                 OR (right(regexp_replace(coalesce(phone, ''), '[^0-9]', '', 'g'), 10)
                     = right(regexp_replace($4, '[^0-9]', '', 'g'), 10)
                     AND length(regexp_replace($4, '[^0-9]', '', 'g')) >= 10))
            AND ($5 = '' OR lower(email) = $5)
            AND ($6 = '' OR right(regexp_replace(coalesce(phone, ''), '[^0-9]', '', 'g'), 10) = $6)
          ORDER BY created_at DESC, id DESC
          LIMIT $2 OFFSET $3",
    )
    .bind(tenant_id)
    .bind(limit)
    .bind(offset)
    .bind(&search)
    .bind(&exact_email)
    .bind(&exact_phone)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;

    let ids: Vec<Uuid> = rows.iter().map(|r| r.get::<Uuid, _>("id")).collect();

    // Tag names and list ids for the page, one grouped read each rather than N+1 per contact.
    let mut tags_by: std::collections::HashMap<Uuid, Vec<String>> =
        std::collections::HashMap::new();
    let mut lists_by: std::collections::HashMap<Uuid, Vec<String>> =
        std::collections::HashMap::new();
    if !ids.is_empty() {
        let tag_rows = sqlx::query(
            "SELECT ta.entity_id, t.name
               FROM tag_assignments ta
               JOIN tags t ON t.id = ta.tag_id
              WHERE ta.tenant_id = $1 AND ta.entity_type = 'contact'
                AND ta.entity_id = ANY($2)
              ORDER BY t.name",
        )
        .bind(tenant_id)
        .bind(&ids)
        .fetch_all(&s.db)
        .await
        .map_err(AppError::Database)?;
        for r in &tag_rows {
            tags_by
                .entry(r.get::<Uuid, _>("entity_id"))
                .or_default()
                .push(r.get::<String, _>("name"));
        }

        // contact_id already pins the workspace (ids come from this tenant's page), so this read
        // does not need a tenant predicate of its own — and deliberately has none, so a membership
        // row with a NULL tenant_id (older rows) still reports its list.
        let list_rows =
            sqlx::query("SELECT contact_id, list_id FROM list_members WHERE contact_id = ANY($1)")
                .bind(&ids)
                .fetch_all(&s.db)
                .await
                .map_err(AppError::Database)?;
        for r in &list_rows {
            lists_by
                .entry(r.get::<Uuid, _>("contact_id"))
                .or_default()
                .push(r.get::<Uuid, _>("list_id").to_string());
        }
    }

    let contacts: Vec<Value> = rows
        .iter()
        .map(|r| {
            let id = r.get::<Uuid, _>("id");
            let first = r.get::<Option<String>, _>("first_name").unwrap_or_default();
            let last = r.get::<Option<String>, _>("last_name").unwrap_or_default();
            let name = format!("{} {}", first, last).trim().to_string();
            let mut tags = tags_by.get(&id).cloned().unwrap_or_default();
            tags.sort();
            let mut list_ids = lists_by.get(&id).cloned().unwrap_or_default();
            list_ids.sort();
            json!({
                "id": id.to_string(),
                "name": name,
                "email": r.get::<Option<String>,_>("email"),
                "first_name": r.get::<Option<String>,_>("first_name"),
                "last_name": r.get::<Option<String>,_>("last_name"),
                "phone": r.get::<Option<String>,_>("phone"),
                "company": r.get::<Option<String>,_>("company"),
                "job_title": r.get::<Option<String>,_>("job_title"),
                "city": r.get::<Option<String>,_>("city"),
                "state": r.get::<Option<String>,_>("state"),
                "country": r.get::<Option<String>,_>("country"),
                "source": r.get::<Option<String>,_>("source"),
                "score": r.get::<Option<i32>,_>("score"),
                "score_category": r.get::<Option<String>,_>("score_category"),
                "is_active": r.get::<bool,_>("is_active"),
                "last_contacted_at": r
                    .get::<Option<chrono::DateTime<chrono::Utc>>,_>("last_contacted_at")
                    .map(|d| d.to_rfc3339()),
                "notes_excerpt": r
                    .get::<Option<String>,_>("notes")
                    .map(|n| n.chars().take(300).collect::<String>())
                    .unwrap_or_default(),
                "list_ids": list_ids,
                "tags": tags,
                "created_at": r.get::<chrono::DateTime<chrono::Utc>,_>("created_at").to_rfc3339(),
                "updated_at": r.get::<chrono::DateTime<chrono::Utc>,_>("updated_at").to_rfc3339(),
            })
        })
        .collect();

    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM contacts WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(&s.db)
        .await
        .map_err(AppError::Database)?;

    let returned = contacts.len();
    let has_more = (offset + returned as i64) < total;
    Ok(Json(json!({
        "items": contacts,
        "contacts": contacts.clone(),
        "returned": returned,
        "total": total,
        "has_more": has_more,
        "limit": limit,
        "offset": offset,
    })))
}

/// GET /api/external/deals — the READ arm for deals on the issued-key surface.
///
/// The same gap the contacts read arm closed, one object over: a deal was WRITABLE by a key
/// (`POST /api/external/deals`, stage and status moves) and not READABLE by one, so a satellite
/// that created a deal could never see what became of it — its stage, its value, whether it was
/// won. A caller that can write but cannot read has to re-derive state it already owns, and the
/// fleet's own parity census could not measure deal coverage as a result.
///
/// Scoped by the key's workspace (`resolve_key`), newest change first, `limit` capped at 500 so a
/// key can never pull an unbounded table. `total` is the workspace's own count, so a caller can
/// tell a page from the whole thing.
pub async fn external_list_deals(
    State(s): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;
    let limit: i64 = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(100)
        .clamp(1, 500);

    let rows = sqlx::query(
        "SELECT o.id, o.external_ref, o.name, o.value::float8 AS value, o.currency,
                o.probability, o.is_won, o.is_lost, o.lost_reason, o.expected_close_date,
                o.source, o.contact_id, o.owner_id, o.created_at, o.updated_at,
                st.name AS stage_name, p.name AS pipeline_name
           FROM opportunities o
           JOIN pipeline_stages st ON st.id = o.stage_id
           JOIN pipelines p ON p.id = o.pipeline_id
          WHERE o.tenant_id = $1
          ORDER BY o.updated_at DESC
          LIMIT $2",
    )
    .bind(tenant_id)
    .bind(limit)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;

    let deals: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<Uuid,_>("id").to_string(),
                "external_ref": r.get::<Option<String>,_>("external_ref"),
                "name": r.get::<String,_>("name"),
                "value": r.get::<Option<f64>,_>("value"),
                "currency": r.get::<Option<String>,_>("currency"),
                "probability": r.get::<Option<i32>,_>("probability"),
                "stage": r.get::<String,_>("stage_name"),
                "pipeline": r.get::<String,_>("pipeline_name"),
                "status": if r.get::<bool,_>("is_won") { "won" }
                          else if r.get::<bool,_>("is_lost") { "lost" }
                          else { "open" },
                "lost_reason": r.get::<Option<String>,_>("lost_reason"),
                "expected_close_date": r
                    .get::<Option<chrono::NaiveDate>,_>("expected_close_date")
                    .map(|d| d.to_string()),
                "source": r.get::<Option<String>,_>("source"),
                "contact_id": r.get::<Option<Uuid>,_>("contact_id").map(|v| v.to_string()),
                "owner_id": r.get::<Option<Uuid>,_>("owner_id").map(|v| v.to_string()),
                "created_at": r.get::<chrono::DateTime<chrono::Utc>,_>("created_at").to_rfc3339(),
                "updated_at": r.get::<chrono::DateTime<chrono::Utc>,_>("updated_at").to_rfc3339(),
            })
        })
        .collect();

    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM opportunities WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(&s.db)
        .await
        .map_err(AppError::Database)?;

    Ok(Json(
        json!({ "deals": deals, "returned": deals.len(), "total": total }),
    ))
}

pub async fn external_list_lists(
    State(s): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;
    let (limit, offset) = page_window(&q);

    let rows = sqlx::query(
        "SELECT id, name, description, list_type, member_count, is_active
         FROM lists WHERE tenant_id = $1 ORDER BY name, id LIMIT $2 OFFSET $3",
    )
    .bind(tenant_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;

    let lists: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<Uuid,_>("id").to_string(),
                "name": r.get::<String,_>("name"),
                "description": r.get::<Option<String>,_>("description"),
                "list_type": r.get::<String,_>("list_type"),
                "member_count": r.get::<i32,_>("member_count"),
                "is_active": r.get::<bool,_>("is_active"),
            })
        })
        .collect();

    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM lists WHERE tenant_id = $1")
        .bind(tenant_id)
        .fetch_one(&s.db)
        .await
        .map_err(AppError::Database)?;

    let returned = lists.len();
    let has_more = (offset + returned as i64) < total;
    Ok(Json(json!({
        "items": lists,
        "lists": lists.clone(),
        "returned": returned,
        "total": total,
        "has_more": has_more,
        "limit": limit,
        "offset": offset,
    })))
}

/// The standard contact keys a capture app may map to, in the order the mapper shows them.
///
/// This is the five every workspace has as real columns on `contacts` (verified against the table,
/// not assumed): a mapper must never offer a field the writer cannot store. `type` is the mapper's
/// input vocabulary, not the Postgres column type — every one of these arrives as text over the
/// external API and the writer accepts it as such.
const STANDARD_CONTACT_FIELDS: &[(&str, &str, &str)] = &[
    ("email", "Email", "string"),
    ("first_name", "First name", "string"),
    ("last_name", "Last name", "string"),
    ("phone", "Phone", "string"),
    ("company", "Company", "string"),
];

/// The `contact_custom_fields.field_type` vocabulary, folded onto the mapper's own. Everything a
/// push auto-provisions is inferred as `text` (see [`infer_type`]); a mapper client reads `string`
/// for free text, so the two names never disagree on screen.
fn mapper_field_type(field_type: &str) -> &str {
    match field_type {
        "text" | "" => "string",
        other => other,
    }
}

/// GET /api/external/contact-fields — the workspace's contact field catalogue.
///
/// This is the right-hand column of a capture app's field mapper: the standard contact keys plus
/// every ACTIVE custom field this workspace owns. It reads, it never writes, and the tenant comes
/// from the key — a key can only ever be shown its own workspace's catalogue, so one workspace's
/// custom field names are not visible to another.
///
/// Shape: `{"fields":[{"key","label","type","custom"}],"total":N}`.
pub async fn external_contact_fields(
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;

    // Tuple-decode, never `Row::get`: the three columns are NOT NULL, but a decode that panics on a
    // shape surprise kills a panic=abort API process, so the read is typed end to end.
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT key, label, field_type FROM contact_custom_fields WHERE tenant_id = $1 AND is_active = true ORDER BY position, label, key",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;

    let mut fields: Vec<Value> = STANDARD_CONTACT_FIELDS
        .iter()
        .map(|(key, label, ty)| json!({"key": key, "label": label, "type": ty, "custom": false}))
        .collect();

    for (key, label, field_type) in rows {
        fields.push(json!({
            "key": key,
            "label": label,
            "type": mapper_field_type(&field_type),
            "custom": true,
        }));
    }

    let total = fields.len();
    Ok(Json(json!({ "fields": fields, "total": total })))
}

/// GET /api/external/tags — the workspace's tag names, for a capture app's tag pills.
///
/// Read-only and key-scoped like every other arm here. Returns tag name + colour (the console's own
/// colour, so a pill looks the same wherever it is rendered); archived tags are left out.
pub async fn external_list_tags(
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;

    // `color` IS nullable, so it decodes into `Option` and a NULL can never panic the process.
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT name, color FROM tags WHERE tenant_id = $1 AND is_active = true ORDER BY name",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;

    let tags: Vec<Value> = rows
        .into_iter()
        .map(|(name, color)| json!({ "name": name, "color": color }))
        .collect();

    let total = tags.len();
    Ok(Json(json!({ "tags": tags, "total": total })))
}

/// GET /api/external/whoami — which workspace does this key belong to?
///
/// The BYOK translation a spoke needs (kanban t_7006ae48): a FunnelSwift workspace holds its own
/// CoreSwift key, has no CoreSwift tenant uuid in its own database (a uuid names a DIFFERENT
/// company in each app), and must not call the shared-key tenant lookup to find one. The key IS the
/// answer: this reads the workspace from [`resolve_key`] — the same resolution every other arm uses
/// — and returns its id, name and slug. Read-only, meters one API call like every keyed request,
/// and can only ever describe the caller's own workspace.
pub async fn external_whoami(
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, key_id) = resolve_key(&s, &headers).await?;

    let row: Option<(String, String)> =
        sqlx::query_as("SELECT name, slug FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await
            .map_err(AppError::Database)?;
    // `resolve_key` already proved a live key owned by a live user; a tenant row it names can only
    // be missing if the workspace was deleted mid-request, and then there is nothing to name.
    let Some((name, slug)) = row else {
        return Err(AppError::NotFound(
            "account: the key's account no longer exists".into(),
        ));
    };

    Ok(Json(json!({
        "tenant_id": tenant_id.to_string(),
        "name": name,
        "slug": slug,
        "key_id": key_id.to_string(),
        "source_app": "coreswift",
    })))
}

/// GET /api/external/calendars — the workspace's calendars, for another app's picker (kanban
/// t_70fd9e01).
///
/// WHY: a business has several services, each with its own calendar and its own hours, so a campaign,
/// a phone system or a light booking form has to point at ONE calendar — not at "the workspace" and
/// not at a hardcoded slug. This answers the catalogue a dropdown needs: the id to store, the name to
/// show, the slug and the booking URL the customer can be sent to, plus the calendar's own duration
/// and timezone. The workspace comes from the KEY (never from the caller), so one workspace's key can
/// never list another's calendars.
///
/// `external_calendar_connected` says whether this calendar mirrors a Google/Outlook calendar; when it
/// is true, callers should treat a slot as provisional while that calendar's sync is stale (the
/// public availability answers `synced:false` in that case).
pub async fn external_list_calendars(
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;
    type Row = (
        Uuid,
        String,
        String,
        String,
        String,
        bool,
        String,
        Option<i64>,
        i64,
        bool,
    );
    let rows: Vec<Row> = sqlx::query_as(
        r#"SELECT bc.id, bc.name, bc.slug, bc.kind::text AS kind, bc.timezone, bc.is_active,
                  bc.currency,
                  (SELECT min(r.duration_min)::bigint FROM booking_resources r
                    WHERE r.calendar_id = bc.id AND r.active) AS duration_min,
                  (SELECT count(*)::bigint FROM booking_resources r
                    WHERE r.calendar_id = bc.id AND r.active) AS positions,
                  (bc.google_refresh_token IS NOT NULL) AS external_connected
             FROM booking_calendars bc
            WHERE bc.tenant_id = $1
            ORDER BY bc.is_active DESC, bc.name"#,
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;

    // The tenant's own slug travels in every booking link: several workspaces publish booking pages
    // on one host, so the link has to say which workspace it belongs to or a duplicate calendar name
    // could open the wrong company's page.
    let tenant_slug: String = sqlx::query_scalar("SELECT slug FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_one(&s.db)
        .await
        .map_err(AppError::Database)?;

    let calendars: Vec<Value> = rows
        .into_iter()
        .map(
            |(
                id,
                name,
                slug,
                kind,
                timezone,
                is_active,
                currency,
                duration_min,
                positions,
                connected,
            )| {
                json!({
                    "id": id.to_string(),
                    "name": name,
                    "slug": slug,
                    "kind": kind,
                    "timezone": timezone,
                    "is_active": is_active,
                    "currency": currency,
                    "duration_min": duration_min,
                    "positions": positions,
                    "external_calendar_connected": connected,
                    // the one link a customer can be handed; built the same way the confirmation
                    // mail and campaign tokens build it (campaigns::render::BOOKING_PUBLIC_BASE)
                    "booking_url": format!(
                        "{}/book/{}?w={}",
                        crate::campaigns::render::BOOKING_PUBLIC_BASE,
                        slug,
                        tenant_slug
                    ),
                })
            },
        )
        .collect();
    let count = calendars.len();
    Ok(Json(json!({
        "workspace": tenant_slug,
        "count": count,
        "calendars": calendars,
    })))
}

/// POST /api/external/contacts — upsert contact + list + tags + field mapping.
///
/// Body:
/// {
///   "first_name": "...", "last_name": "...", "email": "...", "phone": "...",
///   // ... any other built-in fields ...
///   "list_id": "uuid",           // optional — target list
///   "tags": ["a", "b"],          // optional — additive; temperature tags obey hot > warm
///   "remove_tags": ["b"],        // optional — tag NAMES to take off the contact (kanban t_6eb0d9fc)
///   "fields": { "budget": "5000", "preferred_product": "Pro" },  // custom data points
///   "source_app": "incentiveswift",
///   "metadata": { "ada_workspace_id": "..." }   // optional; source_app/last_source_app are reserved
/// }
pub async fn external_push_contact(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;
    let obj = body
        .as_object()
        .ok_or_else(|| AppError::BadRequest("body must be an object".into()))?;
    let source_raw = body
        .get("source_app")
        .and_then(|v| v.as_str())
        .unwrap_or("external")
        .trim()
        .to_string();
    // Attribution is the hub's job, not the caller's: canonicalize whatever the spoke
    // sent (aliases included) and keep the raw wire value for audit. Unrecognized slugs
    // are preserved rather than dropped, so they still appear in "leads by capture app".
    let source_app = crate::integration_center::normalize_source_app(&source_raw);

    // Split into built-in vs custom
    let mut builtin = std::collections::HashMap::new();
    let mut custom = std::collections::HashMap::new();
    let mut custom_labels: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for (k, v) in obj.iter() {
        // `tenant_id` / `aid` are explicitly IGNORED: the key resolves the tenant, and a
        // body field must never be able to steer a lead into another account. Ignoring it
        // (rather than storing it as a custom field) keeps that visible in the contract.
        if k == "list_id"
            || k == "tags"
            || k == "remove_tags"
            || k == "fields"
            || k == "source_app"
            || k == "metadata"
        {
            continue;
        }
        if k.eq_ignore_ascii_case("tenant_id") || k.eq_ignore_ascii_case("aid") {
            continue;
        }
        // A LABEL IS A FIELD NAME (contract §1): "Work email" is the email, "Cell phone" is the
        // phone — the five standard fields auto-map from their synonyms, so a spoke that labels its
        // own form does not create a parallel custom field for a field the hub already has.
        let norm = match crate::lead_capture::builtin_key(k) {
            Some(canonical) => canonical.to_string(),
            None => k.to_lowercase(),
        };
        if is_builtin(&norm) {
            if let Some(s) = value_to_string(v) {
                builtin.insert(norm.clone(), s);
            }
        } else if let Some(s) = value_to_string(v) {
            custom_labels.insert(norm.clone(), k.trim().to_string());
            custom.insert(norm.clone(), s);
        }
    }

    // Also merge any fields under "fields"
    if let Some(fields) = body.get("fields").and_then(|v| v.as_object()) {
        for (k, v) in fields.iter() {
            let norm = k.to_lowercase();
            if is_builtin(&norm) {
                if let Some(s) = value_to_string(v) {
                    builtin.insert(norm.clone(), s);
                }
            } else if let Some(s) = value_to_string(v) {
                custom.insert(norm.clone(), s);
            }
        }
    }

    // The hub always attributes the lead: when the caller sent no explicit `source`, the
    // canonical capture-app slug becomes the contact's source, so both the plain column
    // (`contacts.source`) and `metadata->>'source_app'` report "leads by capture app".
    builtin
        .entry("source".to_string())
        .or_insert_with(|| source_app.clone());

    let contact_id = upsert_contact(&s, tenant_id, &builtin, &source_app, &source_raw).await?;

    // Optional caller metadata — e.g. a client's own workspace id on the originating app. It is
    // written as jsonb, one key at a time, so it can never clobber a sibling key.
    //
    // The hub OWNS attribution: `source_app` / `last_source_app` are stripped from whatever the
    // caller sends, so a spoke cannot rewrite which app captured the lead.
    if let Some(meta) = body.get("metadata").and_then(|v| v.as_object()) {
        for (k, v) in meta.iter() {
            let key = k.trim();
            if key.is_empty() || key == "source_app" || key == "last_source_app" {
                continue;
            }
            let Some(text) = value_to_string(v) else {
                continue;
            };
            sqlx::query(
                "UPDATE contacts
                    SET metadata = jsonb_set(COALESCE(metadata, '{}'::jsonb), ARRAY[$2]::text[], to_jsonb($3::text), true),
                        updated_at = NOW()
                  WHERE id = $1 AND tenant_id = $4",
            )
            .bind(contact_id)
            .bind(key)
            .bind(text)
            .bind(tenant_id)
            .execute(&s.db)
            .await
            .map_err(AppError::Database)?;
        }
    }

    // Optional list assignment
    if let Some(list_id) = body.get("list_id").and_then(|v| v.as_str()) {
        if let Ok(lid) = Uuid::parse_str(list_id) {
            assign_list_membership(&s, tenant_id, contact_id, lid).await?;
        }
    }

    // Optional tag removals (kanban t_6eb0d9fc): FunnelSwift's tag sync sends the lead's FULL
    // current tag list in `tags` plus the names that were taken off in `remove_tags`. Removals run
    // BEFORE additions, so a tag carrying both arrays is not re-added by its own removal and a
    // deliberate cool-down (remove "hot" + add "warm") lands in one push.
    let mut tags_removed: usize = 0;
    if let Some(remove) = body.get("remove_tags").and_then(|v| v.as_array()) {
        let names: Vec<String> = remove
            .iter()
            .filter_map(|t| t.as_str().map(String::from))
            .collect();
        tags_removed =
            crate::tags::remove_by_name(&s.db, tenant_id, "contact", contact_id, &names).await?;
    }

    // Optional tags
    if let Some(tags) = body.get("tags").and_then(|v| v.as_array()) {
        let tags: Vec<String> = tags
            .iter()
            .filter_map(|t| t.as_str().map(String::from))
            .collect();
        apply_tags(&s, tenant_id, contact_id, &tags).await?;
    }

    // Custom data points -> auto-provision fields + store values
    let mut created_fields: Vec<Value> = vec![];
    for (key, val) in custom.iter() {
        let label = custom_labels
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.clone());
        let field_key = normalize_key(&label);
        let field_type = infer_type(&Value::String(val.clone()));
        let field_id =
            ensure_field(&s, tenant_id, &field_key, &label, field_type, &source_app).await?;
        set_field_value(&s, contact_id, field_id, val).await?;
        created_fields.push(json!({ "key": field_key, "label": label, "type": field_type }));
    }

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": contact_id.to_string(),
            "source_app": source_app,
            "source_raw": source_raw,
            "list_assigned": body.get("list_id").is_some(),
            "tags_applied": body.get("tags").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            "tags_removed": tags_removed,
            "auto_created_fields": created_fields,
        })),
    ))
}

// ── COMPANY WRITER (kanban t_f5b95f1b) ───────────────────────────────────────────────────────
//
// The SwiftImpact agency → CoreSwift client sync pushes TWO halves for every agency client: the
// person through `POST /api/external/contacts` and the BUSINESS through this door. Until this
// existed the agency side had nowhere to send the company, so every client save stopped at a 403
// and the Companies screen never saw the agency's clients (kanban t_823a85fe).
//
// FIND-OR-CREATE, never a blind insert: the same business pushed twice is ONE `companies` row.
// The lookup is tenant-scoped, case-insensitive on the name, and also matches the bare DOMAIN
// when the caller sent one (or when the website names one), so "Acme Ltd" / "acme.com" spelled
// two ways is still one organisation. An existing row has ONLY its EMPTY fields filled — a push
// can never overwrite a website, phone or email a person already curated — and it is answered
// with `created: false` and HTTP 200; a new row answers 201. `tenant_id` in the body is ignored
// exactly like the contacts surface: the key resolves the workspace.
//
// It creates no contact (the spoke upserts that separately) and no deal.

/// A company's web address reduced to its bare host: no scheme, no `www.`, no path or port,
/// lower-case. `None` when nothing usable is left, so a junk `website` never becomes a domain
/// that swallows a later company.
fn company_host(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    let after_scheme = s
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(s.as_str());
    let host = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
    let host = host.split(':').next().unwrap_or("").trim();
    let host = host.strip_prefix("www.").unwrap_or(host);
    let host = host.trim_end_matches('.').trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// One optional text field off an external-API body: NUL-free, trimmed, empty → `None`, and
/// clipped to the column's width so an over-long push cannot raise a 500 from Postgres.
fn company_opt(obj: &serde_json::Map<String, Value>, key: &str, max: usize) -> Option<String> {
    obj.get(key)
        .and_then(value_to_string)
        .map(|v| crate::security::free_text::strip_nul(&v))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(|v| v.chars().take(max).collect())
}

/// POST /api/external/companies — find-or-create the business an outside system is pushing.
///
/// Body: { "name": "Acme Ltd",            (required — `company` / `company_name` accepted)
///         "website": "https://acme.com", "domain": "acme.com", "phone": "...", "email": "...",
///         "industry", "size", "city", "state", "country", "address_line1", "address_line2",
///         "postal_code", "notes", "description", "source_app": "missedcallrespondr" }
///
/// Response: 200 { id, created: false, name, domain, website } for a row that already existed,
///           201 { id, created: true,  name, domain, website } for a row created here.
pub async fn external_upsert_company(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, key_id) = resolve_key(&s, &headers).await?;
    let obj = body
        .as_object()
        .ok_or_else(|| AppError::BadRequest("body must be an object".into()))?;

    let name_raw = ["name", "company", "company_name"]
        .iter()
        .find_map(|k| company_opt(obj, k, 300))
        .ok_or_else(|| AppError::BadRequest("name is required".into()))?;
    let name = crate::security::free_text::single_line(&name_raw, "Company name", 255)?;

    let website = company_opt(obj, "website", 255);
    // The DOMAIN is the second identity: normalize whatever arrived, or derive it from a website.
    let domain = company_opt(obj, "domain", 255)
        .and_then(|d| company_host(&d))
        .or_else(|| website.as_deref().and_then(company_host));
    let phone = company_opt(obj, "phone", 50);
    let email = company_opt(obj, "email", 255);
    let industry = company_opt(obj, "industry", 100);
    let size = company_opt(obj, "size", 50);
    let city = company_opt(obj, "city", 100);
    let state = company_opt(obj, "state", 100);
    let country = company_opt(obj, "country", 100);
    let address_line1 = company_opt(obj, "address_line1", 255);
    let address_line2 = company_opt(obj, "address_line2", 255);
    let postal_code = company_opt(obj, "postal_code", 50);
    let notes = company_opt(obj, "notes", 4000);
    let description = company_opt(obj, "description", 4000);

    // Attribution is the hub's job: normalize the spoke's slug, keep the raw wire value for audit.
    let source_raw = body
        .get("source_app")
        .and_then(|v| v.as_str())
        .unwrap_or("external")
        .trim()
        .to_string();
    let source_norm = crate::integration_center::normalize_source_app(&source_raw);
    let source_label = if source_norm.trim().is_empty() {
        source_raw.clone()
    } else {
        source_norm
    };
    let metadata = json!({
        "source_app": source_label,
        "last_source_app": source_label,
        "source_raw": source_raw,
        "source_api_key_id": key_id.to_string(),
    });

    let mut tx = s.db.begin().await.map_err(AppError::Database)?;
    // ONE critical section per (workspace, business name) so two presses that arrive together
    // cannot both miss the lookup and insert a second row.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text))")
        .bind(format!(
            "external-company:{tenant_id}:{}",
            name.to_lowercase()
        ))
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;

    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM companies
          WHERE tenant_id = $1 AND is_active = true
            AND ( lower(name) = lower($2)
                  OR ($3::text IS NOT NULL AND lower(COALESCE(domain, '')) = $3::text) )
          ORDER BY (lower(name) = lower($2)) DESC, created_at ASC
          LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&name)
    .bind(domain.as_deref())
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?;

    if let Some(id) = existing {
        // Fill ONLY what is empty; a curated website / phone / email is never overwritten.
        let row = sqlx::query(
            "UPDATE companies
                SET website       = COALESCE(NULLIF(btrim(website), ''), $3),
                    domain        = COALESCE(NULLIF(btrim(domain), ''), $4),
                    phone         = COALESCE(NULLIF(btrim(phone), ''), $5),
                    email         = COALESCE(NULLIF(btrim(email), ''), $6),
                    industry      = COALESCE(NULLIF(btrim(industry), ''), $7),
                    size          = COALESCE(NULLIF(btrim(size), ''), $8),
                    city          = COALESCE(NULLIF(btrim(city), ''), $9),
                    state         = COALESCE(NULLIF(btrim(state), ''), $10),
                    country       = COALESCE(NULLIF(btrim(country), ''), $11),
                    address_line1 = COALESCE(NULLIF(btrim(address_line1), ''), $12),
                    address_line2 = COALESCE(NULLIF(btrim(address_line2), ''), $13),
                    postal_code   = COALESCE(NULLIF(btrim(postal_code), ''), $14),
                    notes         = COALESCE(NULLIF(btrim(notes), ''), $15),
                    description   = COALESCE(NULLIF(btrim(description), ''), $16),
                    updated_at    = NOW()
              WHERE id = $1 AND tenant_id = $2
              RETURNING id, name, domain, website",
        )
        .bind(id)
        .bind(tenant_id)
        .bind(&website)
        .bind(&domain)
        .bind(&phone)
        .bind(&email)
        .bind(&industry)
        .bind(&size)
        .bind(&city)
        .bind(&state)
        .bind(&country)
        .bind(&address_line1)
        .bind(&address_line2)
        .bind(&postal_code)
        .bind(&notes)
        .bind(&description)
        .fetch_one(&mut *tx)
        .await
        .map_err(AppError::Database)?;

        tx.commit().await.map_err(AppError::Database)?;
        let out_id: Uuid = row.get("id");
        return Ok((
            StatusCode::OK,
            Json(json!({
                "id": out_id.to_string(),
                "created": false,
                "name": row.get::<String, _>("name"),
                "domain": row.try_get::<Option<String>, _>("domain").ok().flatten(),
                "website": row.try_get::<Option<String>, _>("website").ok().flatten(),
            })),
        ));
    }

    let new_id = Uuid::new_v4();
    let row = sqlx::query(
        "INSERT INTO companies (id, tenant_id, name, website, domain, phone, email, industry,
                                size, city, state, country, address_line1, address_line2,
                                postal_code, notes, description, metadata)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)
         RETURNING id, name, domain, website",
    )
    .bind(new_id)
    .bind(tenant_id)
    .bind(&name)
    .bind(&website)
    .bind(&domain)
    .bind(&phone)
    .bind(&email)
    .bind(&industry)
    .bind(&size)
    .bind(&city)
    .bind(&state)
    .bind(&country)
    .bind(&address_line1)
    .bind(&address_line2)
    .bind(&postal_code)
    .bind(&notes)
    .bind(&description)
    .bind(&metadata)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": row.get::<Uuid, _>("id").to_string(),
            "created": true,
            "name": row.get::<String, _>("name"),
            "domain": row.try_get::<Option<String>, _>("domain").ok().flatten(),
            "website": row.try_get::<Option<String>, _>("website").ok().flatten(),
        })),
    ))
}

// ── DEAL WRITER (David, 2026-11-20 — kanban t_2df68850) ─────────────────────────────────────
//
// An outside system (XRide Dispatch is the first) turns an unbooked quote into a deal and keeps
// it in step here. The ONE rule that matters: `external_ref` identifies the deal. Send the same
// ref twice and the second call UPDATES the deal it created — it never makes a second one. That
// is enforced by a unique index on `(tenant_id, external_ref)`, so it holds even if two pushes
// race.
//
// `tenant_id` in the body is ignored, exactly like the contacts surface: the key resolves the
// workspace. Every id in the body is verified against that workspace.

/// A readable name for the credential, so the deal's timeline says which system wrote it.
async fn key_label(s: &AppState, key_id: Uuid) -> String {
    let name: Option<String> =
        sqlx::query_scalar("SELECT name FROM personal_api_keys WHERE id = $1")
            .bind(key_id)
            .fetch_optional(&s.db)
            .await
            .ok()
            .flatten();
    match name {
        Some(n) if !n.trim().is_empty() => format!("{} (API key)", n.trim()),
        _ => "outside system (API key)".to_string(),
    }
}

/// POST /api/external/deals
pub async fn external_upsert_deal(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, key_id) = resolve_key(&s, &headers).await?;
    let obj = body
        .as_object()
        .ok_or_else(|| AppError::BadRequest("body must be an object".into()))?;
    let req: crate::deals::models::DealUpsert = serde_json::from_value(Value::Object(obj.clone()))
        .map_err(|e| {
            // The refusal names the field: a bare "invalid body" costs the caller a debugging
            // session, and this endpoint is meant to be wired from another codebase.
            AppError::Validation(format!("deal body could not be read: {e}"))
        })?;
    if req
        .external_ref
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        return Err(AppError::Validation(
            "external_ref is required: it is what makes a re-send update this deal instead of \
             creating a second one"
                .to_string(),
        ));
    }
    let label = key_label(&s, key_id).await;
    let actor = crate::deals::writer::Actor {
        user_id: None,
        label: &label,
    };
    let outcome = crate::deals::writer::upsert(&s, tenant_id, req, &actor).await?;
    let status = if outcome.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(json!({
            "id": outcome.deal.id,
            "external_ref": outcome.deal.external_ref,
            "created": outcome.created,
            "matched_by": outcome.matched_by,
            "stage_moved": outcome.stage_moved,
            "pipeline_created": outcome.pipeline_created,
            "title": outcome.deal.name,
            "stage_id": outcome.deal.stage_id,
            "pipeline_id": outcome.deal.pipeline_id,
            "value": outcome.deal.value,
            "currency": outcome.deal.currency,
            "probability": outcome.deal.probability,
            "status": if outcome.deal.is_won { "won" }
                      else if outcome.deal.is_lost { "lost" }
                      else { "open" },
        })),
    ))
}

async fn deal_by_external_ref(
    s: &AppState,
    tenant_id: Uuid,
    external_ref: &str,
) -> Result<Uuid, AppError> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM opportunities WHERE tenant_id = $1 AND external_ref = $2",
    )
    .bind(tenant_id)
    .bind(external_ref)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| {
        AppError::NotFound(format!(
            "no deal in this account carries external reference {external_ref}"
        ))
    })
}

/// PATCH /api/external/deals/:external_ref/stage — the outside system moves the deal.
pub async fn external_deal_stage(
    State(s): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(external_ref): axum::extract::Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, key_id) = resolve_key(&s, &headers).await?;
    let deal_id = deal_by_external_ref(&s, tenant_id, &external_ref).await?;
    let label = key_label(&s, key_id).await;
    let actor = crate::deals::writer::Actor {
        user_id: None,
        label: &label,
    };
    let stage_id = body
        .get("stage_id")
        .and_then(|v| v.as_str())
        .and_then(|v| Uuid::parse_str(v).ok());
    let stage_name = body.get("stage").and_then(|v| v.as_str());
    let stage_id = match (stage_id, stage_name) {
        (Some(id), _) => id,
        (None, Some(name)) => {
            let deal_pipeline: Uuid =
                sqlx::query_scalar("SELECT pipeline_id FROM opportunities WHERE id = $1")
                    .bind(deal_id)
                    .fetch_one(&s.db)
                    .await?;
            sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM pipeline_stages WHERE pipeline_id = $1 AND lower(name) = lower($2) LIMIT 1",
            )
            .bind(deal_pipeline)
            .bind(name)
            .fetch_optional(&s.db)
            .await?
            .ok_or_else(|| {
                AppError::Validation(format!("stage \"{name}\" does not exist on this pipeline"))
            })?
        }
        (None, None) => {
            return Err(AppError::Validation(
                "stage_id or stage is required".to_string(),
            ))
        }
    };
    let (deal, moved) =
        crate::deals::writer::move_stage(&s, tenant_id, deal_id, stage_id, &actor).await?;
    Ok(Json(json!({
        "id": deal.id,
        "external_ref": deal.external_ref,
        "moved": moved,
        "stage_id": deal.stage_id,
        "status": if deal.is_won { "won" } else if deal.is_lost { "lost" } else { "open" },
    })))
}

/// POST /api/external/deals/:external_ref/status — won / lost / reopened.
pub async fn external_deal_status(
    State(s): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(external_ref): axum::extract::Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, key_id) = resolve_key(&s, &headers).await?;
    let deal_id = deal_by_external_ref(&s, tenant_id, &external_ref).await?;
    let status = body
        .get("status")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::Validation("status is required (open|won|lost)".to_string()))?;
    let lost_reason = body.get("lost_reason").and_then(|v| v.as_str());
    let label = key_label(&s, key_id).await;
    let actor = crate::deals::writer::Actor {
        user_id: None,
        label: &label,
    };
    let deal =
        crate::deals::writer::set_status(&s, tenant_id, deal_id, status, lost_reason, &actor)
            .await?;
    Ok(Json(json!({
        "id": deal.id,
        "external_ref": deal.external_ref,
        "stage_id": deal.stage_id,
        "is_won": deal.is_won,
        "is_lost": deal.is_lost,
        "lost_reason": deal.lost_reason,
    })))
}

pub fn router() -> axum::Router<AppState> {
    use axum::routing::{get, patch, post};
    axum::Router::new()
        .route("/lists", get(external_list_lists))
        .route(
            "/contacts",
            get(external_list_contacts).post(external_push_contact),
        )
        // THE FIELD CATALOGUE (kanban t_8a337e7b): a capture app's field mapper needs to know what
        // this workspace's contact writer accepts before it can offer a right-hand column. Five
        // standard keys plus this workspace's own active custom fields; read-only, key-scoped.
        .route("/contact-fields", get(external_contact_fields))
        // Tag pills for the same mapper — this workspace's tag names, never another's.
        .route("/tags", get(external_list_tags))
        // WHICH WORKSPACE IS THIS KEY? (kanban t_7006ae48 — the fleet BYOK rule, contract §7.) A
        // spoke holds the workspace's own key but not its CoreSwift tenant uuid (a uuid names a
        // different company in each app), so it asks this instead of the shared-key lookup. Reads
        // the workspace from the key; metered once like every keyed call.
        .route("/whoami", get(external_whoami))
        // A FREE ACCOUNT FOR AN AGENT HUB CLIENT (audit gap 7.20): platform-administrator keys only.
        .route("/provision-account", post(crate::hub_provision::provision))
        .route(
            "/provision-account/welcome",
            post(crate::hub_provision::welcome),
        )
        // THE CALENDAR CATALOGUE (kanban t_70fd9e01): which calendars this workspace books into,
        // with each one's booking URL, so another app can offer a picker instead of guessing a slug.
        .route("/calendars", get(external_list_calendars))
        .route(
            "/deals",
            get(external_list_deals).post(external_upsert_deal),
        )
        // THE COMPANY WRITER (kanban t_f5b95f1b): the SwiftImpact agency → CoreSwift client sync
        // pushes a client's BUSINESS here, find-or-create on lower(name) or domain, so saving the
        // same client twice leaves ONE companies row. The key resolves the workspace; the contact
        // row is upserted separately through `/contacts`.
        .route("/companies", post(external_upsert_company))
        .route("/deals/:external_ref/stage", patch(external_deal_stage))
        .route("/deals/:external_ref/status", post(external_deal_status))
        // THE BOOKING INTAKE (kanban t_49566d49). A spoke — MissedCall's light booking, a phone
        // system, any future app — books with the workspace's own key. Idempotent on external_ref,
        // lands on the same calendar and timeline as a booking-page order, tagged with its source.
        .route(
            "/bookings",
            post(crate::calendar_sync::intake::create_external_booking),
        )
        // THE HUB'S WRITE-BACK DOORS (David 2026-12-31): a conversation's note, a tag coming off,
        // a list membership on or off, and a ticket an agent opens. All POST — a workspace key that
        // may not delete can call every one of them.
        .route("/contacts/:id/notes", post(external_contact_note))
        .route(
            "/contacts/:id/tags/remove",
            post(external_contact_tag_remove),
        )
        .route("/lists/:list_id/contacts", post(external_list_add_contact))
        .route(
            "/lists/:list_id/contacts/remove",
            post(external_list_remove_contact),
        )
        .route("/tickets", post(external_create_ticket))
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// THE HUB'S WRITE-BACK DOORS (David 2026-12-31) — what Swift Agent Hub calls after a conversation
//
// These are POST on purpose. A workspace key minted `read_write_no_delete` may create and change
// but never delete, so a delete verb (or a path segment naming one) is refused by the credential
// boundary before any handler runs. Removing a tag or taking somebody out of a list is therefore a
// POST to a `/remove` door, which the same key CAN call — the boundary's rule is untouched, and the
// hub never needs an account key to keep a contact book tidy.
// ─────────────────────────────────────────────────────────────────────────────────────────────

/// The workspace's own contact, by id — None when it is not in this workspace (never another's).
async fn contact_in_workspace(
    s: &AppState,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<Uuid>, AppError> {
    sqlx::query_scalar("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await
        .map_err(AppError::Database)
}

/// The workspace's own contact, by its email (the hub usually knows the address, not our uuid).
async fn contact_by_email(
    s: &AppState,
    tenant_id: Uuid,
    email: &str,
) -> Result<Option<Uuid>, AppError> {
    sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
    )
    .bind(tenant_id)
    .bind(email.trim())
    .fetch_optional(&s.db)
    .await
    .map_err(AppError::Database)
}

/// `POST /api/external/contacts/:id/notes` — APPEND a note to a contact.
///
/// The hub writes the conversation summary (and transcript) here after a conversation. It APPENDS
/// and never replaces: a second conversation adds to what a person already has, and notes somebody
/// typed by hand are never touched. `updated_at` is left alone for the same reason the importer
/// leaves it alone — a note is not a change to the record's own fields.
pub async fn external_contact_note(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;
    let text = body
        .get("note")
        .or_else(|| body.get("text"))
        .or_else(|| body.get("body"))
        .or_else(|| body.get("content"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| AppError::BadRequest("note is required — send {\"note\": \"…\"}.".into()))?;

    if contact_in_workspace(&s, tenant_id, id).await?.is_none() {
        return Err(AppError::NotFound(format!("contact {id}")));
    }

    let changed = sqlx::query(
        "UPDATE contacts
            SET notes = CASE
                          WHEN notes IS NULL OR btrim(notes) = '' THEN $3
                          ELSE notes || E'\\n\\n' || $3
                        END
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(text)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?
    .rows_affected();

    Ok((
        StatusCode::CREATED,
        Json(json!({ "ok": changed > 0, "contact_id": id })),
    ))
}

/// `POST /api/external/contacts/:id/tags/remove` `{"name": "…"}` — take a tag off a contact.
///
/// POST rather than DELETE because the hub's workspace key may not delete (see the block comment).
/// A tag that is not on the contact is not an error: `removed` says what actually happened.
pub async fn external_contact_tag_remove(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or_else(|| AppError::BadRequest("name is required — which tag to take off.".into()))?;

    if contact_in_workspace(&s, tenant_id, id).await?.is_none() {
        return Err(AppError::NotFound(format!("contact {id}")));
    }

    let removed = sqlx::query(
        "DELETE FROM tag_assignments ta
               USING tags t
               WHERE ta.tag_id = t.id
                 AND ta.tenant_id = $1
                 AND ta.entity_type = 'contact'
                 AND ta.entity_id = $2
                 AND lower(t.name) = lower($3)",
    )
    .bind(tenant_id)
    .bind(id)
    .bind(name)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?
    .rows_affected();

    Ok(Json(
        json!({ "removed": removed > 0, "contact_id": id, "tag": name }),
    ))
}

/// The contact a hub call names — by `contact_id` when it has our uuid, else by `email`.
async fn named_contact(
    s: &AppState,
    tenant_id: Uuid,
    body: &Value,
) -> Result<Option<Uuid>, AppError> {
    if let Some(raw) = body.get("contact_id").and_then(|v| v.as_str()) {
        let id = Uuid::parse_str(raw.trim())
            .map_err(|_| AppError::BadRequest("contact_id must be a uuid.".into()))?;
        return contact_in_workspace(s, tenant_id, id).await;
    }
    if let Some(email) = body
        .get("email")
        .or_else(|| body.get("contact_email"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        return contact_by_email(s, tenant_id, email).await;
    }
    Ok(None)
}

/// `POST /api/external/lists/:list_id/contacts` `{"contact_id"|"email"}` — put a contact ON a list.
/// Idempotent: the same call twice is one membership.
pub async fn external_list_add_contact(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(list_id): Path<Uuid>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;

    let list: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM lists WHERE id = $1 AND tenant_id = $2")
            .bind(list_id)
            .bind(tenant_id)
            .fetch_optional(&s.db)
            .await
            .map_err(AppError::Database)?;
    if list.is_none() {
        return Err(AppError::NotFound(format!("list {list_id}")));
    }
    let contact_id = named_contact(&s, tenant_id, &body).await?.ok_or_else(|| {
        AppError::NotFound("no contact of this workspace matches contact_id / email.".into())
    })?;

    let added = sqlx::query(
        "INSERT INTO list_members (id, list_id, contact_id, tenant_id, added_manually)
         VALUES ($1, $2, $3, $4, true)
         ON CONFLICT (list_id, contact_id) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(list_id)
    .bind(contact_id)
    .bind(tenant_id)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?
    .rows_affected();

    Ok((
        StatusCode::CREATED,
        Json(json!({ "added": added > 0, "list_id": list_id, "contact_id": contact_id })),
    ))
}

/// `POST /api/external/lists/:list_id/contacts/remove` `{"contact_id"|"email"}` — take a contact
/// OFF a list. POST rather than DELETE: the hub's key may not delete.
pub async fn external_list_remove_contact(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(list_id): Path<Uuid>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;
    let contact_id = named_contact(&s, tenant_id, &body).await?.ok_or_else(|| {
        AppError::NotFound("no contact of this workspace matches contact_id / email.".into())
    })?;

    let removed = sqlx::query(
        "DELETE FROM list_members WHERE list_id = $1 AND contact_id = $2 AND tenant_id = $3",
    )
    .bind(list_id)
    .bind(contact_id)
    .bind(tenant_id)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?
    .rows_affected();

    Ok(Json(
        json!({ "removed": removed > 0, "list_id": list_id, "contact_id": contact_id }),
    ))
}

/// `POST /api/external/tickets` — an agent opens a ticket in this workspace.
///
/// `source` is `api`: the tickets table's CHECK allows manual | email | form | agent | portal |
/// widget | api | plan_request, and an issued-key call IS the api (the live proof caught a first
/// attempt that wrote `agent_hub` and the constraint refused it). The ticket lands in the same
/// queue as one a customer opened, with the same rules (a workspace's own tenant, never another's).
pub async fn external_create_ticket(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let (tenant_id, _) = resolve_key(&s, &headers).await?;
    let subject = body
        .get("subject")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::BadRequest("subject is required.".into()))?;
    let description = body
        .get("description")
        .or_else(|| body.get("body"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let priority = body
        .get("priority")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|p| ["low", "medium", "high", "urgent"].contains(p))
        .unwrap_or("medium");

    let contact_id = named_contact(&s, tenant_id, &body).await?;
    let contact_email = body
        .get("contact_email")
        .or_else(|| body.get("email"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let contact_name = body
        .get("contact_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty());

    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO tickets (tenant_id, subject, description, priority, status, source,
                              contact_id, contact_email, contact_name)
         VALUES ($1, $2, $3, $4, 'new', 'api', $5, $6, $7)
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(subject)
    .bind(description)
    .bind(priority)
    .bind(contact_id)
    .bind(contact_email)
    .bind(contact_name)
    .fetch_one(&s.db)
    .await
    .map_err(AppError::Database)?;

    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "subject": subject })),
    ))
}

/// The hub's pipeline label on a PUSHED identity (kanban t_538195c3). The three positives are the
/// identities the fleet's harnesses actually mint; the three controls are real leads whose last
/// line of defence is this test — `david@swiftsoftware.com` is the owner's own mailbox on the
/// brand domain and must never enter a customer's pipeline as a probe.
#[cfg(test)]
mod probe_identity_tests {
    use super::probe_identity;

    #[test]
    fn harness_identities_are_probes() {
        assert!(probe_identity(Some(
            "realcustomer-1795045484@swiftsoftware.com"
        )));
        assert!(probe_identity(Some("probe-x@maxxspace.com")));
        assert!(probe_identity(Some("x@example.invalid")));
    }

    #[test]
    fn real_leads_are_not_probes() {
        assert!(!probe_identity(Some("owner@albert-tire.com")));
        assert!(!probe_identity(Some("jane@acme.io")));
        assert!(!probe_identity(Some("david@swiftsoftware.com")));
    }

    #[test]
    fn no_email_is_never_a_probe() {
        assert!(!probe_identity(None));
        assert!(!probe_identity(Some("")));
        assert!(!probe_identity(Some("   ")));
    }
}

/// The company writer's one identity rule (kanban t_f5b95f1b): a website and a typed domain
/// must reduce to the SAME bare host, so `https://www.Acme.com/pricing` and `ACME.com` are one
/// organisation and never two companies rows.
#[cfg(test)]
mod company_host_tests {
    use super::company_host;

    #[test]
    fn website_and_domain_reduce_to_one_host() {
        for raw in [
            "https://www.Acme.com/pricing?plan=pro",
            "ACME.com",
            "http://acme.com:8080/",
            "acme.com.",
            "  www.acme.com  ",
        ] {
            assert_eq!(
                company_host(raw).as_deref(),
                Some("acme.com"),
                "{raw} must reduce to the bare host"
            );
        }
    }

    #[test]
    fn junk_and_empty_never_become_a_domain() {
        assert_eq!(company_host(""), None);
        assert_eq!(company_host("   "), None);
        assert_eq!(company_host("https://"), None);
        assert_eq!(company_host("https://www./"), None);
    }
}
