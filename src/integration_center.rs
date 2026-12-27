//! Hub Integration Center — CoreSwift is the CRM hub and the single home for every lead.
//!
//! The sisters (ADASwift, FunnelSwift, IncentiveSwift, WorkflowSwift, MissedCall Respondr,
//! Multi-Directory, FunnelSwift-Mobile) are **capture** apps: data flows DOWNWARD into
//! CoreSwift. This module is the hub-side surface that answers both directions of the
//! relationship, from live data — never from a hardcoded array in a SPA:
//!
//!   * `native_integrations` — the hub's first-party connectors, read from the
//!     `available_providers` catalogue and joined to this tenant's `app_connections`
//!     row for live status (connected / last test result / last test time).
//!   * `lead_sources`       — which capture apps are actually feeding THIS tenant's CRM,
//!     computed from the contacts table (`metadata->>'source_app'`, falling back to
//!     `source`), so "leads by capture app" is a real query, not a guess.
//!   * `personal_keys`      — the tenant's `csk_…` keys (prefix only, never the secret).
//!   * `cross_sell`         — one CTA per sister app (reverse cross-sell: a CoreSwift
//!     account that owns the CRM is the natural buyer of the capture apps).
//!
//! Auth: every route here is behind `auth_middleware` and scoped to the caller's tenant
//! (`Claims.aid`). No route accepts a tenant id from the body.

use axum::{extract::State, middleware, response::IntoResponse, Extension, Json, Router};
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// A capture app that pushes leads INTO CoreSwift — the canonical source-attribution
/// vocabulary. The slugs below are what /api/external/contacts records as
/// `source_app`; every spoke must send one of them (aliases are normalized in
/// `normalize_source_app`). `url`/`cta` drive the hub's reverse cross-sell.
pub struct LeadSource {
    pub key: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    pub url: &'static str,
    pub cta: &'static str,
}

/// The 7 capture apps. Order is the render order (CoreSwift's own marketing site first
/// is NOT included here — these are the sources that feed the CRM).
pub const LEAD_SOURCES: &[LeadSource] = &[
    LeadSource {
        key: "funnelswift",
        name: "FunnelSwift",
        description: "Kinetic card + sales-funnel leads pushed straight into this CRM.",
        icon: "filter",
        url: "https://funnelswift.net",
        cta: "Capture leads with a Kinetic card funnel",
    },
    LeadSource {
        key: "incentiveswift",
        name: "IncentiveSwift",
        description: "Loyalty campaigns and giveaway entries — every participant is a lead.",
        icon: "gift",
        url: "https://incentiveswift.com",
        cta: "Run a giveaway and collect entries",
    },
    LeadSource {
        key: "workflowswift",
        name: "WorkflowSwift",
        description: "n8n workflow automation that captures and routes leads.",
        icon: "workflow",
        url: "https://workflowswift.com",
        cta: "Automate your lead capture",
    },
    LeadSource {
        key: "missedcallrespondr",
        name: "MissedCall Respondr",
        description: "Missed-call text-back — every recovered caller becomes a contact.",
        icon: "phone",
        url: "https://missedcallrespondr.com",
        cta: "Recover missed calls as leads",
    },
    LeadSource {
        key: "multidirectory",
        name: "Multi-Directory",
        description: "Directory listings and business-enrichment leads.",
        icon: "list",
        url: "https://zaarhub.com",
        cta: "Publish to directories",
    },
    LeadSource {
        key: "funnel-swift-mobile",
        name: "FunnelSwift Mobile",
        description: "Leads captured in the FunnelSwift mobile app.",
        icon: "smartphone",
        url: "https://funnelswift.net",
        cta: "Capture leads from your phone",
    },
    LeadSource {
        key: "adaswift",
        name: "ADASwift",
        description: "Free ADA accessibility audits — every audit request is a prospect.",
        icon: "shield",
        url: "https://adaswift.com",
        cta: "Run a free ADA accessibility audit",
    },
    LeadSource {
        key: "newoaks",
        name: "NewOaks",
        description: "NewOaks chat assistants — every lead a bot captures on your website arrives as a contact.",
        icon: "message-circle",
        url: "https://www.newoaks.ai",
        cta: "Capture leads with a NewOaks chat assistant",
    },
    LeadSource {
        key: "xride-dispatch",
        name: "Xride Dispatch",
        description: "Xride Dispatch fleet quotes and account people synced into this CRM.",
        icon: "truck",
        url: "https://booking.xridedrivers.com",
        cta: "Sync Xride Dispatch quotes and customers",
    },
];

