//! BROADCAST — send one message, once, to a list or to everyone carrying a tag (David, 2026-11-26).
//!
//! This did not exist. What the product had was a single-recipient message (`POST
//! /api/communications/messages`, one `to` address) and *campaigns*, which are drip sequences: steps carry
//! a `delay_days` and enrolment is one contact at a time. So "mail this list once" had no door — the nearest
//! trick was a zero-delay campaign step and enrolling people individually.
//!
//! HOW IT SENDS, and why it is not a new send path: a broadcast RESOLVES its audience and **enqueues one
//! `outbound_messages` row per recipient**, then the worker delivers them. Every gate therefore applies
//! unchanged — the per-account suppression list, the opt-out footer, the one-click headers, the platform
//! mail pause, the transport each workspace actually has, and the delivery log a later provider event is
//! attributed against. A second sender would have to re-earn all of that, and would drift.
//!
//! THE AUDIENCE IS RESOLVED ONCE, AT SEND TIME, and the answer is reported per reason:
//!   - a list (`list_id`) and/or a tag (by id or name) — the union of both when both are given;
//!   - someone with no email address cannot be mailed: counted, never silently dropped;
//!   - a duplicate address is mailed once (two contacts, one inbox);
//!   - an address this account was asked to stop mailing is SKIPPED and named as such — the worker would
//!     refuse it anyway, but a broadcast that reports them as "sent" is a lie the operator would act on.

