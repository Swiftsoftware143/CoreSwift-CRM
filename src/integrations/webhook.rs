//! Outbound delivery for the tenant-facing **Outgoing Webhook Endpoints** feature.
//!
//! Registration/CRUD lives in `src/integrations/handlers.rs` (`/api/integrations/webhooks`, its own
//! `webhooks` plan module — Enterprise/Agency). This module is the SENDER.
//!
//! DELIVERY IS A QUEUE, NOT A SPAWN (ARCHITECTURE.md §2(b), card t_2d83618d M4). Until this change
//! every dispatch spawned a task that retried inside the process: a restart mid-send lost the event,
//! and nothing recorded a failure a human could see. Now `dispatch_webhook` writes one
//! `delivery_job` row per endpoint and returns; the outbox worker delivers it on the standard's
//! retry ladder (1m, 5m, 30m, 2h, 6h) and a job that exhausts its attempts becomes `dead` where a
//! human can see it.
//!
//! Delivery contract (mirrored for integrators in `public/guide.html`):
//!   * POST, `content-type: application/json`, body
//!     `{"event","tenant_id","webhook_id","delivered_at","data"}` where `data` is the event payload.
//!   * `X-CoreSwift-Event: <event_type>`
//!   * `X-CoreSwift-Delivery: <endpoint id>`, `X-CoreSwift-Delivery-Attempt: <n>`
//!   * `X-CoreSwift-Signature: t=<unix seconds>,v1=<hex hmac_sha256(secret, "<t>.<raw body>")>`
//!     only when the endpoint has a signing secret (unsealed from `webhook_endpoints.secret`).
//!   * `events` filter: an endpoint with an EMPTY `events` array subscribes to EVERY event; a
//!     non-empty array subscribes to exactly the listed event types.
//!   * `is_active = false` endpoints receive nothing.
//!   * A 2xx is success; anything else (3xx included — redirects are NOT followed) is a failed
//!     attempt. Success stamps `last_triggered_at` and clears `failure_count`; failure increments it.
//!
//! The endpoint's SECRET never enters the queue: the job row carries the endpoint id, and the worker
//! resolves and unseals the secret at send time.

use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::{PgPool, Row};
use std::time::Duration;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

/// `hmac_sha256(secret, "{t}.{raw body}")`, rendered as the header value documented above.
fn sign(secret: &str, timestamp: i64, body: &[u8]) -> Option<String> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    Some(format!(
        "t={},v1={}",
        timestamp,
        hex::encode(mac.finalize().into_bytes())
    ))
}

/// Queue `event`/`payload` for every ACTIVE endpoint this tenant has registered for that event.
///
/// One `delivery_job` row per endpoint, written BEFORE anything is attempted, so a crash between the
/// event and the delivery leaves durable work instead of a lost message. A queue failure is logged
/// and never fails the caller's own request.
pub async fn dispatch_webhook(db: &PgPool, tenant_id: Uuid, event: &str, payload: &Value) {
    let endpoints = match sqlx::query(
        r#"SELECT id, url
             FROM webhook_endpoints
            WHERE tenant_id = $1
              AND is_active = true
              AND (COALESCE(array_length(events, 1), 0) = 0 OR $2 = ANY(events))
            ORDER BY created_at ASC"#,
    )
    .bind(tenant_id)
    .bind(event)
    .fetch_all(db)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(error = %e, tenant = %tenant_id, event = %event, "could not load webhook endpoints");
            return;
        }
    };

    if endpoints.is_empty() {
        return;
    }

    for row in endpoints {
        let endpoint_id: Uuid = row.get("id");
        let url: String = row.get("url");
        // The envelope id is per (endpoint, dispatch): a second identical event is a NEW delivery,
        // while a retried dispatch of the same envelope collapses onto the same job.
        let envelope = Uuid::new_v4();
        let queued = json!({
            "event": event,
            "webhook_id": endpoint_id,
            "data": payload,
        });
        match crate::outbox::enqueue(db, tenant_id, envelope, "webhook", &url, queued).await {
            Ok(e) => tracing::info!(
                job = %e.id,
                inserted = e.inserted,
                endpoint = %endpoint_id,
                event = %event,
                "outbound webhook queued"
            ),
            Err(e) => tracing::warn!(
                error = %e,
                endpoint = %endpoint_id,
                event = %event,
                "could not queue outbound webhook"
            ),
        }
    }
}

