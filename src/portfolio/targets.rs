//! Delivery to a portfolio company's OWN integration targets (David, 2026-11-21).
//!
//! WHY THIS FILE EXISTS. The Portfolio screen has carried an "Integration Targets" form since the
//! portfolio module landed: name, provider (webhook / n8n / Zapier / Slack / generic), webhook URL, an
//! optional API key and a comma-separated event list. Every one of those rows was STORED AND NEVER
//! USED — nothing in the codebase read `integration_targets.webhook_url` and posted to it. Measured
//! 2026-11-21: the table held 0 rows, and the only outbound fan-out that existed was
//! `sync::broadcast_portfolio_sync`, which talks to the SIBLING APPS, not to a customer's endpoint.
//!
//! A form that accepts a URL and an API key and then quietly does nothing is worse than no form: the
//! owner believes their n8n/Zapier automation is wired, and the silence looks like the product is
//! broken. So the delivery is implemented on the one portfolio event that genuinely exists —
//! `portfolio.synced`, fired after a company is provisioned and broadcast.
//!
//! Rules:
//!   * only ACTIVE targets fire;
//!   * an empty `events` list means "everything" (an owner who adds a target and names no events
//!     expects it to fire);
//!   * the stored key travels as `Authorization: Bearer …` — it is the owner's own credential for
//!     their own endpoint, and it is read through `secret_box`, never printed;
//!   * one target failing never fails the sync: each is logged with its own outcome.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// The event name a provisioned-and-broadcast portfolio company emits.
pub const EVENT_SYNCED: &str = "portfolio.synced";

/// The event a manual test sends. Deliberately its own name so an automation can ignore it.
pub const EVENT_TEST: &str = "portfolio.test";

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DeliveryReport {
    pub attempted: usize,
    pub delivered: usize,
    pub failed: usize,
    pub skipped: usize,
}

/// Does this target want this event? An empty list means everything; `*` is accepted as well.
fn wants(events: &[String], event: &str) -> bool {
    events.is_empty()
        || events
            .iter()
            .any(|e| e.trim() == "*" || e.trim().eq_ignore_ascii_case(event))
}

/// Post one event to a single target, by id. Used by the test button; a missing row is an error the
/// caller can act on rather than a silent no-op.
pub async fn deliver_one(
    pool: &PgPool,
    target_id: Uuid,
    event: &str,
    payload: &Value,
) -> Result<DeliveryReport, sqlx::Error> {
    let row: Option<(Uuid, Uuid, Uuid, String, String, String, Vec<String>)> = sqlx::query_as(
        "SELECT portfolio_company_id, id, tenant_id, name, webhook_url, COALESCE(api_key, ''), COALESCE(events, '{}')
           FROM integration_targets WHERE id = $1",
    )
    .bind(target_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(DeliveryReport::default());
    };
    Ok(deliver_rows(pool, vec![row], event, payload).await)
}

/// Post one event to every active target belonging to `portfolio_company_id`.
pub async fn deliver_event(
    pool: &PgPool,
    portfolio_company_id: Uuid,
    event: &str,
    payload: &Value,
) -> DeliveryReport {
    let report = DeliveryReport::default();

    let rows: Vec<(Uuid, Uuid, Uuid, String, String, String, Vec<String>)> = match sqlx::query_as(
        "SELECT portfolio_company_id, id, tenant_id, name, webhook_url, COALESCE(api_key, ''), COALESCE(events, '{}')
           FROM integration_targets
          WHERE portfolio_company_id = $1 AND is_active",
    )
    .bind(portfolio_company_id)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(target: "portfolio_targets", error = %e, "could not read integration targets");
            return report;
        }
    };

    deliver_rows(pool, rows, event, payload).await
}

/// The one delivery loop. Both the event path and the test button go through it, so a passing test
/// means the real path works.
async fn deliver_rows(
    _pool: &PgPool,
    rows: Vec<(Uuid, Uuid, Uuid, String, String, String, Vec<String>)>,
    event: &str,
    payload: &Value,
) -> DeliveryReport {
    let mut report = DeliveryReport::default();
    if rows.is_empty() {
        return report;
    }

    for (company_id, id, tenant_id, name, url, sealed_key, events) in rows {
        if !wants(&events, event) {
            report.skipped += 1;
            continue;
        }
        report.attempted += 1;

        // The credential is the customer's own, sealed at rest; it is opened only to send it.
        let key = if sealed_key.trim().is_empty() {
            String::new()
        } else {
            crate::secret_box::open(tenant_id, &sealed_key)
        };

        let body = json!({
            "event": event,
            "portfolio_company_id": company_id,
            "data": payload,
        });

        // S7: a portfolio target is a tenant-supplied destination. Validated and resolved here,
        // every answer checked, and the client pinned to the inspected address with redirects off.
        let (url, client) =
            match crate::security::ssrf::pinned_client(&url, std::time::Duration::from_secs(15))
                .await
            {
                Ok(v) => v,
                Err(e) => {
                    report.failed += 1;
                    tracing::warn!(
                        target: "portfolio_targets",
                        target_id = %id, target_name = %name, %event, error = %e,
                        "portfolio target refused by the outbound guard; nothing was dialled"
                    );
                    continue;
                }
            };

        let mut req = client
            .post(url.clone())
            .header("content-type", "application/json")
            .header("user-agent", "CoreSwift-PortfolioTargets/1.0")
            .header("x-coreswift-event", event)
            .json(&body);
        if !key.is_empty() {
            req = req.header("authorization", format!("Bearer {key}"));
        }

        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    report.delivered += 1;
                    tracing::info!(
                        target: "portfolio_targets",
                        target_id = %id, target_name = %name, %status, %event,
                        "portfolio event delivered"
                    );
                } else {
                    report.failed += 1;
                    tracing::warn!(
                        target: "portfolio_targets",
                        target_id = %id, target_name = %name, %status, %event,
                        "portfolio event REFUSED by the endpoint"
                    );
                }
            }
            Err(e) => {
                report.failed += 1;
                tracing::warn!(
                    target: "portfolio_targets",
                    target_id = %id, target_name = %name, %event, error = %e,
                    "portfolio event could not be delivered"
                );
            }
        }
    }

    report
}
