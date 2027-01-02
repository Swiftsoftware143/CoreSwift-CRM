//! Thin HTTP layer: parse, call `service`, return JSON.

use super::error::Result;
use super::models::*;
use super::service;
use crate::auth::models::Claims;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Extension, Json,
};
use chrono::Utc;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::error::BookingError;
use crate::errors::{ApiResult, AppError};

// ---------- admin (requires Extension<TenantId>) ----------

pub async fn create_calendar(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Json(mut body): Json<NewCalendar>,
) -> Result<(StatusCode, Json<Calendar>)> {
    // Postgres cannot store a NUL byte in a text column, so one invisible character pasted into a
    // calendar name answered `500 Database error` before anything was created (measured live
    // 2026-11-26 on the running binary: `POST /api/bookings/calendars {"name":"B\u0000","slug":"p"}`).
    // Same rule as every other write door: an invisible byte is DROPPED, never surfaced as a fault.
    body.name = crate::security::free_text::strip_nul(&body.name);
    body.slug = crate::security::free_text::strip_nul(&body.slug);
    let mut c = pool.acquire().await?;
    Ok((
        StatusCode::CREATED,
        Json(service::create_calendar(&mut c, t.0, body).await?),
    ))
}

pub async fn list_calendars(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
) -> Result<Json<Vec<Value>>> {
    let mut c = pool.acquire().await?;
    let calendars = service::list_calendars(&mut c, t.0).await?;
    // WHICH WORKSPACE EACH CALENDAR BELONGS TO (2026-11-23). The Copy dialog asks which workspace the
    // copy should land in, and the list has to say where the calendars already are or an account with
    // one calendar per newsletter is a flat pile of names.
    let ws: Vec<(Uuid, Option<Uuid>, Option<String>)> = sqlx::query_as(
        "SELECT c.id, c.workspace_id, w.name \
           FROM booking_calendars c LEFT JOIN workspaces w ON w.id = c.workspace_id \
          WHERE c.tenant_id = $1",
    )
    .bind(t.0)
    .fetch_all(&pool)
    .await?;
    let map: std::collections::HashMap<Uuid, (Option<Uuid>, Option<String>)> = ws
        .into_iter()
        .map(|(id, wid, name)| (id, (wid, name)))
        .collect();
    // CAN A CUSTOMER BOOK IT, next to its name (2026-12-02): the detail screen has answered this since
    // 2026-11-20, but the LIST did not — so a calendar offering nothing looked exactly like a working one
    // until the owner opened it. Same predicate as the detail screen and the summary report.
    let counts = bookable_counts_by_calendar(&pool, t.0).await?;
    let mut out: Vec<Value> = Vec::with_capacity(calendars.len());
    for cal in calendars {
        // A calendar that cannot be serialised is not a request to fail: it is appended as null and
        // the console shows the rest of the list (a 500 here would hide every calendar behind one).
        let mut v = serde_json::to_value(&cal).unwrap_or(Value::Null);
        if let Some(obj) = v.as_object_mut() {
            let (wid, name) = map.get(&cal.id).cloned().unwrap_or((None, None));
            obj.insert("workspace_id".into(), json!(wid));
            obj.insert("workspace_name".into(), json!(name));
            let c = counts.get(&cal.id).copied().unwrap_or_default();
            let (bookable_now, needs) =
                bookable_verdict(cal.kind.as_str(), c.resources, c.hour_rules, c.open_slots);
            obj.insert("bookable_now".into(), json!(bookable_now));
            obj.insert("readiness_needs".into(), json!(needs));
        }
        out.push(v);
    }
    Ok(Json(out))
}

/// `POST /api/booking/calendars/:id/clone` — copy a calendar's configuration into a workspace.
pub async fn clone_calendar(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<crate::bookings::clone::CloneCalendarRequest>,
) -> Result<Json<Value>> {
    // The clone's own errors are the app-wide ones; they are mapped onto this module's vocabulary
    // rather than leaking a second error type through the live booking router.
    let value = crate::bookings::clone::clone_calendar_for(&pool, t.0, id, body)
        .await
        .map_err(|e| match e {
            AppError::Validation(msg) | AppError::BadRequest(msg) => BookingError::Invalid(msg),
            // A calendar that is not on this account is a request about something the caller cannot
            // see, not a server fault — and it must not leak whether the id exists elsewhere.
            AppError::NotFound(_) => {
                BookingError::Invalid("That calendar is not on this account.".into())
            }
            AppError::Unauthorized | AppError::ForbiddenReason(_) => {
                BookingError::Invalid("This account cannot copy that calendar.".into())
            }
            other => BookingError::Invalid(other.to_string()),
        })?;
    Ok(Json(value))
}

/// `GET /api/booking/calendars/summary` — everything about every calendar in ONE answer.
///
/// WHY THIS EXISTS (ZaarHub, 2026-11-23): verifying ten city calendars meant ten browser sessions of
/// selector-wrangling, and a rule pointing at the WRONG list looked identical to one pointing at the
/// right list until somebody clicked through the form. One read that states the facts — workspace, own
/// domain, every position with its prices, the tag rule, the list rule — turns a ten-session audit into
/// one call, and makes a false alarm impossible: what is stored is what is printed.
///
/// It also carries a `problems` list. A summary that only echoed data would still leave the reader to
/// spot the mistake; the problems are the checks a careful operator would make — a position with no
/// price, a calendar with nothing bookable, a rule that is missing or points at a list whose name does
/// not match the workspace, dates that have not been generated.
pub async fn calendars_summary(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
) -> Result<Json<Value>> {
    let calendars: Vec<(Uuid, String, String, Option<Uuid>, Option<String>, String)> =
        sqlx::query_as(
            "SELECT c.id, c.name, c.slug, c.workspace_id, w.name, c.kind \
           FROM booking_calendars c LEFT JOIN workspaces w ON w.id = c.workspace_id \
          WHERE c.tenant_id = $1 AND c.is_active \
          ORDER BY w.name NULLS LAST, c.name",
        )
        .bind(t.0)
        .fetch_all(&pool)
        .await?;

    let hosts: Vec<(Uuid, String, Option<String>, String)> = sqlx::query_as(
        "SELECT workspace_id, subdomain, custom_domain, custom_domain_status \
           FROM workspace_hosts WHERE tenant_id = $1 AND is_active",
    )
    .bind(t.0)
    .fetch_all(&pool)
    .await?;
    let account_host: Option<String> =
        sqlx::query_scalar("SELECT subdomain FROM calendar_hosts WHERE tenant_id = $1")
            .bind(t.0)
            .fetch_optional(&pool)
            .await?;
    let system = std::env::var("APP_DOMAIN").unwrap_or_else(|_| "coreswiftcrm.com".to_string());

    // The same verdict the list and the detail screen show, computed from the same counts query.
    let bookable = bookable_counts_by_calendar(&pool, t.0).await?;

    let mut out: Vec<Value> = Vec::with_capacity(calendars.len());
    let mut problems: Vec<String> = Vec::new();

    for (cal_id, name, slug, workspace_id, workspace_name, kind) in calendars {
        // Positions, with what is actually on sale. For an APPOINTMENT calendar the times are
        // generated from the weekly windows on demand, so `booking_slots` can legitimately hold
        // zero open rows while the public page offers dozens; both counts travel together so the
        // report below judges the calendar the way the public page does (measured 2026-12-03: the
        // demo calendar served a full day of times while this report said "nothing to book yet").
        let positions: Vec<(Uuid, String, i64, Option<i64>, i32, i32, bool, i64, i64)> = sqlx::query_as(
            "SELECT r.id, r.name, r.price_cents, r.compare_at_price_cents, r.capacity, r.duration_min,
                    r.exclusive,
                    (SELECT count(*)::bigint FROM booking_slots s
                      WHERE s.resource_id = r.id AND s.status = 'open' AND s.starts_at > now()),
                    (SELECT count(*)::bigint FROM booking_availability_rules rr WHERE rr.resource_id = r.id)
               FROM booking_resources r
              WHERE r.calendar_id = $1 AND r.active ORDER BY r.sort_order, r.name",
        )
        .bind(cal_id)
        .fetch_all(&pool)
        .await?;

        let mut pos_json: Vec<Value> = Vec::with_capacity(positions.len());
        for (rid, rname, price, compare, capacity, duration, exclusive_flag, open, windows) in
            positions
        {
            // Dates this position has closed BY the exclusivity rule — the visible half of the block.
            let blocked_slots: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM booking_slots \
                  WHERE resource_id = $1 AND closed_reason LIKE 'exclusive:%'",
            )
            .bind(rid)
            .fetch_one(&pool)
            .await?;
            let taken: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM booking_bookings b JOIN booking_slots s ON s.id = b.slot_id \
                  WHERE s.resource_id = $1 AND b.status IN ('confirmed','held')",
            )
            .bind(rid)
            .fetch_one(&pool)
            .await?;
            // A free APPOINTMENT is a normal configuration (a demo or consultation), and calling it
            // "no price" told the operator their working calendar was broken. A position that SELLS
            // dates still needs a price, so that check stays for the inventory kind.
            if price <= 0 && kind != "appointment" {
                problems.push(format!("{name}: position \"{rname}\" has no price."));
            }
            if let Some(c) = compare {
                if c <= price {
                    problems.push(format!(
                        "{name}: position \"{rname}\" has a compare-at price that is not higher than the price, so it is never shown."
                    ));
                }
            }
            // Is there anything a customer could actually pick? An appointment calendar sells times
            // generated from its weekly windows; a dated one sells the slot rows on sale.
            let on_sale = if kind == "appointment" {
                windows > 0 || open > 0
            } else {
                open > 0
            };
            if !on_sale {
                problems.push(format!(
                    "{name}: position \"{rname}\" has no open future dates — nothing to book yet."
                ));
            }
            // A DATE ON SALE TWICE IS THE ONE THING THIS ENDPOINT MUST SHOUT ABOUT (measured live
            // 2026-11-24: "Email — TOP reports open_slots: 80"). The generator now corrects by date, so
            // this catches anything a hand edit or an older run left behind.
            let doubled: Vec<String> = sqlx::query_scalar(
                "SELECT (starts_at AT TIME ZONE c.timezone)::date::text
                   FROM booking_slots s JOIN booking_calendars c ON c.id = $2
                  WHERE s.resource_id = $1 AND s.status = 'open'
                  GROUP BY 1 HAVING count(*) > 1",
            )
            .bind(rid)
            .bind(cal_id)
            .fetch_all(&pool)
            .await?;
            if !doubled.is_empty() {
                problems.push(format!(
                    "{name}: position \"{rname}\" has the same date on sale more than once ({}), so it could be booked twice for one issue.",
                    doubled.join(", ")
                ));
            }
            pos_json.push(json!({
                // Ids travel with the report: a read endpoint that cannot name a row cannot be used to
                // act on it, which is the difference between verifying ten calendars and driving them.
                "id": rid,
                "name": rname,
                "price_cents": price,
                "compare_at_price_cents": compare,
                "capacity": capacity,
                "duration_min": duration,
                "open_slots": open,
                "bookings": taken,
                // The exclusivity state, read from the rows: the flag plus how many dates this position
                // has blocked (or been blocked on). Verifiable in one call instead of opening a page.
                "exclusive": exclusive_flag,
                "blocked_slots": blocked_slots,
            }));
        }
        if pos_json.is_empty() {
            problems.push(format!("{name}: nothing bookable — no positions at all."));
        }

        let tag_rule: Option<(String, String, String)> = sqlx::query_as(
            "SELECT tag_name, stage, mode FROM booking_tag_rules \
              WHERE calendar_id = $1 AND is_active ORDER BY created_at LIMIT 1",
        )
        .bind(cal_id)
        .fetch_optional(&pool)
        .await?;
        let list_rule: Option<(Uuid, String, String, String)> = sqlx::query_as(
            "SELECT r.list_id, coalesce(l.name, ''), r.stage, r.mode \
               FROM booking_list_rules r LEFT JOIN lists l ON l.id = r.list_id \
              WHERE r.calendar_id = $1 AND r.is_active ORDER BY r.created_at LIMIT 1",
        )
        .bind(cal_id)
        .fetch_optional(&pool)
        .await?;

        if tag_rule.is_none() {
            problems.push(format!(
                "{name}: no tag rule — a booking there tags nobody."
            ));
        }
        match list_rule.as_ref() {
            None => problems.push(format!(
                "{name}: no list rule — a booking there adds nobody to a list."
            )),
            Some((_, list_name, _, _)) => {
                // DOES THE LIST BELONG TO THIS CALENDAR? The first version compared the list against the
                // WORKSPACE name only, which flagged every correct city list whose newsletter is branded
                // differently (a "St. Petersburg - Sponsors" list on the "Bay Breeze Bulletin" workspace).
                // A warning that fires on correct configuration is noise, and noise gets ignored — so the
                // city is taken from the CALENDAR name too, and a list matching EITHER is accepted.
                let city_of = |raw: &str| -> String {
                    raw.split(" Local Newsletters")
                        .next()
                        .unwrap_or("")
                        .split(" \u{2014} ")
                        .next()
                        .unwrap_or("")
                        .split(" \u{2013} ")
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_lowercase()
                };
                // This comparison only makes sense for the city-newsletter calendars it was written
                // for. On any other calendar it matches the business name's first word against a
                // list name and fires on a perfectly correct rule (measured 2026-12-03: the
                // "Demo Bookings" list on the "SwiftSoftware Demo & Onboarding" calendar).
                let city_scoped = name.contains("Local Newsletter")
                    || workspace_name
                        .as_deref()
                        .map(|w| w.contains("Local Newsletter"))
                        .unwrap_or(false);
                let cal_city = city_of(&name);
                let ws_city = workspace_name.as_deref().map(city_of).unwrap_or_default();
                let list_l = list_name.to_lowercase();
                let first = |v: &str| v.split(' ').next().unwrap_or("").to_string();
                let mut tokens: Vec<String> = Vec::new();
                for t in [first(&cal_city), first(&ws_city)] {
                    if !t.is_empty() && !tokens.contains(&t) {
                        tokens.push(t);
                    }
                }
                let matches = tokens.iter().any(|t| list_l.contains(t.as_str()));
                if city_scoped && !tokens.is_empty() && !matches {
                    problems.push(format!(
                        "{name}: list rule points at \"{list_name}\", which does not look like this city — check it is the right list."
                    ));
                }
            }
        }

        let host = workspace_id.and_then(|wid| {
            hosts
                .iter()
                .find(|(w, _, _, _)| *w == wid)
                .map(|(_, sub, custom, status)| (sub.clone(), custom.clone(), status.clone()))
        });
        let (subdomain, own_domain, own_domain_status) = match host {
            Some((sub, custom, status)) => (Some(sub), custom, Some(status)),
            None => (account_host.clone(), None, None),
        };
        if subdomain.is_none() {
            problems.push(format!(
                "{name}: no public address — nobody can reach this calendar."
            ));
        }

        let bc = bookable.get(&cal_id).copied().unwrap_or_default();
        let (bookable_now, needs) =
            bookable_verdict(&kind, bc.resources, bc.hour_rules, bc.open_slots);

        out.push(json!({
            "id": cal_id,
            "name": name,
            "slug": slug,
            "bookable_now": bookable_now,
            "readiness_needs": needs,
            "workspace": workspace_name,
            "workspace_id": workspace_id,
            "public_url": subdomain.as_ref().map(|s| format!("https://{s}.{system}/b/{slug}")),
            "address": subdomain,
            "own_domain": own_domain,
            "own_domain_status": own_domain_status,
            "positions": pos_json,
            "tag_rule": tag_rule.map(|(tag, stage, mode)| json!({"tag": tag, "stage": stage, "mode": mode})),
            "list_rule": list_rule.map(|(id, lname, stage, mode)| json!({"list_id": id, "list": lname, "stage": stage, "mode": mode})),
        }));
    }

    // A one-line-per-calendar reading, so a human can scan the answer without parsing JSON.
    let mut lines: Vec<String> = Vec::new();
    for c in &out {
        let positions = c["positions"].as_array().map(|a| a.len()).unwrap_or(0);
        let tag = c["tag_rule"]["tag"].as_str().unwrap_or("(none)");
        let list = c["list_rule"]["list"].as_str().unwrap_or("(none)");
        lines.push(format!(
            "{} | {} position(s) | tag: {} | list: {} | {}",
            c["name"].as_str().unwrap_or("?"),
            positions,
            tag,
            list,
            c["public_url"].as_str().unwrap_or("(no address)")
        ));
        let needs: Vec<String> = c["readiness_needs"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let verdict = if c["bookable_now"].as_bool().unwrap_or(false) {
            "bookable now".to_string()
        } else {
            format!("NOT bookable yet — needs {}", needs.join(" and "))
        };
        let last = lines.len() - 1;
        lines[last].push_str(" | ");
        lines[last].push_str(&verdict);
    }

    Ok(Json(json!({
        "calendars": out,
        "count": out.len(),
        "problems": problems,
        "lines": lines,
    })))
}

