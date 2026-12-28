//! PURCHASE → CRM: the door a selling app posts to the moment money moved.
//!
//! `POST /api/v1/webhooks/purchase` (kanban t_2e9c4d0e, David's design via Muse seq 3057).
//!
//! The card's ask, exactly: purchase webhook → match the contact by email WITHIN the tenant →
//! create if absent, update if present → attach the product's tag → one audit line naming the
//! source redirect. No duplicate contact on a repeat purchase; a second product adds a second tag
//! to the same card.
//!
//! WHICH tag: [`purchase_tag`] — the approved directory family name verbatim (`ZaarHub - <family>`)
//! when the sale names one, nothing at all for a seller-SKU sale with no approved label (the
//! seller's tag sync owns that vocabulary), and the legacy `<Product> Customer` for everything
//! else (kanban t_ae4495b2, David's approved SKU→tag map, bus seq 10217).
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
    /// The product as the customer sees it. Optional on a subscription-closing event (there is no
    /// purchase and no tag to name). What it does to the tag is [`purchase_tag`]: an approved
    /// directory family label (`ZaarHub - …`) is stamped verbatim, a seller-SKU purchase with any
    /// other label stamps no tag, and everything else keeps the `<Product> Customer` vocabulary.
    #[serde(default)]
    pub product: Option<String>,
    /// The approved tag name to stamp, when the seller names it outright (a directory family tag
    /// from the SKU→tag map). Absent → the tag is derived from `product` (see [`purchase_tag`]).
    #[serde(default)]
    pub tag: Option<String>,
    /// Optional provider vocabulary (`purchase.completed`).
    #[serde(default)]
    pub event: Option<String>,
    /// The processor's own id for this payment. The idempotency key.
    pub purchase_id: String,
    #[serde(default)]
    pub buyer: PurchaseBuyer,
    #[serde(default)]
    pub metadata: Option<Value>,
    #[serde(default)]
    pub occurred_at: Option<String>,
    /// The seller's own product code (a directory SKU). Presence — or a mapping for
    /// (source_app, sku-or-product) — is what turns a delivery into a `purchases` ledger row.
    #[serde(default)]
    pub sku: Option<String>,
    /// one_off|monthly|quarterly|yearly. Validated; a wrong value answers 400 naming the set.
    #[serde(default)]
    pub interval: Option<String>,
    /// The paid amount in cents (>= 0). Absent → the mapped product's price (or 0 when unmapped).
    #[serde(default)]
    pub amount_cents: Option<i64>,
    /// The seller's own stable id for a recurring subscription (kanban t_64f09d1f). Present on
    /// EVERY cycle of that subscription: the first cycle creates the `subscriptions` row, each
    /// later cycle (a renewal) advances its period and links its own purchase row, and a closing
    /// event (`event: subscription.cancelled | subscription.ended | subscription.downgraded |
    /// subscription.upgraded`) ends it.
    #[serde(default)]
    pub subscription_id: Option<String>,
    /// On a cycle that replaces an older subscription (an upgrade): the seller's id of the one
    /// being replaced. It is closed in the same delivery, so a contact never reads two active
    /// plans from one upgrade.
    #[serde(default)]
    pub replaces_subscription_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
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
    /// True when THIS delivery wrote a `purchases` ledger row (a replay's idempotent no-op is false).
    pub purchase_recorded: bool,
    /// The `purchases.id` this delivery inserted, when it did.
    pub ledger_purchase_id: Option<Uuid>,
    /// True when the ledger row was resolved through an admin-edited product mapping.
    pub product_mapped: bool,
    /// The `subscriptions.id` this delivery recorded a cycle on (migration 324), when it did.
    pub subscription_id: Option<Uuid>,
    /// True when THIS delivery created or advanced a subscription row.
    pub subscription_recorded: bool,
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
            "purchase_recorded": self.purchase_recorded,
            "ledger_purchase_id": self.ledger_purchase_id.map(|id| id.to_string()),
            "product_mapped": self.product_mapped,
            "subscription_id": self.subscription_id.map(|id| id.to_string()),
            "subscription_recorded": self.subscription_recorded,
        })
    }
}

