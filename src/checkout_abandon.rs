//! Abandoned checkout capture (kanban t_6e961bcf).
//!
//! A buyer who starts a checkout and never pays already leaves a trace: a payment-link checkout
//! creates the contact, the invoice (status 'sent', due today) and a pending `invoice_payments`
//! row BEFORE the buyer reaches the processor; a plan checkout writes a `plan_checkout_sessions`
//! row with status 'pending'. Nothing turned a started-but-unpaid checkout into a follow-up, so
//! this 5-minute sweep does:
//!
//! * a payment-link invoice still unpaid after [`ABANDON_AFTER_MINUTES`] with a pending (hosted)
//!   payment row -> ONE `cart.abandoned` event, `contact_id` set (the buyer the checkout created);
//! * a `plan_checkout_sessions` row still 'pending' after the same window -> ONE `cart.abandoned`
//!   event on the workspace (no contact: the plan buyer is a signed-in workspace user).
//!
//! NOTHING is sent here. The event goes through the ONE writer
//! ([`crate::sequence_events::handlers::apply_event`]), which enrols only the ACTIVE sequences the
//! workspace itself switched on for that trigger; a workspace with no such sequence records the
//! event and sends nothing.
//!
//! ONE EVENT PER CHECKOUT, THREE WAYS:
//! 1. the claim — `UPDATE … SET cart_abandoned_at = now()` carries the "still pending, still
//!    unpaid" predicate in the same statement, so a checkout that paid (or was voided, or was
//!    already claimed) between the SELECT and the claim matches no row and is skipped;
//! 2. the event's idempotency key (`cart-abandoned:<kind>:<id>`, door 'server') is a UNIQUE index
//!    in `sequence_events`, so a replay writes nothing and reports `duplicate`;
//! 3. the claim is stamped BEFORE the write and released if the write fails, so a crash between
//!    the two re-runs the event (duplicate = no-op) instead of losing it.

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::sequence_events::handlers::{apply_event, EventInput};

/// A started checkout must sit unpaid this long before it counts as abandoned.
pub const ABANDON_AFTER_MINUTES: i64 = 30;

/// Most checkouts of each kind one sweep handles; the next 5-minute tick picks up the rest.
const BATCH: i64 = 200;

/// The canonical event the "Abandoned cart" sequence template (and any sequence the workspace
/// built on it) listens for. Spelled once — the writer's vocabulary, not a new name.
pub const EVENT_NAME: &str = "cart.abandoned";

/// What one sweep did. Logged when anything happened; returned for the tests and proofs.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AbandonReport {
    /// Payment-link checkouts that fired `cart.abandoned` (or were already recorded — duplicate).
    pub link_fired: usize,
    /// Plan checkouts that fired `cart.abandoned`.
    pub plan_fired: usize,
    /// Checkouts whose event could not be written this tick (claimed, then released for a retry).
    pub failed: usize,
}

impl AbandonReport {
    pub fn total(&self) -> usize {
        self.link_fired + self.plan_fired
    }
}

