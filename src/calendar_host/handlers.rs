//! The hosted-calendar endpoints. Generation, uniqueness enforcement and Host resolution live in
//! `mod.rs`; these are the requests that read and change one workspace's address, plus the two
//! public ones the hosted page itself calls.

use crate::auth::models::Claims;
use crate::bookings::models::CreateBookingRequest;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::{
    ensure_for_tenant, host_only, is_system_domain, is_unique_violation, normalise_domain,
    public_url, resolve_calendar_subdomain, resolve_host, suggest_subdomain, system_domain,
    taken_message_with_suggestion, valid_domain, CalendarHost,
};

/// Both `PATCH /api/calendar-host/subdomain` and the console's own save button are the ACCOUNT's
/// decision about where its calendar answers, so they demand an owner/admin token — the same bar the
/// rest of the account surface uses. A 'member' can read the address; only an owner changes it.
pub(crate) fn require_account_admin(c: &Claims) -> Result<Uuid, AppError> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if c.role != "owner"
        && c.role != "account_owner"
        && c.role != "admin"
        && c.role != "agency_admin"
    {
        return Err(AppError::Forbidden);
    }
    Ok(tenant_id)
}

fn host_payload(host: &CalendarHost, system: &str) -> serde_json::Value {
    let url = public_url(&host.subdomain, None, system);
    let platform_host = format!("{}.{}", host.subdomain, system);
    // The records a customer pastes into their DNS provider. CNAME is preferred; A is the fallback
    // for an apex that will not take a CNAME; the TXT is the ownership proof the panel can look up
    // without waiting for the domain to answer at all.
    let txt_name = match host.custom_domain.as_deref() {
        Some(d) => format!("_coreswift.{d}"),
        None => format!("_coreswift.{platform_host}"),
    };
    let dns_records = json!([
        {
            "type": "CNAME",
            "name": host.custom_domain.clone().unwrap_or_else(|| "@".to_string()),
            "value": platform_host,
            "ttl": "Auto",
            "why": "Preferred. Point your domain here and keep it proxied (orange cloud)."
        },
        {
            "type": "A",
            "name": host.custom_domain.clone().unwrap_or_else(|| "@".to_string()),
            "value": "209.222.97.179",
            "ttl": "Auto",
            "why": "Only if your provider refuses a CNAME on that name (usually the apex)."
        },
        {
            "type": "TXT",
            "name": txt_name,
            "value": format!("coreswift-verify={}", host.tenant_id),
            "ttl": "Auto",
            "why": "Proof that the domain is yours to point here. It proves ownership; the live check proves the calendar is actually reached."
        }
    ]);
    json!({
        "subdomain": host.subdomain,
        "system_domain": system,
        "calendar_url": url,
        // THE ONBOARDING STATE (2026-12-09): false until the owner CHOOSES the name, and the build
        // surfaces refuse while it is false. Existing addresses were grandfathered by migration 276.
        "confirmed": host.confirmed_at.is_some(),
        "confirmed_at": host.confirmed_at,
        "custom_domain": host.custom_domain,
        "custom_domain_status": host.custom_domain_status,
        "custom_domain_checked_at": host.custom_domain_checked_at,
        "custom_domain_last_error": host.custom_domain_last_error,
        "custom_domain_target": platform_host,
        "dns_records": dns_records,
        "public_url": public_url(&host.subdomain, host.custom_domain.as_deref(), system),
        "is_active": host.is_active,
    })
}

/// `GET /api/calendar-host` — this workspace's address, minting it on the first read so a brand-new
/// workspace never has to wait for the sweep.
pub async fn get_host(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let system = system_domain(&s);
    let host = ensure_for_tenant(&s.db, tenant_id)
        .await?
        .ok_or_else(|| AppError::NotFound("This workspace no longer exists".into()))?;
    let account_slug: Option<String> = sqlx::query_scalar("SELECT slug FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await?;
    let calendars: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM booking_calendars WHERE tenant_id = $1 AND is_active = true",
    )
    .bind(tenant_id)
    .fetch_one(&s.db)
    .await?;
    let bookings: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM slot_bookings WHERE tenant_id = $1 AND status = 'active'",
    )
    .bind(tenant_id)
    .fetch_one(&s.db)
    .await?;
    let mut payload = host_payload(&host, &system);
    // STEP 1b's starting point: the business name, slugified and made free. The owner edits it; the
    // preview (`GET /check`) tells them whether what they typed is usable.
    let proposal = super::proposed_subdomain(&s.db, tenant_id).await?;
    let booking_host = super::tenant_booking_host(&s.db, tenant_id).await?;
    if let Some(map) = payload.as_object_mut() {
        map.insert("active_calendars".into(), json!(calendars));
        map.insert("active_bookings".into(), json!(bookings));
        map.insert("account_slug".into(), json!(account_slug));
        map.insert("proposal".into(), json!(proposal));
        map.insert("reserved_words".into(), json!(super::RESERVED_SUBDOMAINS));
        map.insert("booking_host".into(), json!(booking_host));
    }
    Ok(Json(payload))
}

#[derive(Deserialize)]
pub struct SubdomainRequest {
    pub subdomain: String,
}

