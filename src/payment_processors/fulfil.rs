//! WHAT A VERIFIED PAYMENT DOES — the one place a signed event is allowed to change money state
//! (kanban t_d1a19cf8).
//!
//! Before this, `webhooks.rs` verified a delivery, wrote it to `payment_webhook_events` and stopped:
//! nothing a buyer paid for ever arrived. The card's rule is exact — the workspace's plan changes when
//! the PROCESSOR's verified webhook says so, never when the buyer's browser comes back from the hosted
//! page (a return URL is a claim a browser makes; a signed event is the processor speaking).
//!
//! The contract, all of it load-bearing:
//!   * Runs ONLY after signature verification and ONLY for a delivery that was newly recorded. A replay
//!     is refused by the unique index before this module is reached, and every write here is additionally
//!     guarded on `status = 'pending'` / `payment_status = 'unpaid'`, so a second delivery of the same
//!     payment can never seat a plan twice.
//!   * Matches on the PROCESSOR's own handles (Stripe `cs_…`, NMI token id / transaction id, EPI session
//!     id) plus the app handle carried through the provider's reference field. The amount is not
//!     re-derived here; the row already says what was owed.
//!   * An event that names no pending row is still RECORDED as evidence and changes nothing — it is not
//!     an error, and a forged-but-signed-for-another-install delivery cannot seat anything.

use crate::errors::AppError;
use crate::payment_processors::slots;
use crate::AppState;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

