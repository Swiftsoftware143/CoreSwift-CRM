//! The Google Calendar side of the mirror: where a tenant's calls go, and the four verbs we use.
//!
//! Everything Google-shaped lives here so the sync logic in `mod.rs` reads as booking logic. The
//! ENDPOINTS are per tenant: a tenant that runs its own Google gateway (or a test double) pins
//! `metadata.token_url` / `metadata.api_base` on its `google_calendar` provider slot; everyone else
//! talks to Google. Without that seam there is no way to prove this code path before a real Google
//! account is connected — and a path that has never run is not shipped, it is hoped for.

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

const DEFAULT_API_BASE: &str = "https://www.googleapis.com/calendar/v3";
const DEFAULT_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

/// `(api_base, token_url)` for this tenant's calendar calls.
pub(crate) async fn endpoints(db: &sqlx::PgPool, tenant: Uuid) -> (String, String) {
    let meta: Option<Value> = sqlx::query_scalar(
        "SELECT COALESCE(metadata, '{}'::jsonb) FROM provider_keys \
          WHERE tenant_id = $1 AND provider = 'google_calendar' AND is_active = true",
    )
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let read = |key: &str| {
        meta.as_ref()
            .and_then(|m| m.get(key))
            .and_then(|v| v.as_str())
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| v.starts_with("http"))
    };
    let api = read("api_base")
        .or_else(|| std::env::var("GOOGLE_CALENDAR_API_BASE").ok())
        .map(|v| v.trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_API_BASE.to_string());
    let token = read("token_url")
        .or_else(|| std::env::var("GOOGLE_OAUTH_TOKEN_URL").ok())
        .unwrap_or_else(|| DEFAULT_TOKEN_URL.to_string());
    (api, token)
}

/// One event as Google returns it (the fields this app reads).
#[derive(Debug, Clone, Deserialize)]
pub struct GoogleEvent {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub transparency: Option<String>,
    #[serde(default)]
    pub start: Option<EventTime>,
    #[serde(default)]
    pub end: Option<EventTime>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EventTime {
    #[serde(default, rename = "dateTime")]
    pub date_time: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default, rename = "timeZone")]
    pub time_zone: Option<String>,
}

#[derive(Debug, Deserialize)]
struct EventsPage {
    #[serde(default)]
    items: Vec<GoogleEvent>,
    #[serde(default, rename = "nextPageToken")]
    next_page_token: Option<String>,
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// A short, human sentence from a provider refusal — never the whole body.
fn short_error(status: reqwest::StatusCode, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message").or_else(|| e.as_str().map(|_| e)))
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.chars().take(180).collect());
    format!("{} {}", status.as_u16(), detail)
}

/// Every event in the window, one page at a time. Bounded so a runaway calendar cannot hang a tick.
pub async fn list_events(
    api_base: &str,
    access_token: &str,
    calendar_id: &str,
    time_min: chrono::DateTime<chrono::Utc>,
    time_max: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<GoogleEvent>, String> {
    let c = client();
    let mut out = Vec::new();
    let mut page: Option<String> = None;
    for _ in 0..10 {
        let mut url = format!(
            "{api_base}/calendars/{}/events?timeMin={}&timeMax={}&singleEvents=true&orderBy=startTime&maxResults=250",
            urlencode(calendar_id),
            urlencode(&time_min.to_rfc3339()),
            urlencode(&time_max.to_rfc3339()),
        );
        if let Some(p) = &page {
            url.push_str("&pageToken=");
            url.push_str(&urlencode(p));
        }
        let resp = c
            .get(&url)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(short_error(status, &body));
        }
        let parsed: EventsPage = resp
            .json()
            .await
            .map_err(|e| format!("unreadable response: {e}"))?;
        out.extend(parsed.items);
        match parsed.next_page_token {
            Some(t) if !t.is_empty() => page = Some(t),
            _ => break,
        }
    }
    Ok(out)
}

pub async fn insert_event(
    api_base: &str,
    access_token: &str,
    calendar_id: &str,
    body: &Value,
) -> Result<String, String> {
    let url = format!("{api_base}/calendars/{}/events", urlencode(calendar_id));
    let resp = client()
        .post(&url)
        .bearer_auth(access_token)
        .json(body)
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(short_error(status, &text));
    }
    let v: Value = resp
        .json()
        .await
        .map_err(|e| format!("unreadable response: {e}"))?;
    v.get("id")
        .and_then(|i| i.as_str())
        .map(str::to_string)
        .ok_or_else(|| "the provider created an event with no id".to_string())
}

