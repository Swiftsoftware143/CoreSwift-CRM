//! Public newsletter subscribe door (kanban t_b6748c6a, ZaarHub flywheel 2026-12-22).
//!
//! The newsletter line lives on Letterman (letterman.ai); CoreSwift owns contacts, lists and tags.
//! This module is the ONE anonymous door a reader's signup comes through:
//!
//!   GET  /s/subscribe/:token                       hosted subscribe page (HTML, same origin)
//!   GET  /api/public/newsletter/:token             mapping read-back (JSON)
//!   POST /api/public/newsletter/:token/subscribe   { email, name? } -> contact + list + tags
//!   POST /api/public/newsletter/:token/subscriptions { email }      -> the lists this address is on
//!   POST /api/public/newsletter/:token/unsubscribe { email, list_ids? | all? } -> leave the chosen lists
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
//! * AN UNSUBSCRIBE IS PER LIST, NOT GLOBAL (kanban t_a332b4b2, David 2026-12-27). A city
//!   newsletter is ONE list, and a reader who moves may leave the old city and join the new one.
//!   Leaving a list writes a `newsletter_list_opt_outs` row for THAT list only (migration 329),
//!   removes the list membership and the city tag, and writes NO tenant-wide
//!   `email_suppressions` row — the address stays free to subscribe to any other city newsletter,
//!   and to re-join this one (subscribing clears the per-list opt-out);
//! * the ONLY global stop is the explicit "unsubscribe from all emails" choice (`all: true`),
//!   which writes the `all` suppression row in `email_suppressions`. While that row exists every
//!   subscribe door answers 409 "suppressed" and the page says so;
//! * bot-guarded by a honeypot field (`website`) and by a dedicated per-IP rate limit
//!   (`rate_limiter::newsletter_rate_limit_middleware`, 10/min), on top of the general API limit.

use std::collections::{HashMap, HashSet};

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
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
          WHERE n.token = $1 AND n.disabled_at IS NULL",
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

/// Is the address opted out of bulk mail in this workspace? Written by this door's explicit
/// "all emails" arm, by the one-click mail opt-out (`mail_compliance::suppress`) or by the
/// operator. A per-list opt-out is NOT this — see `list_opted_out`.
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

/// Did this address leave THIS newsletter list? (kanban t_a332b4b2.) ONE definition, read by the
/// public subscribe door, the broadcast audience resolver, the list automations and the draft
/// approval door — a per-list opt-out is never a global suppression.
pub async fn list_opted_out(db: &PgPool, tenant_id: Uuid, list_id: Uuid, email: &str) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM newsletter_list_opt_outs
                        WHERE tenant_id = $1 AND list_id = $2 AND address = $3)",
    )
    .bind(tenant_id)
    .bind(list_id)
    .bind(crate::mail_compliance::normalise(email))
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

/// The addresses that left any of these lists (lower-cased). Used where an audience is resolved to
/// many recipients at once (a broadcast, a draft approval) so a list's own send skips them.
pub async fn list_opt_out_addresses(
    db: &PgPool,
    tenant_id: Uuid,
    list_ids: &[Uuid],
) -> HashSet<String> {
    if list_ids.is_empty() {
        return HashSet::new();
    }
    sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT lower(address) FROM newsletter_list_opt_outs
          WHERE tenant_id = $1 AND list_id = ANY($2)",
    )
    .bind(tenant_id)
    .bind(list_ids)
    .fetch_all(db)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect()
}

/// Record a per-list opt-out. Idempotent: pressing the button twice is one row. Reads back the row
/// id and created_at for the sender-side consent push (kanban t_d06431a6), spawned in the
/// background AFTER the local row is written.
async fn record_list_opt_out(
    db: &PgPool,
    tenant_id: Uuid,
    list_id: Uuid,
    email: &str,
) -> Result<(), sqlx::Error> {
    let address = crate::mail_compliance::normalise(email);
    let (row_id, created_at): (Uuid, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
        "INSERT INTO newsletter_list_opt_outs (tenant_id, list_id, address, reason, source)
         VALUES ($1, $2, $3, 'unsubscribed', 'newsletter_public_page')
         ON CONFLICT (tenant_id, list_id, address)
         DO UPDATE SET reason = EXCLUDED.reason, source = EXCLUDED.source, updated_at = now()
         RETURNING id, created_at",
    )
    .bind(tenant_id)
    .bind(list_id)
    .bind(&address)
    .fetch_one(db)
    .await?;
    // UNSUBSCRIBE (kanban t_1f2acf89): every automation on this channel stops for the contact —
    // except notices the law requires. A newsletter (Ongoing group) stops here, not on a reply.
    crate::automation::stop_rules::on_unsubscribe(db, tenant_id, email).await;
    crate::consent_layer::mirror_newsletter_opt_out(db, tenant_id, &address, row_id, created_at);
    Ok(())
}