/// What a verified delivery produced. Stored beside the evidence row (`payment_webhook_events.fulfilment`)
/// so an operator can read, per event, whether it seated a plan, paid a booking, or changed nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    PlanActivated,
    BookingPaid,
    InvoicePaid,
    NoMoneyChange,
    NoMatch,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::PlanActivated => "plan_activated",
            Outcome::BookingPaid => "booking_paid",
            Outcome::InvoicePaid => "invoice_paid",
            Outcome::NoMoneyChange => "no_money_change",
            Outcome::NoMatch => "no_match",
        }
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// Does this event say money was taken? Provider vocabularies differ; the app accepts the documented
/// success events and nothing else.
pub fn says_paid(provider: &str, payload: &Value) -> bool {
    let ty = ["type", "event_type", "event", "action"]
        .iter()
        .filter_map(|k| payload.get(*k).and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();

    match provider {
        "stripe" => {
            let session_paid = ty.contains("checkout.session.completed")
                || ty.contains("payment_intent.succeeded")
                || ty.contains("invoice.paid");
            // An async payment method completes the session while still `unpaid`.
            let explicitly_unpaid = payload
                .get("data")
                .and_then(|d| d.get("object"))
                .and_then(|o| o.get("payment_status"))
                .and_then(Value::as_str)
                .map(|s| s.eq_ignore_ascii_case("unpaid"))
                .unwrap_or(false);
            session_paid && !explicitly_unpaid
        }
        "epi" => {
            ty.contains("completed")
                || ty.contains("succeeded")
                || ty.contains("payment.success")
                || ty.contains("paid")
        }
        "nmi" => {
            // NMI's vocabulary is `transaction.sale.success` / `.failure`, so "sale" alone is not
            // enough: a failure names the sale too. A refusal always wins.
            let refused = ty.contains("fail")
                || ty.contains("declin")
                || ty.contains("error")
                || text(payload.get("response")).as_deref() == Some("2");
            !refused
                && (ty.contains("success")
                    || ty.contains("sale")
                    || text(payload.get("response")).as_deref() == Some("1"))
        }
        "paypal" => {
            // PayPal's paid vocabulary. `PAYMENT.CAPTURE.COMPLETED` is the capture (the money);
            // `CHECKOUT.ORDER.COMPLETED` is the approved order. A denial never counts.
            let refused = ty.contains("denied") || ty.contains("declined") || ty.contains("fail");
            !refused
                && (ty.contains("capture.completed")
                    || ty.contains("payment.capture.completed")
                    || ty.contains("checkout.order.completed")
                    || ty.contains("sale.completed"))
        }
        _ => false,
    }
}

/// Every id this delivery carries that could name our row: the processor's own handles and the app
/// handle that travelled as a reference/order id.
pub fn candidate_ids(provider: &str, payload: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let object = payload.get("data").and_then(|d| d.get("object"));
    let mut push = |v: Option<&Value>| {
        if let Some(s) = text(v) {
            out.push(s);
        }
    };

    match provider {
        "stripe" | "epi" => {
            if let Some(o) = object {
                push(o.get("id"));
                if let Some(m) = o.get("metadata") {
                    push(m.get("cs_session"));
                }
                push(o.get("payment_intent"));
                push(o.get("session_id"));
            }
            for key in [
                "session_id",
                "checkout_session_id",
                "payment_id",
                "reference",
                "transaction_id",
            ] {
                push(payload.get(key));
            }
            if let Some(m) = payload.get("metadata") {
                push(m.get("cs_session"));
            }
        }
        "nmi" => {
            for key in [
                "transactionid",
                "transaction_id",
                "orderid",
                "order_id",
                "order-id",
                "merchant-defined-field-1",
                "merchant_defined_field_1",
                "token_id",
                "token-id",
            ] {
                push(payload.get(key));
            }
            if let Some(o) = object {
                for key in ["transactionid", "transaction_id", "orderid", "order_id"] {
                    push(o.get(key));
                }
            }
        }
        "paypal" => {
            // The event's `resource` is the capture or the order. `supplementary_data.related_ids
            // .order_id` is PayPal's own pointer from a capture back to the order we created — the
            // id in `plan_checkout_sessions.provider_session_id`.
            if let Some(resource) = payload.get("resource") {
                push(resource.get("id"));
                push(resource.get("custom_id"));
                if let Some(related) = resource
                    .get("supplementary_data")
                    .and_then(|d| d.get("related_ids"))
                {
                    push(related.get("order_id"));
                }
                if let Some(purchase) = resource
                    .get("purchase_units")
                    .and_then(Value::as_array)
                    .and_then(|u| u.first())
                {
                    push(purchase.get("reference_id"));
                    push(purchase.get("custom_id"));
                    if let Some(capture) = purchase
                        .get("payments")
                        .and_then(|p| p.get("captures"))
                        .and_then(Value::as_array)
                        .and_then(|c| c.first())
                    {
                        push(capture.get("id"));
                    }
                }
            }
            for key in ["order_id", "id", "reference_id"] {
                push(payload.get(key));
            }
        }
        _ => {}
    }

    out.sort();
    out.dedup();
    out
}

/// The processor's own transaction/reference id, for the row's audit trail.
fn transaction_id(provider: &str, payload: &Value) -> Option<String> {
    let object = payload.get("data").and_then(|d| d.get("object"));
    let keys: &[&str] = match provider {
        "stripe" => &["payment_intent", "id"],
        "epi" => &["transaction_id", "payment_id", "id"],
        "paypal" => &["id"],
        _ => &["transactionid", "transaction_id", "authcode"],
    };
    // PayPal carries its payload under `resource`, not `data.object`.
    let resource = payload.get("resource");
    for key in keys {
        if let Some(s) = text(payload.get(*key)) {
            return Some(s);
        }
        if let Some(s) = object.and_then(|o| text(o.get(*key))) {
            return Some(s);
        }
        if let Some(s) = resource.and_then(|o| text(o.get(*key))) {
            return Some(s);
        }
    }
    None
}

/// Apply a verified delivery. Answers what it did, so the receiver can say so in its log and in the
/// evidence row. Never returns an error for "nothing matched" — that is a legitimate outcome.
pub async fn after_verified(
    state: &AppState,
    tenant_id: Uuid,
    provider: &str,
    payload: &Value,
) -> Result<Outcome, AppError> {
    let db = &state.db;
    if !says_paid(provider, payload) {
        return Ok(Outcome::NoMoneyChange);
    }
    let ids = candidate_ids(provider, payload);
    if ids.is_empty() {
        return Ok(Outcome::NoMatch);
    }
    let txn = transaction_id(provider, payload);

    // ── A PLAN PURCHASE ─────────────────────────────────────────────────────────────────────────
    // THE TENANT IS RESOLVED FROM OUR OWN ROW, never from the workspace whose signing secret happened to
    // verify the body. The operator's processor charges for a BUYER's workspace, so the two are different
    // tenants by design; matching on the processor's own handle (unique per provider) and then reading the
    // row's tenant is the only correct — and the only tenancy-safe — way round.
    let paid: Option<(Uuid, Uuid, Uuid, String, i64)> = sqlx::query_as(
        "UPDATE plan_checkout_sessions \
            SET status = 'paid', paid_at = NOW(), \
                provider_transaction_id = COALESCE($3, provider_transaction_id) \
          WHERE provider = $1 AND status = 'pending' \
            AND (provider_session_id = ANY($2) OR id::text = ANY($2)) \
          RETURNING id, tenant_id, plan_id, billing_interval, amount_cents",
    )
    .bind(provider)
    .bind(&ids)
    .bind(txn.as_deref())
    .fetch_optional(db)
    .await?;

    if let Some((session_id, buyer_tenant, plan_id, interval, amount_cents)) = paid {
        crate::billing::checkout::seat_paid_plan(
            state,
            buyer_tenant,
            plan_id,
            &interval,
            session_id,
        )
        .await?;
        // Same contract as the operator's own plan assignment: a PAID plan tells the referrer.
        crate::billing::handlers::attribute_plan_upgrade(state, tenant_id, plan_id).await;
        // …and the buyer's CRM card carries the product tag (kanban t_2e9c4d0e): the same purchase
        // path every selling app uses, called in-process after the plan committed. BEST EFFORT on
        // purpose — a CRM card must never unseat a plan a customer paid for; the failure is logged
        // with the session id so the missing card is attributable.
        match crate::inbound::purchase_sync::record_plan_purchase(
            state,
            buyer_tenant,
            plan_id,
            session_id,
        )
        .await
        {
            Ok(synced) => tracing::info!(
                tenant = %buyer_tenant,
                contact = %synced.contact_id,
                tag = %synced.tag,
                created_new = synced.created_new,
                tag_applied = synced.tag_applied,
                "paid plan tagged the buyer's CRM card"
            ),
            Err(e) => tracing::warn!(
                tenant = %buyer_tenant,
                session = %session_id,
                error = %e,
                "paid plan could not tag the buyer's CRM card"
            ),
        }
        tracing::info!(
            tenant = %buyer_tenant,
            provider,
            plan_id = %plan_id,
            interval = %interval,
            amount_cents,
            session = %session_id,
            txn = txn.as_deref().unwrap_or("(none)"),
            "verified payment seated a plan"
        );
        // The evidence row says what the delivery did, beside the delivery itself.
        let _ = sqlx::query(
            "UPDATE payment_webhook_events SET fulfilment = 'plan_activated' \
              WHERE tenant_id = $1 AND provider = $2 AND replay_key = $3",
        )
        .bind(tenant_id)
        .bind(provider)
        .bind(
            payload
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string),
        )
        .execute(db)
        .await;
        return Ok(Outcome::PlanActivated);
    }

    // ── A BOOKING DEPOSIT ───────────────────────────────────────────────────────────────────────
    let booking: Option<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE booking_orders \
            SET payment_status = 'paid', paid_at = NOW(), \
                status = CASE WHEN status = 'cancelled' THEN status ELSE 'confirmed' END, \
                payment_reference = COALESCE($2, payment_reference) \
          WHERE processor_session_id = ANY($1) AND payment_status = 'unpaid' \
          RETURNING id, tenant_id",
    )
    .bind(&ids)
    .bind(txn.as_deref())
    .fetch_optional(db)
    .await?;

    if let Some((order_id, booking_tenant)) = booking {
        tracing::info!(
            tenant = %booking_tenant,
            provider,
            order = %order_id,
            txn = txn.as_deref().unwrap_or("(none)"),
            "verified payment paid a booking deposit"
        );
        // ── THE MONEY ALREADY ARRIVED, SO THIS DOOR NEVER REFUSES — IT LINKS (kanban t_939b2e68) ──
        // The paid booking feeds the purchases ledger, and the ledger needs a contact. A checkout that
        // names nobody (an older order, a sponsor who typed an address the CRM does not know) would
        // otherwise vanish from every lifetime figure. This tries the deterministic match and does
        // nothing when it cannot: refusing a provider's verified payment is not an option.
        match crate::sales_linkage::link_sale(
            db,
            booking_tenant,
            crate::sales_linkage::SaleTable::BookingOrder,
            order_id,
        )
        .await
        {
            Ok(found) if found.is_new_link() => tracing::info!(
                order = %order_id,
                by = found.linked_by().unwrap_or("?"),
                "the paid booking named its contact from the address on it"
            ),
            Ok(_) => tracing::warn!(
                order = %order_id,
                "the paid booking still names nobody — it cannot be counted in any lifetime figure"
            ),
            Err(e) => tracing::error!(order = %order_id, error = %e,
                "could not attempt to link the paid booking to a contact"),
        }
        return Ok(Outcome::BookingPaid);
    }

    // ── AN INVOICE PAYMENT (kanban t_b921e0e6, Card 6) ─────────────────────────────────────────
    // The invoice connector's own row: the UPDATE is guarded on status = 'pending', so a repeated
    // delivery matches nothing and a double press of Pay records one payment.
    match crate::invoices::payments::apply_verified_payment(state, provider, &ids, txn.as_deref())
        .await
    {
        Ok(true) => return Ok(Outcome::InvoicePaid),
        Ok(false) => {}
        Err(e) => {
            tracing::error!(provider, error = %e,
                "a verified payment could not be applied to its invoice — an operator must check this event");
            return Err(e);
        }
    }

    Ok(Outcome::NoMatch)
}

