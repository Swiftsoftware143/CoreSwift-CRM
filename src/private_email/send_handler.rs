use axum::{extract::State, Extension, Json};
use sqlx::Row;
use uuid::Uuid;

use super::models::*;
use super::providers::{self, ProviderConfig};

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// The ONE place mail leaves this account.
///
/// Every sender funnels here — `POST /send`, the reply arm of the inbox, and (later) automation —
/// so a message can never leave by a second route with different rules: the From must be one of
/// THIS account's active mailboxes, the signature is appended here and nowhere else, and the
/// provider/credential is resolved from the mailbox's own domain.
pub async fn deliver(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    from_address: &str,
    to: &str,
    cc: &[String],
    bcc: &[String],
    subject: &str,
    body: &str,
    in_reply_to: Option<&str>,
    include_signature: bool,
    attachments: &[providers::OutgoingAttachment],
) -> Result<Option<String>, AppError> {
    let mailbox = sqlx::query_as::<_, PrivateEmailBox>(
        "SELECT * FROM private_email_boxes WHERE tenant_id = $1 AND email_address = $2 AND status = 'active'",
    )
    .bind(tenant_id)
    .bind(from_address)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::NotFound("Sending mailbox not found or not active".into()))?;

    // ── MAY THIS ACCOUNT SEND? (CEO spec 2026-11-11) ───────────────────────────────────────────
    // The free PLAN sells receiving, not sending: a free mailbox sends freely for its trial window
    // and then goes receive-only. Both callers (`POST /send` and the inbox's reply/forward arm) come
    // through here, so the rule cannot be skipped by using the other door. Refusals are 402 with the
    // sentence the console prints, or 429 for the fair-use daily ceiling — never a 500.
    super::trial::enforce_send(db, tenant_id, &mailbox).await?;

    // ── MAY THIS ACCOUNT ADD THE FILE? (B206) ─────────────────────────────────────────────────
    // The ONE thing a full mailbox refuses. Checked before the provider is called, so a refusal
    // never follows a message that has already left; the sentence names the numbers and both ways
    // out. Inbound is never refused on this axis — only a NEW file is.
    if !attachments.is_empty() {
        let bytes: i64 = attachments.iter().map(|f| f.bytes.len() as i64).sum();
        super::storage::enforce_file_room(db, tenant_id, "attachment", bytes).await?;
    }

    let provider_config = load_provider_config(db, mailbox.domain_id, tenant_id)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to load provider config: {}", e)))?;

    // ── THE MESSAGE BODY ───────────────────────────────────────────────────────────────────────
    // The typed text is ESCAPED and its line breaks kept (it used to be forwarded as raw "html"),
    // then the signature block is appended — logo above the five plain fields — as an inline MIME
    // part so the bytes travel with the message.
    let mut body_html = super::signature::body_to_html(body);
    let mut body_text = body.to_string();
    let mut inline: Option<providers::InlineImage> = None;
    // True once the LIBRARY signature has been appended, so the legacy five-field block below does
    // not print a second signature for the same message.
    let mut signature_appended = false;

    if include_signature {
        let workspace = super::signature::load_workspace(db, tenant_id)
            .await
            .map_err(AppError::Database)?;

        // ── THE SIGNATURE LIBRARY FIRST (kanban t_f88afff0) ─────────────────────────────────────
        // The workspace default is a LIBRARY row now (text + optional logo + optional PS, merge
        // tokens allowed), so the composer appends whatever the workspace has pre-populated instead
        // of five fixed fields. Appended HERE, at send, never into the stored draft: changing the
        // default must not rewrite a message somebody already wrote.
        // `inherit` (and an unnamed mailbox) sends the workspace default; `library` (migration 314,
        // kanban t_030e1845) sends the NAMED row this address picked, and falls back to the workspace
        // default when that row has since left the Library; `custom` keeps the address's own five
        // fields (+ its own P.S. / P.P.S.) and `off` prints nothing at all.
        if mailbox.signature_mode != "off" && mailbox.signature_mode != "custom" {
            let picked = if mailbox.signature_mode == "library" {
                mailbox.signature_id
            } else {
                None
            };
            if let Some(row) = crate::signatures::mailbox_row(db, tenant_id, picked)
                .await
                .map_err(AppError::Database)?
            {
                let contact =
                    crate::merge_tokens::ContactVars::load_by_email(db, tenant_id, to).await;
                let (logo_src, logo_part) = match (row.show_logo, workspace.logo.as_ref()) {
                    (true, Some(logo)) => {
                        let (w, h) = super::signature::display_size(
                            logo.width_px.unwrap_or(0).max(0) as u32,
                            logo.height_px.unwrap_or(0).max(0) as u32,
                        );
                        let alt = if workspace.brand_name.trim().is_empty() {
                            "Logo".to_string()
                        } else {
                            workspace.brand_name.trim().to_string()
                        };
                        (
                            Some(super::signature::LogoSrc {
                                src: format!("cid:{}", super::signature::LOGO_CID),
                                width: w,
                                height: h,
                                alt,
                            }),
                            Some(logo.clone()),
                        )
                    }
                    _ => (None, None),
                };
                let rendered =
                    crate::signatures::render_one(db, tenant_id, &row, contact.as_ref(), logo_src)
                        .await;
                if !rendered.is_empty() {
                    signature_appended = true;
                    body_html.push_str(&rendered.html);
                    if !rendered.text.trim().is_empty() {
                        body_text = format!("{}\n\n--\n{}", body, rendered.text);
                    }
                    if let Some(logo) = logo_part {
                        inline = Some(providers::InlineImage {
                            content_id: super::signature::LOGO_FILENAME.to_string(),
                            content_type: logo.content_type,
                            bytes: logo.bytes,
                        });
                    }
                }
            }
        }

        if !signature_appended {
            let own = super::signature::Signature {
                full_name: mailbox.signature_full_name.clone().unwrap_or_default(),
                job_title: mailbox.signature_job_title.clone().unwrap_or_default(),
                company: mailbox.signature_company.clone().unwrap_or_default(),
                phone: mailbox.signature_phone.clone().unwrap_or_default(),
                line: mailbox.signature_line.clone().unwrap_or_default(),
            };
            let (ps, pss) = if mailbox.signature_mode == "custom" {
                // P.S. / P.P.S. written for this address: merge tokens filled per recipient. Only
                // the `custom` choice prints them — a library row carries its own.
                let contact =
                    crate::merge_tokens::ContactVars::load_by_email(db, tenant_id, to).await;
                (
                    super::signature::render_mailbox_postscript(
                        db,
                        tenant_id,
                        mailbox.signature_ps_text.as_deref(),
                        contact.as_ref(),
                    )
                    .await,
                    super::signature::render_mailbox_postscript(
                        db,
                        tenant_id,
                        mailbox.signature_pss_text.as_deref(),
                        contact.as_ref(),
                    )
                    .await,
                )
            } else {
                (None, None)
            };
            let resolved = super::signature::resolve_mailbox(
                &mailbox.signature_mode,
                &own,
                mailbox.signature.as_deref(),
                ps.as_deref(),
                pss.as_deref(),
                &workspace.signature,
            );
            if !resolved.is_empty() {
                let (logo_src, logo_part) = match super::signature::send_logo(&workspace, &resolved)
                {
                    Some((src, logo)) => (Some(src), Some(logo.clone())),
                    None => (None, None),
                };
                body_html.push_str(&super::signature::html_with_postscripts(
                    &resolved.signature,
                    resolved.legacy.as_deref(),
                    resolved.ps.as_deref(),
                    resolved.pss.as_deref(),
                    logo_src,
                    &workspace.rule_color,
                ));
                let lines = resolved.text_lines();
                if !lines.is_empty() {
                    body_text = format!("{}\n\n--\n{}", body, lines.join("\n"));
                }
                if let Some(logo) = logo_part {
                    inline = Some(providers::InlineImage {
                        content_id: super::signature::LOGO_FILENAME.to_string(),
                        content_type: logo.content_type,
                        bytes: logo.bytes,
                    });
                }
            }
        }
    }

    // ── THE COMPLIANCE GATE, ON THIS PATH TOO ────────────────────────────────────────────────
    // Measured on the wire 2026-11-25: a message sent from the inbox arrived with NO opt-out footer and
    // without the account's suppression list being consulted, because this function talked to the provider
    // directly and never passed `communications::providers::deliver`, which is where the gate lives. David's
    // rule is one footer, edited once, on every email — so the gate is called here, and a suppressed address
    // is refused here rather than at the provider.
    let gate =
        crate::mail_compliance::gate(db, tenant_id, to, crate::mail_compliance::CLASS_BULK).await;
    if let Some(reason) = gate.blocked.as_deref() {
        return Err(AppError::BadRequest(format!(
            "not sent: {reason}. An address that has asked not to be mailed, or is on the account's \
             suppression list, can only be reached by clearing that suppression first."
        )));
    }
    // The gate already built the signed one-click URL for this (account, address, class); take it from the
    // headers it would have sent so the provider can put it in List-Unsubscribe rather than inventing one.
    let unsubscribe_url: Option<String> = gate
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("h:List-Unsubscribe"))
        .map(|(_, value)| value.trim_matches(|c| c == '<' || c == '>').to_string());

    let mut body_text = body_text;
    let mut body_html = body_html;
    if !gate.footer_text.is_empty() {
        body_text.push_str(&gate.footer_text);
        body_html.push_str(&gate.footer_html);
    }

    // ── EVERY LINK IN AN INBOX MESSAGE IS TRACKED, AND TAGS THE PERSON WHO CLICKS (t_b2e3fa20) ──
    // This function posts straight to the mailbox provider, so it never passed the one-gate rewrite
    // in `communications::providers::deliver`: a survey link typed in the Inbox composer arrived
    // raw, its click was never counted and no tag was applied. The recipient is attributed to a
    // contact in THIS workspace by address; a message to an address that is not a contact still
    // sends, it simply cannot be attributed (no contact row is invented). The outbound_messages row
    // is what carries the contact and gives the click history its message — written at its final
    // status ('sent') so the delivery worker, which only claims 'queued' rows, can never send this
    // message a second time; a failed send is marked failed below. Opt-out/unsubscribe links are
    // never wrapped (the rewrite excludes them, and the gate footer is appended above it).
    let mut tracked_msg_id: Option<Uuid> = None;
    let inbox_contact_id: Option<Uuid> = match contact_by_address(db, tenant_id, to).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "inbox send: contact lookup failed; links stay untracked");
            None
        }
    };
    if let Some(contact_id) = inbox_contact_id {
        let msg_id = Uuid::new_v4();
        let inserted = sqlx::query(
            "INSERT INTO outbound_messages \
                (id, tenant_id, contact_id, channel, to_address, from_address, subject, body, \
                 status, sent_at, is_html) \
             VALUES ($1, $2, $3, 'email', $4, $5, $6, $7, 'sent', NOW(), true)",
        )
        .bind(msg_id)
        .bind(tenant_id)
        .bind(contact_id)
        .bind(to)
        .bind(from_address)
        .bind(subject)
        .bind(&body_text)
        .execute(db)
        .await;
        match inserted {
            Ok(_) => {
                tracked_msg_id = Some(msg_id);
                match std::env::var("JWT_SECRET") {
                    Ok(secret) => {
                        // One rewrite pass for BOTH halves, so a link present in the text and the
                        // HTML shares ONE signed token (the ctx caches per destination).
                        let (new_text, new_html) =
                            crate::tracked_links::rewrite::wrap_for_recipient(
                                db,
                                &secret,
                                tenant_id,
                                contact_id,
                                msg_id,
                                &body_text,
                                false,
                                Some(&body_html),
                            )
                            .await;
                        body_text = new_text;
                        if let Some(h) = new_html {
                            body_html = h;
                        }
                    }
                    Err(_) => tracing::warn!(
                        msg = %msg_id,
                        "inbox send: tracked-link rewrite skipped — JWT_SECRET is not in the environment"
                    ),
                }
            }
            Err(e) => tracing::warn!(
                error = %e,
                "inbox send: outbound_messages row could not be written; links stay untracked"
            ),
        }
    }

    let provider = providers::provider_for(&provider_config);
    let result = provider
        .send(
            &provider_config,
            from_address,
            to,
            cc,
            bcc,
            subject,
            &body_text,
            &body_html,
            inline.as_ref(),
            attachments,
            in_reply_to,
            unsubscribe_url.as_deref(),
        )
        .await;

    if !result.success {
        let err = result.error.unwrap_or_else(|| "Unknown send error".into());
        if let Some(msg_id) = tracked_msg_id {
            let _ = sqlx::query(
                "UPDATE outbound_messages SET status = 'failed', error_message = $2 \
                  WHERE id = $1 AND tenant_id = $3",
            )
            .bind(msg_id)
            .bind(crate::text_util::clip(&err, 500))
            .bind(tenant_id)
            .execute(db)
            .await;
        }
        // A provider that answered with a status REFUSED the message (the credential is not
        // authorized for this From domain, the domain is disabled, …). A status-less failure is a
        // transport/config gap. Either way the customer reads a sentence that names the provider
        // and the fix — never a bare 500 (kanban t_173142cf).
        let msg = match result.provider_status {
            Some(status) => format!(
                "{} refused this message (HTTP {}): {}. This usually means the API key saved for \
                 {} is not authorized to send from that domain — re-enter the key in your email \
                 settings, or verify the domain at {}.",
                provider.name(),
                status,
                err,
                provider_config.domain,
                provider.name(),
            ),
            None => format!("{} could not send this message: {}", provider.name(), err),
        };
        return Err(AppError::ProviderRefused(msg));
    }

    if let Some(msg_id) = tracked_msg_id {
        let _ = sqlx::query(
            "UPDATE outbound_messages SET message_id = $2 WHERE id = $1 AND tenant_id = $3",
        )
        .bind(msg_id)
        .bind(result.provider_message_id.as_deref())
        .bind(tenant_id)
        .execute(db)
        .await;
    }

    Ok(result.provider_message_id)
}

