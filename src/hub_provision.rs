//! A free CoreSwift account for an Agent Hub client (audit gap 7.20).
//!
//! `POST /api/external/provision-account` — called by the hub with a platform administrator's `csk_`
//! key when a client turns on booking mode and has no CoreSwift calendar. Makes a free Starter account
//! with one booking calendar on the client's business hours, and answers with that calendar and a key
//! that can only act inside that one account and cannot delete.
//!
//! ONCE PER BUSINESS. `external_ref` is the hub's own id for the client. Asking again answers with the
//! same account, the same calendar and the same key. An address that already signs in to a CoreSwift
//! account is refused: knowing someone's email must never be enough to be handed a key to their data.
//!
//! IT MAILS NOBODY. The owner's welcome email (their set-password link) has its own switch,
//! `hub_welcome_email_enabled`, OFF. Accounts made meanwhile get theirs later through
//! `POST /api/external/provision-account/welcome`. The starter follow-ups a normal signup arrives with
//! are switched off here too, because the owner of this account has never seen them.

use axum::{extract::State, http::HeaderMap, http::StatusCode, response::IntoResponse, Json};
use chrono::NaiveTime;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::booking::models::{CalendarKind, NewCalendar, NewResource};
use crate::errors::{ApiResult, AppError};
use crate::security::free_text::single_line;
use crate::AppState;

const WELCOME_KEY: &str = "hub_welcome_email_enabled";

#[derive(Debug, Deserialize)]
pub struct Provision {
    /// The hub's id for the business.
    pub external_ref: String,
    pub business_name: String,
    pub owner_email: String,
    #[serde(default)]
    pub owner_name: Option<String>,
    pub timezone: String,
    /// "mon".."sun" -> [["09:00","17:00"], ...]. Empty = Monday to Friday, 9 to 5.
    #[serde(default)]
    pub weekly: BTreeMap<String, Vec<[String; 2]>>,
    #[serde(default)]
    pub slot_minutes: Option<i32>,
    #[serde(default)]
    pub buffer_minutes: Option<i32>,
    #[serde(default)]
    pub min_notice_hours: Option<i32>,
    #[serde(default)]
    pub calendar_name: Option<String>,
}

/// Business hours as calendar rules (0 = Monday).
pub fn rules(
    weekly: &BTreeMap<String, Vec<[String; 2]>>,
) -> Result<Vec<(i16, NaiveTime, NaiveTime)>, AppError> {
    let mut out = vec![];
    if weekly.values().all(|v| v.is_empty()) {
        let t = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap_or_default();
        return Ok((0..5).map(|d| (d, t(9), t(17))).collect());
    }
    for (day, ranges) in weekly {
        let d = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
            .iter()
            .position(|x| x == day)
            .ok_or_else(|| {
                AppError::Validation(format!(
                    "\"{day}\" is not a day. Use mon, tue, wed, thu, fri, sat or sun."
                ))
            })?;
        for [a, b] in ranges {
            let read = |s: &str| {
                NaiveTime::parse_from_str(if s == "24:00" { "23:59" } else { s }, "%H:%M")
            };
            match (read(a), read(b)) {
                (Ok(a), Ok(b)) if a < b => out.push((d as i16, a, b)),
                _ => {
                    return Err(AppError::Validation(format!(
                        "{day} has hours that don't make sense: {a} to {b}."
                    )))
                }
            }
        }
    }
    Ok(out)
}

/// A platform administrator's own key, and one that may write.
async fn operator(s: &AppState, headers: &HeaderMap) -> Result<(), AppError> {
    let (_, key) = crate::external_api::resolve_key(s, headers).await?;
    let row: Option<(Option<Uuid>, String)> = sqlx::query_as(
        "SELECT user_id, api_role FROM personal_api_keys WHERE id = $1 AND is_active",
    )
    .bind(key)
    .fetch_optional(&s.db)
    .await?;
    let (user, role) = row.ok_or(AppError::Unauthorized)?;
    if role == crate::personal_api_keys::ROLE_READ_ONLY {
        return Err(AppError::ForbiddenReason("This key can only read.".into()));
    }
    crate::auth::platform_admin::require_platform_admin(
        &s.db,
        &user.map(|u| u.to_string()).unwrap_or_default(),
    )
    .await
}

pub async fn welcome_on(db: &PgPool) -> Result<bool, AppError> {
    Ok(
        sqlx::query_scalar::<_, Value>("SELECT value FROM admin_settings WHERE key = $1")
            .bind(WELCOME_KEY)
            .fetch_optional(db)
            .await?
            == Some(Value::Bool(true)),
    )
}