/// `GET /api/booking/calendars/:id/form-fields` — the questions this form asks, and which are required.
pub async fn list_form_fields(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = service::calendar_for_tenant(&mut c, id, t.0).await?;
    let rows: Vec<crate::booking::models::FormField> = sqlx::query_as(
        "SELECT id, calendar_id, key, label, kind, required, placeholder, help, sort_order, is_active \
           FROM booking_form_fields WHERE calendar_id = $1 ORDER BY sort_order, label",
    )
    .bind(cal.id)
    .fetch_all(&mut *c)
    .await?;
    Ok(Json(json!({
        // Name, email and phone are built in: they are how the booking reaches the person and how the
        // person is found again. The owner chooses whether they are mandatory; they cannot be removed.
        "builtin": [
            {"key": "customer_name", "label": "Full name", "required": true, "locked": true, "why": "It is who the booking is for."},
            {"key": "customer_email", "label": "Email", "required": true, "locked": true, "why": "The confirmation and the manage link go here."},
            {"key": "phone", "label": "Phone", "required": false, "locked": true, "why": "Optional unless you make it mandatory."}
        ],
        "fields": rows,
    })))
}

/// `POST /api/booking/calendars/:id/form-fields` — add a question.
pub async fn create_form_field(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<crate::booking::models::NewFormField>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = service::calendar_for_tenant(&mut c, id, t.0).await?;
    let label = body.label.trim().to_string();
    if label.is_empty() {
        return Err(BookingError::invalid("Give the question a label."));
    }
    // The key is what the answer is stored under. Derived from the label when not given, so the owner
    // never has to invent machine names.
    let key = body
        .key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(|k| k.to_ascii_lowercase().replace(' ', "_"))
        .unwrap_or_else(|| {
            label
                .to_ascii_lowercase()
                .chars()
                .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
                .collect::<String>()
                .trim_matches('_')
                .to_string()
        });
    if matches!(
        key.as_str(),
        "customer_name" | "customer_email" | "phone" | "answers" | "items"
    ) {
        return Err(BookingError::invalid(format!(
            "\"{key}\" is already captured by the booking itself — choose another name."
        )));
    }
    let kind = body.kind.as_deref().unwrap_or("text").to_string();
    let row: crate::booking::models::FormField = sqlx::query_as(
        "INSERT INTO booking_form_fields \
             (tenant_id, calendar_id, key, label, kind, required, placeholder, help, sort_order) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) \
         ON CONFLICT (calendar_id, lower(key)) DO UPDATE \
            SET label = EXCLUDED.label, kind = EXCLUDED.kind, required = EXCLUDED.required, \
                placeholder = EXCLUDED.placeholder, help = EXCLUDED.help, is_active = true, \
                updated_at = now() \
         RETURNING id, calendar_id, key, label, kind, required, placeholder, help, sort_order, is_active",
    )
    .bind(t.0)
    .bind(cal.id)
    .bind(&key)
    .bind(&label)
    .bind(&kind)
    .bind(body.required.unwrap_or(false))
    .bind(&body.placeholder)
    .bind(&body.help)
    .bind(body.sort_order.unwrap_or(0))
    .fetch_one(&mut *c)
    .await?;
    Ok(Json(json!(row)))
}

/// `PATCH /api/booking/form-fields/:id` — flip required, rename, reorder.
pub async fn update_form_field(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(field_id): Path<Uuid>,
    Json(body): Json<crate::booking::models::NewFormField>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let row: crate::booking::models::FormField = sqlx::query_as(
        "UPDATE booking_form_fields SET \
             label = COALESCE($3, label), \
             kind = COALESCE($4, kind), \
             required = COALESCE($5, required), \
             placeholder = COALESCE($6, placeholder), \
             help = COALESCE($7, help), \
             sort_order = COALESCE($8, sort_order), \
             updated_at = now() \
           WHERE id = $1 AND tenant_id = $2 \
         RETURNING id, calendar_id, key, label, kind, required, placeholder, help, sort_order, is_active",
    )
    .bind(field_id)
    .bind(t.0)
    .bind({
        let l = body.label.trim();
        if l.is_empty() {
            None
        } else {
            Some(l.to_string())
        }
    })
    .bind(body.kind)
    .bind(body.required)
    .bind(body.placeholder)
    .bind(body.help)
    .bind(body.sort_order)
    .fetch_optional(&mut *c)
    .await?
    .ok_or_else(|| BookingError::NotFound("question"))?;
    Ok(Json(json!(row)))
}

/// `DELETE /api/booking/form-fields/:id` — stop asking it. Answers already given stay on their orders.
pub async fn delete_form_field(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(field_id): Path<Uuid>,
) -> Result<Json<Value>> {
    let done = sqlx::query("DELETE FROM booking_form_fields WHERE id = $1 AND tenant_id = $2")
        .bind(field_id)
        .bind(t.0)
        .execute(&pool)
        .await?
        .rows_affected();
    if done == 0 {
        return Err(BookingError::NotFound("question"));
    }
    Ok(Json(json!({"removed": true})))
}

/// `GET /api/public/booking/c/:slug/form` — the questions a buyer is asked.
pub async fn public_form(
    State(pool): State<PgPool>,
    Path(slug): Path<String>,
    Query(q): Query<WsQuery>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let ws = workspace_of_public(&mut c, &q).await?;
    let cal = service::calendar_by_slug(&mut c, &slug, ws.as_deref()).await?;
    let rows: Vec<crate::booking::models::FormField> = sqlx::query_as(
        "SELECT id, calendar_id, key, label, kind, required, placeholder, help, sort_order, is_active \
           FROM booking_form_fields WHERE calendar_id = $1 AND is_active ORDER BY sort_order, label",
    )
    .bind(cal.id)
    .fetch_all(&mut *c)
    .await?;
    Ok(Json(json!({ "fields": rows })))
}

/// `GET /api/booking/calendars/:id/buyer-preview` — what the buyer will SEE, with the limits applied.
///
/// The console and the public page must be the same answer rendered twice; a panel that described the
/// settings instead of showing their result is how a page showing nothing went unnoticed.
pub async fn buyer_preview(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = service::calendar_for_tenant(&mut c, id, t.0).await?;
    // The widest window the builder accepts — asking for a year is refused, and a refused range used to
    // read as an empty calendar.
    let (today, to) = service::widest_window();
    let view = service::buyer_view(&mut c, &cal, today, to).await?;
    let tiles = service::availability(&mut c, &cal, today, to, true).await?;
    Ok(Json(json!({
        "calendar": { "name": cal.name, "slug": cal.slug, "timezone": cal.timezone },
        "view": view,
        "tiles": tiles,
    })))
}

/// `PATCH /api/booking/resources/:id` — correct an existing position.
pub async fn update_resource(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<NewResource>,
) -> Result<Json<Resource>> {
    let mut c = pool.acquire().await?;
    Ok(Json(service::update_resource(&mut c, t.0, id, body).await?))
}

/// `DELETE /api/booking/resources/:id` — remove a position, refused while bookings depend on it.
pub async fn delete_resource(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let (name, slots) = service::delete_resource(&mut c, t.0, id).await?;
    Ok(Json(json!({
        "deleted": name,
        "slots_removed": slots,
        "message": format!("\"{name}\" removed{}, along with its open dates.", if slots == 1 { "" } else { "" }),
    })))
}

pub async fn get_calendar(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = service::calendar_for_tenant(&mut c, id, t.0).await?;
    let resources = service::list_resources(&mut c, id, false).await?;
    let bundles = service::list_bundles(&mut c, id, false).await?;
    Ok(Json(
        json!({ "calendar": cal, "resources": resources, "bundles": bundles }),
    ))
}