/// Send an email via the domain's configured provider (Mailgun, SMTP, etc).
/// The provider is selected automatically based on the domain's provider_type.
pub async fn send_email(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<SendEmailRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // Decode and ceiling-check the files BEFORE a byte leaves: a refusal must never arrive after
    // the mail is gone (kanban t_f919924f).
    let outgoing = super::attachments::decode_uploads(&req.attachments)?;
    let attachment_bytes: usize = outgoing.iter().map(|f| f.bytes.len()).sum();

    let provider_message_id = deliver(
        &state.db,
        account_id,
        &req.from_address,
        &req.to,
        &req.cc,
        &req.bcc,
        &req.subject,
        &req.body,
        req.in_reply_to.as_deref(),
        // Absent means "do what the composer showed": signed. Only an explicit false drops it.
        req.include_signature.unwrap_or(true),
        &outgoing,
    )
    .await?;
    let provider = "account-provider";

    // The answer is recorded in Sent, so the account's own outgoing mail is visible where a mail
    // client expects it. A failure to record is logged, never escalated: the mail HAS left, and
    // answering 500 would invite the caller to send it twice.
    let snippet: String = req.body.chars().take(500).collect();
    let mailbox_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM private_email_boxes
          WHERE tenant_id = $1 AND email_address = $2 AND status = 'active'",
    )
    .bind(account_id)
    .bind(&req.from_address)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();

    // The Sent row now carries the attachments' own bytes too, so the meter counts what the
    // message really costs and the sender can re-open the file they sent.
    let sent_row = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO private_email_messages (
              tenant_id, mailbox_id, address, folder, direction, from_address, to_address,
              subject, body_plain, snippet, in_reply_to, provider, provider_message_id,
              size_bytes, is_read, received_at, has_attachments
           ) VALUES ($1,$2,$3,'sent','outbound',$4,$5,$6,$7,$8,$9,$10,$11,$12,true,NOW(),$13)
           RETURNING id"#,
    )
    .bind(account_id)
    .bind(mailbox_id)
    .bind(&req.from_address)
    .bind(&req.from_address)
    .bind(&req.to)
    .bind(&req.subject)
    .bind(&req.body)
    .bind(&snippet)
    .bind(req.in_reply_to.as_deref())
    .bind(provider)
    .bind(provider_message_id.as_deref())
    .bind((req.body.len() + attachment_bytes) as i32)
    .bind(!outgoing.is_empty())
    .fetch_optional(&state.db)
    .await;

    match sent_row {
        Ok(Some(sent_id)) => {
            super::attachments::store_outgoing(&state.db, account_id, sent_id, &outgoing).await;
        }
        Ok(None) => {}
        Err(e) => {
            // The mail HAS left. Answering 500 here would invite the caller to send it twice.
            tracing::warn!(error = %e, "mail was sent, but recording it in Sent failed");
        }
    }

    // Try to match recipient to a contact and log as event
    if let Ok(Some((contact_id,))) = sqlx::query_as::<_, (Uuid,)>(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND email = $2 LIMIT 1",
    )
    .bind(account_id)
    .bind(&req.to)
    .fetch_optional(&state.db)
    .await
    {
        let payload = serde_json::json!({
            "from": req.from_address,
            "to": req.to,
            "subject": req.subject,
            "provider": provider,
            "provider_message_id": provider_message_id,
            "body_preview": crate::text_util::clip(&req.body, 500)
        });
        let _ = sqlx::query(
            r#"
            INSERT INTO events (id, tenant_id, source, event_type, entity_type, entity_id, payload, created_at)
            VALUES (gen_random_uuid(), $1, 'private_email', 'email_sent', 'contact', $2, $3, NOW())
            "#,
        )
        .bind(account_id)
        .bind(contact_id)
        .bind(&payload)
        .execute(&state.db)
        .await;
    }

    // ── THE ANSWER NAMES THE FILES (kanban t_41f04fd9) ─────────────────────────────────────────
    // A 2xx means the provider ACCEPTED the message — but the composer must be able to say what left
    // with it. The names and byte counts come from the same decoded parts the provider was handed, so
    // "Sent with 2 files" can never be printed over a file that was quietly dropped on the way.
    let attachments: Vec<serde_json::Value> = outgoing
        .iter()
        .map(|f| {
            serde_json::json!({
                "filename": f.filename,
                "size_bytes": f.bytes.len(),
                "size_human": super::storage::human_bytes(f.bytes.len() as i64),
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "sent": true,
        "provider": provider,
        "provider_message_id": provider_message_id,
        "from": req.from_address,
        "to": req.to,
        "subject": req.subject,
        "attachment_count": attachments.len(),
        "attachments": attachments,
    })))
}