/// The processor a workspace's own checkout should use: its own choice, falling back to the platform's.
/// Kept here so the booking arm and the plan arm answer the same question the same way.
pub async fn workspace_processor(db: &PgPool, tenant_id: Uuid) -> Option<String> {
    slots::active_for(db, tenant_id)
        .await
        .map(|(provider, _)| provider)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_providers_success_event_is_recognised() {
        assert!(says_paid(
            "stripe",
            &json!({"type":"checkout.session.completed","data":{"object":{"id":"cs_1","payment_status":"paid"}}})
        ));
        // An async method completes but is not paid yet: nothing changes.
        assert!(!says_paid(
            "stripe",
            &json!({"type":"checkout.session.completed","data":{"object":{"id":"cs_1","payment_status":"unpaid"}}})
        ));
        assert!(!says_paid(
            "stripe",
            &json!({"type":"checkout.session.expired"})
        ));
        assert!(says_paid(
            "epi",
            &json!({"type":"checkout.session.completed","data":{"object":{"id":"s_1"}}})
        ));
        assert!(says_paid(
            "nmi",
            &json!({"event":"transaction.sale.success","transactionid":"123"})
        ));
        assert!(!says_paid(
            "nmi",
            &json!({"event":"transaction.sale.failure"})
        ));
    }

    #[test]
    fn ids_are_collected_from_the_providers_own_places() {
        let stripe = json!({
            "type":"checkout.session.completed",
            "data":{"object":{"id":"cs_test_1","metadata":{"cs_session":"7b0e"}}}
        });
        assert!(candidate_ids("stripe", &stripe).contains(&"cs_test_1".to_string()));
        assert!(candidate_ids("stripe", &stripe).contains(&"7b0e".to_string()));

        let nmi =
            json!({"transactionid":"9100","orderid":"7b0e","merchant-defined-field-1":"7b0e"});
        let ids = candidate_ids("nmi", &nmi);
        assert!(ids.contains(&"9100".to_string()));
        assert!(ids.contains(&"7b0e".to_string()));
        // Duplicates are collapsed: a repeated handle must not look like two matches.
        assert_eq!(ids.iter().filter(|i| *i == "7b0e").count(), 1);
    }

    #[test]
    fn an_event_with_no_handles_matches_nothing() {
        assert!(candidate_ids("epi", &json!({"type":"checkout.session.completed"})).is_empty());
    }
}