use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct Audience {
    /// A saved list (`lists.id`). Membership is read now, not when the broadcast was written.
    #[serde(default)]
    pub list_id: Option<Uuid>,
    /// A tag by id...
    #[serde(default)]
    pub tag_id: Option<Uuid>,
    /// ...or by name, because the console shows names and an id is not something a person types.
    #[serde(default)]
    pub tag: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BroadcastRequest {
    pub subject: String,
    pub body: String,
    #[serde(flatten)]
    pub audience: Audience,
    /// False (default) = resolve and report only. True = enqueue for the worker.
    #[serde(default)]
    pub send: bool,
    /// Which signature this broadcast carries (kanban t_f88afff0). Omitted = the workspace default,
    /// per the ONE resolution rule (automation → broadcast → default). A name that is not on this
    /// workspace falls back rather than failing the send.
    #[serde(default)]
    pub signature_id: Option<Uuid>,
    /// The From address THIS broadcast sends as (kanban t_198daf74). Omitted = the list's own saved
    /// sender when the audience is a list, else the workspace identity. Must sit on a verified sending
    /// domain of this workspace (or be one of its mailboxes), else the request is refused 4xx naming
    /// the domain.
    #[serde(default)]
    pub from_address: Option<String>,
    /// The From display name ("David Giraudy, Publisher, Boca Luxe Ledger"). Omitted = the list's.
    #[serde(default)]
    pub from_name: Option<String>,
}

/// The From identity ONE broadcast sends as, plus the audience's own names for the merge tokens
/// (kanban t_198daf74).
struct BroadcastSender {
    choice: crate::sender_identity::SenderChoice,
    /// `{{list.name}}` — the list's own name, when the audience carries one.
    list_name: Option<String>,
    /// `{{publication}}` — the newsletter publication bound to that list, else its own name.
    publication: Option<String>,
    /// `request` | `list` | `workspace` — what the screen badges.
    source: &'static str,
}

/// Resolve the sender + audience names for one broadcast request: the REQUEST's own From choice, else
/// the LIST's saved sender, else the workspace identity — the same chain shape as the signature pick.
/// Both halves go through the ONE writer validator (`sender_identity::clean_address`), so an
/// unverified domain is a 4xx that NAMES the domain, before anything is queued.
async fn broadcast_sender(
    s: &AppState,
    t: Uuid,
    r: &BroadcastRequest,
) -> Result<BroadcastSender, AppError> {
    let list: Option<(String, Option<String>, Option<String>)> =
        match r.audience.list_id {
            Some(id) => sqlx::query_as(
                "SELECT name, from_address, from_name FROM lists WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(t)
            .fetch_optional(&s.db)
            .await?,
            None => None,
        };
    let (list_name, list_address, list_from_name) = match list {
        Some((n, a, f)) => (Some(n), a, f),
        None => (None, None, None),
    };
    let from_address = match r.from_address.as_deref().or(list_address.as_deref()) {
        Some(raw) => crate::sender_identity::clean_address(&s.db, t, raw).await?,
        None => None,
    };
    let from_name = match r.from_name.as_deref().or(list_from_name.as_deref()) {
        Some(raw) => {
            let cleaned = crate::sender_identity::clean_name(raw)?;
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        }
        None => None,
    };
    // {{publication}} is the newsletter publication bound to this list (`newsletter_public_lists`);
    // a list with no newsletter row falls back to its own name, so one Publisher signature still
    // names the audience it is going to.
    let publication = match (&list_name, r.audience.list_id) {
        (Some(n), Some(id)) => {
            let p: Option<String> = sqlx::query_scalar(
                "SELECT publication FROM newsletter_public_lists                   WHERE tenant_id = $1 AND list_id = $2 AND disabled_at IS NULL",
            )
            .bind(t)
            .bind(id)
            .fetch_optional(&s.db)
            .await?;
            Some(
                p.map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| n.clone()),
            )
        }
        _ => None,
    };
    let request_named = r.from_address.is_some() || r.from_name.is_some();
    let list_named = list_address.is_some() || list_from_name.is_some();
    let source = if request_named {
        "request"
    } else if list_named {
        "list"
    } else {
        "workspace"
    };
    Ok(BroadcastSender {
        choice: crate::sender_identity::SenderChoice {
            from_address,
            from_name,
        },
        list_name,
        publication,
        source,
    })
}

/// The extra merge variables one broadcast carries beside the Business Profile: the list's own name
/// and its publication (kanban t_198daf74).
fn sender_vars(sender: &BroadcastSender) -> Value {
    let mut extra = serde_json::Map::new();
    if let Some(name) = &sender.list_name {
        extra.insert("list.name".to_string(), json!(name));
    }
    if let Some(pubn) = &sender.publication {
        extra.insert("publication".to_string(), json!(pubn));
    }
    Value::Object(extra)
}

/// The From identity as the screen reports it.
fn sender_json(sender: &BroadcastSender) -> Value {
    json!({
        "from_address": sender.choice.from_address,
        "from_name": sender.choice.from_name,
        "source": sender.source,
    })
}

/// One resolved audience, with the reasons people were left out.
struct Resolved {
    recipients: Vec<(Uuid, String)>,
    no_address: i64,
    suppressed: Vec<(String, String)>,
    /// Addresses that are present but NOT mail-able (CEO, 2026-11-27: "preview counts the literal string
    /// not-an-email as would_send"). Presence was never the test; validity is.
    invalid: Vec<String>,
    duplicates: i64,
}

/// Is this address actually mail-able? Presence in an `email` column was the old test, and it let the
/// literal string "not-an-email" through as `would_send`. Deliberately conservative and syntax-only -
/// deliverability is the provider's verdict, not ours - but it refuses the shapes that can only bounce:
/// no `@`, more than one, an empty local part, a domain with no dot, spaces, leading/trailing dots.
fn is_mailable_address(email: &str) -> bool {
    let e = email.trim();
    if e.is_empty() || e.len() > 254 || e.contains(char::is_whitespace) {
        return false;
    }
    let mut parts = e.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if local.is_empty() || local.len() > 64 || local.starts_with('.') || local.ends_with('.') {
        return false;
    }
    if domain.len() < 3
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
    {
        return false;
    }
    domain
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
}

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// Resolve the audience for one account. Never trusts an id: a list or tag belonging to somebody else is
/// simply not in the query, so it resolves to nobody rather than to their contacts.
async fn resolve(s: &AppState, t: Uuid, a: &Audience) -> Result<Resolved, AppError> {
    if a.list_id.is_none() && a.tag_id.is_none() && a.tag.as_deref().unwrap_or("").trim().is_empty()
    {
        return Err(AppError::BadRequest(
            "choose who this goes to: a list, or a tag".into(),
        ));
    }

    // A nil uuid is not an audience: it used to resolve to nobody and answer 200 with would_send 0,
    // which reads as "your audience is empty" when the caller actually sent a bad id.
    if a.list_id == Some(Uuid::nil()) {
        return Err(AppError::NotFound(
            "that list is not on this account".into(),
        ));
    }
    if a.tag_id == Some(Uuid::nil()) {
        return Err(AppError::NotFound("that tag is not on this account".into()));
    }
    if let Some(list_id) = a.list_id {
        let exists: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM lists WHERE id = $1 AND tenant_id = $2")
                .bind(list_id)
                .bind(t)
                .fetch_optional(&s.db)
                .await?;
        if exists.is_none() {
            return Err(AppError::NotFound(
                "that list is not on this account".into(),
            ));
        }
    }

    let tag_id: Option<Uuid> = match (a.tag_id, a.tag.as_deref()) {
        (Some(id), _) => Some(id),
        (None, Some(name)) if !name.trim().is_empty() => {
            let found: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM tags WHERE tenant_id = $1 AND lower(name) = lower($2)",
            )
            .bind(t)
            .bind(name.trim())
            .fetch_optional(&s.db)
            .await?;
            Some(
                found
                    .ok_or_else(|| AppError::NotFound("that tag is not on this account".into()))?,
            )
        }
        _ => None,
    };

    // The union of list membership and tag assignment; DISTINCT because somebody on both must be mailed once.
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        r#"SELECT DISTINCT c.id, c.email
             FROM contacts c
            WHERE c.tenant_id = $1
              AND c.email IS NOT NULL AND btrim(c.email) <> ''
              AND (
                    ($2::uuid IS NOT NULL AND EXISTS (
                        SELECT 1 FROM list_members m
                         WHERE m.list_id = $2 AND m.contact_id = c.id AND m.tenant_id = $1))
                 OR ($3::uuid IS NOT NULL AND EXISTS (
                        SELECT 1 FROM tag_assignments ta
                         WHERE ta.tag_id = $3 AND ta.entity_type = 'contact'
                           AND ta.entity_id = c.id AND ta.tenant_id = $1))
              )"#,
    )
    .bind(t)
    .bind(a.list_id)
    .bind(tag_id)
    .fetch_all(&s.db)
    .await?;

    // Who in the audience has no address at all. Counted as its own verdict rather than folded into "0".
    let no_address: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(DISTINCT c.id)
             FROM contacts c
            WHERE c.tenant_id = $1
              AND (c.email IS NULL OR btrim(c.email) = '')
              AND (
                    ($2::uuid IS NOT NULL AND EXISTS (
                        SELECT 1 FROM list_members m
                         WHERE m.list_id = $2 AND m.contact_id = c.id AND m.tenant_id = $1))
                 OR ($3::uuid IS NOT NULL AND EXISTS (
                        SELECT 1 FROM tag_assignments ta
                         WHERE ta.tag_id = $3 AND ta.entity_type = 'contact'
                           AND ta.entity_id = c.id AND ta.tenant_id = $1))
              )"#,
    )
    .bind(t)
    .bind(a.list_id)
    .bind(tag_id)
    .fetch_one(&s.db)
    .await?;

    let mut seen = std::collections::HashSet::new();
    let mut duplicates = 0i64;
    let mut unique: Vec<(Uuid, String)> = Vec::new();
    for (id, email) in rows {
        let key = email.trim().to_ascii_lowercase();
        if seen.insert(key) {
            unique.push((id, email.trim().to_string()));
        } else {
            duplicates += 1;
        }
    }

    // PER-LIST NEWSLETTER OPT-OUTS (kanban t_a332b4b2): a reader who left ONE city newsletter is
    // suppressed for THAT newsletter's audience only — the other cities and every other list still
    // reach them. The opt-out rows are keyed on the list, so the audience has to name one: either
    // the audience's own list, or the newsletter list its tag belongs to.
    let mut newsletter_list_ids: Vec<Uuid> = Vec::new();
    if let Some(lid) = a.list_id {
        newsletter_list_ids.push(lid);
    }
    if let Some(tid) = tag_id {
        let mapped: Vec<Uuid> = sqlx::query_scalar(
            "SELECT n.list_id FROM newsletter_public_lists n
               JOIN tags t ON t.tenant_id = n.tenant_id AND lower(t.name) = lower(n.tag_name)
              WHERE n.tenant_id = $1 AND t.id = $2",
        )
        .bind(t)
        .bind(tid)
        .fetch_all(&s.db)
        .await
        .unwrap_or_default();
        newsletter_list_ids.extend(mapped);
    }
    let opted_out =
        crate::newsletter_public::list_opt_out_addresses(&s.db, t, &newsletter_list_ids).await;

    // The suppression list, read through the ONE compliance module: the reason a person opted out is what
    // the operator needs to see, not a bare count.
    let mut recipients = Vec::with_capacity(unique.len());
    let mut suppressed = Vec::new();
    let mut invalid = Vec::new();
    unique.retain(|(_, email)| {
        if is_mailable_address(email) {
            true
        } else {
            invalid.push(email.clone());
            false
        }
    });
    for (id, email) in unique {
        // Left THIS newsletter list: not mailed for this audience, with the reason named.
        if opted_out.contains(&email.trim().to_ascii_lowercase()) {
            suppressed.push((email, "unsubscribed from this newsletter list".to_string()));
            continue;
        }
        // NEVER MESSAGE A BID CONTACT (kanban t_60eb93ed, Card 17): the address of a contact
        // connected to a government bid is not in this audience, and the reason is named in the
        // suppressed list the preview prints.
        if let Some(why) = crate::bids::service::messaging_block_for_address(&s.db, t, &email).await
        {
            suppressed.push((email, why));
            continue;
        }
        // Their own choice on the preferences page (audit gap 12.8).
        if crate::milestones::service::email_marketing_refused_for(&s.db, t, &email).await? {
            suppressed.push((email, "turned off in their message preferences".to_string()));
            continue;
        }
        // THE CLASS MATTERS: a broadcast is a campaign, and only the stoppable classes are refused. A
        // transaction receipt is not blocked by a marketing opt-out, and this must not pretend otherwise.
        match crate::mail_compliance::suppression(&s.db, t, &email, "campaign").await {
            Some(reason) => suppressed.push((email, reason)),
            None => recipients.push((id, email)),
        }
    }

    Ok(Resolved {
        recipients,
        no_address,
        suppressed,
        invalid,
        duplicates,
    })
}

