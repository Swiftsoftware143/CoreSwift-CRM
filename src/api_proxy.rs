//! One place that turns "this account, acting as this person" into a call against the app's OWN API.
//!
//! Why this exists (David, 2026-11-25: *"read only is the fleet MCP but the write should be within the
//! software MCP"*). The write surface an agent uses must live inside CoreSwift, not in the fleet service,
//! so there is one product to reason about and one credential per account. But wrapping two hundred console
//! handlers one at a time is not a business either — every wrapper is a place to drift from the handler it
//! wraps.
//!
//! So both the agent door (`/api/agent/**`) and the app's own MCP door (`/api/mcp`, tool `coreswift_api`)
//! use THIS function: it resolves the person the call is attributed to, mints a two-minute session token
//! in-process, and re-issues the request against `/api/<path>`. Every handler therefore keeps its own
//! tenancy scope, its own validation and its own audit, because it is literally the handler the console
//! calls.
//!
//! Two rules it enforces so callers cannot get them wrong:
//!   * the path is relative to `/api` and may not escape it (`..`, a scheme, a host);
//!   * the person acted as is a real, active user of THAT account, never an invented identity.

use uuid::Uuid;

use crate::errors::AppError;
use crate::AppState;

/// Paths an issued key or an agent may never reach, whatever door it came through. These hand out the
/// account's own credentials, so reaching one would let a key widen itself into a session credential.
pub const DENIED_PREFIXES: [&str; 7] = [
    "auth",
    "personal-keys",
    "api-keys",
    "keys",
    "mcp",
    "internal",
    // A forwarded path must never re-enter the forwarding door itself.
    "agent",
];

/// Is this forwarded path allowed?
pub fn allowed(path: &str) -> bool {
    let first = path.trim_start_matches('/').split('/').next().unwrap_or("");
    !DENIED_PREFIXES.contains(&first)
}

/// D. NO MACHINE CREDENTIAL TOUCHES MONEY (fleet rule 4.14, David 2026-12-11).
///
/// An API key is a long-lived string, so it must never be the credential that moves money:
/// affiliate/commission/payout and billing/checkout/subscription/invoice/payment-processor
/// routes are refused at THIS door, before any token is minted, with one sentence. Both
/// forwarding doors (the agent door and the app's own MCP tool) pass through [`call`], so the
/// rule is enforced once, in one place. ADMIN KEYS INCLUDED — the refusal is about the
/// credential class, not about a role.
///
/// Configuring a PLAN moves no money (a key-driven integration legitimately reads the plan
/// catalogue), so `billing/plans…` stays open. The console keeps every screen: this closes
/// the KEY door only, never the person's.
pub const FINANCE_PREFIXES: &[&str] = &[
    "affiliate",
    "admin/affiliate",
    "commissions",
    "admin/commissions",
    "payouts",
    "admin/payouts",
    "billing",
    "checkout",
    "subscriptions",
    "invoices",
    "admin/invoices",
    "admin/payments",
    "admin/checkout-requests",
    "payment-processors",
];

/// One sentence, so both doors say the same thing about the same refusal.
pub const FINANCE_REFUSAL: &str =
    "This route moves money, so it cannot be called with an API key. Sign in to the console and use the screen instead.";

/// Money surfaces that sit NESTED under a feature prefix, where a leading-prefix list cannot name
/// them. Measured 2026-12-11 (kanban t_12f534d3): the agent door served
/// `/api/agent/calendars/:id/payment-key/rotate` — a key could rotate the credential the payment
/// provider signs a sale with — because its first segment is `calendars`, not `payment-…`. The
/// console's own route is `/api/booking/calendars/:id/payment-wiring/rotate`, so the forwarded
/// console path needed the same rule. These are matched on the SEGMENT, any method: where a
/// customer pays and the credential that reports the payment are money whether read or written.
pub const FINANCE_SEGMENTS: &[&str] = &["payment-wiring", "payment-checkout", "payment-key"];