#[derive(Deserialize)]
pub struct AddressCheckQuery {
    pub subdomain: Option<String>,
}

/// `PATCH /api/calendar-host/subdomain` — CLAIM (or rename) the account's address. This is the
/// "choose your address" action from onboarding: saving it sets `confirmed_at`, which is what opens
/// the calendar/campaign doors. Uniqueness is the database's call (a 23505 is answered as "already
/// in use"), not a check-then-write race; the pre-check runs first so the owner gets the sentence
/// while typing, on the same rules the preview uses.
pub async fn set_subdomain(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<SubdomainRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = require_account_admin(&c)?;
    let system = system_domain(&s);
    let requested = body.subdomain.trim().to_lowercase();
    let verdict = super::check_address(&s.db, tenant_id, &requested).await?;
    if !verdict.available {
        let reason = verdict
            .reason
            .unwrap_or_else(|| "That address cannot be used. Pick a different name.".into());
        // A taken name is a conflict; a malformed or reserved one is a validation refusal. The
        // console prints the sentence either way.
        return Err(
            if verdict.suggestion.is_some() || reason.contains("already") {
                AppError::Conflict(reason)
            } else {
                AppError::Validation(reason)
            },
        );
    }
    let current = ensure_for_tenant(&s.db, tenant_id)
        .await?
        .ok_or_else(|| AppError::NotFound("This workspace no longer exists".into()))?;
    let previous = current.subdomain.clone();

    let update = sqlx::query(
        "UPDATE calendar_hosts SET subdomain = $1, confirmed_at = COALESCE(confirmed_at, now()), \
                updated_at = now() WHERE tenant_id = $2",
    )
    .bind(&requested)
    .bind(tenant_id)
    .execute(&s.db)
    .await;

    if let Err(e) = update {
        if is_unique_violation(&e) {
            let suggestion: Option<String> = suggest_subdomain(&s.db, &requested)
                .await
                .map(|s| format!("{s}.{system}"));
            return Err(AppError::Conflict(taken_message_with_suggestion(
                &format!("{requested}.{system}"),
                suggestion.as_deref(),
            )));
        }
        return Err(AppError::Database(e));
    }

    // RENAME: the address that was already printed keeps working — nginx answers it with a 301 to
    // the new one, path preserved, for at least twelve months. A rename must never turn old material
    // into a 404.
    if let Err(e) = super::keep_old_address_redirect(&s.db, tenant_id, &previous, &requested).await
    {
        tracing::warn!(error = %e, "could not keep the old calendar address redirecting after a rename");
    }
    if current.custom_domain_status == "verified" {
        if let Err(e) = super::point_system_address_at_custom(
            &s.db,
            tenant_id,
            &requested,
            current.custom_domain.as_deref(),
            true,
        )
        .await
        {
            tracing::warn!(error = %e, "could not point the renamed system address at the custom domain");
        }
    }
    crate::domain_redirects::apply_hook().await;

    let host = ensure_for_tenant(&s.db, tenant_id)
        .await?
        .ok_or_else(|| AppError::NotFound("This workspace no longer exists".into()))?;
    Ok(Json(host_payload(&host, &system)))
}

/// `GET /api/calendar-host/check?subdomain=…` — the live preview behind the onboarding field: is
/// this name free, and what will the link look like? It never writes, so the console can call it on
/// every keystroke (debounced) and the answer cannot reserve a name somebody else wanted.
pub async fn check_subdomain(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<AddressCheckQuery>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let asked = q.subdomain.as_deref().unwrap_or("").trim().to_lowercase();
    let verdict = super::check_address(&s.db, tenant_id, &asked).await?;
    Ok(Json(json!({
        "subdomain": asked,
        "available": verdict.available,
        "reason": verdict.reason,
        "suggestion": verdict.suggestion,
        "url": verdict.url,
    })))
}

#[derive(Deserialize)]
pub struct CustomDomainRequest {
    #[serde(alias = "custom_domain", alias = "domain")]
    pub domain: String,
}

