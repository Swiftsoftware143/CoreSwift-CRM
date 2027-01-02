use axum::{
    body::Bytes,
    extract::{FromRequest, Multipart, Path, Request, State},
    http::header::CONTENT_TYPE,
    Json,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::attachments;
use super::feature_gate;
use super::messages_handler::{self, InboundMessage};
use super::providers::{self, InboundEmail};
use super::send_handler::load_provider_config;
use super::spam_rules;

use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// One field out of a urlencoded body, without pulling a parser in for two names. Percent-decoding is
/// applied because a token may legitimately carry escaped bytes; the value is used as an opaque key.
fn form_field(body: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    for pair in text.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == name {
            return Some(percent_decode(v.trim()).trim().to_string());
        }
    }
    None
}

/// Minimal %XX decode for form values (plus '+' as space). A malformed escape is left as written: a
/// token that does not decode still identifies the delivery, and the ledger is a string comparison.
fn percent_decode(v: &str) -> String {
    let bytes = v.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    None => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// The freshness window for a signed inbound webhook, in seconds, from
/// `INBOUND_WEBHOOK_MAX_SKEW_SECS` (default 300). Server clock only: a client-supplied timestamp is a
/// value to CHECK, never a value to trust.
fn replay_window_secs() -> i64 {
    std::env::var("INBOUND_WEBHOOK_MAX_SKEW_SECS")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(300)
}

/// Verdict on a provider timestamp against the server clock. Separated from the handler so the window
/// can be proven by execution instead of by reading.
fn timestamp_is_fresh(ts: i64, now: i64, window: i64) -> bool {
    (now - ts).abs() <= window
}

/// REPLAY DEFENCE (CEO criteria, 2026-11-27). Runs BEFORE any contact, ticket, thread or event is
/// written, so a refusal has zero side effects.
///
/// Mailgun signs only (timestamp + token). Measured live: a captured pair replayed to a different
/// recipient answered 200 and stored a second message. Two guards close that:
///   1. freshness on the server clock -> 401 (stale or unparseable),
///   2. the token claimed in a durable ledger with a UNIQUE key, inserted before any side effect ->
///      409 on a duplicate. The insert IS the lock: a concurrent second submit loses the race and
///      writes nothing.
/// FRESHNESS, checked before anything looks at the recipient (CEO correction, 2026-11-27: a stale or
/// unsigned delivery was reaching the mailbox lookup, so an unauthenticated caller could tell whether a
/// mailbox exists - and a stale timestamp was never refused). This needs nothing but the body.
fn refuse_stale(auth_body: &[u8]) -> Result<(), AppError> {
    let ts_text = form_field(auth_body, "timestamp").unwrap_or_default();
    if ts_text.is_empty() {
        return Ok(()); // unsigned shape; the signature arm is the authority for those
    }
    let ts: i64 = ts_text.parse().map_err(|_| {
        AppError::UnauthorizedReason(
            "inbound webhook refused: the timestamp is not a number".into(),
        )
    })?;
    let now = chrono::Utc::now().timestamp();
    if !timestamp_is_fresh(ts, now, replay_window_secs()) {
        return Err(AppError::UnauthorizedReason(
            "inbound webhook refused: the delivery is stale (timestamp outside the accepted window)"
                .into(),
        ));
    }
    Ok(())
}

async fn refuse_replay(
    state: &AppState,
    provider: &str,
    timestamp: &str,
    token: &str,
) -> Result<(), AppError> {
    if token.is_empty() {
        // Not a signed delivery (there is no token to replay); the signature check upstream is the
        // authority for those, and this guard has nothing to claim.
        return Ok(());
    }
    let ts: i64 = timestamp.parse().map_err(|_| {
        AppError::UnauthorizedReason(
            "inbound webhook refused: the timestamp is not a number".into(),
        )
    })?;
    let now = chrono::Utc::now().timestamp();
    if !timestamp_is_fresh(ts, now, replay_window_secs()) {
        return Err(AppError::UnauthorizedReason(
            "inbound webhook refused: the delivery is stale (timestamp outside the accepted window)"
                .into(),
        ));
    }
    // Claim the token. ON CONFLICT DO NOTHING RETURNING yields NO row when the token was already
    // spent, which is the replay case - and it happens with no side effect written.
    let claimed: Option<(String,)> = sqlx::query_as(
        "INSERT INTO inbound_webhook_tokens (token, provider) VALUES ($1, $2)
         ON CONFLICT (token) DO NOTHING RETURNING token",
    )
    .bind(token)
    .bind(provider)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    if claimed.is_none() {
        return Err(AppError::Conflict(
            "inbound webhook refused: this delivery has already been processed (replay)".into(),
        ));
    }
    // The ledger must outlive the window by a wide margin (2x is the minimum the CEO set).
    let keep = replay_window_secs() * 2;
    let _ = sqlx::query(
        "DELETE FROM inbound_webhook_tokens WHERE received_at < now() - ($1 || ' seconds')::interval",
    )
    .bind(keep.to_string())
    .execute(&state.db)
    .await;
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct MailgunInbound {
    #[serde(default)]
    pub sender: String,
    #[serde(default)]
    pub recipient: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    #[serde(alias = "body-plain")]
    pub body_plain: String,
    #[serde(default)]
    #[serde(alias = "body-html")]
    pub body_html: String,
    #[serde(default)]
    #[serde(alias = "Message-Id")]
    pub message_id: String,
    #[serde(default)]
    #[serde(alias = "In-Reply-To")]
    pub in_reply_to: String,
    #[serde(default)]
    #[serde(alias = "stripped-text")]
    pub stripped_text: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub signature: String,
    /// Mailgun's own spam verdict. A domain is created with `spam_action=tag`, so a message it
    /// considers spam still arrives — carrying this header instead of being dropped. Filing it in
    /// Spam instead of Inbox is the difference between a usable inbox and one nobody can read
    /// (B205), and it must never mean the message is discarded.
    #[serde(default, alias = "X-Mailgun-Sflag")]
    pub sflag: String,
    /// The full header block, when the webhook is configured to send it. Read only to recover the
    /// spam flag on a domain whose webhook does not forward the S-flag as its own field.
    #[serde(default, alias = "message-headers")]
    pub message_headers: String,
    #[serde(default, alias = "attachment-count")]
    pub attachment_count: String,
}

impl MailgunInbound {
    fn is_spam(&self) -> bool {
        if self.sflag.trim().eq_ignore_ascii_case("yes") {
            return true;
        }
        // `message-headers` is a JSON array of [name, value] pairs.
        if let Ok(headers) = serde_json::from_str::<Vec<(String, String)>>(&self.message_headers) {
            return headers.iter().any(|(k, v)| {
                k.eq_ignore_ascii_case("X-Mailgun-Sflag") && v.trim().eq_ignore_ascii_case("yes")
            });
        }
        false
    }

    fn has_attachments(&self) -> bool {
        self.attachment_count.trim().parse::<u32>().unwrap_or(0) > 0
    }
}

/// Everything one authenticated delivery needs to become a stored message.
///
/// The two receivers (Mailgun's signed form post, SendGrid's Inbound Parse multipart post) differ
/// ONLY in how a delivery is authenticated and parsed. Everything after that — resolving the
/// mailbox, storing the message, the catch-all rule, the ticket decision, the event, the storage
/// meter and the auto-reply — must be the same code for both, or one receiver slowly grows rules
/// the other does not have. This struct is that seam.
pub(crate) struct Delivery {
    pub(crate) tenant_id: Uuid,
    pub(crate) mailbox_id: Option<Uuid>,
    pub(crate) recipient: String,
    pub(crate) inbound: InboundEmail,
    pub(crate) is_spam: bool,
    pub(crate) has_attachments: bool,
    /// Bytes carried by the delivery's file parts. They are counted toward the account's storage
    /// figure (the meter is what pauses new attachments at 100%).
    pub(crate) attachment_bytes: usize,
    /// The FILE parts themselves (kanban t_f919924f), written against the message row so the
    /// reader can draw an inline logo and offer a real download.
    pub(crate) files: Vec<attachments::InboundFile>,
    pub(crate) provider: &'static str,
    pub(crate) from_display_name: Option<String>,
}

/// Webhook handler for inbound Mailgun emails.
/// POST /api/v1/webhooks/mailgun/inbound
///
/// Mailgun calls this with no session, so the per-domain Mailgun signing key IS the
/// credential: `providers::mailgun::accept_inbound` verifies HMAC-SHA256(signing_key,
/// timestamp + token) whenever `private_email_domains.webhook_signing_key_encrypted` is set,
/// and this handler REFUSES a delivery whose signature does not validate — including a
/// domain that has no signing key configured at all (kanban t_7f134e77). It used to process
/// that case anyway, which made the endpoint an anonymous writer of contacts/tickets/events.
///
/// WHAT IT STORES (B204/B211): every authenticated delivery now becomes a row in
/// `private_email_messages`, tagged with the address it arrived on and flagged with whether it
/// ALSO became a ticket. Before this, a message whose mailbox was not ticked for ticketing was
/// acknowledged and then invisible — accepted by the provider and stored nowhere a human could
/// see it. The ticket decision is now a routing decision layered on top of a stored message,
/// never a condition for storing it.
///
/// IT ALSO HONOURS THE RECEIVING CHOICE (kanban t_04db9228): a domain whose receiving provider is
/// SendGrid is NOT receivable through this route, even if its outbound mail goes through Mailgun.
/// Both receivers used to be implicit in `provider_type`, so a customer's two choices could not
/// differ; now each route answers only for the domains that chose it.
pub async fn inbound_webhook(
    State(state): State<AppState>,
    request: Request,
) -> ApiResult<Json<serde_json::Value>> {
    // ── THE SECOND CREDENTIAL, READ FIRST (2026-11-20) ─────────────────────────────────────────
    // The provider's signing key is ACCOUNT-WIDE and visible only in its dashboard, so a workspace
    // that has not pasted it cannot receive at all — measured: a real delivery arrived and was
    // refused with "the configured signing key did not validate" while the domain looked healthy.
    // The forward URL can therefore carry the platform webhook token that the events receiver
    // already uses. It is read here, before the body is consumed, and it is honoured ONLY for a
    // domain with NO signing key configured: a domain that has a key keeps the signature as its
    // sole credential, so this can never weaken a configured door.
    let supplied_token: String = request
        .uri()
        .query()
        .and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "t")
                .map(|(_, v)| v.into_owned())
        })
        .unwrap_or_default();
    // ── Step 1: Extract sender + recipient ─────
    // The delivery arrives in ONE OF TWO SHAPES (kanban t_237e3005): a plain message as
    // `application/x-www-form-urlencoded`, and ANY message carrying an attachment — including the
    // workspace's own embedded logo — as `multipart/form-data` with binary parts. The body used to
    // be extracted as a `String`, so axum answered the multipart shape with
    // `400 Request body didn't contain valid UTF-8` BEFORE this handler ran: every attached email,
    // and every branded message this app sends to one of its own inboxes, was destroyed at the door
    // while the sender saw "Sent". Reading the request by CONTENT TYPE is what makes "incoming mail
    // is never refused" true for attached mail as well as plain mail.
    let delivery = read_delivery(request).await?;

    if delivery.sender.is_empty() || delivery.recipient.is_empty() {
        return Ok(Json(
            json!({"received": false, "error": "could not determine sender or recipient"}),
        ));
    }
    let recipient_email = delivery.recipient.clone();

    // BEFORE the lookup: a stale delivery is refused here, so an unauthenticated caller learns nothing
    // about which mailboxes exist and never gets as far as routing.
    refuse_stale(&delivery.auth_body)?;

    // ── Step 2: who is this mail FOR? ───────────────────────────────────────────────────────────
    let Some((tenant_id, domain_id, mailbox_id)) =
        route_recipient(&state, &recipient_email).await?
    else {
        // INDISTINGUISHABLE FROM AN AUTH FAILURE (CEO, 2026-11-27). This used to answer 200 with
        // "no matching mailbox", which let an unauthenticated caller probe which addresses exist on a
        // domain we control. The same 401 sentence the signature arm returns is the only answer that
        // discloses nothing.
        return Err(AppError::UnauthorizedReason(
            "inbound webhook refused: the delivery could not be authenticated".into(),
        ));
    };

    // Load provider config to validate webhook signature
    let provider_config = load_provider_config(&state.db, domain_id, tenant_id)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to load provider config: {}", e)))?;

    // ── Step 2b: does THIS receiver answer for this domain? (kanban t_04db9228) ────────────────
    // Receiving is its own choice. A domain that receives through SendGrid must not accept a
    // Mailgun post (it has no Mailgun signing key, and Mailgun is not its inbound path), and a
    // sending-only domain has no receiver at all. Fail closed with a sentence that names the
    // right door, instead of a generic "could not authenticate" that reads like a bug.
    match provider_config.receiver() {
        Some("mailgun") => {}
        Some("sendgrid") => {
            tracing::warn!(
                recipient = %recipient_email,
                "mailgun inbound refused: this domain receives through SendGrid"
            );
            return Err(AppError::UnauthorizedReason(
                "this domain does not receive mail through Mailgun — its receiving provider is \
                 SendGrid, so a real delivery goes to its SendGrid Inbound Parse address"
                    .into(),
            ));
        }
        _ => {
            tracing::warn!(
                recipient = %recipient_email,
                "mailgun inbound refused: this domain has no receiving provider configured"
            );
            return Err(AppError::UnauthorizedReason(
                "this domain has no inbound receiver configured, so this delivery cannot be \
                 authenticated"
                    .into(),
            ));
        }
    }

    // Validate webhook — pass raw body to provider for signature check
    let provider = providers::inbound_provider_for(&provider_config);
    let signing_key_configured = provider_config
        .encrypted_webhook_key
        .as_deref()
        .map(|k| !k.is_empty())
        .unwrap_or(false);
    let inbound = provider.accept_inbound(&provider_config, &delivery.auth_body);

    let inbound = match inbound {
        Some(i) => i,
        None => {
            // `None` is the provider's "cannot validate this delivery" answer, and it has
            // exactly two causes. BOTH are refusals (kanban t_7f134e77):
            //   * a signing key IS configured for this domain and the payload did not authenticate
            //     — a missing or mismatched signature, or a stored key this deployment cannot open;
            //   * this domain has NO signing key configured at all.
            //
            // The signature is the only credential this endpoint has: Mailgun presents no session
            // and cannot carry an internal key, so a delivery that cannot be authenticated is
            // refused instead of processed. The branch that used to sit here reconstructed the
            // message from the raw parse for the second cause, which made an unarmed domain an
            // anonymous writer of contacts/tickets/events — any caller could name a mailbox on it
            // and create rows in that tenant (reproduced live 2026-10-11: 200 + one contact, one
            // ticket, one event). Fail CLOSED.
            // No key on this domain? The forward URL may carry the platform webhook token instead.
            if !signing_key_configured && !supplied_token.is_empty() {
                let token_ok = crate::mail_compliance::webhook::url_token_ok_for_inbound(
                    &state.db,
                    Some(&supplied_token),
                )
                .await;
                if !token_ok {
                    tracing::warn!(
                        recipient = %recipient_email,
                        "inbound webhook refused: no signing key on this domain and the supplied token did not match"
                    );
                    return Err(AppError::UnauthorizedReason(
                        "inbound webhook refused: the delivery could not be authenticated".into(),
                    ));
                }
                match provider.parse_unverified(&delivery.auth_body) {
                    Some(parsed) => {
                        tracing::info!(
                            recipient = %recipient_email,
                            "inbound delivery authenticated by the platform webhook token (no signing key on this domain)"
                        );
                        parsed
                    }
                    None => {
                        return Ok(Json(
                            json!({"received": false, "error": "could not read the delivery"}),
                        ));
                    }
                }
            } else {
                if signing_key_configured {
                    tracing::warn!(
                        recipient = %recipient_email,
                        "inbound webhook refused: the configured signing key did not validate"
                    );
                } else {
                    tracing::warn!(
                        recipient = %recipient_email,
                        "inbound webhook refused: no webhook signing key is configured for this domain, so the delivery cannot be authenticated"
                    );
                }
                return Err(AppError::UnauthorizedReason(
                    "inbound webhook refused: the delivery could not be authenticated".into(),
                ));
            }
        }
    };

    // Replay defence runs here: the signature has been verified, and NOTHING has been written yet.
    // The signed pair lives in the authenticated body (Mailgun covers timestamp + token, and both are
    // fields in every payload shape this receiver accepts), so it is read from the SAME bytes the
    // signature was verified over - never from a query string or a header a caller could vary.
    let signed_ts = form_field(&delivery.auth_body, "timestamp").unwrap_or_default();
    let signed_token = form_field(&delivery.auth_body, "token").unwrap_or_default();
    refuse_replay(&state, "mailgun", &signed_ts, &signed_token).await?;

    // ── REPLY-BY-EMAIL (David 2026-12-31) ────────────────────────────────────────────────────────
    // An agent answering a ticket notification from their own mail app. The address is
    // reply+<token>@<this workspace's domain>; the token names the ticket and the person it was
    // sent to. Reached only AFTER the signature and the replay check, so nothing here is
    // unauthenticated, and the token's workspace must be the one this domain belongs to.
    if let Some(token) = crate::helpdesk::reply_address::token_from_address(&recipient_email) {
        if let Some(target) = crate::helpdesk::reply_address::resolve(&state.db, &token).await? {
            if target.tenant_id == tenant_id {
                let mut tx = state.db.begin().await.map_err(AppError::Database)?;
                let threaded = crate::helpdesk::reply_address::thread_reply(
                    &mut tx,
                    target,
                    &token,
                    &inbound.from,
                    &inbound.body_plain,
                    inbound
                        .provider_message_id
                        .as_deref()
                        .or(inbound.message_id.as_deref())
                        .unwrap_or(""),
                    inbound.is_auto_generated,
                )
                .await
                .map_err(AppError::Database)?;
                tx.commit().await.map_err(AppError::Database)?;
                if let Some(number) = threaded {
                    tracing::info!(
                        ticket = %target.ticket_id,
                        number,
                        from = %inbound.from,
                        "reply-by-email: an agent's answer was written onto the ticket"
                    );
                    return Ok(Json(json!({
                        "received": true,
                        "threaded": true,
                        "ticket_number": number,
                    })));
                }
            }
        }
    }

    let is_spam = delivery
        .mailgun
        .as_ref()
        .map(|p| p.is_spam())
        .unwrap_or_else(|| {
            // Providers that do not speak Mailgun's fields still get the header check.
            let raw = String::from_utf8_lossy(&delivery.auth_body);
            raw.contains("X-Mailgun-Sflag") && raw.contains("Yes")
        });

    ingest_inbound(
        &state,
        Delivery {
            tenant_id,
            mailbox_id,
            recipient: recipient_email,
            inbound,
            is_spam,
            // The field Mailgun posts AND the parts the parser actually counted: a delivery that
            // carries a binary part is an attached delivery even when `attachment-count` is missing.
            has_attachments: delivery
                .mailgun
                .as_ref()
                .map(|p| p.has_attachments())
                .unwrap_or(false)
                || delivery.attachment_parts > 0,
            attachment_bytes: delivery.attachment_bytes,
            files: delivery.files,
            provider: "mailgun",
            from_display_name: delivery
                .mailgun
                .as_ref()
                .map(|p| p.sender.as_str())
                .and_then(display_name)
                .map(str::to_string),
        },
    )
    .await
}