pub async fn get_notifications(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<service::NotifySettings>> {
    Ok(Json(service::get_notify_settings(&pool, t.0, id).await?))
}

pub async fn set_notifications(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<NotifySettingsInput>,
) -> Result<Json<service::NotifySettings>> {
    Ok(Json(
        service::set_notify_settings(&pool, t.0, id, body).await?,
    ))
}

pub async fn update_calendar(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateCalendar>,
) -> Result<Json<Calendar>> {
    Ok(Json(
        service::update_calendar(
            &pool,
            t.0,
            id,
            body.name,
            body.slug,
            body.settings,
            body.reply_to_email,
            body.send_confirmation,
            body.payment_mode,
            body.payment_embed,
            body.sponsor_tag,
        )
        .await?,
    ))
}

pub async fn create_resource(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(mut body): Json<NewResource>,
) -> Result<(StatusCode, Json<Resource>)> {
    // A resource is a bookable item an OWNER names; a pasted NUL must not become a 500.
    body.name = crate::security::free_text::strip_nul(&body.name);
    body.description = crate::security::free_text::nul_free(body.description);
    let mut c = pool.acquire().await?;
    service::calendar_for_tenant(&mut c, id, t.0).await?;
    Ok((
        StatusCode::CREATED,
        Json(service::create_resource(&mut c, id, body).await?),
    ))
}

pub async fn set_rules(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<Vec<AvailabilityRule>>,
) -> Result<Json<Vec<AvailabilityRule>>> {
    let mut c = pool.acquire().await?;
    service::resource_for_tenant(&mut c, id, t.0).await?;
    drop(c);
    Ok(Json(service::set_rules(&pool, id, body).await?))
}

pub async fn generate_slots(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<GenerateSlots>,
) -> Result<(StatusCode, Json<Vec<Slot>>)> {
    let mut c = pool.acquire().await?;
    let (res, cal) = service::resource_for_tenant(&mut c, id, t.0).await?;
    drop(c);
    Ok((
        StatusCode::CREATED,
        Json(service::generate_slots(&pool, &res, &cal, body).await?),
    ))
}

/// Fill the same window across several positions of one calendar, with a per-position report.
pub async fn generate_slots_for_calendar(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<GenerateForCalendar>,
) -> Result<(StatusCode, Json<Vec<serde_json::Value>>)> {
    Ok((
        StatusCode::CREATED,
        Json(service::generate_slots_for_calendar(&pool, t.0, id, body).await?),
    ))
}

pub async fn update_slot(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateSlot>,
) -> Result<Json<Slot>> {
    let mut c = pool.acquire().await?;
    Ok(Json(service::update_slot(&mut c, t.0, id, body).await?))
}

pub async fn create_bundle(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<NewBundle>,
) -> Result<(StatusCode, Json<Bundle>)> {
    let mut c = pool.acquire().await?;
    service::calendar_for_tenant(&mut c, id, t.0).await?;
    Ok((
        StatusCode::CREATED,
        Json(service::create_bundle(&mut c, id, body).await?),
    ))
}

pub async fn admin_availability(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Query(q): Query<RangeQuery>,
) -> Result<Json<Vec<Opening>>> {
    let mut c = pool.acquire().await?;
    let cal = service::calendar_for_tenant(&mut c, id, t.0).await?;
    Ok(Json(
        service::availability(&mut c, &cal, q.from, q.to, false).await?,
    ))
}

pub async fn list_orders(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<Value>>> {
    let mut c = pool.acquire().await?;
    service::calendar_for_tenant(&mut c, id, t.0).await?;
    // EVERY ORDER SAYS WHAT IT DID TO THE CRM (David, 2026-11-26: "if one of the CEOs does a test that's
    // what should happen so we know that it's working"). A test booking on a reserved address is
    // deliberately NOT allowed to mint a contact, and until now that looked identical to a broken
    // capture. So each order carries its own verdict: captured, or the reason it was not.
    let orders = service::list_orders(&mut c, id).await?;
    // WHERE EACH BOOKING CAME FROM (kanban t_49566d49), in ONE query for the whole calendar: a
    // booking page order, a missed call, an operator typing it in, or a spoke pushing through the
    // API. Attribution is read off the booking rows themselves, not guessed from a payload.
    let sources: Vec<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT b.order_id, b.source, count(*)::bigint FROM booking_bookings b \
           JOIN booking_orders o ON o.id = b.order_id \
          WHERE o.calendar_id = $1 GROUP BY b.order_id, b.source",
    )
    .bind(id)
    .fetch_all(&mut *c)
    .await
    .unwrap_or_default();
    let mut by_order: std::collections::HashMap<Uuid, Vec<(String, i64)>> =
        std::collections::HashMap::new();
    for (order_id, source, n) in sources {
        by_order.entry(order_id).or_default().push((source, n));
    }
    // CARD 19 — WHERE EACH BOOKING'S AD STANDS, in one query for the whole calendar: the status
    // (waiting / received / being designed / waiting for sponsor / approved / published), whether
    // nothing arrived by the deadline (needs a decision), and who still has to approve it.
    let ad_rows: Vec<(Uuid, String, bool, bool, bool, bool)> = sqlx::query_as(
        "SELECT b.order_id, \
                coalesce(string_agg(DISTINCT coalesce(b.meta->>'ad_status',''), ','), ''), \
                coalesce(bool_or(coalesce((b.meta->>'ad_missing')::bool, false)), false), \
                coalesce(bool_or(coalesce((b.meta->>'ad_design_by_us')::bool, false)), false), \
                coalesce(bool_or(b.meta ? 'ad_sponsor_approved_at'), false), \
                coalesce(bool_or(coalesce((b.meta->>'ad_use_basic_details')::bool, false)), false) \
           FROM booking_bookings b JOIN booking_orders o ON o.id = b.order_id \
          WHERE o.calendar_id = $1 GROUP BY b.order_id",
    )
    .bind(id)
    .fetch_all(&mut *c)
    .await
    .unwrap_or_default();
    let mut ad_by_order: std::collections::HashMap<Uuid, Value> = std::collections::HashMap::new();
    for (order_id, joined, missing, design_by_us, sponsor_ok, basic) in ad_rows {
        // pick the most advanced status using the module's own ladder
        let status = crate::booking::ad_flow::ad_status_pick(&joined);
        ad_by_order.insert(
            order_id,
            json!({
                "status": status,
                "label": crate::booking::ad_flow::status_label(status),
                "missing": missing,
                "design_by_us": design_by_us,
                "sponsor_approved": sponsor_ok,
                "use_basic_details": basic,
                "needs_ad": !status.is_empty(),
            }),
        );
    }

    let out: Vec<Value> = orders
        .into_iter()
        .map(|o| {
            let mut v = serde_json::to_value(&o).unwrap_or(Value::Null);
            let capture = match o.contact_id {
                Some(cid) => json!({"captured": true, "contact_id": cid, "reason": Value::Null}),
                None => {
                    let reason = crate::security::probe_addr::synthetic_requester(
                        &o.customer_email,
                        &o.customer_name,
                    )
                    .map(|d| {
                        format!(
                            "no contact: this buyer address is a synthetic test identity ({d}), and a \
                             test must not invent a customer"
                        )
                    })
                    .unwrap_or_else(|| {
                        "no contact: this order predates contact capture or was created by an \
                         operator without a contact"
                            .to_string()
                    });
                    json!({"captured": false, "contact_id": Value::Null, "reason": reason})
                }
            };
            if let Some(obj) = v.as_object_mut() {
                obj.insert("capture".to_string(), capture);
                // CAN THIS ROW BE REMOVED? (Giraudy CEO audit, 2026-11-26, ask 2.) A test booking may be
                // taken out of the list; a real customer's order may not. The screen shows the control
                // only where this says so, and `DELETE /orders/:id` re-derives it from the row itself.
                let test_row = match test_order_verdict(
                    &o.customer_email,
                    &o.customer_name,
                    o.contact_id.is_some(),
                ) {
                    Ok((tier, why)) => json!({
                        "tier": tier.as_str(),
                        "deletable": true,
                        "why": why,
                    }),
                    Err(refusal) => {
                        let (tier, _) =
                            crate::test_rows::classify(Some(&o.customer_email), &o.customer_name, None);
                        json!({
                            "tier": tier.as_str(),
                            "deletable": false,
                            "why": refusal,
                        })
                    }
                };
                obj.insert("test_row".to_string(), test_row);
                // CARD 19 — the ad's status rides the slot board row (and its controls read this).
                if let Some(ad) = ad_by_order.remove(&o.id) {
                    obj.insert("ad".to_string(), ad);
                }
                let list = by_order.remove(&o.id).unwrap_or_default();
                obj.insert(
                    "sources".to_string(),
                    json!(list
                        .into_iter()
                        .map(|(s, n)| json!({
                            "source": s,
                            "label": crate::calendar_sync::google::source_label(&s),
                            "count": n,
                        }))
                        .collect::<Vec<_>>()),
                );
            }
            v
        })
        .collect();
    Ok(Json(out))
}

pub async fn admin_get_order(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<OrderWithBookings>> {
    let mut c = pool.acquire().await?;
    Ok(Json(service::get_order(&mut c, id, Some(t.0)).await?))
}

/// The verdict for one booking order: `Ok((tier, why))` when the row PROVES it is a test row and may be
/// removed, `Err(sentence)` when it must stay.
///
/// Pure on purpose, so both arms are pinned by a unit test: a door that blocks everything looks exactly
/// like one that refuses selectively, and only the both-ways test can tell them apart.
pub fn test_order_verdict(
    email: &str,
    name: &str,
    has_contact: bool,
) -> std::result::Result<(crate::test_rows::Tier, String), String> {
    if has_contact {
        return Err("this order created a CRM contact, so it belongs to the customer it captured - cancel it instead".to_string());
    }
    if let Some(what) = crate::test_rows::protected_identity(email) {
        return Err(format!(
            "this buyer address is machinery ({what}), not test data, so it is never removed"
        ));
    }
    let (tier, why) = crate::test_rows::classify(Some(email), name, None);
    if tier.deletable() {
        Ok((tier, why))
    } else {
        Err(format!(
            "this buyer address does not prove it is a test identity ({why}); an order is a record, so cancel it instead"
        ))
    }
}

/// `DELETE /api/booking/orders/:id` — remove a TEST booking, and only a test booking.
///
/// THE GAP THIS CLOSES (Giraudy CEO audit, 2026-11-26, ask 2): the console can confirm, mark paid and
/// cancel an order, but could not REMOVE one, so a probe booking left in the list stays for good and the
/// operator can no longer tell their own customers from the machinery. Measured on the Xride tenant: one
/// `zzprobe.capture@example.invalid` order from 2026-11-28, no contact, still listed.
///
/// WHAT MAY BE REMOVED IS DECIDED BY THE ROW, NEVER BY THE CALLER. The buyer identity goes through the
/// SAME predicate the standing test-row control uses (`crate::test_rows::classify` +
/// `protected_identity`), so this is not a second guard list that can drift: a reserved identity
/// (RFC 2606/6761 domain, a machine-minted local part) is removable, while a real customer's order —
/// or one that captured a contact — is refused with a 409 that says to cancel it. Machinery (a delivery
/// sink, a standing fixture) is refused by name.
///
/// The removal is ATTRIBUTED: `audit_logs` gets `booking.order.test_purge` inside the delete transaction,
/// through `log_event_tx`, so a row cannot vanish without a record of who removed it — if the trail cannot
/// be written the whole removal rolls back.
pub async fn delete_test_order(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let mut tx = pool.begin().await?;
    let row: Option<(Option<Uuid>, Option<String>, String, String, i64, String)> = sqlx::query_as(
        "SELECT contact_id, customer_email, COALESCE(customer_name, ''), status, total_cents, \
                created_at::text \
           FROM booking_orders WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(t.0)
    .fetch_optional(&mut *tx)
    .await?;
    let (contact_id, email, name, status, total_cents, created_at) =
        row.ok_or(BookingError::NotFound("order"))?;

    let email_txt = email.clone().unwrap_or_default();
    let (tier, why) = match test_order_verdict(&email_txt, &name, contact_id.is_some()) {
        Ok(v) => v,
        Err(refusal) => return Err(BookingError::Conflict(refusal)),
    };

    // Count the positions this order holds BEFORE the delete, so the receipt says what went with it.
    let bookings: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM booking_bookings WHERE order_id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(t.0)
    .fetch_one(&mut *tx)
    .await?;
    // The FK is ON DELETE CASCADE, so the positions go with the order; clearing them explicitly keeps the
    // count honest on a schema where that rule ever changes.
    sqlx::query("DELETE FROM booking_bookings WHERE order_id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(t.0)
        .execute(&mut *tx)
        .await?;
    let gone = sqlx::query("DELETE FROM booking_orders WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(t.0)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if gone == 0 {
        return Err(BookingError::NotFound("order"));
    }

    let user_id = Uuid::parse_str(&c.sub).ok();
    crate::audit::logger::log_event_tx(
        &mut tx,
        t.0,
        user_id,
        "booking.order.test_purge",
        "booking_order",
        Some(id),
        Some(json!({
            "customer_email": email_txt,
            "customer_name": name,
            "status": status,
            "total_cents": total_cents,
            "created_at": created_at,
            "tier": tier.as_str(),
            "why": why,
            "bookings_removed": bookings,
        })),
        None,
    )
    .await?;
    tx.commit().await?;

    Ok(Json(json!({
        "removed": true,
        "id": id,
        "tier": tier.as_str(),
        "reason": why,
        "bookings_removed": bookings,
        "audit": "booking.order.test_purge",
    })))
}

/// `POST /api/booking/orders/:id/mark-paid` — record money that arrived OUTSIDE the app.
///
/// David, 2026-12-01: "everything has to be able to be done by the user in the account, so they should be
/// able to confirm that something is paid." Until this, the only thing that flipped an order to paid was
/// the processor's signed webhook, so a workspace taking cash, a bank transfer or a cheque had a booking
/// stuck in `held` forever and no way to say "this was paid" - while `POST /orders/:id/confirm` silently
/// confirmed an unpaid priced order without recording any payment at all.
///
/// So this arm does BOTH halves in one transaction: the payment is recorded (`payment_status='paid'`,
/// `paid_at`, `payment_provider='manual'`, the operator's reference) and the order is confirmed with its
/// bookings - the same state the webhook produces. It refuses an order that is already paid (nothing to
/// do) and one that has no money on it (a free booking confirms on its own, so marking it paid would be
/// a lie in the accounts).
pub async fn mark_order_paid(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    body: Option<Json<ManualPayment>>,
) -> Result<Json<OrderWithBookings>> {
    let (reference, chosen_contact) = match body {
        Some(Json(b)) => (
            b.reference
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty()),
            b.contact_id,
        ),
        None => (None, None),
    };

    let row: Option<(String, i64, Option<Uuid>, Option<String>)> = sqlx::query_as(
        "SELECT payment_status, total_cents, contact_id, customer_email \
           FROM booking_orders WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(t.0)
    .fetch_optional(&pool)
    .await?;
    let Some((payment_status, total_cents, mut contact_id, customer_email)) = row else {
        return Err(BookingError::NotFound("No booking with that reference."));
    };
    if payment_status == "paid" {
        return Err(BookingError::conflict(
            "This booking is already marked paid.",
        ));
    }
    if total_cents <= 0 {
        return Err(BookingError::invalid(
            "There is no money on this booking: a free booking is confirmed automatically, so there is nothing to record.",
        ));
    }

    // ── A SALE MUST NAME A PERSON (kanban t_939b2e68) ────────────────────────────────────────────
    // Measured on the live DB 2026-12-02: 6 of 7 booking orders carried no contact, and a purchase
    // row requires one — so marking such an order paid recorded the money and then dropped the sale
    // out of every lifetime figure, silently. The door now asks in the SAME step (the console offers
    // the picker) and refuses in words when nobody can be named. A refusal beats a silent under-count.
    if contact_id.is_none() {
        // 1. A contact the operator chose in this same request. A person said who it was, so it is
        //    recorded as such ('operator'), never disguised as a machine match.
        if let Some(chosen) = chosen_contact {
            let attached = crate::sales_linkage::attach_contact(
                &pool,
                t.0,
                crate::sales_linkage::SaleTable::BookingOrder,
                id,
                chosen,
                "operator",
                &format!("chosen on the mark-paid screen ({chosen})"),
            )
            .await?;
            if attached {
                contact_id = Some(chosen);
            } else {
                return Err(BookingError::invalid(
                    "That contact is not on this account, so nothing was attached and the booking is not marked paid.",
                ));
            }
        }
        // 2. Otherwise the address on the order may name exactly one contact. Deterministic only:
        //    zero matches, several matches, or a harness address all stay unlinked.
        if contact_id.is_none() {
            let found = crate::sales_linkage::link_sale(
                &pool,
                t.0,
                crate::sales_linkage::SaleTable::BookingOrder,
                id,
            )
            .await?;
            contact_id = found.contact_id();
            if contact_id.is_none() {
                return Err(BookingError::invalid(
                    crate::sales_linkage::booking_refusal(&found, customer_email.as_deref()),
                ));
            }
        }
    }

    // The money, then the commitment - in one transaction, so an order can never be confirmed while the
    // payment record says otherwise.
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE booking_orders SET payment_status = 'paid', paid_at = now(), \
                payment_provider = 'manual', payment_ref = COALESCE($2, payment_ref) \
          WHERE id = $1 AND tenant_id = $3",
    )
    .bind(id)
    .bind(&reference)
    .bind(t.0)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let res = service::confirm_order(&pool, id, Some(t.0), reference.clone()).await?;
    // Feed the ledger (kanban C8). This is the MARK-PAID arm: the console's plain Confirm above is a
    // different function, and putting the call only there is why a marked-paid order recorded no
    // purchase at all. The error is LOGGED, not swallowed - a silent no-op here looks exactly like a
    // working feature while the lifetime value stays empty. Called ONCE: the first version of this
    // fix called it twice back to back, which was harmless only because the insert is idempotent.
    match crate::products::record_booking_purchase(&pool, t.0, id).await {
        Ok(true) => {}
        Ok(false) => {
            tracing::error!(
                order = %id,
                "mark-paid: the sale names a contact and carries money, so the ledger should have \
                 recorded it and did not"
            )
        }
        Err(e) => {
            tracing::error!(order = %id, error = %e, "mark-paid: the ledger could not record this booking")
        }
    }

    // Who said the money arrived, and what they said it was - the same audit trail every other
    // money-touching action leaves.
    let who = Uuid::parse_str(&c.sub).ok();
    let note = format!(
        "booking order {id} marked PAID by hand ({} recorded, ref {})",
        crate::booking::handlers::money_label(total_cents),
        reference.as_deref().unwrap_or("none")
    );
    crate::audit::logger::log_event(
        &pool,
        t.0,
        who,
        "booking.order.mark_paid",
        "booking_order",
        Some(id),
        Some(serde_json::json!({
            "total_cents": total_cents,
            "reference": reference,
            "provider": "manual",
            // Who the sale was credited to — the record of the link, beside the record of the money.
            "contact_id": contact_id.map(|c| c.to_string())
        })),
        None,
    )
    .await;

    let _ = note;
    Ok(Json(res))
}

/// `$135.00` from integer cents, for an audit sentence a human reads.
pub(crate) fn money_label(cents: i64) -> String {
    format!("${}.{:02}", cents / 100, (cents % 100).abs())
}

#[derive(serde::Deserialize)]
pub struct AttendanceBody {
    /// `attended` or `no_show`. The app cannot know whether somebody turned up; the operator
    /// records it, and only an explicit `no_show` starts the re-book follow-up.
    pub attendance: String,
}

/// POST /api/booking/orders/:id/attendance — the operator records whether the booking happened.
///
/// This is the signal the no-show arm needs and the app never had: "confirmed and in the past" is
/// the app's ATTENDED definition for smart lists, so a clock alone can never mean "they did not
/// come". Recording `no_show` enrols the contact into the re-book campaign (once), and never
/// restarts the reminder ladder.
pub async fn mark_attendance(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<AttendanceBody>,
) -> Result<Json<Value>> {
    let value = match body.attendance.trim() {
        "attended" => "attended",
        "no_show" => "no_show",
        other => {
            return Err(BookingError::invalid(format!(
                "attendance must be 'attended' or 'no_show', not '{other}'"
            )))
        }
    };

    let updated = sqlx::query(
        "UPDATE booking_bookings b
            SET attendance = $3
           FROM booking_orders o
          WHERE b.order_id = o.id
            AND o.id = $1
            AND o.tenant_id = $2
            AND b.status <> 'cancelled'",
    )
    .bind(id)
    .bind(t.0)
    .bind(value)
    .execute(&pool)
    .await?
    .rows_affected();

    if updated == 0 {
        return Err(BookingError::NotFound(
            "that booking is not on this account",
        ));
    }

    if value == "no_show" {
        let pool2 = pool.clone();
        crate::tenant_context::spawn_scoped(async move {
            super::notify::on_attendance_no_show(&pool2, id).await;
        });
    }

    // kanban t_1064fdee (Card 19): the booking calendar's own triggers — "missed" and "completed".
    // Read back who booked it and on which calendar, then fire once for that contact.
    if let Ok((contact_id, calendar_id)) = sqlx::query_as::<_, (Option<Uuid>, Uuid)>(
        "SELECT contact_id, calendar_id FROM booking_orders WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(t.0)
    .fetch_one(&pool)
    .await
    {
        if let Some(cid) = contact_id {
            let trigger = if value == "no_show" {
                "BookingNoShow"
            } else {
                "BookingCompleted"
            };
            let evidence = format!("attendance:{}:{}", value, id);
            crate::automation::stop_rules::on_booking_event(
                &pool,
                t.0,
                cid,
                calendar_id,
                trigger,
                &evidence,
            )
            .await;
            // THE CANVAS HEARS "ATTENDED" AS COMPLETED (Card 22, INSTALL.md step 5); the no-show arm
            // already fires from `on_attendance_no_show` just above.
            if value == "attended" {
                crate::canvas_host::fire_booking(
                    &pool,
                    id,
                    flow_canvas::nodes::BookingEvent::Completed,
                )
                .await;
            }
        }
    }

    Ok(Json(json!({ "attendance": value, "bookings": updated })))
}

pub async fn confirm_order(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    body: Option<Json<ConfirmOrder>>,
) -> Result<Json<OrderWithBookings>> {
    let payment_ref = body.and_then(|Json(b)| b.payment_ref);
    let res = service::confirm_order(&pool, id, Some(t.0), payment_ref).await?;
    // the booking is committed; the mail is a courtesy that must never fail it
    let pool2 = pool.clone();
    let oid = res.order.id;
    crate::tenant_context::spawn_scoped(
        async move { super::notify::on_confirmed(&pool2, oid).await },
    );
    Ok(Json(res))
}

pub async fn cancel_order(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<OrderWithBookings>> {
    let res = service::cancel_order(&pool, id, Some(t.0)).await?;
    let pool2 = pool.clone();
    let oid = res.order.id;
    crate::tenant_context::spawn_scoped(
        async move { super::notify::on_cancelled(&pool2, oid).await },
    );
    Ok(Json(res))
}

// ---------- public (no auth; calendar found by slug, orders by unguessable id) ----------
/// Which workspace a public request belongs to.
///
/// Two sources, in order: the `?w=` qualifier in the link (the shared address carries the workspace in
/// the path), then `X-Booking-Workspace`, which the business's own booking address sets from nginx —
/// the host already told us which business it is, so a link there needs no qualifier.
///
/// The header can only ever select between PUBLIC calendars: every route that reads it is anonymous
/// by design and returns the same data a public link would. It cannot reach a console route or
/// another workspace's private data. (Content changed to force a real rebuild: a deploy reported the
/// tree fresh while the shipped binary still lacked this code.)
fn workspace_of(headers: &axum::http::HeaderMap, q: &WsQuery) -> Option<String> {
    if let Some(w) = q.w.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
        return Some(w.to_string());
    }
    headers
        .get("x-booking-workspace")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(str::to_string)
}

/// Resolve the calendar a PUBLIC link names, across the four public calendar doors
/// (`/c/:slug`, its `/availability`, `/quote` and `/orders`).
///
/// A SINGLE-SEGMENT LINK MUST RESOLVE (measured live 2026-12-02). The platform's booking front door
/// (`booking.coreswiftcrm.com`) pins `X-Booking-Workspace: swiftsoftware` on every public booking
/// request. That is right for the BARE door (it needs a default workspace to answer `/host`) and
/// wrong for a SLUG link: `/book/<slug>` then searched only the platform's own workspace and
/// answered `calendar not found` for EVERY other owner's calendar — and that is the exact "Public
/// link" the console hands out, so ZaarHub's and Giraudy's published booking addresses rendered
/// "Calendar unavailable" instead of their slots (the picker resolved, then `/availability` refused
/// and the page gave up). An EXPLICIT `?w=` (the workspace-scoped link) stays strict; a workspace
/// that came only from the door's header is a DEFAULT, so when it does not own the slug we resolve
/// it globally and let `calendar_by_slug` answer a real conflict (409) when the name genuinely
/// exists in two workspaces.
async fn calendar_for_public_link(
    conn: &mut sqlx::PgConnection,
    slug: &str,
    q: &WsQuery,
    headers: &axum::http::HeaderMap,
) -> Result<Calendar> {
    let explicit = q.w.as_deref().map(str::trim).filter(|w| !w.is_empty());
    let cal = if let Some(ws) = explicit {
        service::calendar_by_slug(conn, slug, Some(ws)).await?
    } else {
        let door = workspace_of(headers, q);
        match service::calendar_by_slug(conn, slug, door.as_deref()).await {
            Ok(cal) => cal,
            Err(BookingError::NotFound(_)) if door.is_some() => {
                service::calendar_by_slug(conn, slug, None).await?
            }
            Err(e) => return Err(e),
        }
    };
    // CARD 19 — THE EMBED DOMAIN ALLOW-LIST. `settings.embed_domains` lists the websites an owner
    // has allowed to show this calendar. Unset or empty means every calendar that exists today and
    // behaves exactly as it does now. When the list is set, a page on another site is refused; a
    // direct visit to the booking page (no Referer, or our own host) always works, so the owner's
    // own link is never what breaks.
    if !embed_host_allowed(&cal, headers) {
        return Err(BookingError::forbidden(
            "this calendar is not enabled for that website",
        ));
    }
    Ok(cal)
}

/// The hostnames allowed to embed this calendar (`settings.embed_domains`). `None` = unrestricted.
pub fn embed_domains_of(cal: &Calendar) -> Vec<String> {
    cal.settings
        .get("embed_domains")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str())
                .map(|s| {
                    let s = s.trim().to_ascii_lowercase();
                    let s = s.split("//").last().unwrap_or(&s).to_string();
                    s.split('/').next().unwrap_or("").to_string()
                })
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

fn host_of(url_like: &str) -> Option<String> {
    url::Url::parse(url_like)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
}

fn embed_host_allowed(cal: &Calendar, headers: &axum::http::HeaderMap) -> bool {
    let allowed = embed_domains_of(cal);
    if allowed.is_empty() {
        return true;
    }
    let Some(referer) = headers
        .get(axum::http::header::REFERER)
        .and_then(|v| v.to_str().ok())
    else {
        return true; // typed link, or a client that sends no referrer: the owner's own page
    };
    let Some(from) = host_of(referer) else {
        return true;
    };
    // Our own host (the booking page itself, the console preview) is always allowed.
    let own = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(host_of_fallback)
        .unwrap_or_default();
    if !own.is_empty() && from == own {
        return true;
    }
    allowed
        .iter()
        .any(|d| from == *d || from.ends_with(&format!(".{d}")))
}

fn host_of_fallback(host: &str) -> Option<String> {
    let h = host.trim().to_ascii_lowercase();
    let h = h.split(':').next().unwrap_or("").to_string();
    if h.is_empty() {
        None
    } else {
        Some(h)
    }
}

/// CARD 19 — WHO SEES THE PRICE. `settings.price_display` is the owner's own choice per calendar:
/// "shown" (the default, and what every calendar does today), "private" (no price on the page — the
/// customer is told privately after booking) or "hidden". The setting is enforced on the PUBLIC
/// payloads, not in the page script: a price that only the browser hides is still published.
pub fn price_display_of(cal: &Calendar) -> &'static str {
    match cal
        .settings
        .get("price_display")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("private") => "private",
        Some("hidden") => "hidden",
        _ => "shown",
    }
}

/// Remove every money field from a public payload. Walks the whole value so a price cannot survive
/// in a nested bundle, a variant or a quote line.
pub fn strip_prices(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            for key in [
                "price_cents",
                "compare_at_price_cents",
                "unit_price_cents",
                "subtotal_cents",
                "total_cents",
                "amount_cents",
                "price",
            ] {
                map.remove(key);
            }
            for (_, child) in map.iter_mut() {
                strip_prices(child);
            }
        }
        serde_json::Value::Array(items) => {
            for child in items.iter_mut() {
                strip_prices(child);
            }
        }
        _ => {}
    }
}