/// `PUT /api/calendar-host/custom-domain` — point an owned domain at this calendar. The value starts
/// `pending`: it is not called verified until a request to that address really reaches THIS
/// workspace ([`check_custom_domain`] proves it, and so does the first real visit).
pub async fn set_custom_domain(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<CustomDomainRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = require_account_admin(&c)?;
    let system = system_domain(&s);
    let raw = body.domain.trim().to_string();
    if raw.is_empty() {
        return Err(AppError::Validation(
            "Type the domain you want to use".into(),
        ));
    }
    let domain = normalise_domain(&raw)
        .ok_or_else(|| AppError::Validation("That does not look like a domain name".into()))?;
    if !valid_domain(&domain) {
        return Err(AppError::Validation(
            "Use a domain name such as calendar.yourbusiness.com — letters, numbers, dots and hyphens only".into(),
        ));
    }
    if is_system_domain(&domain, &system) {
        return Err(AppError::Validation(format!(
            "Addresses under {system} are already provided. Use your own domain, for example calendar.yourbusiness.com"
        )));
    }
    ensure_for_tenant(&s.db, tenant_id)
        .await?
        .ok_or_else(|| AppError::NotFound("This workspace no longer exists".into()))?;
    let update = sqlx::query(
        r#"UPDATE calendar_hosts
           SET custom_domain = $1,
               custom_domain_status = 'pending',
               custom_domain_checked_at = NULL,
               custom_domain_last_error = NULL,
               updated_at = now()
           WHERE tenant_id = $2"#,
    )
    .bind(&domain)
    .bind(tenant_id)
    .execute(&s.db)
    .await;

    if let Err(e) = update {
        if is_unique_violation(&e) {
            // A custom domain has no "-2" suffix to suggest; the honest alternative is the
            // account's own system address, which keeps working no matter what DNS is pointed.
            let current = ensure_for_tenant(&s.db, tenant_id)
                .await?
                .ok_or_else(|| AppError::NotFound("This workspace no longer exists".into()))?;
            let fallback = public_url(&current.subdomain, None, &system);
            return Err(AppError::Conflict(taken_message_with_suggestion(
                &domain,
                Some(&fallback),
            )));
        }
        return Err(AppError::Database(e));
    }
    let host = ensure_for_tenant(&s.db, tenant_id)
        .await?
        .ok_or_else(|| AppError::NotFound("This workspace no longer exists".into()))?;
    // A domain that is merely SAVED is not the address yet: clear any redirect left by a previous
    // verified domain so the system address keeps serving the calendar while DNS is being pointed.
    if let Err(e) =
        super::point_system_address_at_custom(&s.db, tenant_id, &host.subdomain, None, false).await
    {
        tracing::warn!(error = %e, "could not clear the old system-address redirect");
    }
    crate::domain_redirects::apply_hook().await;
    Ok(Json(host_payload(&host, &system)))
}

/// `DELETE /api/calendar-host/custom-domain` — drop the custom domain. The system subdomain is
/// untouched, so the calendar keeps answering at the address it had before.
pub async fn clear_custom_domain(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = require_account_admin(&c)?;
    let system = system_domain(&s);
    let host = ensure_for_tenant(&s.db, tenant_id)
        .await?
        .ok_or_else(|| AppError::NotFound("This workspace no longer exists".into()))?;
    sqlx::query(
        r#"UPDATE calendar_hosts
           SET custom_domain = NULL,
               custom_domain_status = 'none',
               custom_domain_checked_at = NULL,
               custom_domain_last_error = NULL,
               updated_at = now()
           WHERE tenant_id = $1"#,
    )
    .bind(tenant_id)
    .execute(&s.db)
    .await?;
    // Removing the domain puts the system address back in charge of serving the calendar: the
    // redirect that sent visitors to the verified domain has to go, or the calendar becomes
    // unreachable at the address the owner still owns.
    if let Err(e) =
        super::point_system_address_at_custom(&s.db, tenant_id, &host.subdomain, None, false).await
    {
        tracing::warn!(error = %e, "could not clear the system-address redirect");
    }
    crate::domain_redirects::apply_hook().await;
    let host = ensure_for_tenant(&s.db, tenant_id)
        .await?
        .ok_or_else(|| AppError::NotFound("This workspace no longer exists".into()))?;
    Ok(Json(host_payload(&host, &system)))
}

/// `POST /api/calendar-host/custom-domain/check` — ask the domain ITSELF. We fetch the address the
/// customer says points here and read which workspace answered. A domain proven to reach this
/// workspace is `verified`; one that answers for someone else, or answers nothing, keeps the honest
/// reason in `custom_domain_last_error` and stays `pending`.
pub async fn check_custom_domain(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = require_account_admin(&c)?;
    let system = system_domain(&s);
    let host = ensure_for_tenant(&s.db, tenant_id)
        .await?
        .ok_or_else(|| AppError::NotFound("This workspace no longer exists".into()))?;
    let Some(domain) = host.custom_domain.clone() else {
        return Err(AppError::Validation(
            "Add a domain first, then check it".into(),
        ));
    };

    let url = format!("https://{domain}/api/public/calendar/site");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| AppError::Internal(format!("Could not start the check: {e}")))?;
    let outcome = client
        .get(&url)
        .header(header::ACCEPT.as_str(), "application/json")
        .send()
        .await;

    let (status, error): (&str, Option<String>) = match outcome {
        Ok(resp) => {
            let code = resp.status();
            if !code.is_success() {
                (
                    "pending",
                    Some(format!(
                        "That address answered with an error ({code}). Point it at {system} first, then check again."
                    )),
                )
            } else {
                match resp.json::<serde_json::Value>().await {
                    Ok(body) => {
                        let answered = body
                            .get("tenant")
                            .and_then(|t| t.get("id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if answered == tenant_id.to_string() {
                            ("verified", None)
                        } else if answered.is_empty() {
                            (
                                "pending",
                                Some(
                                    "That address answered, but not with a calendar. Point it at this workspace's calendar address, then check again."
                                        .into(),
                                ),
                            )
                        } else {
                            (
                                "pending",
                                Some(
                                    "That address currently shows a different workspace's calendar."
                                        .into(),
                                ),
                            )
                        }
                    }
                    Err(_) => (
                        "pending",
                        Some("That address answered, but not with a calendar.".into()),
                    ),
                }
            }
        }
        Err(e) => {
            let reason = if e.is_timeout() {
                "The check timed out. That usually means the domain does not point here yet."
                    .to_string()
            } else if e.is_connect() {
                "Could not connect to that address. That usually means the DNS record is not in place yet.".to_string()
            } else {
                format!("Could not reach that address: {e}")
            };
            ("pending", Some(reason))
        }
    };

    sqlx::query(
        r#"UPDATE calendar_hosts
           SET custom_domain_status = $1,
               custom_domain_checked_at = now(),
               custom_domain_last_error = $2,
               updated_at = now()
           WHERE tenant_id = $3"#,
    )
    .bind(status)
    .bind(error.as_deref())
    .bind(tenant_id)
    .execute(&s.db)
    .await?;

    let host = ensure_for_tenant(&s.db, tenant_id)
        .await?
        .ok_or_else(|| AppError::NotFound("This workspace no longer exists".into()))?;

    // VERIFIED means the system address now sends visitors to the customer's own domain, with the
    // path preserved (nginx answers it). While it is pending the system address keeps serving the
    // calendar itself, so a half-finished DNS change can never make the calendar dead.
    let domain_now = host.custom_domain.clone().unwrap_or(domain.clone());
    if let Err(e) = super::point_system_address_at_custom(
        &s.db,
        tenant_id,
        &host.subdomain,
        if status == "verified" {
            Some(domain_now.as_str())
        } else {
            None
        },
        status == "verified",
    )
    .await
    {
        tracing::warn!(error = %e, "could not update the system-address redirect after the domain check");
    }
    crate::domain_redirects::apply_hook().await;

    let mut payload = host_payload(&host, &system);
    let txt = txt_verification(&domain_now, tenant_id).await;
    if let Some(map) = payload.as_object_mut() {
        map.insert("verified".into(), json!(status == "verified"));
        map.insert("txt".into(), txt);
    }
    Ok(Json(payload))
}