/// The SendGrid Inbound Parse receiver, mounted by `main.rs` at `/api/v1/webhooks/sendgrid`.
///
/// A NAMED router rather than an inline `Router::new()` at the mount because both route censuses
/// (`scripts/route-census.py` and the `NESTS` table in `auth::route_policy`) follow
/// `.nest(prefix, module::fn())`. An inline router is invisible to them: its leaf was read as a
/// ROOT-level mount (`/inbound/:token`) and the real path never reached the allowlist check
/// (kanban t_f75da95f). Moving the identical routes into a function changes no behaviour — the
/// 25 MB `DefaultBodyLimit` still sits OUTSIDE the body-read deadline for the reason spelled out
/// at the mount in `main.rs`.
pub fn sendgrid_router(deadline: crate::body_deadline::BodyReadDeadline) -> axum::Router<AppState> {
    axum::Router::new()
        .route(
            "/inbound/:token",
            axum::routing::post(sendgrid_inbound).layer(axum::middleware::from_fn_with_state(
                deadline,
                crate::body_deadline::body_read_deadline_middleware,
            )),
        )
        .layer(axum::extract::DefaultBodyLimit::max(25 * 1024 * 1024))
}

/// Webhook handler for SendGrid Inbound Parse.
/// POST /api/v1/webhooks/sendgrid/inbound/:token
///
/// THE CREDENTIAL IS THE URL. SendGrid Inbound Parse signs nothing — there is no HMAC, no shared
/// secret and no signature header, so unlike Mailgun there is nothing to verify against a stored
/// key. Each domain therefore carries its own unguessable `inbound_token` (32 hex characters) and
/// the token in the path IS the authentication: the domain is resolved BY IT through a unique
/// index, so a post to an unknown token finds no domain and writes nothing. This is the same shape
/// the app already uses for `POST /api/webhook/{token}/{action}`, where the token identifies the
/// tenant and the handler answers 401 for an unknown one (kanban t_04db9228).
///
/// WHAT IT REFUSES, and why each refusal is a refusal rather than a 200:
///   * an unknown/empty token — there is no domain, so there is nothing this delivery can belong to;
///   * a domain whose RECEIVING provider is not SendGrid — the customer may well send through
///     SendGrid over SMTP, but receiving is a separate choice and this receiver answers only for
///     the domains that chose it;
///   * a delivery whose recipient belongs to a DIFFERENT domain — a valid token must not be a key
///     into another workspace's inbox, so the routed domain has to be the token's own domain.
pub async fn sendgrid_inbound(
    State(state): State<AppState>,
    Path(token): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<Json<serde_json::Value>> {
    let token = token.trim().to_string();
    if token.len() < 16 {
        tracing::warn!("sendgrid inbound refused: the token in the path is empty or too short");
        return Err(AppError::UnauthorizedReason(
            "inbound webhook refused: the delivery could not be authenticated".into(),
        ));
    }

    // The token resolves the domain. A unique index backs this lookup, so it is one indexed read,
    // not a scan over every tenant's rows.
    let found: Option<(Uuid, Uuid, String)> = sqlx::query_as(
        r#"SELECT id, tenant_id, domain FROM private_email_domains
            WHERE inbound_token = $1 LIMIT 1"#,
    )
    .bind(&token)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;

    let Some((domain_id, tenant_id, domain)) = found else {
        tracing::warn!("sendgrid inbound refused: no domain carries this token");
        return Err(AppError::UnauthorizedReason(
            "inbound webhook refused: the delivery could not be authenticated".into(),
        ));
    };

    let provider_config = load_provider_config(&state.db, domain_id, tenant_id)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to load provider config: {}", e)))?;

    if provider_config.receiver() != Some("sendgrid") {
        tracing::warn!(
            domain = %domain,
            "sendgrid inbound refused: this domain's receiving provider is not SendGrid"
        );
        return Err(AppError::UnauthorizedReason(format!(
            "{} does not receive mail through SendGrid — its receiving provider is {}",
            domain, provider_config.inbound_provider
        )));
    }

    // ── The multipart body ─────────────────────────────────────────────────────────────────────
    // Text fields are kept; a file part is COUNTED and its bytes are dropped (the inbox renders the
    // message, and buffering an attachment we never store is how a receiver runs out of memory).
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut files: Vec<attachments::InboundFile> = Vec::new();
    let mut attachment_parts: u32 = 0;
    let mut attachment_bytes: usize = 0;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                tracing::warn!(
                    domain = %domain,
                    error = %e,
                    "sendgrid inbound refused: the multipart body could not be read"
                );
                return Err(AppError::BadRequest(
                    "this receiver expects SendGrid's Inbound Parse multipart post".into(),
                ));
            }
        };
        let name = field.name().unwrap_or_default().to_string();
        let declared_name = field.file_name().unwrap_or_default().to_string();
        let declared_type = field.content_type().map(str::to_string);
        let content_id = field.headers().get("content-id").and_then(|v| {
            v.to_str()
                .ok()
                .map(|c| c.trim().trim_matches(['<', '>']).to_string())
                .filter(|c| !c.is_empty())
        });
        if field.file_name().is_some() || is_numbered_attachment_part(&name) {
            // The bytes are MEASURED (they count toward the account's storage figure) and now KEPT
            // (kanban t_f919924f, same rule as the Mailgun receiver).
            attachment_parts += 1;
            if let Ok(data) = field.bytes().await {
                attachment_bytes += data.len();
                let label = if declared_name.is_empty() {
                    name.as_str()
                } else {
                    declared_name.as_str()
                };
                files.push(attachments::InboundFile {
                    filename: attachments::safe_filename(label, attachment_parts as usize),
                    content_type: declared_type
                        .unwrap_or_else(|| "application/octet-stream".into()),
                    is_inline: content_id.is_some(),
                    content_id,
                    bytes: data.to_vec(),
                });
            }
            continue;
        }
        match field.text().await {
            Ok(value) => {
                if !name.is_empty() {
                    fields.push((name, value));
                }
            }
            Err(e) => {
                tracing::warn!(
                    domain = %domain,
                    field = %name,
                    error = %e,
                    "sendgrid inbound: one text field could not be read; the rest of the delivery stands"
                );
            }
        }
    }

    let payload = providers::sendgrid::SendGridInbound::new(fields, attachment_parts);
    let Some(inbound) = payload.accept(&provider_config) else {
        return Ok(Json(json!({
            "received": false,
            "error": "could not determine sender or recipient",
        })));
    };

    // ── Who is this mail FOR? ──────────────────────────────────────────────────────────────────
    let Some((routed_tenant, routed_domain, mailbox_id)) =
        route_recipient(&state, &inbound.to).await?
    else {
        return Ok(Json(
            json!({"received": false, "error": "no matching mailbox"}),
        ));
    };
    // A valid token must not be a key into ANOTHER workspace's inbox: the recipient has to belong to
    // the very domain the token names.
    if routed_domain != domain_id {
        tracing::warn!(
            domain = %domain,
            recipient = %inbound.to,
            "sendgrid inbound refused: the recipient does not belong to this token's domain"
        );
        return Ok(Json(json!({
            "received": false,
            "error": "no matching mailbox",
        })));
    }

    ingest_inbound(
        &state,
        Delivery {
            tenant_id: routed_tenant,
            mailbox_id,
            recipient: inbound.to.clone(),
            from_display_name: display_name(&inbound.from).map(str::to_string),
            is_spam: payload.is_spam(),
            has_attachments: payload.has_attachments() || !files.is_empty(),
            attachment_bytes,
            files,
            inbound,
            provider: "sendgrid",
        },
    )
    .await
}