/// Does this forwarded path (relative to `/api`) name a money route?
///
/// Segment-aware, so `billingX` is a different surface, and an optional `v1/` prefix is
/// tolerated because console paths are forwarded as written. The one carve-out is the plan
/// catalogue, which configures prices and charges nobody.
pub fn finance_refused(path: &str) -> bool {
    let clean = path.trim_start_matches('/');
    let clean = clean.strip_prefix("v1/").unwrap_or(clean);
    if clean == "billing/plans" || clean.starts_with("billing/plans/") {
        return false;
    }
    // INVOICES (kanban t_b921e0e6, Card 6): rule 4.14 still closes every invoice arm that RECORDS
    // or MOVES money to a durable key — recording a payment, a refund. Setting an invoice up is
    // the same class as configuring a plan (which this door has always allowed): reading it,
    // drafting it, sending it, voiding an unpaid one and issuing a checkout link move no money,
    // and the card's MCP door needs them. The signed-in console keeps every arm.
    if clean == "invoices" || clean.starts_with("invoices/") {
        return invoice_arm_moves_money(clean);
    }
    // SUBSCRIPTIONS (kanban t_80381fca, Card 15): rule 4.14 holds for every subscription arm that
    // charges a card or changes the billing state to a durable key. Reading the book, one
    // subscription (its notices/charges/terms), the report, the settings, the reminder preview
    // and the retention switches move no money (the same class as invoice setup), and approving
    // an item's reminder copy is configuration. The renewal charge job (`run-due`) and the arms
    // that move a billing date or cancel a plan stay closed to a key.
    if clean == "subscriptions" || clean.starts_with("subscriptions/") {
        return subscription_arm_moves_money(clean);
    }
    if FINANCE_PREFIXES
        .iter()
        .any(|p| clean == *p || (clean.starts_with(p) && clean[p.len()..].starts_with('/')))
    {
        return true;
    }
    clean
        .split('/')
        .filter(|s| !s.is_empty())
        .any(|seg| FINANCE_SEGMENTS.contains(&seg))
}

/// Which invoice arm a durable key may NOT call: the two that record money.
fn invoice_arm_moves_money(clean: &str) -> bool {
    let rest = clean.trim_start_matches("invoices").trim_matches('/');
    let segs: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    match segs.as_slice() {
        // collection (list / create draft), from-quote, the checkout links, the discount code book
        // (kanban t_c90937c7 — a code is configuration like a plan's price: applying one to an
        // invoice is setup, and nothing here charges anybody) and one invoice (read / edit a draft /
        // delete a draft) are setup, not money.
        [] | ["from-quote"] | ["payment-links", ..] | ["coupons", ..] | ["offers", ..]
        // The affiliate book (kanban t_7ed58583, Card 6E): partners, their links, the ledger and
        // the payout record are setup and bookkeeping — a payout RECORDS money sent elsewhere,
        // CoreSwift never moves it. The signed-in console keeps every arm.
        | ["affiliates", ..]
        // The digital delivery book and the per-purchase download access (kanban t_134285b1,
        // Card 6F): a product's files, a purchase's private page, revoke / restore / resend the
        // receipt. None of these charges or refunds anybody — the money arms stay closed above.
        | ["deliverables", ..] | ["deliveries", ..]
        | [_] => false,
        // ...and so is sending one (it emails the pay link; nothing is charged).
        [_, "send"] => false,
        // /:id/payments, /:id/refund (and anything new that is not listed above) stay closed.
        _ => true,
    }
}