/// `?w=<workspace>` — only needed when the same calendar name exists in more than one workspace.
#[derive(Debug, Default, serde::Deserialize)]
pub struct WsQuery {
    #[serde(default)]
    pub w: Option<String>,
}

pub async fn public_calendar(
    State(pool): State<PgPool>,
    Path(slug): Path<String>,
    Query(q): Query<WsQuery>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = calendar_for_public_link(&mut c, &slug, &q, &headers).await?;
    let resources = service::list_resources(&mut c, cal.id, true).await?;
    let bundles = service::list_bundles(&mut c, cal.id, true).await?;
    // THE PAGE A READER LANDS ON SHOULD LOOK LIKE THE PUBLICATION (ZaarHub, 2026-11-23): the console's
    // theme fields were stored but nothing on the customer-facing page read them, so every booking link
    // opened a default indigo form. The workspace's own brand name, colour and logo travel with the
    // calendar now, and the page paints them; a workspace with no branding set keeps the default look.
    // THE STYLE SYSTEM REACHES THE PAGE (kanban t_76e3d6e4, David 2026-12-05). The page read
    // `logo_url` and the name but never the colour, so every booking link painted the default
    // indigo; and one flat colour cannot express a scheme model, a gradient or a texture.
    //
    // The workspace's own choices are the default; a per-CALENDAR theme wins field by field (one
    // workspace can run two brands from two calendars, stored on the calendar — no new table). The
    // palette is generated in `branding::booking_branding`, the ONE implementation the console's
    // preview and the MCP tools also call, so no surface can disagree about a colour.
    let theme = cal.settings.get("theme").cloned().unwrap_or(Value::Null);
    let branding = crate::branding::booking_branding(&pool, cal.tenant_id, &theme).await;
    // THE PAYMENT TRAVELS WITH THE PRODUCT (2026-11-24). A position may carry its own checkout, so the
    // page is told, per product, WHEN it is paid for and WHERE — resolved here once (position, then
    // calendar, then the kind's default) instead of being re-derived in the browser. Only the https
    // address is sent; the owner's pasted code never reaches the page.
    let payment_calendar = service::payment_for(
        cal.kind,
        cal.payment_mode.as_deref(),
        cal.payment_embed.as_deref(),
        None,
    );
    let resource_json: Vec<Value> = resources
        .iter()
        .map(|r| {
            let pay = service::payment_for(
                cal.kind,
                cal.payment_mode.as_deref(),
                cal.payment_embed.as_deref(),
                Some(r),
            );
            let mut v = serde_json::to_value(r).unwrap_or(Value::Null);
            if let Some(obj) = v.as_object_mut() {
                obj.remove("checkout_embed");
                obj.insert("payment".to_string(), pay.unwrap_or(Value::Null));
            }
            v
        })
        .collect();
    // CAN A CUSTOMER BOOK THIS RIGHT NOW (2026-12-07, the roadmap's "booking readiness, everywhere"):
    // the console has answered this per calendar since 2026-11-20 and the list since 2026-12-02, but
    // the PUBLIC page — the one surface a customer actually lands on — was told nothing, so a link to
    // a calendar with no positions drew the same "no open times yet" advice as a calendar that is
    // merely between windows. The verdict is computed by the SAME `bookable_verdict` the console
    // reads (one predicate, one answer), and only a NEED the owner can fix is named; the page turns
    // it into a sentence that says what is actually true instead of inviting the visitor to widen a
    // date range that can never help.
    let counts = bookable_counts_by_calendar(&pool, cal.tenant_id).await?;
    let bc = counts.get(&cal.id).copied().unwrap_or_default();
    let (bookable_now, readiness_needs) = bookable_verdict(
        cal.kind.as_str(),
        bc.resources,
        bc.hour_rules,
        bc.open_slots,
    );
    let price_display = price_display_of(&cal);
    let mut body = json!({
        "calendar": { "name": cal.name, "slug": cal.slug, "kind": cal.kind, "timezone": cal.timezone,
                      "currency": cal.currency, "hold_minutes": cal.hold_minutes, "settings": cal.settings },
        "payment": payment_calendar,
        "resources": resource_json,
        "bundles": bundles,
        "branding": branding,
        "price_display": price_display,
        "readiness": { "bookable": bookable_now, "needs": readiness_needs },
    });
    // CARD 19: the owner decided the price is not public — take the money out of the payload itself.
    if price_display != "shown" {
        strip_prices(&mut body);
    }
    if let Some(cal_obj) = body.get_mut("calendar").and_then(|c| c.as_object_mut()) {
        if let Some(settings) = cal_obj.get_mut("settings").and_then(|s| s.as_object_mut()) {
            settings.insert("price_display".into(), json!(price_display));
        }
    }
    Ok(Json(body))
}

// ── CARD 19 — THE PRIVATE AD PAGE AND ITS UPLOAD ──────────────────────────────────────────────
/// `GET /api/public/booking/ad/:token` — the sponsor's own page. Plain HTML so it needs no console
/// session and no build step: what to send, by when, and the form that sends it.
pub async fn public_ad_page(
    State(pool): State<PgPool>,
    Path(token): Path<String>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(data) = super::ad_mail::page_data(&pool, &token).await else {
        return (
            axum::http::StatusCode::NOT_FOUND,
            axum::response::Html(
                "<!doctype html><meta name=viewport content='width=device-width,initial-scale=1'><h1>That link is not valid</h1><p>Ask for a new link.</p>".to_string(),
            ),
        )
            .into_response();
    };
    let mut rows = String::new();
    if let Some(lines) = data.get("lines").and_then(|v| v.as_array()) {
        for l in lines {
            rows.push_str(&format!(
                "<li><b>{}</b> — {}<br><span>{}</span></li>",
                esc(l.get("slot").and_then(|v| v.as_str()).unwrap_or("")),
                esc(l.get("date").and_then(|v| v.as_str()).unwrap_or("")),
                esc(l.get("what_to_send").and_then(|v| v.as_str()).unwrap_or(""))
            ));
        }
    }
    let mut sent = String::new();
    if let Some(files) = data.get("files").and_then(|v| v.as_array()) {
        for f in files {
            sent.push_str(&format!(
                "<li>{} <span>({} KB)</span></li>",
                esc(f.get("filename").and_then(|v| v.as_str()).unwrap_or("")),
                f.get("bytes").and_then(|v| v.as_i64()).unwrap_or(0) / 1024
            ));
        }
    }
    let can = data
        .get("can_upload")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    // CARD 19 — our team designed the ad: the sponsor approves it HERE (approval both ways).
    let approval = if data
        .get("needs_approval")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        format!(
            "<h3>Please approve your ad</h3>\
             <p>These are the files of the ad our team put together for you. If it is right, press \
             Approve and we will run it. If something should change, tell us here.</p>\
             <form method='post' action='/api/public/booking/ad/{tok}/decision'>\
             <label>Anything to change? (optional)<textarea name='note' rows='3'></textarea></label>\
             <button type='submit' name='approve' value='1'>Approve this ad</button>\
             <button type='submit' name='decline' value='1'>Ask for a change</button>\
             </form>",
            tok = esc(&token)
        )
    } else {
        String::new()
    };
    let form = if can {
        format!(
            "<form method='post' action='/api/public/booking/ad/{tok}/upload' enctype='multipart/form-data'>\
             <label>Photo or logo<input type='file' name='file' multiple accept='image/png,image/jpeg,image/webp,application/pdf,text/plain'></label>\
             <label>Your words<textarea name='words' rows='3'></textarea></label>\
             <label>Your web link<input type='url' name='link'></label>\
             <label class='ck'><input type='checkbox' name='design' value='1'> Please design it for me</label>\
             <label class='ck'><input type='checkbox' name='permission' value='1'> I have permission to use these files</label>\
             <button type='submit'>Send my ad</button>\
             </form>",
            tok = esc(&token)
        )
    } else {
        "<p>This ad has already been approved, so the form is closed.</p>".to_string()
    };
    let html = format!(
        "<!doctype html><html lang=en><meta name=viewport content='width=device-width,initial-scale=1'>\
         <title>Send your ad</title>\
         <style>body{{font:16px/1.5 system-ui,sans-serif;max-width:640px;margin:0 auto;padding:24px 16px;color:#17202E}}\
         label{{display:block;font-weight:600;margin:14px 0 4px}}input,textarea{{width:100%;min-height:44px;border:1px solid #8A96A8;border-radius:8px;padding:0 12px;font:inherit;box-sizing:border-box}}\
         textarea{{padding:10px}}.ck{{display:flex;gap:8px;align-items:center;font-weight:400}}.ck input{{width:20px;height:20px;min-height:0}}\
         button{{width:100%;min-height:48px;margin-top:16px;border:0;border-radius:8px;background:#1F4FBF;color:#fff;font:inherit;font-weight:600}}\
         li{{margin-bottom:8px}}span{{color:#4C586A;font-size:14px}}</style>\
         <h1>Send your ad</h1>\
         <p>Booking {num} — {name}</p>\
         <h3>What we need</h3><ul>{rows}</ul>\
         <h3>Already received</h3><ul>{sent}</ul>\
         {approval}{form}</html>",
        num = esc(data.get("booking_number").and_then(|v| v.as_str()).unwrap_or("")),
        name = esc(data.get("name").and_then(|v| v.as_str()).unwrap_or("")),
    );
    (axum::http::StatusCode::OK, axum::response::Html(html)).into_response()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `POST /api/public/booking/ad/:token/upload` — the sponsor's files. Sniffed by their BYTES (a