/// Which tenant/domain/mailbox does this address belong to?
///
/// A created mailbox first; then the domain's catch-all, which accepts mail for addresses nobody
/// created (the MISC bucket, B211). Both paths store the message: a catch-all arrival used to be
/// answered "routed: catch_all" and then dropped, which is the same defect wearing a friendlier
/// sentence.
async fn route_recipient(
    state: &AppState,
    recipient_email: &str,
) -> Result<Option<(Uuid, Uuid, Option<Uuid>)>, AppError> {
    let mailbox = sqlx::query_as::<_, (Uuid, Uuid, Uuid)>(
        r#"
        SELECT id, tenant_id, domain_id
        FROM private_email_boxes
        WHERE lower(email_address) = lower($1) AND status = 'active'
        LIMIT 1
        "#,
    )
    .bind(recipient_email)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;

    match mailbox {
        Some((box_id, tenant, domain)) => Ok(Some((tenant, domain, Some(box_id)))),
        None => {
            let domain_part = recipient_email
                .rsplit('@')
                .next()
                .unwrap_or("")
                .to_lowercase();
            let catch_all = sqlx::query_as::<_, (Uuid, Uuid)>(
                r#"
                SELECT id, tenant_id FROM private_email_domains
                WHERE lower(domain) = $1 AND catch_all_enabled = true
                LIMIT 1
                "#,
            )
            .bind(&domain_part)
            .fetch_optional(&state.db)
            .await
            .map_err(AppError::Database)?;

            match catch_all {
                // Stored with no mailbox row, which is exactly what makes it MISC.
                Some((domain, tenant)) => {
                    // THE WITHDRAWAL ARM (kanban t_6b54961b). `catch_all_enabled` is the tenant's
                    // stored PREFERENCE, not the entitlement. Reading it here as if it were
                    // permission is why a workspace moved off a plan that sells catch-all (free,
                    // starter, or a past-due downgrade) kept accepting mail for every unmatched
                    // address, while a fresh PATCH on that same workspace was refused.
                    // The plan is asked AT THE MOMENT OF USE through the same helper the PATCH arm
                    // uses, so the two answers cannot disagree, and no plan writer (assign, update
                    // or cancel) has to remember to withdraw anything — a new writer cannot open a
                    // hole. The refusal is byte-identical to a domain with catch-all switched off,
                    // because a sender is not owed our billing state.
                    let plan_sells_catch_all =
                        feature_gate::catch_all_granted(&state.db, tenant).await?;
                    if feature_gate::catch_all_route(true, plan_sells_catch_all)
                        != feature_gate::CatchAllRoute::Route
                    {
                        tracing::warn!(
                            domain = %domain_part,
                            tenant = %tenant,
                            "catch-all delivery refused: this workspace's current plan does not \
                             sell catch-all, so its stored switch is not in force"
                        );
                        return Ok(None);
                    }
                    Ok(Some((tenant, domain, None)))
                }
                None => Ok(None),
            }
        }
    }
}

