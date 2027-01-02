use crate::AppState;
use axum::{middleware, Router};

pub mod admin_handler;
pub mod api_keys_handler;
pub mod attachments;
pub mod auto_reply_handler;
pub mod domain_handler;
pub mod encryption;
pub mod feature_gate;
/// IMAP inbound retrieval (kanban t_19c299dd): poll a mailbox's own INBOX and hand each new
/// message to the SAME routing writer the webhook uses.
pub mod imap;
pub mod mailbox_handler;
pub mod messages_handler;
pub mod models;
pub mod providers;
pub mod purge;
pub mod sanitize;
pub mod send_handler;
pub mod signature;
/// Account-level anti-spam rules (kanban t_c38041bf): the ONE verdict for "what does this account
/// want done with a sender", read once per inbound delivery.
pub mod spam_rules;
pub mod storage;
pub mod trial;
pub mod webhook_handler;

/// The widest body any route on THIS router may read: 26 MB, the ceiling the two send routes
/// declare (10 MB of file + base64's third + JSON). The router-level deadline middleware must read
/// with this ceiling, or its own 2 MB default answers 413 before a route's raised limit is visible
/// (kanban t_0b3f3165, measured live: a 5 MB attachment answered a raw 413).
pub const MAX_PRIVATE_EMAIL_BODY_BYTES: usize = 26 * 1024 * 1024;

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        // Domain management
        // Mail readiness: one truthful answer per lane, so a feature that needs mail can gate on it
        // instead of silently doing nothing (David, 2026-11-20).
        .route("/readiness", axum::routing::get(domain_handler::readiness))
        .route("/domains", axum::routing::get(domain_handler::list_domains))
        .route("/domains", axum::routing::post(domain_handler::add_domain))
        .route(
            "/domains/:id",
            axum::routing::patch(domain_handler::update_domain),
        )
        .route(
            "/domains/:id",
            axum::routing::delete(domain_handler::delete_domain),
        )
        // Re-read the provider's own state for this domain (t_f02ade57): what makes a domain that
        // Mailgun activates AFTER it was added become usable without re-entering the credential.
        .route(
            "/domains/:id/verify",
            axum::routing::post(domain_handler::verify_domain),
        )
        // The records the customer must add, in plain English (B205 setup page). Values come from
        // Mailgun itself, never from a doc.
        .route(
            "/domains/:id/records",
            axum::routing::get(domain_handler::domain_records),
        )
        // Mailbox management
        .route(
            "/boxes",
            axum::routing::get(mailbox_handler::list_mailboxes),
        )
        .route(
            "/boxes",
            axum::routing::post(mailbox_handler::provision_mailbox),
        )
        .route(
            "/boxes/:id",
            axum::routing::patch(mailbox_handler::update_mailbox),
        )
        .route(
            "/boxes/:id",
            axum::routing::delete(mailbox_handler::delete_mailbox),
        )
        // ── INBOUND RETRIEVAL (kanban t_19c299dd) ───────────────────────────────────────────────
        // A mailbox's second inbound mode: poll the customer's OWN IMAP INBOX. `PUT` saves the
        // credential (sealed, never echoed) and switches the mode; `POST .../test` proves the
        // connection and answers the server's own counts or its own refusal sentence. Both sit on
        // this router, i.e. behind the same auth middleware as every sibling, and the handlers
        // refuse anyone who is not an owner/admin of the account.
        .route(
            "/boxes/:id/imap",
            axum::routing::put(mailbox_handler::save_imap),
        )
        .route(
            "/boxes/:id/imap/test",
            axum::routing::post(mailbox_handler::test_imap),
        )
        // ── The FREE mailbox's trial state (CEO spec / David 2026-11-11, BYOK) ───────────────────
        // `GET /mailbox-status` is the console's countdown + fair-use meter, computed from the same
        // registry rows the send path enforces. There is deliberately NO CoreSwift-hosted trial
        // address: a free account brings its own domain and Mailgun account, verifies the domain,
        // and only then does a mailbox (and the 30-day clock) exist.
        .route(
            "/mailbox-status",
            axum::routing::get(trial::mailbox_status_handler),
        )
        // ── Messages: the inbox's own records (B204/B205/B211) ──────────────────────────────────
        // Every received message, the address it arrived on, and whether it also became a ticket.
        // The inbox reads THESE, not tickets — which is what makes mail to an unticketed address
        // (info@, david@) visible instead of acknowledged-and-invisible.
        .route(
            "/messages",
            axum::routing::get(messages_handler::list_messages),
        )
        // Static segment before the capture, so /messages/counts is never read as an id.
        .route(
            "/messages/counts",
            axum::routing::get(messages_handler::message_counts),
        )
        // The composer's own store — Drafts has to be able to hold something (B205).
        .route(
            "/messages/drafts",
            axum::routing::post(messages_handler::save_draft),
        )
        .route(
            "/messages/:id",
            axum::routing::get(messages_handler::get_message)
                .patch(messages_handler::update_message)
                .delete(messages_handler::delete_message),
        )
        .route(
            "/messages/:id/ticket",
            axum::routing::post(messages_handler::create_ticket_from_message),
        )
        .route(
            "/messages/:id/reply",
            // A reply carries attachments through the same JSON shape as /send, so it takes the
            // same raised body limit — scoped to this one verb, nothing else.
            axum::routing::post(messages_handler::reply_to_message)
                .layer(axum::extract::DefaultBodyLimit::max(26 * 1024 * 1024)),
        )
        // THE FILE A MESSAGE CARRIED (kanban t_f919924f). Authenticated and tenancy-scoped: the
        // row is resolved through the caller's account AND the message, so an id from another
        // workspace finds nothing. `?inline=1` answers `Content-Disposition: inline` for a reader
        // that draws the part in place; the default is a download.
        .route(
            "/messages/:id/attachments/:attachment_id",
            axum::routing::get(messages_handler::download_attachment),
        )
        // One-click summary of a thread, using the account's own AI provider. Refuses with a plain
        // sentence when no key is configured, so the client can hide the control.
        .route(
            "/messages/:id/summarize",
            axum::routing::post(messages_handler::summarize_message),
        )
        // The people a message can be assigned to — this account's members only.
        .route(
            "/members",
            axum::routing::get(messages_handler::list_members),
        )
        // The address filter's source of truth: every address this account receives on, plus MISC.
        .route(
            "/addresses",
            axum::routing::get(messages_handler::list_addresses),
        )
        // The rail: system folders with live counts plus real subfolders.
        .route(
            "/folders",
            axum::routing::get(messages_handler::list_folders)
                .post(messages_handler::create_folder),
        )
        // Mark all read / unread, and empty Spam or Trash (destructive, always reports a count).
        .route(
            "/folders/action",
            axum::routing::post(messages_handler::folder_action),
        )
        // Labels: name + colour, per account, applied to one or many messages.
        .route(
            "/labels",
            axum::routing::get(messages_handler::list_labels).post(messages_handler::create_label),
        )
        .route(
            "/labels/:id",
            axum::routing::patch(messages_handler::update_label)
                .delete(messages_handler::delete_label),
        )
        .route(
            "/labels/:id/apply",
            axum::routing::post(messages_handler::apply_label)
                .delete(messages_handler::remove_label),
        )
        // ── Anti-spam: the account's OWN block/allow rules (kanban t_c38041bf) ───────────────────
        // A member may read them (the inbox shows why a message is in Spam); only an owner/admin
        // may change one, the same rule the mail infrastructure routes beside these enforce.
        .route(
            "/spam-rules",
            axum::routing::get(spam_rules::list_rules).post(spam_rules::create_rule),
        )
        .route(
            "/spam-rules/:id",
            axum::routing::patch(spam_rules::update_rule).delete(spam_rules::delete_rule),
        )
        // Send email
        // SENDING A FILE (kanban t_f919924f). The composer posts base64 parts in the JSON body, so
        // this ONE route takes a larger body than axum's 2 MB default. The limit is scoped to the
        // route (a `MethodRouter` layer), exactly as the two inbound receivers do, so no other
        // private-email route's ceiling moves; the edge raises the same two routes only.
        .route(
            "/send",
            axum::routing::post(send_handler::send_email)
                .layer(axum::extract::DefaultBodyLimit::max(26 * 1024 * 1024)),
        )
        // ── The company signature (kanban t_b671a0f7) ────────────────────────────────────────────
        // `GET /signature?mailbox=` is what Compose reads to show the block BEFORE sending (built by
        // the same renderer the sender uses, with the public logo URL instead of the cid: reference).
        // `PUT` saves that address's own choice; `/signature/workspace` is the ONE writer of the
        // workspace default edited on the Email Branding screen. A static segment is matched before
        // a capture in axum, so `/signature/workspace` can never be read as a mailbox name.
        .route(
            "/signature",
            axum::routing::get(signature::get_signature).put(signature::put_signature),
        )
        // What the Mailboxes -> Edit chooser will print for a choice not saved yet (kanban
        // t_030e1845): the same renderer the send path runs, with the public logo URL.
        .route(
            "/signature/preview",
            axum::routing::post(signature::preview_mailbox_signature),
        )
        .route(
            "/signature/workspace",
            axum::routing::get(signature::get_workspace_signature)
                .put(signature::put_workspace_signature),
        )
        // API Keys (named, reusable)
        .route("/keys", axum::routing::get(api_keys_handler::list_api_keys))
        .route("/keys", axum::routing::post(api_keys_handler::add_api_key))
        .route(
            "/keys/:id",
            axum::routing::delete(api_keys_handler::delete_api_key),
        )
        // Auto-reply / sequences
        .route(
            "/auto-replies",
            axum::routing::get(auto_reply_handler::list_auto_replies),
        )
        .route(
            "/auto-replies",
            axum::routing::post(auto_reply_handler::create_auto_reply),
        )
        .route(
            "/auto-replies/:id",
            axum::routing::patch(auto_reply_handler::update_auto_reply),
        )
        .route(
            "/auto-replies/:id",
            axum::routing::delete(auto_reply_handler::delete_auto_reply),
        )
        // Admin controls (agency_admin only)
        .route(
            "/admin/limits",
            axum::routing::get(admin_handler::list_all_overrides),
        )
        .route(
            "/admin/limits/:tenant_id",
            axum::routing::get(admin_handler::get_tenant_limits),
        )
        .route(
            "/admin/limits/:tenant_id",
            axum::routing::patch(admin_handler::set_tenant_limits),
        )
        // Retention settings
        .route(
            "/admin/limits/:tenant_id/retention",
            axum::routing::get(admin_handler::get_retention),
        )
        .route(
            "/admin/limits/:tenant_id/retention",
            axum::routing::patch(admin_handler::set_retention),
        )
        // Manual purge trigger
        .route(
            "/admin/purge/run",
            axum::routing::post(admin_handler::trigger_purge),
        )
        .route(
            "/support-box",
            axum::routing::get(admin_handler::get_support_box).put(admin_handler::set_support_box),
        )
        .layer(axum::middleware::from_fn_with_state(
            (
                crate::body_deadline::BodyReadDeadline::from_secs(
                    state.config.body_read_deadline_secs,
                ),
                MAX_PRIVATE_EMAIL_BODY_BYTES,
            ),
            crate::body_deadline::body_read_deadline_with_ceiling,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
