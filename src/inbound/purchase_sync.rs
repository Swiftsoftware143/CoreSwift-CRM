//! PURCHASE → CRM: the door a selling app posts to the moment money moved.
//!
//! `POST /api/v1/webhooks/purchase` (kanban t_2e9c4d0e, David's design via Muse seq 3057).
//!
//! The card's ask, exactly: purchase webhook → match the contact by email WITHIN the tenant →
//! create if absent, update if present → attach `<Product> Customer` → one audit line naming the
//! source redirect. No duplicate contact on a repeat purchase; a second product adds a second tag
//! to the same card.
//!
//! What this module adds, and what it deliberately does NOT re-implement:
//!   * The RECEIVING half already existed at three doors (`/api/external/contacts`,
//!     `/api/v1/webhooks/cross-app/tag-sync`, `/inbound/v3/…`) — matching by email, upserting and
//!     attaching tags by name are proven live. This door reuses those same rules (the partial unique
//!     index `idx_contacts_tenant_email` is what makes a duplicate impossible) and adds the two
//!     things that were missing: nothing fleet-wide FIRED on a purchase, and no audit line recorded
//!     which checkout produced a contact write.
//!
//! Load-bearing decisions:
//!   * Auth is TWO credentials (kanban t_7006ae48, the fleet BYOK rule, contract §7):
//!       - the app's own shared secret (`x-internal-key`), fail-closed when the server has no key
//!         configured — the tag-sync shape, BYTE-FOR-BYTE unchanged for every peer that has not
//!         migrated; and
//!       - a workspace's own issued API key (`Authorization: Bearer csk_…`). The key resolves the
//!         tenant, and a body `tenant_id` that disagrees is refused with 403 — a key for workspace
//!         A can never write into workspace B. This is what lets a spoke drop the shared key.
//!     NOT `/inbound/v3` (that family is satellite-keyed) and NOT a public token: this route
//!     writes into a tenant.
//!   * A purchase NEVER mints a tenant. Unknown `tenant_id` answers 404: a purchase belongs to a
//!     workspace that sold something. (Deliberately different from tag-sync's auto-create arm.)
//!   * `buyer.email` is required and is the ONLY identity used. No name-only match: the unique
//!     index is keyed on (tenant_id, lower(email)) and a name is not unique.
//!   * Idempotency is STRUCTURAL, not a timer: the purchase id is recorded in the row's own
//!     `metadata.purchases[]`, and the claiming UPDATE carries `NOT metadata @> [{"purchase_id":…}]`
//!     in its WHERE. Two concurrent deliveries of one purchase serialise on the row lock and the
//!     second re-reads the condition to false, so a provider retry writes no contact change, no tag
//!     and no second audit line.
//!   * `TagAdded` and the dynamic-list refresh fire ONLY when a `tag_assignments` row really
//!     appeared (rows_affected == 1) — the fleet rule, so a repeat purchase does not re-run a
//!     customer's automations.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// The one path this module serves. Named in `auth::route_policy::DUAL_CREDENTIAL_ROUTES`: the
/// shared key OR a workspace's own issued key.
pub const ROUTE: &str = "/api/v1/webhooks/purchase";

/// What a selling app posts. Field names are PUBLIC the moment another app is told to send them —
/// `deny_unknown_fields` turns a typo into a 400 naming the key instead of a silently ignored
/// purchase detail.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PurchaseRequest {
    /// The app that sold (funnelswift, incentiveswift, adaswift, coreswift, …). Recorded, not trusted.
    pub source_app: String,
    /// The workspace whose CRM holds the card.
    pub tenant_id: String,
    /// The product as the customer sees it. The tag is `format!("{product} Customer")`.
    pub product: String,
    /// Optional provider vocabulary (`purchase.completed`).
    #[serde(default)]
    pub event: Option<String>,
    /// The processor's own id for this payment. The idempotency key.
    pub purchase_id: String,
    pub buyer: PurchaseBuyer,
    #[serde(default)]
    pub metadata: Option<Value>,
    #[serde(default)]
    pub occurred_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PurchaseBuyer {
    /// Required by the handler (a 400 naming the field), not by serde: a missing field must read as
    /// the API's own refusal sentence, not as the framework's generic body error.
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
    /// Some callers send a single display name instead of the split pair.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub company: Option<String>,
}