/// One authenticated delivery → a stored message, a contact, maybe a ticket, an event.
///
/// Shared by both receivers. The provider name is passed in, never guessed: it is written onto the
/// message row and into the event payload, so "which door did this arrive through" is answerable
/// months later.
pub(crate) async fn ingest_inbound(
    state: &AppState,
    d: Delivery,
) -> ApiResult<Json<serde_json::Value>> {
    let Delivery {
        tenant_id,
        mailbox_id,
        recipient,
        inbound,
        is_spam: provider_spam,
        has_attachments,
        attachment_bytes,
        mut files,
        provider,
        from_display_name,
    } = d;
    let provider_name = provider;

    // ── THE ACCOUNT'S OWN VERDICT (kanban t_c38041bf) ───────────────────────────────────────────
    // Read ONCE, before the row is stored, because the folder is decided at insert time. One
    // function answers it for both receivers and for every delivery; there is deliberately no
    // second copy in the ticket path. Precedence: an allow rule beats the provider's spam verdict
    // AND any block rule; a block rule files the message in Spam exactly as the provider-spam arm
    // below does — stored, visible, never dropped.
    let rule = spam_rules::evaluate(&state.db, tenant_id, &inbound.from).await?;
    let (is_spam, blocked_by) = match rule {
        spam_rules::Verdict::Allow => {
            if provider_spam {
                tracing::info!(
                    tenant = %tenant_id,
                    from = %inbound.from,
                    "an allow rule rescued a message the provider scored as spam"
                );
            }
            (false, None)
        }
        spam_rules::Verdict::Block(kind) => {
            tracing::info!(
                tenant = %tenant_id,
                from = %inbound.from,
                rule = kind,
                "an account rule filed this delivery in Spam"
            );
            (true, Some(kind))
        }
        spam_rules::Verdict::Provider => (provider_spam, None),
    };

    // A part the body draws in place is INLINE even when the delivery published no Content-ID:
    // Mailgun's own logo travels under the body's `cid:` reference, and that reference is the only
    // reliable signal on the inbound leg (kanban t_f919924f).
    for file in files.iter_mut() {
        if !file.is_inline {
            file.is_inline =
                attachments::looks_inline(&file.filename, inbound.body_html.as_deref());
        }
    }

    // ── WHAT CAN BE KEPT? (kanban t_0b3f3165) ──────────────────────────────────────────────────
    // Inbound MAIL is never refused and nothing is deleted. A file, though, must obey the ceilings
    // and the account's own allowance: a part over 10 MB, past 20 files, past 20 MB in one message,
    // or larger than the room the account has left is NOT stored. It leaves a notice row carrying
    // the reason, and only the kept bytes are added to the message's storage figure — so the meter,
    // the banner and the 100% refusal all read what is really stored.
    let mut kept_attachment_bytes = attachment_bytes;
    let mut skipped: Vec<attachments::SkippedFile> = Vec::new();
    if !files.is_empty() {
        let usage = crate::private_email::storage::usage(&state.db, tenant_id).await;
        let plan = attachments::plan_inbound(
            std::mem::take(&mut files),
            usage.used_bytes,
            usage.quota_bytes,
        );
        files = plan.keep;
        kept_attachment_bytes = plan.kept_bytes;
        skipped = plan.skipped;
        for item in &skipped {
            tracing::info!(
                tenant = %tenant_id,
                filename = %item.file.filename,
                bytes = item.file.bytes.len(),
                reason = %item.reason,
                "an arriving file was not stored; the message says why"
            );
        }
    } else if attachment_bytes > 0 {
        // The provider declared file parts but sent no binary body this receiver can read. Counting
        // bytes we do not store would inflate the meter, so the figure is zero and the delivery is
        // logged — the honest counterpart of the old "counted then dropped" defect.
        kept_attachment_bytes = 0;
        tracing::warn!(
            tenant = %tenant_id,
            declared_bytes = attachment_bytes,
            "inbound delivery declared attachments with no binary part; nothing stored or counted"
        );
    }

    // ── Step 3: store the message ITSELF ────────────────────────────────────────────────────────
    // One row per delivery, whatever the ticket toggle says. Idempotent on the sender's
    // Message-Id, so a provider retry cannot turn one email into two.
    let (message_id, message_created) = messages_handler::store_inbound(
        &state.db,
        &InboundMessage {
            tenant_id,
            mailbox_id,
            address: &recipient,
            from_address: &inbound.from,
            from_name: from_display_name.as_deref(),
            to_address: &inbound.to,
            cc_address: None,
            subject: &inbound.subject,
            body_plain: &inbound.body_plain,
            body_html: inbound.body_html.as_deref(),
            message_id: inbound
                .message_id
                .as_deref()
                .filter(|m| !m.trim().is_empty()),
            in_reply_to: inbound
                .in_reply_to
                .as_deref()
                .filter(|m| !m.trim().is_empty()),
            provider: provider_name,
            provider_message_id: inbound
                .provider_message_id
                .as_deref()
                .filter(|m| !m.trim().is_empty()),
            is_spam,
            has_attachments,
            attachment_bytes: kept_attachment_bytes,
            files: &files,
            skipped: &skipped,
        },
    )
    .await?;

    // ── STORAGE (B206, David 2026-11-11) ────────────────────────────────────────────────────────
    // A stored message is the only thing that moves the storage meter, so this is where a rung can
    // be crossed. The evaluation CLAIMS each of 50 / 75 / 99 once per month and queues ONE reminder
    // to the account owner; it never refuses the delivery and never deletes anything. It runs after
    // the row is committed and off the request path, so a slow mail queue can never delay or fail an
    // inbound delivery — the provider sees the same 200 it always did.
    if message_created {
        let db = state.db.clone();
        crate::tenant_context::spawn_scoped(async move {
            let rungs = crate::private_email::storage::evaluate_and_notify(&db, tenant_id).await;
            if !rungs.is_empty() {
                tracing::info!(tenant = %tenant_id, rungs = ?rungs, "storage reminder queued after an inbound delivery");
            }
        });
    }

    // Spam is filed, not answered: no contact, no ticket, no auto-reply. It is still a stored
    // message the user can see, restore and delete forever. `blocked_by` names the ACCOUNT rule
    // that filed it (`rule:block_sender` / `rule:block_domain`) and is absent when the provider
    // made the call, so the answer says which of the two happened.
    if is_spam {
        let mut body = json!({
            "received": true,
            "stored": message_created,
            "message_id": message_id,
            "folder": "spam",
            "provider": provider_name,
            "to": recipient,
        });
        if let Some(kind) = blocked_by {
            body["blocked_by"] = json!(format!("rule:{kind}"));
        }
        return Ok(Json(body));
    }

    // ── Step 4: find or create the contact ─────────────────────────────────────────────────────
    // The SAME predicate that decides a ticket decides whether this sender is a person worth
    // keeping: `helpdesk::junk::is_noise`, exactly as `helpdesk::ingest` calls it. Two different
    // acceptance rules on one message is what minted 13 machine / bulk senders as CRM contacts
    // (kanban t_a48c8797). Machine mail, a disposable mailbox, a fleet probe identity and a bulk
    // mailshot are STILL STORED exactly as before — only the contact row (and the contact-keyed
    // event below) is skipped, and the inbox can still turn any message into a ticket by hand.
    let own = {
        let mut tx = state.db.begin().await.map_err(AppError::Database)?;
        let list = crate::helpdesk::ingest::own_addresses(&mut tx, tenant_id).await?;
        let _ = tx.rollback().await;
        list
    };
    let machine_mail = crate::helpdesk::junk::is_noise(
        &inbound.subject,
        &inbound.from,
        &inbound.body_plain,
        inbound.is_auto_generated,
        &own,
    );
    let contact_id: Option<Uuid> = if machine_mail {
        None
    } else {
        match sqlx::query_as::<_, (Uuid,)>(
            "SELECT id FROM contacts WHERE tenant_id = $1 AND email = $2 LIMIT 1",
        )
        .bind(tenant_id)
        .bind(&inbound.from)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?
        {
            Some((id,)) => Some(id),
            None => {
                // WARM-ELIGIBILITY (kanban t_651d821d, G4): a first-time sender is a contact
                // created from an outside source. In shadow the answer is logged; in enforce a NO
                // skips the contact row — the message itself is STILL stored, because the mail is
                // not the contact.
                if let Some(sentence) = crate::consent_layer::warm_gate(
                    &state.db,
                    tenant_id,
                    Some(&inbound.from),
                    None,
                    "inbound-email",
                )
                .await
                {
                    tracing::info!(
                        tenant = %tenant_id,
                        "inbound email sender was not added as a contact: {sentence}"
                    );
                    None
                } else {
                    // Auto-create contact from inbound email.
                    //
                    // Two defects lived here and both made EVERY inbound email from an unknown sender a 500
                    // (the ticket never got created, which is why no ticket in this database had
                    // source='email'):
                    //   * `contacts` has no `name` column — the row is first_name/last_name;
                    //   * `ON CONFLICT (tenant_id, email)` cannot resolve against the REAL index, which is
                    //     partial (`idx_contacts_tenant_email ... WHERE email IS NOT NULL`), so it needs the
                    //     same predicate in the conflict target.
                    // `last_name` is NOT NULL without a default, so the empty string is deliberate.
                    // The id comes back via RETURNING: when two first-time sends from the same sender
                    // overlap, the loser's ON CONFLICT fires and its row is never inserted, so handing the
                    // minted uuid to the caller wrote an entity_id that exists in no contact row into
                    // `events` (proven live: 10 of 36 concurrent sends).
                    let local = inbound.from.split('@').next().unwrap_or(&inbound.from);
                    let mut parts = local.split_whitespace();
                    let first_name = parts.next().unwrap_or(local).to_string();
                    let last_name = parts.collect::<Vec<_>>().join(" ");
                    let new_id = Uuid::new_v4();
                    sqlx::query_scalar::<_, Uuid>(
                r#"
                INSERT INTO contacts (id, tenant_id, email, first_name, last_name, source, created_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, NULL, NOW(), NOW())
                ON CONFLICT (tenant_id, email) WHERE email IS NOT NULL
                DO UPDATE SET updated_at = NOW()
                RETURNING id
                "#,
            )
            .bind(new_id)
            .bind(tenant_id)
            .bind(&inbound.from)
            .bind(&first_name)
            .bind(&last_name)
            .fetch_one(&state.db)
            .await
            .map_err(AppError::Database)?
                    .into()
                }
            }
        }
    };

    // WHO WROTE TO US (kanban t_7da77ddf): a first-time sender becomes a contact with the one
    // source spelling, so "came in by inbound email" is a list rule. No Prospect marker here — an
    // inbound sender (including bulk senders) is a correspondent, not a lead.
    if let Some(cid) = contact_id {
        if let Err(e) =
            crate::contacts::source::record(&state.db, tenant_id, cid, "Inbound Email").await
        {
            tracing::warn!(error = %e, "inbound sender source could not be recorded");
        }
    }

    // ── Step 5: Support Ticket Routing ─────────────────────────────────
    // Mail ALWAYS arrives in the inbox and is tagged with the address it came to (step 3).
    // This decides only which messages ALSO become a ticket automatically, per
    // mailbox (private_email_boxes.creates_ticket, migration 125):
    //   support@ ships ON  - it is the work queue people write to for help
    //   the rest ship OFF  - they land in the inbox and can be converted by hand
    // The user can tick or untick any mailbox. The legacy single designated
    // support box is still honoured so an upgraded account keeps working.
    // A catch-all arrival has no mailbox row, so it never becomes a ticket by itself.
    let creates_ticket: Option<bool> = match mailbox_id {
        Some(box_id) => sqlx::query_scalar(
            "SELECT creates_ticket FROM private_email_boxes WHERE id = $1 AND tenant_id = $2",
        )
        .bind(box_id)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten(),
        None => None,
    };

    let legacy_support_box: Option<Uuid> = sqlx::query_scalar(
        "SELECT (settings->>'support_email_box_id')::uuid FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();

    let should_ticket = creates_ticket.unwrap_or(false)
        || legacy_support_box
            .map(|id| Some(id) == mailbox_id)
            .unwrap_or(false);

    // A provider RETRY must not mint a second ticket (kanban t_314db8c1).
    //
    // The message arm above already dedupes on the sender's Message-Id, so a retry stores nothing
    // new — but this arm used to run on `should_ticket` alone, so three correctly-signed deliveries
    // of ONE email produced 1 message row and 3 tickets in the work queue (live on 2026-11-11).
    // Mailgun retries whenever it does not see a 2xx, so that is a customer email landing in the
    // queue several times. `private_email_messages.ticket_id` is the record of "this email already
    // has a ticket": it is read and written under a row lock so two deliveries in flight at once
    // cannot both see NULL and both insert. The ticket that already exists is reused and reported.
    // Both ticketing arms are untouched: `private_email_boxes.creates_ticket` OR the legacy
    // `tenants.settings->>'support_email_box_id'` still decide `should_ticket`.
    let mut ticket_created: Option<Uuid> = None;
    if should_ticket {
        match open_ticket_for_message(&state.db, tenant_id, message_id, &inbound).await {
            Ok(id) => ticket_created = id,
            Err(e) => tracing::warn!(error = %e, "message stored, but creating its ticket failed"),
        }
    }

    // Create event for inbound email — once per EMAIL, not once per DELIVERY (kanban t_314db8c1).
    //
    // Everything in this block is a side effect of a genuinely new message: the `email_received`
    // event and the auto-reply rules. A provider retry re-delivers the same Message-Id, which
    // `store_inbound` dedupes (and the ticket arm above now reuses), so this block keys off
    // `message_created`. Without that, one customer email writes the same event several times and,
    // worse, sends the CUSTOMER an auto-reply for every retry.
    //
    // `events.title` is NOT NULL and the insert below used to omit it, so the whole webhook
    // answered 500 *after* the ticket had already been created — the caller (Mailgun / any
    // provider) sees a failure and RETRIES, which is how one email becomes several tickets. The
    // event is a side effect of a request that has already succeeded, so a failure here is
    // recorded and not escalated: the stored message is the contract, the event is bookkeeping.
    // Byte-safe preview: slicing a String at a byte index panics when the 500th byte lands inside
    // a multi-byte character (an accented name in the first paragraph is enough). `chars().take`
    // cannot.
    if message_created {
        // ── FLAWLESS FOLLOW-UP: a human answered, so STOP selling ─────────────────────────────────
        // Only on a genuinely NEW message (a provider retry is deduped by `store_inbound`, and
        // re-stopping on a retry would also re-run the reply trigger), and never for a machine
        // sender or an out-of-office auto-reply — those are not a person answering, and treating a
        // bounce report as a reply would silently end a real follow-up.
        let looks_automated = {
            let local = inbound
                .from
                .split('@')
                .next()
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let subject = inbound.subject.to_lowercase();
            matches!(
                local.as_str(),
                "mailer-daemon"
                    | "postmaster"
                    | "noreply"
                    | "no-reply"
                    | "donotreply"
                    | "do-not-reply"
                    | "bounces"
                    | "notifications"
            ) || subject.contains("out of office")
                || subject.contains("auto-reply")
                || subject.contains("automatic reply")
                || subject.contains("undeliverable")
                || subject.contains("delivery status notification")
        };
        if !looks_automated && inbound.from.contains('@') {
            match crate::campaigns::branch::stop_for_reply(&state.db, tenant_id, &inbound.from)
                .await
            {
                Ok(0) => {}
                Ok(n) => tracing::info!(
                    tenant = %tenant_id,
                    stopped = n,
                    "inbound reply: live campaign sequences stopped"
                ),
                Err(e) => tracing::warn!(
                    error = %e,
                    "inbound reply could not stop campaign sequences"
                ),
            }
        }

        // A HUMAN ANSWERED, SO A BEHAVIOUR LIST MUST MOVE (kanban t_d88caea0). "Replied in the last 30
        // days" and "last activity" are lists built on this exact row; they must not wait for somebody
        // to press Evaluate. Fire-and-forget: the receiver still acknowledges the provider on time.
        {
            let list_db = state.db.clone();
            crate::tenant_context::spawn_scoped(async move {
                crate::lists::evaluator::refresh_dynamic_lists(&list_db, tenant_id).await;
            });
        }

        // No contact → no contact-keyed event (kanban t_a48c8797). The stored message is the
        // record; the auto-reply arm below keeps behaving exactly as it did for machine senders.
        if let Some(contact_id) = contact_id {
            // A HUMAN ANSWERED = +20 (lead-scoring spec: "reply +20", reason "Replied to email").
            // Only a genuine, new, non-machine message reaches here; the message row id is the
            // idempotency key so one reply scores exactly once.
            if !looks_automated {
                let dedupe = format!("reply:{}:{}", contact_id, message_id);
                if let Err(e) = crate::scoring::engine::calculate_score_event(
                    &state.db,
                    tenant_id,
                    contact_id,
                    crate::scoring::engine::ScoreEvent {
                        event_type: "reply_received",
                        reason: None,
                        dedupe: Some(dedupe),
                    },
                )
                .await
                {
                    tracing::warn!(error = %e, "an inbound reply could not update the contact's score");
                }
            }
            // A HUMAN ANSWERED: stop the sales follow-ups for this contact, then fire the reply
            // triggers (kanban t_1f2acf89). Stop FIRST so the reply cannot stop what it starts.
            if !looks_automated {
                crate::automation::stop_rules::on_email_reply(
                    &state.db,
                    tenant_id,
                    contact_id,
                    &inbound.from,
                )
                .await;
            }
            let preview: String = inbound.body_plain.chars().take(500).collect();
            let event_payload = serde_json::json!({
                "from": inbound.from,
                "to": inbound.to,
                "subject": inbound.subject,
                "body_preview": preview,
                "message_id": inbound.message_id,
                "in_reply_to": inbound.in_reply_to,
                "provider_message_id": inbound.provider_message_id,
                "provider": provider_name,
                "message_row_id": message_id,
                "ticket_id": ticket_created,
            });
            let event_title = if inbound.subject.trim().is_empty() {
                "(no subject)".to_string()
            } else {
                inbound.subject.clone()
            };
            if let Err(e) = sqlx::query(
            r#"
            INSERT INTO events (id, tenant_id, title, source, event_type, entity_type, entity_id, payload, created_at)
            VALUES (gen_random_uuid(), $1, $2, 'private_email', 'email_received', 'contact', $3, $4, NOW())
            "#,
        )
        .bind(tenant_id)
        .bind(&event_title)
        .bind(contact_id)
        .bind(&event_payload)
        .execute(&state.db)
        .await
        {
            tracing::warn!(error = %e, "inbound email processed, but recording the event failed");
        }

            // KEYWORD REPLY TRIGGERS (kanban t_95b5125d): a person's reply can apply a tag, move the
            // deal and return a canned answer ("reply SAMPLE"). Only a genuine, new, human message
            // reaches here — the receiver's machine-mail filter ran above.
            crate::growth::capture::on_inbound(
                &state.db,
                tenant_id,
                contact_id,
                &inbound.subject,
                &inbound.body_plain,
            )
            .await;
        }

        // Fire auto-reply rules
        super::auto_reply_handler::maybe_fire_auto_reply(
            &state.db,
            tenant_id,
            "always",
            "",
            &inbound.from,
            inbound.is_auto_generated,
        )
        .await;
    }

    Ok(Json(json!({
        "received": true,
        "stored": message_created,
        "message_id": message_id,
        "to": recipient,
        "is_ticket": ticket_created.is_some(),
        "provider": provider_name,
        "ticket_id": ticket_created,
        "from": inbound.from,
        "subject": inbound.subject,
    })))
}

/// Open ONE ticket for a stored inbound message, however many times the provider delivers it.
///
/// Returns the message's ticket id either way: the ticket that already existed on a retry, or the
/// one opened on this delivery. The read and the write happen in one transaction with the message
/// row locked (`FOR UPDATE`), so two simultaneous deliveries of the same Message-Id serialise on
/// that row: the first opens the ticket and links it, the second sees a non-NULL `ticket_id` and
/// reuses it. Checking without the lock would leave exactly the race that a provider's retry storm
/// produces — both callers read NULL, both insert, and the duplicate comes back.
///
/// A delivery with no stored row at all (`message_id` nil: no Message-Id header, nothing matched)
/// still opens its ticket — that is the pre-fix behaviour, there is simply nothing to link it to.
async fn open_ticket_for_message(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    message_id: Uuid,
    inbound: &InboundEmail,
) -> Result<Option<Uuid>, AppError> {
    let mut tx = db.begin().await.map_err(AppError::Database)?;

    let stored_ticket: Option<Option<Uuid>> = if message_id == Uuid::nil() {
        None
    } else {
        sqlx::query_scalar(
            "SELECT ticket_id FROM private_email_messages
              WHERE id = $1 AND tenant_id = $2
                FOR UPDATE",
        )
        .bind(message_id)
        .bind(tenant_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(AppError::Database)?
    };

    if let Some(Some(ticket_id)) = stored_ticket {
        // A retry of an email that already opened a ticket. Nothing to write, nothing to link.
        tx.rollback().await.map_err(AppError::Database)?;
        tracing::info!(
            tenant = %tenant_id,
            message = %message_id,
            ticket = %ticket_id,
            "provider re-delivered an email that already has a ticket; reusing it"
        );
        return Ok(Some(ticket_id));
    }

    // ONE CONVERSATION, ONE TICKET (David, 2026-11-14). Everything about deciding whether this mail is a
    // new question or the next message on an existing ticket lives in `helpdesk::ingest`: thread by the
    // mail headers, then by the subject token, and keep machine mail out of the queue. It runs inside
    // this transaction, so the ticket, its first message and the link to the stored mail commit together.
    let stored = if message_id == Uuid::nil() {
        None
    } else {
        Some(message_id)
    };
    let outcome =
        crate::helpdesk::ingest::ingest_inbound(&mut tx, tenant_id, inbound, stored).await?;
    let Some(ticket_id) = outcome.ticket_id() else {
        // Machine mail: stored, linked to nothing, and no work created for a person.
        if message_id != Uuid::nil() {
            sqlx::query(
                "UPDATE private_email_messages SET is_ticket = false, updated_at = NOW()
                  WHERE id = $1 AND tenant_id = $2",
            )
            .bind(message_id)
            .bind(tenant_id)
            .execute(&mut *tx)
            .await
            .map_err(AppError::Database)?;
        }
        tx.commit().await.map_err(AppError::Database)?;
        return Ok(None);
    };

    if message_id != Uuid::nil() {
        // Same statement as `messages_handler::link_ticket`, inside this transaction so the ticket,
        // the link and the flag commit together or not at all.
        sqlx::query(
            "UPDATE private_email_messages
                SET ticket_id = $3, is_ticket = true, updated_at = NOW()
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(message_id)
        .bind(tenant_id)
        .bind(ticket_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;
    }

    tx.commit().await.map_err(AppError::Database)?;

    // REPLY-BY-EMAIL (David 2026-12-31): tell the person who owns this ticket by EMAIL, with a
    // Reply-To address that brings their answer back onto this ticket.
    if let crate::helpdesk::ingest::IngestOutcome::Created { number, .. }
    | crate::helpdesk::ingest::IngestOutcome::Appended { number, .. } = outcome
    {
        let _ = crate::helpdesk::reply_address::email_the_agent(
            db,
            tenant_id,
            ticket_id,
            number,
            &inbound.subject,
            &inbound.from,
        )
        .await;
    }

    Ok(Some(ticket_id))
}

/// `"David Giraudy <david@x.com>"` -> `Some("David Giraudy")`.
fn display_name(raw: &str) -> Option<&str> {
    let start = raw.find('<')?;
    let name = raw[..start].trim().trim_matches('"');
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// Is this multipart field name one of Mailgun's file parts (`attachment-1`, `attachment-2`, …)?
///
/// The digits are required: `attachment-count` is the TEXT field that says how many files there
/// are, and treating it as a file would add a phantom attachment to every delivery.
fn is_numbered_attachment_part(name: &str) -> bool {
    name.strip_prefix("attachment-")
        .map(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or(false)
}

fn extract_email(raw: &str) -> String {
    if let Some(start) = raw.find('<') {
        if let Some(end) = raw[start..].find('>') {
            return raw[start + 1..start + end].trim().to_lowercase();
        }
    }
    raw.trim().to_lowercase()
}

/// One inbound delivery, parsed from whichever shape it arrived in.
///
/// WHY THIS EXISTS (kanban t_237e3005): Mailgun posts a plain message as
/// `application/x-www-form-urlencoded`, but a message that CARRIES ANY BINARY MIME PART — an
/// invoice, a signed agreement, or this app's own embedded signature logo — is posted as
/// `multipart/form-data`. The handler used to take `body: String`, so axum refused the multipart
/// shape with `400 Request body didn't contain valid UTF-8` before any of our code ran: the mail
/// was lost at the door, the sender was told "Sent", and nothing was logged.
struct ParsedDelivery {
    sender: String,
    recipient: String,
    /// The bytes the provider's signature verifier reads. For urlencoded/JSON this is the raw body
    /// unchanged; for multipart it is a canonical urlencoded form rebuilt from the TEXT fields only.
    /// Mailgun's HMAC covers `timestamp + token`, and both are fields in every shape, so the binary
    /// parts never have to be UTF-8 for the delivery to authenticate.
    auth_body: Vec<u8>,
    /// Mailgun's own field set (spam verdict, attachment count, display name). `None` for the JSON
    /// shapes other providers use, exactly as before.
    mailgun: Option<MailgunInbound>,
    /// File parts the parser actually counted, and the bytes they carried.
    attachment_parts: u32,
    attachment_bytes: usize,
    /// The parts themselves, carried through to the message row (kanban t_f919924f).
    files: Vec<attachments::InboundFile>,
}

/// Read the request into a [`ParsedDelivery`], choosing the parser by CONTENT TYPE.
async fn read_delivery(request: Request) -> Result<ParsedDelivery, AppError> {
    let is_multipart = request
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.trim_start()
                .to_ascii_lowercase()
                .starts_with("multipart/form-data")
        })
        .unwrap_or(false);

    if is_multipart {
        let (fields, files, attachment_bytes) = multipart_text_fields(request).await?;
        // Re-encode the TEXT fields as the urlencoded form that `accept_inbound` already speaks, so
        // signature validation and field parsing stay in ONE place (`providers::mailgun`) instead of
        // growing a second, weaker copy for the multipart shape.
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (name, value) in &fields {
            serializer.append_pair(name, value);
        }
        let auth_body = serializer.finish().into_bytes();
        let text = String::from_utf8_lossy(&auth_body).to_string();
        let mailgun = serde_urlencoded::from_str::<MailgunInbound>(&text).ok();
        let (sender, recipient) = match &mailgun {
            Some(p) => (extract_email(&p.sender), extract_email(&p.recipient)),
            None => {
                let (sender, recipient, _) = try_parse_inbound(&text);
                (sender, recipient)
            }
        };
        return Ok(ParsedDelivery {
            sender,
            recipient,
            auth_body,
            mailgun,
            attachment_parts: files.len() as u32,
            attachment_bytes,
            files,
        });
    }

    // Everything else keeps the shape it has always had. Lossy UTF-8 rather than a refusal: a body
    // that will not decode cannot authenticate, and it is answered with the same `received: false`
    // as any other unreadable delivery instead of a 400 that a provider retries for hours.
    let bytes = Bytes::from_request(request, &())
        .await
        .map_err(|rejection| {
            tracing::warn!(
                status = %rejection.status(),
                "inbound webhook refused: the delivery body could not be read"
            );
            AppError::BadRequest(format!(
                "the delivery body could not be read: {}",
                rejection.body_text()
            ))
        })?;
    let text = String::from_utf8_lossy(&bytes).to_string();
    let (sender, recipient, mailgun) = try_parse_inbound(&text);
    Ok(ParsedDelivery {
        sender,
        recipient,
        auth_body: bytes.to_vec(),
        mailgun,
        attachment_parts: 0,
        attachment_bytes: 0,
        files: Vec::new(),
    })
}

/// Walk a `multipart/form-data` delivery: keep the TEXT fields and KEEP the file parts (kanban
/// t_f919924f — they used to be counted and dropped). A field that cannot be read is logged and
/// skipped — the rest of the delivery stands, which is how the SendGrid receiver behaves too.
async fn multipart_text_fields(
    request: Request,
) -> Result<(Vec<(String, String)>, Vec<attachments::InboundFile>, usize), AppError> {
    // `()` is the extractor state: neither extractor reads it (both take their body limit from the
    // request's own `DefaultBodyLimit` extension), and naming the empty state is what lets this
    // parser be unit-tested without an `AppState`.
    let mut multipart = Multipart::from_request(request, &())
        .await
        .map_err(|rejection| {
            tracing::warn!(
                status = %rejection.status(),
                "inbound webhook refused: the multipart delivery could not be parsed"
            );
            AppError::BadRequest(format!(
                "this receiver expects Mailgun's multipart delivery: {}",
                rejection.body_text()
            ))
        })?;

    let mut fields: Vec<(String, String)> = Vec::new();
    let mut files: Vec<attachments::InboundFile> = Vec::new();
    let mut attachment_parts: u32 = 0;
    let mut attachment_bytes: usize = 0;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "inbound webhook refused: the multipart delivery could not be read"
                );
                return Err(AppError::BadRequest(format!(
                    "the multipart delivery could not be read: {}",
                    e.body_text()
                )));
            }
        };
        let name = field.name().unwrap_or_default().to_string();
        // Mailgun names file parts `attachment-1`, `attachment-2`, … and also fills them with a
        // server-side filename; either signal means "this part is a file, not a field". The DIGITS
        // matter: `attachment-count` is a TEXT field and counting it as a file would report one
        // attachment too many on every delivery (caught by the unit test below).
        let is_file = field.file_name().is_some() || is_numbered_attachment_part(&name);
        let declared_name = field.file_name().unwrap_or_default().to_string();
        let declared_type = field.content_type().map(str::to_string);
        let content_id = field.headers().get("content-id").and_then(|v| {
            v.to_str()
                .ok()
                .map(|c| c.trim().trim_matches(['<', '>']).to_string())
                .filter(|c| !c.is_empty())
        });
        match field.bytes().await {
            Ok(data) => {
                if is_file {
                    attachment_parts += 1;
                    attachment_bytes += data.len();
                    let label = if declared_name.is_empty() {
                        name.as_str()
                    } else {
                        declared_name.as_str()
                    };
                    files.push(attachments::InboundFile {
                        filename: attachments::safe_filename(label, attachment_parts as usize),
                        content_type: declared_type
                            .unwrap_or_else(|| "application/octet-stream".into()),
                        is_inline: content_id.is_some(),
                        content_id,
                        bytes: data.to_vec(),
                    });
                } else if !name.is_empty() {
                    fields.push((name, String::from_utf8_lossy(&data).into_owned()));
                }
            }
            Err(e) => {
                tracing::warn!(
                    field = %name,
                    error = %e,
                    "inbound webhook: one multipart field could not be read; the rest of the delivery stands"
                );
            }
        }
    }
    Ok((fields, files, attachment_bytes))
}