/// Which subscription arm a durable key may NOT call: the charge job and the arms that change a
/// customer's billing state (cancel, pause, resume, a price change, a renewal-date move).
fn subscription_arm_moves_money(clean: &str) -> bool {
    let rest = clean.trim_start_matches("subscriptions").trim_matches('/');
    let segs: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    match segs.as_slice() {
        // The book, the report, the settings, the retention switches, the reminder preview.
        [] | ["report"] | ["settings"] | ["retention", ..] | ["reminders", "preview"] => false,
        // Approving an item's reminder copy is configuration (like a coupon book), no money.
        ["reminders", "approve"] => false,
        // The due pass can charge saved cards — closed.
        ["run-due"] => true,
        // One subscription read.
        [_] => false,
        // run-due (charges cards), cancel, pause, resume, change-price, renewal-date stay closed.
        _ => true,
    }
}

/// Calls the forwarding doors may not carry, as (method, path-pattern) pairs. `*` matches exactly one
/// path segment.
///
/// A SEND cannot be undone: once mail leaves, every recipient has it. So the arms that hand a message to
/// the provider — or start an automation that does — are refused here, at the one place both doors pass
/// through, rather than trusted to a prompt. A model told "do not send" is a wish; a refusal at the door
/// is a control. Drafting, editing and scheduling are all still allowed: the work is kept, only the
/// irreversible click is not the agent's.
pub const DENIED_CALLS: &[(&str, &str)] = &[
    // Start or resume a campaign's sending loop.
    ("POST", "campaigns/*/activate"),
    // Put a person into a campaign (the enroll arm sends the next step).
    ("POST", "campaigns/*/enroll"),
    // Attach a trigger that can enroll people on its own.
    ("POST", "campaigns/*/triggers"),
    // Hand a message straight to the transport.
    ("POST", "comms/messages"),
    // Re-queue a failed message: the worker claims it again and hands it to the transport, so this
    // is the send arm one step removed. A model may report that a send failed; a person decides to
    // try again (kanban t_c4fe7851).
    ("POST", "comms/messages/*/retry"),
];

/// One user-visible sentence, so both doors say the same thing about the same refusal.
pub const SEND_REFUSAL: &str =
    "sending is not an agent's call: draft it, and a person presses send";

/// Is this call a DELETE, in the sense a key that may not delete must be refused on?
///
/// Two shapes, one decision, so no door can be more generous than another:
///   * the DELETE method itself — every removing arm in this app is a `delete` route;
///   * a non-read call whose own PATH names a delete (a bulk-delete POST, for example), which is a
///     delete that happens to be spelled POST. Reads are never deletes, so a `?q=delete` search
///     cannot be over-refused by this rule.
pub fn delete_refused(method: &str, path: &str) -> bool {
    let m = method.to_uppercase();
    if m == "DELETE" {
        return true;
    }
    if m == "GET" || m == "HEAD" {
        return false;
    }
    let clean = path.split('?').next().unwrap_or("").trim_start_matches('/');
    clean
        .split('/')
        .any(|seg| seg.to_ascii_lowercase().contains("delete"))
}

/// Does (method, path) match a one-segment `*` pattern?
fn pattern_matches(pattern: &str, path: &str) -> bool {
    let t: Vec<&str> = pattern.split('/').collect();
    let p: Vec<&str> = path.split('/').collect();
    if t.len() != p.len() {
        return false;
    }
    t.iter()
        .zip(p.iter())
        .all(|(tseg, pseg)| *tseg == "*" || tseg == pseg)
}

