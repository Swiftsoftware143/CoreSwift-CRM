//! Push notifications — the Expo sender, the per-user preference gate and the device fan-out.
//!
//! Every notice the workspace writes into `notifications` is pushed to the recipient's active
//! phones through Expo's push service (`https://exp.host/--/api/v2/push/send`), after two gates:
//!
//!   1. the user's own switch for this notification TYPE (`notification_preferences.types`), and
//!   2. the user's quiet hours in their own time zone.
//!
//! A device Expo answers `DeviceNotRegistered` for — immediately on the ticket, or later on the
//! receipt — is set `is_active = false` (`notification_devices`), never deleted and never retried.
//!
//! # Configuration (environment, never hard-coded)
//!
//! * `EXPO_ACCESS_TOKEN`   — optional Expo access token (enhanced push security). Sent as a bearer
//!                           when present. Absent = Expo's public push endpoint, which is how the
//!                           App's phones are addressed unless the Expo project turns security on.
//! * `EXPO_PUSH_SEND_URL`  — optional override of the push endpoint (default Expo's). An EMPTY
//!                           value disables push: every attempt logs once and skips — the server
//!                           keeps serving, nothing fails.
//! * `EXPO_PUSH_RECEIPTS_URL` — optional override of the receipt endpoint (default Expo's).
//!
//! A missing or blank configuration never fails a request: [`deliver`] logs and returns. The send
//! is drained by the worker's own pass (`process_queue`), off the writer's task, so creating a
//! notification can never wait on — or be broken by — Expo.

use chrono::{DateTime, Timelike, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use uuid::Uuid;

/// The notification types a person can switch on or off, in the order the phone lists them.
/// `key` is the value stored in `notification_preferences.types` and sent as the push's
/// `data.type`; `label` is the plain-words wording the phone shows (never the raw key).
pub const PUSH_TYPES: [(&str, &str); 6] = [
    ("due_task", "Due tasks"),
    ("new_lead", "New leads"),
    ("deal", "Deals"),
    ("message", "Messages and mentions"),
    ("support_ticket", "Support tickets"),
    ("info", "Other account alerts"),
];

pub const DEFAULT_SEND_URL: &str = "https://exp.host/--/api/v2/push/send";
pub const DEFAULT_RECEIPTS_URL: &str = "https://exp.host/--/api/v2/push/getReceipts";

/// Expo accepts at most 100 messages per request.
const EXPO_CHUNK: usize = 100;
/// Receipts are fetched at most 300 ticket ids per request.
const RECEIPT_CHUNK: usize = 300;

/// Static flag so the "push is off" line is logged once per process, not on every notice.
static CONFIG_LOGGED_OFF: AtomicBool = AtomicBool::new(false);
static CONFIG_LOGGED_PUBLIC: AtomicBool = AtomicBool::new(false);

/// Map a `notifications.notification_type` value (or NULL / 'info' / a legacy label) to the
/// preference key the user's switch controls. Anything unrecognised is an ordinary account
/// alert (`info`) — it is never silently unpushable and never always-on without a switch.
pub fn pref_key(notification_type: Option<&str>) -> &'static str {
    let raw = notification_type
        .unwrap_or("info")
        .trim()
        .to_ascii_lowercase();
    match raw.as_str() {
        "due_task" | "task_due" | "task.due" => "due_task",
        "new_lead" | "lead" | "contact.created" | "new_contact" => "new_lead",
        "deal" | "deal.created" | "opportunity" => "deal",
        "message" | "mention" | "message.created" => "message",
        "support_ticket" | "ticket" => "support_ticket",
        _ => "info",
    }
}

/// The deep link the phone opens when the push is tapped. The phone app's contract is
/// `coreswift://<screen>` (`today`, `inbox`, `deals`, `contacts`, `contact/<id>`).
pub fn deep_link(key: &str, metadata: &Value) -> String {
    match key {
        "due_task" => "coreswift://today".to_string(),
        "new_lead" => match metadata
            .get("contact_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            Some(id) => format!("coreswift://contact/{id}"),
            None => "coreswift://contacts".to_string(),
        },
        "deal" => "coreswift://deals".to_string(),
        "message" | "support_ticket" => "coreswift://inbox".to_string(),
        _ => "coreswift://today".to_string(),
    }
}