/// Alias → canonical slug. Spokes in the wild send `missedcall_responder`,
/// `multi-directory`, `IncentiveSwift`, …; attribution must not fragment.
const SOURCE_ALIASES: &[(&str, &str)] = &[
    ("missedcall_responder", "missedcallrespondr"),
    ("missedcall-responder", "missedcallrespondr"),
    ("missedcallresponder", "missedcallrespondr"),
    ("missed_call_respondr", "missedcallrespondr"),
    ("multi_directory", "multidirectory"),
    ("multi-directory", "multidirectory"),
    ("multi-directory-app", "multidirectory"),
    ("zaarhub", "multidirectory"),
    ("incentive_swift", "incentiveswift"),
    ("incentive-swift", "incentiveswift"),
    ("ada_swift", "adaswift"),
    ("ada-swift", "adaswift"),
    ("workflow_swift", "workflowswift"),
    ("workflow-swift", "workflowswift"),
    ("funnel_swift", "funnelswift"),
    ("funnel-swift", "funnelswift"),
    ("funnelswift_mobile", "funnel-swift-mobile"),
    ("funnelswift-mobile", "funnel-swift-mobile"),
    ("funnel_swift_mobile", "funnel-swift-mobile"),
];

/// Canonicalize a `source_app` string coming off the wire: lowercase, `_` → `-`,
/// strip anything that is not `[a-z0-9-]`, then apply the alias table. Unknown values
/// are returned cleaned (never discarded) so an unexpected caller is still visible in
/// "leads by capture app" instead of being silently folded into a known app.
pub fn normalize_source_app(raw: &str) -> String {
    let mut cleaned = String::new();
    for ch in raw.trim().chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '-' {
            cleaned.push(c);
        } else if c == '_' || c == ' ' || c == '.' {
            cleaned.push('-');
        }
    }
    while cleaned.contains("--") {
        cleaned = cleaned.replace("--", "-");
    }
    let cleaned = cleaned.trim_matches('-').to_string();

    if let Some((_, canonical)) = SOURCE_ALIASES.iter().find(|(a, _)| *a == cleaned) {
        return (*canonical).to_string();
    }
    if let Some(src) = LEAD_SOURCES.iter().find(|s| s.key == cleaned) {
        return src.key.to_string();
    }
    if cleaned.is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

fn display_name_for(key: &str) -> Option<&'static str> {
    LEAD_SOURCES.iter().find(|s| s.key == key).map(|s| s.name)
}

// ───────────────────────── handlers ─────────────────────────

/// Where ONE contact's attribution belongs (kanban t_6c5be527).
#[derive(Debug, PartialEq, Eq)]
pub enum Attribution {
    /// A capture app pushed the lead: its `source_app` slug — or, for a legacy row that has no
    /// `metadata.source_app`, the app slug its `source` column carried (migration 069).
    App(String),
    /// One of CoreSwift's OWN channels captured the lead (`Inbound Email`, `Web-to-Lead`,
    /// `Booking`, …). A channel is not a capture app, so it is never an `Unrecognized source`.
    Channel(&'static str),
    /// Neither column names anything (a hand-typed or imported row from before the vocabulary).
    Unattributed,
}

/// `source_app` value CoreSwift's own surfaces write when the CRM itself captured the lead (a
/// booking through the tenant's own booking page, `src/booking/notify.rs`).
const SELF_SOURCE_APP: &str = "coreswift";

/// Decide the bucket from the two attribution columns. Pure, so the classification is unit-tested
/// without a database.
pub fn classify_attribution(app: Option<&str>, source: Option<&str>) -> Attribution {
    let app_key = app
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(normalize_source_app);
    if let Some(key) = app_key {
        // `coreswift` is the CRM's own surface, not a capture app: fall through to the channel
        // column so a booking reads as the `Booking` channel instead of an unknown app.
        if key != SELF_SOURCE_APP {
            return Attribution::App(key);
        }
    }
    if let Some(src) = source.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(ch) = crate::contacts::source::stored_channel(src) {
            return Attribution::Channel(ch);
        }
        // Free text (or a legacy slug) that names no channel: keep the pre-existing reading as a
        // capture-app slug so a caller is never hidden.
        let key = normalize_source_app(src);
        if key == "unknown" {
            return Attribution::Unattributed;
        }
        return Attribution::App(key);
    }
    Attribution::Unattributed
}