/// The approved directory family-tag prefix (David's SKU→tag map, bus seq 10217): every family
/// tag the directory sells is named `ZaarHub - <family>` — duration folded into the one family
/// name, and the city sponsor tag is `<XX> - Sponsor` (stamped by the seller's tag sync, not here).
pub const FAMILY_TAG_PREFIX: &str = "ZaarHub - ";

/// What a purchase does to the card's tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PurchaseTag {
    /// Stamp this exact name (an approved family tag from the map): NO ` Customer` suffix, and no
    /// `<…> Prospect` counterpart exists to clear.
    Verbatim(String),
    /// The legacy `<Product> Customer` vocabulary (CoreSwift's own plans, FunnelSwift, …): the tag
    /// plus the warm→hot rule that removes `<Product> Prospect`.
    Customer { product: String, tag: String },
    /// No tag at all: the sale named a seller SKU but no approved family label, so the seller's own
    /// tag sync owns the vocabulary — a purchase must never mint a second naming scheme.
    None,
}

impl PurchaseTag {
    /// The tag name this delivery stamps, or `""` when it stamps none (the response and the audit
    /// line print it).
    pub fn name(&self) -> &str {
        match self {
            PurchaseTag::Verbatim(n) => n,
            PurchaseTag::Customer { tag, .. } => tag,
            PurchaseTag::None => "",
        }
    }
}