/// What the door did, so a caller (and an operator reading a log) can tell created from updated.
#[derive(Debug, Clone)]
pub struct PurchaseSync {
    pub contact_id: Uuid,
    pub created_new: bool,
    /// True when this exact `purchase_id` had already been recorded — a replay wrote nothing.
    pub duplicate: bool,
    pub tag: String,
    pub tag_applied: bool,
}

impl PurchaseSync {
    fn body(&self, tenant_id: Uuid) -> Value {
        json!({
            "status": if self.duplicate { "duplicate" } else { "processed" },
            "contact_id": self.contact_id.to_string(),
            "tenant_id": tenant_id.to_string(),
            "created_new": self.created_new,
            "updated_existing": !self.created_new,
            "duplicate_delivery": self.duplicate,
            "tag": self.tag,
            "tag_applied": self.tag_applied,
        })
    }
}

/// Which credential authorised this delivery.
enum Door {
    /// The app's shared secret. The body names the target workspace, as it always has.
    Shared,
    /// A workspace's own issued key. It names the target workspace, and the body must agree.
    Workspace(Uuid),
}

/// Resolve the credential this delivery presents (kanban t_7006ae48).
///
/// Order is deliberate: a valid `x-internal-key` takes the SHARED arm exactly as before, so no
/// existing peer changes behaviour. Otherwise a bearer is resolved as an issued personal API key
/// ([`crate::external_api::resolve_key`], which meters the call and refuses a revoked key or an
/// inactive user). A request carrying neither — or a bearer that resolves to nothing — is 401.
async fn resolve_door(s: &AppState, headers: &HeaderMap) -> ApiResult<Door> {
    let expected = s.config.internal_sync_key.as_str();
    let presented = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !expected.is_empty() && ct_eq(presented.as_bytes(), expected.as_bytes()) {
        return Ok(Door::Shared);
    }

    let bearer_present = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if bearer_present {
        let (tenant_id, _key_id) = crate::external_api::resolve_key(s, headers).await?;
        return Ok(Door::Workspace(tenant_id));
    }

    tracing::warn!(
        "PurchaseSync refused: no credential (internal key configured={}, bearer={})",
        !expected.is_empty(),
        bearer_present
    );
    Err(AppError::Unauthorized)
}

/// `POST /api/v1/webhooks/purchase`
pub async fn handle_purchase(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<PurchaseRequest>,
) -> ApiResult<impl IntoResponse> {
    let door = resolve_door(&s, &headers).await?;

    let tenant_id = Uuid::parse_str(req.tenant_id.trim())
        .map_err(|_| AppError::BadRequest("tenant_id: must be a workspace id (uuid)".into()))?;

    // A workspace key is scoped to its OWN workspace: the tenant comes from the credential, and a
    // body that names a different one is refused rather than silently redirected. 403 (the caller
    // holds a real credential of the right kind, it just points at somebody else) and no row is
    // touched — the probe for workspace B answers 0 rows written.
    if let Door::Workspace(key_tenant) = door {
        if key_tenant != tenant_id {
            tracing::warn!(
                key_tenant = %key_tenant,
                body_tenant = %tenant_id,
                "PurchaseSync refused: key does not belong to the tenant_id in the body"
            );
            return Err(AppError::ForbiddenReason(
                "tenant_id: this API key belongs to a different workspace — a purchase can only be \
                 written into the key's own workspace"
                    .into(),
            ));
        }
    }

    let outcome = sync_purchase(&s.db, tenant_id, &req).await?;
    tracing::info!(
        tenant = %tenant_id,
        contact = %outcome.contact_id,
        source_app = %req.source_app,
        product = %req.product,
        purchase_id = %req.purchase_id,
        created_new = outcome.created_new,
        duplicate = outcome.duplicate,
        tag = %outcome.tag,
        "purchase sync processed"
    );
    Ok((StatusCode::OK, Json(outcome.body(tenant_id))))
}

