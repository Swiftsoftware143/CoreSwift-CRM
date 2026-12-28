//! The server-to-server IncentiveSwift client (kanban t_e85434ec).
//!
//! CoreSwift holds the workspace's OWN IncentiveSwift API key in `app_connections.credentials`
//! (sealed, opened only here through [`crate::native_apps::credentials::open_for_use`]). That key
//! is presented to IncentiveSwift's account-scoped internal list
//! (`GET /api/v1/internal/campaigns?status=all`) — the endpoint resolves the key to ONE account,
//! so the list can only ever be that account's campaigns. The key never leaves the server and is
//! never returned to the browser: the console reads `/api/incentiveswift/status`, which carries
//! the campaign names + public URLs only.
//!
//! Nothing here writes to IncentiveSwift. The response is cached on the workspace
//! (`tenant_incentiveswift_settings.campaigns_cache`) with the time it was fetched, so an
//! IncentiveSwift outage shows the SAVED list and its age instead of an empty dropdown.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

/// The account's connected IncentiveSwift credential, opened for one call.
pub struct Connection {
    pub base_url: String,
    pub api_key: String,
}

/// One campaign as the dropdown / the send-time resolver needs it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Campaign {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    pub status: String,
    #[serde(default)]
    pub ends_at: Option<DateTime<Utc>>,
}

/// The account the connected key belongs to (IncentiveSwift returns it beside the list).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Account {
    pub id: Uuid,
    pub name: String,
}

/// What one live fetch returned.
#[derive(Debug, Clone)]
pub struct LiveList {
    pub campaigns: Vec<Campaign>,
    pub account: Option<Account>,
}

/// Resolve the workspace's connected IncentiveSwift credential.
///
/// `Ok(None)` = the workspace has no connected IncentiveSwift integration (the dropdown shows
/// "Connect IncentiveSwift"). The stored key is opened through the ONE credentials door, so a
/// ciphertext this deployment cannot open is a refusal sentence, never an empty key.
pub async fn connection(db: &PgPool, tenant_id: Uuid) -> Result<Option<Connection>, AppError> {
    let row: Option<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT status, credentials FROM app_connections \
          WHERE tenant_id = $1 AND app_slug = 'incentiveswift'",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let Some((status, credentials)) = row else {
        return Ok(None);
    };
    if !status.eq_ignore_ascii_case("connected") {
        return Ok(None);
    }
    let opened = crate::native_apps::credentials::open_for_use(tenant_id, &credentials)?;
    let api_key = opened
        .get("api_key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let base_url = opened
        .get("base_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    if api_key.is_empty() || base_url.is_empty() {
        return Ok(None);
    }
    Ok(Some(Connection { base_url, api_key }))
}