/// The ONE place a purchase decides its tag name (kanban t_ae4495b2, David's approved map).
///
///   1. `tag` in the payload — the seller names an approved tag outright; stamped verbatim.
///   2. else a `product` that reads as an approved directory family label (`ZaarHub - …`) — stamped
///      VERBATIM: one family tag per sale, never `<family> Customer` beside it.
///   3. else a seller-catalogue sale (`sku` present) whose label is not a family label — e.g. the
///      directory checkout pushing its bare plan name — stamps NO tag: the seller's tag sync owns
///      that vocabulary, and inventing one here is how a second naming scheme starts.
///   4. else — the legacy `<Product> Customer` vocabulary, unchanged for CoreSwift's own plans and
///      the sibling apps that already publish a `<Product> Customer` list.
pub fn purchase_tag(req: &PurchaseRequest, product: &str) -> Result<PurchaseTag, AppError> {
    if let Some(explicit) = req.tag.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        return Ok(PurchaseTag::Verbatim(
            crate::security::tag_name::normalize_or_validation(explicit)?,
        ));
    }
    if product.starts_with(FAMILY_TAG_PREFIX) {
        return Ok(PurchaseTag::Verbatim(
            crate::security::tag_name::normalize_or_validation(product)?,
        ));
    }
    if req
        .sku
        .as_deref()
        .map(str::trim)
        .is_some_and(|v| !v.is_empty())
    {
        return Ok(PurchaseTag::None);
    }
    Ok(PurchaseTag::Customer {
        product: product.to_string(),
        tag: crate::security::tag_name::normalize_or_validation(&format!("{product} Customer"))?,
    })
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

    // ── A SUBSCRIPTION THAT ENDS IS NOT A PURCHASE (kanban t_64f09d1f) ────────────────────────
    // `subscription.cancelled` / `subscription.downgraded` / `subscription.upgraded` /
    // `subscription.ended` closes the subscription the seller names in `subscription_id` and flips
    // its paid cycles to `cancelled`. No purchase row, no tag, no contact created — a cancellation
    // for somebody who was never a contact must not mint one.
    if let Some(reason) = closing_event_reason(req.event.as_deref()) {
        let out = close_subscription_on_event(&s.db, tenant_id, &req, reason).await?;
        return Ok((StatusCode::OK, Json(out)));
    }

    let outcome = sync_purchase(&s.db, tenant_id, &req).await?;
    // A PURCHASE BY A REFERRED PERSON EARNS THE REFERRER'S ONE REWARD (kanban t_7b2f3629). A
    // replayed delivery (`duplicate`) earns nothing; the reward writer is idempotent anyway.
    if !outcome.duplicate {
        let evidence = format!("purchase:{}", req.purchase_id);
        if let Err(e) = crate::referrals::service::on_event(
            &s.db,
            tenant_id,
            outcome.contact_id,
            "buys",
            &evidence,
        )
        .await
        {
            tracing::warn!(purchase = %req.purchase_id, error = %e,
                "the referral reward for this purchase could not be written");
        }
    }
    tracing::info!(
        tenant = %tenant_id,
        contact = %outcome.contact_id,
        source_app = %req.source_app,
        product = %req.product.as_deref().unwrap_or(""),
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
    let product = req.product.as_deref().unwrap_or("").trim().to_string();
    if product.is_empty() {
        return Err(AppError::BadRequest(
            "product: is required — it names the product the sale is for".into(),
        ));
    }
    let tag_rule = purchase_tag(req, &product)?;
    let tag = tag_rule.name().to_string();

    let purchase_id = req.purchase_id.trim().to_string();
    if purchase_id.is_empty() {
        return Err(AppError::BadRequest(
            "purchase_id: is required — it is what makes a provider retry a no-op".into(),
        ));
    }
    let source_app_raw = req.source_app.trim().to_string();
    let source_app = {
        let s = source_app_raw.to_lowercase();
        if s.is_empty() {
            "unknown".to_string()
        } else {
            s
        }
    };

    // The directory ledger fields (migration 323), validated up front so a bad value is a 400
    // BEFORE any contact is touched.
    let request_interval = match req
        .interval
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(v) => {
            let lower = v.to_ascii_lowercase();
            if !["one_off", "monthly", "quarterly", "yearly"].contains(&lower.as_str()) {
                return Err(AppError::BadRequest(format!(
                    "interval: must be one of one_off, monthly, quarterly, yearly — got '{v}'"
                )));
            }
            Some(lower)
        }
        None => None,
    };
    if let Some(amount) = req.amount_cents {
        if amount < 0 {
            return Err(AppError::BadRequest(
                "amount_cents: cannot be negative".into(),
            ));
        }
    }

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
        // no contact change, no tag, no audit line. The ledger write below is itself idempotent and
        // runs on BOTH arms, so a replay cannot double-count and a first delivery whose ledger write
        // raced is covered.
        let ledger = write_directory_purchase(
            db,
            tenant_id,
            contact_id,
            &source_app_raw,
            req,
            &purchase_id,
            request_interval.as_deref(),
        )
        .await;
        return Ok(PurchaseSync {
            contact_id,
            created_new,
            duplicate: true,
            tag,
            tag_applied: false,
            purchase_recorded: ledger.recorded,
            ledger_purchase_id: ledger.ledger_purchase_id,
            product_mapped: ledger.product_mapped,
            subscription_id: ledger.subscription_id,
            subscription_recorded: ledger.subscription_recorded,
        });
    }

    // 6.5 ── THE DIRECTORY LEDGER WRITE (migration 323). Idempotent on the partial unique index
    // (tenant_id, source, external_ref); best-effort so a ledger failure cannot unseat the contact
    // sync that already succeeded.
    let ledger = write_directory_purchase(
        db,
        tenant_id,
        contact_id,
        &source_app_raw,
        req,
        &purchase_id,
        request_interval.as_deref(),
    )
    .await;

    // 7 ── The tag (approved map, kanban t_ae4495b2). ONE family tag per sale: the family name is
    // stamped verbatim (get-or-create by NAME per workspace, so a first sale in a new workspace
    // still lands), the legacy `<Product> Customer` keeps its own name, and a seller-SKU sale that
    // named no approved label stamps nothing at all.
    let mut tag_applied = false;
    if !tag.is_empty() {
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
        tag_applied = assigned.rows_affected() == 1;
        if tag_applied {
            // Only a REAL new assignment fans out: a repeat purchase must not re-run the
            // customer's TagAdded automations (the fleet rule, kanban t_56dddec2).
            crate::automation::engine::fire_tag_trigger(
                db, tenant_id, "contact", contact_id, tag_id, "TagAdded",
            )
            .await;
            // A dynamic list whose rule is this very tag gains the member now, not when somebody
            // presses Evaluate (`tags::apply_by_name` does the same for the booking path).
            crate::lists::evaluator::refresh_dynamic_lists(db, tenant_id).await;
        }
    }

    // ── A BUYER STOPS BEING A PROSPECT OF WHAT THEY BOUGHT (kanban t_7da77ddf) ─────────────────
    // '<Product> Prospect' and '<Product> Customer' are two lists of the same product, so the SAME
    // write that adds the customer tag removes the prospect tag — the warm→hot rule. Only the
    // legacy `<Product> Customer` vocabulary has that pair: an approved family tag has no
    // `<family> Prospect` counterpart, so the family-tag sale must not look one up.
    // Unconditional on `tag_applied`: a re-delivered purchase of a NEW product on an
    // already-customer card must still clear that product's prospect marker.
    if matches!(tag_rule, PurchaseTag::Customer { .. }) {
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
        purchase_recorded: ledger.recorded,
        ledger_purchase_id: ledger.ledger_purchase_id,
        product_mapped: ledger.product_mapped,
        subscription_id: ledger.subscription_id,
        subscription_recorded: ledger.subscription_recorded,
    })
}

