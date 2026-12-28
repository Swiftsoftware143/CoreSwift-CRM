//! HTTP arms for referrals and the referral link (kanban t_7b2f3629).
//!
//! Console (`/api/referrals`, a signed-in session) and the issued-key door (`/api/v1/referrals`)
//! share [`routes`] — one handler set, two credential layers. The public arms (`/api/public/referral/:code`
//! and the `/r/:code` page) are anonymous on purpose: the code in the link IS the credential, and
//! it can only ever write a referral for the workspace that owns it.

use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use super::service;

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub limit: Option<i64>,
}

/// `GET /api/referrals` — settings, counts, the referrals list and the ready-made automation state.
pub async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<ListQuery>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let _ = service::ensure_draft_automation(&s.db, t).await;
    let limit = q.limit.unwrap_or(100);
    Ok(Json(service::list(&s.db, t, limit).await?))
}

/// `GET /api/referrals/settings`
pub async fn get_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::settings(&s.db, t).await?.to_json()))
}

#[derive(Debug, Deserialize)]
pub struct SettingsBody {
    #[serde(default)]
    pub reward_trigger: Option<String>,
    #[serde(default)]
    pub incentiveswift_campaign_id: Option<String>,
    /// true = clear the chosen campaign (no reward, referral request still works).
    #[serde(default)]
    pub clear_campaign: Option<bool>,
}

/// `PUT /api/referrals/settings` — what earns the reward (books | buys) and which IncentiveSwift
/// campaign is the reward.
pub async fn put_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<SettingsBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let saved = service::save_settings(
        &s.db,
        t,
        b.reward_trigger.as_deref(),
        b.incentiveswift_campaign_id.as_deref(),
        b.clear_campaign.unwrap_or(false),
    )
    .await?;
    let user = Uuid::parse_str(&c.sub).ok();
    crate::audit::logger::log_event(
        &s.db,
        t,
        user,
        "referrals.settings",
        "tenant",
        Some(t),
        Some(saved.to_json()),
        None,
    )
    .await;
    Ok(Json(saved.to_json()))
}

#[derive(Debug, Deserialize)]
pub struct LinkBody {
    pub contact_id: Uuid,
}

/// `POST /api/referrals/link` — the personal referral link for one contact (get-or-create).
pub async fn create_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<LinkBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let code = service::link_code(&s.db, t, b.contact_id).await?;
    Ok(Json(json!({
        "contact_id": b.contact_id,
        "code": code,
        "url": service::link_url(&code),
    })))
}

/// `GET /api/referrals/link/:contact_id` — the SAME link, created on first read (so the contact
/// card and the screen always show one link per customer).
pub async fn contact_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let code = service::link_code(&s.db, t, contact_id).await?;
    let url = service::link_url(&code);
    let (referrals, rewards): (i64, i64) = sqlx::query_as(
        "SELECT \
            (SELECT COUNT(*) FROM referrals WHERE tenant_id = $1 AND referrer_contact_id = $2 AND NOT self_referral), \
            (SELECT COUNT(*) FROM referral_rewards WHERE tenant_id = $1 AND referrer_contact_id = $2)",
    )
    .bind(t)
    .bind(contact_id)
    .fetch_one(&s.db)
    .await?;
    Ok(Json(json!({
        "contact_id": contact_id,
        "code": code,
        "url": url,
        "referrals": referrals,
        "rewards": rewards,
    })))
}

#[derive(Debug, Deserialize)]
pub struct AutomationBody {
    /// true = turn the ready-made automation ON; false = back to draft (paused).
    pub active: bool,
}

/// `POST /api/referrals/automation` — turn the ready-made "Job done" automation on or off.
pub async fn automation(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<AutomationBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let (id, active) = service::set_draft_active(&s.db, t, b.active).await?;
    let user = Uuid::parse_str(&c.sub).ok();
    crate::audit::logger::log_event(
        &s.db,
        t,
        user,
        if active {
            "referrals.automation.activate"
        } else {
            "referrals.automation.pause"
        },
        "automation_rule",
        Some(id),
        Some(json!({ "active": active })),
        None,
    )
    .await;
    Ok(Json(json!({ "id": id, "active": active })))
}

