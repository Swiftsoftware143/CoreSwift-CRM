//! `POST /api/internal/provision` — the AFFILIATE PROVISIONING RECEIVER (kanban t_080ad5a1).
//!
//! The flagship (FunnelSwift) captures a lead against an affiliate and asks this app to give that
//! person a free account, attributed to the affiliate. Contract:
//! `/opt/swift/docs/affiliate-target-side-contract-20261211.md`.
//!
//! Five properties, in the order they matter:
//!
//! 1. **The credential is an HMAC over `timestamp.body`** (`X-Signature: sha256=<hex>`), checked
//!    BEFORE the body is parsed, with a 300 s replay window and a constant-time compare. An app
//!    whose `AFFILIATE_HMAC_SECRET` is unset refuses everything (fail closed) — an empty secret
//!    must never authorise an empty signature.
//! 2. **Idempotency is the database.** The event id is the primary key of
//!    `processed_provisioning_events`; the insert, the account and its token all commit in ONE
//!    transaction, so a retry answers `already_processed` and a failed call leaves nothing behind.
//! 3. **Attribution lives on the (PERSON, PRODUCT) pair** — `affiliate_attributions`, one row per
//!    (normalized email, software slug), never on a user row: one address is one person and an
//!    account has several users (kanban t_18083483). Write-once BY CONSTRUCTION — every writer does
//!    `INSERT … ON CONFLICT (person_email, product) DO NOTHING` and no code path updates
//!    `affiliate_id`, so first touch wins on a product and a LATER affiliate can never overwrite
//!    the first. A different product gets its own row and its own affiliate: an affiliate for app A
//!    takes no credit for app B. `tenants.referred_by_affiliate_id` is a MIRROR of the `coreswift`
//!    row (and the fallback for an account that predates the pair table), never the source.
//! 4. **No password ever travels by mail.** The account is minted through the app's ONE account
//!    writer (`signup::create_account`, the same function the public signup uses) with a random
//!    password nobody is told, `password_undelivered = true`, and a single-use setup token. The
//!    claim mail carries a link to the app's own password page.
//! 5. **A suppressed address mints nothing.** A hard bounce or complaint is a delivery harm, not a
//!    lead, so the address is checked before the account is created.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use uuid::Uuid;

use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// `X-Timestamp` may be this far either way from our clock (contract: 300 s).
const REPLAY_WINDOW_SECS: i64 = 300;

/// A claim link that sits unopened for a week is still a person's own invitation; one that never
/// expires is a permanent password grant on the internet.
const SETUP_TOKEN_TTL_HOURS: i64 = 168;

/// The one event this receiver accepts. Anything else is refused rather than guessed at, so a
/// future flagship event cannot silently mint an account through the free-account path.
const EVENT_FREE_ACCOUNT: &str = "provision.free_account";

/// Length-independent constant-time compare (same shape as `auth::boundary`'s copy).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= (x ^ y) as usize;
    }
    diff == 0
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// `sha256=<hex HMAC-SHA256(secret, timestamp + "." + raw body)>`, compared in constant time.
fn signature_ok(secret: &str, timestamp: &str, body: &[u8], presented: &str) -> bool {
    let presented = presented.trim();
    let presented = presented.strip_prefix("sha256=").unwrap_or(presented);
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(timestamp.as_bytes());
    mac.update(b".");
    mac.update(body);
    let expected = hex::encode(mac.finalize().into_bytes());
    ct_eq(expected.as_bytes(), presented.as_bytes())
}

/// The software CoreSwift sells — the one product whose free account this app mints.
pub const PRODUCT_CORESWIFT: &str = "coreswift";

/// The family's software slugs (the flagship's `affiliate_products.source_app` vocabulary).
/// Attribution is recorded PER product: an affiliate credited for one takes no credit for another.
const FLEET_PRODUCTS: &[&str] = &[
    "adaswift",
    "coreswift",
    "funnelswift",
    "incentiveswift",
    "missedcallrespondr",
    "workflowswift",
];