/// Attempt to parse the inbound webhook body from the JSON shapes other providers use.
/// Returns (sender, recipient, optional_mailgun_payload).
fn try_parse_inbound(body: &str) -> (String, String, Option<MailgunInbound>) {
    // Attempt 1: Mailgun form-urlencoded
    if let Ok(payload) = serde_urlencoded::from_str::<MailgunInbound>(body) {
        let sender = extract_email(&payload.sender);
        let recipient = extract_email(&payload.recipient);
        if !sender.is_empty() && !recipient.is_empty() {
            return (sender, recipient, Some(payload));
        }
    }
    // Attempt 2: JSON body (SES SNS, Postmark, custom providers)
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(body) {
        let recipient = json
            .get("recipient")
            .or_else(|| json.get("to"))
            .or_else(|| json.get("mail").and_then(|m| m.get("recipient")))
            .and_then(|v| v.as_str())
            .map(extract_email)
            .unwrap_or_default();
        let sender = json
            .get("sender")
            .or_else(|| json.get("from"))
            .or_else(|| json.get("mail").and_then(|m| m.get("sender")))
            .and_then(|v| v.as_str())
            .map(extract_email)
            .unwrap_or_default();
        if !sender.is_empty() && !recipient.is_empty() {
            return (sender, recipient, None);
        }
    }
    (String::new(), String::new(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_email_unwraps_a_display_name() {
        assert_eq!(
            extract_email("David Giraudy <David@Example.COM>"),
            "david@example.com"
        );
        assert_eq!(extract_email("  INFO@x.com "), "info@x.com");
    }

    #[test]
    fn display_name_is_read_from_the_sender_header() {
        assert_eq!(
            display_name("David Giraudy <david@x.com>"),
            Some("David Giraudy")
        );
        assert_eq!(display_name("david@x.com"), None);
        assert_eq!(display_name("<david@x.com>"), None);
    }

    #[test]
    fn the_contact_gate_is_the_helpdesk_predicate() {
        // Step 4 no longer has a private rule: a bounce DSN, a no-reply robot and a disposable
        // mailbox are the same answers the ticket decision gives, so the two arms cannot disagree.
        let own: &[String] = &["support@ourhelpdesk.com".to_string()];
        for (from, subject, body) in [
            (
                "bounces-180158782-3752652062@ha.d.sender-sib.com",
                "Delivery status notification",
                "",
            ),
            ("postmaster@zaarhub.com", "CoreSwift mail check", ""),
            ("no-reply@swiftsoftware.net", "Your receipt", ""),
            (
                "someone@mailinator.com",
                "Hello there",
                "Here is what I wanted to share.",
            ),
        ] {
            assert!(
                crate::helpdesk::junk::is_noise(subject, from, body, false, own),
                "{from} must not mint a contact"
            );
        }
        // A person asking for help still mints one.
        assert!(!crate::helpdesk::junk::is_noise(
            "Where is my order?",
            "dana@acme.com",
            "It never arrived.",
            false,
            own,
        ));
    }

    #[test]
    fn spam_is_read_from_mailguns_sflag() {
        let mut p = MailgunInbound {
            sender: String::new(),
            recipient: String::new(),
            subject: String::new(),
            body_plain: String::new(),
            body_html: String::new(),
            message_id: String::new(),
            in_reply_to: String::new(),
            stripped_text: String::new(),
            timestamp: String::new(),
            token: String::new(),
            signature: String::new(),
            sflag: "Yes".into(),
            message_headers: String::new(),
            attachment_count: String::new(),
        };
        assert!(p.is_spam());
        p.sflag = "No".into();
        assert!(!p.is_spam());
        p.message_headers = r#"[["X-Mailgun-Sflag","Yes"]]"#.into();
        assert!(p.is_spam());
    }

    // ── The shape that used to be destroyed at the door (kanban t_237e3005) ─────────────────────

    fn multipart_field(out: &mut Vec<u8>, boundary: &str, name: &str, value: &str) {
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }

    fn multipart_file(out: &mut Vec<u8>, boundary: &str, name: &str, filename: &str, bytes: &[u8]) {
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; \
                 filename=\"{filename}\"\r\nContent-Type: image/png\r\n\r\n"
            )
            .as_bytes(),
        );
        out.extend_from_slice(bytes);
        out.extend_from_slice(b"\r\n");
    }

    /// A genuine Mailgun multipart delivery: the text fields it posts plus one BINARY part whose
    /// bytes are not valid UTF-8. Before the fix this request never reached the handler at all —
    /// axum refused the `String` extractor with 400 and the mail was lost.
    fn mailgun_multipart_body(boundary: &str, png: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        multipart_field(&mut out, boundary, "sender", "David <david@example.com>");
        multipart_field(
            &mut out,
            boundary,
            "recipient",
            "Box <box@mail.example.com>",
        );
        multipart_field(&mut out, boundary, "subject", "Invoice attached");
        multipart_field(&mut out, boundary, "body-plain", "hello with a logo");
        multipart_field(&mut out, boundary, "body-html", "<p>hello with a logo</p>");
        multipart_field(
            &mut out,
            boundary,
            "message-headers",
            r#"[["Message-Id","<m1@x>"]]"#,
        );
        multipart_field(&mut out, boundary, "attachment-count", "1");
        multipart_field(&mut out, boundary, "timestamp", "1700000000");
        multipart_field(&mut out, boundary, "token", "abc123");
        multipart_field(&mut out, boundary, "signature", "deadbeef");
        multipart_file(&mut out, boundary, "attachment-1", "logo.png", png);
        out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        out
    }

    fn delivery_request(content_type: &str, body: Vec<u8>) -> Request {
        Request::builder()
            .method("POST")
            .header(CONTENT_TYPE, content_type)
            .body(axum::body::Body::from(body))
            .expect("a hand-built request")
    }

    #[tokio::test]
    async fn a_multipart_delivery_with_a_binary_part_parses_instead_of_being_refused() {
        let boundary = "cs-probe-boundary";
        let png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff, 0xfe, 0x00, 0x7f,
        ];
        let request = delivery_request(
            &format!("multipart/form-data; boundary={boundary}"),
            mailgun_multipart_body(boundary, &png),
        );

        let parsed = read_delivery(request)
            .await
            .expect("a multipart delivery must be parsed, not refused");

        assert_eq!(parsed.sender, "david@example.com");
        assert_eq!(parsed.recipient, "box@mail.example.com");
        assert_eq!(parsed.attachment_parts, 1);
        assert_eq!(parsed.attachment_bytes, png.len());
        let payload = parsed.mailgun.as_ref().expect("Mailgun's own fields");
        // The signature covers timestamp+token, so both must survive the re-encoding untouched.
        assert_eq!(payload.timestamp, "1700000000");
        assert_eq!(payload.token, "abc123");
        assert_eq!(payload.signature, "deadbeef");
        assert_eq!(payload.body_plain, "hello with a logo");
        assert_eq!(payload.subject, "Invoice attached");
        assert!(payload.has_attachments());
    }

    #[tokio::test]
    async fn a_multipart_delivery_with_no_file_still_parses_its_fields() {
        let boundary = "cs-plain-boundary";
        let mut body = Vec::new();
        multipart_field(&mut body, boundary, "sender", "david@example.com");
        multipart_field(&mut body, boundary, "recipient", "box@mail.example.com");
        multipart_field(&mut body, boundary, "body-plain", "no attachment here");
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

        let parsed = read_delivery(delivery_request(
            &format!("multipart/form-data; boundary={boundary}"),
            body,
        ))
        .await
        .expect("multipart without a file must parse");
        assert_eq!(parsed.attachment_parts, 0);
        assert_eq!(parsed.attachment_bytes, 0);
        assert_eq!(
            parsed.mailgun.as_ref().map(|p| p.body_plain.as_str()),
            Some("no attachment here")
        );
    }

    #[tokio::test]
    async fn a_urlencoded_delivery_is_handed_to_the_verifier_byte_for_byte() {
        // The plain shape must be UNCHANGED: the provider's verifier reads the caller's own bytes,
        // not a re-encoding of them.
        let body = "sender=david%40example.com&recipient=box%40mail.example.com&subject=Hi\
                    &body-plain=hello+there&timestamp=1&token=t&signature=s";
        let parsed = read_delivery(delivery_request(
            "application/x-www-form-urlencoded",
            body.as_bytes().to_vec(),
        ))
        .await
        .expect("the form shape must keep working");

        assert_eq!(parsed.sender, "david@example.com");
        assert_eq!(parsed.recipient, "box@mail.example.com");
        assert_eq!(parsed.auth_body, body.as_bytes());
        assert_eq!(parsed.attachment_parts, 0);
        assert_eq!(parsed.attachment_bytes, 0);
        assert_eq!(
            parsed.mailgun.as_ref().map(|p| p.body_plain.as_str()),
            Some("hello there")
        );
    }
}