/// The outcome of the directory-ledger write (migration 323), `Copy` so both the duplicate and the
/// processed arm of `sync_purchase` can report it without moving fields out of the shared value.
#[derive(Debug, Clone, Copy)]
struct LedgerWrite {
    recorded: bool,
    ledger_purchase_id: Option<Uuid>,
    product_mapped: bool,
    subscription_id: Option<Uuid>,
    subscription_recorded: bool,
}

/// Write ONE `purchases` ledger row for a directory delivery, resolved through the admin-edited
/// product mapping when one exists. Idempotent on the partial unique index
/// `(tenant_id, source, external_ref) WHERE external_ref IS NOT NULL` — a provider retry is a no-op.
///
/// BEST-EFFORT: a failure here must never turn the contact sync (which already succeeded) into a
/// 500, so every error is logged and reported back as `recorded: false`.
async fn write_directory_purchase(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    source_app_raw: &str,
    req: &PurchaseRequest,
    purchase_id: &str,
    request_interval: Option<&str>,
) -> LedgerWrite {
    match write_directory_purchase_inner(
        db,
        tenant_id,
        contact_id,
        source_app_raw,
        req,
        purchase_id,
        request_interval,
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(e) => {
            tracing::error!(
                error = %e,
                tenant = %tenant_id,
                contact = %contact_id,
                purchase_id = %purchase_id,
                "directory purchase ledger write failed; contact sync still succeeded"
            );
            LedgerWrite {
                recorded: false,
                ledger_purchase_id: None,
                product_mapped: false,
                subscription_id: None,
                subscription_recorded: false,
            }
        }
    }
}