/// The address chose to subscribe again: the per-list opt-out for THIS list is lifted.
async fn clear_list_opt_out(
    db: &PgPool,
    tenant_id: Uuid,
    list_id: Uuid,
    email: &str,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "DELETE FROM newsletter_list_opt_outs
          WHERE tenant_id = $1 AND list_id = $2 AND address = $3",
    )
    .bind(tenant_id)
    .bind(list_id)
    .bind(crate::mail_compliance::normalise(email))
    .execute(db)
    .await?;
    Ok(done.rows_affected())
}

/// Drop the city newsletter tag from a contact (only that one tag).
async fn clear_city_tag(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    tag_name: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM tag_assignments ta
          USING tags t
          WHERE ta.tag_id = t.id
            AND ta.tenant_id = $1
            AND ta.entity_type = 'contact'
            AND ta.entity_id = $2
            AND lower(t.name) = lower($3)",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(tag_name)
    .execute(db)
    .await?;
    Ok(())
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
    /// The lists the reader chose to leave. Absent = the list this page is for (the original
    /// one-list call shape, which is now a per-list opt-out and never a global suppression).
    #[serde(default)]
    pub list_ids: Option<Vec<String>>,
    /// The explicit "unsubscribe from ALL emails" choice — the ONLY arm that writes a tenant-wide
    /// suppression. Absent = false.
    #[serde(default)]
    pub all: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
pub struct SubscriptionsRequest {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
}

/// A newsletter list this tenant runs, plus where one address stands on it.
struct SubscriptionRow {
    list_id: Uuid,
    city: String,
    publication: String,
    list_name: String,
    token: String,
    subscribed: bool,
    opted_out: bool,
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
            "consent": crate::consent_capture::wording_for(&s.db, m.tenant_id, "newsletter")
                .await
                .map(|w| w.to_json())
                .unwrap_or(serde_json::Value::Null),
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

    // THE ONLY BLOCKING CHOICE: "unsubscribe from all emails" (a tenant-wide suppression row).
    // A per-list opt-out is NOT this — it is cleared below and the subscription goes through.
    if suppressed(&s, m.tenant_id, &email).await? {
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({
                "ok": false,
                "subscribed": false,
                "reason": "suppressed",
                "message": "This email address has unsubscribed from all emails from this publication. Contact the publication if you want to be added again."
            })),
        )
            .into_response());
    }

    // A per-list opt-out is the person choosing to re-subscribe to the list they left: lift it.
    let rejoin = clear_list_opt_out(&s.db, m.tenant_id, m.list_id, &email).await? > 0;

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
        rejoined = rejoin, "public newsletter subscribe"
    );

    // CONSENT CAPTURE (kanban t_7832c786): pressing Subscribe under the consent sentence IS the
    // person's affirmative answer for the `newsletter` purpose. One evidence row (`granted`, the
    // exact sentence + version shown, the form id, the submission id) is written here, and the
    // shared consent service is told off the request path: a refused or unreachable service leaves
    // the row queued and the subscription exactly as it was.
    {
        let submission_id = Uuid::new_v4();
        let form_id = format!("newsletter_public:{}", m.list_id);
        let sub = crate::consent_capture::Submission {
            tenant_id: m.tenant_id,
            submission_id,
            form_key: "newsletter_public",
            form_id: &form_id,
            address: &email,
            contact_id: Some(contact_id),
        };
        let queued =
            crate::consent_capture::record_answers(&s.db, &sub, &[("newsletter", true)]).await;
        if !queued.is_empty() {
            let db = s.db.clone();
            crate::tenant_context::spawn_scoped(async move {
                crate::consent_capture::deliver(&db, queued).await;
            });
        }
    }

    Ok((
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "subscribed": true,
            "already": was_member,
            "rejoined": rejoin,
            "city": m.city,
            "list": m.list_name,
            "member_count": member_count,
            "contact_id": contact_id
        })),
    )
        .into_response())
}