/// Deliver ONE claimed `webhook` job. Returns the HTTP status on success and a
/// `(reason, status_code)` pair on failure — the outbox records both and decides the retry.
pub async fn deliver_job(
    db: &PgPool,
    tenant_id: Uuid,
    job_id: Uuid,
    attempt: i32,
    payload: &Value,
) -> Result<i32, (String, Option<i32>)> {
    let endpoint_id: Uuid = payload
        .get("webhook_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| ("job payload has no webhook_id".to_string(), None))?;
    let event = payload
        .get("event")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let data = payload.get("data").cloned().unwrap_or(Value::Null);

    // The ROW is authoritative for the URL, the secret and the timeout: an endpoint edited after the
    // event was queued must deliver to its CURRENT destination, and a deleted endpoint must not be
    // dialled at all.
    let row = sqlx::query(
        r#"SELECT url, secret, COALESCE(timeout_ms, 5000) AS timeout_ms, is_active, tenant_id
             FROM webhook_endpoints WHERE id = $1"#,
    )
    .bind(endpoint_id)
    .fetch_optional(db)
    .await
    .map_err(|e| (format!("could not load the endpoint: {e}"), None))?
    .ok_or_else(|| {
        (
            "the endpoint no longer exists; nothing to deliver to".to_string(),
            None,
        )
    })?;

    let row_tenant: Uuid = row.get("tenant_id");
    if row_tenant != tenant_id {
        return Err((
            "endpoint belongs to a different workspace than the queued job".to_string(),
            None,
        ));
    }
    if !row.get::<bool, _>("is_active") {
        return Err((
            "the endpoint was deactivated after the event was queued".to_string(),
            None,
        ));
    }

    let url: String = row.get("url");
    let secret = row
        .get::<Option<String>, _>("secret")
        .as_deref()
        .map(|stored| crate::secret_box::open(tenant_id, stored))
        .unwrap_or_default();
    let timeout = Duration::from_millis(row.get::<i32, _>("timeout_ms").clamp(1, 120_000) as u64);

    let body = json!({
        "event": event,
        "tenant_id": tenant_id,
        "webhook_id": endpoint_id,
        "delivered_at": chrono::Utc::now().to_rfc3339(),
        "data": data,
    });
    let body_bytes = serde_json::to_vec(&body)
        .map_err(|e| (format!("could not serialise the webhook body: {e}"), None))?;

    let timestamp = chrono::Utc::now().timestamp();
    let signature = (!secret.trim().is_empty())
        .then(|| sign(&secret, timestamp, &body_bytes))
        .flatten();

    // S7: validated + resolved here, the validated address pinned, redirects off.
    let (url, client) = crate::security::ssrf::pinned_client(url.trim(), timeout)
        .await
        .map_err(|e| {
            (
                format!("destination refused by the outbound guard: {e}"),
                None,
            )
        })?;

    let mut request = client
        .post(url)
        .header("content-type", "application/json")
        .header("x-coreswift-event", event.clone())
        .header("x-coreswift-delivery", endpoint_id.to_string())
        .header("x-coreswift-delivery-attempt", attempt.to_string())
        .timeout(timeout)
        .body(body_bytes);
    if let Some(sig) = signature.as_deref() {
        request = request.header("x-coreswift-signature", sig);
    }

    let status = match request.send().await {
        Ok(resp) => resp.status(),
        Err(e) => return Err((format!("outbound request failed: {e}"), None)),
    };

    if status.is_success() {
        if let Err(e) = sqlx::query(
            "UPDATE webhook_endpoints SET last_triggered_at = NOW(), failure_count = 0 WHERE id = $1",
        )
        .bind(endpoint_id)
        .execute(db)
        .await
        {
            tracing::warn!(error = %e, endpoint = %endpoint_id, "could not record webhook success");
        }
        tracing::info!(job = %job_id, endpoint = %endpoint_id, event = %event, "outbound webhook delivered");
        Ok(status.as_u16() as i32)
    } else {
        if let Err(e) = sqlx::query(
            "UPDATE webhook_endpoints SET failure_count = COALESCE(failure_count, 0) + 1 WHERE id = $1",
        )
        .bind(endpoint_id)
        .execute(db)
        .await
        {
            tracing::warn!(error = %e, endpoint = %endpoint_id, "could not record webhook failure");
        }
        Err((
            format!("endpoint answered HTTP {}", status.as_u16()),
            Some(status.as_u16() as i32),
        ))
    }
}
