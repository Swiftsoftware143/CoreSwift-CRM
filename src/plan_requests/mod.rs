//! Plan / upgrade requests — one queue, one customer door (kanban t_42872c18).
//!
//! CoreSwift had no plan-request QUEUE. A plan ask was a `tickets` row whose ONLY marker was the
//! subject sentence ("Plan request at signup: {plan} plan"), written with `source = 'form'` — the
//! same value the public contact form writes — so the console could find one only by matching
//! prose (`/plan request/i`), no row recorded WHICH plan was asked for, and the operator's ordinary
//! ticket list could never show a request filed by a CUSTOMER's workspace (`list_tickets` scopes to
//! the caller's own tenant plus tenantless rows). A signed-in customer also had no door at all: the
//! only plan-request intake was the signup page.
//!
//! The fleet contract is `/opt/swift/docs/plan-request-queue-contract-2026-11-27.md`. Three states
//! everywhere — **open → contacted → closed** — with each app translating to its own stored
//! vocabulary. This app already stores ticket statuses `new/open/pending/on_hold/solved/closed`, so:
//!
//! | operator says | this app stores |
//! |---|---|
//! | `open` | `open` |
//! | `contacted` | `pending` |
//! | `closed` | `closed` |
//!
//! and on read `pending`/`contacted` → `contacted`, `solved`/`closed` → `closed`, anything else
//! unrecognised → `open` (so a row never hides from the queue). The raw stored word is returned
//! beside the canonical one.
//!
//! # Routes
//!
//! - `GET   /api/v1/admin/plan-requests`     — the cross-tenant operator queue
//! - `PATCH /api/v1/admin/plan-requests/:id` — one of the three canonical states
//! - `POST  /api/v1/plan-requests`           — the SIGNED-IN customer door (own workspace, slug
//!                                             validated against the plan catalogue before writing)
//! - `GET   /api/v1/plan-requests`           — the SAME door, read back: this workspace's own asks
//!                                             (scoped on `claims.aid`, never on the request body)
//!
//! # Who may read the queue
//!
//! `users.is_platform_admin = true`, OR a `role = 'admin'` seat inside the workspace that holds a
//! platform admin (i.e. the VA seat next to the operator). The CUSTOMER workspace roles —
//! `owner`, `account_owner`, `agency_admin` in their own tenant — grant NOTHING here: this list is
//! cross-tenant, so opening it to a tenant admin would expose every other workspace's requests.
//! The role is read from the DATABASE row, never from the token claim, exactly like
//! `auth::platform_admin`.

use axum::{
    extract::{Path, State},
    http::Request,
    middleware::Next,
    response::Response,
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// The three states an operator may write, and the word this app stores for each.
pub fn stored_status(canonical: &str) -> Option<&'static str> {
    match canonical {
        "open" => Some("open"),
        "contacted" => Some("pending"),
        "closed" => Some("closed"),
        _ => None,
    }
}

/// The canonical state an operator reads for a stored ticket status. Total: anything not recognised
/// reads `open`, so a legacy row can never disappear from the queue.
pub fn queue_status(stored: &str) -> &'static str {
    match stored {
        "open" => "open",
        "pending" | "contacted" => "contacted",
        "solved" | "closed" => "closed",
        _ => "open",
    }
}