async fn write_directory_purchase_inner(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    source_app_raw: &str,
    req: &PurchaseRequest,
    purchase_id: &str,
    request_interval: Option<&str>,
) -> Result<LedgerWrite, AppError> {
    // The lookup key: the SKU when present, else the seller's product label.
    let sku = req.sku.as_deref().map(str::trim).filter(|v| !v.is_empty());
    let key = sku
        .map(str::to_string)
        .unwrap_or_else(|| req.product.as_deref().unwrap_or("").trim().to_string());

    // Mapping lookup, tenant-scoped, joined to the SAME tenant's product.
    //
    // Interval-aware (migration 328): a seller SKU that is sold at two prices — the directory's plan
    // slugs `zaarhub-featured` / `zaarhub-premium`, each Monthly AND Yearly — carries ONE mapping
    // row per interval, and a row whose `interval` is NULL answers for any interval. The preferred
    // row is therefore the one whose interval equals THIS request's interval (a yearly sale links
    // the yearly product, a monthly sale the monthly one); the NULL row is the fallback. The app
    // name is compared with separators stripped, the same expression the unique index uses, so
    // `multi-directory` (typed in the console) and `multidirectory` (what the wire carries) are one
    // seller app. An unmapped SKU still records a ledger row with product_id NULL (unchanged).
    let lookup_interval = request_interval.unwrap_or("one_off");
    let mapping: Option<(Uuid, String, String, i64, String)> = sqlx::query_as(
        "SELECT pm.product_id, p.name, p.interval, p.price_cents, p.currency
           FROM product_mappings pm
           JOIN products p ON p.id = pm.product_id AND p.tenant_id = pm.tenant_id
          WHERE pm.tenant_id = $1
            AND regexp_replace(lower(pm.source_app), '[^a-z0-9]', '', 'g')
                = regexp_replace(lower($2::text), '[^a-z0-9]', '', 'g')
            AND lower(pm.source_sku) = lower($3)
            AND (pm.interval IS NULL OR lower(pm.interval) = lower($4::text))
          ORDER BY (pm.interval IS NULL) ASC, pm.updated_at DESC
          LIMIT 1",
    )
    .bind(tenant_id)
    .bind(source_app_raw)
    .bind(&key)
    .bind(lookup_interval)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;

    // No SKU and no mapping = a caller that predates the ledger (tag-only sync); write nothing.
    if sku.is_none() && mapping.is_none() {
        return Ok(LedgerWrite {
            recorded: false,
            ledger_purchase_id: None,
            product_mapped: false,
            subscription_id: None,
            subscription_recorded: false,
        });
    }

    let product_mapped = mapping.is_some();
    let (product_id, product_name, interval, amount_cents, currency) = match &mapping {
        Some((pid, pname, pinterval, pprice, pcurrency)) => (
            Some(*pid),
            pname.clone(),
            request_interval
                .map(str::to_string)
                .unwrap_or_else(|| pinterval.clone()),
            req.amount_cents.unwrap_or(*pprice),
            pcurrency.clone(),
        ),
        None => (
            None,
            req.product.as_deref().unwrap_or("").trim().to_string(),
            request_interval
                .map(str::to_string)
                .unwrap_or_else(|| "one_off".to_string()),
            req.amount_cents.unwrap_or(0),
            "USD".to_string(),
        ),
    };

    let source = match source_app_raw.to_ascii_lowercase().as_str() {
        "directory" | "multi-directory" | "multidirectory" | "zaarhub" => "directory",
        _ => "integration",
    };

    let paid_at = req
        .occurred_at
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|s| {
            chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|d| d.with_timezone(&chrono::Utc))
        });

    let cycle_at = paid_at.unwrap_or_else(chrono::Utc::now);
    let months = interval_months(&interval);
    let period_start: Option<chrono::DateTime<chrono::Utc>> =
        if months > 0 { Some(cycle_at) } else { None };
    let period_end: Option<chrono::DateTime<chrono::Utc>> = if months > 0 {
        Some(
            cycle_at
                .checked_add_months(chrono::Months::new(months))
                .unwrap_or(cycle_at),
        )
    } else {
        None
    };

    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO purchases
            (tenant_id, contact_id, product_id, product_name, amount_cents, currency, status,
             interval, source, source_app, sku, external_ref, paid_at, period_start, period_end)
         VALUES ($1,$2,$3,$4,$5,$6,'paid',$7,$8,$9,$10,$11,$12,$13,$14)
         ON CONFLICT (tenant_id, source, external_ref) WHERE external_ref IS NOT NULL DO NOTHING
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(product_id)
    .bind(&product_name)
    .bind(amount_cents)
    .bind(&currency)
    .bind(&interval)
    .bind(source)
    .bind(source_app_raw)
    .bind(req.sku.as_deref())
    .bind(purchase_id)
    .bind(cycle_at)
    .bind(period_start)
    .bind(period_end)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;

    // ── THE SUBSCRIPTION THIS CYCLE BELONGS TO (migration 324, kanban t_64f09d1f) ──────────────
    // Only a cycle that was really inserted advances the subscription, so a replayed purchase_id
    // can never move the period or re-open a subscription.
    let mut subscription_id: Option<Uuid> = None;
    let mut subscription_recorded = false;
    if let Some(pid) = inserted {
        let sub_ref = req
            .subscription_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty());
        if let (Some(sub_ref), Some(period_end_dt)) = (sub_ref, period_end) {
            let row: Option<(Uuid,)> = sqlx::query_as(
                "INSERT INTO subscriptions
                    (tenant_id, contact_id, product_id, product_name, sku, source_app, external_ref,
                     interval, amount_cents, currency, status, started_at, last_cycle_at,
                     current_period_start, current_period_end)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,'active',$11,$11,$11,$12)
                 ON CONFLICT (tenant_id, lower(source_app), lower(external_ref)) DO UPDATE SET
                    contact_id = EXCLUDED.contact_id,
                    product_id = EXCLUDED.product_id,
                    product_name = EXCLUDED.product_name,
                    sku = EXCLUDED.sku,
                    interval = EXCLUDED.interval,
                    amount_cents = EXCLUDED.amount_cents,
                    currency = EXCLUDED.currency,
                    status = 'active',
                    end_reason = NULL,
                    ended_at = NULL,
                    started_at = LEAST(subscriptions.started_at, EXCLUDED.started_at),
                    last_cycle_at = GREATEST(subscriptions.last_cycle_at, EXCLUDED.last_cycle_at),
                    current_period_start = CASE
                        WHEN EXCLUDED.current_period_end >= subscriptions.current_period_end
                        THEN EXCLUDED.current_period_start
                        ELSE subscriptions.current_period_start END,
                    current_period_end = CASE
                        WHEN EXCLUDED.current_period_end >= subscriptions.current_period_end
                        THEN EXCLUDED.current_period_end
                        ELSE subscriptions.current_period_end END,
                    updated_at = now()
                 RETURNING id",
            )
            .bind(tenant_id)
            .bind(contact_id)
            .bind(product_id)
            .bind(&product_name)
            .bind(req.sku.as_deref())
            .bind(source_app_raw)
            .bind(sub_ref)
            .bind(&interval)
            .bind(amount_cents)
            .bind(&currency)
            .bind(cycle_at)
            .bind(period_end_dt)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;

            if let Some((sid,)) = row {
                subscription_id = Some(sid);
                subscription_recorded = true;
                sqlx::query(
                    "UPDATE purchases SET subscription_id = $1, period_start = $2, period_end = $3
                      WHERE id = $4 AND tenant_id = $5",
                )
                .bind(sid)
                .bind(cycle_at)
                .bind(period_end_dt)
                .bind(pid)
                .bind(tenant_id)
                .execute(db)
                .await
                .map_err(AppError::Database)?;
                // A renewal on a cancelled subscription re-activates it: its history rows come
                // back to 'paid' so the subscription reads active again.
                sqlx::query(
                    "UPDATE purchases SET status = 'paid', updated_at = now()
                      WHERE tenant_id = $1 AND subscription_id = $2 AND status = 'cancelled'",
                )
                .bind(tenant_id)
                .bind(sid)
                .execute(db)
                .await
                .map_err(AppError::Database)?;
            }
        }

        // An upgrade/downgrade sent as a new subscription that REPLACES an older one: the older
        // subscription is closed in the same delivery, so the contact never reads two active plans.
        let prev_ref = req
            .replaces_subscription_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty());
        if let Some(prev) = prev_ref {
            if Some(prev)
                != req
                    .subscription_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
            {
                let closed: Option<(Uuid,)> = sqlx::query_as(
                    "UPDATE subscriptions
                        SET status = 'cancelled', ended_at = COALESCE(ended_at, $4),
                            end_reason = COALESCE(end_reason, 'replaced'), updated_at = now()
                      WHERE tenant_id = $1 AND lower(source_app) = lower($2)
                        AND lower(external_ref) = lower($3) AND status = 'active'
                      RETURNING id",
                )
                .bind(tenant_id)
                .bind(source_app_raw)
                .bind(prev)
                .bind(cycle_at)
                .fetch_optional(db)
                .await
                .map_err(AppError::Database)?;
                if let Some((old_id,)) = closed {
                    sqlx::query(
                        "UPDATE purchases SET status = 'cancelled', updated_at = now()
                          WHERE tenant_id = $1 AND subscription_id = $2 AND status = 'paid'",
                    )
                    .bind(tenant_id)
                    .bind(old_id)
                    .execute(db)
                    .await
                    .map_err(AppError::Database)?;
                }
            }
        }
    }

    Ok(LedgerWrite {
        recorded: inserted.is_some(),
        ledger_purchase_id: inserted,
        product_mapped,
        subscription_id,
        subscription_recorded,
    })
}