#[cfg(test)]
mod replay_guard_tests {
    use super::{form_field, percent_decode, replay_window_secs, timestamp_is_fresh};

    /// Criterion 3, the stale arm: a timestamp outside the window is refused. Server clock only.
    #[test]
    fn a_timestamp_outside_the_window_is_stale() {
        let now = 1_800_000_000;
        assert!(timestamp_is_fresh(now, now, 300));
        assert!(timestamp_is_fresh(now - 299, now, 300));
        assert!(!timestamp_is_fresh(now - 301, now, 300));
        // A delivery from the future is equally refused: a skew check is not one-directional.
        assert!(!timestamp_is_fresh(now + 301, now, 300));
    }

    /// The window is configurable, and a nonsense value cannot widen it to "always fresh".
    #[test]
    fn the_window_comes_from_the_environment_and_refuses_nonsense() {
        assert_eq!(replay_window_secs(), 300);
        std::env::set_var("INBOUND_WEBHOOK_MAX_SKEW_SECS", "120");
        assert_eq!(replay_window_secs(), 120);
        std::env::set_var("INBOUND_WEBHOOK_MAX_SKEW_SECS", "0");
        assert_eq!(replay_window_secs(), 300, "zero must not mean no limit");
        std::env::set_var("INBOUND_WEBHOOK_MAX_SKEW_SECS", "not-a-number");
        assert_eq!(replay_window_secs(), 300);
        std::env::remove_var("INBOUND_WEBHOOK_MAX_SKEW_SECS");
    }

    /// The signed pair is read from the bytes the signature covered, and percent-decoding survives.
    #[test]
    fn the_signed_pair_is_read_from_the_authenticated_body() {
        let body = b"sender=a%40b.test&timestamp=1800000000&token=abc%2Fdef&signature=zz";
        assert_eq!(form_field(body, "timestamp").as_deref(), Some("1800000000"));
        assert_eq!(form_field(body, "token").as_deref(), Some("abc/def"));
        assert_eq!(form_field(body, "signature").as_deref(), Some("zz"));
        assert_eq!(form_field(body, "absent"), None);
        assert_eq!(percent_decode("a+b%21"), "a b!");
        // A malformed escape is left exactly as written rather than silently rewritten.
        assert_eq!(percent_decode("100%zz"), "100%zz");
    }
}