/// The public base URL the workspace connected (safe to show on the settings screen).
pub async fn connected_base_url(db: &PgPool, tenant_id: Uuid) -> Option<String> {
    sqlx::query_scalar(
        "SELECT NULLIF(btrim(credentials->>'base_url'), '') FROM app_connections \
          WHERE tenant_id = $1 AND app_slug = 'incentiveswift' AND status = 'connected'",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten()
    .map(|s: String| s.trim_end_matches('/').to_string())
}

/// Walk a JSON body of `{campaigns:[…], account:{…}}` into the typed list.
///
/// `account` is OPTIONAL on the wire: an IncentiveSwift that predates the field answers the list
/// without it, and the dropdown still works (the connected account's own campaigns are all it
/// ever lists).
pub fn parse_campaigns(body: &serde_json::Value) -> Vec<Campaign> {
    body.get("campaigns")
        .and_then(|v| v.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|r| serde_json::from_value::<Campaign>(r.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_account(body: &serde_json::Value) -> Option<Account> {
    body.get("account")
        .and_then(|a| serde_json::from_value::<Account>(a.clone()).ok())
}

/// Resolve which IncentiveSwift account the connected key belongs to (name + id).
///
/// The internal campaign list carries no account name, so the settings screen's "IncentiveSwift
/// account" reads it from the app's own `GET /api/v1/auth/me` with the SAME connected key (measured
/// live 2026-12-28: Bearer key -> 200, user.id + user.name). Best effort: a failure leaves the
/// label out, never blocks the campaign list.
pub async fn fetch_account(conn: &Connection) -> Option<Account> {
    let url = format!("{}/api/v1/auth/me", conn.base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(4))
        .build()
        .ok()?;
    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", conn.api_key))
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let v: serde_json::Value = resp.json().await.ok()?;
    let u = v.get("user")?;
    let id = u
        .get("id")
        .and_then(|x| x.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())?;
    let name = u
        .get("name")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return None;
    }
    Some(Account { id, name })
}

/// Fetch every status of the connected account's campaigns, LIVE.
///
/// `Authorization: Bearer <the account's own key>` is the spelling IncentiveSwift's internal door
/// answers (measured live 2026-12-28: Bearer 200, `x-internal-key` 401 on the deployed build).
/// A 6-second ceiling keeps a hung IncentiveSwift from parking the CoreSwift UI; the caller falls
/// back to the saved list on any error.
pub async fn fetch_all(conn: &Connection) -> Result<LiveList, String> {
    let url = format!(
        "{}/api/v1/internal/campaigns?status=all",
        conn.base_url.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(6))
        .build()
        .map_err(|e| format!("could not build the IncentiveSwift client: {e}"))?;
    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", conn.api_key))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("IncentiveSwift could not be reached: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.chars().take(160).collect();
        return Err(format!(
            "IncentiveSwift answered {} for the campaign list — {}",
            status.as_u16(),
            if snippet.trim().is_empty() {
                "no detail".to_string()
            } else {
                snippet
            }
        ));
    }
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("IncentiveSwift's campaign list was not JSON: {e}"))?;
    Ok(LiveList {
        campaigns: parse_campaigns(&value),
        account: parse_account(&value),
    })
}

/// One campaign is usable right now: active and not past its end date.
pub fn is_live(c: &Campaign, now: DateTime<Utc>) -> bool {
    c.status.eq_ignore_ascii_case("active") && c.ends_at.map(|e| e > now).unwrap_or(true)
}

/// The campaign list the console + the send-time resolver share.
///
/// LIVE fetch first; on any failure the last saved list (with the time it was saved). The saved
/// list is also written back on every successful fetch. Returns the active campaigns plus the
/// saved state so the screen can say "updated just now" or "showing the list saved at 10:42".
pub struct Listed {
    pub campaigns: Vec<Campaign>,
    pub account: Option<Account>,
    pub cached_at: Option<DateTime<Utc>>,
    pub stale: bool,
    pub live_error: Option<String>,
}

pub async fn live_or_saved(db: &PgPool, tenant_id: Uuid) -> Result<Listed, AppError> {
    let conn = connection(db, tenant_id).await?;
    let Some(conn) = conn else {
        // Not connected: still show nothing; the caller reports connected=false.
        return Ok(Listed {
            campaigns: Vec::new(),
            account: None,
            cached_at: None,
            stale: false,
            live_error: None,
        });
    };
    match fetch_all(&conn).await {
        Ok(live) => {
            let now = Utc::now();
            let account = match live.account {
                Some(a) => Some(a),
                None => fetch_account(&conn).await,
            };
            let cache = serde_json::json!({
                "campaigns": live.campaigns,
                "account": account,
            });
            let _ = sqlx::query(
                "INSERT INTO tenant_incentiveswift_settings \
                    (tenant_id, campaigns_cache, campaigns_cached_at, last_sync_error, updated_at) \
                 VALUES ($1, $2, $3, NULL, now()) \
                 ON CONFLICT (tenant_id) DO UPDATE SET \
                    campaigns_cache = EXCLUDED.campaigns_cache, \
                    campaigns_cached_at = EXCLUDED.campaigns_cached_at, \
                    last_sync_error = NULL, updated_at = now()",
            )
            .bind(tenant_id)
            .bind(&cache)
            .bind(now)
            .execute(db)
            .await;
            Ok(Listed {
                campaigns: live.campaigns,
                account,
                cached_at: Some(now),
                stale: false,
                live_error: None,
            })
        }
        Err(err) => {
            let row: Option<(serde_json::Value, Option<DateTime<Utc>>)> = sqlx::query_as(
                "SELECT campaigns_cache, campaigns_cached_at FROM tenant_incentiveswift_settings \
                  WHERE tenant_id = $1",
            )
            .bind(tenant_id)
            .fetch_optional(db)
            .await?;
            let (cache, cached_at) = row.unwrap_or((serde_json::Value::Null, None));
            let _ = sqlx::query(
                "INSERT INTO tenant_incentiveswift_settings \
                    (tenant_id, last_sync_error, updated_at) VALUES ($1, $2, now()) \
                 ON CONFLICT (tenant_id) DO UPDATE SET \
                    last_sync_error = EXCLUDED.last_sync_error, updated_at = now()",
            )
            .bind(tenant_id)
            .bind(&err)
            .execute(db)
            .await;
            tracing::warn!(tenant = %tenant_id, error = %err, "IncentiveSwift campaign list is unavailable; serving the saved list");
            Ok(Listed {
                campaigns: parse_campaigns(&cache),
                account: parse_account(&cache),
                cached_at,
                stale: true,
                live_error: Some(err),
            })
        }
    }
}

/// Find one campaign in the workspace's OWN list. A campaign id from any other account is `None`
/// — this is the server-side tenancy check every campaign pick goes through.
pub async fn own_campaign(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_id: Uuid,
) -> Result<Option<(Campaign, Listed)>, AppError> {
    let listed = live_or_saved(db, tenant_id).await?;
    let found = listed
        .campaigns
        .iter()
        .find(|c| c.id == campaign_id)
        .cloned();
    Ok(found.map(|c| (c, listed)))
}