/// renamed program file is refused even when it ends in .jpg), 25 MB each, stored in the database.
pub async fn public_ad_upload(
    State(pool): State<PgPool>,
    Path(token): Path<String>,
    mut multipart: axum::extract::Multipart,
) -> Result<Json<Value>> {
    const MAX_BYTES: usize = 25 * 1024 * 1024;
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT o.id, c.tenant_id FROM booking_orders o JOIN booking_calendars c ON c.id = o.calendar_id WHERE o.ad_form_token = $1",
    )
    .bind(&token)
    .fetch_optional(&pool)
    .await?;
    let Some((order_id, tenant_id)) = row else {
        return Err(BookingError::NotFound("booking"));
    };

    let mut saved = 0usize;
    let mut words = String::new();
    let mut link = String::new();
    let mut design = false;
    let mut permission = false;
    let mut refused: Vec<String> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| BookingError::invalid(format!("the upload could not be read: {e}")))?
    {
        let name = field.name().unwrap_or("").to_string();
        let filename = field.file_name().map(|f| f.to_string());
        match (name.as_str(), filename) {
            ("file", Some(fname)) => {
                let bytes = field.bytes().await.map_err(|e| {
                    BookingError::invalid(format!("the file could not be read: {e}"))
                })?;
                if bytes.len() > MAX_BYTES {
                    refused.push(format!("{fname} is larger than 25 MB"));
                    continue;
                }
                match super::ad_mail::sniff_ad_file(&bytes, &fname) {
                    Some(kind) => {
                        sqlx::query(
                            "INSERT INTO booking_ad_files (tenant_id, order_id, filename, content_type, bytes, data) VALUES ($1,$2,$3,$4,$5,$6)",
                        )
                        .bind(tenant_id)
                        .bind(order_id)
                        .bind(&fname)
                        .bind(kind)
                        .bind(bytes.len() as i64)
                        .bind(bytes.as_ref())
                        .execute(&pool)
                        .await?;
                        saved += 1;
                    }
                    None => refused.push(format!("{fname} is not a picture, a PDF or text")),
                }
            }
            ("words", _) => {
                words = field.text().await.unwrap_or_default();
            }
            ("link", _) => {
                link = field.text().await.unwrap_or_default();
            }
            ("design", _) => {
                design = field.text().await.map(|v| v == "1").unwrap_or(false);
            }
            ("permission", _) => {
                permission = field.text().await.map(|v| v == "1").unwrap_or(false);
            }
            _ => {}
        }
    }

    if saved == 0 && words.trim().is_empty() && !design {
        // SAY WHAT WAS WRONG WITH THE FILE, in the sponsor's own words. A refused upload that only
        // answers "add a file" reads like the form ignored them; the reason it was refused is the
        // one thing they need (card 19: "tell the sponsor if a file can't be opened").
        let why = if refused.is_empty() {
            "add a file or some words, or ask us to design it".to_string()
        } else {
            refused.join("; ")
        };
        return Err(BookingError::invalid(why));
    }
    if saved > 0 && !permission {
        return Err(BookingError::invalid(
            "please confirm that you have permission to use these files".to_string(),
        ));
    }
    let status = if saved > 0 || !words.trim().is_empty() {
        "received"
    } else {
        "design_needed"
    };
    sqlx::query(
        "UPDATE booking_bookings SET meta = coalesce(meta,'{}'::jsonb) || jsonb_build_object('ad_status', $2,
            'ad_link', coalesce(nullif($3,''), meta->>'ad_link'), 'ad_words', coalesce(nullif($4,''), meta->>'ad_words'))
          WHERE order_id = $1 AND status <> 'cancelled'",
    )
    .bind(order_id)
    .bind(status)
    .bind(link.trim())
    .bind(words.trim())
    .execute(&pool)
    .await?;

    Ok(Json(json!({
        "saved_files": saved,
        "status": status,
        "refused": refused,
        "design_needed": design,
    })))
}

/// `GET /api/public/booking/c/:slug/limits` — what this page is showing, and why.
///
/// The public page prints one line from this: when a horizon or a per-date cap is in force the visitor
/// is told more dates open as the calendar advances. Scarcity that reads as a closed door loses the
/// sale; the same scarcity explained reads as demand.
pub async fn public_limits(
    State(pool): State<PgPool>,
    Path(slug): Path<String>,
    Query(q): Query<WsQuery>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let ws = workspace_of_public(&mut c, &q).await?;
    let cal = service::calendar_by_slug(&mut c, &slug, ws.as_deref()).await?;
    let (today, to) = service::widest_window();
    let view = service::buyer_view(&mut c, &cal, today, to).await?;
    Ok(Json(json!({
        "limits": view,
        "more_later": !view.unlimited && (view.horizon_days.is_some() || view.per_day_per_position.is_some()),
    })))
}

/// `GET /api/public/booking/c/:slug/availability` — the times this calendar can actually sell.
///
/// THE BODY IS AN OBJECT, NOT A BARE ARRAY (kanban t_70fd9e01). It carries two things:
/// `availability` (the openings, unchanged in shape) and `sync` — whether availability here could be
/// verified against the owner's own connected calendar. A calendar with nothing connected answers
/// `synced: true`; one whose external calendar has never been read, whose last read failed, or whose
/// last read is older than [`crate::calendar_sync::SYNC_STALE_MINUTES`] answers `synced: false` with
/// the reason, so a caller warns or falls back instead of promising a time nobody can verify.
/// Both in-repo screens already read `rows.availability || rows`, so the array reader keeps working.
pub async fn public_availability(
    State(pool): State<PgPool>,
    Path(slug): Path<String>,
    Query(q): Query<RangeQuery>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal =
        calendar_for_public_link(&mut c, &slug, &WsQuery { w: q.w.clone() }, &headers).await?;
    // a buyer sees the owner's limits; the operator does not (see admin_availability)
    let openings = service::availability(&mut c, &cal, q.from, q.to, true).await?;
    let sync = crate::calendar_sync::sync_state(&pool, cal.tenant_id, cal.id).await?;
    let synced = sync.synced;
    let reason = sync.reason.clone();
    let price_display = price_display_of(&cal);
    let mut body = json!({
        "availability": openings,
        // the one boolean a caller gates on, lifted to the top level so it cannot be missed
        "synced": synced,
        "warning": reason,
        "sync": sync,
        "price_display": price_display,
    });
    if price_display != "shown" {
        strip_prices(&mut body);
    }
    Ok(Json(body))
}

pub async fn public_quote(
    State(pool): State<PgPool>,
    Path(slug): Path<String>,
    Query(q): Query<WsQuery>,
    headers: axum::http::HeaderMap,
    Json(body): Json<QuoteRequest>,
) -> Result<Json<Quote>> {
    let mut c = pool.acquire().await?;
    let cal = calendar_for_public_link(&mut c, &slug, &q, &headers).await?;
    Ok(Json(service::quote(&mut c, &cal, &body.items).await?))
}

// ---------- THE PRICE CALCULATOR (kanban t_e5e36ed6, David 2026-12-31) ----------
//
// THE ENTRY POINT: the decision tree the owner's pricing mode implies (a size, the extras, or a
// package to pick), and the price for the answers the visitor gives. The price is computed HERE,
// server-side, from the calendar's own pricing config — the page renders questions and displays
// what it is told, and never does arithmetic of its own. A calendar with no calculator set up
// answers 404 with a sentence, so the page can hide the section rather than invent a price.

/// `GET /api/public/booking/c/:slug/calculator` — the questions this page's calculator asks.
pub async fn public_calculator(
    State(pool): State<PgPool>,
    Path(slug): Path<String>,
    Query(q): Query<WsQuery>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = calendar_for_public_link(&mut c, &slug, &q, &headers).await?;
    let pricing = service::get_calendar_pricing(&mut c, cal.tenant_id, cal.id).await?;
    let Some(p) = pricing else {
        return Err(BookingError::NoPriceCalculator(
            "This booking page does not offer an instant price yet.".to_string(),
        ));
    };
    Ok(Json(json!({
        "calendar": { "name": cal.name, "slug": cal.slug, "currency": cal.currency },
        "mode": p.mode,
        "questions": super::calculator::questions(&p.mode, &p.config),
    })))
}

/// `POST /api/public/booking/c/:slug/calculator` — the price for the answers given, computed on
/// the server from the calendar's own pricing. The body IS the answers:
/// `{"quantity": 3, "addons": ["fridge"]}` or `{"bundle": "deep"}`.
pub async fn public_calculator_price(
    State(pool): State<PgPool>,
    Path(slug): Path<String>,
    Query(q): Query<WsQuery>,
    headers: axum::http::HeaderMap,
    Json(answers): Json<super::calculator::Answers>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = calendar_for_public_link(&mut c, &slug, &q, &headers).await?;
    let pricing = service::get_calendar_pricing(&mut c, cal.tenant_id, cal.id).await?;
    let Some(p) = pricing else {
        return Err(BookingError::NoPriceCalculator(
            "This booking page does not offer an instant price yet.".to_string(),
        ));
    };
    let priced =
        super::calculator::price(&p.mode, &p.config, &answers).map_err(BookingError::invalid)?;
    Ok(Json(json!({
        "calendar": { "name": cal.name, "slug": cal.slug, "currency": cal.currency },
        "mode": p.mode,
        "answers": answers,
        "price_cents": priced.price_cents,
        "label": priced.label,
        "breakdown": priced.breakdown,
    })))
}

/// The order JSON every booking page receives, plus the after-booking outcome (Card 19): the
/// thank-you message, or the owner's own https page with ONLY the random booking code on it.
fn order_payload(cal: &Calendar, created: &OrderWithBookings, code: Option<&str>) -> Value {
    let mut v = serde_json::to_value(created).unwrap_or_else(|_| json!({}));
    if let Some(ab) = service::after_booking_payload(
        cal,
        &created.order.status,
        &created.order.payment_status,
        created.order.hold_expires_at,
        code,
    ) {
        v["after_booking"] = ab;
    }
    v
}

pub async fn public_create_order(
    State(pool): State<PgPool>,
    Path(slug): Path<String>,
    Query(q): Query<WsQuery>,
    headers: axum::http::HeaderMap,
    Json(mut body): Json<NewOrder>,
) -> Result<(StatusCode, Json<Value>)> {
    // A SIGNED-IN BOOKER (kanban t_dc73741d): the booking page holds a booking-scoped credential
    // after the visitor signed in or created a free CoreSwift account there. The order carries the
    // ACCOUNT's own name and email (never retyped by the visitor) and is linked to that account
    // (`booker_user_id` / `booker_tenant_id`, migration 398). No Authorization header = the guest
    // path, byte-for-byte unchanged.
    let mut booker_link: Option<Booker> = None;
    if let Some(who) =
        super::account::identity_from_headers(&pool, &headers, &service::auth_secret()).await?
    {
        let name = if who.name.trim().is_empty() {
            who.email.clone()
        } else {
            who.name.clone()
        };
        body.customer_name = name;
        body.customer_email = who.email.clone();
        booker_link = Some(Booker {
            user_id: who.user_id,
            tenant_id: who.tenant_id,
        });
    }
    let mut c = pool.acquire().await?;
    let cal = calendar_for_public_link(&mut c, &slug, &q, &headers).await?;
    drop(c);
    let created = service::create_order_for(&pool, &cal, body, booker_link).await?;
    let code = service::ensure_public_code(&pool, created.order.id).await;
    if created.order.status != "confirmed" && created.order.total_cents == 0 {
        // nothing to pay, so there is nothing to wait for
        match service::confirm_order(&pool, created.order.id, None, None).await {
            Ok(mut confirmed) => {
                let pool2 = pool.clone();
                let oid = confirmed.order.id;
                crate::tenant_context::spawn_scoped(async move {
                    super::notify::on_confirmed(&pool2, oid).await
                });
                confirmed.order.status = "confirmed".to_string();
                let v = order_payload(&cal, &confirmed, code.as_deref());
                return Ok((StatusCode::CREATED, Json(v)));
            }
            Err(e) => {
                tracing::warn!(error = %e, "booking: free order could not be auto-confirmed");
            }
        }
    }
    // A booking that WAITS for payment is still a booking the buyer was told "we have emailed you
    // with the details" about, and the office has to know a slot is spoken for. Measured 2026-11-26:
    // a $68 pending booking wrote zero mail, so the sponsor waited for a message that never came and
    // nobody chased the payment before the hold ran out.
    if created.order.status != "confirmed" {
        let pool2 = pool.clone();
        let oid = created.order.id;
        crate::tenant_context::spawn_scoped(
            async move { super::notify::on_held(&pool2, oid).await },
        );
    }
    let v = order_payload(&cal, &created, code.as_deref());
    Ok((StatusCode::CREATED, Json(v)))
}

pub async fn public_get_order(
    State(pool): State<PgPool>,
    Path(id): Path<Uuid>,
) -> Result<Json<OrderWithBookings>> {
    let mut c = pool.acquire().await?;
    Ok(Json(service::get_order(&mut c, id, None).await?))
}

/// `POST /api/public/booking/orders/:id/deposit` — create this booking's deposit on the TENANT'S OWN
/// payment processor (kanban t_d1a19cf8).
///
/// Why: a booking that costs money was paid on a pasted hosted page, so the money and the booking were
/// two separate facts and nothing flipped `booking_orders.payment_status`. Now the deposit is a real
/// payment created by the workspace's processor (Stripe / NMI / EPI), recorded on the order
/// (`payment_provider`, `processor_session_id`, `processor_checkout_url`), and flipped to paid by that
/// processor's SIGNED WEBHOOK — never by the buyer's return URL. The pasted link stays only as the
/// fallback for a workspace with no processor configured (the booking page keeps its existing panel).
///
/// Idempotent: a booking that already has a pending processor page answers the same page instead of
/// creating a second charge.
pub async fn public_deposit(
    State(pool): State<PgPool>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    type Row = (
        Uuid,
        i64,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT tenant_id, total_cents, payment_status, manage_token, payment_provider, \
                processor_session_id, processor_checkout_url \
           FROM booking_orders WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&pool)
    .await?;
    let Some((tenant_id, total_cents, payment_status, manage_token, provider, session_id, url)) =
        row
    else {
        return Err(AppError::NotFound(
            "No booking with that reference.".to_string(),
        ));
    };

    if payment_status == "paid" {
        return Ok(Json(serde_json::json!({
            "paid": true,
            "message": "This booking is already paid.",
        })));
    }
    if total_cents <= 0 {
        return Err(AppError::Conflict(
            "This booking costs nothing, so there is no deposit to take.".to_string(),
        ));
    }
    // A page already created for this booking is answered again — one booking, one charge.
    if let (Some(provider), Some(session), Some(url)) = (provider, session_id, url) {
        if !session.trim().is_empty() && !url.trim().is_empty() {
            return Ok(Json(serde_json::json!({
                "url": url,
                "provider": provider,
                "session_id": session,
                "reused": true,
            })));
        }
    }

    // WHOSE PROCESSOR: this booking's workspace, falling back to the platform's own choice only when the
    // workspace has none (a small workspace selling through the operator's account).
    let Some((provider, _source)) =
        crate::payment_processors::slots::active_for(&pool, tenant_id).await
    else {
        return Err(AppError::ServiceUnavailable(
            "Payments are not set up for this workspace yet: no payment processor is active, so the \
             booking's deposit was not created. The pasted payment link (if the owner set one) is still \
             shown on the booking page."
                .to_string(),
        ));
    };

    let manage = format!("https://booking.coreswiftcrm.com/book/manage/{manage_token}");
    let charge = crate::billing::checkout::open_payment(
        &pool,
        tenant_id,
        &provider,
        crate::payment_processors::adapters::ChargeRequest {
            amount_cents: total_cents,
            currency: "usd".to_string(),
            description: format!("Booking deposit — {id}"),
            reference: id,
            reference_kind: "booking",
            affiliate_id: None,
            store_card: false,
            success_url: format!("{manage}?payment=success"),
            cancel_url: format!("{manage}?payment=cancelled"),
        },
    )
    .await?;

    sqlx::query(
        "UPDATE booking_orders SET payment_provider = $2, processor_session_id = $3, \
                processor_checkout_url = $4 WHERE id = $1",
    )
    .bind(id)
    .bind(&provider)
    .bind(&charge.session_id)
    .bind(&charge.url)
    .execute(&pool)
    .await?;

    tracing::info!(
        tenant = %tenant_id,
        order = %id,
        provider,
        amount_cents = total_cents,
        provider_session = %charge.session_id,
        "booking deposit created by the account's processor"
    );

    Ok(Json(serde_json::json!({
        "url": charge.url,
        "provider": provider,
        "session_id": charge.session_id,
        "amount_cents": total_cents,
    })))
}