/// The lifecycle events that CLOSE a subscription (kanban t_64f09d1f). Each answers the
/// `end_reason` stored on the subscription row. Every other event — and no event — is a paid cycle.
fn closing_event_reason(event: Option<&str>) -> Option<&'static str> {
    match event.map(|e| e.trim().to_ascii_lowercase()).as_deref() {
        Some("subscription.cancelled") | Some("subscription.canceled") => Some("cancelled"),
        Some("subscription.ended") => Some("ended"),
        Some("subscription.downgraded") => Some("downgraded"),
        Some("subscription.upgraded") => Some("upgraded"),
        _ => None,
    }
}

/// Months a billed cycle covers: 0 for a one-off (no subscription), 1/3/12 for monthly/quarterly/yearly.
fn interval_months(interval: &str) -> u32 {
    match interval {
        "monthly" => 1,
        "quarterly" => 3,
        "yearly" => 12,
        _ => 0,
    }
}

/// `subscription.cancelled` / `subscription.downgraded` / `subscription.upgraded` /
/// `subscription.ended` — close the subscription named in `subscription_id` and flip its paid
/// cycles to `cancelled` (churn readable). There is NO purchase row, NO tag and NO contact created
/// here: a cancellation for a stranger must not mint a card. Idempotent — a replayed close finds
/// the subscription already cancelled and answers `duplicate`.
async fn close_subscription_on_event(
    db: &PgPool,
    tenant_id: Uuid,
    req: &PurchaseRequest,
    reason: &str,
) -> Result<Value, AppError> {
    let sub_ref = req
        .subscription_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let Some(sub_ref) = sub_ref else {
        return Err(AppError::BadRequest(
            "subscription_id: is required on a subscription event — it names the subscription to close"
                .into(),
        ));
    };
    let source_app_raw = req.source_app.trim().to_string();
    let ended_at = req
        .occurred_at
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|s| {
            chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|d| d.with_timezone(&chrono::Utc))
        })
        .unwrap_or_else(chrono::Utc::now);

    let existing: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, contact_id FROM subscriptions
          WHERE tenant_id = $1 AND lower(source_app) = lower($2) AND lower(external_ref) = lower($3)",
    )
    .bind(tenant_id)
    .bind(&source_app_raw)
    .bind(sub_ref)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some((sub_id, contact_id)) = existing else {
        tracing::warn!(
            tenant = %tenant_id,
            subscription = %sub_ref,
            "subscription closing event names a subscription this workspace never recorded — ignored"
        );
        return Ok(json!({
            "status": "ignored",
            "reason": format!("no subscription '{sub_ref}' for source_app '{source_app_raw}' on this workspace"),
            "subscription_id": sub_ref,
        }));
    };

    let closed: Option<(Uuid,)> = sqlx::query_as(
        "UPDATE subscriptions
            SET status = 'cancelled', ended_at = COALESCE(ended_at, $3),
                end_reason = COALESCE(end_reason, $4), updated_at = now()
          WHERE id = $1 AND tenant_id = $2 AND status = 'active'
          RETURNING id",
    )
    .bind(sub_id)
    .bind(tenant_id)
    .bind(ended_at)
    .bind(reason)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;

    let flipped = sqlx::query(
        "UPDATE purchases SET status = 'cancelled', updated_at = now()
          WHERE tenant_id = $1 AND subscription_id = $2 AND status = 'paid'",
    )
    .bind(tenant_id)
    .bind(sub_id)
    .execute(db)
    .await
    .map_err(AppError::Database)?
    .rows_affected();

    let duplicate = closed.is_none() && flipped == 0;
    let _ = crate::audit::logger::log_event(
        db,
        tenant_id,
        None,
        "contact.subscription_end",
        "contact",
        Some(contact_id),
        Some(json!({
            "subscription_id": sub_ref,
            "subscription_row": sub_id.to_string(),
            "source_app": source_app_raw,
            "end_reason": reason,
            "ended_at": ended_at.to_rfc3339(),
            "purchases_cancelled": flipped,
            "duplicate_delivery": duplicate,
            "event": req.event.as_deref().unwrap_or(""),
        })),
        None,
    )
    .await;

    Ok(json!({
        "status": if duplicate { "duplicate" } else { "processed" },
        "duplicate_delivery": duplicate,
        "subscription_id": sub_ref,
        "subscription_row": sub_id.to_string(),
        "contact_id": contact_id.to_string(),
        "tenant_id": tenant_id.to_string(),
        "end_reason": reason,
        "ended_at": ended_at.to_rfc3339(),
        "purchases_cancelled": flipped,
    }))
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
        product: Some("CoreSwift".to_string()),
        tag: None,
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
        sku: None,
        interval: None,
        amount_cents: None,
        subscription_id: None,
        replaces_subscription_id: None,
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

    fn purchase_req(
        product: Option<&str>,
        tag: Option<&str>,
        sku: Option<&str>,
    ) -> PurchaseRequest {
        PurchaseRequest {
            source_app: "multidirectory".to_string(),
            tenant_id: Uuid::nil().to_string(),
            product: product.map(str::to_string),
            tag: tag.map(str::to_string),
            event: None,
            purchase_id: "probe-purchase-1".to_string(),
            buyer: PurchaseBuyer::default(),
            metadata: None,
            occurred_at: None,
            sku: sku.map(str::to_string),
            interval: None,
            amount_cents: None,
            subscription_id: None,
            replaces_subscription_id: None,
        }
    }

    #[test]
    fn an_approved_family_label_is_stamped_verbatim_never_with_customer() {
        // David's approved map (bus seq 10217): ONE family tag per sale. The old
        // `<family> Customer` spelling was a second naming scheme and is retired (t_ae4495b2).
        let r = purchase_req(Some("ZaarHub - Ad Zone"), None, Some("ad_zone"));
        assert_eq!(
            purchase_tag(&r, "ZaarHub - Ad Zone").unwrap(),
            PurchaseTag::Verbatim("ZaarHub - Ad Zone".to_string())
        );
        // The seller names the approved tag outright: it wins over the product label.
        let r = purchase_req(
            Some("Featured"),
            Some("ZaarHub - Featured Listing"),
            Some("zaarhub-featured"),
        );
        assert_eq!(
            purchase_tag(&r, "Featured").unwrap(),
            PurchaseTag::Verbatim("ZaarHub - Featured Listing".to_string())
        );
    }

    #[test]
    fn a_seller_sku_sale_with_no_approved_label_stamps_no_tag() {
        // The directory checkout pushes its bare plan name with a SKU: the seller's own tag sync
        // owns that vocabulary, so a purchase must not mint `Featured Customer` nor `Featured`.
        let r = purchase_req(Some("Featured"), None, Some("zaarhub-featured"));
        assert_eq!(purchase_tag(&r, "Featured").unwrap(), PurchaseTag::None);
        assert_eq!(purchase_tag(&r, "Featured").unwrap().name(), "");
    }

    #[test]
    fn the_legacy_product_customer_vocabulary_is_unchanged_without_a_sku() {
        // CoreSwift's own plan (sku None) and FunnelSwift keep `<Product> Customer`, and with it
        // the `<Product> Prospect` warm→hot rule.
        let r = purchase_req(Some("CoreSwift"), None, None);
        assert_eq!(
            purchase_tag(&r, "CoreSwift").unwrap(),
            PurchaseTag::Customer {
                product: "CoreSwift".to_string(),
                tag: "CoreSwift Customer".to_string()
            }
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