/// Resolve the software an attribution is FOR: the caller's `target_app`, normalized (trimmed,
/// lowercased). Absent means this app's own product. A slug outside the family's vocabulary is
/// REFUSED rather than stored: a typo must not split one product's attribution into two rows.
fn resolve_product(target_app: Option<&str>) -> Result<String, AppError> {
    let raw = target_app
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let Some(raw) = raw else {
        return Ok(PRODUCT_CORESWIFT.to_string());
    };
    if FLEET_PRODUCTS.contains(&raw.as_str()) {
        Ok(raw)
    } else {
        Err(AppError::Validation(format!(
            "target_app '{raw}' is not a software this fleet sells — attribution is recorded per \
             product, and an unknown product is refused rather than stored against the wrong one"
        )))
    }
}

/// Record the ONE attribution for the (person, product) pair. `true` = this call wrote the row;
/// `false` = a row already existed and NOTHING was changed — first touch wins, the existing
/// affiliate is never overwritten. The unique index on (person_email, product) is the guard and
/// there is no UPDATE arm anywhere: a later affiliate cannot replace the first on the same product.
async fn record_attribution(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    email: &str,
    product: &str,
    affiliate_id: Uuid,
    tenant_id: Option<Uuid>,
    source: &str,
) -> Result<bool, AppError> {
    let inserted: Option<(Uuid,)> = sqlx::query_as(
        "INSERT INTO affiliate_attributions (person_email, product, affiliate_id, tenant_id, source) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (person_email, product) DO NOTHING \
         RETURNING id",
    )
    .bind(email)
    .bind(product)
    .bind(affiliate_id)
    .bind(tenant_id)
    .bind(source)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(inserted.is_some())
}

/// Is this (person, product) pair already attributed?
async fn attribution_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    email: &str,
    product: &str,
) -> Result<bool, AppError> {
    let found: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM affiliate_attributions WHERE person_email = $1 AND product = $2 LIMIT 1",
    )
    .bind(email)
    .bind(product)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(found.is_some())
}

#[derive(Debug, Deserialize)]
struct ProvisionBody {
    #[serde(default)]
    event_id: Option<String>,
    #[serde(default)]
    event: Option<String>,
    email: String,
    /// The contract's field is `full_name`; `name` is accepted as the older spelling so a caller
    /// that followed the first draft of the integration doc still works.
    #[serde(default)]
    full_name: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    affiliate_id: Option<Uuid>,
    #[serde(default)]
    target_app: Option<String>,
    /// A caller-supplied workspace name. Blank/absent falls back to the signup's own
    /// `"<owner>'s Workspace"` naming, exactly as a self-serve signup would.
    #[serde(default)]
    workspace_name: Option<String>,
}

/// Is this address on a suppression that means "never deliver to it again"?
///
/// `email_suppressions` is per-workspace, and the account does not exist yet, so the check is the
/// GLOBAL half of it: a hard bounce or a complaint is a property of the mailbox, and a manual
/// suppression or a full opt-out of an existing account of the same person are honoured the same
/// way. Bulk-lane opt-outs are deliberately NOT here — they are a preference about marketing, not
/// about whether an account may exist.
async fn suppressed(db: &sqlx::PgPool, email: &str) -> Result<bool, AppError> {
    let found: Option<(i32,)> = sqlx::query_as(
        r#"SELECT 1
             FROM email_suppressions
            WHERE address = lower($1)
              AND (
                    reason IN ('hard_bounce', 'complaint', 'manual')
                 OR (reason = 'unsubscribed' AND mail_class = 'all')
              )
            LIMIT 1"#,
    )
    .bind(email)
    .fetch_optional(db)
    .await?;
    Ok(found.is_some())
}

