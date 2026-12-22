//! Public newsletter subscribe door (kanban t_b6748c6a, ZaarHub flywheel 2026-12-22).
//!
//! The newsletter line lives on Letterman (letterman.ai); CoreSwift owns contacts, lists and tags.
//! This module is the ONE anonymous door a reader's signup comes through:
//!
//!   GET  /s/subscribe/:token                       hosted subscribe page (HTML, same origin)
//!   GET  /api/public/newsletter/:token             mapping read-back (JSON)
//!   POST /api/public/newsletter/:token/subscribe   { email, name? } -> contact + list + tags
//!   POST /api/public/newsletter/:token/unsubscribe { email }       -> leave list + suppress
//!
//! The token resolves a row of `newsletter_public_lists` (migration 311) which already names the
//! workspace, the existing "<City> - Subscribers" list, the existing "<code>-zh-newsletter" city
//! tag (same vocabulary the directory's newsletter sync uses) and the publication. No list name,
//! tag name or contact shape is invented here.
//!
//! Rules:
//! * email required and normalised through the fleet lead-capture contract
//!   (`crate::lead_capture`), name optional (1–100 chars when present);
//! * the contact goes through the ONE contact writer (`external_api::upsert_contact`) so the
//!   create/update arms, metadata and Prospect/Source tags match every other lead;
//! * membership and the `Subscriber` + city tag writes are idempotent (`ON CONFLICT DO NOTHING`);
//! * a suppressed or unsubscribed address (any `all`/`bulk` row in `email_suppressions` — written
//!   by this door, the one-click mail opt-out, or the operator) is refused with 409 and writes
//!   nothing;
//! * bot-guarded by a honeypot field (`website`) and by a dedicated per-IP rate limit
//!   (`rate_limiter::newsletter_rate_limit_middleware`, 10/min), on top of the general API limit.

use std::collections::HashMap;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// The public host the hosted subscribe page is printed under (the same base the register link
/// and the mail unsubscribe helper use).
pub const PUBLIC_BASE_URL: &str = "https://app.coreswiftcrm.com";

/// The public prefix the JSON door is nested at in `main.rs` (the route census reads the nest).
pub const PUBLIC_PREFIX: &str = "/api/public/newsletter";

#[derive(Debug, Clone)]
struct Mapping {
    tenant_id: Uuid,
    list_id: Uuid,
    list_name: String,
    city: String,
    publication: String,
    domain: String,
    tag_name: String,
}

async fn mapping_by_token(s: &AppState, token: &str) -> Result<Option<Mapping>, AppError> {
    let row: Option<(Uuid, Uuid, String, String, String, String, String)> = sqlx::query_as(
        "SELECT n.tenant_id, n.list_id, l.name, n.city, n.publication, n.domain, n.tag_name
           FROM newsletter_public_lists n
           JOIN lists l ON l.id = n.list_id AND l.tenant_id = n.tenant_id
          WHERE n.token = $1 AND n.is_active = true",
    )
    .bind(token)
    .fetch_optional(&s.db)
    .await?;
    Ok(row.map(
        |(tenant_id, list_id, list_name, city, publication, domain, tag_name)| Mapping {
            tenant_id,
            list_id,
            list_name,
            city,
            publication,
            domain,
            tag_name,
        },
    ))
}

/// Is the address opted out of bulk mail in this workspace? Written by this door's unsubscribe
/// arm, by the one-click mail opt-out (`mail_compliance::suppress`) or by the operator.
async fn suppressed(s: &AppState, tenant_id: Uuid, email: &str) -> Result<bool, AppError> {
    let found: Option<String> = sqlx::query_scalar(
        "SELECT reason FROM email_suppressions
          WHERE tenant_id = $1 AND address = $2 AND mail_class = ANY($3)
          ORDER BY created_at LIMIT 1",
    )
    .bind(tenant_id)
    .bind(crate::mail_compliance::normalise(email))
    .bind(vec!["all".to_string(), "bulk".to_string()])
    .fetch_optional(&s.db)
    .await?;
    Ok(found.is_some())
}

#[derive(Debug, Default, Deserialize)]
pub struct SubscribeRequest {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Honeypot — a human never fills this hidden field; a bot that does gets a success-shaped
    /// answer and writes nothing.
    #[serde(default)]
    pub website: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct UnsubscribeRequest {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
}

/// GET /api/public/newsletter/:token — what the token names. No personal data.
pub async fn info(
    State(s): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let Some(m) = mapping_by_token(&s, &token).await? else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "message": "this subscribe link is not active" })),
        ));
    };
    Ok((
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "city": m.city,
            "publication": m.publication,
            "list": m.list_name,
            "domain": m.domain,
            "subscribe_url": format!("{PUBLIC_BASE_URL}/s/subscribe/{}", token),
        })),
    ))
}