/// The user's stored push preferences (`notification_preferences`), or the defaults when the
/// user has never saved any: every type ON, quiet hours off.
#[derive(Debug, Clone)]
pub struct PushPrefs {
    pub due_task: bool,
    pub new_lead: bool,
    pub deal: bool,
    pub message: bool,
    pub support_ticket: bool,
    pub info: bool,
    pub quiet_hours_enabled: bool,
    pub quiet_start: Option<String>,
    pub quiet_end: Option<String>,
    pub timezone: String,
}

impl Default for PushPrefs {
    fn default() -> Self {
        Self {
            due_task: true,
            new_lead: true,
            deal: true,
            message: true,
            support_ticket: true,
            info: true,
            quiet_hours_enabled: false,
            quiet_start: None,
            quiet_end: None,
            timezone: "UTC".to_string(),
        }
    }
}

impl PushPrefs {
    /// A type is ON until the user turns it off.
    pub fn type_enabled(&self, key: &str) -> bool {
        match key {
            "due_task" => self.due_task,
            "new_lead" => self.new_lead,
            "deal" => self.deal,
            "message" => self.message,
            "support_ticket" => self.support_ticket,
            _ => self.info,
        }
    }

    /// Set one switch by key; false when the key is not a known type.
    pub fn set_enabled(&mut self, key: &str, on: bool) -> bool {
        match key {
            "due_task" => self.due_task = on,
            "new_lead" => self.new_lead = on,
            "deal" => self.deal = on,
            "message" => self.message = on,
            "support_ticket" => self.support_ticket = on,
            "info" => self.info = on,
            _ => return false,
        }
        true
    }

    /// True when `now` (UTC) falls inside the user's quiet hours, checked in THEIR time zone.
    /// A malformed zone or an empty/equal window is treated as "no quiet hours" rather than
    /// silencing a person forever.
    pub fn in_quiet_hours(&self, now: DateTime<Utc>) -> bool {
        if !self.quiet_hours_enabled {
            return false;
        }
        let (Some(start), Some(end)) = (
            parse_hhmm(self.quiet_start.as_deref()),
            parse_hhmm(self.quiet_end.as_deref()),
        ) else {
            return false;
        };
        if start == end {
            return false;
        }
        let Ok(tz) = self.timezone.parse::<chrono_tz::Tz>() else {
            return false;
        };
        let local = now.with_timezone(&tz);
        let minute = local.hour() * 60 + local.minute();
        if start < end {
            minute >= start && minute < end
        } else {
            // Window crosses midnight, e.g. 22:00 → 07:00.
            minute >= start || minute < end
        }
    }
}

fn parse_hhmm(raw: Option<&str>) -> Option<u32> {
    let (h, m) = raw?.trim().split_once(':')?;
    let h: u32 = h.parse().ok()?;
    let m: u32 = m.parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    Some(h * 60 + m)
}