/// POST /api/public/newsletter/:token/subscriptions — which city newsletters this address is on
/// (and which it has left), so the page can show one checkbox per list instead of a binary
/// "this newsletter / all" choice (David, 2026-12-27). Reads only what this tenant's newsletter
/// lists say about that one address; the token is the credential and the door is rate-limited.
pub async fn subscriptions(
    State(s): State<AppState>,
    Path(token): Path<String>,
    Json(body): Json<SubscriptionsRequest>,
) -> ApiResult<Response> {
    let Some(m) = mapping_by_token(&s, &token).await? else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "message": "this subscribe link is not active" })),
        )
            .into_response());
    };

    if body
        .website
        .as_deref()
        .map(|w| !w.trim().is_empty())
        .unwrap_or(false)
    {
        return Ok((StatusCode::OK, Json(json!({ "ok": true, "lists": [] }))).into_response());
    }

    let email = crate::lead_capture::email("Email", body.email.as_deref().unwrap_or(""))?;
    let addr = crate::mail_compliance::normalise(&email);

    let rows: Vec<(Uuid, String, String, String, String, bool, bool)> = sqlx::query_as(
        "SELECT n.list_id, n.city, n.publication, n.token, l.name,
                EXISTS (SELECT 1 FROM list_members lm
                          JOIN contacts c ON c.id = lm.contact_id
                         WHERE lm.list_id = n.list_id AND lm.tenant_id = n.tenant_id
                           AND lower(c.email) = $2) AS subscribed,
                EXISTS (SELECT 1 FROM newsletter_list_opt_outs o
                         WHERE o.tenant_id = n.tenant_id AND o.list_id = n.list_id
                           AND o.address = $2) AS opted_out
           FROM newsletter_public_lists n
           JOIN lists l ON l.id = n.list_id AND l.tenant_id = n.tenant_id
          WHERE n.tenant_id = $1 AND n.disabled_at IS NULL
          ORDER BY n.city",
    )
    .bind(m.tenant_id)
    .bind(&addr)
    .fetch_all(&s.db)
    .await?;

    let all_emails_unsubscribed = suppressed(&s, m.tenant_id, &email).await?;

    let mut lists: Vec<SubscriptionRow> = Vec::new();
    for (list_id, city, publication, tok, list_name, subscribed, opted_out) in rows {
        if subscribed || opted_out {
            lists.push(SubscriptionRow {
                list_id,
                city,
                publication,
                list_name,
                token: tok,
                subscribed,
                opted_out,
            });
        }
    }

    let payload: Vec<serde_json::Value> = lists
        .iter()
        .map(|r| {
            json!({
                "list_id": r.list_id,
                "city": r.city,
                "publication": r.publication,
                "list": r.list_name,
                "subscribed": r.subscribed,
                "opted_out": r.opted_out,
                "subscribe_url": format!("{PUBLIC_BASE_URL}/s/subscribe/{}", r.token),
            })
        })
        .collect();

    tracing::info!(
        tenant = %m.tenant_id, city = %m.city, lists = lists.len(),
        "public newsletter subscription lookup"
    );

    Ok((
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "city": m.city,
            "publication": m.publication,
            "all_emails_unsubscribed": all_emails_unsubscribed,
            "lists": payload,
        })),
    )
        .into_response())
}

