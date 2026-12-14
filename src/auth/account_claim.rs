//! ONE way in for a newly-created account (David, 2026-12-14; fleet rule, bus seq 5597).
//!
//! Sign-up NEVER sets a password on the spot and NEVER emails a password. Every door that mints an
//! account (the public signup, the FunnelSwift tag door, the portfolio-sync push, the affiliate
//! provisioning receiver, the operator's "mint workspace", the automation invite, an owner's team
//! invite) creates it with an UNKNOWABLE placeholder password nobody is told, leaves
//! `users.password_set_at` NULL, and mails a SINGLE-USE "set your password" link through here:
//!
//!   * the token lives in `password_resets` and is spent by the existing
//!     `POST /api/auth/reset-password` handler, which writes the customer's chosen password hash,
//!     stamps `users.password_set_at = NOW()` and marks the token used in the same request;
//!   * it works ONCE (a second use answers "Token has already been used");
//!   * it expires (7 days);
//!   * minting a new link retires any older live one for that account, so exactly one link is live;
//!   * `login` refuses an account whose `password_set_at` is NULL with a plain-words sentence
//!     ("not chosen a password yet"), never "wrong password" — the placeholder hash is unknowable
//!     by construction, so no password can ever open it until the link is used.
//!
//! The copy of the mail lives in the `account_claim` template (the app's own `email::inline_bodies`
//! fallback, editable per workspace through the registry like every other template).

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

/// How long a set-password link stays live (7 days — the fleet window).
pub const CLAIM_TTL_HOURS: i64 = 168;

/// The ONE template every set-password mail renders.
pub const CLAIM_TEMPLATE: &str = "account_claim";

/// The public origin every claim link points at.
pub const APP_URL: &str = "https://app.coreswiftcrm.com";

/// A random 256-bit placeholder password.
///
/// `users.password_hash` is NOT NULL and the sign-in path needs a PHC string to verify against, so
/// a new account still carries a hash — of a value generated, hashed and discarded in the same
/// breath. Nobody holds it and nothing mails it: the customer chooses their own password through
/// the single-use link. It is NOT a "temporary password".
pub fn unknown_password() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// The public link a claim mail carries: the app's real "choose a new password" page.
pub fn claim_link(token: &str) -> String {
    format!("{APP_URL}/auth/reset-password?token={token}")
}

/// Mint the account's single-use set-password token and return the RAW value (stored verbatim in
/// `password_resets`, the table the reset handler already reads). Any still-unused link for this
/// account is retired first, so exactly one link is live at a time.
pub async fn mint_token(db: &PgPool, user_id: Uuid) -> Result<String, sqlx::Error> {
    let token = Uuid::new_v4().to_string();
    let expires_at = chrono::Utc::now() + chrono::Duration::hours(CLAIM_TTL_HOURS);

    sqlx::query(
        "UPDATE password_resets SET used = true, used_at = COALESCE(used_at, NOW()) \
         WHERE user_id = $1 AND used = false",
    )
    .bind(user_id)
    .execute(db)
    .await?;

    // `tenant_id` is filled by the rls_fill_tenant trigger from `user_id` (same insert
    // `forgot_password` and `affiliate_provision` use).
    sqlx::query(
        "INSERT INTO password_resets (id, user_id, token, expires_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(&token)
    .bind(expires_at)
    .execute(db)
    .await?;

    Ok(token)
}

/// Why this link mail must NOT be queued, or `None` when it must.
///
/// Read-only and deliberately fail-OPEN on the marker arm: a database hiccup must never stop a
/// real customer receiving their link — the address arm needs no query and the transport
/// chokepoint (`communications::providers::deliver_email`) refuses a harness address again
/// before any provider traffic.
async fn send_suppression(db: &PgPool, tenant_id: Uuid, email: &str) -> Option<String> {
    if let Some(domain) = crate::security::probe_addr::harness_domain(email) {
        return Some(format!("fleet harness domain {domain}"));
    }
    match sqlx::query_scalar::<_, Option<String>>("SELECT probe_harness FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(db)
        .await
    {
        Ok(Some(Some(marker))) if !marker.trim().is_empty() => {
            Some(format!("tenants.probe_harness = '{marker}'"))
        }
        Ok(_) => None,
        Err(e) => {
            tracing::warn!(
                error = %e,
                tenant = %tenant_id,
                "could not read tenants.probe_harness; sending the password link normally"
            );
            None
        }
    }
}

/// Mint the token AND mail the link. Returns `true` ONLY when a message was queued; `false` when
/// the deployment's mailer is paused, the address is probe/harness machinery, or the provider
/// failed. The token exists either way (the account is real and its link is live), so the caller
/// can offer "send a new link" honestly. Never fails the account mint: a send failure is logged.
pub async fn issue(db: &PgPool, tenant_id: Uuid, user_id: Uuid, email: &str, name: &str) -> bool {
    let token = match mint_token(db, user_id).await {
        Ok(token) => token,
        Err(e) => {
            tracing::error!(
                error = %e,
                user = %user_id,
                tenant = %tenant_id,
                "could not mint the single-use set-password link"
            );
            return false;
        }
    };

    if crate::communications::providers::mail_sending_paused() {
        tracing::warn!(
            email = %email,
            tenant = %tenant_id,
            "set-password link NOT QUEUED — this deployment's mailer is stopped \
             (EMAIL_SENDING_PAUSED); the account is real and its link is live."
        );
        return false;
    }
    if let Some(reason) = send_suppression(db, tenant_id, email).await {
        tracing::info!(
            email = %email,
            tenant = %tenant_id,
            reason = %reason,
            "set-password link SUPPRESSED — probe/harness account. No mail was queued."
        );
        return false;
    }

    let vars = json!({
        "name": name,
        "email": email,
        "token": token,
        "link": claim_link(&token),
        "app_url": APP_URL,
    });
    match crate::email::send_template_email(db, tenant_id, email, CLAIM_TEMPLATE, &vars).await {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(error = %e, "set-password link email via template failed");
            false
        }
    }
}