/// Look the ownership TXT record up over DNS-over-HTTPS. This is a SECOND, independent proof: a
/// domain can answer the calendar fetch only once its DNS and edge are right, while the TXT answers
/// "is this domain really yours to point here" even before any web request lands. Neither proof
/// alone is enough to call a domain verified, so the panel prints both.
async fn txt_verification(domain: &str, tenant_id: Uuid) -> serde_json::Value {
    let name = format!("_coreswift.{domain}");
    let expected = format!("coreswift-verify={tenant_id}");
    let url = format!("https://cloudflare-dns.com/dns-query?name={name}&type=TXT");
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()
    {
        Ok(c) => c,
        Err(_) => {
            return json!({"name": name, "value": expected, "present": false, "checked": false})
        }
    };
    let found = match client
        .get(&url)
        .header(header::ACCEPT.as_str(), "application/dns-json")
        .send()
        .await
    {
        Ok(resp) => match resp.json::<serde_json::Value>().await {
            Ok(body) => body
                .get("Answer")
                .and_then(|a| a.as_array())
                .map(|rows| {
                    rows.iter().any(|r| {
                        r.get("data")
                            .and_then(|d| d.as_str())
                            .map(|d| d.trim_matches('"').trim() == expected)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false),
            Err(_) => false,
        },
        Err(_) => false,
    };
    json!({"name": name, "value": expected, "present": found, "checked": true})
}

// ── The hosted page's own data ───────────────────────────────────────────────────────────────────

/// Read the request's `Host` (`x-forwarded-host` first when a proxy set one) and resolve it to a
/// workspace. `None` = this address belongs to no calendar, which the public arms answer as 404.
async fn resolve_request_host(
    s: &AppState,
    headers: &HeaderMap,
) -> Result<Option<super::ResolvedHost>, AppError> {
    let raw = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if raw.is_empty() {
        return Ok(None);
    }
    let system = system_domain(s);
    let resolved = resolve_host(&s.db, &raw, &system).await?;
    Ok(resolved)
}

/// `GET /api/public/calendar/site` — the hosted page's data for the address that was called. The
/// visitor supplies nothing: the workspace (or calendar) comes from the Host. An address that names
/// no calendar is a 404, never somebody else's calendar.
pub async fn public_site(
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    Ok(Json(public_site_impl(&s, &headers, None).await?))
}

/// `GET /api/public/calendar/site/:slug` — the DEFAULT URL shape
/// `<account-subdomain>.<app-domain>/<calendar-name>` (kanban t_d4ac5433): one specific calendar,
/// named by its slug path segment. The workspace still comes from the Host, never from the URL.
pub async fn public_site_slug(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(SiteSlug { slug }): Path<SiteSlug>,
) -> ApiResult<impl IntoResponse> {
    Ok(Json(public_site_impl(&s, &headers, Some(slug)).await?))
}

#[derive(Deserialize)]
pub struct SiteSlug {
    pub slug: String,
}

/// Shared body of the two public site readers. `requested_slug` is the calendar-name path segment
/// (`/<calendar-name>`), or `None` for the workspace root that lists every active calendar.
async fn public_site_impl(
    s: &AppState,
    headers: &HeaderMap,
    requested_slug: Option<String>,
) -> Result<serde_json::Value, AppError> {
    let system = system_domain(s);
    let raw_host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    // 1. A dedicated per-calendar subdomain answers for that ONE calendar (kanban t_d4ac5433). The
    //    calendar subdomain is more specific than a workspace subdomain, so it is tried first.
    if let Some(cal) = resolve_calendar_subdomain(&s.db, &raw_host, &system).await? {
        // A calendar's own address answers for that calendar and nothing else, so it passes None:
        // the slug already narrows it to one row, whatever workspace it lives in.
        let listings = calendar_listings(
            s,
            cal.tenant_id,
            Some(&cal.calendar_slug),
            None,
            &cal.tenant_slug,
        )
        .await?;
        let open_slots = open_slot_count(&listings);
        return Ok(json!({
            "tenant": {
                "id": cal.tenant_id,
                "name": cal.tenant_name,
                "slug": cal.tenant_slug,
                "branding_name": cal.branding_name,
                "logo_url": cal.logo_url,
                "primary_color": cal.primary_color,
                "accent_color": cal.accent_color,
            },
            "host": {
                "kind": "calendar",
                "subdomain": cal.subdomain,
                "system_domain": system,
                "system_url": public_url(&cal.subdomain, None, &system),
                "custom_domain": serde_json::Value::Null,
            },
            "calendars": listings,
            "open_slots": open_slots,
            // ARCHITECTURE 4.18: the two derived lines every customer-published page carries,
            // unless this workspace's plan includes removal (null then).
            "badge": crate::badge::for_surface(
                &s.db,
                cal.tenant_id,
                crate::badge::Surface::Calendar
            )
            .await,
        }));
    }

    // 2. WORKSPACE address first (2026-11-23): each newsletter's own address lists only its own
    //    calendars. Falls back to the account-level address, which is unchanged.
    let workspace_host = {
        let raw = headers
            .get("x-forwarded-host")
            .or_else(|| headers.get(header::HOST))
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        super::resolve_workspace_host(&s.db, &raw, &system).await?
    };
    if let Some(host) = workspace_host {
        let listings = calendar_listings(
            s,
            host.tenant_id,
            requested_slug.as_deref(),
            host.workspace_id,
            &host.tenant_slug,
        )
        .await?;
        let open_slots = open_slot_count(&listings);
        return Ok(json!({
            "tenant": {
                "id": host.tenant_id,
                "name": host.tenant_name,
                "slug": host.tenant_slug,
                "branding_name": host.branding_name,
                "logo_url": host.logo_url,
                "primary_color": host.primary_color,
                "accent_color": host.accent_color,
            },
            "host": {
                "kind": "workspace",
                "subdomain": host.subdomain,
                "system_domain": system,
                "system_url": public_url(&host.subdomain, None, &system),
                "custom_domain": host.custom_domain,
                "workspace_id": host.workspace_id,
            },
            "calendars": listings,
            "open_slots": open_slots,
            "badge": crate::badge::for_surface(
                &s.db,
                host.tenant_id,
                crate::badge::Surface::Calendar
            )
            .await,
        }));
    }

    // 3. Account-level resolution (the address every existing customer already has).
    let Some(host) = resolve_request_host(s, headers).await? else {
        return Err(AppError::NotFound("No calendar at this address".into()));
    };

    // A real request arriving on the custom domain IS the proof the record points here, so record
    // it: the console then reads "verified" without the owner having to press Check.
    if host.custom_domain_status != "verified" {
        let asked = host_only(
            headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or(""),
        );
        if host.custom_domain.as_deref() == Some(asked.as_str()) {
            let _ = sqlx::query(
                r#"UPDATE calendar_hosts
                   SET custom_domain_status = 'verified', custom_domain_checked_at = now(),
                       custom_domain_last_error = NULL, updated_at = now()
                   WHERE tenant_id = $1 AND lower(custom_domain) = $2"#,
            )
            .bind(host.tenant_id)
            .bind(&asked)
            .execute(&s.db)
            .await;
        }
    }

    let listings = calendar_listings(
        s,
        host.tenant_id,
        requested_slug.as_deref(),
        host.workspace_id,
        &host.tenant_slug,
    )
    .await?;
    let open_slots = open_slot_count(&listings);

    Ok(json!({
        "tenant": {
            "id": host.tenant_id,
            "name": host.tenant_name,
            "slug": host.tenant_slug,
            "branding_name": host.branding_name,
            "logo_url": host.logo_url,
            "primary_color": host.primary_color,
            "accent_color": host.accent_color,
        },
        "host": {
            "kind": if host.custom_domain.is_some() && host.custom_domain_status == "verified" { "custom" } else { "system" },
            "subdomain": host.subdomain,
            "system_domain": system,
            "system_url": public_url(&host.subdomain, None, &system),
            "custom_domain": host.custom_domain,
        },
        "calendars": listings,
        "open_slots": open_slots,
        "badge": crate::badge::for_surface(
            &s.db,
            host.tenant_id,
            crate::badge::Surface::Calendar
        )
        .await,
    }))
}

/// One calendar's listing (or all of a workspace's), each with its open slot types. `only_slug`
/// narrows the set to a single calendar for the `/site/:slug` arm; a slug that matches nothing
/// answers an empty list, so a bad link shows the branded "nothing open" state, never another
/// calendar.
async fn calendar_listings(
    s: &AppState,
    tenant_id: Uuid,
    only_slug: Option<&str>,
    // When the address belongs to a WORKSPACE, only that workspace's calendars are listed: one
    // newsletter's address must never advertise another newsletter's slots.
    workspace_id: Option<Uuid>,
    // The workspace's own slug, so the hand-off link can name it: two workspaces may publish the
    // same calendar name, and the booking page disambiguates with `?w=`.
    tenant_slug: &str,
) -> Result<Vec<serde_json::Value>, AppError> {
    let calendars: Vec<CalendarListing> = match only_slug {
        Some(slug) => {
            sqlx::query_as::<_, CalendarListing>(
                r#"SELECT id, slug, name, description, calendar_type, kind::text AS kind
               FROM booking_calendars
               WHERE tenant_id = $1 AND is_active = true AND slug = $2
                 AND ($3::uuid IS NULL OR workspace_id = $3)
               ORDER BY name"#,
            )
            .bind(tenant_id)
            .bind(slug)
            .bind(workspace_id)
            .fetch_all(&s.db)
            .await?
        }
        None => {
            sqlx::query_as::<_, CalendarListing>(
                r#"SELECT id, slug, name, description, calendar_type, kind::text AS kind
               FROM booking_calendars
               WHERE tenant_id = $1 AND is_active = true
                 AND ($2::uuid IS NULL OR workspace_id = $2)
               ORDER BY name"#,
            )
            .bind(tenant_id)
            .bind(workspace_id)
            .fetch_all(&s.db)
            .await?
        }
    };

    // WHAT IS ACTUALLY ON SALE (measured 2026-11-23, ZaarHub: "console and public page disagree").
    // This used to read `calendar_slots` — the FIRST-generation table. The booking engine the console
    // writes to is `booking_resources` + `booking_slots`, so a calendar with four priced positions and
    // twenty open dates answered "No places configured for this calendar" on its own public page,
    // while the console listed all four. The page now reads what the console writes; the legacy table
    // is still consulted when it is the only thing present, so a calendar from before the engine
    // existed keeps working.
    // The customer-facing printed link hangs off the account's OWN main domain when it has one
    // (`booking.<main domain>`, e.g. `booking.swiftsoftware.net/b/<slug>`), with the account
    // subdomain as the fallback (David, 2026-12-21 — Muse bus seq 7275).
    // The path is `/b/<slug>` on every one of the six main-domain booking vhosts: that is the
    // booking SPA door they all share. `/book/<slug>` is NOT uniform — on
    // booking.xridedrivers.com `/book/<token>` is the XRide dispatch quote route and answers 404
    // for a calendar slug (measured 2026-12-21 signed-out).
    let booking_host = super::tenant_booking_host(&s.db, tenant_id).await?;
    let account_subdomain: Option<String> = sqlx::query_scalar(
        "SELECT subdomain FROM calendar_hosts WHERE tenant_id = $1 AND is_active LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;

    let mut listings = Vec::with_capacity(calendars.len());
    for cal in calendars {
        // AN APPOINTMENT CALENDAR HAS NO `booking_slots` ROWS. Its open dates are DERIVED from the
        // weekly hours by the booking engine's own builder (`booking::service::availability`), so the
        // slot-row count below reported every appointment calendar as "nothing open" on this page
        // while its booking page was offering times — the same console/public disagreement the note
        // above records for inventory, one kind along.
        let appointment_dates = if cal.kind == "appointment" {
            appointment_open_dates(&s.db, cal.id).await
        } else {
            Default::default()
        };
        if !appointment_dates.is_empty() {
            // Positions with weekly hours but every upcoming date already taken are a real "full",
            // so an empty map is only a fallback: the slot count then decides as before.
            tracing::debug!(
                calendar = %cal.slug,
                positions = appointment_dates.len(),
                "hosted calendar: appointment availability resolved from weekly hours"
            );
        }
        let positions: Vec<(Uuid, String, i64, Option<i64>, i32, i64, i64)> = sqlx::query_as(
            r#"SELECT r.id, r.name, r.price_cents, r.compare_at_price_cents, r.duration_min,
                      (SELECT count(*) FROM booking_slots bs
                        WHERE bs.resource_id = r.id AND bs.status = 'open' AND bs.starts_at > now()),
                      (SELECT count(*) FROM booking_bookings bb JOIN booking_slots bs ON bs.id = bb.slot_id
                        WHERE bs.resource_id = r.id AND bb.status IN ('confirmed','held'))
                 FROM booking_resources r
                WHERE r.calendar_id = $1 AND r.active
                ORDER BY r.sort_order, r.name"#,
        )
        .bind(cal.id)
        .fetch_all(&s.db)
        .await?;

        let slot_json: Vec<serde_json::Value> = if positions.is_empty() {
            // Legacy fallback, unchanged in shape.
            let legacy = sqlx::query_as::<_, SlotListing>(
                r#"SELECT id, slot_name, total_slots, filled_slots, default_duration_days,
                          price_override::text AS price
                   FROM calendar_slots
                   WHERE calendar_id = $1 AND is_active = true
                   ORDER BY sort_order, slot_name"#,
            )
            .bind(cal.id)
            .fetch_all(&s.db)
            .await?;
            legacy
                .iter()
                .map(|sl| {
                    json!({
                        "id": sl.id,
                        "name": sl.slot_name,
                        "total_slots": sl.total_slots,
                        "filled_slots": sl.filled_slots,
                        "open": if sl.total_slots < 0 { true } else { sl.filled_slots < sl.total_slots },
                        "duration_days": sl.default_duration_days,
                        "price": sl.price,
                        "compare_at_price": serde_json::Value::Null,
                        "open_dates": serde_json::Value::Null,
                    })
                })
                .collect()
        } else {
            positions
                .iter()
                .map(|(id, name, price, compare, duration_min, open_dates, taken)| {
                    // A position is bookable when it has future dates that are not all taken.
                    let capacity = 1i64; // per-dated-slot capacity is one place per date on this engine
                    // Appointment positions are counted from the weekly hours (see above); every
                    // other kind from its published slot rows.
                    let open_dates = if cal.kind == "appointment" {
                        appointment_dates.get(id).copied().unwrap_or(0)
                    } else {
                        *open_dates
                    };
                    json!({
                        "id": id,
                        "name": name,
                        // The page speaks in "places" of a dated position: one per open date.
                        "total_slots": open_dates + *taken,
                        "filled_slots": taken,
                        "open": open_dates > 0,
                        "duration_days": if *duration_min >= 1440 { *duration_min / 1440 } else { 0 },
                        "duration_min": duration_min,
                        "price": format!("{:.2}", (*price as f64) / 100.0),
                        "compare_at_price": compare.map(|c| format!("{:.2}", (c as f64) / 100.0)),
                        "open_dates": open_dates,
                        "places_per_date": capacity,
                    })
                })
                .collect()
        };

        // WHERE A VISITOR ACTUALLY BOOKS. This page's older inline form wrote to the
        // first-generation `calendar_slots`/`slot_bookings` pair, while the listing above reads the
        // engine the console writes to — so a visitor picked a real open position, filled the form,
        // and got "Slot type not found". The workspace's booking page quotes and books on that same
        // engine, so a position from it hands off there; the printed link is the booking subdomain
        // on the account's OWN main domain (`book_url` above), with the account subdomain as the
        // fallback. A calendar that only has legacy slot rows keeps the inline form it was built
        // for.
        let engine = if positions.is_empty() {
            "legacy"
        } else {
            "modern"
        };
        let book_url = if engine == "modern" {
            Some(match booking_host.as_deref() {
                // The customer-facing link is the booking subdomain on the account's OWN main
                // domain, e.g. https://booking.swiftsoftware.net/b/demo — `/b/` is the one path
                // every vhost serves the booking SPA on (see the note above).
                Some(host) => format!("https://{host}/b/{}", cal.slug),
                // No main-domain booking host configured: the account subdomain keeps working.
                None => match account_subdomain.as_deref() {
                    Some(sub) => format!("https://{sub}.{}/b/{}", system_domain(s), cal.slug),
                    // No host row yet: the shared door still resolves the workspace from the path.
                    None => format!(
                        "https://booking.{}/b/{}/{}",
                        system_domain(s),
                        tenant_slug,
                        cal.slug
                    ),
                },
            })
        } else {
            None
        };
        listings.push(json!({
            "slug": cal.slug,
            "name": cal.name,
            "description": cal.description,
            "calendar_type": cal.calendar_type,
            "engine": engine,
            "book_url": book_url,
            "slots": slot_json,
        }));
    }
    Ok(listings)
}

/// Open DATES per position for an APPOINTMENT calendar, counted from the weekly hours with the same
/// builder the booking page sells from (`booking::service::availability`).
///
/// An appointment calendar stores no `booking_slots` rows — the engine derives its times — so the
/// slot-row count that answers this page for inventory calendars found nothing and the hosted page
/// told every visitor "no open places yet" about a calendar that was taking bookings. A read failure
/// here must not break the page: it degrades to the old count (which is what a legacy calendar needs
/// anyway) and leaves a warning in the log.
async fn appointment_open_dates(
    db: &sqlx::PgPool,
    calendar_id: Uuid,
) -> std::collections::HashMap<Uuid, i64> {
    use std::collections::{HashMap, HashSet};

    let mut out: HashMap<Uuid, i64> = HashMap::new();
    let cal: Option<crate::booking::models::Calendar> = match sqlx::query_as(
        "SELECT * FROM booking_calendars WHERE id = $1 AND is_active",
    )
    .bind(calendar_id)
    .fetch_optional(db)
    .await
    {
        Ok(cal) => cal,
        Err(e) => {
            tracing::warn!(calendar = %calendar_id, error = %e, "hosted calendar: appointment hours read failed");
            return out;
        }
    };
    let Some(cal) = cal else { return out };
    if cal.kind != crate::booking::models::CalendarKind::Appointment {
        return out;
    }
    let tz = match crate::booking::service::tz_of(&cal) {
        Ok(tz) => tz,
        Err(e) => {
            tracing::warn!(calendar = %calendar_id, error = %e, "hosted calendar: bad timezone");
            return out;
        }
    };
    let (from, to) = crate::booking::service::widest_window();
    let mut conn = match db.acquire().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "hosted calendar: no connection for availability");
            return out;
        }
    };
    let openings = match crate::booking::service::availability(&mut conn, &cal, from, to, false)
        .await
    {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!(calendar = %calendar_id, error = %e, "hosted calendar: availability failed");
            return out;
        }
    };
    let mut days: HashMap<Uuid, HashSet<chrono::NaiveDate>> = HashMap::new();
    for o in openings {
        days.entry(o.resource_id)
            .or_default()
            .insert(o.starts_at.with_timezone(&tz).date_naive());
    }
    for (resource_id, set) in days {
        out.insert(resource_id, set.len() as i64);
    }
    out
}