/// POST /api/public/newsletter/:token/subscribe
pub async fn subscribe(
    State(s): State<AppState>,
    Path(token): Path<String>,
    Json(body): Json<SubscribeRequest>,
) -> ApiResult<Response> {
    let Some(m) = mapping_by_token(&s, &token).await? else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "subscribed": false, "message": "this subscribe link is not active" })),
        )
            .into_response());
    };

    // Bot guard: the honeypot field must be empty. A filled field is answered like success and
    // writes nothing.
    if body
        .website
        .as_deref()
        .map(|w| !w.trim().is_empty())
        .unwrap_or(false)
    {
        return Ok((
            StatusCode::OK,
            Json(json!({ "ok": true, "subscribed": true })),
        )
            .into_response());
    }

    // Fleet lead-capture contract: email required + normalised, name optional
    // (empty never overwrites a stored name).
    let email = crate::lead_capture::email("Email", body.email.as_deref().unwrap_or(""))?;
    let raw_name = crate::security::free_text::strip_nul(body.name.as_deref().unwrap_or(""));
    let (first_name, last_name) = if raw_name.trim().is_empty() {
        (String::new(), String::new())
    } else {
        let checked = crate::lead_capture::person_name("Name", &raw_name)?;
        crate::lead_capture::split_name(&checked)
    };

    // Opt-out is honoured: a suppressed address is refused and nothing is written.
    if suppressed(&s, m.tenant_id, &email).await? {
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({
                "ok": false,
                "subscribed": false,
                "reason": "suppressed",
                "message": "This email address has unsubscribed from this newsletter."
            })),
        )
            .into_response());
    }

    // ONE contact writer (create or update inside the workspace).
    let mut builtin: HashMap<String, String> = HashMap::new();
    builtin.insert("email".to_string(), email.clone());
    builtin.insert("first_name".to_string(), first_name);
    builtin.insert("last_name".to_string(), last_name);
    builtin.insert("source".to_string(), "Web-to-Lead".to_string());
    let contact_id =
        crate::external_api::upsert_contact(&s, m.tenant_id, &builtin, "newsletter", &m.domain)
            .await?;

    // List membership — idempotent; the welcome/list automations fire only when the row is new.
    let was_member: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM list_members WHERE list_id = $1 AND contact_id = $2)",
    )
    .bind(m.list_id)
    .bind(contact_id)
    .fetch_one(&s.db)
    .await?;

    crate::external_api::assign_list_membership(&s, m.tenant_id, contact_id, m.list_id).await?;

    if !was_member {
        crate::automation::engine::fire_list_trigger(
            &s.db,
            m.tenant_id,
            contact_id,
            m.list_id,
            "ListAdded",
        )
        .await;
    }

    // Tag vocabulary: the global Subscriber tag + the city newsletter tag the directory's own
    // sync already uses (e.g. pb-zh-newsletter).
    crate::external_api::apply_tags(
        &s,
        m.tenant_id,
        contact_id,
        &["Subscriber".to_string(), m.tag_name.clone()],
    )
    .await?;

    let member_count: Option<i32> =
        sqlx::query_scalar("SELECT member_count FROM lists WHERE id = $1 AND tenant_id = $2")
            .bind(m.list_id)
            .bind(m.tenant_id)
            .fetch_optional(&s.db)
            .await?
            .flatten();

    tracing::info!(
        tenant = %m.tenant_id, list = %m.list_id, city = %m.city, already = was_member,
        "public newsletter subscribe"
    );

    Ok((
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "subscribed": true,
            "already": was_member,
            "city": m.city,
            "list": m.list_name,
            "member_count": member_count,
            "contact_id": contact_id
        })),
    )
        .into_response())
}