pub async fn patch_event(
    api_base: &str,
    access_token: &str,
    calendar_id: &str,
    event_id: &str,
    body: &Value,
) -> Result<(), String> {
    let url = format!(
        "{api_base}/calendars/{}/events/{}",
        urlencode(calendar_id),
        urlencode(event_id)
    );
    let resp = client()
        .patch(&url)
        .bearer_auth(access_token)
        .json(body)
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    if resp.status().is_success() {
        return Ok(());
    }
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    // 404/410: the event was deleted in Google by hand. The caller treats that as "already gone".
    Err(short_error(status, &text))
}

pub async fn delete_event(
    api_base: &str,
    access_token: &str,
    calendar_id: &str,
    event_id: &str,
) -> Result<(), String> {
    let url = format!(
        "{api_base}/calendars/{}/events/{}",
        urlencode(calendar_id),
        urlencode(event_id)
    );
    let resp = client()
        .delete(&url)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    if resp.status().is_success() {
        return Ok(());
    }
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    Err(short_error(status, &text))
}

/// The event CoreSwift writes for one booking. Timed (`dateTime`, never all-day) because the slot
/// has a real start and end, and carrying the booking id in `extendedProperties` so a pull can tell
/// its own mirror from the owner's own appointments.
pub fn booking_event(
    calendar_name: &str,
    customer_name: &str,
    customer_email: &str,
    resource_name: &str,
    source: &str,
    notes: &str,
    booking_id: Uuid,
    calendar_id: Uuid,
    starts_at: chrono::DateTime<chrono::Utc>,
    ends_at: chrono::DateTime<chrono::Utc>,
) -> Value {
    let mut description = format!(
        "Booked in CoreSwift\nCustomer: {customer_name}\nEmail: {customer_email}\nPosition: {resource_name}\nSource: {}",
        source_label(source)
    );
    if !notes.trim().is_empty() {
        description.push_str(&format!("\nNotes: {}", notes.trim()));
    }
    json!({
        "summary": format!("{customer_name} - {calendar_name}"),
        "description": description,
        "start": { "dateTime": starts_at.to_rfc3339(), "timeZone": "UTC" },
        "end": { "dateTime": ends_at.to_rfc3339(), "timeZone": "UTC" },
        "transparency": "opaque",
        "extendedProperties": { "private": {
            "coreswift_booking_id": booking_id.to_string(),
            "coreswift_calendar_id": calendar_id.to_string(),
        }},
    })
}

pub fn source_label(source: &str) -> &'static str {
    match source {
        "booking_page" => "booking page",
        "missed_call" => "missed call",
        "manual" => "manual (operator)",
        "external_api" => "external API",
        _ => "before source tracking",
    }
}

fn urlencode(v: &str) -> String {
    v.replace('%', "%25")
        .replace('+', "%2B")
        .replace(' ', "%20")
        .replace('/', "%2F")
        .replace(':', "%3A")
        .replace('@', "%40")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_booking_event_is_timed_and_carries_its_booking_id() {
        let start = chrono::DateTime::parse_from_rfc3339("2026-12-10T15:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let end = start + chrono::Duration::minutes(30);
        let e = booking_event(
            "Consults",
            "Ada Lovelace",
            "ada@example.invalid",
            "Consult",
            "missed_call",
            " rang twice",
            Uuid::nil(),
            Uuid::nil(),
            start,
            end,
        );
        assert_eq!(e["start"]["dateTime"], "2026-12-10T15:00:00+00:00");
        assert!(e["start"].get("date").is_none());
        assert_eq!(
            e["extendedProperties"]["private"]["coreswift_booking_id"],
            Uuid::nil().to_string()
        );
        assert!(e["description"].as_str().unwrap().contains("missed call"));
    }

    #[test]
    fn provider_refusal_is_one_short_sentence() {
        let body = r#"{"error":{"code":404,"message":"Not Found","errors":[]}}"#;
        let s = short_error(reqwest::StatusCode::NOT_FOUND, body);
        assert_eq!(s, "404 Not Found");
    }
}