/// The contact this workspace knows by this address, if any (kanban t_b2e3fa20).
///
/// Case-insensitive and TENANT-SCOPED: an address that exists in another workspace never matches,
/// and an address the workspace does not know returns None — an inbox send to a stranger still
/// goes out, it simply cannot be attributed. Oldest row wins when a workspace holds the same
/// address twice.
pub async fn contact_by_address(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    address: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) \
         ORDER BY created_at ASC, id ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(address.trim())
    .fetch_optional(db)
    .await
}

/// Load provider configuration for a domain from the database.
pub async fn load_provider_config(
    db: &sqlx::PgPool,
    domain_id: Uuid,
    tenant_id: Uuid,
) -> Result<ProviderConfig, String> {
    let row = sqlx::query(
        r#"
        SELECT 
            d.provider_type, d.domain, d.mailgun_region, d.mailgun_api_key,
            d.smtp_host, d.smtp_port, d.smtp_username, d.smtp_password_encrypted,
            d.smtp_tls, d.inbound_mode, d.webhook_signing_key_encrypted,
            d.api_key_id, d.inbound_provider
        FROM private_email_domains d
        WHERE d.id = $1 AND d.tenant_id = $2
        "#,
    )
    .bind(domain_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(|e| format!("Database error: {}", e))?
    .ok_or_else(|| "Domain not found".to_string())?;

    // Every field below keeps the fallback it needs (the live probe domain has NULL smtp_host /
    // smtp_port / smtp_username / smtp_password_encrypted / webhook_signing_key_encrypted, so a
    // propagating error would 500 sends that work today) - but the fallback is no longer SILENT:
    // a decode failure is logged with the column, so a schema drift cannot pass as a default
    // (kanban t_31ae74fa, same class as the row-level card t_5d7f823e).
    let provider_type: String = row
        .try_get("provider_type")
        .inspect_err(|e| tracing::warn!(column = "provider_type", error = %e, "decode failed"))
        .unwrap_or_else(|_| "mailgun".into());
    let region: Option<String> = row
        .try_get("mailgun_region")
        .inspect_err(|e| tracing::warn!(column = "mailgun_region", error = %e, "decode failed"))
        .ok();
    let encrypted_api_key: Option<String> = row
        .try_get("mailgun_api_key")
        .inspect_err(|e| tracing::warn!(column = "mailgun_api_key", error = %e, "decode failed"))
        .ok();

    // api_key_id is decoded ONCE. It used to be decoded twice in this statement (:140 to test, :149
    // to pass) - two silent defaults that could disagree with each other on a decode failure.
    let api_key_id: Option<Uuid> = row
        .try_get::<Option<Uuid>, _>("api_key_id")
        .inspect_err(|e| tracing::warn!(column = "api_key_id", error = %e, "decode failed"))
        .ok()
        .flatten();

    // For backward compat: if api_key_id is set, resolve the key
    let final_encrypted_key = if api_key_id.is_some() {
        // Resolve from the key table based on provider_type
        resolve_api_key(db, tenant_id, api_key_id, &provider_type).await
    } else {
        encrypted_api_key
    };

    // The five NULLABLE columns below are decoded as `Option<T>`: with `.ok()` alone, try_get
    // inferred the NON-Option `T` (the `.ok()` supplies the Option), so a NULL row raised
    // "unexpected null" on EVERY send and the fallback swallowed it - the app was using a
    // swallowed decode error as its NULL handling. As Option<T> a NULL is data (None, no log) and
    // a real type mismatch still logs (kanban t_31ae74fa).
    Ok(ProviderConfig {
        tenant_id,
        domain_id,
        domain: row
            .try_get("domain")
            .inspect_err(|e| tracing::warn!(column = "domain", error = %e, "decode failed"))
            .unwrap_or_default(),
        provider_type,
        encrypted_api_key: final_encrypted_key,
        region,
        smtp_host: row
            .try_get::<Option<String>, _>("smtp_host")
            .inspect_err(|e| tracing::warn!(column = "smtp_host", error = %e, "decode failed"))
            .ok()
            .flatten(),
        smtp_port: row
            .try_get::<Option<i32>, _>("smtp_port")
            .inspect_err(|e| tracing::warn!(column = "smtp_port", error = %e, "decode failed"))
            .ok()
            .flatten(),
        smtp_username: row
            .try_get::<Option<String>, _>("smtp_username")
            .inspect_err(|e| tracing::warn!(column = "smtp_username", error = %e, "decode failed"))
            .ok()
            .flatten(),
        encrypted_smtp_password: row
            .try_get::<Option<String>, _>("smtp_password_encrypted")
            .inspect_err(
                |e| tracing::warn!(column = "smtp_password_encrypted", error = %e, "decode failed"),
            )
            .ok()
            .flatten(),
        smtp_tls: row
            .try_get("smtp_tls")
            .inspect_err(|e| tracing::warn!(column = "smtp_tls", error = %e, "decode failed"))
            .unwrap_or(true),
        inbound_mode: row
            .try_get("inbound_mode")
            .inspect_err(|e| tracing::warn!(column = "inbound_mode", error = %e, "decode failed"))
            .unwrap_or_else(|_| "webhook".into()),
        encrypted_webhook_key: row
            .try_get::<Option<String>, _>("webhook_signing_key_encrypted")
            .inspect_err(|e| {
                tracing::warn!(
                    column = "webhook_signing_key_encrypted",
                    error = %e,
                    "decode failed"
                )
            })
            .ok()
            .flatten(),
        // HOW THIS DOMAIN RECEIVES (kanban t_04db9228) — a decode failure falls back to "mailgun",
        // which is what every row written before the column existed really is, and is logged rather
        // than swallowed like every other fallback in this function.
        inbound_provider: row
            .try_get::<String, _>("inbound_provider")
            .inspect_err(
                |e| tracing::warn!(column = "inbound_provider", error = %e, "decode failed"),
            )
            .unwrap_or_else(|_| "mailgun".into()),
    })
}

async fn resolve_api_key(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    api_key_id: Option<Uuid>,
    provider_type: &str,
) -> Option<String> {
    let kid = api_key_id?;
    match provider_type {
        "mailgun" => {
            let row = sqlx::query(
                "SELECT api_key_encrypted FROM private_email_api_keys WHERE id = $1 AND tenant_id = $2",
            )
            .bind(kid)
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            .inspect_err(|e| {
                tracing::warn!(table = "private_email_api_keys", error = %e,
                    "key lookup failed: this domain resolves no API key from the key table")
            })
            .ok()??;
            Some(
                row.try_get::<String, _>("api_key_encrypted")
                    .inspect_err(|e| {
                        tracing::warn!(column = "api_key_encrypted", error = %e, "decode failed")
                    })
                    .ok()?,
            )
        }
        _ => {
            // Provider api keys (SES, Postmark)
            let row = sqlx::query(
                "SELECT access_key_encrypted FROM provider_api_keys WHERE id = $1 AND tenant_id = $2 AND provider = $3",
            )
            .bind(kid)
            .bind(tenant_id)
            .bind(provider_type)
            .fetch_optional(db)
            .await
            .inspect_err(|e| {
                tracing::warn!(table = "provider_api_keys", error = %e,
                    "key lookup failed: this domain resolves no API key from the key table")
            })
            .ok()??;
            // provider_api_keys.access_key_encrypted is NULLABLE (information_schema: text, YES).
            // Decoding it as a non-Option String turned a NULL row into a decode error that `.ok()`
            // swallowed into "no key" - indistinguishable from a real mismatch, and invisible.
            // Decode it as the column actually is.
            row.try_get::<Option<String>, _>("access_key_encrypted")
                .inspect_err(|e| {
                    tracing::warn!(column = "access_key_encrypted", error = %e, "decode failed")
                })
                .ok()
                .flatten()
        }
    }
}

/// Low-level send via the domain's configured provider — used by auto-reply engine.
///
/// The auto-reply body is authored as HTML, so the plain-text alternative is derived from it here:
/// a text-only client (and a spam filter) should still read the sentence, not a tag soup.
pub async fn send_via_provider(
    db: &sqlx::PgPool,
    domain_id: Uuid,
    tenant_id: Uuid,
    from_address: &str,
    to: &str,
    subject: &str,
    body_html: &str,
) -> Result<(), String> {
    let config = load_provider_config(db, domain_id, tenant_id).await?;
    let provider = providers::provider_for(&config);
    let body_text = html_to_text(body_html);
    let result = provider
        .send(
            &config,
            from_address,
            to,
            &[],
            &[],
            subject,
            &body_text,
            body_html,
            None,
            // A preview carries no attachment: it proves the renderer, not a customer's file.
            &[],
            None,
            // A preview is not a send: no opt-out header, because there is no message to opt out of.
            None,
        )
        .await;

    if result.success {
        Ok(())
    } else {
        Err(result.error.unwrap_or_else(|| "Unknown send error".into()))
    }
}

// Backward compat alias — auto-reply engine calls this.
pub async fn send_via_mailgun(
    _base_url: &str,
    _api_key: &str,
    _domain: &str,
    _from_address: &str,
    _to: &str,
    _subject: &str,
    _body_html: &str,
) -> Result<(), String> {
    // This function is kept for backward compat with auto_reply_handler.
    // New code should call send_via_provider instead.
    // For now, forward to Mailgun provider directly.
    Err("send_via_mailgun is deprecated — use send_via_provider with db connection".into())
}

/// A crude HTML-to-text for the auto-reply arm: strip tags, unescape the four entities the templates
/// use, and collapse the whitespace the markup leaves behind. The auto-reply body is short and
/// authored by the customer, so this is enough to give a text-only reader the sentence.
fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Send an AUTO-REPLY from the account's automation lane (`mg.<domain>`), never the main domain the
/// person originally wrote to (kanban t_044d5d62). The reply address is the mailbox that received
/// the message, so a follow-up lands back in the private inbox — while the From line is the
/// automation subdomain, so an auto-responder never shares reputation with a human's replies.
pub async fn send_automation_reply(
    db: &sqlx::PgPool,
    domain_id: Uuid,
    tenant_id: Uuid,
    reply_to: &str,
    to: &str,
    subject: &str,
    body_html: &str,
) -> Result<(), String> {
    let config = load_provider_config(db, domain_id, tenant_id).await?;
    let automation_domain =
        crate::communications::providers::automation_domain_for(db, tenant_id, &config.domain)
            .await;

    // The plain-text alternative is derived from the customer's HTML body, exactly as the ordinary
    // send does, and the message is recorded on the outbound queue marked as the automation lane so
    // the communications log shows which lane it left on. The recipient is attributed to a contact
    // in this workspace when the address is known, so the gate's tracked-link rewrite covers an
    // auto-reply too (kanban t_b2e3fa20).
    let body_text = html_to_text(body_html);
    let msg_id = Uuid::new_v4();
    let contact_id: Option<Uuid> = super::send_handler::contact_by_address(db, tenant_id, to)
        .await
        .ok()
        .flatten();
    sqlx::query(
        "INSERT INTO outbound_messages (id, tenant_id, contact_id, channel, to_address, subject, body, status, automation_domain)
         VALUES ($1, $2, $3, 'email', $4, $5, $6, 'queued', $7)",
    )
    .bind(msg_id)
    .bind(tenant_id)
    .bind(contact_id)
    .bind(to)
    .bind(subject)
    .bind(&body_text)
    .bind(&automation_domain)
    .execute(db)
    .await
    .map_err(|e| format!("Failed to queue auto-reply: {e}"))?;

    let mut cfg = crate::communications::providers::load_automation_delivery_config(
        db,
        msg_id,
        tenant_id,
        &automation_domain,
        to,
        Some(subject.to_string()),
        &body_text,
    )
    .await;
    // The HTML half rides beside the derived text; the reply lands on the mailbox that was written
    // to, not on the account's generic support address.
    cfg.html = Some(body_html.to_string());
    cfg.reply_to = Some(reply_to.to_string());

    // Automation lane from the account's own mailbox: bulk, so the opt-out footer and one-click
    // headers ride along and a suppressed address is refused here rather than at the provider.
    let outcome =
        crate::communications::providers::deliver(db, &cfg, crate::mail_compliance::CLASS_BULK)
            .await;
    let _ = crate::communications::providers::record_attempt(db, msg_id, &outcome).await;

    if outcome.ok {
        Ok(())
    } else {
        Err(outcome
            .error
            .unwrap_or_else(|| "Unknown automation send error".into()))
    }
}