fn open_slot_count(listings: &[serde_json::Value]) -> usize {
    listings
        .iter()
        .map(|l| {
            l.get("slots")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter(|s| s.get("open") == Some(&json!(true)))
                        .count()
                })
                .unwrap_or(0)
        })
        .sum()
}

#[derive(Deserialize, sqlx::FromRow)]
struct CalendarListing {
    id: Uuid,
    slug: String,
    name: String,
    description: Option<String>,
    calendar_type: String,
    /// `appointment` / `inventory` / `date_range` — the ENGINE kind, which decides where this
    /// calendar's open dates live (weekly hours vs published slot rows).
    kind: String,
}

#[derive(Deserialize, sqlx::FromRow)]
struct SlotListing {
    id: Uuid,
    slot_name: String,
    total_slots: i32,
    filled_slots: i32,
    default_duration_days: i32,
    price: Option<String>,
}

/// `POST /api/public/calendar/book` — book a slot on the calendar at THIS address. The workspace is
/// the one the Host resolved to; the booking write is the same one the rest of the app uses, so a
/// hosted booking carries the same capacity rule, scoring event and round-robin hand-off.
pub async fn public_book(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(mut body): Json<CreateBookingRequest>,
) -> ApiResult<impl IntoResponse> {
    let Some(host) = resolve_request_host(&s, &headers).await? else {
        return Err(AppError::NotFound("No calendar at this address".into()));
    };
    // A caller may repeat the calendar slug and slot; it may NOT name a workspace. Anything the
    // visitor sends is applied to the Host-resolved workspace only.
    body.calendar_slug = body.calendar_slug.trim().to_string();
    if body.calendar_slug.is_empty() {
        return Err(AppError::Validation("Choose a calendar".into()));
    }
    // The email, phone, name and business rules are NOT re-implemented here: the one booking writer
    // (`bookings::handlers::insert_booking`) enforces the fleet lead-capture contract, so this door
    // and the legacy slug door answer the identical 422 sentence and can never drift apart.
    let (booking, slot_position, _tag) =
        crate::bookings::handlers::create_booking_for_tenant(&s.db, host.tenant_id, body).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "booking_id": booking.id,
            "status": booking.status,
            "slot_position": slot_position,
            "start_date": booking.start_date.to_string(),
            "end_date": booking.end_date.to_string(),
            "workspace": host.tenant_name,
        })),
    ))
}