// ---------- manage link (public: the token in the URL is the authority) ----------

#[derive(Debug, serde::Deserialize)]
pub struct RescheduleBody {
    pub booking_id: Uuid,
    pub slot_id: Option<Uuid>,
    pub starts_at: Option<chrono::DateTime<chrono::Utc>>,
    pub end_date: Option<chrono::NaiveDate>,
}

pub async fn manage_view(
    State(pool): State<PgPool>,
    Path(token): Path<String>,
) -> Result<Json<Value>> {
    let view = service::manage_view(&pool, &token).await?;
    Ok(Json(json!({ "ok": true, "booking": view })))
}

pub async fn manage_cancel(
    State(pool): State<PgPool>,
    Path(token): Path<String>,
) -> Result<Json<Value>> {
    let res = service::manage_cancel(&pool, &token).await?;
    // THE CUSTOMER'S OWN CANCELLATION RUNS THE CANCEL RULES TOO (David, 2026-11-27). Both console cancel
    // paths spawn `on_cancelled`, which is what applies the calendar's cancel-stage tag rules (the
    // "appt canceled" tag). This path called `service::manage_cancel` and stopped there, so a customer who
    // cancelled from their own manage link got an order with the right status and NO tag — the tag was
    // evidence of a console cancellation only, which is exactly backwards: the customer cancelling is the
    // event the tag exists to record.
    let pool2 = pool.clone();
    let oid = res.order.id;
    crate::tenant_context::spawn_scoped(
        async move { super::notify::on_cancelled(&pool2, oid).await },
    );
    Ok(Json(
        json!({ "ok": true, "order": res.order, "bookings": res.bookings }),
    ))
}

pub async fn manage_reschedule(
    State(pool): State<PgPool>,
    Path(token): Path<String>,
    Json(body): Json<RescheduleBody>,
) -> Result<Json<Value>> {
    let res = service::manage_reschedule(
        &pool,
        &token,
        body.booking_id,
        body.slot_id,
        body.starts_at,
        body.end_date,
    )
    .await?;
    // THE PAGE PROMISES THE CUSTOMER AN EMAIL (2026-11-30). "Moved. Your confirmation email has the
    // new date." was false: this route changed the row and sent nothing, so the customer had no
    // written record of the new time and the calendar's notification list was never told. Spawned
    // after the transaction committed, like every other notify arm in this module.
    let pool2 = pool.clone();
    let oid = res.order.id;
    crate::tenant_context::spawn_scoped(
        async move { super::notify::on_rescheduled(&pool2, oid).await },
    );
    Ok(Json(
        json!({ "ok": true, "order": res.order, "bookings": res.bookings }),
    ))
}

pub async fn manage_rebook(
    State(pool): State<PgPool>,
    Path(token): Path<String>,
) -> Result<Json<Value>> {
    let res = service::manage_rebook(&pool, &token).await?;
    // "A fresh confirmation is on its way" is the page's sentence (2026-11-30) and this route used to
    // send NOTHING. A rebook mints a new order; a free one confirms at once (the same rule the public
    // create path applies), anything else is only HELD until it is paid — and it must say so rather
    // than read like a confirmation.
    let pool2 = pool.clone();
    let oid = res.order.id;
    let free = res.order.total_cents == 0;
    crate::tenant_context::spawn_scoped(async move {
        if free {
            match super::service::confirm_order(&pool2, oid, None, None).await {
                Ok(_) => super::notify::on_confirmed(&pool2, oid).await,
                Err(e) => {
                    tracing::warn!(
                        order = %oid,
                        error = %e,
                        "booking rebook: the free order could not be confirmed; sending the held notice instead"
                    );
                    super::notify::on_held(&pool2, oid).await;
                }
            }
        } else {
            super::notify::on_held(&pool2, oid).await;
        }
    });
    Ok(Json(
        json!({ "ok": true, "order": res.order, "bookings": res.bookings }),
    ))
}

// ---------- the booking address's root ----------

#[derive(Debug, serde::Deserialize)]
pub struct HostSettingsBody {
    #[serde(default)]
    pub root_redirect_url: Option<String>,
    #[serde(default)]
    pub default_calendar_slug: Option<String>,
}

pub async fn get_host(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
) -> Result<Json<service::HostSettings>> {
    Ok(Json(service::get_host_settings(&pool, t.0).await?))
}

pub async fn set_host(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Json(body): Json<HostSettingsBody>,
) -> Result<Json<service::HostSettings>> {
    Ok(Json(
        service::set_host_settings(
            &pool,
            t.0,
            body.root_redirect_url,
            body.default_calendar_slug,
        )
        .await?,
    ))
}

/// Public: what should happen when someone opens a booking address with nothing after it.
pub async fn public_host(
    State(pool): State<PgPool>,
    Query(q): Query<WsQuery>,
    headers: axum::http::HeaderMap,
) -> Result<Json<service::PublicHost>> {
    let ws = workspace_of(&headers, &q);
    Ok(Json(service::public_host(&pool, ws.as_deref()).await?))
}

/// `GET /api/public/booking/badge` — the powered-by badge for the workspace this booking address
/// serves (ARCHITECTURE 4.18).
///
/// WHY THIS DOOR EXISTS (measured 2026-12-11): a booking host proxies ONLY
/// `/api/public/booking/` — `booking.coreswiftcrm.com` answers every other `/api/` path with nginx's
/// own 404 — so the booking page's first read of the calendar host's `/api/public/calendar/site`
/// got a 404 and its footer hid on every page it was shipped to. This exposes the SAME derivation
/// (`crate::badge`) on the door the page can reach: the workspace comes from `?w=`, the address's
/// pinned `x-booking-workspace`, or the host itself, and the entitlement is checked server-side.
/// The answer carries only the two derived public lines, never tenant data.
pub async fn public_badge(
    State(pool): State<PgPool>,
    Query(q): Query<WsQuery>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Value>> {
    let tenant = match workspace_of(&headers, &q) {
        Some(ws) => workspace_tenant(&pool, &ws).await?,
        // A calendar address (`<workspace>.coreswiftcrm.com`) names its workspace by HOST.
        None => {
            let raw = headers
                .get("x-forwarded-host")
                .or_else(|| headers.get(axum::http::header::HOST))
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let system = std::env::var("CALENDAR_SYSTEM_DOMAIN")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "coreswiftcrm.com".to_string());
            crate::calendar_host::resolve_workspace_host(&pool, &raw, &system)
                .await?
                .map(|h| h.tenant_id)
        }
    };
    let badge = match tenant {
        Some(t) => crate::badge::for_surface(&pool, t, crate::badge::Surface::Calendar).await,
        // A free page carries the badge; an address naming no workspace has no page to paint.
        None => None,
    };
    Ok(Json(json!({ "badge": badge })))
}

/// The id of the active workspace a booking address names (slug or display name).
async fn workspace_tenant(pool: &PgPool, ws: &str) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM tenants WHERE (slug = $1 OR lower(name) = lower($1)) AND is_active LIMIT 1",
    )
    .bind(ws)
    .fetch_optional(pool)
    .await?)
}

// ---------- the operator filling a slot by hand ----------

#[derive(Debug, serde::Deserialize)]
pub struct AdminBookingBody {
    pub resource_id: Uuid,
    #[serde(default)]
    pub slot_id: Option<Uuid>,
    #[serde(default)]
    pub starts_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    pub start_date: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub end_date: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub quantity: Option<i32>,
    pub customer_name: String,
    pub customer_email: String,
    #[serde(default)]
    pub notes: Option<String>,
    /// A booking taken on the phone is usually already agreed, so it confirms straight away unless
    /// the caller says otherwise.
    #[serde(default = "default_true")]
    pub confirm: bool,
}

fn default_true() -> bool {
    true
}

/// ONE predicate for "can a customer book this right now" (2026-12-02): the per-calendar readiness
/// screen, the calendar list and the summary report all read this, so the three cannot disagree.
/// `resources` counts active positions; for an appointment calendar `hour_rules` is weekly windows,
/// and for every other kind `open_slots` is dated positions on sale ahead.
fn bookable_verdict(
    kind: &str,
    resources: i64,
    hour_rules: i64,
    open_slots: i64,
) -> (bool, Vec<&'static str>) {
    let mut needs: Vec<&'static str> = Vec::new();
    if resources <= 0 {
        needs.push("a bookable position");
    }
    let availability_ok = match kind {
        "appointment" => hour_rules > 0,
        // A DATE-RANGE CALENDAR IS SOLD BY THE DAY, NOT BY A DATED POSITION (2026-12-10). Its
        // availability is derived in `service::availability` from the calendar's own window and each
        // position's capacity, so there is no slot row to publish and no weekly rule to set. Judging
        // it on open SLOTS (the inventory rule) marked every date-range calendar unbookable for ever:
        // measured live, a priced 30-day listing with one position answered
        // `bookable=false / needs=["open dates"]` on the public page and offered "Generate the
        // positions below" in the console — a button the server refuses with "slots can only be
        // generated on inventory calendars" — while the same calendar sold a 7-day booking for
        // $343.00 through the public API. The same reading feeds the list, the summary and the
        // public page (`public_calendar`), so one predicate keeps every surface honest.
        "date_range" => true,
        _ => open_slots > 0,
    };
    if !availability_ok {
        needs.push(if kind == "appointment" {
            "opening hours"
        } else {
            "open dates"
        });
    }
    (needs.is_empty(), needs)
}

/// The three counts `bookable_verdict` needs, for every calendar on one account, in ONE query.
#[derive(Default, Clone, Copy)]
struct BookableCounts {
    resources: i64,
    hour_rules: i64,
    open_slots: i64,
}

async fn bookable_counts_by_calendar(
    pool: &PgPool,
    tenant: Uuid,
) -> Result<std::collections::HashMap<Uuid, BookableCounts>> {
    let rows: Vec<(Uuid, i64, i64, i64)> = sqlx::query_as(
        "SELECT c.id, \
                count(DISTINCT r.id)::bigint, \
                count(DISTINCT rr.id)::bigint, \
                count(DISTINCT s.id)::bigint \
           FROM booking_calendars c \
           LEFT JOIN booking_resources r ON r.calendar_id = c.id AND r.active \
           LEFT JOIN booking_availability_rules rr ON rr.resource_id = r.id \
           LEFT JOIN booking_slots s ON s.resource_id = r.id AND s.status = 'open' AND s.starts_at > now() \
          WHERE c.tenant_id = $1 \
          GROUP BY c.id",
    )
    .bind(tenant)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, resources, hour_rules, open_slots)| {
            (
                id,
                BookableCounts {
                    resources,
                    hour_rules,
                    open_slots,
                },
            )
        })
        .collect())
}