#[derive(Default, Clone, Copy)]
struct Tally {
    total: i64,
    recent: i64,
    last: Option<chrono::DateTime<chrono::Utc>>,
}

impl Tally {
    fn add(&mut self, total: i64, recent: i64, last: Option<chrono::DateTime<chrono::Utc>>) {
        self.total += total;
        self.recent += recent;
        if let Some(l) = last {
            match self.last {
                Some(cur) if cur >= l => {}
                _ => self.last = Some(l),
            }
        }
    }
    fn status(&self) -> &'static str {
        if self.recent > 0 {
            "feeding"
        } else if self.total > 0 {
            "idle"
        } else {
            "never"
        }
    }
    fn as_json(&self) -> Value {
        json!({
            "leads_total": self.total,
            "leads_30d": self.recent,
            "last_lead_at": self.last,
        })
    }
}

/// The Integration Center's lead-source rollup.
pub struct LeadSourceTable {
    /// The canonical capture apps (always all of them, so an idle app reads as idle) plus any
    /// genuinely unknown capture-app slug that delivered leads. Channels are NOT here.
    pub items: Vec<Value>,
    /// Leads captured directly in CoreSwift through one of its own channels, per channel.
    pub channels: Vec<Value>,
    /// Leads whose row names no attribution at all.
    pub unattributed: Value,
}