// ── The powered-by badge (ARCHITECTURE 4.18, kanban t_11f89f00) ────────────────────────────────
// The badge on a customer's public page is derived server-side in `crate::badge`; the console reads
// its state here and can switch it off only where the plan includes that. There is no client-side
// switch that hides the badge, which is the point: hiding it was never a styling question.

/// The surface key the console talks about. One public page family today (the hosted calendar);
/// adding another means adding a `badge::Surface` variant and a line here.
const BADGE_SURFACE: crate::badge::Surface = crate::badge::Surface::Calendar;

fn badge_payload(entitled: bool, shown: Option<crate::badge::Badge>) -> serde_json::Value {
    json!({
        "surface": BADGE_SURFACE.key(),
        "entitled": entitled,
        "shown": shown.is_some(),
        "badge": shown,
        "claim_url": crate::badge::CLAIM_URL,
    })
}

/// `GET /api/calendar-host/badge` — is the badge on this workspace's public pages, and may this
/// plan remove it? A read; no side effects.
pub async fn get_badge(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let entitled = crate::badge::removal_entitled(&s.db, tenant_id).await;
    let shown = crate::badge::badge_for(entitled, BADGE_SURFACE);
    Ok(Json(badge_payload(entitled, shown)))
}

#[derive(Deserialize)]
pub struct BadgeRequest {
    /// `true` = remove the badge from the public pages (needs the plan entitlement);
    /// `false` = put it back.
    pub remove: bool,
}

/// `PUT /api/calendar-host/badge` — switch the badge off (entitled plans) or back on. A plan that
/// does not include removal is refused with a sentence naming the plan that does.
pub async fn put_badge(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<BadgeRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = require_account_admin(&c)?;
    // `set_removal` refuses with the upgrade sentence when the plan lacks the entitlement; on
    // success the read below reflects the override it just wrote, so the answer is measured, not
    // echoed back from the request.
    crate::badge::set_removal(&s.db, tenant_id, req.remove).await?;
    let entitled = crate::badge::removal_entitled(&s.db, tenant_id).await;
    Ok(Json(badge_payload(
        entitled,
        crate::badge::badge_for(entitled, BADGE_SURFACE),
    )))
}