/// POST /api/broadcasts/preview — how many would be mailed, and who would not, before anything is sent.
pub async fn preview(
    State(s): State<AppState>,
    axum::Extension(c): axum::Extension<Claims>,
    Json(r): Json<BroadcastRequest>,
) -> ApiResult<Json<Value>> {
    let t = tenant_of(&c)?;
    let res = resolve(&s, t, &r.audience).await?;
    // A GREEN ZERO WITH NO REASON IS THE DEFECT THIS CLOSES. When nothing can be mailed the caller gets
    // the sentence that says why, not a bare 0 they have to interpret.
    let empty_reason = if res.recipients.is_empty() {
        json!("nobody in this audience can be mailed")
    } else {
        Value::Null
    };
    // What the message will actually say: the body rendered against the Business Profile (the ONE
    // source of business/contact tokens) and the signature the chain resolves to. `{{list.name}}` and
    // `{{publication}}` come from the audience itself (kanban t_198daf74).
    let sender = broadcast_sender(&s, t, &r).await?;
    let vars = crate::merge_tokens::build_vars(&s.db, t, None, &sender_vars(&sender)).await;
    let value = vars.to_value();
    let (rendered_body, unresolved) = crate::merge_tokens::render(&r.body, &value);
    let sig_row = crate::signatures::resolve_chain(&s.db, t, None, r.signature_id)
        .await
        .map_err(AppError::Database)?;
    let signature = match sig_row {
        Some(row) => {
            let logo = crate::signatures::url_logo(&s.db, t).await;
            let rendered = crate::signatures::render_one(&s.db, t, &row, None, logo).await;
            json!({
                "id": row.id,
                "name": row.name,
                "html": rendered.html,
                "unresolved": rendered.unresolved,
            })
        }
        None => Value::Null,
    };
    Ok(Json(json!({
        "would_send": res.recipients.len(),
        "signature": signature,
        // The From identity this broadcast would send as (kanban t_198daf74): the same resolution the
        // queue writes into `outbound_messages.from_address/from_name`.
        "sender": sender_json(&sender),
        "rendered_body": rendered_body,
        "unresolved_tokens": unresolved,
        "no_address": res.no_address,
        "suppressed": res.suppressed.len(),
        "suppressed_examples": res.suppressed.iter().take(5)
            .map(|(e, why)| json!({"email": e, "reason": why})).collect::<Vec<_>>(),
        // Same bucket the send path refuses, counted the same way, so preview and send cannot disagree.
        "invalid": res.invalid.len(),
        "invalid_examples": res.invalid.iter().take(5).collect::<Vec<_>>(),
        "duplicate_addresses": res.duplicates,
        "sample": res.recipients.iter().take(5).map(|(_, e)| e.clone()).collect::<Vec<_>>(),
        "audience_empty_reason": empty_reason,
    })))
}

