use axum::{
    extract::{Path, State},
    Extension, Json,
};
use serde_json::json;
use uuid::Uuid;

use super::feature_gate;
use super::models::*;
use super::trial;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

pub async fn provision_mailbox(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<ProvisionMailboxRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::middleware::require_account_admin_for(&claims, "create or delete an inbox")?;
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    feature_gate::check_mailbox_limit(&state.db, account_id).await?;

    // Get the domain
    let domain = sqlx::query_as::<_, PrivateEmailDomain>(
        "SELECT * FROM private_email_domains WHERE id = $1 AND tenant_id = $2",
    )
    .bind(req.domain_id)
    .bind(account_id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;

    let domain = domain.ok_or_else(|| AppError::NotFound("Domain not found".into()))?;

    // ── The readiness gate (B211, David 2026-11-11) ─────────────────────────────────────────────
    // A mailbox can only RECEIVE once the domain's mail records are live, so creating one before
    // that produces an address that silently rejects mail — the worst kind of empty promise. The
    // server refuses, and says what to press; the check is here and not only in the UI so a second
    // door (an API client) cannot skip it.
    //
    // The stored flag is not the verdict: a customer who finishes their DNS after adding the domain
    // has `verified = false` on the row while Mailgun already reports `active`. Before refusing, ask
    // the provider — and when it says active, promote the row so the whole app agrees.
    let mut domain_ready = domain.verified;
    if !domain_ready {
        if let Some(true) =
            super::domain_handler::domain_is_active(&state.db, account_id, &domain).await
        {
            if let Err(e) = sqlx::query(
                "UPDATE private_email_domains SET verified = TRUE, updated_at = NOW()
                  WHERE id = $1 AND tenant_id = $2 AND verified = FALSE",
            )
            .bind(domain.id)
            .bind(account_id)
            .execute(&state.db)
            .await
            {
                tracing::warn!(error = %e, domain = %domain.domain, "could not persist a live domain verification");
            }
            domain_ready = true;
        }
    }
    if !domain_ready {
        return Err(AppError::Validation(format!(
            "{} is not receiving mail yet, so an inbox on it would not work. Press \"Check again\" \
             on the domain once the mail records show Active, then create the inbox.",
            domain.domain
        )));
    }

    // Check for duplicate
    let email_address = format!("{}@{}", req.local_part, domain.domain);
    let existing = sqlx::query_as::<_, PrivateEmailBox>(
        "SELECT * FROM private_email_boxes WHERE tenant_id = $1 AND email_address = $2",
    )
    .bind(account_id)
    .bind(&email_address)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;

    if existing.is_some() {
        return Err(AppError::BadRequest("Email address already exists".into()));
    }

    // ── Mailgun domains: make sure the PER-DOMAIN inbound route exists ─────────────────────────
    // Mailgun has NO mailbox-creation API. A "mailbox" on a Mailgun domain is (a) the local
    // `private_email_boxes` row the inbox reads and (b) the domain's inbound route, which makes
    // Mailgun hand every address at that domain to this app. This arm used to POST
    // `{base}/v3/{domain}/addresses` — an endpoint Mailgun does not have — so every create on a
    // Mailgun domain answered 500 "404 page not found" (kanban t_0adbad21). Mailgun's legacy
    // `POST /v3/<domain>/mailboxes` is closed to new customers, so there is nothing to call there
    // either; the route is the only real provider-side object.
    //
    // The decision is the RECEIVER's, not the sender's (kanban t_04db9228): a Mailgun route only
    // matters when Mailgun is what delivers this domain's mail. A domain that sends through Mailgun
    // but receives through SendGrid must NOT get one — Mailgun's route quota is 5 for the whole
    // account, and an inert route would spend a slot on mail that never arrives there, while an
    // SMTP-sending domain that RECEIVES through Mailgun genuinely needs the route.
    //
    // For SendGrid receiving there is nothing to create at all: the customer points the domain's MX
    // at SendGrid and pastes our Inbound Parse URL into their own account, and this app only keeps
    // the local mailbox row.
    if domain.inbound_provider == "mailgun" {
        // A stored key this tenant's secret cannot open is a CONFIGURATION problem the caller can act
        // on (re-add the domain with a valid key). It used to surface as a bare 500 "Internal server
        // error", which named neither the cause nor the fix.
        let api_key = crate::secret_box::open(account_id, &domain.mailgun_api_key);
        if api_key.trim().is_empty() {
            return Err(AppError::Validation(
                "This domain's stored Mailgun API key cannot be read — re-add the domain with a \
                 valid key."
                    .into(),
            ));
        }

        let base_url = if domain.mailgun_region == "eu" {
            "https://api.eu.mailgun.net"
        } else {
            "https://api.mailgun.net"
        };

        // Idempotent and self-repairing: an existing route for this domain is reused, a route that
        // forwards somewhere else (the retired `coreswift.net` target) is repaired in place, and a
        // route is only created when the domain has none — so re-adding a mailbox never stacks
        // duplicate routes that would deliver each inbound message twice.
        //
        // A refusal is answered 422 with MAILGUN'S OWN SENTENCE: the operator learns what the
        // provider said instead of reading "Internal server error", which named no cause and no fix
        // (kanban t_0adbad21, same rule as t_93214280).
        ensure_mailgun_route(&state, base_url, &api_key, &domain.domain)
            .await
            .map_err(AppError::Validation)?;
    }

    // ── The trial clock starts at the FIRST VERIFIED MAILBOX, never at signup ────────────────────
    // BYOK setup takes days of DNS, and the card's rule is explicit: 30 days from the first mailbox
    // that exists on a verified domain. A later mailbox on the same account INHERITS that window —
    // it must not restart the clock, or an account could keep a free trial alive by adding a box
    // every month. (The free plan sells one mailbox, but a plan change must not re-mint the window.)
    let window: (
        Option<chrono::DateTime<chrono::Utc>>,
        Option<chrono::DateTime<chrono::Utc>>,
    ) = sqlx::query_as(
        "SELECT MIN(trial_started_at), MIN(trial_ends_at)
           FROM private_email_boxes
          WHERE tenant_id = $1 AND trial_started_at IS NOT NULL",
    )
    .bind(account_id)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;

    let row = sqlx::query_as::<_, PrivateEmailBox>(
        r#"
        INSERT INTO private_email_boxes
            (tenant_id, domain_id, user_id, local_part, email_address, creates_ticket,
             access_mode, trial_started_at, trial_ends_at)
        VALUES ($1, $2, $3, $4, $5, $10,
                CASE WHEN $6 THEN 'trial' ELSE 'paid' END,
                CASE WHEN $6 THEN COALESCE($7::timestamptz, NOW()) END,
                CASE WHEN $6 THEN COALESCE($8::timestamptz, NOW() + ($9 || ' days')::interval) END)
        RETURNING *
        "#,
    )
    .bind(account_id)
    .bind(req.domain_id)
    .bind(req.user_id)
    .bind(&req.local_part)
    .bind(&email_address)
    // A mailbox created by a plan that does NOT sell sending (the Free plan, on a domain of their
    // own) starts the SAME trial as the free CoreSwift address — otherwise adding your own domain
    // would silently produce a mailbox with no sending rights at all and no clock to explain it.
    .bind(!trial::plan_sells_sending(&state.db, account_id).await?)
    .bind(window.0)
    .bind(window.1)
    .bind(trial::trial_days(&state.db, account_id).await?.to_string())
    .bind(req.creates_ticket)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;

    Ok(Json(serde_json::to_value(&row).unwrap()))
}

pub async fn list_mailboxes(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Json<serde_json::Value>> {
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let boxes = sqlx::query_as::<_, PrivateEmailBox>(
        "SELECT * FROM private_email_boxes
          WHERE tenant_id = $1 AND status = 'active'
          ORDER BY created_at DESC",
    )
    .bind(account_id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;

    // The password itself is NEVER serialized (the model skips it). The console still has to know
    // whether one is stored, so the presence is added here as a boolean and nowhere else.
    let rows: Vec<serde_json::Value> = boxes
        .iter()
        .map(|b| {
            let mut v = serde_json::to_value(b).unwrap_or(serde_json::json!({}));
            v["imap_secret_configured"] = serde_json::json!(b.imap_secret_encrypted.is_some());
            v
        })
        .collect();

    Ok(Json(serde_json::Value::Array(rows)))
}

pub async fn delete_mailbox(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(box_id): Path<Uuid>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::middleware::require_account_admin_for(&claims, "create or delete an inbox")?;
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let mailbox = sqlx::query_as::<_, PrivateEmailBox>(
        "SELECT * FROM private_email_boxes WHERE id = $1 AND tenant_id = $2",
    )
    .bind(box_id)
    .bind(account_id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;

    let mailbox = mailbox.ok_or_else(|| AppError::NotFound("Mailbox not found".into()))?;

    // A REAL delete. This used to set status='deprovisioned' and call it deleted, which is why a
    // stray mailbox (deploytest@zaarhub.com) survived the panel's own DELETE: the row was still
    // there, `list_mailboxes` still listed it, and the only way out was a hand-written SQL
    // statement. The mailbox IS the row — there is no provider-side object to leave behind (a
    // Mailgun route is per DOMAIN, not per address), so the row goes.
    //
    // The mail that already arrived through it is NOT destroyed: `private_email_messages.mailbox_id`
    // is ON DELETE SET NULL and keeps the address it arrived on, so deleting an address never
    // deletes history (B204: nothing may disappear).
    let deleted = sqlx::query("DELETE FROM private_email_boxes WHERE id = $1 AND tenant_id = $2")
        .bind(box_id)
        .bind(account_id)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?
        .rows_affected();

    if deleted == 0 {
        return Err(AppError::NotFound("Mailbox not found".into()));
    }

    Ok(Json(
        json!({"deleted": true, "email": mailbox.email_address}),
    ))
}

pub async fn update_mailbox(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(box_id): Path<Uuid>,
    Json(req): Json<UpdateMailboxRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // ── WHO GETS THIS INBOX (kanban t_5f314e9a) ──────────────────────────────────────────────────
    // The person named must be an ACTIVE member of THIS workspace. The column already existed and
    // was only ever written at provision time, so "assign an inbox to a teammate" had no door: it
    // is the same object as the conversation assignment (`private_email_messages.assigned_user_id`),
    // one teammate, two things they are responsible for.
    if let Some(Some(user_id)) = req.user_id {
        let member: Option<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM users WHERE id = $1 AND tenant_id = $2 AND is_active = true",
        )
        .bind(user_id)
        .bind(account_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?;
        if member.is_none() {
            return Err(AppError::Validation(
                "That person is not an active member of this account.".into(),
            ));
        }
    }

    // ── SIGNATURE FOR THIS ADDRESS (migration 314, kanban t_030e1845) ─────────────────────────────
    // The Inbox -> Mailboxes -> Edit chooser speaks four states: the workspace default (`inherit`),
    // a NAMED Library row (`library` + signature_id), one written for this address (`custom`, five
    // fields + P.S. + P.P.S.) or none (`off`). `library` names a row of THIS workspace's Library, so
    // a foreign id is answered 422 with the same sentence the campaign door uses instead of quietly
    // falling back to another tenant's wording.
    let mut sig_mode: Option<String> = None;
    if let Some(m) = req.signature_mode.as_deref() {
        let m = m.trim().to_ascii_lowercase();
        if !matches!(m.as_str(), "inherit" | "library" | "custom" | "off") {
            return Err(AppError::Validation(
                "Choose one of: the workspace default, a signature from the Library, one written for this address, or no signature.".into(),
            ));
        }
        sig_mode = Some(m);
    }
    if let Some(Some(sig_id)) = req.signature_id {
        let owned: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM email_signatures WHERE id = $1 AND tenant_id = $2")
                .bind(sig_id)
                .bind(account_id)
                .fetch_optional(&state.db)
                .await
                .map_err(AppError::Database)?;
        if owned.is_none() {
            return Err(AppError::Validation(
                "That signature is not in this workspace's library.".into(),
            ));
        }
    }
    // `library` with no signature anywhere (not in this request, not already on the row) would print
    // the workspace default under a label that promised a chosen signature — answer a plain 422.
    if sig_mode.as_deref() == Some("library") && req.signature_id.is_none() {
        let current: Option<Option<Uuid>> = sqlx::query_scalar(
            "SELECT signature_id FROM private_email_boxes WHERE id = $1 AND tenant_id = $2",
        )
        .bind(box_id)
        .bind(account_id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?;
        if current.flatten().is_none() {
            return Err(AppError::Validation(
                "Pick a signature from the Library for this address, or choose the workspace default.".into(),
            ));
        }
    }
    let sig_full_name = clean_mailbox_sig_field(req.signature_full_name, 120, "Name")?;
    let sig_job_title = clean_mailbox_sig_field(req.signature_job_title, 120, "Title")?;
    let sig_company = clean_mailbox_sig_field(req.signature_company, 120, "Company")?;
    let sig_phone = clean_mailbox_sig_field(req.signature_phone, 60, "Phone")?;
    let sig_line = clean_mailbox_sig_field(req.signature_line, 160, "Line")?;
    let sig_ps = clean_mailbox_sig_field(req.signature_ps_text, 500, "P.S.")?;
    let sig_pss = clean_mailbox_sig_field(req.signature_pss_text, 500, "P.P.S.")?;

    let row = sqlx::query_as::<_, PrivateEmailBox>(
        r#"
        UPDATE private_email_boxes
        SET signature = COALESCE($3, signature),
            forwarding_enabled = COALESCE($4, forwarding_enabled),
            creates_ticket = COALESCE($5, creates_ticket),
            user_id = CASE WHEN $6::bool THEN $7::uuid ELSE user_id END,
            signature_mode = COALESCE($8::text, signature_mode),
            signature_id = CASE WHEN $9::bool THEN $10::uuid ELSE signature_id END,
            signature_full_name = CASE WHEN $11::text IS NOT NULL THEN NULLIF(btrim($11), '') ELSE signature_full_name END,
            signature_job_title = CASE WHEN $12::text IS NOT NULL THEN NULLIF(btrim($12), '') ELSE signature_job_title END,
            signature_company   = CASE WHEN $13::text IS NOT NULL THEN NULLIF(btrim($13), '') ELSE signature_company END,
            signature_phone     = CASE WHEN $14::text IS NOT NULL THEN NULLIF(btrim($14), '') ELSE signature_phone END,
            signature_line      = CASE WHEN $15::text IS NOT NULL THEN NULLIF(btrim($15), '') ELSE signature_line END,
            signature_ps_text   = CASE WHEN $16::text IS NOT NULL THEN NULLIF(btrim($16), '') ELSE signature_ps_text END,
            signature_pss_text  = CASE WHEN $17::text IS NOT NULL THEN NULLIF(btrim($17), '') ELSE signature_pss_text END,
            updated_at = NOW()
        WHERE id = $1 AND tenant_id = $2
        RETURNING *
        "#,
    )
    .bind(box_id)
    .bind(account_id)
    .bind(&req.signature)
    .bind(req.forwarding_enabled)
    .bind(req.creates_ticket)
    // `mentioned` / `person`: an absent key leaves the assignment alone, an explicit null clears it,
    // a uuid sets it. Binding a bare Option<Option<Uuid>> is not a thing sqlx can carry, so the two
    // facts travel as two binds and the CASE decides. The signature choice uses the same shape.
    .bind(req.user_id.is_some())
    .bind(req.user_id.flatten())
    .bind(&sig_mode)
    .bind(req.signature_id.is_some())
    .bind(req.signature_id.flatten())
    .bind(&sig_full_name)
    .bind(&sig_job_title)
    .bind(&sig_company)
    .bind(&sig_phone)
    .bind(&sig_line)
    .bind(&sig_ps)
    .bind(&sig_pss)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;

    match row {
        Some(mb) => Ok(Json(serde_json::to_value(&mb).unwrap())),
        None => Err(AppError::NotFound("Mailbox not found".into())),
    }
}

/// Clean one optional per-address signature field. `None` (key absent) means leave the stored value
/// alone; `Some("")` means CLEAR it (blank falls back to the workspace default on the custom path).
fn clean_mailbox_sig_field(
    v: Option<String>,
    max: usize,
    label: &str,
) -> Result<Option<String>, AppError> {
    match v {
        None => Ok(None),
        Some(s) => {
            let t = s.trim();
            if t.chars().count() > max {
                return Err(AppError::Validation(format!(
                    "{label} is too long (the most is {max} characters)."
                )));
            }
            Ok(Some(t.to_string()))
        }
    }
}

/// Save a mailbox's inbound mode and IMAP credentials (kanban t_19c299dd).
///
/// `PUT /api/private-email/boxes/:id/imap` — owner/admin only, the same rule the rest of the mail
/// infrastructure routes use. The password is sealed with the app's AES-256-GCM box before it
/// touches the row and is never returned: the answer says only whether one is stored.
pub async fn save_imap(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(box_id): Path<Uuid>,
    Json(req): Json<SaveImapRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::middleware::require_account_admin_for(&claims, "set up inbound mail retrieval")?;
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let mailbox = sqlx::query_as::<_, PrivateEmailBox>(
        "SELECT * FROM private_email_boxes WHERE id = $1 AND tenant_id = $2",
    )
    .bind(box_id)
    .bind(account_id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?
    // Another account's mailbox id answers 404, exactly like a missing one (tenancy: no 403 that
    // confirms the row exists).
    .ok_or_else(|| AppError::NotFound("Mailbox not found".into()))?;

    let mode = req
        .mode
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("imap")
        .to_ascii_lowercase();
    if mode != "webhook" && mode != "imap" {
        return Err(AppError::Validation(
            "Choose either the provider webhook or your own IMAP mailbox.".into(),
        ));
    }

    if mode == "webhook" {
        // Switching back leaves the stored credentials alone: a customer who turns retrieval off
        // does not lose the password they typed, and turning it on again needs no re-paste.
        sqlx::query(
            "UPDATE private_email_boxes
                SET inbound_mode = 'webhook', imap_last_error = NULL, updated_at = now()
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(box_id)
        .bind(account_id)
        .execute(&state.db)
        .await
        .map_err(AppError::Database)?;
        return Ok(Json(json!({
            "saved": true,
            "inbound_mode": "webhook",
            "answer": "This address receives through its provider's webhook again.",
        })));
    }

    let host = req
        .host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| AppError::Validation("Enter the mail server's address.".into()))?
        .to_string();
    let username = req
        .username
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| AppError::Validation("Enter the mailbox username.".into()))?
        .to_string();
    let tls = req.tls.unwrap_or(true);
    let port = match req.port {
        Some(p) if (1..=65535).contains(&p) => p,
        Some(_) => {
            return Err(AppError::Validation(
                "The port must be a number between 1 and 65535.".into(),
            ))
        }
        None => {
            if tls {
                993
            } else {
                143
            }
        }
    };

    let new_password = req
        .password
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let sealed = match new_password {
        Some(pw) => Some(super::imap::seal_password(account_id, pw)?),
        None => {
            if mailbox.imap_secret_encrypted.is_none() {
                return Err(AppError::Validation(
                    "Enter the mailbox password (or its app password).".into(),
                ));
            }
            None
        }
    };

    sqlx::query(
        r#"
        UPDATE private_email_boxes
           SET inbound_mode = 'imap',
               imap_host = $3,
               imap_port = $4,
               imap_tls = $5,
               imap_username = $6,
               imap_secret_encrypted = COALESCE($7, imap_secret_encrypted),
               imap_last_uid = CASE WHEN imap_last_uid IS NULL THEN 0 ELSE imap_last_uid END,
               imap_uidvalidity = NULL,
               imap_last_polled_at = NULL,
               imap_last_error = NULL,
               updated_at = now()
         WHERE id = $1 AND tenant_id = $2
        "#,
    )
    .bind(box_id)
    .bind(account_id)
    .bind(&host)
    .bind(port)
    .bind(tls)
    .bind(&username)
    .bind(&sealed)
    .execute(&state.db)
    .await
    .map_err(AppError::Database)?;

    tracing::info!(
        tenant = %account_id,
        mailbox = %mailbox.email_address,
        host = %host,
        tls = tls,
        "imap inbound configured: this mailbox is now retrieved by polling"
    );

    Ok(Json(json!({
        "saved": true,
        "inbound_mode": "imap",
        "imap_host": host,
        "imap_port": port,
        "imap_tls": tls,
        "imap_username": username,
        // The ONLY thing a reader may learn about the credential.
        "imap_secret_configured": true,
        "answer": "Saved. The next pass — within a minute — starts reading this mailbox into the Shared Inbox.",
    })))
}

/// Prove the IMAP connection without saving anything (kanban t_19c299dd).
///
/// `POST /api/private-email/boxes/:id/imap/test` — connect, log in, SELECT INBOX, then answer with
/// the server's own counts or the server's own refusal sentence. Nothing is written: not the
/// credentials, not a message, not the error column (a test must never look like a poll).
pub async fn test_imap(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(box_id): Path<Uuid>,
    Json(req): Json<SaveImapRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::middleware::require_account_admin_for(&claims, "set up inbound mail retrieval")?;
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let mailbox = sqlx::query_as::<_, PrivateEmailBox>(
        "SELECT * FROM private_email_boxes WHERE id = $1 AND tenant_id = $2",
    )
    .bind(box_id)
    .bind(account_id)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::NotFound("Mailbox not found".into()))?;

    let host = req
        .host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(str::to_string)
        .or_else(|| mailbox.imap_host.clone());
    let username = req
        .username
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .or_else(|| mailbox.imap_username.clone());
    let password = match req
        .password
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(p) => Some(p.to_string()),
        None => mailbox.imap_secret_encrypted.as_deref().and_then(|sealed| {
            super::encryption::decrypt_api_key_tolerant(account_id, sealed).ok()
        }),
    };

    let (Some(host), Some(username), Some(password)) = (host, username, password) else {
        return Ok(Json(json!({
            "ok": false,
            "answer": "Fill in the server, the username and the password first.",
        })));
    };
    // An absent `tls` means "what this mailbox is actually configured with" — a test that dialled
    // TLS at a server saved as plaintext would refuse a configuration that works.
    let tls = req.tls.unwrap_or(mailbox.imap_tls);
    let port = match req.port {
        Some(p) if (1..=65535).contains(&p) => p as u16,
        Some(_) => {
            return Ok(Json(json!({
                "ok": false,
                "answer": "The port must be a number between 1 and 65535.",
            })))
        }
        None => match mailbox.imap_port.and_then(|p| u16::try_from(p).ok()) {
            Some(p) => p,
            None => {
                if tls {
                    993
                } else {
                    143
                }
            }
        },
    };
    let cfg = super::imap::ImapConfig {
        host,
        port,
        tls,
        username,
        password,
    };

    match super::imap::test_connection(&cfg).await {
        Ok(report) => Ok(Json(json!({
            "ok": true,
            "answer": report.answer,
            "messages": report.messages,
            "uid_validity": report.uid_validity,
            "uid_next": report.uid_next,
        }))),
        // The provider's own sentence, not ours, so the customer can act on it (a wrong app
        // password and a closed port must read differently).
        Err(sentence) => Ok(Json(json!({"ok": false, "answer": sentence}))),
    }
}

/// The public URL Mailgun forwards inbound mail to.
///
/// This was the literal `https://coreswift.net/api/v1/webhooks/mailgun/inbound` until kanban
/// t_0adbad21: `coreswift.net` is in NO vhost on this fleet (origin 404, edge 302 to a parked
/// page), so every route this app created forwarded inbound mail to a dead host. The app's own
/// public origin is [`crate::email::APP_URL`], and this path is listed in
/// [`crate::auth::route_policy`]'s public routes — Mailgun arrives with no session, so the
/// receiver has to be reachable anonymously.
///
/// THE TOKEN IS PART OF THE ADDRESS (2026-12-08). A route built from the bare URL forwards to a
/// receiver that cannot authenticate a domain with no signing key, so it would create a route that
/// silently delivers nothing (measured on five fleet domains). The token comes from the same row
/// the receiver compares against.
async fn inbound_webhook_url(state: &AppState) -> String {
    let base = format!(
        "{}/api/v1/webhooks/mailgun/inbound",
        crate::email::APP_URL.trim_end_matches('/')
    );
    match crate::communications::platform_mail_config::ensure_webhook_token(&state.db).await {
        Some(token) => format!("{base}?t={token}"),
        None => base,
    }
}

/// Mailgun's own words about a refused call.
///
/// Its `{"message": "..."}` when it sends one, the (trimmed, capped) body otherwise, plus the
/// status code so a 401 and a 404 stay distinguishable to the operator.
async fn mailgun_refusal(resp: reqwest::Response) -> String {
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    let sentence = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| {
            v.get("message")
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.trim().chars().take(300).collect());
    if sentence.trim().is_empty() {
        format!("HTTP {}", status)
    } else {
        format!("{} (HTTP {})", sentence.trim(), status)
    }
}

/// Does a Mailgun route expression select mail for `domain`?
///
/// Mailgun expressions are `match_recipient("…regex…")`, optionally joined by `and`/`or`. The
/// shapes this fleet writes are `.*@domain`, `.*@(a|b|c)` and an exact address, so the recipient
/// patterns are read out of the expression with the escapes removed and compared by domain. A
/// regex engine is not a dependency of this crate, and pulling one in to answer this single
/// question would be the tail wagging the dog: a pattern this cannot read answers "not covered",
/// which creates a redundant route instead of silently claiming coverage that does not exist.
fn expression_selects_domain(expression: &str, domain: &str) -> bool {
    expression
        .replace("\\.", ".")
        .split(['"', '\'', '(', ')', '|', ' ', ','])
        .map(|token| token.trim().trim_end_matches('$'))
        .map(|token| token.strip_prefix(".*@").unwrap_or(token))
        .any(|token| token.eq_ignore_ascii_case(domain))
}

/// True when the expression selects this domain and NOTHING else, i.e. it is a route for exactly
/// one domain. A shared catch-all (`.*@(a|b)`) answers false: it belongs to whoever it forwards to,
/// and another app's mailbox create must never narrow it (kanban t_b71e39bf — the fleet catch-all
/// was narrowed to one domain and coreswiftcrm.com mail began hard-bouncing 550 5.0.1).
fn expression_selects_only(expression: &str, domain: &str) -> bool {
    let normalised = expression.replace("\\.", ".");
    let tokens: Vec<&str> = normalised
        .split(['"', '\'', '(', ')', '|', ' ', ','])
        .map(|token| token.trim().trim_end_matches('$'))
        .map(|token| token.strip_prefix(".*@").unwrap_or(token))
        .filter(|token| token.contains('.'))
        .collect();
    tokens.len() == 1 && tokens[0].eq_ignore_ascii_case(domain)
}

/// The same expression with `domain` added to its recipient pattern.
///
/// WHY (kanban t_50052e9e): Mailgun's route quota is per ACCOUNT and small (measured live
/// 2026-12-10: 5, already full). A domain that is missing from the fleet's one catch-all route
/// therefore cannot be served by CREATING a route — the provider answers "Routes quota (5) is
/// exceeded (HTTP 400)" and no inbox can be made on that domain at all. The catch-all already
/// forwards every fleet domain to this receiver, and adding this domain to its expression is the
/// write that actually makes mail for it arrive, at no quota cost.
///
/// Only the two shapes this fleet writes are widened — `.*@(a|b)` and `.*@a`. Anything else
/// (an exact address, a pattern with no `.*@` prefix) answers `None`, and the caller falls back to
/// its previous behaviour rather than writing a route it does not understand.
fn widen_expression(expression: &str, domain: &str) -> Option<String> {
    let escaped = domain.replace('.', r"\.");
    let open = expression.find('"')?;
    let close = expression.rfind('"')?;
    if close <= open + 1 {
        return None;
    }
    let pattern = &expression[open + 1..close];
    let rest = pattern.strip_prefix(".*@")?;
    if rest
        .trim_matches(|c| matches!(c, '(' | ')' | '|' | ' '))
        .is_empty()
    {
        return None;
    }
    let widened = match rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        Some(inner) => format!(".*@({}|{})", inner, escaped),
        None => format!(".*@({}|{})", rest, escaped),
    };
    Some(format!(
        "{}{}{}",
        &expression[..open + 1],
        widened,
        &expression[close..]
    ))
}

/// Ensure this domain has ONE inbound route forwarding to [`inbound_webhook_url`].
///
/// Routes are per DOMAIN, not per mailbox, and Mailgun's route quota is small (measured 2026-11-10:
/// 5, already full on this account), so the mailbox create must NOT add a route per mailbox:
///
/// * a route that already selects this domain and forwards to this build's receiver is REUSED —
///   which is the normal case, because the account holds one catch-all route for every CoreSwift
///   business (`match_recipient(".*@(swiftsoftware\.net|swiftimpactsolutions\.com|…")`);
/// * a route that selects this domain but forwards somewhere else (the retired `coreswift.net`
///   target) is REPAIRED in place;
/// * only a domain with no route at all gets a new one.
///
/// Every error carries Mailgun's own sentence; the caller answers it as a 4xx.
async fn ensure_mailgun_route(
    state: &AppState,
    base_url: &str,
    api_key: &str,
    domain: &str,
) -> Result<String, String> {
    let client = reqwest::Client::new();
    let webhook_url = inbound_webhook_url(state).await;
    // Escaped dots: `match_recipient` takes a REGEX, so an unescaped `.` also matches
    // `you@zaarhubXcom`.
    let expression = format!(r#"match_recipient(".*@{}")"#, domain.replace('.', r"\."));
    let forward_action = format!(r#"forward("{}")"#, webhook_url);
    let description = format!("CoreSwift inbound for {}", domain);

    let list = client
        .get(format!("{}/v3/routes", base_url))
        .basic_auth("api", Some(api_key))
        .query(&[("limit", "100")])
        .send()
        .await
        .map_err(|e| format!("Mailgun route lookup failed: {}", e))?;

    if !list.status().is_success() {
        return Err(format!(
            "Mailgun refused the inbound route lookup: {}",
            mailgun_refusal(list).await
        ));
    }

    let body: serde_json::Value = list
        .json()
        .await
        .map_err(|e| format!("Mailgun route list was not JSON: {}", e))?;
    let routes: &[serde_json::Value] = body
        .get("items")
        .and_then(|items| items.as_array())
        .map(|items| items.as_slice())
        .unwrap_or(&[]);

    let selects = |route: &serde_json::Value| {
        route
            .get("expression")
            .and_then(|e| e.as_str())
            .map(|e| expression_selects_domain(e, domain))
            .unwrap_or(false)
    };
    let forwards_here = |route: &serde_json::Value| {
        route
            .get("actions")
            .and_then(|actions| actions.as_array())
            .map(|actions| {
                actions.iter().any(|a| {
                    a.as_str()
                        .map(|s| s.contains(&webhook_url))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    };
    let route_id = |route: &serde_json::Value| {
        route
            .get("id")
            .and_then(|id| id.as_str())
            .map(str::to_string)
    };

    // Covered already — including by the fleet's catch-all route. No provider write at all.
    if let Some(covered) = routes.iter().find(|r| selects(r) && forwards_here(r)) {
        return Ok(route_id(covered).unwrap_or_default());
    }

    // A route that selects this domain but forwards elsewhere is the pre-fix shape: repair it in
    // place rather than adding a competing route — but ONLY when that route selects nothing else.
    // A shared catch-all belongs to the app it forwards to: rewriting it would silently stop
    // delivery for every other domain on it (kanban t_b71e39bf — the fleet catch-all was narrowed
    // to one domain by another app's mailbox create and coreswiftcrm.com mail began hard-bouncing
    // 550 5.0.1).
    let foreign = routes.iter().find(|r| {
        selects(r)
            && !forwards_here(r)
            && r.get("expression")
                .and_then(|e| e.as_str())
                .map(|e| !expression_selects_only(e, domain))
                .unwrap_or(true)
    });
    if foreign.is_some() {
        return Err(format!(
            "inbound for {} is already carried by another app's shared mail route; this app cannot \
             take that route over",
            domain
        ));
    }
    let repair = routes.iter().find(|r| {
        selects(r)
            && expression_selects_only(
                r.get("expression").and_then(|e| e.as_str()).unwrap_or(""),
                domain,
            )
    });

    // ── THE QUOTA ARM (kanban t_50052e9e) ────────────────────────────────────────────────────────
    // The account's route quota is full (5), so a domain missing from the catch-all cannot be
    // served by POSTing a sixth route: Mailgun refuses with "Routes quota (5) is exceeded" and NO
    // customer can add a mailbox. The catch-all already forwards this fleet's domains here, so the
    // write that actually delivers is adding this domain to its expression — one PUT, no slot.
    // Widest expression first: that is the fleet catch-all, never a single-domain route that
    // merely happens to forward here.
    let widen: Option<(usize, &serde_json::Value, String)> = routes
        .iter()
        .filter(|r| forwards_here(r) && !selects(r))
        .filter_map(|route| {
            let expression = route.get("expression").and_then(|e| e.as_str())?;
            let widened = widen_expression(expression, domain)?;
            Some((expression.matches('|').count(), route, widened))
        })
        .max_by_key(|(bars, _, _)| *bars);

    let mut fields: Vec<(String, String)> = Vec::new();
    let target = match (repair, &widen) {
        // Repair in place: this domain's own route points at a dead receiver.
        (Some(route), _) => {
            fields.push(("priority".into(), "10".into()));
            fields.push(("description".into(), description.clone()));
            fields.push(("expression".into(), expression.clone()));
            fields.push(("action".into(), forward_action.clone()));
            route_id(route)
        }
        // Widen the covering route: keep ITS priority, description and actions untouched, and add
        // only this domain — the update replaces actions, so they are sent back byte for byte.
        (None, Some((_, route, widened))) => {
            if let Some(priority) = route.get("priority").and_then(|p| p.as_u64()) {
                fields.push(("priority".into(), priority.to_string()));
            }
            if let Some(desc) = route.get("description").and_then(|d| d.as_str()) {
                if !desc.trim().is_empty() {
                    fields.push(("description".into(), desc.to_string()));
                }
            }
            fields.push(("expression".into(), widened.clone()));
            for action in route
                .get("actions")
                .and_then(|a| a.as_array())
                .into_iter()
                .flatten()
            {
                if let Some(action) = action.as_str() {
                    fields.push(("action".into(), action.to_string()));
                }
            }
            route_id(route)
        }
        // Nothing to reuse: only a domain with no covering route at all gets a new one.
        (None, None) => {
            fields.push(("priority".into(), "10".into()));
            fields.push(("description".into(), description.clone()));
            fields.push(("expression".into(), expression.clone()));
            fields.push(("action".into(), forward_action.clone()));
            None
        }
    };

    let resp = match &target {
        Some(route_id) => client
            .put(format!("{}/v3/routes/{}", base_url, route_id))
            .basic_auth("api", Some(api_key))
            .form(&fields)
            .send()
            .await
            .map_err(|e| format!("Mailgun route update failed: {}", e))?,
        None => client
            .post(format!("{}/v3/routes", base_url))
            .basic_auth("api", Some(api_key))
            .form(&fields)
            .send()
            .await
            .map_err(|e| format!("Mailgun route creation failed: {}", e))?,
    };

    if !resp.status().is_success() {
        let action = match (target.is_some(), &widen) {
            (true, _) if repair.is_some() => "update",
            (true, _) => "widening",
            (false, _) => "creation",
        };
        return Err(format!(
            "Mailgun refused the inbound route {} for {}: {}",
            action,
            domain,
            mailgun_refusal(resp).await
        ));
    }

    Ok(target.unwrap_or_default())
}

#[cfg(test)]
mod route_expression_tests {
    use super::{expression_selects_domain, expression_selects_only, widen_expression};

    /// The fleet's catch-all, verbatim in shape.
    const CATCH_ALL: &str =
        r#"match_recipient(".*@(swiftsoftware\.net|zaarhub\.com|funnelswift\.net)")"#;

    #[test]
    fn selects_reads_the_alternation() {
        assert!(expression_selects_domain(CATCH_ALL, "zaarhub.com"));
        assert!(!expression_selects_domain(CATCH_ALL, "coreswiftcrm.com"));
    }

    #[test]
    fn widens_an_alternation_without_losing_a_domain() {
        let widened = widen_expression(CATCH_ALL, "coreswiftcrm.com").expect("widenable");
        assert_eq!(
            widened,
            r#"match_recipient(".*@(swiftsoftware\.net|zaarhub\.com|funnelswift\.net|coreswiftcrm\.com)")"#
        );
        assert!(expression_selects_domain(&widened, "coreswiftcrm.com"));
        assert!(expression_selects_domain(&widened, "zaarhub.com"));
        assert!(!expression_selects_domain(&widened, "coreswiftcrmXcom"));
    }

    #[test]
    fn widens_a_single_domain_pattern() {
        let widened = widen_expression(r#"match_recipient(".*@zaarhub\.com")"#, "a.b.com")
            .expect("widenable");
        assert_eq!(widened, r#"match_recipient(".*@(zaarhub\.com|a\.b\.com)")"#);
    }

    #[test]
    fn a_shared_catch_all_is_never_this_apps_to_take_over() {
        // kanban t_b71e39bf: an app's mailbox create narrowed the fleet catch-all to its own
        // domain; every other domain on it then hard-bounced 550 5.0.1.
        assert!(!expression_selects_only(CATCH_ALL, "zaarhub.com"));
        assert!(!expression_selects_only(CATCH_ALL, "coreswiftcrm.com"));
        // only a route for exactly one domain may be repaired in place
        assert!(expression_selects_only(
            r#"match_recipient(".*@zaarhub\.com")"#,
            "zaarhub.com"
        ));
        // an exact-address route is not a domain route: leave it alone
        assert!(!expression_selects_only(
            r#"match_recipient("support@zaarhub\.com")"#,
            "zaarhub.com"
        ));
    }

    #[test]
    fn refuses_a_shape_it_does_not_understand() {
        assert!(widen_expression(r#"match_recipient("support@zaarhub\.com")"#, "x.com").is_none());
        assert!(widen_expression(r#"match_header("x", "y")"#, "x.com").is_none());
    }
}
