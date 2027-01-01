//! The three small pages a customer opens from an email: choose what you get, rate our help, keep me on
//! the list. No sign-in. The link is signed and names one person (or one ticket), and a page shows that
//! person nothing about themselves beyond their own choices.
//!
//! A LINK NEVER ACTS BY BEING OPENED. Mail scanners open every link in a message, so opening shows a
//! page and only pressing its button changes anything.

use axum::{
    extract::{Form, Path, Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;
use uuid::Uuid;

use super::service::{self, Event};
use crate::errors::AppError;
use crate::AppState;

fn mac(payload: &str) -> Option<Hmac<Sha256>> {
    // No secret, no links: an unsigned link would let anyone act for anyone.
    let secret = std::env::var("JWT_SECRET").ok().filter(|s| !s.is_empty())?;
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()).ok()?;
    m.update(b"milestone-link:");
    m.update(payload.as_bytes());
    Some(m)
}

pub fn token(kind: &str, tenant: Uuid, id: Uuid) -> Option<String> {
    let p = format!("{kind}.{}.{}", tenant.simple(), id.simple());
    let sig = hex::encode(mac(&p)?.finalize().into_bytes());
    Some(format!("{}.{}.{sig}", tenant.simple(), id.simple()))
}
pub fn read(kind: &str, token: &str) -> Option<(Uuid, Uuid)> {
    let mut it = token.split('.');
    let (t, i, sig) = (it.next()?, it.next()?, it.next()?);
    if it.next().is_some() {
        return None;
    }
    mac(&format!("{kind}.{t}.{i}"))?
        .verify_slice(&hex::decode(sig).ok()?)
        .ok()?;
    Some((Uuid::parse_str(t).ok()?, Uuid::parse_str(i).ok()?))
}
/// Empty when links cannot be signed, which holds the message instead of sending a dead link.
pub fn url(kind: &str, tenant: Uuid, id: Uuid) -> String {
    token(kind, tenant, id)
        .map(|t| format!("{}/api/public/milestones/{kind}/{t}", crate::email::APP_URL))
        .unwrap_or_default()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn page(status: StatusCode, title: &str, business: &str, body: &str) -> Response {
    let html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex"><title>{t}</title><style>
body{{margin:0;background:#f3f5f8;color:#17202e;font:17px/1.5 system-ui,-apple-system,"Segoe UI",sans-serif}}main{{max-width:520px;margin:0 auto;padding:32px 16px}}
.card{{background:#fff;border:1px solid #d6dce5;border-radius:14px;padding:24px}}.who{{color:#4c586a;margin:0 0 6px}}h1{{font-size:24px;line-height:1.25;margin:0 0 12px}}p{{margin:0 0 14px}}
fieldset{{border:0;padding:0;margin:0 0 18px}}legend{{font-weight:600;padding:0;margin-bottom:6px}}label.o{{display:flex;gap:12px;align-items:center;min-height:44px}}label.o input{{width:22px;height:22px;flex:none}}
.stars{{display:grid;grid-template-columns:repeat(5,1fr);gap:8px}}.stars label{{display:block;text-align:center}}.stars input{{position:absolute;opacity:0}}.stars span{{display:block;border:1px solid #8a96a8;border-radius:10px;padding:10px 2px;font-size:14px}}.stars b{{display:block;font-size:22px}}
.stars input:checked+span{{background:#1f4fbf;border-color:#1f4fbf;color:#fff}}.stars input:focus-visible+span{{outline:3px solid #8fb0f5;outline-offset:2px}}
textarea,input[type=number]{{width:100%;box-sizing:border-box;font:inherit;border:1px solid #8a96a8;border-radius:10px;padding:10px}}button{{width:100%;min-height:48px;border:0;border-radius:10px;background:#1f4fbf;color:#fff;font:inherit;font-weight:600;cursor:pointer}}button:focus-visible{{outline:3px solid #8fb0f5;outline-offset:2px}}
</style></head><body><main><div class="card"><p class="who">{b}</p><h1>{t}</h1>{body}</div></main></body></html>"#,
        t = esc(title),
        b = esc(business),
    );
    (
        status,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        Html(html),
    )
        .into_response()
}
fn bad_link() -> Response {
    page(StatusCode::NOT_FOUND, "This link doesn't work", "", "<p>It may have been cut off. Try opening it from the email again, or reply to the email and we'll help.</p>")
}

async fn business(s: &AppState, tenant: Uuid) -> Result<String, AppError> {
    let a = crate::playbook_library::service::load_answers(&s.db, tenant).await?;
    if !a.business.is_empty() {
        return Ok(a.business);
    }
    Ok(
        sqlx::query_scalar::<_, String>("SELECT name::text FROM tenants WHERE id = $1")
            .bind(tenant)
            .fetch_optional(&s.db)
            .await?
            .unwrap_or_default(),
    )
}
async fn contact(s: &AppState, tenant: Uuid, id: Uuid) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM contacts WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&s.db)
    .await?)
}

/// Every handler runs in the link's own account, never wider.
async fn scoped<F: std::future::Future<Output = Result<Response, AppError>>>(
    tenant: Uuid,
    f: F,
) -> Result<Response, AppError> {
    crate::tenant_context::scope(Some(tenant), f).await
}

pub async fn preferences_page(
    State(s): State<AppState>,
    Path(t): Path<String>,
) -> Result<Response, AppError> {
    let Some((tenant, id)) = read("preferences", &t) else {
        return Ok(bad_link());
    };
    scoped(tenant, async {
        if !contact(&s, tenant, id).await? {
            return Ok(bad_link());
        }
        let topics = service::settings(&s.db, tenant).await?.topics;
        let cur: (Vec<String>, bool, bool, Option<i32>) =
            sqlx::query_as("SELECT topics, marketing_email, marketing_text, reorder_every_days FROM contact_message_preferences WHERE tenant_id = $1 AND contact_id = $2")
                .bind(tenant).bind(id).fetch_optional(&s.db).await?.unwrap_or((vec![], true, true, None));
        let on = |b: bool| if b { " checked" } else { "" };
        let mut body = String::from(r#"<form method="post">"#);
        if !topics.is_empty() {
            body += "<fieldset><legend>What would you like to hear about?</legend>";
            for (i, n) in topics.iter().enumerate() {
                body += &format!(r#"<label class="o"><input type="checkbox" name="topic{i}" value="1"{}>{}</label>"#, on(cur.0.is_empty() || cur.0.contains(n)), esc(n));
            }
            body += "</fieldset>";
        }
        body += &format!(
            r#"<fieldset><legend>How should we reach you?</legend><label class="o"><input type="checkbox" name="email" value="1"{}>Email</label><label class="o"><input type="checkbox" name="text" value="1"{}>Text message</label></fieldset>
<fieldset><legend>Reorder reminders</legend><label>Every how many days? Leave blank to let us work it out.<input type="number" name="reorder" min="1" max="3650" value="{}"></label></fieldset>
<p>Untick both boxes to stop all marketing. You'll still get messages about your orders and appointments.</p><button>Save my choices</button></form>"#,
            on(cur.1), on(cur.2), cur.3.map(|d| d.to_string()).unwrap_or_default());
        Ok(page(StatusCode::OK, "Choose what you get", &business(&s, tenant).await?, &body))
    })
    .await
}

pub async fn save_preferences(
    State(s): State<AppState>,
    Path(t): Path<String>,
    Form(f): Form<Vec<(String, String)>>,
) -> Result<Response, AppError> {
    let Some((tenant, id)) = read("preferences", &t) else {
        return Ok(bad_link());
    };
    scoped(tenant, async {
        if !contact(&s, tenant, id).await? {
            return Ok(bad_link());
        }
        let has = |k: &str| f.iter().any(|(n, v)| n == k && v == "1");
        let all = service::settings(&s.db, tenant).await?.topics;
        let topics: Vec<String> = all.iter().enumerate().filter(|(i, _)| has(&format!("topic{i}"))).map(|(_, n)| n.clone()).collect();
        // No topic left ticked means none of them, not "has not chosen".
        let email = has("email") && (all.is_empty() || !topics.is_empty());
        let text = has("text") && (all.is_empty() || !topics.is_empty());
        let every = f.iter().find(|(n, _)| n == "reorder").and_then(|(_, v)| v.trim().parse::<i32>().ok()).filter(|d| (1..=3650).contains(d));
        sqlx::query(
            "INSERT INTO contact_message_preferences (tenant_id, contact_id, topics, marketing_email, marketing_text, reorder_every_days, stopped_reason, kept_at)
             VALUES ($1, $2, $3, $4, $5, $6, CASE WHEN $4 THEN NULL ELSE 'Their own choice' END, now())
             ON CONFLICT (tenant_id, contact_id) DO UPDATE SET topics = $3, marketing_email = $4, marketing_text = $5, reorder_every_days = $6,
                   stopped_reason = EXCLUDED.stopped_reason, kept_at = now(), changed_at = now()",
        )
        .bind(tenant).bind(id).bind(&topics).bind(email).bind(text).bind(every).execute(&s.db).await?;
        // The choice becomes a tag ("Topic: Offers"), so any list or audience can be built on it.
        for n in &all {
            let tag = format!("Topic: {n}");
            if topics.contains(n) {
                crate::tags::apply_or_create_by_name(&s.db, tenant, "contact", id, &tag, None).await?;
            } else {
                sqlx::query("DELETE FROM tag_assignments a USING tags t WHERE t.id = a.tag_id AND t.tenant_id = $1 AND a.entity_type = 'contact' AND a.entity_id = $2 AND lower(t.name) = lower($3)")
                    .bind(tenant).bind(id).bind(crate::tags::canonical_name(&tag)).execute(&s.db).await?;
            }
        }
        let how = match (email, text) { (true, true) => "email and text", (true, false) => "email", (false, true) => "text", _ => "" };
        if !how.is_empty() {
            let choices = if topics.is_empty() { "news and offers".to_string() } else { topics.join(", ") };
            service::fire(&s.db, tenant, Event { name: "preferences_changed", key: format!("prefs:{id}:{}", chrono::Utc::now().timestamp()), contact: Some(id),
                context: serde_json::json!({ "choices": choices, "channels": how }), ..Default::default() }).await;
        }
        let msg = if how.is_empty() { "<p>We won't send you marketing messages any more. Messages about your orders and appointments still arrive.</p>" } else { "<p>Your choices are saved. You can come back to this page from any of our emails.</p>" };
        Ok(page(StatusCode::OK, "Saved", &business(&s, tenant).await?, msg))
    })
    .await
}

#[derive(Deserialize)]
pub struct Score {
    #[serde(default)]
    pub score: Option<i16>,
    #[serde(default)]
    pub comment: Option<String>,
}

pub async fn rating_page(
    State(s): State<AppState>,
    Path(t): Path<String>,
    Query(q): Query<Score>,
) -> Result<Response, AppError> {
    let Some((tenant, ticket)) = read("rate", &t) else {
        return Ok(bad_link());
    };
    scoped(tenant, async {
        let row: Option<(String,)> = sqlx::query_as("SELECT subject FROM tickets WHERE id = $1 AND tenant_id = $2").bind(ticket).bind(tenant).fetch_optional(&s.db).await?;
        let Some((subject,)) = row else { return Ok(bad_link()) };
        let mut stars = String::new();
        for (n, w) in [(1, "Bad"), (2, "Poor"), (3, "Okay"), (4, "Good"), (5, "Great")] {
            stars += &format!(r#"<label><input type="radio" name="score" value="{n}" required{}><span><b>{n}</b>{w}</span></label>"#, if q.score == Some(n) { " checked" } else { "" });
        }
        let body = format!(r#"<p>{}</p><form method="post"><fieldset><legend>How was the help you got?</legend><div class="stars">{stars}</div></fieldset>
<p><label for="c">Anything you'd like to add? (optional)</label><textarea id="c" name="comment" rows="3" maxlength="2000"></textarea></p><button>Send my rating</button></form>"#, esc(&subject));
        Ok(page(StatusCode::OK, "How did we do?", &business(&s, tenant).await?, &body))
    })
    .await
}

pub async fn save_rating(
    State(s): State<AppState>,
    Path(t): Path<String>,
    Form(f): Form<Score>,
) -> Result<Response, AppError> {
    let Some((tenant, ticket)) = read("rate", &t) else {
        return Ok(bad_link());
    };
    let Some(score) = f.score.filter(|n| (1..=5).contains(n)) else {
        return Err(AppError::Validation("Pick a number from 1 to 5.".into()));
    };
    scoped(tenant, async {
        let comment = f.comment.as_deref().map(crate::security::free_text::strip_nul).map(|c| c.trim().chars().take(2000).collect::<String>()).filter(|c| !c.is_empty());
        let mut tx = s.db.begin().await?;
        let c: Option<Option<Uuid>> = sqlx::query_scalar(
            "UPDATE tickets SET csat_score = $3, csat_comment = $4, csat_rated_at = now() WHERE id = $1 AND tenant_id = $2 RETURNING contact_id")
            .bind(ticket).bind(tenant).bind(score).bind(&comment).fetch_optional(&mut *tx).await?;
        let Some(contact) = c else { return Ok(bad_link()) };
        crate::helpdesk::routing::event(&mut tx, ticket, &format!("The customer rated this {score} out of 5.{}", comment.map(|c| format!(" \"{c}\"")).unwrap_or_default())).await?;
        tx.commit().await?;
        service::on_rating(&s.db, tenant, ticket, contact, score).await;
        let msg = if score <= 2 { "<p>I'm sorry this wasn't better. Your rating has gone to a manager.</p>" } else { "<p>Your rating helps us do this well.</p>" };
        Ok(page(StatusCode::OK, "Thank you", &business(&s, tenant).await?, msg))
    })
    .await
}

pub async fn keep_page(
    State(s): State<AppState>,
    Path(t): Path<String>,
) -> Result<Response, AppError> {
    let Some((tenant, id)) = read("keep", &t) else {
        return Ok(bad_link());
    };
    scoped(tenant, async {
        if !contact(&s, tenant, id).await? {
            return Ok(bad_link());
        }
        Ok(page(StatusCode::OK, "Still want our emails?", &business(&s, tenant).await?, r#"<p>Press the button and we'll keep emailing you. You can stop at any time.</p><form method="post"><button>Yes, keep them coming</button></form>"#))
    })
    .await
}
pub async fn save_keep(
    State(s): State<AppState>,
    Path(t): Path<String>,
) -> Result<Response, AppError> {
    let Some((tenant, id)) = read("keep", &t) else {
        return Ok(bad_link());
    };
    scoped(tenant, async {
        if !contact(&s, tenant, id).await? {
            return Ok(bad_link());
        }
        // Pressing the button is the person saying yes, whichever way email had been stopped.
        sqlx::query(
            "INSERT INTO contact_message_preferences (tenant_id, contact_id, kept_at) VALUES ($1, $2, now())
             ON CONFLICT (tenant_id, contact_id) DO UPDATE SET kept_at = now(), changed_at = now(),
                marketing_email = true, stopped_reason = NULL",
        )
        .bind(tenant).bind(id).execute(&s.db).await?;
        Ok(page(StatusCode::OK, "You're staying on the list", &business(&s, tenant).await?, "<p>Thanks for letting us know.</p>"))
    })
    .await
}

/// The review link, by way of us: opening it is how the reminder knows it is no longer needed.
pub async fn review_redirect(
    State(s): State<AppState>,
    Path(t): Path<String>,
) -> Result<Response, AppError> {
    let Some((tenant, run)) = read("go", &t) else {
        return Ok(bad_link());
    };
    scoped(tenant, async {
        let link: Option<String> = sqlx::query_scalar("SELECT review_link FROM tenant_business_profile WHERE tenant_id = $1 LIMIT 1").bind(tenant).fetch_optional(&s.db).await?.flatten();
        let Some(link) = link.map(|l| l.trim().to_string()).filter(|l| l.starts_with("https://") || l.starts_with("http://")) else { return Ok(bad_link()) };
        sqlx::query("UPDATE milestone_runs SET context = context || '{\"review_clicked\": true}'::jsonb WHERE id = $1 AND tenant_id = $2").bind(run).bind(tenant).execute(&s.db).await?;
        Ok(Redirect::to(&link).into_response())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_only_opens_its_own_page_for_its_own_person() {
        std::env::set_var("JWT_SECRET", "test-secret");
        let (t, i) = (Uuid::new_v4(), Uuid::new_v4());
        let k = token("rate", t, i).unwrap();
        assert_eq!(read("rate", &k), Some((t, i)));
        assert_eq!(
            read("keep", &k),
            None,
            "a rating link is not a keep-me link"
        );
        assert_eq!(
            read(
                "rate",
                &k.replacen(&t.simple().to_string(), &i.simple().to_string(), 1)
            ),
            None
        );
        assert_eq!(read("rate", &format!("{k}00")), None);
        assert_eq!(read("rate", ""), None);
    }
}