/// POST /api/public/newsletter/:token/unsubscribe — PER LIST (kanban t_a332b4b2).
///
/// `list_ids` names the newsletters the reader chose to leave; absent means the list this page is
/// for. Each one gets a `newsletter_list_opt_outs` row, the membership and the city tag go, and
/// the `Subscriber` tag goes only when no newsletter list remains — NO tenant-wide suppression, so
/// the address can still subscribe to another city's newsletter (and to re-join this one).
///
/// `all: true` is the separate "unsubscribe from all emails" choice and is the ONLY arm that
/// writes the tenant-wide suppression (`mail_class = 'all'`), honoured by every mail gate.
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
    let all = body.all.unwrap_or(false);

    // Every newsletter list this workspace runs: (list_id, city, tag_name, token).
    let tenant_lists: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT list_id, city, tag_name, token FROM newsletter_public_lists
          WHERE tenant_id = $1 AND disabled_at IS NULL ORDER BY city",
    )
    .bind(m.tenant_id)
    .fetch_all(&s.db)
    .await?;

    let contact: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
    )
    .bind(m.tenant_id)
    .bind(&email)
    .fetch_optional(&s.db)
    .await?;

    // Which lists does this call leave?
    let mut chosen: Vec<Uuid> = Vec::new();
    if all {
        // ALL EMAILS: every newsletter list the address is on right now, plus the page's own list.
        chosen.push(m.list_id);
        if let Some(contact_id) = contact {
            let on: Vec<Uuid> = sqlx::query_scalar(
                "SELECT DISTINCT lm.list_id FROM list_members lm
                  WHERE lm.tenant_id = $1 AND lm.contact_id = $2
                    AND lm.list_id = ANY($3)",
            )
            .bind(m.tenant_id)
            .bind(contact_id)
            .bind(
                tenant_lists
                    .iter()
                    .map(|(id, _, _, _)| *id)
                    .collect::<Vec<Uuid>>(),
            )
            .fetch_all(&s.db)
            .await?;
            for id in on {
                if !chosen.contains(&id) {
                    chosen.push(id);
                }
            }
        }
    } else {
        match body.list_ids.as_deref() {
            Some(raw) if !raw.is_empty() => {
                for item in raw {
                    let id = Uuid::parse_str(item.trim()).map_err(|_| {
                        AppError::Validation("one of the chosen newsletters is not an id".into())
                    })?;
                    if !tenant_lists.iter().any(|(lid, _, _, _)| *lid == id) {
                        return Err(AppError::Validation(
                            "one of the chosen newsletters is not a newsletter on this account"
                                .into(),
                        ));
                    }
                    if !chosen.contains(&id) {
                        chosen.push(id);
                    }
                }
            }
            Some(_) => {
                return Ok((
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "ok": false,
                        "unsubscribed": false,
                        "message": "Choose at least one newsletter to leave, or choose all emails."
                    })),
                )
                    .into_response());
            }
            None => chosen.push(m.list_id),
        }
    }

    let mut left: Vec<serde_json::Value> = Vec::new();

    for (list_id, city, tag_name, tok) in &tenant_lists {
        if !chosen.contains(list_id) {
            continue;
        }
        // The per-list opt-out: this list only. Never a tenant-wide row.
        record_list_opt_out(&s.db, m.tenant_id, *list_id, &email)
            .await
            .map_err(AppError::Database)?;
        left.push(json!({
            "list_id": list_id,
            "city": city,
            "subscribe_url": format!("{PUBLIC_BASE_URL}/s/subscribe/{tok}"),
        }));

        if let Some(contact_id) = contact {
            let removed = sqlx::query(
                "DELETE FROM list_members WHERE list_id = $1 AND contact_id = $2 AND tenant_id = $3",
            )
            .bind(list_id)
            .bind(contact_id)
            .bind(m.tenant_id)
            .execute(&s.db)
            .await?;

            if removed.rows_affected() > 0 {
                crate::automation::engine::fire_list_trigger(
                    &s.db,
                    m.tenant_id,
                    contact_id,
                    *list_id,
                    "ListRemoved",
                )
                .await;
            }
            clear_city_tag(&s.db, m.tenant_id, contact_id, tag_name)
                .await
                .map_err(AppError::Database)?;
        }
    }

    // The explicit ALL choice is the ONLY thing that writes the tenant-wide suppression.
    if all {
        crate::mail_compliance::suppress(
            &s.db,
            m.tenant_id,
            &email,
            "unsubscribed",
            "all",
            "newsletter_public_page",
        )
        .await
        .map_err(AppError::Database)?;
    }

    if let Some(contact_id) = contact {
        // Subscriber goes only when the contact is on no newsletter list anymore.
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

        if still_on_any == 0 {
            sqlx::query(
                "DELETE FROM tag_assignments ta
                  USING tags t
                  WHERE ta.tag_id = t.id
                    AND ta.tenant_id = $1
                    AND ta.entity_type = 'contact'
                    AND ta.entity_id = $2
                    AND lower(t.name) = 'subscriber'",
            )
            .bind(m.tenant_id)
            .bind(contact_id)
            .execute(&s.db)
            .await?;
        }
        crate::lists::evaluator::refresh_dynamic_lists(&s.db, m.tenant_id).await;
    }

    tracing::info!(
        tenant = %m.tenant_id, city = %m.city, all_emails = all, lists = left.len(),
        "public newsletter unsubscribe (per list)"
    );
    Ok((
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "unsubscribed": true,
            "all_emails_unsubscribed": all,
            "city": m.city,
            "left": left,
        })),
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