pub async fn set_welcome(db: &PgPool, on: bool) -> Result<(), AppError> {
    sqlx::query("INSERT INTO admin_settings (key, value, updated_at) VALUES ($1, $2, now()) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()")
        .bind(WELCOME_KEY).bind(json!(on)).execute(db).await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Existing {
    tenant_id: Uuid,
    owner_user_id: Option<Uuid>,
    owner_email: String,
    welcome_sent_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub async fn provision(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Provision>,
) -> ApiResult<impl IntoResponse> {
    operator(&s, &headers).await?;
    let harness = crate::auth::handlers::harness_marker(&headers);
    // The key belongs to the operator's account; the work is in another one, so it runs as the service.
    let (made, body) = crate::tenant_context::service(run(&s.db, b, harness)).await?;
    Ok((
        if made {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(body),
    ))
}

/// `(created now, answer)`.
pub async fn run(
    db: &PgPool,
    b: Provision,
    harness: Option<String>,
) -> Result<(bool, Value), AppError> {
    let reference = single_line(&b.external_ref, "external_ref", 200)?;
    if reference.trim().is_empty() {
        return Err(AppError::Validation("external_ref is required.".into()));
    }
    let settings = crate::tag_provision_handler::read_provisioning_settings(db).await?;
    if !settings.enabled {
        return Err(AppError::ForbiddenReason(
            "Creating accounts from other apps is switched off in the CoreSwift admin console."
                .into(),
        ));
    }
    let mut tx = db.begin().await?;
    // Two clicks at once: the second waits here and then finds what the first one made.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('hub-account:' || $1, 0))")
        .bind(&reference)
        .execute(&mut *tx)
        .await?;
    if let Some(body) = existing(&mut tx, &reference).await? {
        return Ok((false, body));
    }

    let business = single_line(&b.business_name, "business_name", 120)?;
    let email =
        crate::security::email_addr::normalize(&b.owner_email).map_err(AppError::Validation)?;
    if crate::tag_provision_handler::is_placeholder_address(&email) {
        return Err(AppError::Validation(
            "The owner's email is a placeholder, so nobody could ever sign in.".into(),
        ));
    }
    if b.timezone.parse::<chrono_tz::Tz>().is_err() {
        return Err(AppError::Validation(format!(
            "\"{}\" is not a time zone. Use a name like America/New_York.",
            b.timezone
        )));
    }
    let hours = rules(&b.weekly)?;
    let taken: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE lower(email) = $1)")
            .bind(&email)
            .fetch_one(&mut *tx)
            .await?;
    if taken {
        return Err(AppError::Conflict(
            "This email already signs in to a CoreSwift account. Ask the owner to connect that account with its own API key.".into(),
        ));
    }
    let owner = b
        .owner_name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(&business)
        .to_string();
    let account = crate::auth::signup::create_account(
        db,
        &mut tx,
        crate::auth::signup::MintRequest {
            email: &email,
            name: &owner,
            account_name: Some(&business),
            account_slug: None,
            invite_token: None,
            into_tenant: None,
            entry_plan_slug: &settings.entry_plan_slug,
            harness: harness.as_deref(),
        },
    )
    .await?;
    let tenant = account.tenant_id;
    sqlx::query(
        "UPDATE automation_rules SET is_active = false, updated_at = now() WHERE tenant_id = $1",
    )
    .bind(tenant)
    .execute(&mut *tx)
    .await?;

    let name = match b
        .calendar_name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        Some(n) => single_line(n, "calendar_name", 120)?,
        None => "Appointments".to_string(),
    };
    let booking = |e: crate::booking::error::BookingError| AppError::Validation(e.to_string());
    let calendar = crate::booking::service::create_calendar(
        &mut tx,
        tenant,
        NewCalendar {
            name,
            slug: "appointments".into(),
            kind: CalendarKind::Appointment,
            timezone: Some(b.timezone.clone()),
            currency: None,
            hold_minutes: None,
            settings: None,
        },
    )
    .await
    .map_err(booking)?;
    let slot = b.slot_minutes.unwrap_or(30).clamp(5, 480);
    let resource = crate::booking::service::create_resource(
        &mut tx,
        calendar.id,
        NewResource {
            name: "Appointment".into(),
            description: None,
            capacity: Some(1),
            price_cents: Some(0),
            compare_at_price_cents: None,
            exclusive: None,
            size: None,
            checkout_embed: None,
            payment_mode: None,
            duration_min: Some(slot),
            slot_interval_min: Some(slot),
            buffer_min: Some(b.buffer_minutes.unwrap_or(0).clamp(0, 240)),
            min_notice_min: Some(b.min_notice_hours.unwrap_or(2).clamp(0, 720) * 60),
            sort_order: None,
            metadata: None,
        },
    )
    .await
    .map_err(booking)?;
    for (day, from, to) in &hours {
        sqlx::query("INSERT INTO booking_availability_rules (resource_id, weekday, start_time, end_time) VALUES ($1, $2, $3, $4)")
            .bind(resource.id).bind(day).bind(from).bind(to).execute(&mut *tx).await?;
    }
    let key = crate::personal_api_keys::mint_with_role(
        &mut tx,
        tenant,
        Some(account.user.id),
        "Agent Hub",
        crate::personal_api_keys::ROLE_READ_WRITE_NO_DELETE,
    )
    .await?;
    sqlx::query("INSERT INTO hub_accounts (external_ref, tenant_id, calendar_id, api_key_id, owner_user_id, owner_email) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(&reference).bind(tenant).bind(calendar.id).bind(key.id).bind(account.user.id).bind(&email).execute(&mut *tx).await?;
    let mut body = existing(&mut tx, &reference)
        .await?
        .ok_or_else(|| AppError::Internal("the new account could not be read back".into()))?;
    tx.commit().await?;
    tracing::info!(%tenant, %reference, "hub account created");
    body["created"] = json!(true);
    if welcome_on(db).await? {
        body["welcome_email"] = json!(if send_welcome(db, &reference).await? {
            "sent"
        } else {
            "not sent"
        });
    }
    Ok((true, body))
}

async fn existing(
    conn: &mut sqlx::PgConnection,
    reference: &str,
) -> Result<Option<Value>, AppError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        tenant_id: Uuid,
        name: String,
        slug: String,
        key_on: Option<bool>,
        key_sealed: Option<String>,
        cal_id: Option<Uuid>,
        cal_slug: Option<String>,
        cal_name: Option<String>,
        cal_on: Option<bool>,
        welcome_sent_at: Option<chrono::DateTime<chrono::Utc>>,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT h.tenant_id, t.name::text AS name, t.slug::text AS slug, k.is_active AS key_on, k.key_sealed, c.id AS cal_id, c.slug AS cal_slug, c.name AS cal_name,
                c.is_active AS cal_on, h.welcome_sent_at
           FROM hub_accounts h JOIN tenants t ON t.id = h.tenant_id LEFT JOIN personal_api_keys k ON k.id = h.api_key_id LEFT JOIN booking_calendars c ON c.id = h.calendar_id
          WHERE h.external_ref = $1",
    )
    .bind(reference).fetch_optional(&mut *conn).await?;
    let Some(r) = row else { return Ok(None) };
    // The owner took it away; the hub does not get to put it back.
    if r.key_on != Some(true) {
        return Err(AppError::Conflict("The owner removed Agent Hub's key from this CoreSwift account. Ask them for a new one.".into()));
    }
    let (Some(cal), Some(true)) = (r.cal_id, r.cal_on) else {
        return Err(AppError::Conflict("The calendar in this CoreSwift account was removed or switched off. Pick another one in Agent Hub.".into()));
    };
    let key = crate::secret_box::open(r.tenant_id, r.key_sealed.as_deref().unwrap_or(""));
    if key.is_empty() {
        return Err(AppError::Internal(
            "the account's key could not be opened".into(),
        ));
    }
    let slug = r.cal_slug.unwrap_or_default();
    Ok(Some(json!({
        "created": false, "account_id": r.tenant_id, "account_name": r.name, "workspace": r.slug, "calendar_id": cal, "calendar_slug": slug, "calendar_name": r.cal_name,
        "booking_url": format!("{}/book/{slug}?w={}", crate::campaigns::render::BOOKING_PUBLIC_BASE, r.slug), "api_key": key,
        "base_url": crate::email::APP_URL, "welcome_email": if r.welcome_sent_at.is_some() { "sent" } else { "off" },
    })))
}