/// POST /api/broadcasts — resolve, enqueue one message per recipient, and report exactly what happened.
///
/// `send: false` (or omitted) is a preview: nothing is written. The two shapes are the same request so the
/// screen cannot preview one audience and send another.
pub async fn send(
    State(s): State<AppState>,
    axum::Extension(c): axum::Extension<Claims>,
    Json(r): Json<BroadcastRequest>,
) -> ApiResult<Json<Value>> {
    let t = tenant_of(&c)?;
    let subject = r.subject.trim().to_string();
    let body = r.body.trim().to_string();
    if !r.send {
        return preview(State(s), axum::Extension(c), Json(r)).await;
    }
    if subject.is_empty() {
        return Err(AppError::BadRequest("a broadcast needs a subject".into()));
    }
    if body.is_empty() {
        return Err(AppError::BadRequest("a broadcast needs a body".into()));
    }

    let res = resolve(&s, t, &r.audience).await?;
    if res.recipients.is_empty() {
        return Err(AppError::BadRequest(
            "nobody in that audience can be mailed — check the list, the tag, and whether the addresses were opted out"
                .into(),
        ));
    }

    // ── THE MESSAGE EACH RECIPIENT ACTUALLY GETS (kanban t_f88afff0) ─────────────────────────────
    // The body and the signature are rendered PER RECIPIENT so `{{contact.first_name}}` is that
    // person and `{{business.phone}}` is the ONE Business Profile number. The business half is built
    // once; only the contact keys change inside the loop.
    let sender = broadcast_sender(&s, t, &r).await?;
    let base_vars = crate::merge_tokens::build_vars(&s.db, t, None, &sender_vars(&sender)).await;
    let base = base_vars.to_value();
    let sig_row = crate::signatures::resolve_chain(&s.db, t, None, r.signature_id)
        .await
        .map_err(AppError::Database)?;
    let sig_logo = match &sig_row {
        Some(row) if row.show_logo => crate::signatures::url_logo(&s.db, t).await,
        _ => None,
    };
    let mut unresolved_all: Vec<String> = Vec::new();
    let mut queued = 0i64;

    for (contact_id, email) in &res.recipients {
        let contact = crate::merge_tokens::ContactVars::load(&s.db, t, *contact_id).await;
        let vars = crate::merge_tokens::Vars::from_value(&base);
        let vars = match contact.as_ref() {
            Some(c) => vars.with_contact(c),
            None => vars,
        };
        let value = vars.to_value();
        let (subject_r, mut unresolved) = crate::merge_tokens::render(&subject, &value);
        let (body_r, body_unresolved) = crate::merge_tokens::render(&body, &value);
        unresolved.extend(body_unresolved);

        let signature_html = match &sig_row {
            Some(row) => {
                let rendered = crate::signatures::render_one_with_vars(
                    &s.db,
                    t,
                    row,
                    &value,
                    sig_logo.clone(),
                )
                .await;
                unresolved.extend(rendered.unresolved.clone());
                rendered.html
            }
            None => String::new(),
        };
        unresolved.sort();
        unresolved.dedup();
        for u in &unresolved {
            if !unresolved_all.contains(u) {
                unresolved_all.push(u.clone());
            }
        }

        // A signature is HTML, so the row is HTML. Without one the plain-text shape is kept exactly
        // as before (no markup is invented for a message that had none).
        let (final_body, is_html) = if signature_html.trim().is_empty() {
            (body_r.clone(), false)
        } else {
            let escaped = body_r
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            (
                format!(
                    "<div style=\"font:14px/1.6 -apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#111827;white-space:pre-wrap\">{escaped}</div>{signature_html}"
                ),
                true,
            )
        };

        // 'queued' — NOT 'pending'. The delivery worker claims rows with `status = 'queued'` and nothing
        // in this app ever reads 'pending' (measured t_ef792898: a broadcast wrote one 'pending' row that
        // no job would ever pick up, so the whole feature queued mail it could never send; every other
        // door — campaigns, communications, email, automation — inserts 'queued').
        sqlx::query(
            r#"INSERT INTO outbound_messages
                   (tenant_id, contact_id, channel, to_address, subject, body, status, is_html,
                    from_address, from_name)
               VALUES ($1, $2, 'email', $3, $4, $5, 'queued', $6, $7, $8)"#,
        )
        .bind(t)
        .bind(contact_id)
        .bind(email)
        .bind(&subject_r)
        .bind(&final_body)
        .bind(is_html)
        // THE FROM IDENTITY EACH MESSAGE CARRIES (kanban t_198daf74), snapshotted per recipient so a
        // later edit of the list's sender cannot rewrite mail already in the queue. NULL = workspace.
        .bind(sender.choice.from_address.as_deref())
        .bind(sender.choice.from_name.as_deref())
        .execute(&s.db)
        .await
        .map_err(AppError::Database)?;
        queued += 1;
    }

    Ok(Json(json!({
        "queued": queued,
        "no_address": res.no_address,
        "suppressed": res.suppressed.len(),
        "suppressed_examples": res.suppressed.iter().take(5)
            .map(|(e, why)| json!({"email": e, "reason": why})).collect::<Vec<_>>(),
        "invalid": res.invalid.len(),
        "invalid_examples": res.invalid.iter().take(5).collect::<Vec<_>>(),
        "duplicate_addresses": res.duplicates,
        "signature": match &sig_row {
            Some(row) => json!({"id": row.id, "name": row.name}),
            None => Value::Null,
        },
        "sender": sender_json(&sender),
        "unresolved_tokens": unresolved_all,
        // Stated, because the queue is not the inbox: the worker delivers these, applying the suppression
        // list, the footer, the unsubscribe headers and the platform mail pause.
        "note": "queued for delivery; the send pass applies the footer, the opt-out headers and the mail pause",
    })))
}

#[cfg(test)]
mod address_validity_tests {
    use super::is_mailable_address;

    /// The CEO's finding, pinned: a present-but-unmailable string must never be `would_send`.
    #[test]
    fn a_literal_string_is_not_an_address() {
        assert!(!is_mailable_address("not-an-email"));
        assert!(!is_mailable_address("dana.whitfield"));
        assert!(!is_mailable_address("@example.com"));
        assert!(!is_mailable_address("dana@"));
        assert!(!is_mailable_address("dana@localhost"));
        assert!(!is_mailable_address("dana@@example.com"));
        assert!(!is_mailable_address("dana whitfield@example.com"));
        assert!(!is_mailable_address(".dana@example.com"));
        assert!(!is_mailable_address("dana@example..com"));
        assert!(!is_mailable_address(""));
    }

    #[test]
    fn ordinary_addresses_stay_mailable() {
        assert!(is_mailable_address("dana.whitfield@gmail.com"));
        assert!(is_mailable_address("x@y.test"));
        assert!(is_mailable_address("probe+tag@example.invalid"));
        assert!(is_mailable_address("  padded@example.com  "));
    }
}