fn page_html(
    token: &str,
    city: &str,
    publication: &str,
    wording: &str,
    wording_version: &str,
) -> String {
    let html = r##"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>__PUB__ — Newsletter</title>
<style>
body{margin:0;font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;background:#f6f7f9;color:#111827}
.wrap{max-width:560px;margin:44px auto;padding:0 18px}
.card{background:#fff;border:1px solid #e5e7eb;border-radius:14px;padding:28px 26px;box-shadow:0 1px 3px rgba(0,0,0,.05)}
h1{font-size:22px;margin:0 0 6px}
h2{font-size:17px;margin:0 0 6px}
p.sub{color:#4b5563;margin:0 0 20px;font-size:15px;line-height:1.5}
label{display:block;font-weight:600;font-size:14px;margin:14px 0 5px}
input[type=email],input[type=text]{width:100%;box-sizing:border-box;padding:11px 12px;border:1px solid #cbd5e1;border-radius:9px;font-size:15px}
.hp{position:absolute;left:-9999px;width:1px;height:1px;overflow:hidden}
button{margin-top:16px;width:100%;padding:12px 16px;border:0;border-radius:9px;background:#f27f2f;color:#fff;font-weight:700;font-size:15px;cursor:pointer}
button.ghost{background:#fff;color:#374151;border:1px solid #cbd5e1}
button[disabled]{opacity:.6;cursor:default}
.msg{margin-top:14px;font-size:14px;min-height:20px}
.msg.ok{color:#047857} .msg.err{color:#b91c1c}
hr{border:0;border-top:1px solid #e5e7eb;margin:26px 0 18px}
.small{font-size:13px;color:#6b7280}
.row{display:flex;gap:10px;align-items:flex-start;font-weight:500;font-size:15px;padding:10px 12px;border:1px solid #e5e7eb;border-radius:10px;margin:8px 0;cursor:pointer}
.row input{margin-top:3px}
.row b{font-weight:700}
.allrow{display:flex;gap:10px;align-items:flex-start;font-weight:600;font-size:14px;padding:12px;border:1px solid #fca5a5;background:#fef2f2;border-radius:10px;margin:14px 0 0;cursor:pointer}
.allrow input{margin-top:2px}
</style></head><body><div class="wrap"><div class="card">
<h1>__PUB__</h1>
<p class="sub" id="consentLine" data-consent-version="__WVER__">__WORDING__</p>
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
<h2>Your newsletter subscriptions</h2>
<p class="sub">Enter your email to see which city newsletters you get. You can leave one list without affecting the others — or choose to stop all emails.</p>
<form id="lookupForm" novalidate>
  <label for="uemail">Email address</label>
  <input id="uemail" type="email" required autocomplete="email" placeholder="name@example.com">
  <div class="hp" aria-hidden="true"><label for="uhp">Website</label>
    <input id="uhp" type="text" tabindex="-1" autocomplete="off"></div>
  <button id="lookupBtn" type="submit" class="ghost">Show my subscriptions</button>
  <div id="lmsg" class="msg" role="status"></div>
</form>
<div id="prefs" hidden>
  <hr>
  <p class="small" id="prefsLead"></p>
  <form id="prefForm" novalidate>
    <div id="listBox"></div>
    <label class="allrow" for="allBox"><input type="checkbox" id="allBox">
      <span>Unsubscribe from <b>all</b> emails from __PUB__<br><span class="small">Every newsletter and notice — the address is blocked from subscribing again until the publication re-adds it.</span></span></label>
    <button id="prefBtn" type="submit">Apply my changes</button>
    <div id="pmsg" class="msg" role="status"></div>
  </form>
</div>
</div></div>
<script>
(function(){
  var token = "__TOKEN__";
  var base = "/api/public/newsletter/" + encodeURIComponent(token);
  function post(path, payload){
    return fetch(base + path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload)
    }).then(function(r){ return r.json().catch(function(){ return {}; }).then(function(j){ return {status:r.status, body:j}; }); });
  }
  function esc(s){ var d = document.createElement("div"); d.textContent = (s == null ? "" : String(s)); return d.innerHTML; }

  var sf = document.getElementById("subForm");
  sf.addEventListener("submit", function(e){
    e.preventDefault();
    var btn = document.getElementById("subBtn"), msg = document.getElementById("msg");
    msg.className = "msg"; msg.textContent = "";
    var payload = {
      email: document.getElementById("email").value,
      name: document.getElementById("name").value,
      website: document.getElementById("website").value
    };
    btn.disabled = true; btn.textContent = "Subscribing...";
    post("/subscribe", payload).then(function(res){
      btn.disabled = false; btn.textContent = "Subscribe";
      if (res.status === 200 && res.body && res.body.subscribed) {
        msg.className = "msg ok"; msg.textContent = "You are subscribed. Thank you!";
        sf.reset();
      } else {
        msg.className = "msg err";
        msg.textContent = (res.body && res.body.message) || "Could not subscribe. Please try again.";
      }
    }).catch(function(){
      btn.disabled = false; btn.textContent = "Subscribe";
      msg.className = "msg err"; msg.textContent = "Could not subscribe. Please try again.";
    });
  });

  var lf = document.getElementById("lookupForm");
  var prefs = document.getElementById("prefs"), listBox = document.getElementById("listBox");
  var allBox = document.getElementById("allBox"), prefForm = document.getElementById("prefForm");
  var pmsg = document.getElementById("pmsg"), prefBtn = document.getElementById("prefBtn");
  var lead = document.getElementById("prefsLead");
  var current = null;

  lf.addEventListener("submit", function(e){
    e.preventDefault();
    var btn = document.getElementById("lookupBtn"), msg = document.getElementById("lmsg");
    msg.className = "msg"; msg.textContent = "";
    btn.disabled = true; btn.textContent = "Looking up...";
    post("/subscriptions", { email: document.getElementById("uemail").value, website: document.getElementById("uhp").value }).then(function(res){
      btn.disabled = false; btn.textContent = "Show my subscriptions";
      if (!(res.status === 200 && res.body && res.body.ok)) {
        msg.className = "msg err";
        msg.textContent = (res.body && res.body.message) || "Could not look up this email. Please try again.";
        return;
      }
      current = res.body;
      renderPrefs();
    }).catch(function(){
      btn.disabled = false; btn.textContent = "Show my subscriptions";
      msg.className = "msg err"; msg.textContent = "Could not look up this email. Please try again.";
    });
  });

  function renderPrefs(){
    var b = current;
    listBox.innerHTML = "";
    pmsg.className = "msg"; pmsg.textContent = "";
    var subs = (b.lists || []).filter(function(l){ return l.subscribed; });
    var gone = (b.lists || []).filter(function(l){ return !l.subscribed && l.opted_out; });
    if (b.all_emails_unsubscribed) {
      lead.textContent = "This email address is unsubscribed from all emails from " + b.publication + ". Contact the publication if you want to be added again.";
    } else if (!subs.length) {
      lead.textContent = "This email address is not subscribed to any city newsletter yet.";
    } else {
      lead.textContent = "Tick the newsletters you want to keep getting. Untick any you want to leave — your other newsletters are not affected.";
    }
    var html = "";
    subs.forEach(function(l){
      html += '<label class="row"><input type="checkbox" class="keep" value="' + esc(l.list_id) + '" checked> <span><b>' + esc(l.city) + ' Newsletter</b><br><span class="small">' + esc(l.publication) + '</span></span></label>';
    });
    if (gone.length) {
      html += '<p class="small">You have left these newsletters:</p>';
      gone.forEach(function(l){
        html += '<p class="small">' + esc(l.city) + ' Newsletter — <a href="' + esc(l.subscribe_url) + '">Subscribe again</a></p>';
      });
    }
    listBox.innerHTML = html;
    allBox.checked = false;
    allBox.disabled = !!b.all_emails_unsubscribed;
    prefBtn.disabled = false;
    prefBtn.textContent = "Apply my changes";
    prefForm.hidden = false;
    prefs.hidden = false;
  }

  allBox.addEventListener("change", function(){
    var boxes = listBox.querySelectorAll("input.keep");
    for (var i = 0; i < boxes.length; i++) { boxes[i].disabled = allBox.checked; }
    prefBtn.textContent = allBox.checked ? "Unsubscribe from all emails" : "Apply my changes";
  });

  prefForm.addEventListener("submit", function(e){
    e.preventDefault();
    pmsg.className = "msg"; pmsg.textContent = "";
    var email = document.getElementById("uemail").value;
    var payload = { email: email, website: "", all: false, list_ids: [] };
    if (allBox.checked) {
      payload.all = true;
    } else {
      var boxes = listBox.querySelectorAll("input.keep");
      var leaving = [];
      for (var i = 0; i < boxes.length; i++) { if (!boxes[i].checked) { leaving.push(boxes[i].value); } }
      if (!leaving.length) {
        pmsg.className = "msg err";
        pmsg.textContent = "Nothing was ticked to remove — untick the newsletter you want to leave, or tick All emails.";
        return;
      }
      payload.list_ids = leaving;
    }
    prefBtn.disabled = true;
    post("/unsubscribe", payload).then(function(res){
      prefBtn.disabled = false;
      if (res.status === 200 && res.body && res.body.unsubscribed) {
        pmsg.className = "msg ok";
        var left = res.body.left || [];
        if (res.body.all_emails_unsubscribed) {
          pmsg.textContent = "You have been unsubscribed from all emails from this publication.";
          allBox.checked = false;
          allBox.disabled = true;
        } else {
          pmsg.textContent = "You have left: " + left.map(function(x){ return x.city + " Newsletter"; }).join(", ") + ". Your other newsletters are not affected.";
        }
        var html = "";
        left.forEach(function(x){
          if (x.subscribe_url) {
            html += '<p class="small">' + esc(x.city) + ' Newsletter — <a href="' + esc(x.subscribe_url) + '">Subscribe again</a></p>';
          }
        });
        listBox.innerHTML = html;
        prefBtn.textContent = "Apply my changes";
      } else {
        pmsg.className = "msg err";
        pmsg.textContent = (res.body && res.body.message) || "Could not unsubscribe. Please try again.";
      }
    }).catch(function(){
      prefBtn.disabled = false;
      pmsg.className = "msg err"; pmsg.textContent = "Could not unsubscribe. Please try again.";
    });
  });
})();
</script></body></html>"##;
    // The consent sentence is the account's own wording (migrations/396) — the same row the
    // granted event records, so what is shown and what is on record can never differ.
    html.replace("__TOKEN__", &esc(token))
        .replace("__CITY__", &esc(city))
        .replace("__PUB__", &esc(publication))
        .replace("__WVER__", &esc(wording_version))
        .replace("__WORDING__", &esc(wording))
}

/// GET /s/subscribe/:token — the hosted subscribe page (root-level, outside the /api boundary).
pub async fn page(State(s): State<AppState>, Path(token): Path<String>) -> Response {
    match mapping_by_token(&s, &token).await {
        Ok(Some(m)) => {
            let wording = match crate::consent_capture::wording_for(
                &s.db,
                m.tenant_id,
                "newsletter",
            )
            .await
            {
                Ok(w) => w,
                Err(e) => {
                    tracing::warn!(error = %e, "newsletter page: the consent wording could not be read; showing the starting sentence");
                    crate::consent_capture::Wording {
                        purpose: "newsletter".to_string(),
                        text: crate::consent_capture::default_wording("newsletter").to_string(),
                        version: crate::consent_capture::DEFAULT_VERSION.to_string(),
                        is_default: true,
                        updated_at: None,
                    }
                }
            };
            Html(page_html(
                &token,
                &m.city,
                &m.publication,
                &wording.text,
                &wording.version,
            ))
            .into_response()
        }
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
        .route("/:token/subscriptions", post(subscriptions))
        .route("/:token/unsubscribe", post(unsubscribe))
}