async fn send_welcome(db: &PgPool, reference: &str) -> Result<bool, AppError> {
    let h: Existing = sqlx::query_as("SELECT tenant_id, owner_user_id, owner_email, welcome_sent_at FROM hub_accounts WHERE external_ref = $1")
        .bind(reference).fetch_optional(db).await?.ok_or_else(|| AppError::NotFound("no account was made for that external_ref".into()))?;
    if h.welcome_sent_at.is_some() {
        return Ok(true);
    }
    let Some(user) = h.owner_user_id else {
        return Ok(false);
    };
    let name: String =
        sqlx::query_scalar("SELECT COALESCE(name, '')::text FROM users WHERE id = $1")
            .bind(user)
            .fetch_optional(db)
            .await?
            .unwrap_or_default();
    let sent =
        crate::auth::account_claim::issue(db, h.tenant_id, user, &h.owner_email, &name).await;
    if sent {
        sqlx::query("UPDATE hub_accounts SET welcome_sent_at = now() WHERE external_ref = $1")
            .bind(reference)
            .execute(db)
            .await?;
    }
    Ok(sent)
}

#[derive(Deserialize)]
pub struct Welcome {
    pub external_ref: String,
}
/// Send one owner their set-password link. Refused while the switch is OFF.
pub async fn welcome(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<Welcome>,
) -> ApiResult<impl IntoResponse> {
    operator(&s, &headers).await?;
    crate::tenant_context::service(async {
        if !welcome_on(&s.db).await? {
            return Err(AppError::Conflict("Welcome emails for Agent Hub accounts are switched off in the CoreSwift admin console.".into()));
        }
        Ok(Json(json!({ "sent": send_welcome(&s.db, &b.external_ref).await? })))
    })
    .await
}
