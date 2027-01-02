//! Mailgun email provider — send via REST API, receive via webhook.

use crate::private_email::providers::{
    EmailProvider, InboundEmail, InlineImage, OutgoingAttachment, ProviderConfig, SendResult,
};
use async_trait::async_trait;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

pub struct MailgunProvider;

/// Assemble a `multipart/form-data` body carrying the text fields plus ONE inline image.
///
/// Hand-built rather than via reqwest's `multipart` feature so the part NAME (`inline`), the FILENAME
/// (which becomes the Content-ID) and the `Content-Type` are exactly the three things Mailgun's API
/// documents for an inline image — and so no extra crate feature is compiled in for one call site.
fn multipart_body(
    fields: &[(String, String)],
    image: Option<&InlineImage>,
    attachments: &[OutgoingAttachment],
    boundary: &str,
) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, value) in fields {
        out.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n")
                .as_bytes(),
        );
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if let Some(image) = image {
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"inline\"; filename=\"{}\"\r\n\
                 Content-Type: {}\r\n\r\n",
                header_filename(&image.content_id),
                header_filename(&image.content_type)
            )
            .as_bytes(),
        );
        out.extend_from_slice(&image.bytes);
        out.extend_from_slice(b"\r\n");
    }
    // A real attachment is Mailgun's `attachment` part: the recipient's client offers it as a file,
    // never drawn in the body. The filename/type go in the part headers, so two files with the same
    // bytes but different names stay distinct (kanban t_f919924f).
    for file in attachments {
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"attachment\"; filename=\"{}\"\r\n\
                 Content-Type: {}\r\n\r\n",
                header_filename(&file.filename),
                header_filename(&file.content_type)
            )
            .as_bytes(),
        );
        out.extend_from_slice(&file.bytes);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    out
}

/// A value placed inside a MIME part header: no CR/LF (header injection), no quote that would end
/// the filename early, and never empty.
fn header_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | '\\'))
        .collect();
    if cleaned.trim().is_empty() {
        "attachment".to_string()
    } else {
        cleaned
    }
}