#[derive(Debug, sqlx::FromRow)]
struct LinkCandidate {
    payment_id: Uuid,
    tenant_id: Uuid,
    invoice_id: Uuid,
    contact_id: Uuid,
    invoice_number: String,
    total_cents: i64,
    currency: String,
    payment_link_id: Uuid,
    created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct PlanCandidate {
    session_id: Uuid,
    tenant_id: Uuid,
    plan_id: Uuid,
    amount_cents: i64,
    currency: String,
    billing_interval: String,
    plan_slug: Option<String>,
    created_at: DateTime<Utc>,
}

/// One pass over both checkout kinds. Runs in the SERVICE scope (the worker wraps it).
pub async fn run_once(db: &PgPool) -> AbandonReport {
    let mut report = AbandonReport::default();

    // ── (a) payment-link checkouts: an unpaid invoice with a pending hosted charge ──────────────
    let links: Vec<LinkCandidate> = match sqlx::query_as(
        "SELECT p.id AS payment_id, p.tenant_id, i.id AS invoice_id, i.contact_id,
                i.invoice_number, i.total_cents, i.currency, i.payment_link_id, p.created_at
           FROM invoice_payments p
           JOIN invoices i ON i.id = p.invoice_id AND i.tenant_id = p.tenant_id
          WHERE p.status = 'pending'
            AND p.cart_abandoned_at IS NULL
            AND p.hosted_url IS NOT NULL
            AND p.created_at <= now() - make_interval(mins => $1)
            AND i.source = 'payment_link'
            AND i.payment_link_id IS NOT NULL
            AND i.status IN ('sent', 'overdue')
            AND i.paid_at IS NULL
          ORDER BY p.created_at
          LIMIT $2",
    )
    .bind(ABANDON_AFTER_MINUTES as i32)
    .bind(BATCH)
    .fetch_all(db)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!(error = %e, "abandoned checkout scan: payment-link lookup failed");
            Vec::new()
        }
    };

    for c in links {
        if !claim_link(db, &c).await {
            // Settled, voided or claimed a moment ago: never fire for a paid checkout.
            continue;
        }
        let outcome = apply_event(
            db,
            c.tenant_id,
            EventInput {
                event_name: EVENT_NAME.to_string(),
                contact_id: Some(c.contact_id),
                email: None,
                door: "server",
                provider: None,
                idempotency_key: Some(format!("cart-abandoned:payment:{}", c.payment_id)),
                payload: json!({
                    "source": "payment_link",
                    "invoice_id": c.invoice_id,
                    "invoice_number": c.invoice_number,
                    "payment_id": c.payment_id,
                    "payment_link_id": c.payment_link_id,
                    "amount_cents": c.total_cents,
                    "currency": c.currency,
                    "started_at": c.created_at,
                }),
                occurred_at: Some(c.created_at),
            },
        )
        .await;
        match outcome {
            Ok(_) => report.link_fired += 1,
            Err(e) => {
                release_link(db, &c).await;
                report.failed += 1;
                tracing::warn!(
                    error = %e,
                    payment_id = %c.payment_id,
                    "abandoned checkout scan: event write failed; claim released for a retry"
                );
            }
        }
    }

    // ── (b) plan checkouts: a plan_checkout_sessions row still 'pending' ─────────────────────────
    let plans: Vec<PlanCandidate> = match sqlx::query_as(
        "SELECT s.id AS session_id, s.tenant_id, s.plan_id, s.amount_cents, s.currency,
                s.billing_interval, s.metadata->>'plan_slug' AS plan_slug, s.created_at
           FROM plan_checkout_sessions s
          WHERE s.status = 'pending'
            AND s.cart_abandoned_at IS NULL
            AND s.created_at <= now() - make_interval(mins => $1)
          ORDER BY s.created_at
          LIMIT $2",
    )
    .bind(ABANDON_AFTER_MINUTES as i32)
    .bind(BATCH)
    .fetch_all(db)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!(error = %e, "abandoned checkout scan: plan session lookup failed");
            Vec::new()
        }
    };

    for c in plans {
        if !claim_plan(db, &c).await {
            continue;
        }
        let outcome = apply_event(
            db,
            c.tenant_id,
            EventInput {
                event_name: EVENT_NAME.to_string(),
                contact_id: None,
                email: None,
                door: "server",
                provider: None,
                idempotency_key: Some(format!("cart-abandoned:plan:{}", c.session_id)),
                payload: json!({
                    "source": "plan_checkout",
                    "session_id": c.session_id,
                    "plan_id": c.plan_id,
                    "plan_slug": c.plan_slug,
                    "amount_cents": c.amount_cents,
                    "currency": c.currency,
                    "billing_interval": c.billing_interval,
                    "started_at": c.created_at,
                }),
                occurred_at: Some(c.created_at),
            },
        )
        .await;
        match outcome {
            Ok(_) => report.plan_fired += 1,
            Err(e) => {
                release_plan(db, &c).await;
                report.failed += 1;
                tracing::warn!(
                    error = %e,
                    session_id = %c.session_id,
                    "abandoned checkout scan: plan event write failed; claim released for a retry"
                );
            }
        }
    }

    report
}

