use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Ticket {
    pub id: uuid::Uuid,
    /// `None` for a message filed from the public contact page (2026-11-06): that visitor is not
    /// signed in and belongs to no workspace, so the row carries no tenant and the address to answer
    /// travels in `contact_email`. Every ticket filed from inside a workspace still names one.
    pub tenant_id: Option<uuid::Uuid>,
    pub subject: String,
    pub description: String,
    pub status: String,
    pub priority: String,
    pub assigned_to: Option<uuid::Uuid>,
    pub contact_id: Option<uuid::Uuid>,
    pub source: String,
    pub contact_email: Option<String>,
    pub contact_name: Option<String>,
    /// The number a customer quotes (`CS-1042`), allocated per account by a trigger. Optional because
    /// a row written before migration 162 — or by a path that predates it — may not carry one yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<i32>,
    /// `none` | `ai_active` | `handed_off` | `ai_resolved`
    #[serde(default)]
    pub ai_state: String,
    /// What was promised: the deadlines a breach is judged against.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_response_due: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_due: Option<chrono::DateTime<chrono::Utc>>,
    /// What happened: when a person first answered, and when it was solved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_responded_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solved_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTicketRequest {
    pub subject: String,
    pub description: Option<String>,
    pub priority: Option<String>,
    pub contact_id: Option<uuid::Uuid>,
    pub assigned_to: Option<uuid::Uuid>,
    pub source: Option<String>,
    pub contact_email: Option<String>,
    pub contact_name: Option<String>,
    /// The status the caller wants the ticket to START in (B225). The field did not exist, so a body
    /// carrying "status": "new" was silently dropped by serde and every ticket began life as "open".
    #[serde(default)]
    pub status: Option<String>,
    /// What the routing rules read (audit gap 2.12).
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTicketRequest {
    pub subject: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    pub priority: Option<String>,
    pub assigned_to: Option<uuid::Uuid>,
    /// `assigned_to: null` cannot mean "clear" — serde reads it as "not provided", so a ticket could be
    /// assigned and never put back in the queue. This flag is the explicit door: send it true and the
    /// column is set to NULL regardless of `assigned_to`.
    #[serde(default)]
    pub clear_assignee: bool,
    /// The answer to "this ticket has open children": `close` or `leave`. Only read when this update
    /// solves or closes a parent that still has some (audit gap 2.12).
    #[serde(default)]
    pub children: Option<String>,
    /// What the routing rules read. Changing either never moves a ticket somebody already owns.
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct TicketMessage {
    pub id: uuid::Uuid,
    pub ticket_id: uuid::Uuid,
    pub sender_type: String,
    pub message: String,
    /// `reply` (sent to the customer), `note` (internal, never sent) or `event` (something happened).
    #[serde(default = "default_reply_kind")]
    pub kind: String,
    /// The stored mail this message came from, when it arrived by email — the way to the files the customer
    /// sent. Null for anything a person wrote in the console.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_message_row_id: Option<uuid::Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

fn default_reply_kind() -> String {
    "reply".to_string()
}

#[derive(Debug, Deserialize)]
pub struct AddMessageRequest {
    pub message: String,
    pub sender_type: Option<String>, // "agent" or "contact", defaults to "agent"
    /// `reply` (default) or `note`. A note is for the team only and is never emailed — see the
    /// handler, where the outbound mail is gated on this field rather than on the author.
    pub kind: Option<String>,
    /// The console sets this. If a teammate is typing a reply on the same conversation, the reply is
    /// refused (409) with their name and nothing is sent; asking again without it sends (gap 2.11).
    #[serde(default)]
    pub check_collision: bool,
}

#[derive(Debug, Deserialize)]
pub struct TicketListQuery {
    pub status: Option<String>,
    pub priority: Option<String>,
    /// Which saved view to show: all | mine | unassigned | waiting | open | due | ai. Unknown values fall
    /// through to `all` rather than erroring, because a stale bookmark is not a failure.
    pub view: Option<String>,
    /// Everything from one address. Most tickets arrive with an email and no linked contact, so filtering on
    /// the contact alone would show an agent an empty history for the customer who writes most often.
    pub contact_email: Option<String>,
    /// What a person types into the search box: a ticket number (`42`, `#42`, `CS-42`), an email address, a
    /// name, or words from the subject. One field, because a support desk is asked "where is ticket 42" and
    /// "what did Dana send" with the same keystrokes.
    pub q: Option<String>,
    pub contact_id: Option<uuid::Uuid>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// What the served contact page posts (`POST /api/public/support-request`, 2026-11-06).
///
/// No credential and no workspace: the visitor is not signed in, so the address to answer travels in
/// the body and lands in `tickets.contact_email`.
#[derive(Debug, Deserialize)]
pub struct PublicSupportRequest {
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    pub subject: String,
    /// The visitor's words. The served page sends `body`; `message` is accepted as an alias so a
    /// hand-written client is not refused for naming the same field differently.
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    /// Optional Cloudflare Turnstile token: the first-party contact page renders the widget
    /// (hostname coreswiftcrm.com) and posts its token here. Verified server-side when present;
    /// a caller that sends none is still governed by the 3/hour per-address limit and idempotence.
    #[serde(default)]
    pub turnstile_token: Option<String>,
}

/// What the served Inbox page posts (`POST /api/public/plan-request`, 2026-11-30).
///
/// A visitor who is NOT signed in asks for a priced plan (today: the $1 Inbox plan). Same
/// no-credential shape as the support form above, but the row it files is a PLAN REQUEST —
/// `source = 'plan_request'` plus `plan_slug` — so the operator's plan-request queue counts it,
/// instead of it disappearing into the generic support inbox and being invisible as demand.
#[derive(Debug, Deserialize)]
pub struct PublicPlanRequest {
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    /// The plan the visitor asked for, by slug. Must be a REAL priced row; a plan that is
    /// not on sale yet is still requestable — selling and requesting are different questions.
    pub plan_slug: String,
    /// The visitor's words (the mailbox domain they want, monthly or yearly, anything else).
    #[serde(default)]
    pub note: Option<String>,
    /// Accepted as an alias for `note`, so a hand-written client is not refused for naming the same
    /// field differently.
    #[serde(default)]
    pub message: Option<String>,
}

/// What the served contact page posts to read the team's answer (`POST /api/public/support-answer`).
///
/// The reference is the ticket's own uuid, handed to the visitor the moment the form was sent; the
/// address is the one they filed with. Both must match the row, and the route answers the same
/// neutral sentence for every mismatch — so it cannot be used to test whether a reference is real.
#[derive(Debug, Deserialize)]
pub struct PublicSupportAnswer {
    pub ticket_id: String,
    pub email: String,
}

#[derive(Debug, Deserialize)]
pub struct ContactFormRequest {
    pub tenant_id: uuid::Uuid,
    pub subject: String,
    pub message: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub priority: Option<String>,
    /// Bot traps (kanban t_471d05c8): the hidden field a human never fills. Non-empty -> the door
    /// answers the ordinary success shape and writes NOTHING.
    #[serde(default)]
    pub website: Option<String>,
    /// When the form was rendered, in ms since the Unix epoch. Present and too fast (<3 s) or too
    /// old (>2 h) -> silent success; absent -> a legacy embed, allowed through.
    #[serde(default, deserialize_with = "crate::tickets::form_guard::de_opt_i64")]
    pub form_ts: Option<i64>,
    /// Optional Cloudflare Turnstile token; verified server-side when present.
    #[serde(default)]
    pub turnstile_token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PublicTicketRequest {
    pub subject: String,
    pub message: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub priority: Option<String>,
    /// Bot traps (kanban t_471d05c8) — the same three optional fields as the contact form.
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default, deserialize_with = "crate::tickets::form_guard::de_opt_i64")]
    pub form_ts: Option<i64>,
    /// Optional Cloudflare Turnstile token; verified server-side when present. Customer-site
    /// widgets do not render the Turnstile widget (their host is not on its domain list), so they
    /// rely on the honeypot, the timer and the per-IP limit instead.
    #[serde(default)]
    pub turnstile_token: Option<String>,
}