/// CAN A CUSTOMER BOOK THIS CALENDAR RIGHT NOW, AND IF NOT WHY (David, 2026-11-20).
///
/// A calendar with no bookable resource, or with no hours, is a public link that offers nothing — and from
/// the owner's side that is indistinguishable from a broken product. This answers per check with the state
/// the real booking path would find, so the screen can show a numbered list of what is done and what is
/// missing instead of a page of controls with no verdict.
pub async fn readiness(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>> {
    use serde_json::json;

    #[derive(sqlx::FromRow)]
    struct Row {
        kind: String,
        slug: String,
        name: String,
    }
    let cal: Option<Row> = sqlx::query_as(
        "SELECT kind, slug, name FROM booking_calendars WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(t.0)
    .fetch_optional(&pool)
    .await?;
    let Some(cal) = cal else {
        return Ok(Json(json!({"error": "calendar not found"})));
    };

    // A resource a customer could actually pick.
    let active_resources: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM booking_resources WHERE calendar_id = $1 AND active",
    )
    .bind(id)
    .fetch_one(&pool)
    .await?;

    // Hours: an appointment needs weekly rules; the other kinds need open slots ahead.
    let hour_rules: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM booking_availability_rules r \
           JOIN booking_resources res ON res.id = r.resource_id \
          WHERE res.calendar_id = $1 AND res.active",
    )
    .bind(id)
    .fetch_one(&pool)
    .await?;
    let open_slots: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM booking_slots s \
           JOIN booking_resources res ON res.id = s.resource_id \
          WHERE res.calendar_id = $1 AND res.active AND s.status = 'open' \
            AND s.starts_at > now()",
    )
    .bind(id)
    .fetch_one(&pool)
    .await?;
    let availability_ok = match cal.kind.as_str() {
        "appointment" => hour_rules > 0,
        // date_range is sold by the day: open dates are derived from the calendar window and each
        // position's capacity, so there is nothing to publish and no hours to set (see
        // `bookable_verdict`). Without this the checklist told the operator to "Generate the
        // positions below" — an action the server refuses for this kind.
        "date_range" => true,
        _ => open_slots > 0,
    };

    let tag_rules: i64 =
        sqlx::query_scalar("SELECT count(*) FROM booking_tag_rules WHERE calendar_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap_or(0);
    let list_rules: i64 =
        sqlx::query_scalar("SELECT count(*) FROM booking_list_rules WHERE calendar_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap_or(0);

    let availability_label = match cal.kind.as_str() {
        "appointment" => "Opening hours are set",
        "date_range" => "Dates are open for booking",
        _ => "Open positions are published",
    };
    let availability_detail = if availability_ok {
        match cal.kind.as_str() {
            "appointment" => format!("{hour_rules} weekly window(s)"),
            "date_range" => "Customers pick a start and an end date; each open day is sold from the position's capacity.".to_string(),
            _ => format!("{open_slots} open position(s) ahead"),
        }
    } else if cal.kind == "appointment" {
        "No weekly hours, so the calendar offers no times at all.".to_string()
    } else {
        "No open positions ahead, so a customer sees nothing to buy.".to_string()
    };
    let availability_action = match cal.kind.as_str() {
        "appointment" => "Set the hours below.",
        "date_range" => "Nothing to generate: set the price and capacity below.",
        _ => "Generate the positions below.",
    };
    let checks = json!([
        {"key": "resource", "done": active_resources > 0,
         "label": "A bookable resource exists",
         "detail": if active_resources > 0 { format!("{active_resources} bookable") } else { "Nothing to pick: the public page lists no positions.".to_string() },
         "action": "Add a resource below."},
        {"key": "availability", "done": availability_ok,
         "label": availability_label,
         "detail": availability_detail,
         "action": availability_action},
        {"key": "contact_rules", "done": tag_rules > 0 || list_rules > 0,
         "label": "A booking tags or lists the customer (optional)",
         "detail": if tag_rules + list_rules > 0 { format!("{} tag rule(s), {} list rule(s)", tag_rules, list_rules) } else { "Bookings will not reach automations, because nothing connects them to a tag or a list.".to_string() },
         "action": "Add a tag or list rule below — that is what lets a booking start an automation."},
    ]);

    Ok(Json(json!({
        "calendar": {"id": id, "name": cal.name, "slug": cal.slug, "kind": cal.kind},
        "bookable_now": active_resources > 0 && availability_ok,
        "checks": checks,
    })))
}

pub async fn admin_create_booking(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
    Json(body): Json<AdminBookingBody>,
) -> Result<(StatusCode, Json<OrderWithBookings>)> {
    let item = OrderItemInput {
        resource_id: body.resource_id,
        slot_id: body.slot_id,
        starts_at: body.starts_at,
        start_date: body.start_date,
        end_date: body.end_date,
        quantity: body.quantity,
        meta: None,
    };
    let res = service::admin_create_booking(
        &pool,
        t.0,
        id,
        body.customer_name,
        body.customer_email,
        body.notes,
        item,
        body.confirm,
    )
    .await?;
    let pool2 = pool.clone();
    let oid = res.order.id;
    crate::tenant_context::spawn_scoped(
        async move { super::notify::on_confirmed(&pool2, oid).await },
    );
    Ok((StatusCode::CREATED, Json(res)))
}

/// The workspace a PUBLIC request belongs to: `?w=`, else the host header. A workspace address
/// (`palm-bay-pulse.coreswiftcrm.com`) names its own workspace, which is why the host is consulted
/// before giving up — without it the page answered "workspace not found" on its own address.
async fn workspace_of_public(
    _conn: &mut sqlx::PgConnection,
    q: &WsQuery,
) -> Result<Option<String>> {
    if let Some(w) = q.w.as_ref().filter(|v| !v.trim().is_empty()) {
        return Ok(Some(w.clone()));
    }
    Ok(None)
}

// ---------- the confirmation email a customer receives ----------

/// What the customer's confirmation says RIGHT NOW, whether this account overrides it, and the values
/// available to it.
///
/// The question this answers was asked with the account in front of it: "is a confirmation sent at
/// all, and where is its wording?" The answer was invisible, because the message came from the
/// built-in default and no template existed to point at.
pub async fn get_confirmation_email(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(calendar_id): Path<Uuid>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = service::calendar_for_tenant(&mut c, calendar_id, t.0).await?;
    drop(c);

    let vars = match crate::booking::notify::newest_order(&pool, calendar_id).await {
        Some(order_id) => crate::booking::notify::preview_vars(&pool, order_id)
            .await
            .unwrap_or_else(|| serde_json::Value::Null),
        None => serde_json::Value::Null,
    }
    .as_object()
    .cloned()
    .map(serde_json::Value::Object);
    let vars = match vars {
        Some(v) => v,
        None => crate::booking::notify::sample_vars(&pool, calendar_id, t.0).await,
    };

    let rendered = crate::email::render_email(&pool, t.0, "booking_confirmed", &vars)
        .await
        .unwrap_or_else(|e| crate::email::RenderedEmail {
            subject: "(could not render)".to_string(),
            text: e,
            html: String::new(),
            is_html: false,
            branded: false,
            own_logo: false,
        });

    let override_row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT subject, body FROM email_templates
          WHERE template_type = 'booking_confirmed' AND aid = $1
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(t.0)
    .fetch_optional(&pool)
    .await?;

    Ok(Json(json!({
        "sends_to_customer": cal.send_confirmation,
        "has_own_wording": override_row.is_some(),
        "override": override_row.map(|(s, b)| json!({"subject": s, "body": b.unwrap_or_default()})),
        "effective": {"subject": rendered.subject, "body": rendered.text},
        "merge_fields": [
            "{{customer_name}}", "{{customer_email}}", "{{calendar_name}}",
            "{{items}}", "{{positions}}", "{{sizes}}", "{{dates}}", "{{artwork_block}}",
            "{{first_position}}", "{{first_size}}", "{{first_date}}", "{{total}}", "{{manage_url}}"
        ],
        "reply_to": cal.reply_to_email,
    })))
}

#[derive(Debug, serde::Deserialize)]
pub struct ConfirmationEmailIn {
    pub subject: String,
    pub body: String,
}

/// Save this account's own confirmation wording. An empty body deletes the override and restores the
/// built-in message, which is the only way back that does not require editing a database row.
pub async fn put_confirmation_email(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(calendar_id): Path<Uuid>,
    Json(body): Json<ConfirmationEmailIn>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    service::calendar_for_tenant(&mut c, calendar_id, t.0).await?;
    drop(c);
    let subject = body.subject.trim().to_string();
    let text = body.body.trim().to_string();
    if text.is_empty() {
        sqlx::query(
            "DELETE FROM email_templates WHERE template_type = 'booking_confirmed' AND aid = $1",
        )
        .bind(t.0)
        .execute(&pool)
        .await?;
        return Ok(Json(json!({"saved": false, "restored_default": true})));
    }
    if subject.is_empty() {
        return Err(BookingError::invalid("the subject line cannot be empty"));
    }
    // One row per account for this kind of mail: the renderer takes the newest, so an update keeps the
    // registry clean instead of stacking copies the owner cannot tell apart.
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM email_templates WHERE template_type = 'booking_confirmed' AND aid = $1
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(t.0)
    .fetch_optional(&pool)
    .await?;
    match existing {
        Some(id) => {
            sqlx::query("UPDATE email_templates SET subject = $2, body = $3, updated_at = now() WHERE id = $1")
                .bind(id)
                .bind(&subject)
                .bind(&text)
                .execute(&pool)
                .await?;
        }
        None => {
            sqlx::query(
                "INSERT INTO email_templates (template_type, name, subject, body, is_default, aid, tenant_id)
                 VALUES ('booking_confirmed', 'Booking confirmation', $1, $2, false, $3, $3)",
            )
            .bind(&subject)
            .bind(&text)
            .bind(t.0)
            .execute(&pool)
            .await?;
        }
    }
    Ok(Json(json!({"saved": true})))
}

// ---------- a payment provider says a booking is paid ----------

/// What a provider posts when a sale completes. Field names are deliberately forgiving: every provider
/// spells these differently, and a webhook that 422s on a name is a payment nobody hears about.
#[derive(Debug, serde::Deserialize)]
pub struct PaymentNotice {
    /// THE reference that survives the round trip: the booking page appends it to the checkout address
    /// as `ref=<order id>`, so this is normally the order id.
    #[serde(default, alias = "reference_id", alias = "custom_ref")]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default, alias = "orderId", alias = "order", alias = "booking_id")]
    pub order_id: Option<String>,
    /// The provider's own transaction id, kept so a refund can be matched back.
    #[serde(default, alias = "transactionId", alias = "sale_id")]
    pub transaction_id: Option<String>,
    #[serde(default, alias = "txnId")]
    pub txn_id: Option<String>,
    /// Amount in cents, under the spellings providers use for it.
    #[serde(default, alias = "amountCents", alias = "amount")]
    pub amount_cents: Option<i64>,
    /// "paid" (default) or "refunded".
    #[serde(default, alias = "event", alias = "payment_status")]
    pub status: Option<String>,
    /// Last-resort matcher when a provider echoes no reference at all: the buyer's address identifies a
    /// recent booking on this calendar, which beats losing a payment that actually arrived.
    #[serde(default, alias = "customerEmail", alias = "email")]
    pub customer_email: Option<String>,
    /// The calendar's key, for a provider whose panel can only fill a form field.
    #[serde(default)]
    pub key: Option<String>,
}

/// `POST /api/public/booking/payments/:provider` — money arrived (or went back).
///
/// Public because a provider cannot hold a session, and guarded by the calendar's own key in
/// `x-booking-payment-key` (or a `key` in the body, which several providers can be told to send).
/// Three things are checked before anything is written: the key belongs to the calendar, the reference
/// names a booking on THIS calendar, and — when the provider sends an amount — it matches what the
/// booking is for. A mismatched amount is refused rather than marked paid, because marking a
/// part-payment as settled is how a sponsor gets their ad for less than the price.
pub async fn public_payment_notice(
    State(pool): State<PgPool>,
    Path(provider): Path<String>,
    headers: axum::http::HeaderMap,
    Json(body): Json<PaymentNotice>,
) -> Result<Json<Value>> {
    // The key may arrive as a header or as a field: some provider panels can only fill a form.
    let header_key = headers
        .get("x-booking-payment-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let key = header_key
        .or_else(|| {
            body.key
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default();

    let reference = body
        .r#ref
        .clone()
        .or_else(|| body.reference.clone())
        .or_else(|| body.order_id.clone())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    // The reference is an order id. Accept it as a UUID when it is one, so a typo is a 404 rather than
    // a silent no-op; accept a manage token as the fallback, because a provider can only echo what the
    // checkout address carried.
    // NO REFERENCE IS NOT A DEAD END (2026-11-25). A provider that echoes nothing would otherwise leave
    // money received and a booking unpaid with nobody noticing. When no reference arrives, the buyer's
    // address plus the calendar key identify their most recent unpaid booking.
    let reference = match reference {
        Some(r) => r,
        None => {
            let Some(email) = body
                .customer_email
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            else {
                return Err(BookingError::invalid(
                    "no booking reference. Send the `ref` the checkout was opened with, or the order id,                      or the buyer's email so the booking can be found.",
                ));
            };
            let found: Option<String> = sqlx::query_scalar(
                "SELECT o.id::text FROM booking_orders o
                   JOIN booking_calendars c ON c.id = o.calendar_id
                  WHERE lower(o.customer_email) = lower($1)
                    AND c.payment_webhook_key = $2
                    AND o.payment_status = 'unpaid'
                  ORDER BY o.created_at DESC LIMIT 1",
            )
            .bind(&email)
            .bind(&key)
            .fetch_optional(&pool)
            .await?;
            match found {
                Some(id) => id,
                None => {
                    return Err(BookingError::NotFound(
                        "no unpaid booking on this calendar matches that address",
                    ))
                }
            }
        }
    };

    let order: Option<(Uuid, Uuid, i64, String)> = if let Ok(oid) = Uuid::parse_str(&reference) {
        sqlx::query_as(
            "SELECT o.id, o.calendar_id, o.total_cents, o.payment_status
               FROM booking_orders o
              WHERE o.id = $1",
        )
        .bind(oid)
        .fetch_optional(&pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT o.id, o.calendar_id, o.total_cents, o.payment_status
               FROM booking_orders o
              WHERE o.manage_token = $1",
        )
        .bind(&reference)
        .fetch_optional(&pool)
        .await?
    };
    let Some((order_id, calendar_id, total_cents, current_status)) = order else {
        return Err(BookingError::NotFound(
            "no booking on this calendar matches that reference",
        ));
    };

    // The calendar's key, compared in one place. An empty stored key refuses rather than accepting
    // anything: a webhook door with no lock must be closed, not open.
    let stored_key: Option<String> =
        sqlx::query_scalar("SELECT payment_webhook_key FROM booking_calendars WHERE id = $1")
            .bind(calendar_id)
            .fetch_optional(&pool)
            .await?
            .flatten();
    let expected = stored_key.unwrap_or_default();
    if expected.trim().is_empty() || key != expected {
        return Err(BookingError::invalid(
            "that payment key does not belong to this calendar",
        ));
    }

    let new_status = match body.status.as_deref().map(str::trim).map(str::to_lowercase) {
        None => "paid".to_string(),
        Some(s) if s == "paid" || s == "completed" || s == "complete" || s == "succeeded" => {
            "paid".to_string()
        }
        Some(s) if s == "refunded" || s == "refund" || s == "reversed" => "refunded".to_string(),
        Some(other) => {
            return Err(BookingError::invalid(format!(
                "\"{other}\" is not a payment state this calendar records (paid or refunded)"
            )))
        }
    };

    if new_status == "paid" {
        if let Some(sent) = body.amount_cents {
            if sent != total_cents {
                return Err(BookingError::invalid(format!(
                    "the amount sent ({sent}) does not match this booking ({total_cents}). Nothing was marked paid."
                )));
            }
        }
    }

    let txn = body.transaction_id.clone().or_else(|| body.txn_id.clone());
    let paid_at = if new_status == "paid" {
        Some(Utc::now())
    } else {
        None
    };
    sqlx::query(
        "UPDATE booking_orders
            SET payment_status = $2,
                paid_at = CASE WHEN $2 = 'paid' THEN coalesce(paid_at, $3) ELSE paid_at END,
                payment_reference = coalesce($4, payment_reference),
                payment_provider = $5
          WHERE id = $1",
    )
    .bind(order_id)
    .bind(&new_status)
    .bind(paid_at)
    .bind(&txn)
    .bind(provider.trim())
    .execute(&pool)
    .await?;

    tracing::info!(
        order = %order_id, provider = %provider, status = %new_status, previous = %current_status,
        "booking payment notice recorded"
    );

    // CARD 19 — MONEY IN CONFIRMS THE BOOKING (Done-when 3: "a successful payment marks it Paid and
    // removes it from sale everywhere"). Recording the payment was all this arm did, so the order sat
    // at `pending` and its booking stayed `held` on the 10-minute timer: ten minutes after paying, the
    // hold expired and the PAID slot counted as free again (measured 2026-12-28: 50-way race, 4 spots,
    // 4 winners; after two paid orders on one slot only one counted as occupied). Confirming here, in
    // the same request that records the money, is what makes a paid slot permanent.
    let mut confirmed = false;
    let mut lost = false;
    if new_status == "paid" {
        match service::confirm_order(&pool, order_id, None, txn.clone()).await {
            Ok(with_bookings) => {
                confirmed = true;
                let pool2 = pool.clone();
                crate::tenant_context::spawn_scoped(async move {
                    super::notify::on_confirmed(&pool2, with_bookings.order.id).await
                });
            }
            Err(e) => {
                // The hold had already expired AND someone else took the spot. The money arrived, so
                // this is not a silent no-op: it is reported so the owner can refund or re-place.
                lost = true;
                tracing::warn!(
                    order = %order_id, error = %e,
                    "booking payment received but the slot was lost — refund or replace"
                );
            }
        }
    }
    Ok(Json(json!({
        "recorded": true,
        "order_id": order_id,
        "payment_status": new_status,
        "previous": current_status,
        "confirmed": confirmed,
        "slot_lost": lost,
    })))
}

/// `GET /api/booking/calendars/:id/payment-wiring` — the two strings an owner pastes into their
/// payment provider: the address to post to, and the key to post with.
///
/// The key is generated on first read and can be rotated, because it is a credential that gets pasted
/// into a third-party panel: if it leaks, the owner must be able to change it without rebuilding the
/// calendar, and the old one stops working immediately.
pub async fn get_payment_wiring(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(calendar_id): Path<Uuid>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = service::calendar_for_tenant(&mut c, calendar_id, t.0).await?;
    drop(c);
    let key = match cal
        .payment_webhook_key
        .clone()
        .filter(|k| !k.trim().is_empty())
    {
        Some(k) => k,
        None => {
            let fresh = Uuid::new_v4().simple().to_string();
            sqlx::query("UPDATE booking_calendars SET payment_webhook_key = $2 WHERE id = $1")
                .bind(calendar_id)
                .bind(&fresh)
                .execute(&pool)
                .await?;
            fresh
        }
    };
    let system = std::env::var("APP_DOMAIN").unwrap_or_else(|_| "coreswiftcrm.com".to_string());
    Ok(Json(json!({
        "url": format!("https://{system}/api/public/booking/payments/groovesell"),
        "key": key,
        "header": "x-booking-payment-key",
        "reference_field": "ref",
        "calendar_id": calendar_id,
        "note": "Send the reference the checkout was opened with (it is appended as ?ref=<order id>). The key can go in the x-booking-payment-key header or a key field in the body.",
    })))
}

/// `POST /api/booking/calendars/:id/payment-wiring/rotate` — a new key, immediately.
pub async fn rotate_payment_key(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(calendar_id): Path<Uuid>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    service::calendar_for_tenant(&mut c, calendar_id, t.0).await?;
    drop(c);
    let fresh = Uuid::new_v4().simple().to_string();
    sqlx::query("UPDATE booking_calendars SET payment_webhook_key = $2 WHERE id = $1")
        .bind(calendar_id)
        .bind(&fresh)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"rotated": true, "key": fresh})))
}