/// May this method + path be forwarded at all? (The credential surfaces are refused by [`allowed`]; this
/// answers the second question — is it a send?)
pub fn send_allowed(method: &str, path: &str) -> bool {
    let clean = path.trim_start_matches('/');
    let m = method.to_uppercase();
    !DENIED_CALLS
        .iter()
        .any(|(pm, pp)| *pm == m && pattern_matches(pp, clean))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_surfaces_are_refused_and_ordinary_paths_pass() {
        for p in [
            "auth/login",
            "personal-keys",
            "api-keys/1/reveal",
            "keys",
            "mcp",
            "internal/x",
            "agent/contacts",
        ] {
            assert!(
                !allowed(p),
                "{p} must not be reachable through a forwarded door"
            );
        }
        for p in [
            "contacts",
            "comms/templates",
            "campaigns/9/steps",
            "booking/calendars",
        ] {
            assert!(allowed(p), "{p} is ordinary console work");
        }
    }

    /// A key that may not delete is refused on the DELETE method and on a non-read arm whose own
    /// path names a delete — and nothing else, so ordinary writes keep working.
    #[test]
    fn a_no_delete_credential_is_refused_only_on_deletes() {
        for (m, p) in [
            ("DELETE", "contacts/9b1c7d2e"),
            ("delete", "/api/objects/orders/records/9b1c7d2e"),
            ("POST", "contacts/bulk-delete"),
            ("PATCH", "objects/orders/fields/bulk-delete"),
        ] {
            assert!(delete_refused(m, p), "{m} {p} is a delete");
        }
        for (m, p) in [
            ("GET", "contacts"),
            ("GET", "contacts?q=delete"),
            ("HEAD", "contacts?q=delete"),
            ("POST", "contacts"),
            ("PATCH", "contacts/9b1c7d2e"),
            ("PUT", "redirects"),
            ("POST", "booking/orders/42/cancel"),
            ("POST", "campaigns/abc/steps"),
        ] {
            assert!(!delete_refused(m, p), "{m} {p} is not a delete");
        }
    }

    #[test]
    fn the_send_arms_are_the_only_calls_refused_by_method_and_path() {
        // Refused: the four irreversible arms, on the method that performs them.
        for (m, p) in [
            ("POST", "campaigns/abc/activate"),
            ("post", "campaigns/abc/enroll"),
            ("POST", "campaigns/abc/triggers"),
            ("POST", "comms/messages"),
            ("POST", "comms/messages/42/retry"),
        ] {
            assert!(!send_allowed(m, p), "{m} {p} must be refused");
        }
        // Allowed: everything that keeps the work without sending it.
        for (m, p) in [
            ("PATCH", "campaigns/abc"),
            ("POST", "campaigns"),              // create a draft
            ("POST", "campaigns/abc/steps"),    // add a step to a draft
            ("PATCH", "campaigns/abc/1"),       // edit a step
            ("POST", "comms/templates"),        // write a template
            ("POST", "comms/messages/42"),      // not a route; also not the send arm
            ("GET", "comms/messages/42/retry"), // reading is never the send arm
            ("GET", "campaigns/abc/activate"),
        ] {
            assert!(send_allowed(m, p), "{m} {p} must still be allowed");
        }
    }
}

/// Who a call made with a credential is attributed to: a real user of the account.
///
/// Several writers put `claims.sub` straight into a column with a foreign key to `users(id)`
/// (`opportunity_stage_history.moved_by` measured, 2026-11-25), so an invented identity is not a harmless
/// shortcut — it is a 500 on the first deal an agent creates.
pub async fn acting_user(
    state: &AppState,
    tenant: Uuid,
) -> Result<(Uuid, String, Option<Uuid>), AppError> {
    // `users` has NO workspace_id column (measured 2026-11-25: a first attempt selected it and every
    // forwarded call answered "internal error"). A user's workspace is chosen per request, not stored on
    // the row — which is why the login path also puts `wsid: None` in its claims.
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, role FROM users
          WHERE tenant_id = $1 AND (is_active IS NULL OR is_active = true)
          ORDER BY (role = 'account_owner') DESC, created_at LIMIT 1",
    )
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let (id, role) = row.ok_or(AppError::Forbidden)?;
    Ok((id, role, None))
}