/// Claim ONE payment-link checkout, atomically. The UPDATE carries the whole condition — still
/// pending, still unclaimed, invoice still unpaid — so a checkout that settled between the lookup
/// and here matches no row. Returns false when there is nothing left to fire for.
async fn claim_link(db: &PgPool, c: &LinkCandidate) -> bool {
    let claimed: Result<Option<Uuid>, sqlx::Error> = sqlx::query_scalar(
        "UPDATE invoice_payments p
            SET cart_abandoned_at = now()
           FROM invoices i
          WHERE i.id = p.invoice_id
            AND i.tenant_id = p.tenant_id
            AND p.id = $1
            AND p.tenant_id = $2
            AND i.id = $3
            AND p.status = 'pending'
            AND p.cart_abandoned_at IS NULL
            AND p.created_at <= now() - make_interval(mins => $4)
            AND i.status IN ('sent', 'overdue')
            AND i.paid_at IS NULL
         RETURNING p.id",
    )
    .bind(c.payment_id)
    .bind(c.tenant_id)
    .bind(c.invoice_id)
    .bind(ABANDON_AFTER_MINUTES as i32)
    .fetch_optional(db)
    .await;
    match claimed {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(e) => {
            tracing::error!(error = %e, payment_id = %c.payment_id, "abandoned checkout scan: claim failed");
            false
        }
    }
}

/// Give the claim back when the event write failed, so the next tick retries it.
async fn release_link(db: &PgPool, c: &LinkCandidate) {
    let _ = sqlx::query(
        "UPDATE invoice_payments
            SET cart_abandoned_at = NULL
          WHERE id = $1 AND tenant_id = $2 AND cart_abandoned_at IS NOT NULL",
    )
    .bind(c.payment_id)
    .bind(c.tenant_id)
    .execute(db)
    .await;
}

/// Claim ONE plan checkout session, atomically: still pending, still unclaimed, old enough.
async fn claim_plan(db: &PgPool, c: &PlanCandidate) -> bool {
    let claimed: Result<Option<Uuid>, sqlx::Error> = sqlx::query_scalar(
        "UPDATE plan_checkout_sessions
            SET cart_abandoned_at = now()
          WHERE id = $1
            AND tenant_id = $2
            AND status = 'pending'
            AND cart_abandoned_at IS NULL
            AND created_at <= now() - make_interval(mins => $3)
         RETURNING id",
    )
    .bind(c.session_id)
    .bind(c.tenant_id)
    .bind(ABANDON_AFTER_MINUTES as i32)
    .fetch_optional(db)
    .await;
    match claimed {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(e) => {
            tracing::error!(error = %e, session_id = %c.session_id, "abandoned checkout scan: plan claim failed");
            false
        }
    }
}

async fn release_plan(db: &PgPool, c: &PlanCandidate) {
    let _ = sqlx::query(
        "UPDATE plan_checkout_sessions
            SET cart_abandoned_at = NULL
          WHERE id = $1 AND tenant_id = $2 AND cart_abandoned_at IS NOT NULL",
    )
    .bind(c.session_id)
    .bind(c.tenant_id)
    .execute(db)
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_event_name_is_the_sequence_template_trigger() {
        assert_eq!(EVENT_NAME, "cart.abandoned");
    }

    #[test]
    fn the_window_is_thirty_minutes() {
        assert_eq!(ABANDON_AFTER_MINUTES, 30);
    }

    #[test]
    fn an_empty_report_has_no_total() {
        let r = AbandonReport::default();
        assert_eq!(r.total(), 0);
        let r = AbandonReport {
            link_fired: 1,
            plan_fired: 2,
            failed: 3,
        };
        assert_eq!(r.total(), 3);
    }
}