/// POST /api/public/newsletter/:token/unsubscribe — leaves THIS city's list, clears the city
/// newsletter tag (and the Subscriber tag when no newsletter list remains), and records the
/// bulk-mail suppression so the same address is refused at every future subscribe door and no
/// further mail goes to it.
pub async fn unsubscribe(
    State(s): State<AppState>,
    Path(token): Path<String>,
    Json(body): Json<UnsubscribeRequest>,
) -> ApiResult<Response> {
    let Some(m) = mapping_by_token(&s, &token).await? else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "unsubscribed": false, "message": "this subscribe link is not active" })),
        )
            .into_response());
    };

    if body
        .website
        .as_deref()
        .map(|w| !w.trim().is_empty())
        .unwrap_or(false)
    {
        return Ok((
            StatusCode::OK,
            Json(json!({ "ok": true, "unsubscribed": true })),
        )
            .into_response());
    }

    let email = crate::lead_capture::email("Email", body.email.as_deref().unwrap_or(""))?;

    // Always record the suppression for bulk mail (idempotent) so the address is honoured even
    // when it never reached the list.
    crate::mail_compliance::suppress(
        &s.db,
        m.tenant_id,
        &email,
        "unsubscribed",
        crate::mail_compliance::CLASS_BULK,
        "newsletter_public_page",
    )
    .await
    .map_err(AppError::Database)?;

    let contact: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
    )
    .bind(m.tenant_id)
    .bind(&email)
    .fetch_optional(&s.db)
    .await?;

    if let Some(contact_id) = contact {
        let removed = sqlx::query(
            "DELETE FROM list_members WHERE list_id = $1 AND contact_id = $2 AND tenant_id = $3",
        )
        .bind(m.list_id)
        .bind(contact_id)
        .bind(m.tenant_id)
        .execute(&s.db)
        .await?;

        if removed.rows_affected() > 0 {
            crate::automation::engine::fire_list_trigger(
                &s.db,
                m.tenant_id,
                contact_id,
                m.list_id,
                "ListRemoved",
            )
            .await;
        }

        // City tag goes; Subscriber goes only when the contact is on no newsletter list anymore.
        let still_on_any: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM list_members lm
               JOIN newsletter_public_lists n
                 ON n.list_id = lm.list_id AND n.tenant_id = lm.tenant_id
              WHERE lm.tenant_id = $1 AND lm.contact_id = $2",
        )
        .bind(m.tenant_id)
        .bind(contact_id)
        .fetch_one(&s.db)
        .await?;

        let mut names: Vec<String> = vec![m.tag_name.clone()];
        if still_on_any == 0 {
            names.push("Subscriber".to_string());
        }
        sqlx::query(
            "DELETE FROM tag_assignments ta
              USING tags t
              WHERE ta.tag_id = t.id
                AND ta.tenant_id = $1
                AND ta.entity_type = 'contact'
                AND ta.entity_id = $2
                AND lower(t.name) = ANY($3)",
        )
        .bind(m.tenant_id)
        .bind(contact_id)
        .bind(
            names
                .iter()
                .map(|n| n.to_lowercase())
                .collect::<Vec<String>>(),
        )
        .execute(&s.db)
        .await?;
        crate::lists::evaluator::refresh_dynamic_lists(&s.db, m.tenant_id).await;
    }

    tracing::info!(tenant = %m.tenant_id, city = %m.city, "public newsletter unsubscribe");
    Ok((
        StatusCode::OK,
        Json(json!({ "ok": true, "unsubscribed": true, "city": m.city })),
    )
        .into_response())
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn page_html(token: &str, city: &str, publication: &str) -> String {
    let t = esc(token);
    let p = esc(publication);
    let c = esc(city);
    format!(
        r##"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{p} — Newsletter</title>
<style>
body{{margin:0;font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;background:#f6f7f9;color:#111827}}
.wrap{{max-width:520px;margin:48px auto;padding:0 18px}}
.card{{background:#fff;border:1px solid #e5e7eb;border-radius:14px;padding:28px 26px;box-shadow:0 1px 3px rgba(0,0,0,.05)}}
h1{{font-size:22px;margin:0 0 6px}}
p.sub{{color:#4b5563;margin:0 0 20px;font-size:15px;line-height:1.5}}
label{{display:block;font-weight:600;font-size:14px;margin:14px 0 5px}}
input[type=email],input[type=text]{{width:100%;box-sizing:border-box;padding:11px 12px;border:1px solid #cbd5e1;border-radius:9px;font-size:15px}}
.hp{{position:absolute;left:-9999px;width:1px;height:1px;overflow:hidden}}
button{{margin-top:18px;width:100%;padding:12px 16px;border:0;border-radius:9px;background:#f27f2f;color:#fff;font-weight:700;font-size:15px;cursor:pointer}}
button[disabled]{{opacity:.6;cursor:default}}
.msg{{margin-top:14px;font-size:14px;min-height:20px}}
.msg.ok{{color:#047857}} .msg.err{{color:#b91c1c}}
hr{{border:0;border-top:1px solid #e5e7eb;margin:26px 0 18px}}
.small{{font-size:13px;color:#6b7280}}
</style></head><body><div class="wrap"><div class="card">
<h1>{p}</h1>
<p class="sub">Get {c} news in your inbox. Enter your email to subscribe — it takes a second.</p>
<form id="subForm" novalidate>
  <label for="email">Email address</label>
  <input id="email" name="email" type="email" required autocomplete="email" placeholder="name@example.com">
  <label for="name">Your name <span class="small">(optional)</span></label>
  <input id="name" name="name" type="text" autocomplete="name" maxlength="100" placeholder="First and last name">
  <div class="hp" aria-hidden="true"><label for="website">Website</label>
    <input id="website" name="website" type="text" tabindex="-1" autocomplete="off"></div>
  <button id="subBtn" type="submit">Subscribe</button>
  <div id="msg" class="msg" role="status"></div>
</form>
<hr>
<p class="small">Already subscribed and want to leave this list?</p>
<form id="unsubForm" novalidate>
  <input id="uemail" type="email" required autocomplete="email" placeholder="name@example.com">
  <button type="submit" style="background:#fff;color:#374151;border:1px solid #cbd5e1">Unsubscribe</button>
  <div id="umsg" class="msg" role="status"></div>
</form>
</div></div>
<script>
(function(){{
  var token = "{t}";
  var base = "/api/public/newsletter/" + encodeURIComponent(token);
  function send(path, payload, msgEl, okText){{
    return fetch(base + path, {{
      method: "POST",
      headers: {{ "Content-Type": "application/json" }},
      body: JSON.stringify(payload)
    }}).then(function(r){{ return r.json().catch(function(){{ return {{}}; }}).then(function(j){{ return {{status:r.status, body:j}}; }}); }});
  }}
  var sf = document.getElementById("subForm");
  sf.addEventListener("submit", function(e){{
    e.preventDefault();
    var btn = document.getElementById("subBtn"), msg = document.getElementById("msg");
    msg.className = "msg"; msg.textContent = "";
    var payload = {{
      email: document.getElementById("email").value,
      name: document.getElementById("name").value,
      website: document.getElementById("website").value
    }};
    btn.disabled = true; btn.textContent = "Subscribing...";
    send("/subscribe", payload, msg).then(function(res){{
      btn.disabled = false; btn.textContent = "Subscribe";
      if (res.status === 200 && res.body && res.body.subscribed) {{
        msg.className = "msg ok"; msg.textContent = okText || "You are subscribed. Thank you!";
        sf.reset();
      }} else {{
        msg.className = "msg err";
        msg.textContent = (res.body && res.body.message) || "Could not subscribe. Please try again.";
      }}
    }}).catch(function(){{
      btn.disabled = false; btn.textContent = "Subscribe";
      msg.className = "msg err"; msg.textContent = "Could not subscribe. Please try again.";
    }});
  }});
  var uf = document.getElementById("unsubForm");
  uf.addEventListener("submit", function(e){{
    e.preventDefault();
    var msg = document.getElementById("umsg");
    msg.className = "msg"; msg.textContent = "";
    send("/unsubscribe", {{ email: document.getElementById("uemail").value, website: "" }}, msg).then(function(res){{
      if (res.status === 200 && res.body && res.body.unsubscribed) {{
        msg.className = "msg ok"; msg.textContent = "You have been unsubscribed.";
        uf.reset();
      }} else {{
        msg.className = "msg err";
        msg.textContent = (res.body && res.body.message) || "Could not unsubscribe. Please try again.";
      }}
    }}).catch(function(){{
      msg.className = "msg err"; msg.textContent = "Could not unsubscribe. Please try again.";
    }});
  }});
}})();
</script></body></html>"##,
        p = p,
        c = c,
        t = t
    )
}

/// GET /s/subscribe/:token — the hosted subscribe page (root-level, outside the /api boundary).
pub async fn page(State(s): State<AppState>, Path(token): Path<String>) -> Response {
    match mapping_by_token(&s, &token).await {
        Ok(Some(m)) => Html(page_html(&token, &m.city, &m.publication)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Html(
                "<!doctype html><meta charset=\"utf-8\"><p>This subscribe link is not active.</p>",
            ),
        )
            .into_response(),
        Err(e) => e.into_response(),
    }
}

/// The public JSON door, nested at `/api/public/newsletter` in `main.rs`.
pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/:token", get(info))
        .route("/:token/subscribe", post(subscribe))
        .route("/:token/unsubscribe", post(unsubscribe))
}