/// Lead sources for this tenant (kanban t_6c5be527).
///
/// A contact's attribution is `metadata.source_app` when a capture app pushed it; otherwise the
/// `source` column is read through the ONE channel vocabulary (`contacts::source`). A channel —
/// `Inbound Email`, `Web-to-Lead`, `Booking`, … — is CoreSwift's own capture, NOT a capture app, so
/// it is reported in `channels` and can never surface as an `Unrecognized source`.
async fn lead_source_rows(s: &AppState, tenant_id: Uuid) -> Result<LeadSourceTable, AppError> {
    let rows = sqlx::query(
        "SELECT NULLIF(btrim(COALESCE(metadata->>'source_app', '')), '') AS app,
                NULLIF(btrim(COALESCE(source, '')), '') AS src,
                COUNT(*) AS total,
                COUNT(*) FILTER (WHERE created_at > NOW() - INTERVAL '30 days') AS recent,
                MAX(created_at) AS last_lead_at
         FROM contacts
         WHERE tenant_id = $1
         GROUP BY 1, 2",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;

    let mut apps: std::collections::BTreeMap<String, Tally> = Default::default();
    let mut channels: std::collections::BTreeMap<&'static str, Tally> = Default::default();
    let mut unattributed = Tally::default();

    for r in rows.iter() {
        let app: Option<String> = r.get("app");
        let src: Option<String> = r.get("src");
        let total: i64 = r.get("total");
        let recent: i64 = r.get("recent");
        let last: Option<chrono::DateTime<chrono::Utc>> = r.get("last_lead_at");
        match classify_attribution(app.as_deref(), src.as_deref()) {
            Attribution::App(key) => apps.entry(key).or_default().add(total, recent, last),
            Attribution::Channel(label) => {
                channels.entry(label).or_default().add(total, recent, last)
            }
            Attribution::Unattributed => unattributed.add(total, recent, last),
        }
    }

    let mut out: Vec<Value> = vec![];
    for ls in LEAD_SOURCES {
        let t = apps.remove(ls.key).unwrap_or_default();
        out.push(json!({
            "key": ls.key,
            "name": ls.name,
            "description": ls.description,
            "icon": ls.icon,
            "url": ls.url,
            "cta": ls.cta,
            "leads_total": t.total,
            "leads_30d": t.recent,
            "last_lead_at": t.last,
            "status": t.status(),
        }));
    }

    // Unrecognized CAPTURE-APP sources that really delivered leads — never hide a caller.
    let mut unknown: Vec<(String, Tally)> = apps.into_iter().collect();
    unknown.sort_by(|a, b| b.1.total.cmp(&a.1.total).then_with(|| a.0.cmp(&b.0)));
    for (src, t) in unknown {
        out.push(json!({
            "key": src,
            "name": display_name_for(&src).unwrap_or("Unrecognized source"),
            "description": "Leads arrived with this source_app value — add it to the hub contract if it is a real capture app.",
            "icon": "help-circle",
            "url": Value::Null,
            "cta": Value::Null,
            "leads_total": t.total,
            "leads_30d": t.recent,
            "last_lead_at": t.last,
            "status": if t.recent > 0 { "feeding" } else { "idle" },
            "unrecognized": true,
        }));
    }

    let mut chan: Vec<(&'static str, Tally)> = channels.into_iter().collect();
    chan.sort_by(|a, b| b.1.total.cmp(&a.1.total).then_with(|| a.0.cmp(b.0)));
    let channels: Vec<Value> = chan
        .into_iter()
        .map(|(label, t)| {
            json!({
                "label": label,
                "leads_total": t.total,
                "leads_30d": t.recent,
                "last_lead_at": t.last,
            })
        })
        .collect();

    Ok(LeadSourceTable {
        items: out,
        channels,
        unattributed: unattributed.as_json(),
    })
}

/// GET /api/integration-center/lead-sources
pub async fn lead_sources(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let table = lead_source_rows(&s, tenant_id).await?;
    let items = table.items;
    let feeding = items
        .iter()
        .filter(|i| i.get("status").and_then(|v| v.as_str()) == Some("feeding"))
        .count();
    Ok(Json(json!({
        "items": items,
        "channels": table.channels,
        "unattributed": table.unattributed,
        "feeding": feeding,
        "auth": "Authorization: Bearer csk_… (create one below, then paste it into the capture app)",
        "push_endpoint": "/api/external/contacts",
    })))
}

/// GET /api/integration-center/overview — everything the hub's Integration Center renders.
pub async fn overview(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    // 1. Native connectors from the CATALOGUE (available_providers), joined to this
    //    tenant's live connection state. Names/descriptions/icons are the DB rows.
    let connector_slugs: Vec<String> = crate::native_apps::connectors::NATIVE_APPS
        .iter()
        .map(|a| a.slug.to_string())
        .collect();
    let rows = sqlx::query(
        "SELECT ap.key, ap.name, ap.description, ap.icon, ap.requires_base_url,
                ac.status, ac.last_test_ok, ac.last_test_at, ac.error_message,
                (ac.id IS NOT NULL) AS connected
         FROM available_providers ap
         LEFT JOIN app_connections ac
                ON ac.app_slug = ap.key AND ac.tenant_id = $1
         WHERE ap.key = ANY($2)
         ORDER BY ap.name",
    )
    .bind(tenant_id)
    .bind(&connector_slugs)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;

    let native: Vec<Value> = rows
        .iter()
        .map(|r| {
            let key: String = r.get("key");
            let access_level = crate::native_apps::connectors::NATIVE_APPS
                .iter()
                .find(|a| a.slug == key)
                .map(|a| a.access_level)
                .unwrap_or("admin_tenant");
            json!({
                "key": key,
                "name": r.get::<String, _>("name"),
                "description": r.get::<Option<String>, _>("description"),
                "icon": r.get::<Option<String>, _>("icon"),
                "access_level": access_level,
                "auth_type": "api_key",
                "requires_base_url": r.get::<bool, _>("requires_base_url"),
                "connected": r.get::<bool, _>("connected"),
                "status": r.get::<Option<String>, _>("status"),
                "last_test_ok": r.get::<Option<bool>, _>("last_test_ok"),
                "last_test_at": r.get::<Option<chrono::DateTime<chrono::Utc>>, _>("last_test_at"),
                "error_message": r.get::<Option<String>, _>("error_message"),
            })
        })
        .collect();

    // 2. Lead sources (live, from contacts).
    let sources_table = lead_source_rows(&s, tenant_id).await?;
    let sources = sources_table.items;
    let feeding = sources
        .iter()
        .filter(|i| i.get("status").and_then(|v| v.as_str()) == Some("feeding"))
        .count();

    // 3. The tenant's csk_ keys — prefix only.
    let key_rows = sqlx::query(
        "SELECT id, name, key_prefix, api_role, is_active, last_used_at, created_at,
                (key_sealed IS NOT NULL) AS recoverable
         FROM personal_api_keys WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(tenant_id)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;
    let keys: Vec<Value> = key_rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<Uuid, _>("id"),
                "name": r.get::<String, _>("name"),
                "prefix": r.get::<String, _>("key_prefix"),
                // `workspace` or `read_only` — the console prints it per key so a customer can
                // tell a read-write credential from a read-only one at a glance.
                "role": r.get::<String, _>("api_role"),
                "is_active": r.get::<bool, _>("is_active"),
                "last_used_at": r.get::<Option<chrono::DateTime<chrono::Utc>>, _>("last_used_at"),
                "created_at": r.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
                // `true` when the sealed copy exists, i.e. the View control can show the key.
                "recoverable": r.get::<bool, _>("recoverable"),
            })
        })
        .collect();

    // 4. Contacts totals, for the header.
    let totals = sqlx::query(
        "SELECT COUNT(*) AS contacts,
                COUNT(*) FILTER (WHERE created_at > NOW() - INTERVAL '30 days') AS contacts_30d
         FROM contacts WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_one(&s.db)
    .await
    .map_err(AppError::Database)?;

    // 5. Reverse cross-sell — one CTA per capture app.
    let cross_sell: Vec<Value> = LEAD_SOURCES
        .iter()
        .map(|ls| {
            json!({
                "key": ls.key,
                "name": ls.name,
                "description": ls.description,
                "icon": ls.icon,
                "url": ls.url,
                "cta": ls.cta,
            })
        })
        .collect();

    Ok(Json(json!({
        "tenant_id": tenant_id,
        "native_integrations": {
            "items": native,
            "connected": native.iter().filter(|n| n.get("connected").and_then(|v| v.as_bool()) == Some(true)).count(),
            "catalogue_source": "available_providers",
        },
        "lead_sources": {
            "items": sources,
            "channels": sources_table.channels,
            "unattributed": sources_table.unattributed,
            "feeding": feeding,
            "auth": "Authorization: Bearer csk_…",
            "push_endpoint": "/api/external/contacts",
        },
        "personal_keys": {
            "items": keys,
            "active": keys.iter().filter(|k| k.get("is_active").and_then(|v| v.as_bool()) == Some(true)).count(),
        },
        "cross_sell": cross_sell,
        "totals": {
            "contacts": totals.get::<i64, _>("contacts"),
            "contacts_30d": totals.get::<i64, _>("contacts_30d"),
        },
    })))
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/overview", axum::routing::get(overview))
        .route("/lead-sources", axum::routing::get(lead_sources))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_aliases_and_junk() {
        assert_eq!(normalize_source_app("IncentiveSwift"), "incentiveswift");
        assert_eq!(
            normalize_source_app("missedcall_responder"),
            "missedcallrespondr"
        );
        assert_eq!(
            normalize_source_app("MissedCall-Responder"),
            "missedcallrespondr"
        );
        assert_eq!(normalize_source_app("multi_directory"), "multidirectory");
        assert_eq!(
            normalize_source_app("FunnelSwift-Mobile"),
            "funnel-swift-mobile"
        );
        assert_eq!(normalize_source_app("  ADA-Swift "), "adaswift");
        assert_eq!(normalize_source_app("funnelswift"), "funnelswift");
        assert_eq!(normalize_source_app(""), "unknown");
        assert_eq!(normalize_source_app("Some New App"), "some-new-app");
    }

    /// ADASwift pushes the free ADA-audit prospects through `/api/external/contacts`
    /// (`source_app: "adaswift"`). It must resolve to a NAMED capture app — before this, every
    /// synced ADA-audit prospect rendered in the Integration Center as "Unrecognized source —
    /// add it to the hub contract if it is a real capture app" (kanban t_4370f18c).
    #[test]
    fn adaswift_is_a_canonical_capture_app() {
        let ada = LEAD_SOURCES
            .iter()
            .find(|ls| ls.key == "adaswift")
            .expect("adaswift must be in LEAD_SOURCES");
        assert_eq!(ada.name, "ADASwift");
        assert!(!ada.description.is_empty() && !ada.cta.is_empty() && !ada.url.is_empty());
        assert_eq!(normalize_source_app("adaswift"), "adaswift");
        assert_eq!(normalize_source_app("ADASwift"), "adaswift");
    }

    /// kanban t_506853a7: NewOaks (chat-assistant lead webhook) and XrideDispatch (fleet quotes and
    /// account people) are real capture apps that were still rendering as "Unrecognized source"
    /// because they had no `LEAD_SOURCES` row. Both slugs must resolve to a NAMED capture app.
    #[test]
    fn newoaks_and_xride_dispatch_are_canonical_capture_apps() {
        for (key, name) in [("newoaks", "NewOaks"), ("xride-dispatch", "Xride Dispatch")] {
            let src = LEAD_SOURCES
                .iter()
                .find(|ls| ls.key == key)
                .unwrap_or_else(|| panic!("{key} must be in LEAD_SOURCES"));
            assert_eq!(src.name, name);
            assert!(!src.description.is_empty() && !src.cta.is_empty() && !src.url.is_empty());
            assert_eq!(normalize_source_app(key), key);
            assert_eq!(
                classify_attribution(Some(key), None),
                Attribution::App(key.into())
            );
        }
    }

    /// kanban t_6c5be527: a CoreSwift CHANNEL is not a capture app. A contact whose `source` holds
    /// `Inbound Email` (or the older `Source: Inbound Email`) is one of the CRM's own channels and
    /// must never read as an "Unrecognized source"; a real unknown `source_app` still does.
    #[test]
    fn a_channel_is_not_an_unrecognized_capture_app() {
        assert_eq!(
            classify_attribution(None, Some("Inbound Email")),
            Attribution::Channel("Inbound Email")
        );
        assert_eq!(
            classify_attribution(None, Some("Source: Inbound Email")),
            Attribution::Channel("Inbound Email")
        );
        assert_eq!(
            classify_attribution(None, Some("Source: Web-to-Lead")),
            Attribution::Channel("Web-to-Lead")
        );
        // A spoke's source_app wins over the channel column, and a legacy app slug still counts.
        assert_eq!(
            classify_attribution(Some("funnelswift"), Some("Web-to-Lead")),
            Attribution::App("funnelswift".into())
        );
        assert_eq!(
            classify_attribution(None, Some("adaswift")),
            Attribution::App("adaswift".into())
        );
        // A genuinely unknown capture-app slug still surfaces for the hub contract.
        assert_eq!(
            classify_attribution(Some("some-new-app"), Some("Web-to-Lead")),
            Attribution::App("some-new-app".into())
        );
        // CoreSwift's own surface is not an app: the booking page's channel wins.
        assert_eq!(
            classify_attribution(Some("coreswift"), Some("Booking")),
            Attribution::Channel("Booking")
        );
        // No attribution at all is not a capture app either.
        assert_eq!(classify_attribution(None, None), Attribution::Unattributed);
    }
}