/// The claim mail: the app's own renderer and queue, the app's own password page.
///
/// Awaited (not spawned) so the caller's 201 means the message is QUEUED — a send that could not be
/// queued is logged and does not fail the provision, because the account and its token already
/// exist and the console can resend. The link is the app's real page: nginx serves
/// `/auth/reset-password?token=<one-time code>` on this host, the same surface the forgot-password
/// mail uses.
async fn send_claim_email(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    email: &str,
    name: &str,
    token: &str,
) {
    let vars = json!({
        "name": name,
        "token": token,
        "link": format!("https://app.coreswiftcrm.com/auth/reset-password?token={token}"),
        "app_url": "https://app.coreswiftcrm.com",
    });
    if let Err(e) =
        crate::email::send_template_email(db, tenant_id, email, "account_claim", &vars).await
    {
        tracing::warn!(
            event = "affiliate_provision_claim_mail_failed",
            error = %e,
            "the account exists and its setup token is live, but the claim mail was not queued"
        );
    }
}

/// `POST /api/internal/provision`.
///
/// Answers: 201 `provisioned` · 200 `attributed` | `already_attributed` | `already_processed` |
/// `already_exists` | `no_affiliate` | `suppressed` · 401 bad/stale credential · 422 unusable
/// address, unknown target_app or no free plan · 503 secret not configured on this install.
///
/// `target_app` names the software the attribution is FOR (absent = `coreswift`). Only `coreswift`
/// — the software this app sells — mints an account; any other fleet product records the
/// attribution against the person and mints nothing here.
pub async fn handle_provision(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    // ── 1. The credential, fail closed, BEFORE parsing anything ────────────────────────────────
    let secret = s.config.affiliate_hmac_secret.trim().to_string();
    if secret.is_empty() {
        tracing::error!(
            event = "affiliate_provision_refused",
            reason = "secret_not_configured",
            "AFFILIATE_HMAC_SECRET is unset: refusing every provisioning call"
        );
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "status": "refused",
                "reason": "receiver_not_configured",
                "message": "This install has no affiliate provisioning secret configured, so nothing was created.",
            })),
        )
            .into_response());
    }

    let timestamp = match header(&headers, "x-timestamp") {
        Some(v) => v.trim().to_string(),
        None => {
            tracing::warn!(
                event = "affiliate_provision_refused",
                reason = "missing_timestamp"
            );
            return Err(AppError::Unauthorized);
        }
    };
    let presented = match header(&headers, "x-signature") {
        Some(v) => v.to_string(),
        None => {
            tracing::warn!(
                event = "affiliate_provision_refused",
                reason = "missing_signature"
            );
            return Err(AppError::Unauthorized);
        }
    };
    let Ok(sent_at) = timestamp.parse::<i64>() else {
        tracing::warn!(
            event = "affiliate_provision_refused",
            reason = "unparseable_timestamp"
        );
        return Err(AppError::Unauthorized);
    };
    let skew = chrono::Utc::now().timestamp() - sent_at;
    if skew.abs() > REPLAY_WINDOW_SECS {
        tracing::warn!(
            event = "affiliate_provision_refused",
            reason = "stale_timestamp",
            skew_seconds = skew
        );
        return Err(AppError::Unauthorized);
    }
    if !signature_ok(&secret, &timestamp, &body, &presented) {
        tracing::warn!(
            event = "affiliate_provision_refused",
            reason = "bad_signature"
        );
        return Err(AppError::Unauthorized);
    }

    // ── 2. Parse only now that the bytes are proven to be the sender's ─────────────────────────
    let req: ProvisionBody = serde_json::from_slice(&body)
        .map_err(|e| AppError::BadRequest(format!("invalid provisioning body: {e}")))?;

    if let Some(event) = req.event.as_deref() {
        if event != EVENT_FREE_ACCOUNT {
            return Err(AppError::Validation(format!(
                "event '{event}' is not handled by this receiver (only '{EVENT_FREE_ACCOUNT}')"
            )));
        }
    }

    let event_id = header(&headers, "idempotency-key")
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| req.event_id.clone())
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| {
            AppError::BadRequest(
                "missing Idempotency-Key header (the event id) — refusing to mint without one"
                    .to_string(),
            )
        })?;

    // ── 3. The address ─────────────────────────────────────────────────────────────────────────
    let email = crate::security::email_addr::normalize(&req.email).map_err(AppError::Validation)?;
    // A reserved address (.invalid, example.*, .local …) can never receive the claim link, so a
    // REAL caller naming one is refused: minting it would orphan a workspace and bounce against the
    // sending domain. The fleet's own probe harness is the exception, and it announces itself with
    // `x-swift-harness` (which `create_account` stamps onto the tenant as `probe_harness`) — that
    // marker is what makes a probe account attributable and reapable, and it is the same rule the
    // public signup door follows. The recipient side is still protected at the transport: the send
    // path refuses a reserved destination, so no message leaves the building.
    let harness = crate::auth::handlers::harness_marker(&headers);
    if harness.is_none() && crate::tag_provision_handler::is_placeholder_address(&email) {
        return Err(AppError::Validation(format!(
            "email '{email}' can never receive a claim link — refusing to mint an account on it"
        )));
    }

    let name = req
        .full_name
        .as_deref()
        .or(req.name.as_deref())
        .unwrap_or("")
        .trim()
        .to_string();
    let name = if name.is_empty() {
        email
            .split('@')
            .next()
            .unwrap_or("Account Holder")
            .to_string()
    } else {
        name
    };
    let workspace_name = req
        .workspace_name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());

    // ── 4. Suppression: an address that hard-bounced or complained mints nothing ───────────────
    if suppressed(&s.db, &email).await? {
        tracing::info!(
            event = "affiliate_provision_suppressed",
            event_id = %event_id,
            "address is suppressed: no account created"
        );
        return Ok((StatusCode::OK, Json(json!({ "status": "suppressed" }))).into_response());
    }

    // ── 5. The free plan, resolved IN THIS APP (a sibling's plan name cannot resolve here) ─────
    let settings = crate::tag_provision_handler::read_provisioning_settings(&s.db).await?;
    if crate::auth::signup::entry_plan_id(&s.db, &settings.entry_plan_slug)
        .await?
        .is_none()
    {
        return Err(AppError::Validation(format!(
            "no free plan '{}' is configured in this app, so nothing was created",
            settings.entry_plan_slug
        )));
    }

    // ── 5b. WHICH SOFTWARE this attribution is for ──────────────────────────────────────────────
    // Attribution is stored on the (person, product) pair, so the product is resolved BEFORE the
    // transaction and carried into every write. Absent `target_app` means the software this app
    // sells; an unknown slug is refused (422) rather than stored against the wrong product.
    let product = resolve_product(req.target_app.as_deref())?;
    let is_coreswift = product == PRODUCT_CORESWIFT;

    // ── 6. One transaction: the event row, the account (or the attribution) and the token ──────
    let mut tx = s.db.begin().await?;

    let claimed: Option<(String,)> = sqlx::query_as(
        "INSERT INTO processed_provisioning_events (event_id, app, status, email) \
         VALUES ($1, 'coreswift', 'processing', $2) \
         ON CONFLICT (event_id) DO NOTHING \
         RETURNING event_id",
    )
    .bind(&event_id)
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await?;

    if claimed.is_none() {
        tx.commit().await?;
        tracing::info!(
            event = "affiliate_provision_already_processed",
            event_id = %event_id,
            "the same event id was already applied; nothing changed"
        );
        return Ok((
            StatusCode::OK,
            Json(json!({ "status": "already_processed" })),
        )
            .into_response());
    }

    // 6a. Does this address already hold a login? One address = one account, forever.
    let existing: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, tenant_id FROM users WHERE lower(email) = $1 LIMIT 1")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;

    if let Some((_user_id, tenant_id)) = existing {
        // THE PAIR DECIDES (kanban t_18083483): an existing attribution for THIS (person, product)
        // answers `already_attributed` whatever affiliate is asking now — first touch wins on the
        // pair. A referral for a DIFFERENT product gets its own row, so the same person can be
        // credited to a different affiliate for a different software. The same email is the same
        // person (users.email is unique): this branch never mints a second customer record.
        let status = if let Some(affiliate_id) = req.affiliate_id {
            if record_attribution(
                &mut tx,
                &email,
                &product,
                affiliate_id,
                Some(tenant_id),
                "provision",
            )
            .await?
            {
                // The account column stays a MIRROR for the software this app sells, guarded so
                // a concurrent writer cannot overwrite the first attribution.
                if is_coreswift {
                    sqlx::query(
                        "UPDATE tenants SET referred_by_affiliate_id = $1 \
                          WHERE id = $2 AND referred_by_affiliate_id IS NULL",
                    )
                    .bind(affiliate_id)
                    .bind(tenant_id)
                    .execute(&mut *tx)
                    .await?;
                }
                "attributed"
            } else {
                "already_attributed"
            }
        } else if attribution_exists(&mut tx, &email, &product).await? {
            "already_attributed"
        } else {
            // No referral in this call (organic) and no attribution on the pair: nothing to do.
            "already_exists"
        };

        sqlx::query(
            "UPDATE processed_provisioning_events SET status = $1, tenant_id = $2 WHERE event_id = $3",
        )
        .bind(status)
        .bind(tenant_id)
        .bind(&event_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        tracing::info!(
            event = "affiliate_provision_existing",
            event_id = %event_id,
            status = status,
            tenant = %tenant_id,
            product = %product
        );
        return Ok((
            StatusCode::OK,
            Json(json!({
                "status": status,
                "account_id": tenant_id.to_string(),
                "product": product,
                "created": false,
            })),
        )
            .into_response());
    }

    // 6a2. A software this app does not sell: the person is a shared record and the attribution
    // is a per-product fact, so the row is recorded against the existing person and NO CoreSwift
    // account is minted (there is nothing here to sell them). One email = one person; this arm
    // never creates a second customer row.
    if !is_coreswift {
        let status = match req.affiliate_id {
            Some(affiliate_id) => {
                if record_attribution(&mut tx, &email, &product, affiliate_id, None, "provision")
                    .await?
                {
                    "attributed"
                } else {
                    "already_attributed"
                }
            }
            None => "no_affiliate",
        };

        sqlx::query("UPDATE processed_provisioning_events SET status = $1 WHERE event_id = $2")
            .bind(status)
            .bind(&event_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        tracing::info!(
            event = "affiliate_provision_other_product",
            event_id = %event_id,
            status = status,
            product = %product,
            "attribution recorded for a product this app does not sell; no account minted"
        );
        return Ok((
            StatusCode::OK,
            Json(json!({
                "status": status,
                "product": product,
                "created": false,
            })),
        )
            .into_response());
    }

    // 6b. A new account, minted by the app's ONE account writer. The password is random and
    // discarded: the person sets their own through the claim link, so no password travels by mail.
    let password = crate::tag_provision_handler::generate_password();
    let account = crate::auth::signup::create_account(
        &s.db,
        &mut tx,
        crate::auth::signup::MintRequest {
            email: &email,
            name: &name,
            password: &password,
            account_name: workspace_name,
            account_slug: None,
            invite_token: None,
            into_tenant: None,
            entry_plan_slug: &settings.entry_plan_slug,
            harness: harness.as_deref(),
        },
    )
    .await?;

    let tenant_id = account.tenant_id;

    if let Some(affiliate_id) = req.affiliate_id {
        // The (person, product) row is the attribution; the account column mirrors it for the
        // software this app sells, guarded so it can never overwrite a first touch.
        record_attribution(
            &mut tx,
            &email,
            &product,
            affiliate_id,
            Some(tenant_id),
            "provision",
        )
        .await?;
        sqlx::query(
            "UPDATE tenants SET referred_by_affiliate_id = $1 \
              WHERE id = $2 AND referred_by_affiliate_id IS NULL",
        )
        .bind(affiliate_id)
        .bind(tenant_id)
        .execute(&mut *tx)
        .await?;
    }

    // The customer holds no password: latch the state that makes the console offer the
    // "choose your own password" door, exactly as it does for a credentials mail that failed.
    sqlx::query("UPDATE users SET password_undelivered = true WHERE id = $1")
        .bind(account.user.id)
        .execute(&mut *tx)
        .await?;

    // The single-use setup token, in the table the reset/claim flow already uses.
    let token = Uuid::new_v4().to_string();
    let expires_at = chrono::Utc::now() + chrono::Duration::hours(SETUP_TOKEN_TTL_HOURS);
    sqlx::query(
        "INSERT INTO password_resets (id, user_id, token, expires_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(account.user.id)
    .bind(&token)
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE processed_provisioning_events SET status = 'provisioned', tenant_id = $1 \
          WHERE event_id = $2",
    )
    .bind(tenant_id)
    .bind(&event_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    tracing::info!(
        event = "affiliate_provision_created",
        event_id = %event_id,
        tenant = %tenant_id,
        user = %account.user.id,
        plan = %settings.entry_plan_slug,
        affiliate = req.affiliate_id.map(|a| a.to_string()).unwrap_or_else(|| "-".into()),
        target_app = req.target_app.as_deref().unwrap_or("-"),
        "provisioned a free account for a referred person; claim mail queued"
    );

    // ── 7. The claim mail. Never a password; the link is the credential. ───────────────────────
    send_claim_email(&s.db, tenant_id, &email, &name, &token).await;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "status": "provisioned",
            "account_id": tenant_id.to_string(),
            "product": product,
            "created": true,
            "plan_slug": settings.entry_plan_slug,
        })),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac(secret: &str, ts: &str, body: &[u8]) -> String {
        let mut m = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        m.update(ts.as_bytes());
        m.update(b".");
        m.update(body);
        format!("sha256={}", hex::encode(m.finalize().into_bytes()))
    }

    #[test]
    fn signature_accepts_the_sender_and_refuses_a_changed_body() {
        let body = br#"{"email":"a@b.co"}"#;
        let good = mac("s3cret", "1700000000", body);
        assert!(signature_ok("s3cret", "1700000000", body, &good));
        // The hex WITHOUT the scheme prefix is accepted (a caller may omit it).
        assert!(signature_ok(
            "s3cret",
            "1700000000",
            body,
            good.trim_start_matches("sha256=")
        ));
        // A different body under the same signature is the attack the HMAC exists for.
        assert!(!signature_ok(
            "s3cret",
            "1700000000",
            br#"{"email":"evil@b.co"}"#,
            &good
        ));
        // And a different secret is not the sender.
        assert!(!signature_ok("other", "1700000000", body, &good));
    }

    #[test]
    fn constant_time_compare_is_length_aware() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abcd"));
        assert!(!ct_eq(b"", b"x"));
    }

    #[test]
    fn product_defaults_to_this_app_and_refuses_an_unknown_slug() {
        // Absent / blank target_app = the software this app sells.
        assert_eq!(resolve_product(None).unwrap(), "coreswift");
        assert_eq!(resolve_product(Some("  ")).unwrap(), "coreswift");
        // Case and padding are normalised, so one product is one key.
        assert_eq!(resolve_product(Some(" CoreSwift ")).unwrap(), "coreswift");
        assert_eq!(resolve_product(Some("FunnelSwift")).unwrap(), "funnelswift");
        // An unknown slug is refused rather than stored (no silent split of a product's rows).
        assert!(resolve_product(Some("core-swift")).is_err());
        assert!(resolve_product(Some("not_an_app")).is_err());
    }
}