/// Read the user's stored preferences (missing row = defaults). A read error is logged and the
/// defaults are used: a broken preference row must not stop the notice from reaching the phone.
pub async fn load_prefs(db: &PgPool, tenant_id: Uuid, user_id: Uuid) -> PushPrefs {
    let row: Result<
        Option<(
            bool,
            bool,
            bool,
            bool,
            bool,
            bool,
            bool,
            Option<String>,
            Option<String>,
            String,
        )>,
        _,
    > = sqlx::query_as(
        "SELECT due_task, new_lead, deal, message, support_ticket, info, \
                quiet_hours_enabled, quiet_start, quiet_end, timezone \
           FROM notification_preferences WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_optional(db)
    .await;
    match row {
        Ok(Some((due_task, new_lead, deal, message, support_ticket, info, qh, s, e, tz))) => {
            PushPrefs {
                due_task,
                new_lead,
                deal,
                message,
                support_ticket,
                info,
                quiet_hours_enabled: qh,
                quiet_start: s,
                quiet_end: e,
                timezone: tz,
            }
        }
        Ok(None) => PushPrefs::default(),
        Err(e) => {
            tracing::warn!(error = %e, tenant = %tenant_id, user = %user_id, "push preferences read failed — using defaults");
            PushPrefs::default()
        }
    }
}

fn send_url() -> Option<String> {
    match std::env::var("EXPO_PUSH_SEND_URL") {
        Ok(v) if v.trim().is_empty() => None,
        Ok(v) => Some(v.trim().to_string()),
        Err(_) => Some(DEFAULT_SEND_URL.to_string()),
    }
}

fn receipts_url() -> String {
    match std::env::var("EXPO_PUSH_RECEIPTS_URL") {
        Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => DEFAULT_RECEIPTS_URL.to_string(),
    }
}

fn access_token() -> Option<String> {
    std::env::var("EXPO_ACCESS_TOKEN")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn http_client() -> Option<reqwest::Client> {
    match reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => Some(c),
        Err(e) => {
            tracing::warn!(error = %e, "push: HTTP client build failed — skipping");
            None
        }
    }
}

/// The worker push pass (SERVICE scope): drain `notification_push_queue` — one row per committed
/// `notifications` insert, written by the database trigger — and deliver each through the
/// preference / quiet-hours gate and Expo. Every row is stamped `processed_at` after the attempt,
/// so a notice is pushed once and never loops. Returns the number of queue rows processed.
pub async fn process_queue(db: &PgPool) -> usize {
    let rows: Vec<(
        Uuid,
        Uuid,
        Uuid,
        Option<Uuid>,
        Option<String>,
        String,
        String,
        Value,
    )> = match sqlx::query_as(
        "SELECT q.id, q.tenant_id, q.user_id, q.notification_id, n.notification_type, \
                COALESCE(n.title, ''), COALESCE(n.body, n.message, ''), \
                COALESCE(n.metadata, '{}'::jsonb) \
           FROM notification_push_queue q \
           JOIN notifications n ON n.id = q.notification_id \
          WHERE q.processed_at IS NULL \
          ORDER BY q.created_at ASC, q.id ASC LIMIT 200",
    )
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "push queue: lookup failed");
            return 0;
        }
    };
    if rows.is_empty() {
        return 0;
    }
    let mut processed = 0usize;
    for (queue_id, tenant_id, user_id, notification_id, notification_type, title, body, metadata) in
        rows
    {
        deliver(
            db,
            tenant_id,
            user_id,
            notification_id,
            notification_type.as_deref(),
            &title,
            &body,
            &metadata,
        )
        .await;
        if let Err(e) =
            sqlx::query("UPDATE notification_push_queue SET processed_at = now() WHERE id = $1")
                .bind(queue_id)
                .execute(db)
                .await
        {
            tracing::warn!(error = %e, queue = %queue_id, "push queue: could not stamp processed_at");
        } else {
            processed += 1;
        }
    }
    // Keep the queue small: a day of drained rows is plenty for diagnosis, the delivery log is
    // `notification_pushes`.
    let _ = sqlx::query(
        "DELETE FROM notification_push_queue \
          WHERE processed_at IS NOT NULL AND processed_at < now() - interval '1 day'",
    )
    .execute(db)
    .await;
    processed
}