#[async_trait]
impl EmailProvider for MailgunProvider {
    fn name(&self) -> &'static str {
        "mailgun"
    }

    #[allow(clippy::too_many_arguments)]
    async fn send(
        &self,
        config: &ProviderConfig,
        from: &str,
        to: &str,
        cc: &[String],
        bcc: &[String],
        subject: &str,
        body_text: &str,
        body_html: &str,
        inline: Option<&InlineImage>,
        attachments: &[OutgoingAttachment],
        in_reply_to: Option<&str>,
        // See the trait: opt-out headers ride on this send when present.
        unsubscribe_url: Option<&str>,
    ) -> SendResult {
        // THE MAIL STOP reaches THIS leaf too. Measured 2026-11-20: with the switch set in
        // `communications::providers::deliver`, a private-email send still went out — because this provider
        // talks to Mailgun directly and never passes through that function. One switch, every leaf.
        if crate::communications::providers::mail_sending_paused() {
            tracing::warn!(to = %to, "SENDING PAUSED by EMAIL_SENDING_PAUSED — private-email send refused");
            return SendResult {
                success: false,
                provider_message_id: None,
                provider_status: None,
                error: Some(
                    "Sending is paused for this deployment (EMAIL_SENDING_PAUSED): no mail leaves until it \
                     is switched off."
                        .into(),
                ),
            };
        }

        let api_key = match &config.encrypted_api_key {
            // `secret_box::open` is the app-wide reader (enc:v1:, the older prefixless ciphertext,
            // or a legacy plaintext row) and never fails, so an empty result means "this deployment
            // cannot read the stored credential". That must be REPORTED — never sent as an empty
            // Basic-auth password (t_45772522).
            Some(k) => match crate::secret_box::open(config.tenant_id, k) {
                key if key.trim().is_empty() => {
                    return SendResult {
                        success: false,
                        provider_message_id: None,
                        provider_status: None,
                        error: Some(format!(
                            "Stored API key for domain {} cannot be read by this deployment — \
                             re-add the domain with a valid key",
                            config.domain_id
                        )),
                    }
                }
                key => key,
            },
            None => {
                return SendResult {
                    success: false,
                    provider_message_id: None,
                    provider_status: None,
                    error: Some("Mailgun API key not configured".into()),
                }
            }
        };

        let base_url = if config.region.as_deref() == Some("eu") {
            "https://api.eu.mailgun.net"
        } else {
            "https://api.mailgun.net"
        };

        let mut form: Vec<(String, String)> = vec![
            ("from".into(), from.to_string()),
            ("to".into(), to.to_string()),
            ("subject".into(), subject.to_string()),
            ("text".into(), body_text.to_string()),
            ("html".into(), body_html.to_string()),
        ];

        if let Some(ref reply_to) = in_reply_to {
            form.push(("h:In-Reply-To".into(), reply_to.to_string()));
            if let Some(url) = unsubscribe_url {
                // RFC 2369 + RFC 8058: the visible link is in the footer; these headers are what a mailbox
                // provider uses to draw its own one-click button.
                form.push(("h:List-Unsubscribe".into(), format!("<{url}>")));
                form.push((
                    "h:List-Unsubscribe-Post".into(),
                    "List-Unsubscribe=One-Click".to_string(),
                ));
            }
        }
        // Cc is visible to everyone; Bcc is sent as Mailgun's own `bcc` field so those addresses
        // never appear in the delivered headers.
        if !cc.is_empty() {
            form.push(("cc".into(), cc.join(",")));
        }
        if !bcc.is_empty() {
            form.push(("bcc".into(), bcc.join(",")));
        }

        let client = reqwest::Client::new();
        let url = format!("{}/v3/{}/messages", base_url, config.domain);

        // NO inline image: the form-urlencoded body is what this provider has always taken.
        // WITH one: a multipart body is required, and Mailgun publishes the part under
        // `inline` with the Content-ID derived from the FILENAME — which is why the HTML's
        // `cid:` reference and this part's filename are the same string. The body is assembled by
        // hand instead of via reqwest's `multipart` feature: it is 20 lines, needs no extra crate
        // feature, and pins the exact part name, filename and Content-Type Mailgun documents.
        // NO inline image and NO attachments: the form-urlencoded body is what this provider has
        // always taken. Otherwise a multipart body is required (kanban t_b671a0f7 / t_f919924f).
        let request = if inline.is_none() && attachments.is_empty() {
            client
                .post(&url)
                .basic_auth("api", Some(&api_key))
                .form(&form)
        } else {
            let boundary = format!("cs-{}", Uuid::new_v4().simple());
            let body = multipart_body(&form, inline, attachments, &boundary);
            client
                .post(&url)
                .basic_auth("api", Some(&api_key))
                .header(
                    reqwest::header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(body)
        };

        match request
            .timeout(std::time::Duration::from_secs(30))
            .send()
            .await
        {
            Ok(resp) => {
                if resp.status().is_success() {
                    // Try to extract message ID from response
                    let body = resp.text().await.unwrap_or_default();
                    let msg_id = serde_json::from_str::<serde_json::Value>(&body)
                        .ok()
                        .and_then(|v| {
                            v.get("id")
                                .and_then(|id| id.as_str())
                                .map(|s| s.to_string())
                        });
                    SendResult {
                        success: true,
                        provider_message_id: msg_id,
                        provider_status: None,
                        error: None,
                    }
                } else {
                    // A non-2xx is the provider REFUSING the message — the credential is not
                    // authorized to send from this From domain, the domain is disabled, etc. The
                    // status is kept so the caller can name it (never a bare 500, kanban t_173142cf).
                    let status = resp.status();
                    let body = resp.text().await.unwrap_or_default();
                    let detail = if body.trim().is_empty() {
                        status.canonical_reason().unwrap_or("refused").to_string()
                    } else {
                        body.trim().to_string()
                    };
                    SendResult {
                        success: false,
                        provider_message_id: None,
                        provider_status: Some(status.as_u16()),
                        error: Some(detail),
                    }
                }
            }
            Err(e) => SendResult {
                success: false,
                provider_message_id: None,
                provider_status: None,
                error: Some(format!("Mailgun request failed: {}", e)),
            },
        }
    }

    fn accept_inbound(&self, config: &ProviderConfig, body: &[u8]) -> Option<InboundEmail> {
        // Parse form-urlencoded Mailgun webhook
        let body_str = std::str::from_utf8(body).ok()?;
        let params: Vec<(String, String)> = url::form_urlencoded::parse(body_str.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();

        let get = |key: &str| -> Option<String> {
            params
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };

        // The signature is this receiver's ONLY credential (kanban t_7f134e77): a domain with no
        // signing key configured cannot authenticate a delivery, so NOTHING is accepted from it.
        // The previous `if let Some(..)` read "no key" as "nothing to check" and returned the parsed
        // message, which made an unarmed domain an anonymous writer of contacts/tickets/events —
        // reproduced live 2026-10-11 (HTTP 200 with one row in each of the three tables, no
        // credential presented). Fail CLOSED here for the missing key, exactly as for a bad
        // signature or a key that is configured but cannot be opened by this deployment
        // (t_45772522 fixed that second half).
        let encrypted_key = match config.encrypted_webhook_key.as_deref() {
            Some(k) if !k.is_empty() => k,
            _ => {
                tracing::warn!(
                    tenant = %config.tenant_id,
                    "inbound webhook refused: no signing key is configured for this domain"
                );
                return None;
            }
        };
        let signing_key = crate::secret_box::open(config.tenant_id, encrypted_key);
        if signing_key.trim().is_empty() {
            tracing::error!(
                tenant = %config.tenant_id,
                "inbound webhook signing key cannot be read — the signature cannot be validated"
            );
            return None;
        }
        let token = get("token").unwrap_or_default();
        let timestamp = get("timestamp").unwrap_or_default();
        let signature = get("signature").unwrap_or_default();

        // Validate: HMAC-SHA256(signing_key, timestamp + token) == signature
        let mut mac = HmacSha256::new_from_slice(signing_key.as_bytes()).ok()?;
        mac.update(format!("{}{}", timestamp, token).as_bytes());
        let expected = hex::encode(mac.finalize().into_bytes());
        if !constant_time_eq(expected.as_bytes(), signature.as_bytes()) {
            return None; // Signature mismatch
        }

        // The signature held: read the message.
        parse_fields(&get)
    }

    /// Parse a delivery that was authenticated by SOMETHING ELSE — today, the platform webhook token
    /// carried in the forward URL. It exists for exactly one case: a domain with NO signing key
    /// configured, where the HMAC arm has nothing to check against (the provider's signing key is
    /// account-wide and only visible in its dashboard). It never overrides a configured key: the
    /// handler calls it only when `encrypted_webhook_key` is absent or empty, so a domain that HAS a
    /// key keeps the signature as its only credential.
    fn parse_unverified(&self, body: &[u8]) -> Option<InboundEmail> {
        let body_str = std::str::from_utf8(body).ok()?;
        let params: Vec<(String, String)> = url::form_urlencoded::parse(body_str.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let get = move |key: &str| -> Option<String> {
            params
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };
        parse_fields(&get)
    }
}

/// Turn the provider's form fields into the normalized message. Shared by the signature arm and the
/// token arm so the two can never read a delivery differently.
fn parse_fields(get: &dyn Fn(&str) -> Option<String>) -> Option<InboundEmail> {
    let sender = get("sender").unwrap_or_default();
    let recipient = get("recipient").unwrap_or_default();
    let subject = get("subject").unwrap_or_default();
    let body_plain = get("body-plain")
        .or_else(|| get("stripped-text"))
        .unwrap_or_default();
    let body_html = get("body-html");
    let message_id = get("Message-Id");
    let in_reply_to = get("In-Reply-To");

    // THE PERSON WHO WROTE IN IS THE `From` HEADER, NOT THE ENVELOPE SENDER (measured 2026-11-20).
    // A provider that relays a message rewrites its envelope sender to a bounce address
    // (`bounce+<hash>@<its domain>`), and reading the envelope meant the inbox showed that machine
    // address instead of the customer's, a reply went to the bounce address, and the message was then
    // classified machine-generated so no ticket was ever opened for it. The header is what the human
    // sent; the envelope is only a fallback when no header was posted.
    let header_from = get("message-headers")
        .and_then(|raw| {
            serde_json::from_str::<Vec<(String, String)>>(&raw)
                .ok()
                .and_then(|hdrs| {
                    hdrs.into_iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("from"))
                        .map(|(_, v)| v)
                })
        })
        .unwrap_or_default();
    // Precedence: the `From` header (what the human sent) -> the provider's own `from` field (which is
    // the same header, already parsed for us) -> the envelope sender. The envelope is LAST because a
    // relaying provider rewrites it to `bounce+<hash>@<its domain>`, and reading that as the customer
    // both mislabels the message and trips the machine-generated check, so no ticket is opened.
    let from_field = get("from").unwrap_or_default();
    let from = if !header_from.trim().is_empty() {
        extract_email_address(&header_from)
    } else if !from_field.trim().is_empty() {
        extract_email_address(&from_field)
    } else {
        extract_email_address(&sender)
    };
    let to = extract_email_address(&recipient);

    if from.is_empty() || to.is_empty() {
        return None;
    }

    let header_block = get("message-headers").unwrap_or_default();
    Some(InboundEmail {
        from: from.clone(),
        to,
        subject,
        body_plain,
        body_html,
        message_id,
        in_reply_to,
        provider_message_id: get("Message-Id"),
        // The brake on the auto-reply engine: a machine-written message (an out-of-office, a
        // bounce report, a mailing list) is never answered by one of ours.
        is_auto_generated: super::machine_generated_from_json(&header_block),
        // People vs Automated (kanban item 2, 2027-01-01): a separate, named, display-only verdict.
        automated_reason: super::automated_classification_from_json(&header_block, &from),
    })
}

/// Extract bare email address from "Name <email>" format.
///
/// THE `>` SEARCH MUST START AT THE `<` (measured live 2026-11-28). It used to be
/// `raw.find('>')`, i.e. from the beginning of the header, so any display name carrying a
/// closing angle before the address — `"Sales > Orders" <sales@example.com>`, or any of the
/// obfuscated names spammers send — gave an end offset BEFORE the start and the slice
/// panicked: `byte range starts at 18 but ends at 7`. A panic here is a LOST message (the
/// delivery is answered with a dropped connection, so the provider retries into the same
/// panic), and it is exactly the inbound mail path a customer cannot see failing. Proved
/// live on production: a token-authenticated delivery with such a name left no row at all.
fn extract_email_address(raw: &str) -> String {
    if let Some(start) = raw.find('<') {
        if let Some(end) = raw[start..].find('>') {
            return raw[start + 1..start + end].trim().to_lowercase();
        }
    }
    raw.trim().to_lowercase()
}

/// Constant-time comparison for signature validation.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> InlineImage {
        InlineImage {
            content_id: "coreswift-logo.png".into(),
            content_type: "image/png".into(),
            bytes: vec![0x89, b'P', b'N', b'G', 1, 2, 3],
        }
    }

    #[test]
    fn a_real_attachment_is_its_own_named_part() {
        // kanban t_f919924f: the file the customer attached must not be sent as an inline image.
        let fields = vec![("html".to_string(), "<p>invoice attached</p>".into())];
        let files = vec![OutgoingAttachment {
            filename: "march invoice.pdf".into(),
            content_type: "application/pdf".into(),
            bytes: b"%PDF-1.4 fake".to_vec(),
        }];
        let body = multipart_body(&fields, None, &files, "cs-boundary");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"attachment\"; filename=\"march invoice.pdf\""));
        assert!(text.contains("Content-Type: application/pdf"));
        assert!(body
            .windows(b"%PDF-1.4 fake".len())
            .any(|w| w == b"%PDF-1.4 fake"));
        assert!(!text.contains("name=\"inline\""));
    }

    #[test]
    fn a_filename_cannot_inject_a_header() {
        let files = vec![OutgoingAttachment {
            filename: "a\"b\r\nBcc: x@example.com".into(),
            content_type: "text/plain".into(),
            bytes: b"x".to_vec(),
        }];
        let body = multipart_body(&[], None, &files, "cs-boundary");
        let text = String::from_utf8_lossy(&body);
        // The dangerous shape is a NEW header line; inside the quoted filename the text is inert.
        assert!(!text.contains("\r\nBcc:"), "{text}");
        assert!(!text.contains('\n') || text.matches('\n').count() == text.matches("\r\n").count());
    }

    #[test]
    fn the_inline_part_carries_the_filename_that_becomes_the_content_id() {
        let fields = vec![(
            "html".to_string(),
            "<img src=\"cid:coreswift-logo.png\">".into(),
        )];
        let body = multipart_body(&fields, Some(&image()), &[], "cs-boundary");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"inline\"; filename=\"coreswift-logo.png\""));
        assert!(text.contains("Content-Type: image/png"));
        // The bytes are carried verbatim, after the part headers.
        assert!(body
            .windows(7)
            .any(|w| w == [0x89, b'P', b'N', b'G', 1, 2, 3]));
        // The text fields are present and the body is terminated.
        assert!(text.contains("name=\"html\""));
        assert!(text.trim_end().ends_with("--cs-boundary--"));
    }

    #[test]
    fn a_display_name_carrying_a_closing_angle_before_the_address_does_not_panic() {
        // Measured live 2026-11-28: this exact shape panicked the receiver at
        // `byte range starts at 18 but ends at 7` and the message was never stored.
        assert_eq!(
            extract_email_address("\"Sales > Orders\" <sales@example.com>"),
            "sales@example.com"
        );
        assert_eq!(
            extract_email_address("\"Ops > Support\" <probe@example.invalid>"),
            "probe@example.invalid"
        );
        // The same shape in the two other positions a header can put it.
        assert_eq!(extract_email_address(">relay< a@b.com>"), "a@b.com");
        assert_eq!(extract_email_address("<a@b.com> trailing >"), "a@b.com");
    }

    #[test]
    fn a_plain_address_and_a_display_name_still_parse() {
        assert_eq!(
            extract_email_address("info@example.com"),
            "info@example.com"
        );
        assert_eq!(
            extract_email_address("David Giraudy <David@Example.COM>"),
            "david@example.com"
        );
        // Nothing usable: empty rather than a panic, so the caller refuses the delivery.
        assert_eq!(extract_email_address("<>"), "");
    }
}