// ── PUBLIC: the personal referral link ─────────────────────────────────────────────────────────

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// `GET /api/public/referral/:code` — who sent you (first name + business only).
pub async fn public_info(
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let owner = service::link_owner(&s.db, code.trim())
        .await?
        .ok_or_else(|| AppError::NotFound("this referral link is not valid".into()))?;
    Ok(Json(json!({
        "referrer_first_name": owner.referrer_name.split_whitespace().next().unwrap_or("Someone"),
        "business_name": owner.business_name,
    })))
}

#[derive(Debug, Deserialize)]
pub struct PublicBody {
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
}

/// `POST /api/public/referral/:code` — the friend leaves their details; the new contact is tied to
/// the person who sent them.
pub async fn public_submit(
    State(s): State<AppState>,
    Path(code): Path<String>,
    Json(b): Json<PublicBody>,
) -> ApiResult<impl IntoResponse> {
    let out = service::submit(
        &s.db,
        code.trim(),
        &service::PublicSubmit {
            email: b.email,
            phone: b.phone,
            first_name: b.first_name,
            last_name: b.last_name,
        },
    )
    .await?;
    Ok(Json(json!({
        "status": out.status,
        "message": out.message,
        "referral_id": out.referral_id,
    })))
}

/// `GET /r/:code` — the page a friend opens. One small self-contained page: the form posts the
/// same JSON the API takes, so there is one validation path.
pub async fn public_page(
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> Result<Response, AppError> {
    let owner = service::link_owner(&s.db, code.trim())
        .await?
        .ok_or_else(|| AppError::NotFound("this referral link is not valid".into()))?;
    let first = owner
        .referrer_name
        .split_whitespace()
        .next()
        .unwrap_or("Someone");
    let business = owner.business_name;
    let code_json = esc(code.trim());
    let html = format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Recommended by {first} — {business}</title>
<style>
body{{font:15px/1.6 -apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;background:#f6f7f9;color:#111827;margin:0}}
.box{{max-width:460px;margin:48px auto;background:#fff;border-radius:12px;padding:28px;box-shadow:0 1px 3px rgba(0,0,0,.08)}}
h1{{font-size:20px;margin:0 0 6px}}p{{margin:0 0 16px;color:#374151}}
label{{display:block;font-size:13px;font-weight:600;margin:12px 0 4px}}
input{{width:100%;box-sizing:border-box;padding:10px 12px;border:1px solid #d1d5db;border-radius:8px;font-size:15px}}
button{{margin-top:18px;width:100%;padding:11px;border:0;border-radius:8px;background:#111827;color:#fff;font-size:15px;font-weight:600;cursor:pointer}}
.msg{{margin-top:14px;font-size:14px}}.ok{{color:#065f46}}.err{{color:#991b1b}}small{{color:#6b7280}}
</style></head><body>
<div class="box">
<h1>{first} thought you would like {business}</h1>
<p>Leave your details and {business} will be in touch.</p>
<form id="f">
<label for="first_name">First name</label><input id="first_name" name="first_name" autocomplete="given-name">
<label for="last_name">Last name</label><input id="last_name" name="last_name" autocomplete="family-name">
<label for="email">Email</label><input id="email" name="email" type="email" required autocomplete="email">
<label for="phone">Phone <small>(optional)</small></label><input id="phone" name="phone" autocomplete="tel">
<button type="submit">Send</button>
</form>
<div id="msg" class="msg"></div>
</div>
<script>
document.getElementById('f').addEventListener('submit', function (e) {{
  e.preventDefault();
  var body = {{
    first_name: document.getElementById('first_name').value,
    last_name: document.getElementById('last_name').value,
    email: document.getElementById('email').value,
    phone: document.getElementById('phone').value
  }};
  var msg = document.getElementById('msg');
  fetch('/api/public/referral/' + encodeURIComponent('{code_json}'), {{
    method: 'POST', headers: {{'Content-Type': 'application/json'}}, body: JSON.stringify(body)
  }}).then(function (r) {{ return r.json().then(function (j) {{ return {{ ok: r.ok, j: j }}; }}); }})
    .then(function (res) {{
      msg.className = 'msg ' + (res.ok ? 'ok' : 'err');
      msg.textContent = res.ok ? (res.j.message || 'Thank you.') : (res.j.message || res.j.error || 'Could not save your details.');
    }})
    .catch(function () {{ msg.className = 'msg err'; msg.textContent = 'Could not reach the server.'; }});
}});
</script>
</body></html>"#,
        first = esc(first),
        business = esc(&business),
        code_json = code_json
    );
    Ok((StatusCode::OK, Html(html)).into_response())
}