/// Call this app's own API as `tenant`, acting as a real user of it.
///
/// `path` is relative to `/api` (e.g. `contacts` or `booking/calendars/<id>/slots/generate`).
/// `delete_allowed` is the CALLER's own capability, and it is a required argument on purpose: a
/// forwarding door has to say which credential it is acting for, so "may not delete" cannot be
/// forgotten and default to yes (kanban t_30fc7d62).
/// Returns the status code and the body, exactly as the app answered.
pub async fn call(
    state: &AppState,
    tenant: Uuid,
    method: &str,
    path: &str,
    body: Option<Vec<u8>>,
    delete_allowed: bool,
) -> Result<(u16, String), AppError> {
    let clean = path.trim_start_matches('/');
    if clean.contains("..") || clean.contains("://") || clean.starts_with('/') {
        return Err(AppError::Validation(
            "the path must be relative to /api (for example \"contacts\")".into(),
        ));
    }
    if !allowed(clean) {
        return Err(AppError::ForbiddenReason(
            "that surface hands out credentials, so an agent may not call it".into(),
        ));
    }
    // D. NO MACHINE CREDENTIAL TOUCHES MONEY (fleet rule 4.14, 2026-12-11): refused HERE, before
    // a token is minted, so neither forwarding door (agent door, MCP tool) can carry an API key —
    // admin-scoped or not — to a route that charges, refunds, seats a plan or pays a commission.
    if finance_refused(clean) {
        tracing::warn!(
            path = %clean,
            "refused a finance route for an API key — money routes need a signed-in person"
        );
        return Err(AppError::ForbiddenReason(FINANCE_REFUSAL.into()));
    }
    // A send is refused HERE, for a key and for an agent, on both forwarding doors. It is not the
    // prompt's job to remember: the door is where "irreversible" can be enforced.
    if !send_allowed(method, clean) {
        return Err(AppError::ForbiddenReason(SEND_REFUSAL.into()));
    }
    // A delete is refused HERE, for a credential that may not delete, before anything is
    // forwarded — the same place both forwarding doors pass through. A model told "do not delete"
    // is a wish; a refusal at the door is a control.
    if !delete_allowed && delete_refused(method, &clean) {
        return Err(AppError::ForbiddenReason(
            crate::personal_api_keys::NO_DELETE_REFUSAL.into(),
        ));
    }

    let (user_id, role, wsid) = acting_user(state, tenant).await?;
    // NEVER carry the PLATFORM role through this door. `agency_admin` is the fleet operator's role and its
    // surfaces answer for every tenant at once, so a key minted for ONE account must not inherit it — that
    // would turn a workspace key into a cross-tenant read (`t_d8d782f2` tenancy rule: no tenant sees
    // another's data). The account's own owner is the ceiling: everything inside the account, nothing
    // outside it.
    let role = if role == "agency_admin" {
        "owner".to_string()
    } else {
        role
    };
    let now = chrono::Utc::now().timestamp();
    let claims = crate::auth::models::Claims {
        sub: user_id.to_string(),
        aid: tenant.to_string(),
        role,
        wsid: wsid.map(|w| w.to_string()),
        exp: (now + 120) as usize,
        iat: now as usize,
        aud: Some("coreswift-api".to_string()),
        iss: Some("coreswift".to_string()),
        scope: None,
    };
    // Two minutes on purpose: the token exists for this one forwarded call and nothing else.
    let token = crate::auth::middleware::create_access_token(&claims, &state.config.jwt_secret)?;

    let url = format!("http://127.0.0.1:{}/api/{clean}", state.config.port);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| AppError::Internal(format!("api proxy: {e}")))?;
    let m = reqwest::Method::from_bytes(method.to_uppercase().as_bytes())
        .map_err(|_| AppError::Validation(format!("\"{method}\" is not an HTTP method")))?;
    let mut req = client
        .request(m, &url)
        .bearer_auth(&token)
        .header("content-type", "application/json");
    if let Some(b) = body {
        if !b.is_empty() {
            req = req.body(b);
        }
    }
    let resp = req
        .send()
        .await
        .map_err(|e| AppError::Internal(format!("the app did not answer: {e}")))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    Ok((status, text))
}