/// One row of the operator queue.
#[derive(Debug, Serialize, FromRow)]
pub struct PlanRequestRow {
    pub id: Uuid,
    pub tenant_id: Option<Uuid>,
    pub tenant_name: Option<String>,
    pub requested_by: Option<String>,
    /// The address the ask came from — the only address a sign-in mail could ever reach, so the
    /// operator's "Create their workspace" press reads it from the ROW, never from the screen.
    pub contact_email: Option<String>,
    pub plan_slug: Option<String>,
    pub plan_name: Option<String>,
    /// Is the requested plan on sale right now (`plans.is_active`)? A request for a plan that is not
    /// on sale yet (the $1 Inbox ships that way) is a WAITING-LIST ask: the operator cannot seat it
    /// and nothing can be charged. The queue screen says so on the row instead of leaving the
    /// operator to discover it when the plan seat is refused as "not on sale". `true` for a row
    /// whose plan_slug names no plan (an older row), because such a row is not blocked by a
    /// catalogue flag.
    pub plan_on_sale: bool,
    /// What the requested plan costs a month, straight from its own `plans` row (USD). The operator
    /// decides a sale on this row, so the amount being asked for belongs beside the plan's name
    /// instead of one screen away. NULL when the catalogue row is gone.
    pub plan_price_monthly: Option<f64>,
    /// The interval the customer asked at ('monthly' | 'yearly'), recorded from the pressed button
    /// (`data-pay-interval`) rather than inferred from the note's prose. NULL for a row filed by a
    /// door with no interval choice (signup) or before migration 262 — both mean monthly, which is
    /// the cycle `PUT /api/admin/tenants/:id/plan` has always defaulted to.
    pub requested_billing_cycle: Option<String>,
    /// What the REQUESTED interval costs, from the plan's own row: `price_yearly` for a yearly ask,
    /// else `price_monthly`. The operator is deciding on this amount, and an annual ask must not
    /// read as a monthly price.
    pub requested_price: Option<f64>,
    /// The plan the workspace is on RIGHT NOW — its active `tenant_plans` row, the same row the
    /// resolver and Billing & Plans read. It makes an upgrade and a stale (or already-higher)
    /// request two different answers on sight, before the operator presses anything. NULL for a
    /// row with no workspace (a public ask) or a workspace with no plan row.
    pub current_plan_slug: Option<String>,
    pub current_plan_name: Option<String>,
    pub note: String,
    /// The stored ticket status, verbatim — never rewritten.
    pub status: String,
    /// Filled from `queue_status` after the read; `#[sqlx(skip)]` keeps the query shape untouched.
    #[sqlx(skip)]
    pub queue_status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// The whole queue. A literal statement, never assembled at run time (the release gate refuses
/// built SQL, and a reader must be able to see every byte sent to Postgres).
const LIST_SQL: &str = r#"
    SELECT t.id,
           t.tenant_id,
           tn.name AS tenant_name,
           COALESCE(NULLIF(t.contact_name, ''), NULLIF(t.contact_email, '')) AS requested_by,
           t.contact_email,
           t.plan_slug,
           p.name AS plan_name,
           COALESCE(p.is_active, true) AS plan_on_sale,
           p.price_monthly::float8 AS plan_price_monthly,
           t.requested_billing_cycle,
           (CASE WHEN t.requested_billing_cycle = 'yearly'
                 THEN p.price_yearly::float8 ELSE p.price_monthly::float8 END) AS requested_price,
           cur.slug AS current_plan_slug,
           cur.name AS current_plan_name,
           t.description AS note,
           t.status,
           t.created_at,
           t.updated_at
      FROM tickets t
      LEFT JOIN tenants tn ON tn.id = t.tenant_id
      LEFT JOIN plans p ON p.slug = t.plan_slug
      LEFT JOIN LATERAL (
            SELECT p2.slug, p2.name
              FROM tenant_plans tp
              JOIN plans p2 ON p2.id = tp.plan_id
             WHERE tp.tenant_id = t.tenant_id
               AND tp.status = 'active'
             ORDER BY tp.updated_at DESC NULLS LAST, tp.created_at DESC
             LIMIT 1
      ) cur ON true
     WHERE t.source = 'plan_request'
     ORDER BY t.created_at DESC
     LIMIT 500
"#;

/// One row of the queue, by id — the write answer and the read answer share one shape.
const ONE_SQL: &str = r#"
    SELECT t.id,
           t.tenant_id,
           tn.name AS tenant_name,
           COALESCE(NULLIF(t.contact_name, ''), NULLIF(t.contact_email, '')) AS requested_by,
           t.contact_email,
           t.plan_slug,
           p.name AS plan_name,
           COALESCE(p.is_active, true) AS plan_on_sale,
           p.price_monthly::float8 AS plan_price_monthly,
           t.requested_billing_cycle,
           (CASE WHEN t.requested_billing_cycle = 'yearly'
                 THEN p.price_yearly::float8 ELSE p.price_monthly::float8 END) AS requested_price,
           cur.slug AS current_plan_slug,
           cur.name AS current_plan_name,
           t.description AS note,
           t.status,
           t.created_at,
           t.updated_at
      FROM tickets t
      LEFT JOIN tenants tn ON tn.id = t.tenant_id
      LEFT JOIN plans p ON p.slug = t.plan_slug
      LEFT JOIN LATERAL (
            SELECT p2.slug, p2.name
              FROM tenant_plans tp
              JOIN plans p2 ON p2.id = tp.plan_id
             WHERE tp.tenant_id = t.tenant_id
               AND tp.status = 'active'
             ORDER BY tp.updated_at DESC NULLS LAST, tp.created_at DESC
             LIMIT 1
      ) cur ON true
     WHERE t.source = 'plan_request' AND t.id = $1
"#;

/// One row of a workspace's OWN request list (`GET /api/v1/plan-requests`).
///
/// Deliberately narrower than [`PlanRequestRow`]: a customer's own screen needs the plan and where
/// the ask stands, never another workspace's name, the operator's note copy or any tenant id.
#[derive(Debug, Serialize, FromRow)]
pub struct OwnPlanRequestRow {
    pub id: Uuid,
    pub plan_slug: Option<String>,
    pub plan_name: Option<String>,
    /// The stored ticket status, verbatim — never rewritten.
    pub status: String,
    /// The interval this workspace asked at ('monthly' | 'yearly'), so the customer's own list can
    /// say "Yearly" beside a plan it asked for at the annual price instead of showing the tier
    /// alone and leaving the interval unstated.
    pub requested_billing_cycle: Option<String>,
    /// The canonical word the customer reads, filled after the read.
    #[sqlx(skip)]
    pub state: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// True when the CUSTOMER withdrew this ask themselves. Recorded at withdrawal in
    /// `tickets.custom_fields`, because the stored status a withdrawal writes is `closed` — the
    /// same word a HANDLED ask carries — so the row itself has to say which one it was.
    pub withdrawn: bool,
}

/// ONE workspace's asks, newest first. Scoped on `tenant_id` in the statement itself, so the caller's
/// claim is the only thing that decides which rows exist for it.
const OWN_SQL: &str = r#"
    SELECT t.id,
           t.plan_slug,
           p.name AS plan_name,
           t.status,
           t.requested_billing_cycle,
           t.created_at,
           COALESCE((t.custom_fields->>'withdrawn_by_customer')::boolean, false) AS withdrawn
      FROM tickets t
      LEFT JOIN plans p ON p.slug = t.plan_slug
     WHERE t.source = 'plan_request' AND t.tenant_id = $1
     ORDER BY t.created_at DESC
     LIMIT 20
"#;

/// The operator gate: platform admin, or an `admin` seat in the platform workspace.
///
/// Mounted on the admin router, AFTER `auth_middleware` (which is what injects `Claims`).
pub async fn operator_gate(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
    next: Next,
) -> Result<Response, AppError> {
    let Some(claims) = req.extensions().get::<Claims>().cloned() else {
        tracing::warn!(path = %req.uri().path(), "plan-request gate reached without claims");
        return Err(AppError::Unauthorized);
    };
    if !crate::auth::platform_admin::is_platform_staff(&state.db, &claims.sub).await? {
        tracing::warn!(
            subject = %claims.sub,
            path = %req.uri().path(),
            "refused the cross-tenant plan-request queue for a non-operator"
        );
        return Err(AppError::Forbidden);
    }
    Ok(next.run(req).await)
}

/// `GET /api/v1/admin/plan-requests` — every workspace's plan asks, newest first.
pub async fn list_plan_requests(
    State(s): State<AppState>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let mut rows = sqlx::query_as::<_, PlanRequestRow>(LIST_SQL)
        .fetch_all(&s.db)
        .await?;
    for r in rows.iter_mut() {
        r.queue_status = queue_status(&r.status).to_string();
    }
    Ok(Json(json!({ "count": rows.len(), "items": rows })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateStatusBody {
    pub status: String,
}

/// `PATCH /api/v1/admin/plan-requests/:id` — write one of the three canonical states.
pub async fn update_plan_request(
    State(s): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateStatusBody>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let canonical = body.status.trim().to_lowercase();
    let Some(stored) = stored_status(&canonical) else {
        return Err(AppError::Validation(format!(
            "\"{}\" is not a plan-request state; use one of: open, contacted, closed",
            body.status.trim()
        )));
    };

    // Same `solved_at` rule the ticket writer uses: closed stamps the solve time, reopening clears
    // it, so a row that comes back into the queue cannot carry a stale resolution time.
    let updated: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE tickets
              SET status = $1,
                  updated_at = NOW(),
                  solved_at = CASE
                      WHEN $1 = 'closed' THEN COALESCE(solved_at, NOW())
                      ELSE NULL
                  END
            WHERE id = $2 AND source = 'plan_request'
          RETURNING id"#,
    )
    .bind(stored)
    .bind(id)
    .fetch_optional(&s.db)
    .await?;
    let Some(row_id) = updated else {
        return Err(AppError::NotFound("Plan request not found".into()));
    };

    // The UPDATE cannot join for the display fields, so re-read through the SAME statement the list
    // uses — one row shape for the write answer and the read answer.
    let mut row = sqlx::query_as::<_, PlanRequestRow>(ONE_SQL)
        .bind(row_id)
        .fetch_one(&s.db)
        .await?;
    row.queue_status = queue_status(&row.status).to_string();
    Ok(Json(json!(row)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePlanRequestBody {
    pub plan_slug: String,
    #[serde(default)]
    pub note: Option<String>,
    /// Which price the customer pressed: "monthly" (the plain button) or "yearly" (the
    /// "Request yearly — $290/yr" button). Optional so an older client keeps working; NULL and
    /// "monthly" mean the same thing to the seat step (`tenant_plans` defaults to monthly).
    #[serde(default)]
    pub billing_cycle: Option<String>,
}

/// The one vocabulary this door stores for `billing_cycle` — the same words `tenant_plans` holds,
/// so the operator's seat call can pass the value through without a translation table.
pub fn normalise_billing_cycle(raw: Option<&str>) -> Option<&'static str> {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        None | Some("") | Some("month") | Some("monthly") => Some("monthly"),
        Some("year") | Some("yearly") | Some("annual") | Some("annually") => Some("yearly"),
        Some(_) => None,
    }
}

/// `POST /api/v1/plan-requests` — a signed-in customer asks for a plan.
///
/// The slug is validated against the catalogue BEFORE anything is written (a typo files nothing),
/// the row carries the CALLER'S workspace, and the operator is told only after the row has
/// committed — so a mail failure can never lose a request that was really filed.
pub async fn create_plan_request(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<CreatePlanRequestBody>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let slug = body.plan_slug.trim().to_lowercase();
    if slug.is_empty() {
        return Err(AppError::Validation(
            "Name the plan you would like by its slug (for example \"professional\").".into(),
        ));
    }
    // A $0 TIER IS NOT A PURCHASE. The Billing screen's plan list and the upgrade modal used to
    // offer "Request this plan" on the Free card, so a paid workspace could press it and this door
    // answered a developer sentence about slugs. Free is included with every account and Cancel
    // subscription is the door back to it; the consoles no longer offer the ask, and a direct caller
    // gets the customer sentence rather than the slug hint.
    if slug == "free" {
        return Err(AppError::Validation(
            "The Free plan is included with every account, so there is nothing to request. To move a \
             paid workspace back to Free, use Cancel subscription on the Billing screen."
                .into(),
        ));
    }

    // A plan may be REQUESTED even when it is not on sale yet (the console shows the $1 Inbox door
    // with a request path on purpose); what a request must name is a REAL plan with a price. `free`
    // is not a purchase and is refused above.
    //
    // WHICH PRICE (migration 262): the customer pressed either "Request this plan" or "Request
    // yearly — $290/yr". The interval is DATA on the row, not a sentence in the note, because the
    // operator's seat step is where it becomes money and prose cannot be passed to
    // `PUT /api/admin/tenants/:id/plan`. An unrecognised word is refused before anything is written,
    // rather than silently folded to monthly — a request that records a different interval from the
    // one the buyer pressed is the same defect one layer down.
    let Some(requested_cycle) = normalise_billing_cycle(body.billing_cycle.as_deref()) else {
        return Err(AppError::Validation(
            "Choose a billing interval — monthly, or yearly for the annual price.".into(),
        ));
    };
    let plan: Option<(String, String, bool, Option<f64>, Option<f64>)> = sqlx::query_as(
        "SELECT slug, name, COALESCE(is_active, true), price_monthly::float8, price_yearly::float8 \
           FROM plans WHERE slug = $1 AND COALESCE(price_monthly, 0) > 0",
    )
    .bind(&slug)
    .fetch_optional(&s.db)
    .await?;
    let Some((plan_slug, plan_name, plan_on_sale, plan_price_monthly, plan_price_yearly)) = plan
    else {
        return Err(AppError::Validation(
            "That is not a plan this installation sells. Ask for one from the plan list in your console.".into(),
        ));
    };
    let requested_price = if requested_cycle == "yearly" {
        plan_price_yearly
    } else {
        plan_price_monthly
    };

    let (who, email): (String, String) = sqlx::query_as(
        "SELECT COALESCE(NULLIF(name, ''), email), email FROM users WHERE id = $1 AND is_active",
    )
    .bind(Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::Unauthorized)?;

    // THE OPERATOR READS THIS NOTE, SO IT NAMES THE WORKSPACE THE WAY A PERSON DOES (2026-12-10).
    // It used to interpolate the raw tenant UUID ("Workspace: f75b9828-…"), which is noise in the
    // queue and in the alert mail — the operator cannot tell which customer asked, and David's rule
    // is plain English with no ids anywhere he reads. The id stays on the ROW (the seat step reads
    // it); the note carries the workspace's own name and slug, which is how it is named everywhere
    // else in the console. A workspace with no name (possible only for machine-minted rows) falls
    // back to its slug, and never to an id.
    let workspace: Option<(String, String)> = sqlx::query_as(
        "SELECT COALESCE(NULLIF(trim(name), ''), slug), COALESCE(slug, '') \
           FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;
    let workspace_line = match workspace {
        Some((name, slug)) if !name.is_empty() && !slug.is_empty() => {
            format!("Workspace: {name} ({slug})")
        }
        Some((name, _)) if !name.is_empty() => format!("Workspace: {name}"),
        _ => "Workspace: (this workspace)".to_string(),
    };

    let note = body
        .note
        .as_deref()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty());
    if let Some(n) = &note {
        if n.chars().count() > 2000 {
            return Err(AppError::Validation(
                "The note is too long — keep it under 2000 characters.".into(),
            ));
        }
    }

    let subject = format!("Plan request: {plan_name} plan");
    let cycle_word = if requested_cycle == "yearly" {
        "yearly"
    } else {
        "monthly"
    };
    let price_line = match requested_price {
        Some(p) if requested_cycle == "yearly" => {
            format!("Billing interval: yearly — ${p:.2} a year")
        }
        Some(p) => format!("Billing interval: monthly — ${p:.2} a month"),
        None => format!("Billing interval: {cycle_word}"),
    };
    let mut message = format!(
        "A signed-in workspace asked for the {plan_name} plan ({plan_slug}) from Plans & Billing. \
         Nothing was charged: self-serve checkout is not open on this installation, so the switch \
         has to be made by the CoreSwift team.\n\nPlan: {plan_name} ({plan_slug})\n{price_line}\n\
         {workspace_line}\nRequested by: {who} <{email}>"
    );
    if let Some(n) = &note {
        message.push_str(&format!("\n\nNote from the customer: {n}"));
    }

    // Idempotent while a request for the same plan is still open: a double press is one ask —
    // but the INTERVAL is the customer's latest intent, so a second press at the other price
    // rewrites that one row instead of filing a duplicate. Two open rows for one plan on one
    // workspace would leave the operator choosing which price the customer meant.
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tickets \
          WHERE tenant_id = $1 AND source = 'plan_request' AND plan_slug = $2 \
            AND status IN ('open', 'pending') \
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&plan_slug)
    .fetch_optional(&s.db)
    .await?;

    let Some(ticket_id) = existing else {
        let ticket_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tickets
                   (tenant_id, subject, description, status, priority, source, plan_slug,
                    contact_email, contact_name, requested_billing_cycle)
               VALUES ($1, $2, $3, 'open', 'medium', 'plan_request', $4, $5, $6, $7)
               RETURNING id"#,
        )
        .bind(tenant_id)
        .bind(&subject)
        .bind(&message)
        .bind(&plan_slug)
        .bind(&email)
        .bind(&who)
        .bind(requested_cycle)
        .fetch_one(&s.db)
        .await?;

        // Tell the operator AFTER the row committed. Best effort: the row is the record.
        let (notified, notified_reason) = match crate::email::send_support_request_operator_alert(
            &s.db, &who, &email, &subject, &message,
        )
        .await
        {
            Ok(crate::email::SupportAlert::Sent) => (true, None),
            Ok(crate::email::SupportAlert::Withheld(reason)) => {
                tracing::info!(ticket = %ticket_id, reason, "plan-request operator alert withheld");
                (false, Some(reason.to_string()))
            }
            Err(e) => {
                tracing::warn!(ticket = %ticket_id,
                    "plan-request operator alert was not sent: {e}");
                (
                    false,
                    Some("no notification email could be sent".to_string()),
                )
            }
        };

        return Ok((
            axum::http::StatusCode::CREATED,
            Json(json!({
                "status": "filed",
                "id": ticket_id,
                "plan_slug": plan_slug,
                "plan_name": plan_name,
                "plan_on_sale": plan_on_sale,
                "billing_cycle": requested_cycle,
                "requested_price": requested_price,
                "queue_status": "open",
                "notified": notified,
                "notified_reason": notified_reason
            })),
        ));
    };

    // The ask is already in the queue: keep ONE row, refresh it to the interval just pressed, and
    // attempt no second alert (the operator has already been told about this plan).
    sqlx::query(
        "UPDATE tickets SET requested_billing_cycle = $2, description = $3, updated_at = NOW() \
          WHERE id = $1",
    )
    .bind(ticket_id)
    .bind(requested_cycle)
    .bind(&message)
    .execute(&s.db)
    .await?;
    tracing::info!(plan = %plan_slug, tenant = %tenant_id, cycle = %requested_cycle,
        "plan request already open for this workspace — interval refreshed, not filed twice");
    Ok((
        axum::http::StatusCode::OK,
        Json(json!({
            "status": "existing",
            "id": ticket_id,
            "plan_slug": plan_slug,
            "plan_name": plan_name,
            "plan_on_sale": plan_on_sale,
            "billing_cycle": requested_cycle,
            "requested_price": requested_price,
            "queue_status": "open"
        })),
    ))
}

/// `GET /api/v1/plan-requests` — the CALLER'S OWN workspace asks, newest first.
///
/// The customer door used to be write-only: after pressing "Request this plan" the row went into the
/// operator's queue and the buyer could never see it again — closing the modal lost every trace of a
/// request they had made, so a customer who asked to buy twice had no way to know the first one was
/// already with us. This read answers that from the workspace the session belongs to (`claims.aid`),
/// and never from anything the request can supply.
pub async fn list_own_plan_requests(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let mut rows = sqlx::query_as::<_, OwnPlanRequestRow>(OWN_SQL)
        .bind(tenant_id)
        .fetch_all(&s.db)
        .await?;
    for r in rows.iter_mut() {
        r.state = queue_status(&r.status).to_string();
    }
    Ok(Json(json!({ "count": rows.len(), "items": rows })))
}

/// `DELETE /api/v1/plan-requests/:id` — the customer takes back their OWN ask.
///
/// Scoped twice over: the statement carries `tenant_id = claims.aid` (so another workspace's id is
/// a 404, never a hint that it exists) and `source = 'plan_request'` (so a support ticket id can
/// never be closed through this door). Only a row still `open` can be withdrawn — an ask the
/// operator has already acted on is refused with the state it is in, because closing a seated
/// request here would contradict the plan it produced.
pub async fn withdraw_plan_request(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    // Read before writing so the refusal says WHICH case this is (not yours / already actioned),
    // rather than a single opaque error for three different situations.
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT status FROM tickets \
          WHERE id = $1 AND tenant_id = $2 AND source = 'plan_request'",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;
    let Some((status,)) = row else {
        return Err(AppError::NotFound(
            "That request is not in this workspace's list.".into(),
        ));
    };
    if status != "open" {
        return Err(AppError::Validation(format!(
            "This request is already {} — there is nothing to withdraw. Ask again from the plan \
             list if you still want it.",
            queue_status(&status)
        )));
    }

    // The conditional WHERE is what makes two withdrawals (or a withdrawal racing the operator's
    // own close) land on exactly one winner: the loser affects 0 rows and is told to reload.
    let done = sqlx::query(
        "UPDATE tickets \
            SET status = 'closed', \
                updated_at = now(), \
                custom_fields = COALESCE(custom_fields, '{}'::jsonb) \
                    || jsonb_build_object('withdrawn_by_customer', true, 'withdrawn_at', now()) \
          WHERE id = $1 AND tenant_id = $2 AND source = 'plan_request' AND status = 'open'",
    )
    .bind(id)
    .bind(tenant_id)
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;
    if done.rows_affected() == 0 {
        return Err(AppError::Validation(
            "This request changed while you were withdrawing it — reload the page and check."
                .into(),
        ));
    }

    Ok(Json(json!({ "withdrawn": true, "id": id })))
}

/// The operator queue — mounted at `/api/v1/admin/plan-requests`.
pub fn admin_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", axum::routing::get(list_plan_requests))
        .route("/:id", axum::routing::patch(update_plan_request))
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            operator_gate,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}

/// The signed-in customer door — mounted at `/api/v1/plan-requests`.
pub fn customer_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/",
            axum::routing::post(create_plan_request).get(list_own_plan_requests),
        )
        // WITHDRAW YOUR OWN ASK (2026-12-10). The door was write-then-read: a customer who asked
        // for a plan and changed their mind had no way to take it back, so the row sat `open` in
        // the operator's queue for ever — and the operator's own close step SEATS the plan, so a
        // request nobody wanted any more could still move a workspace onto it. This closes only
        // the caller's own row, only while it is still `open`, and records WHY it closed.
        .route("/:id", axum::routing::delete(withdraw_plan_request))
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}

#[cfg(test)]
mod tests {
    use super::{queue_status, stored_status};

    /// The mapping is total in both directions, and an unknown stored word never hides a row.
    #[test]
    fn the_three_states_map_both_ways() {
        assert_eq!(stored_status("open"), Some("open"));
        assert_eq!(stored_status("contacted"), Some("pending"));
        assert_eq!(stored_status("closed"), Some("closed"));
        assert_eq!(stored_status("Contacted "), None, "callers normalise first");
        assert_eq!(stored_status("solved"), None);

        assert_eq!(queue_status("open"), "open");
        assert_eq!(queue_status("pending"), "contacted");
        assert_eq!(queue_status("contacted"), "contacted");
        assert_eq!(queue_status("closed"), "closed");
        assert_eq!(queue_status("solved"), "closed");
        assert_eq!(queue_status("on_hold"), "open");
        assert_eq!(queue_status("anything-else"), "open");
    }

    /// Round trip: what the operator presses is what the queue reports back.
    #[test]
    fn a_pressed_state_reads_back_as_itself() {
        for canonical in ["open", "contacted", "closed"] {
            let stored = stored_status(canonical).expect("canonical state");
            assert_eq!(queue_status(stored), canonical);
        }
    }
}