/// The push gate + the send for one notification row (called from the worker's queue pass).
#[allow(clippy::too_many_arguments)]
pub async fn deliver(
    db: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    notification_id: Option<Uuid>,
    notification_type: Option<&str>,
    title: &str,
    body: &str,
    metadata: &Value,
) {
    let key = pref_key(notification_type);
    let prefs = load_prefs(db, tenant_id, user_id).await;
    if !prefs.type_enabled(key) {
        tracing::info!(tenant = %tenant_id, user = %user_id, pref = key, "push skipped: type is switched off");
        return;
    }
    if prefs.in_quiet_hours(Utc::now()) {
        tracing::info!(tenant = %tenant_id, user = %user_id, pref = key, "push skipped: quiet hours");
        return;
    }

    let devices: Vec<(Uuid, String)> = match sqlx::query_as(
        "SELECT id, token FROM notification_devices \
          WHERE tenant_id = $1 AND user_id = $2 AND deactivated_at IS NULL \
          ORDER BY last_seen_at DESC",
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_all(db)
    .await
    {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, tenant = %tenant_id, user = %user_id, "push: device lookup failed");
            return;
        }
    };
    if devices.is_empty() {
        return;
    }

    let Some(url) = send_url() else {
        if !CONFIG_LOGGED_OFF.swap(true, Ordering::Relaxed) {
            tracing::info!("push disabled: EXPO_PUSH_SEND_URL is blank — logging and skipping (server unaffected)");
        }
        return;
    };
    let Some(client) = http_client() else {
        return;
    };

    let link = deep_link(key, metadata);
    let token = access_token();
    if token.is_none() && !CONFIG_LOGGED_PUBLIC.swap(true, Ordering::Relaxed) {
        tracing::info!(
            "push: EXPO_ACCESS_TOKEN not set — sending through Expo's public push endpoint \
             (set EXPO_ACCESS_TOKEN to authenticate when the Expo project enables enhanced security)"
        );
    }

    for chunk in devices.chunks(EXPO_CHUNK) {
        let messages: Vec<Value> = chunk
            .iter()
            .map(|(_, device_token)| {
                json!({
                    "to": device_token,
                    "title": title,
                    "body": body,
                    "sound": "default",
                    "priority": "high",
                    "data": {
                        "type": key,
                        "link": link,
                        "notification_id": notification_id.map(|id| id.to_string()),
                    },
                })
            })
            .collect();

        let mut req = client
            .post(&url)
            .header("Accept", "application/json")
            .json(&messages);
        if let Some(t) = token.as_deref() {
            req = req.bearer_auth(t);
        }
        let answer = req.send().await;
        let resp = match answer {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, tenant = %tenant_id, "push: Expo unreachable — skipped");
                for (device_id, _) in chunk {
                    let _ = record_push(
                        db,
                        tenant_id,
                        notification_id,
                        *device_id,
                        key,
                        None,
                        "skipped",
                        Some("network"),
                        Some(&e.to_string()),
                    )
                    .await;
                }
                continue;
            }
        };
        let status = resp.status();
        let raw = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            // 401 = the configured bearer was refused; a misconfigured credential is logged and
            // skipped, never retried per-device and never surfaced as a failed request.
            tracing::warn!(http = %status, tenant = %tenant_id, "push: Expo refused the request — skipped");
            for (device_id, _) in chunk {
                let _ = record_push(
                    db,
                    tenant_id,
                    notification_id,
                    *device_id,
                    key,
                    None,
                    "skipped",
                    Some(&status.to_string()),
                    Some(&raw.chars().take(300).collect::<String>()),
                )
                .await;
            }
            if status.as_u16() == 401 {
                // Stop: the credential is wrong for every message in this batch.
                return;
            }
            continue;
        }

        let parsed: Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, tenant = %tenant_id, "push: Expo answered unparseable body — skipped");
                continue;
            }
        };
        let tickets = parsed
            .get("data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        for (idx, (device_id, _)) in chunk.iter().enumerate() {
            let ticket = tickets.get(idx);
            let ok = ticket
                .and_then(|t| t.get("status"))
                .and_then(|v| v.as_str())
                == Some("ok");
            if ok {
                let ticket_id = ticket.and_then(|t| t.get("id")).and_then(|v| v.as_str());
                let _ = record_push(
                    db,
                    tenant_id,
                    notification_id,
                    *device_id,
                    key,
                    ticket_id,
                    "ticket_ok",
                    None,
                    None,
                )
                .await;
            } else {
                let code = ticket
                    .and_then(|t| t.get("details"))
                    .and_then(|d| d.get("error"))
                    .and_then(|v| v.as_str())
                    .or_else(|| {
                        ticket
                            .and_then(|t| t.get("message"))
                            .and_then(|v| v.as_str())
                    });
                let msg = ticket
                    .and_then(|t| t.get("message"))
                    .and_then(|v| v.as_str());
                let _ = record_push(
                    db,
                    tenant_id,
                    notification_id,
                    *device_id,
                    key,
                    None,
                    "ticket_error",
                    code,
                    msg,
                )
                .await;
                if code == Some("DeviceNotRegistered") {
                    deactivate_device(db, tenant_id, *device_id).await;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn record_push(
    db: &PgPool,
    tenant_id: Uuid,
    notification_id: Option<Uuid>,
    device_id: Uuid,
    pref_key: &str,
    expo_ticket_id: Option<&str>,
    status: &str,
    error_code: Option<&str>,
    error_message: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notification_pushes \
           (id, tenant_id, notification_id, device_id, pref_key, expo_ticket_id, status, error_code, error_message) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(notification_id)
    .bind(device_id)
    .bind(pref_key)
    .bind(expo_ticket_id)
    .bind(status)
    .bind(error_code)
    .bind(error_message)
    .execute(db)
    .await
    .map(|_| ())
}

/// Expo answered that this token is not registered: the phone was wiped, the app uninstalled or
/// the token rotated. Keep the row (the record stays readable) and stop sending to it.
pub async fn deactivate_device(db: &PgPool, tenant_id: Uuid, device_id: Uuid) {
    if let Err(e) = sqlx::query(
        "UPDATE notification_devices SET deactivated_at = now(), updated_at = now() \
          WHERE id = $1 AND tenant_id = $2 AND deactivated_at IS NULL",
    )
    .bind(device_id)
    .bind(tenant_id)
    .execute(db)
    .await
    {
        tracing::warn!(error = %e, device = %device_id, "push: could not deactivate device");
    }
}

/// The receipt pass (worker job): fetch Expo's receipts for tickets not yet checked and record
/// the verdict. `DeviceNotRegistered` on a receipt deactivates the device, exactly like the
/// ticket-time answer. Runs in the SERVICE scope (worker); every statement filters by tenant_id.
/// Returns the number of receipts resolved.
pub async fn check_receipts(db: &PgPool) -> usize {
    let url = receipts_url();
    let Some(client) = http_client() else {
        return 0;
    };
    let rows: Vec<(Uuid, Uuid, Option<Uuid>, String)> = match sqlx::query_as(
        "SELECT id, tenant_id, device_id, expo_ticket_id FROM notification_pushes \
          WHERE expo_ticket_id IS NOT NULL AND receipt_checked_at IS NULL \
            AND created_at < now() - interval '25 seconds' \
            AND created_at > now() - interval '1 day' \
          ORDER BY created_at ASC LIMIT $1",
    )
    .bind(RECEIPT_CHUNK as i64)
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "push receipts: lookup failed");
            return 0;
        }
    };
    if rows.is_empty() {
        return 0;
    }
    let mut resolved = 0usize;
    for chunk in rows.chunks(RECEIPT_CHUNK) {
        let ids: Vec<&str> = chunk.iter().map(|r| r.3.as_str()).collect();
        let mut req = client.post(&url).json(&json!({ "ids": ids }));
        if let Some(t) = access_token() {
            req = req.bearer_auth(t);
        }
        let resp = match req.send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                tracing::warn!(http = %r.status(), "push receipts: Expo refused — retry next tick");
                continue;
            }
            Err(e) => {
                tracing::warn!(error = %e, "push receipts: Expo unreachable — retry next tick");
                continue;
            }
        };
        let parsed: Value = match resp.json::<Value>().await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, "push receipts: unparseable response");
                continue;
            }
        };
        let data = parsed
            .get("data")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        for (push_id, tenant_id, device_id, ticket_id) in chunk {
            match data.get(ticket_id.as_str()) {
                Some(receipt) => {
                    let ok = receipt.get("status").and_then(|v| v.as_str()) == Some("ok");
                    let code = receipt
                        .get("details")
                        .and_then(|d| d.get("error"))
                        .and_then(|v| v.as_str());
                    let msg = receipt.get("message").and_then(|v| v.as_str());
                    let status = if ok { "receipt_ok" } else { "receipt_error" };
                    let _ = sqlx::query(
                        "UPDATE notification_pushes SET status = $3, error_code = $4, error_message = $5, \
                                receipt_checked_at = now() WHERE id = $1 AND tenant_id = $2",
                    )
                    .bind(push_id)
                    .bind(tenant_id)
                    .bind(status)
                    .bind(code)
                    .bind(msg)
                    .execute(db)
                    .await;
                    if code == Some("DeviceNotRegistered") {
                        if let Some(did) = device_id {
                            deactivate_device(db, *tenant_id, *did).await;
                        }
                    }
                    resolved += 1;
                }
                None => {
                    // Expo has no receipt for this id (expired or dropped). Stop checking it;
                    // the ticket itself already proved the send was accepted.
                    let _ = sqlx::query(
                        "UPDATE notification_pushes SET status = 'receipt_missing', receipt_checked_at = now() \
                          WHERE id = $1 AND tenant_id = $2",
                    )
                    .bind(push_id)
                    .bind(tenant_id)
                    .execute(db)
                    .await;
                    resolved += 1;
                }
            }
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pref_key_maps_every_known_type_and_defaults_to_info() {
        assert_eq!(pref_key(Some("due_task")), "due_task");
        assert_eq!(pref_key(Some("new_lead")), "new_lead");
        assert_eq!(pref_key(Some("deal")), "deal");
        assert_eq!(pref_key(Some("message")), "message");
        assert_eq!(pref_key(Some("support_ticket")), "support_ticket");
        assert_eq!(pref_key(Some("info")), "info");
        assert_eq!(pref_key(None), "info");
        assert_eq!(pref_key(Some("plan")), "info");
        assert_eq!(pref_key(Some("email_failure")), "info");
    }

    #[test]
    fn quiet_hours_respect_the_users_timezone_and_cross_midnight() {
        let prefs = PushPrefs {
            quiet_hours_enabled: true,
            quiet_start: Some("22:00".into()),
            quiet_end: Some("07:00".into()),
            timezone: "America/New_York".into(),
            ..PushPrefs::default()
        };
        // 2026-12-16 03:00 UTC = 22:00 Dec 15 in New York (EST, UTC-5) → inside.
        let inside = chrono::DateTime::parse_from_rfc3339("2026-12-16T03:00:00Z")
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());
        assert!(prefs.in_quiet_hours(inside));
        // 15:00 UTC = 10:00 in New York → outside.
        let outside = chrono::DateTime::parse_from_rfc3339("2026-12-16T15:00:00Z")
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());
        assert!(!prefs.in_quiet_hours(outside));
    }

    #[test]
    fn a_type_is_on_until_turned_off() {
        let prefs = PushPrefs::default();
        assert!(prefs.type_enabled("due_task"));
        let mut p = prefs;
        assert!(p.set_enabled("due_task", false));
        assert!(!p.type_enabled("due_task"));
        assert!(p.type_enabled("new_lead"));
        assert!(!p.set_enabled("not_a_type", false));
    }

    /// LIVE PROOF (ignored by default): the accepted-ticket and accepted-receipt path, through
    /// this module's own `deliver` and `check_receipts`, against a local server speaking Expo's
    /// exact response shapes. Needs DATABASE_URL (the app role) and a tenant/user with one active
    /// device in `notification_devices`; set PROOF_TENANT and PROOF_USER.
    ///
    /// Run: `PROOF_TENANT=<uuid> PROOF_USER=<uuid> DATABASE_URL=... cargo test --bin crm-swift
    /// expo_stub_accepts_ticket_and_receipt -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "live proof: needs DATABASE_URL, PROOF_TENANT, PROOF_USER and a registered device"]
    async fn expo_stub_accepts_ticket_and_receipt() {
        use axum::{routing::post, Json, Router};
        let tenant: Uuid = std::env::var("PROOF_TENANT")
            .expect("PROOF_TENANT")
            .parse()
            .expect("PROOF_TENANT must be a uuid");
        let user: Uuid = std::env::var("PROOF_USER")
            .expect("PROOF_USER")
            .parse()
            .expect("PROOF_USER must be a uuid");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stub");
        let addr = listener.local_addr().expect("stub addr");
        let app = Router::new()
            .route(
                "/send",
                post(|| async { Json(json!({"data": [{"status": "ok", "id": "stub-ticket-1"}]})) }),
            )
            .route(
                "/receipts",
                post(|| async { Json(json!({"data": {"stub-ticket-1": {"status": "ok"}}})) }),
            );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        std::env::set_var("EXPO_PUSH_SEND_URL", format!("http://{addr}/send"));
        std::env::set_var("EXPO_PUSH_RECEIPTS_URL", format!("http://{addr}/receipts"));
        std::env::remove_var("EXPO_ACCESS_TOKEN");
        let db_url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
        let db = crate::db::connect(&db_url, 1, 2).await.expect("db");
        crate::tenant_context::run(crate::tenant_context::Scope::Service, async {
            // Clear any earlier stub row so the assertion is about THIS run.
            let _ = sqlx::query(
                "DELETE FROM notification_pushes WHERE tenant_id = $1 AND expo_ticket_id = 'stub-ticket-1'",
            )
            .bind(tenant)
            .execute(&db)
            .await;
            deliver(
                &db,
                tenant,
                user,
                None,
                Some("new_lead"),
                "Push proof",
                "Stub accepted this push",
                &json!({"contact_id": "probe"}),
            )
            .await;
            let row: Option<(String, Option<String>)> = sqlx::query_as(
                "SELECT status, expo_ticket_id FROM notification_pushes                   WHERE tenant_id = $1 AND expo_ticket_id = 'stub-ticket-1' ORDER BY created_at DESC LIMIT 1",
            )
            .bind(tenant)
            .fetch_optional(&db)
            .await
            .expect("query ticket");
            let (status, ticket) = row.expect("a ticket row was recorded");
            assert_eq!(status, "ticket_ok", "Expo accepted the message");
            assert_eq!(ticket.as_deref(), Some("stub-ticket-1"));
            println!("ticket accepted: {ticket:?} status={status}");
            // Expo receipts are fetched a little later: age the row past the 25s floor.
            sqlx::query(
                "UPDATE notification_pushes SET created_at = now() - interval '1 minute'                   WHERE tenant_id = $1 AND expo_ticket_id = 'stub-ticket-1'",
            )
            .bind(tenant)
            .execute(&db)
            .await
            .expect("age row");
            let _ = check_receipts(&db).await;
            let status: Option<String> = sqlx::query_scalar(
                "SELECT status FROM notification_pushes                   WHERE tenant_id = $1 AND expo_ticket_id = 'stub-ticket-1' ORDER BY created_at DESC LIMIT 1",
            )
            .bind(tenant)
            .fetch_optional(&db)
            .await
            .expect("query receipt");
            assert_eq!(status.as_deref(), Some("receipt_ok"), "Expo accepted the receipt");
            println!("receipt accepted: {status:?}");
        })
        .await;
    }

    #[test]
    fn deep_links_match_the_phone_screens() {
        let none = json!({});
        assert_eq!(deep_link("due_task", &none), "coreswift://today");
        assert_eq!(deep_link("deal", &none), "coreswift://deals");
        assert_eq!(deep_link("message", &none), "coreswift://inbox");
        assert_eq!(deep_link("support_ticket", &none), "coreswift://inbox");
        assert_eq!(deep_link("new_lead", &none), "coreswift://contacts");
        let m = json!({"contact_id": "abc"});
        assert_eq!(deep_link("new_lead", &m), "coreswift://contact/abc");
    }
}