// The money-door tests arrived in their own module (2026-12-11). Two modules may not share a name:
// the file already carried `mod tests` above, so this one is named for what it covers. Left as its
// own module deliberately — the alternative (merging the bodies) rewrites a large region for no gain.
#[cfg(test)]
mod money_route_tests {
    use super::*;

    #[test]
    fn a_money_route_is_refused_for_a_key_and_the_plan_catalogue_is_not() {
        for p in [
            "billing/checkout/session",
            "billing/checkout/status",
            "billing/subscription",
            "billing/subscription/cancel",
            "billing/summary",
            "billing/revenue",
            "billing/credits/balance",
            "admin/payouts",
            "admin/commissions",
            "payment-processors",
            // Rule 4.14 still holds for the invoice arms that record money (Card 6 keeps the setup
            // arms open — see `invoice_arm_moves_money`).
            "invoices/6a1c3f/payments",
            "invoices/6a1c3f/refund",
            // Card 15: the renewal charge job and the billing-state arms stay closed to a key.
            "subscriptions/run-due",
            "subscriptions/6a1c3f/cancel",
            "subscriptions/6a1c3f/pause",
            "subscriptions/6a1c3f/resume",
            "subscriptions/6a1c3f/change-price",
            "subscriptions/6a1c3f/renewal-date",
            "affiliate/links",
            "v1/billing/checkout/session",
            // NESTED money surfaces (2026-12-11): where the customer pays and the credential the
            // provider reports the sale with, under a booking prefix.
            "booking/calendars/6a1c3f/payment-wiring",
            "booking/calendars/6a1c3f/payment-wiring/rotate",
            "calendars/6a1c3f/payment-checkout",
            "resources/6a1c3f/payment-checkout",
            "calendars/6a1c3f/payment-key/rotate",
        ] {
            assert!(finance_refused(p), "{p} must be refused for an API key");
        }
        for p in [
            "billing/plans",
            "billing/plans/registry",
            // Card 6: invoice setup (read, draft, send, checkout link) is not moving money.
            "invoices/6a1c3f",
            "invoices/6a1c3f/send",
            // Card 15: the subscription book, its reads, the reminder copy approval and the
            // retention switches move no money — the card's MCP tools ride a workspace key.
            "subscriptions",
            "subscriptions/6a1c3f",
            "subscriptions/report",
            "subscriptions/settings",
            "subscriptions/reminders/preview",
            "subscriptions/reminders/approve",
            "subscriptions/retention",
            "subscriptions/retention/first_30_days",
            "invoices/payment-links",
            // Card 6B: the discount code book is configuration (a code applied to an invoice moves
            // no money) — the MCP door's coupon tools ride a workspace key.
            "invoices/coupons",
            "invoices/coupons/6a1c3f",
            "v1/invoices/coupons/6a1c3f",
            // Card 6F: the delivery book and the per-purchase download access move no money.
            "v1/invoices/deliverables",
            "v1/invoices/deliverables/6a1c3f",
            "v1/invoices/deliverables/6a1c3f/files",
            "v1/invoices/deliverables/6a1c3f/links",
            "v1/invoices/deliveries",
            "v1/invoices/deliveries/6a1c3f",
            "v1/invoices/deliveries/6a1c3f/revoke",
            "v1/invoices/deliveries/6a1c3f/restore",
            "v1/invoices/deliveries/6a1c3f/resend",
            "v1/invoices",
            "billing/plans/slug/professional",
            "billing/plans/6a1c3f",
            "contacts",
            "deals",
            "billingX",
            "private-email/domains",
            // Setting a booking up is not moving money: only the payment arms are closed.
            "booking/calendars/6a1c3f",
            "booking/calendars/6a1c3f/resources",
            "booking/calendars/6a1c3f/bookings",
        ] {
            assert!(!finance_refused(p), "{p} must stay open for an API key");
        }
    }
}