/// The whole rule, callable in-process (CoreSwift's own verified plan payment calls it directly).
pub async fn sync_purchase(
    db: &PgPool,
    tenant_id: Uuid,
    req: &PurchaseRequest,
) -> Result<PurchaseSync, AppError> {
    // 1 ── The workspace must exist. A purchase never mints one.
    let exists: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(db)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!(
            "tenant_id: no workspace {tenant_id} here — a purchase never creates one"
        )));
    }

    // 2 ── Identity is the email, normalised. Required.
    let email = req
        .buyer
        .email
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_lowercase();
    if email.is_empty() {
        return Err(AppError::BadRequest(
            "buyer.email: is required — a purchase is matched to a contact by email".into(),
        ));
    }
    if !email.contains('@') {
        return Err(AppError::BadRequest(format!(
            "buyer.email: '{email}' is not an email address"
        )));
    }

    // 3 ── The product decides the tag name; blank would produce a tag called " Customer".
    let product = req.product.trim().to_string();
    if product.is_empty() {
        return Err(AppError::BadRequest(
            "product: is required — it names the tag '<Product> Customer'".into(),
        ));
    }
    let tag = crate::security::tag_name::normalize_or_validation(&format!("{product} Customer"))?;

    let purchase_id = req.purchase_id.trim().to_string();
    if purchase_id.is_empty() {
        return Err(AppError::BadRequest(
            "purchase_id: is required — it is what makes a provider retry a no-op".into(),
        ));
    }
    let source_app = {
        let s = req.source_app.trim().to_lowercase();
        if s.is_empty() {
            "unknown".to_string()
        } else {
            s
        }
    };

    // 4 ── The buyer's name: split pair, else a single name, else the email's local part. The
    // contacts columns are NOT NULL, so the fallbacks are structural, not cosmetic.
    let (fallback_first, fallback_last) = match req.buyer.name.as_deref().map(str::trim) {
        Some(n) if !n.is_empty() => split_name(n),
        _ => split_name(&email_local_part(&email)),
    };
    let first_name = req
        .buyer
        .first_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&fallback_first)
        .to_string();
    let last_name = req
        .buyer
        .last_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&fallback_last)
        .to_string();
    let company = req
        .buyer
        .company
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("")
        .to_string();
    let phone = req
        .buyer
        .phone
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);

    // 5 ── Find the card the unique index owns, INCLUDING a soft-deleted one (`is_active` is not
    // part of `idx_contacts_tenant_email`, so filtering on it here is how a 23505 becomes a 500).
    let existing: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = $2 LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&email)
    .fetch_optional(db)
    .await?;

    let (contact_id, created_new) = match existing {
        Some((id,)) => (id, false),
        None => {
            create_contact(
                db,
                tenant_id,
                &email,
                &first_name,
                &last_name,
                &company,
                phone.as_deref(),
            )
            .await?
        }
    };

    // 6 ── THE IDEMPOTENCY CLAIM. The row's own metadata is the ledger, so no new table and no
    // migration. The UPDATE also fills blanks on an existing card (a purchase is better information
    // than nothing) but never overwrites a value a person already typed.
    let purchased_at = req
        .occurred_at
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("")
        .to_string();
    let entry = json!({
        "purchase_id": purchase_id,
        "product": product,
        "source_app": source_app,
        "event": req.event.as_deref().unwrap_or(""),
        "occurred_at": purchased_at,
        "amount_cents": req.metadata.as_ref().and_then(|m| m.get("amount_cents")).cloned(),
    });

    let claimed: Option<(Uuid,)> = sqlx::query_as(
        r#"UPDATE contacts
              SET first_name = COALESCE(NULLIF(first_name, ''), $3),
                  last_name  = COALESCE(NULLIF(last_name, ''), $4),
                  company    = COALESCE(NULLIF(company, ''), $5),
                  phone      = COALESCE(phone, $6),
                  metadata   = COALESCE(metadata, '{}'::jsonb)
                               || jsonb_build_object(
                                      'purchases',
                                      COALESCE(metadata->'purchases', '[]'::jsonb)
                                        || jsonb_build_array($7::jsonb)),
                  is_active  = COALESCE(is_active, true),
                  updated_at = NOW()
            WHERE id = $1
              AND tenant_id = $2
              AND NOT COALESCE(metadata->'purchases', '[]'::jsonb)
                      @> jsonb_build_array(jsonb_build_object('purchase_id', $8))
            RETURNING id"#,
    )
    .bind(contact_id)
    .bind(tenant_id)
    .bind(&first_name)
    .bind(&last_name)
    .bind(&company)
    .bind(phone.as_deref())
    .bind(&entry)
    .bind(&purchase_id)
    .fetch_optional(db)
    .await?;

    if claimed.is_none() {
        // This purchase id is already on the card. A provider retry earns a 200 and writes nothing:
        // no contact change, no tag, no audit line.
        return Ok(PurchaseSync {
            contact_id,
            created_new,
            duplicate: true,
            tag,
            tag_applied: false,
        });
    }

    // 7 ── The tag. Get-or-create by NAME (the `<Product> Customer` vocabulary already exists in the
    // owner workspace, and a first-ever product name must still work), then assign idempotently.
    let tag_id = get_or_create_tag(db, tenant_id, &tag).await?;
    let assigned = sqlx::query(
        "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id)
         VALUES ($1, $2, 'contact', $3, $4)
         ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(tag_id)
    .bind(contact_id)
    .bind(tenant_id)
    .execute(db)
    .await?;
    let tag_applied = assigned.rows_affected() == 1;
    if tag_applied {
        // Only a REAL new assignment fans out: a repeat purchase must not re-run the customer's
        // TagAdded automations (the fleet rule, kanban t_56dddec2).
        crate::automation::engine::fire_tag_trigger(
            db, tenant_id, "contact", contact_id, tag_id, "TagAdded",
        )
        .await;
        // A dynamic list whose rule is this very tag gains the member now, not when somebody
        // presses Evaluate (`tags::apply_by_name` does the same for the booking path).
        crate::lists::evaluator::refresh_dynamic_lists(db, tenant_id).await;
    }

    // ── A BUYER STOPS BEING A PROSPECT OF WHAT THEY BOUGHT (kanban t_7da77ddf) ─────────────────
    // '<Product> Prospect' and '<Product> Customer' are two lists of the same product, so the SAME
    // write that adds the customer tag removes the prospect tag — the warm→hot rule. Unconditional
    // on `tag_applied`: a re-delivered purchase of a NEW product on an already-customer card must
    // still clear that product's prospect marker.
    let prospect_tag =
        crate::security::tag_name::normalize_or_validation(&format!("{product} Prospect"))?;
    let unprospected = sqlx::query(
        "DELETE FROM tag_assignments ta USING tags t \
          WHERE ta.tag_id = t.id AND ta.tenant_id = $1 AND t.tenant_id = $1 \
            AND ta.entity_type = 'contact' AND ta.entity_id = $2 \
            AND lower(t.name) = lower($3)",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(&prospect_tag)
    .execute(db)
    .await?;
    if unprospected.rows_affected() > 0 {
        crate::lists::evaluator::refresh_dynamic_lists(db, tenant_id).await;
    }

    // ── AND THE CARD LEAVES THE GENERAL PROSPECT LIST (kanban t_63ea8a37) ──────────────────────
    // `All Prospects` is the rule "tag Prospect", and it means what it says: a buyer is no longer a
    // prospect of this business. The console/MCP capture door now tags every new lead on that list,
    // so the purchase is where the card leaves it — in the same write, not on a later sweep. A card
    // that was never a prospect is unaffected (zero rows).
    let left_prospects = sqlx::query(
        "DELETE FROM tag_assignments ta USING tags t \
          WHERE ta.tag_id = t.id AND ta.tenant_id = $1 AND t.tenant_id = $1 \
            AND ta.entity_type = 'contact' AND ta.entity_id = $2 \
            AND lower(t.name) = 'prospect'",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .execute(db)
    .await?;
    if left_prospects.rows_affected() > 0 {
        crate::lists::evaluator::refresh_dynamic_lists(db, tenant_id).await;
    }

    // ── WHERE THE BUYER CAME FROM (kanban t_7da77ddf) ─────────────────────────────────────────
    // Only a card THIS purchase created is attributed to the sale (`Source: Purchase`). A card that
    // already existed keeps its first touch: a purchase must not rewrite "came from Facebook" and
    // must not add a second channel tag for somebody the CRM already knew.
    if created_new {
        crate::contacts::source::record(db, tenant_id, contact_id, "Purchase").await?;
    }

    // 8 ── ONE audit line naming the redirect: which app sold, which product, which tag, which
    // payment. This is the question the card says nothing could answer.
    crate::audit::logger::log_event(
        db,
        tenant_id,
        None,
        "contact.purchase_sync",
        "contact",
        Some(contact_id),
        Some(json!({
            "redirect": format!("{source_app} → CoreSwift CRM"),
            "source_app": source_app,
            "product": product,
            "tag": tag,
            "tag_applied": tag_applied,
            "purchase_id": purchase_id,
            "created_new": created_new,
            "event": req.event.as_deref().unwrap_or(""),
            "occurred_at": purchased_at,
        })),
        None,
    )
    .await;

    // 9 ── The delivery is countable beside the business row (the `/inbound/v3` shape), so an
    // operator can see how many purchase events arrived without reading the audit log.
    let _ = sqlx::query(
        "INSERT INTO inbound_webhook_events
             (tenant_id, source_app, event_type, event_payload, status, processed_at)
         VALUES ($1, $2, 'purchase', $3, 'processed', NOW())",
    )
    .bind(tenant_id)
    .bind(&source_app)
    .bind(json!({
        "product": product,
        "purchase_id": purchase_id,
        "created_new": created_new,
        "tag_applied": tag_applied,
    }))
    .execute(db)
    .await;

    Ok(PurchaseSync {
        contact_id,
        created_new,
        duplicate: false,
        tag,
        tag_applied,
    })
}

/// CoreSwift's OWN plan purchase — the first caller, so the wiring is not "an endpoint nobody uses".
///
/// A verified plan payment (`payment_processors::fulfil::after_verified`, PLAN arm) seats the plan and
/// then calls this: the buyer's own card in their workspace gains `CoreSwift Customer`. Called AFTER
/// the plan commits, and best-effort by the caller: a CRM card must never unseat a paid plan.
pub async fn record_plan_purchase(
    state: &AppState,
    buyer_tenant: Uuid,
    plan_id: Uuid,
    session_id: Uuid,
) -> Result<PurchaseSync, AppError> {
    let db = &state.db;
    let plan_name: Option<String> = sqlx::query_scalar("SELECT name FROM plans WHERE id = $1")
        .bind(plan_id)
        .fetch_optional(db)
        .await?;
    let Some(plan_name) = plan_name else {
        return Err(AppError::NotFound(format!(
            "product: plan {plan_id} not found"
        )));
    };
    // The buyer of a workspace's plan is the workspace's owner (falling back to its first active
    // user), never a name invented here.
    let owner: Option<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT email, COALESCE(NULLIF(first_name, ''), name), COALESCE(last_name, ''),
                company
           FROM users
          WHERE tenant_id = $1 AND is_active = true
          ORDER BY (role::text IN ('owner','account_owner','company_admin','admin')) DESC,
                   created_at ASC
          LIMIT 1",
    )
    .bind(buyer_tenant)
    .fetch_optional(db)
    .await?;
    let Some((email, first_name, last_name, company)) = owner else {
        return Err(AppError::NotFound(
            "buyer.email: the workspace has no active user to bill an owner card for".into(),
        ));
    };
    let workspace: Option<String> = sqlx::query_scalar("SELECT name FROM tenants WHERE id = $1")
        .bind(buyer_tenant)
        .fetch_optional(db)
        .await?;

    let req = PurchaseRequest {
        source_app: "coreswift".to_string(),
        tenant_id: buyer_tenant.to_string(),
        product: "CoreSwift".to_string(),
        event: Some("purchase.completed".to_string()),
        purchase_id: session_id.to_string(),
        buyer: PurchaseBuyer {
            email: Some(email),
            first_name: Some(first_name),
            last_name: Some(last_name),
            name: None,
            phone: None,
            company: company.or(workspace),
        },
        metadata: Some(json!({ "plan": plan_name })),
        occurred_at: Some(chrono::Utc::now().to_rfc3339()),
    };
    sync_purchase(db, buyer_tenant, &req).await
}

/// Constant-time byte equality — no early return on the first differing byte.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Get-or-create a contact under the partial unique index, absorbing the concurrent-insert race.
async fn create_contact(
    db: &PgPool,
    tenant_id: Uuid,
    email: &str,
    first_name: &str,
    last_name: &str,
    company: &str,
    phone: Option<&str>,
) -> Result<(Uuid, bool), AppError> {
    for _ in 0..2 {
        let candidate = Uuid::new_v4();
        let inserted = sqlx::query(
            r#"INSERT INTO contacts
                   (id, tenant_id, first_name, last_name, email, phone, company, source,
                    metadata, created_at, updated_at)
               VALUES ($1, $2, $3, $4, $5, $6, $7, NULL, '{}'::jsonb, NOW(), NOW())
               ON CONFLICT (tenant_id, email) WHERE email IS NOT NULL DO NOTHING"#,
        )
        .bind(candidate)
        .bind(tenant_id)
        .bind(first_name)
        .bind(last_name)
        .bind(email)
        .bind(phone)
        .bind(company)
        .execute(db)
        .await?;
        if inserted.rows_affected() == 1 {
            return Ok((candidate, true));
        }

        // Lost the race: read the winner by the exact key the unique index enforces.
        let winner: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM contacts WHERE tenant_id = $1 AND email = $2 LIMIT 1")
                .bind(tenant_id)
                .bind(email)
                .fetch_optional(db)
                .await?;
        if let Some((id,)) = winner {
            return Ok((id, false));
        }
    }
    Err(AppError::Internal(format!(
        "purchase_sync: no contacts row for tenant {tenant_id} after 2 insert attempts"
    )))
}

/// Get-or-create a tag by name, absorbing the concurrent-insert race on `idx_tags_name_tenant`.
async fn get_or_create_tag(db: &PgPool, tenant_id: Uuid, name: &str) -> Result<Uuid, AppError> {
    let normalized = crate::security::tag_name::normalize_or_validation(name)?;
    let name = normalized.as_str();

    let existing: Option<(Uuid,)> =
        sqlx::query_as("SELECT id FROM tags WHERE tenant_id = $1 AND name = $2")
            .bind(tenant_id)
            .bind(name)
            .fetch_optional(db)
            .await?;
    if let Some((id,)) = existing {
        return Ok(id);
    }

    for _ in 0..2 {
        let id = Uuid::new_v4();
        let inserted = sqlx::query(
            "INSERT INTO tags (id, tenant_id, name, color, is_active)
             VALUES ($1, $2, $3, '#6366F1', true)
             ON CONFLICT (tenant_id, name) DO NOTHING",
        )
        .bind(id)
        .bind(tenant_id)
        .bind(name)
        .execute(db)
        .await?;
        if inserted.rows_affected() == 1 {
            return Ok(id);
        }
        let winner: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM tags WHERE tenant_id = $1 AND name = $2 LIMIT 1")
                .bind(tenant_id)
                .bind(name)
                .fetch_optional(db)
                .await?;
        if let Some((id,)) = winner {
            return Ok(id);
        }
    }
    Err(AppError::Internal(format!(
        "purchase_sync: no tags row for tenant {tenant_id} name '{name}' after 2 attempts"
    )))
}

fn email_local_part(email: &str) -> String {
    email.split('@').next().unwrap_or(email).to_string()
}

/// Split a display name; the contacts columns are NOT NULL, so a single word gets a last name.
fn split_name(full_name: &str) -> (String, String) {
    let trimmed = full_name.trim();
    if trimmed.is_empty() {
        return ("Unknown".to_string(), String::new());
    }
    match trimmed.find(' ') {
        Some(space) => {
            let first = trimmed[..space].trim().to_string();
            let last = trimmed[space + 1..].trim().to_string();
            (
                if first.is_empty() {
                    "Unknown".to_string()
                } else {
                    first
                },
                last,
            )
        }
        None => (trimmed.to_string(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_product_name_becomes_the_tag_name() {
        assert_eq!(
            crate::security::tag_name::normalize_or_validation(&format!(
                "{} Customer",
                "FunnelSwift"
            ))
            .unwrap(),
            "FunnelSwift Customer"
        );
        // The handler refuses a blank product BEFORE this call (the tenant arm answers 404 first,
        // which is why the empty-product refusal is proven by the live acceptance probe, not here).
        // What this pins is the shape: the vocabulary is `<Product> Customer`, trimmed.
        assert_eq!(
            crate::security::tag_name::normalize_or_validation("  CoreSwift Customer ").unwrap(),
            "CoreSwift Customer"
        );
    }

    #[test]
    fn a_single_name_still_fills_both_not_null_columns() {
        let (first, last) = split_name("Cher");
        assert_eq!(first, "Cher");
        assert_eq!(last, "");
        let (first, last) = split_name("Dana Buyer");
        assert_eq!(first, "Dana");
        assert_eq!(last, "Buyer");
        // The contacts columns are NOT NULL, so an empty identity never yields an empty first name.
        let (first, _) = split_name("   ");
        assert_eq!(first, "Unknown");
    }

    #[test]
    fn the_shared_key_comparison_is_exact() {
        assert!(ct_eq(b"s3cret", b"s3cret"));
        assert!(!ct_eq(b"s3cret", b"s3cre"));
        assert!(!ct_eq(b"", b"s3cret"));
    }
}