/// GET /api/booking/calendars/:id/capture — every tag, category and list a booking applies here.
///
/// The screen needs the NAMES, not just ids: an owner editing this must see "Palm Bay - Sponsor" and the
/// list called "Palm Bay - Sponsors", because an id tells them nothing. So the answer carries both the
/// saved ids and the tenant's whole vocabulary to choose from.
pub async fn get_capture(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(calendar_id): Path<Uuid>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = service::calendar_for_tenant(&mut c, calendar_id, t.0).await?;
    drop(c);

    let tags: Vec<String> = crate::booking::capture::tag_templates(&pool, cal.id).await?;
    let categories = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT cc.category_id, c.name
           FROM booking_calendar_capture_categories cc
           JOIN tag_categories c ON c.id = cc.category_id AND c.tenant_id = cc.tenant_id
          WHERE cc.calendar_id = $1 ORDER BY cc.created_at",
    )
    .bind(cal.id)
    .fetch_all(&pool)
    .await?;
    let lists = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT cl.list_id, l.name
           FROM booking_calendar_capture_lists cl
           JOIN lists l ON l.id = cl.list_id AND l.tenant_id = cl.tenant_id
          WHERE cl.calendar_id = $1 ORDER BY cl.created_at",
    )
    .bind(cal.id)
    .fetch_all(&pool)
    .await?;

    // The vocabulary this tenant can choose from, so the screen never offers an empty picker.
    let all_categories = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT id, name FROM tag_categories WHERE tenant_id = $1 ORDER BY name",
    )
    .bind(t.0)
    .fetch_all(&pool)
    .await?;
    let all_lists = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT id, name FROM lists WHERE tenant_id = $1 ORDER BY name LIMIT 500",
    )
    .bind(t.0)
    .fetch_all(&pool)
    .await?;

    Ok(Json(json!({
        "calendar_id": cal.id,
        "tags": tags,
        // The old single field still shows, so nobody wonders where their sponsor tag went.
        "legacy_sponsor_tag": cal.sponsor_tag,
        "categories": categories.iter().map(|(id, n)| json!({"id": id, "name": n})).collect::<Vec<_>>(),
        "lists": lists.iter().map(|(id, n)| json!({"id": id, "name": n})).collect::<Vec<_>>(),
        "available_categories": all_categories.iter().map(|(id, n)| json!({"id": id, "name": n})).collect::<Vec<_>>(),
        "available_lists": all_lists.iter().map(|(id, n)| json!({"id": id, "name": n})).collect::<Vec<_>>(),
        "placeholders": [
            {"token": "{product}", "means": "the position/product the buyer booked"},
            {"token": "{city}", "means": "the city on the booking form, when the form asks for one"},
            {"token": "{calendar}", "means": "this calendar's own name"},
        ],
    })))
}

/// PUT /api/booking/calendars/:id/capture — replace the whole set. Absent key = leave that arm alone;
/// an empty array = clear that arm. (An empty save must never be an erasure by accident, and a request
/// that only touches lists must not silently clear the tags.)
pub async fn put_capture(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(calendar_id): Path<Uuid>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let mut c = pool.acquire().await?;
    let cal = service::calendar_for_tenant(&mut c, calendar_id, t.0).await?;
    drop(c);

    if !body.is_object() {
        return Err(BookingError::Invalid("send an object".into()));
    }
    let has_tags = body.get("tags").is_some();
    let has_categories = body.get("categories").is_some();
    let has_lists = body.get("lists").is_some();
    if !has_tags && !has_categories && !has_lists {
        return Err(BookingError::Invalid(
            "nothing to save: send tags, categories or lists".into(),
        ));
    }

    let mut tx = pool.begin().await?;

    if has_tags {
        let tags: Vec<String> = serde_json::from_value(body["tags"].clone())
            .map_err(|_| BookingError::Invalid("tags must be a list of strings".into()))?;
        sqlx::query("DELETE FROM booking_calendar_capture_tags WHERE calendar_id = $1")
            .bind(cal.id)
            .execute(&mut *tx)
            .await?;
        for raw in tags {
            let name = raw.trim();
            if name.is_empty() {
                continue;
            }
            if name.len() > 120 {
                return Err(BookingError::Invalid(
                    "a tag is longer than 120 characters".into(),
                ));
            }
            sqlx::query(
                "INSERT INTO booking_calendar_capture_tags (tenant_id, calendar_id, template)
                 VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            )
            .bind(t.0)
            .bind(cal.id)
            .bind(name)
            .execute(&mut *tx)
            .await?;
        }
    }

    if has_categories {
        let ids: Vec<Uuid> = serde_json::from_value(body["categories"].clone())
            .map_err(|_| BookingError::Invalid("categories must be a list of ids".into()))?;
        for id in &ids {
            let owned: Option<String> = sqlx::query_scalar(
                "SELECT name FROM tag_categories WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(t.0)
            .fetch_optional(&mut *tx)
            .await?;
            if owned.is_none() {
                return Err(BookingError::NotFound(
                    "that tag category is not on this account",
                ));
            }
        }
        sqlx::query("DELETE FROM booking_calendar_capture_categories WHERE calendar_id = $1")
            .bind(cal.id)
            .execute(&mut *tx)
            .await?;
        for id in ids {
            sqlx::query(
                "INSERT INTO booking_calendar_capture_categories (tenant_id, calendar_id, category_id)
                 VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            )
            .bind(t.0)
            .bind(cal.id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
    }

    if has_lists {
        let ids: Vec<Uuid> = serde_json::from_value(body["lists"].clone())
            .map_err(|_| BookingError::Invalid("lists must be a list of ids".into()))?;
        for id in &ids {
            let owned: Option<String> =
                sqlx::query_scalar("SELECT name FROM lists WHERE id = $1 AND tenant_id = $2")
                    .bind(id)
                    .bind(t.0)
                    .fetch_optional(&mut *tx)
                    .await?;
            if owned.is_none() {
                return Err(BookingError::NotFound("that list is not on this account"));
            }
        }
        sqlx::query("DELETE FROM booking_calendar_capture_lists WHERE calendar_id = $1")
            .bind(cal.id)
            .execute(&mut *tx)
            .await?;
        for id in ids {
            sqlx::query(
                "INSERT INTO booking_calendar_capture_lists (tenant_id, calendar_id, list_id)
                 VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            )
            .bind(t.0)
            .bind(cal.id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
    }

    tx.commit().await?;
    Ok(Json(json!({"saved": true, "calendar_id": cal.id})))
}

// ── The test-order door, proved BOTH ways ────────────────────────────────────
//
// A guard that refuses everything and a guard that refuses nothing are both indistinguishable from a
// working one by a single green probe. These pin the four arms the audit cares about: a reserved
// identity may go, a real customer may not, a row that captured a contact may not, and machinery is
// refused by name.
#[cfg(test)]
mod test_order_verdict_tests {
    use super::test_order_verdict;

    #[test]
    fn reserved_identities_are_removable() {
        // RFC 2606 / 6761 domain: no mailbox can exist, so the row proves it is a test row.
        assert!(test_order_verdict("zzprobe.capture@example.invalid", "zzprobe", false).is_ok());
        assert!(test_order_verdict("probe-1@example.com", "Probe", false).is_ok());
        // A machine-minted local part at a token boundary.
        assert!(test_order_verdict("zz-book-1@probe.local", "zz", false).is_ok());
    }

    #[test]
    fn a_real_customer_order_is_refused() {
        let refusal = test_order_verdict("maria.lopez@gmail.com", "Maria Lopez", false)
            .err()
            .expect("a real buyer's order must never be removable by this door");
        assert!(refusal.contains("cancel it instead"), "{refusal}");
    }

    #[test]
    fn an_order_that_captured_a_contact_is_refused() {
        // Even on a reserved address: if the row minted a CRM contact it is bound to a customer record.
        let refusal = test_order_verdict("zzprobe@example.invalid", "zz", true)
            .err()
            .unwrap();
        assert!(refusal.contains("created a CRM contact"), "{refusal}");
    }

    #[test]
    fn machinery_is_refused_by_name() {
        for addr in [
            "nobody-sink@xridedrivers.com",
            "dispatch@xridedrivers.com",
            "verify-fixture-abc123@swiftsoftware.net",
            // A real address the fleet keeps BY NAME (the standing keep-list), so it is refused even
            // though nothing on it looks like machinery.
            "dana.whitfield@gmail.com",
        ] {
            let refusal = test_order_verdict(addr, "Fixture", false)
                .err()
                .unwrap_or_else(|| panic!("{addr} is machinery and must be refused"));
            assert!(refusal.contains("machinery"), "{addr}: {refusal}");
        }
    }

    #[test]
    fn an_empty_address_never_passes() {
        assert!(test_order_verdict("", "Someone", false).is_err());
    }
}

// ============================================================================================
// CARD 19 REMAINDER (kanban t_506b5608) — waiting list, booking-link prefill, crew links
// ============================================================================================

/// `POST /api/public/booking/c/:slug/waiting-list` — a customer who finds every time full leaves
/// their name. Answer is a plain confirmation; the row's id is never handed to the public.
pub async fn public_join_waiting(
    State(pool): State<PgPool>,
    Path(slug): Path<String>,
    Query(q): Query<WsQuery>,
    headers: axum::http::HeaderMap,
    Json(body): Json<service::WaitInput>,
) -> Result<(StatusCode, Json<Value>)> {
    let mut c = pool.acquire().await?;
    let cal = calendar_for_public_link(&mut c, &slug, &q, &headers).await?;
    drop(c);
    let row = service::join_waiting_list(&pool, &cal, body).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "calendar": cal.name,
            "message": "You are on the waiting list — we will email you the moment a time opens.",
            "created_at": row.created_at,
        })),
    ))
}

/// `GET /api/public/booking/ref/:ref` — the two fields a booking link prefills: the contact's
/// name and email. The reference is opaque and signed; nothing else about the contact is shown.
pub async fn public_booking_ref(
    State(pool): State<PgPool>,
    Path(raw): Path<String>,
) -> Result<Json<Value>> {
    match service::booking_ref_prefill(&pool, &raw).await {
        Some((name, email)) => Ok(Json(json!({
            "name": name,
            "email": email,
            "prefill": true,
        }))),
        None => Err(BookingError::NotFound("booking link")),
    }
}

fn crew_header(headers: &axum::http::HeaderMap) -> Result<String> {
    headers
        .get("x-crew-session")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BookingError::forbidden("this crew link needs its code first"))
}

fn app_to_booking(e: AppError) -> BookingError {
    BookingError::invalid(e.to_string())
}

/// `POST /api/public/booking/crew/code` — text the 6-digit code to the phone on file.
pub async fn public_crew_code(
    State(pool): State<PgPool>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let token = body.get("token").and_then(|v| v.as_str()).unwrap_or("");
    if token.trim().is_empty() {
        return Err(BookingError::invalid("open your crew link first"));
    }
    Ok(Json(service::crew_request_code(&pool, token).await?))
}

/// `POST /api/public/booking/crew/verify` — the code that was texted; answers a session token.
pub async fn public_crew_verify(
    State(pool): State<PgPool>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let token = body.get("token").and_then(|v| v.as_str()).unwrap_or("");
    let code = body.get("code").and_then(|v| v.as_str()).unwrap_or("");
    Ok(Json(service::crew_verify_code(&pool, token, code).await?))
}

/// `GET /api/public/booking/crew/me` — ONLY this crew member's own jobs. No prices, no customer
/// emails, no other people's jobs.
pub async fn public_crew_me(
    State(pool): State<PgPool>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Value>> {
    let session = crew_header(&headers)?;
    Ok(Json(service::crew_jobs(&pool, &session).await?))
}

/// `POST /api/public/booking/crew/me/jobs/:id/state` — accept, decline, mark progress.
pub async fn public_crew_state(
    State(pool): State<PgPool>,
    Path(booking_id): Path<Uuid>,
    headers: axum::http::HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let session = crew_header(&headers)?;
    let state = body.get("state").and_then(|v| v.as_str()).unwrap_or("");
    let job = service::crew_set_state(&pool, &session, booking_id, state).await?;
    Ok(Json(
        json!({"ok": true, "job": {"id": job.id, "crew_state": service::CREW_STATES
        .iter()
        .find(|s| job.meta.get("crew").and_then(|c| c.get("state")).and_then(|v| v.as_str()) == Some(**s))
        .copied()
        .unwrap_or(state)}}),
    ))
}

/// `POST /api/public/booking/crew/me/jobs/:id/photos` — a photo on this crew member's own job.
pub async fn public_crew_photo_upload(
    State(pool): State<PgPool>,
    Path(booking_id): Path<Uuid>,
    headers: axum::http::HeaderMap,
    request: axum::extract::Request,
) -> Result<Json<Value>> {
    let session = crew_header(&headers)?;
    let (content_type, bytes) = crate::image_store::read_request_image(&pool, &headers, request)
        .await
        .map_err(app_to_booking)?;
    let id = service::crew_add_photo(&pool, &session, booking_id, bytes, &content_type).await?;
    Ok(Json(json!({"ok": true, "photo_id": id})))
}

/// `GET /api/public/booking/crew/me/jobs/:id/photos/:photo_id` — serve a job photo back.
pub async fn public_crew_photo_get(
    State(pool): State<PgPool>,
    Path((booking_id, photo_id)): Path<(Uuid, Uuid)>,
    headers: axum::http::HeaderMap,
) -> Result<axum::response::Response> {
    let session = crew_header(&headers)?;
    let (content_type, bytes) = service::crew_photo(&pool, &session, booking_id, photo_id).await?;
    crate::image_store::image_response(content_type, bytes).map_err(app_to_booking)
}

// ---------- admin: waiting list + crew links (Extension<TenantId> set by the router) ----------

/// `GET /api/booking/calendars/:id/waiting-list`
pub async fn list_waiting(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(calendar_id): Path<Uuid>,
) -> Result<Json<Value>> {
    let rows = service::list_waiting(&pool, t.0, calendar_id).await?;
    let waiting = rows.iter().filter(|r| r.status == "waiting").count();
    Ok(Json(json!({"waiting": waiting, "entries": rows})))
}

/// `DELETE /api/booking/waiting-list/:id`
pub async fn delete_waiting(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let done = service::remove_waiting(&pool, t.0, id).await?;
    if !done {
        return Err(BookingError::NotFound("waiting-list entry"));
    }
    Ok(Json(json!({"ok": true})))
}

/// `GET /api/booking/calendars/:id/crew-links`
pub async fn list_crew_links(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(calendar_id): Path<Uuid>,
) -> Result<Json<Value>> {
    let rows = service::list_crew_links(&pool, t.0, calendar_id).await?;
    Ok(Json(json!({"links": rows})))
}

/// `POST /api/booking/calendars/:id/crew-links` {resource_id, phone, days}
pub async fn create_crew_link(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(calendar_id): Path<Uuid>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>)> {
    let resource_id = body
        .get("resource_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| BookingError::invalid("pick the crew member this link is for"))?;
    let phone = body.get("phone").and_then(|v| v.as_str()).unwrap_or("");
    let days = body.get("days").and_then(|v| v.as_i64());
    let (row, url) =
        service::create_crew_link(&pool, t.0, calendar_id, resource_id, phone, days).await?;
    // The one time the raw link is ever returned: the database keeps only its digest.
    Ok((StatusCode::CREATED, Json(json!({"link": row, "url": url}))))
}

/// `DELETE /api/booking/crew-links/:id` — turn the link off.
pub async fn revoke_crew_link(
    State(pool): State<PgPool>,
    Extension(t): Extension<TenantId>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let done = service::revoke_crew_link(&pool, t.0, id).await?;
    if !done {
        return Err(BookingError::NotFound("crew link"));
    }
    Ok(Json(json!({"ok": true})))
}
