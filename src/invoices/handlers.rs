//! HTTP arms: the console/issued-key surface, the customer invoice page (`/i/:code`), the payment
//! link checkout page (`/buy/:code`) and their anonymous JSON doors.

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::invoices::coupons::{self, CouponInput};
use crate::invoices::links::{self, LinkBuyer, LinkInput, LinkRow};
use crate::invoices::offers::{self, OfferInput, OfferRefundInput};
use crate::invoices::payments::{self, ManualPaymentInput, RefundInput};
use crate::invoices::service::{self, InvoiceInput, InvoiceRow};
use crate::AppState;
use axum::extract::{Extension, Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn actor(c: &Claims) -> Option<Uuid> {
    Uuid::parse_str(&c.sub).ok()
}

async fn actor_name(db: &sqlx::PgPool, user: Option<Uuid>) -> Option<String> {
    let Some(uid) = user else { return None };
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT NULLIF(btrim(COALESCE(first_name, '') || ' ' || COALESCE(last_name, '')), '') FROM users WHERE id = $1",
    )
    .bind(uid)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten()
}

pub(crate) async fn contact_of(
    db: &sqlx::PgPool,
    tenant: Uuid,
    contact_id: Uuid,
) -> (String, Option<String>) {
    let row: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT first_name, last_name, email FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    match row {
        Some((f, l, e)) => {
            let name = format!("{} {}", f.unwrap_or_default(), l.unwrap_or_default())
                .trim()
                .to_string();
            (
                if name.is_empty() {
                    "Customer".into()
                } else {
                    name
                },
                e,
            )
        }
        None => ("Customer".to_string(), None),
    }
}

pub(crate) async fn branding_of(
    db: &sqlx::PgPool,
    tenant: Uuid,
) -> (String, String, Option<String>) {
    let b = crate::branding::booking_branding(db, tenant, &json!({})).await;
    let get_s = |k: &str| -> Option<String> {
        b.as_ref()
            .and_then(|v| v.get(k))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let name = get_s("name").unwrap_or_else(|| "Your invoice".to_string());
    let primary = get_s("primary")
        .filter(|c| c.starts_with('#') && (c.len() == 7 || c.len() == 4))
        .unwrap_or_else(|| "#2563eb".to_string());
    let logo = get_s("logo_url");
    (name, primary, logo)
}

fn fmt_date(d: chrono::NaiveDate) -> String {
    d.format("%B %-d, %Y").to_string()
}

fn fmt_datetime(dt: DateTime<Utc>) -> String {
    dt.format("%B %-d, %Y at %-I:%M %p UTC").to_string()
}

// ── Console / issued-key arms ───────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub status: Option<String>,
    pub contact_id: Option<Uuid>,
}

/// `GET /api/invoices` — the invoice list (filter by status / contact).
pub async fn list_invoices(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<ListQuery>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let rows = service::list_invoices(&s.db, t, q.status.as_deref(), q.contact_id).await?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.contact_id).collect();
    let names: std::collections::HashMap<Uuid, (String, Option<String>)> =
        sqlx::query_as::<_, (Uuid, Option<String>, Option<String>, Option<String>)>(
            "SELECT id, first_name, last_name, email FROM contacts
          WHERE tenant_id = $1 AND id = ANY($2)",
        )
        .bind(t)
        .bind(&ids)
        .fetch_all(&s.db)
        .await
        .map_err(AppError::Database)?
        .into_iter()
        .map(|(id, f, l, e)| {
            (
                id,
                (
                    format!("{} {}", f.unwrap_or_default(), l.unwrap_or_default())
                        .trim()
                        .to_string(),
                    e,
                ),
            )
        })
        .collect();
    let out: Vec<Value> = rows
        .iter()
        .map(|inv| {
            let mut v = service::invoice_json(inv);
            let (name, email) = names.get(&inv.contact_id).cloned().unwrap_or_default();
            v["contact_name"] = json!(name);
            v["contact_email"] = json!(email);
            v
        })
        .collect();
    Ok(Json(json!({ "invoices": out, "count": out.len() })))
}

async fn detail_json(db: &sqlx::PgPool, tenant: Uuid, inv: &InvoiceRow) -> Result<Value, AppError> {
    let items = service::get_items(db, tenant, inv.id).await?;
    let payments = service::payments_of(db, tenant, inv.id).await?;
    let events = service::events_of(db, tenant, inv.id).await?;
    let (name, email) = contact_of(db, tenant, inv.contact_id).await;
    let mut v = service::invoice_json(inv);
    v["items"] = json!(items.iter().map(service::item_json).collect::<Vec<_>>());
    v["payments"] = json!(payments
        .iter()
        .map(service::payment_json)
        .collect::<Vec<_>>());
    v["events"] = json!(events);
    v["contact_name"] = json!(name);
    v["contact_email"] = json!(email);
    Ok(json!({ "invoice": v }))
}

/// `POST /api/invoices`
pub async fn create_invoice(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(input): Json<InvoiceInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let inv = service::create_invoice(&s.db, t, actor(&c), input).await?;
    Ok((
        StatusCode::CREATED,
        Json(detail_json(&s.db, t, &inv).await?),
    ))
}

#[derive(Debug, Deserialize)]
pub struct FromQuoteBody {
    pub quote_id: Uuid,
}

/// `POST /api/invoices/from-quote` — an accepted quote becomes a draft invoice.
pub async fn create_from_quote(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<FromQuoteBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let inv = service::create_invoice_from_quote(&s.db, t, actor(&c), body.quote_id).await?;
    Ok((
        StatusCode::CREATED,
        Json(detail_json(&s.db, t, &inv).await?),
    ))
}

/// `GET /api/invoices/:id`
pub async fn get_invoice(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let inv = service::get_invoice(&s.db, t, id).await?;
    Ok(Json(detail_json(&s.db, t, &inv).await?))
}

/// `PUT /api/invoices/:id` — a draft only.
pub async fn update_invoice(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(input): Json<InvoiceInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let inv = service::update_invoice(&s.db, t, actor(&c), id, input).await?;
    Ok(Json(detail_json(&s.db, t, &inv).await?))
}

/// `DELETE /api/invoices/:id` — a draft only; a sent invoice is voided.
pub async fn delete_invoice(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    service::delete_invoice(&s.db, t, id).await?;
    Ok(Json(json!({ "deleted": true })))
}

/// `POST /api/invoices/:id/send`
pub async fn send_invoice(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let inv = service::send_invoice(&s.db, t, id).await?;
    Ok(Json(detail_json(&s.db, t, &inv).await?))
}

#[derive(Debug, Deserialize, Default)]
pub struct VoidBody {
    #[serde(default)]
    pub reason: Option<String>,
}

/// `POST /api/invoices/:id/void`
pub async fn void_invoice(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    body: Option<Json<VoidBody>>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let reason = body.and_then(|b| b.0.reason);
    let name = actor_name(&s.db, actor(&c)).await;
    let inv = service::void_invoice(&s.db, t, name.as_deref(), id, reason.as_deref()).await?;
    Ok(Json(detail_json(&s.db, t, &inv).await?))
}

/// `POST /api/invoices/:id/payments` — record a cash / cheque / other payment.
pub async fn record_payment(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(input): Json<ManualPaymentInput>,
) -> ApiResult<impl IntoResponse> {
    // Fleet rule 4.14 — NO MACHINE CREDENTIAL TOUCHES MONEY (David, 2026-12-11): recording a
    // payment is a person's act. A durable API key (role `workspace` or `read_only`) is refused
    // here in the fleet's one sentence.
    if matches!(c.role.as_str(), "workspace" | "read_only") {
        return Err(AppError::ForbiddenReason(
            crate::api_proxy::FINANCE_REFUSAL.to_string(),
        ));
    }
    let t = tenant(&c)?;
    let name = actor_name(&s.db, actor(&c)).await;
    let (inv, _payment) =
        payments::record_manual_payment(&s, t, actor(&c), name.as_deref(), id, input).await?;
    Ok((
        StatusCode::CREATED,
        Json(detail_json(&s.db, t, &inv).await?),
    ))
}

/// `POST /api/invoices/:id/refund`
pub async fn refund_payment(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(input): Json<RefundInput>,
) -> ApiResult<impl IntoResponse> {
    // Fleet rule 4.14: a refund moves money — a signed-in person does it, never a durable key.
    if matches!(c.role.as_str(), "workspace" | "read_only") {
        return Err(AppError::ForbiddenReason(
            crate::api_proxy::FINANCE_REFUSAL.to_string(),
        ));
    }
    let t = tenant(&c)?;
    let name = actor_name(&s.db, actor(&c)).await;
    let inv = payments::refund_payment(&s, t, actor(&c), name.as_deref(), id, input).await?;
    Ok(Json(detail_json(&s.db, t, &inv).await?))
}

// ── Payment links (console) ─────────────────────────────────────────────────────────────────────

/// `GET /api/invoices/payment-links`
pub async fn list_links(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let rows = links::list_links(&s.db, t).await?;
    let out: Vec<Value> = rows.iter().map(links::link_json).collect();
    Ok(Json(json!({ "links": out, "count": out.len() })))
}

/// `POST /api/invoices/payment-links`
pub async fn create_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(input): Json<LinkInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = links::create_link(&s.db, t, actor(&c), input).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "link": links::link_json(&row) })),
    ))
}

/// `GET /api/invoices/payment-links/:id`
pub async fn get_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = links::get_link(&s.db, t, id).await?;
    Ok(Json(json!({ "link": links::link_json(&row) })))
}

/// `PUT /api/invoices/payment-links/:id`
pub async fn update_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(input): Json<LinkInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = links::update_link(&s.db, t, id, input).await?;
    Ok(Json(json!({ "link": links::link_json(&row) })))
}

/// `DELETE /api/invoices/payment-links/:id`
pub async fn delete_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    links::delete_link(&s.db, t, id).await?;
    Ok(Json(json!({ "deleted": true })))
}

// ── The discount code book ──────────────────────────────────────────────────────────────────────

async fn coupon_json_one(db: &sqlx::PgPool, tenant: Uuid, c: &coupons::CouponRow) -> Value {
    let pname: Option<String> = match c.product_id {
        Some(pid) => sqlx::query_scalar::<_, String>(
            "SELECT name FROM products WHERE id = $1 AND tenant_id = $2",
        )
        .bind(pid)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .ok()
        .flatten(),
        None => None,
    };
    coupons::coupon_json(c, pname.as_deref())
}

/// `GET /api/invoices/coupons` — this account's discount codes.
pub async fn list_coupons(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let rows = coupons::list_coupons(&s.db, t).await?;
    Ok(Json(json!({ "coupons": rows, "count": rows.len() })))
}

/// `POST /api/invoices/coupons` — a new discount code.
pub async fn create_coupon(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(input): Json<CouponInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = coupons::create_coupon(&s.db, t, actor(&c), input).await?;
    let v = coupon_json_one(&s.db, t, &row).await;
    Ok((StatusCode::CREATED, Json(json!({ "coupon": v }))))
}

/// `GET /api/invoices/coupons/:id`
pub async fn get_coupon(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = coupons::get_coupon(&s.db, t, id).await?;
    let v = coupon_json_one(&s.db, t, &row).await;
    Ok(Json(json!({ "coupon": v })))
}

/// `PUT /api/invoices/coupons/:id` — edit a code (a used code can be switched off, not deleted).
pub async fn update_coupon(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(input): Json<CouponInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = coupons::update_coupon(&s.db, t, id, input).await?;
    let v = coupon_json_one(&s.db, t, &row).await;
    Ok(Json(json!({ "coupon": v })))
}

/// `DELETE /api/invoices/coupons/:id` — an unused code only.
pub async fn delete_coupon(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    coupons::delete_coupon(&s.db, t, id).await?;
    Ok(Json(json!({ "deleted": true })))
}

// ── Order bumps and one-click upsells (kanban t_2cfbb71f, Card 6C) ──────────────────────────────

/// `GET /api/invoices/offers` — this account's checkout offers.
pub async fn list_offers(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let rows = offers::list_offers(&s.db, t).await?;
    Ok(Json(json!({ "offers": rows, "count": rows.len() })))
}

/// `POST /api/invoices/offers` — a new order bump or one-click upsell on a payment link.
pub async fn create_offer(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(input): Json<OfferInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = offers::create_offer(&s.db, t, actor(&c), input).await?;
    let v = offers::offer_json_detail(&s.db, &row).await?;
    Ok((StatusCode::CREATED, Json(json!({ "offer": v }))))
}

/// `GET /api/invoices/offers/:id`
pub async fn get_offer(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = offers::get_offer(&s.db, t, id).await?;
    let v = offers::offer_json_detail(&s.db, &row).await?;
    Ok(Json(json!({ "offer": v })))
}

/// `PUT /api/invoices/offers/:id` — edit an offer's copy, price or switch.
pub async fn update_offer(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(input): Json<OfferInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = offers::update_offer(&s.db, t, id, input).await?;
    let v = offers::offer_json_detail(&s.db, &row).await?;
    Ok(Json(json!({ "offer": v })))
}

/// `DELETE /api/invoices/offers/:id` — an offer never shown to a buyer only.
pub async fn delete_offer(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    offers::delete_offer(&s.db, t, id).await?;
    Ok(Json(json!({ "deleted": true })))
}

/// `POST /api/invoices/:id/offers/:decision_id/refund` — refund an accepted bump on its own (its
/// own money back through the same payment's processor refund; the original purchase untouched).
pub async fn refund_offer(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path((id, decision_id)): Path<(Uuid, Uuid)>,
    Json(input): Json<OfferRefundInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let who = actor_name(&s.db, actor(&c)).await;
    let out = offers::refund_offer(&s, t, who.as_deref(), id, decision_id, input).await?;
    Ok(Json(out))
}

/// `POST /api/public/invoices/:code/upsell/:offer_id/accept` — the buyer takes the one-click offer.
pub async fn public_upsell_accept(
    State(s): State<AppState>,
    Path((code, offer_id)): Path<(String, Uuid)>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    if let Some(msg) = payments::refuses_card_fields(&body) {
        return Err(AppError::Validation(msg));
    }
    Ok(Json(offers::accept_upsell(&s, &code, offer_id).await?))
}

/// `POST /api/public/invoices/:code/upsell/:offer_id/decline` — the buyer says no.
pub async fn public_upsell_decline(
    State(s): State<AppState>,
    Path((code, offer_id)): Path<(String, Uuid)>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    if let Some(msg) = payments::refuses_card_fields(&body) {
        return Err(AppError::Validation(msg));
    }
    Ok(Json(offers::decline_upsell(&s, &code, offer_id).await?))
}

// ── The customer's invoice door ─────────────────────────────────────────────────────────────────

fn public_invoice_json(
    inv: &InvoiceRow,
    business: &str,
    items: &[service::InvItemRow],
    customer: &str,
) -> Value {
    let balance = service::balance_cents(inv);
    let can_pay = matches!(
        inv.status.as_str(),
        "sent" | "viewed" | "partly_paid" | "overdue"
    ) && balance > 0;
    let due_now = service::amount_due_now(inv);
    let deposit_phase = inv.paid_cents == 0 && inv.deposit_cents > 0 && inv.deposit_cents < balance;
    json!({
        "business": business,
        "invoice_number": inv.invoice_number,
        "status": inv.status,
        "status_label": service::status_label(&inv.status),
        "currency": inv.currency,
        "customer": customer,
        "due_date": inv.due_date,
        "due_date_label": fmt_date(inv.due_date),
        "items": items.iter().map(|it| json!({
            "name": it.name,
            "description": it.description,
            "quantity": service::quantity_display(it.quantity_milli),
            "unit_price_cents": it.unit_price_cents,
            "line_total_cents": it.line_total_cents,
        })).collect::<Vec<_>>(),
        "subtotal_cents": inv.subtotal_cents,
        "discount_cents": inv.discount_cents,
        "coupon_code": inv.coupon_code,
        "tax_rate_bp": inv.tax_rate_bp,
        "tax_cents": inv.tax_cents,
        "total_cents": inv.total_cents,
        "paid_cents": inv.paid_cents,
        "refunded_cents": inv.refunded_cents,
        "balance_cents": balance,
        "deposit_cents": inv.deposit_cents,
        "amount_due_now_cents": due_now,
        "deposit_phase": deposit_phase,
        "can_pay": can_pay,
        "notes": inv.notes,
        "terms": inv.terms,
        "pay_path": format!("/api/public/invoices/{}/pay", inv.public_code),
    })
}

/// `GET /api/public/invoices/:code`
pub async fn public_invoice(
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let inv = service::find_by_code(&s.db, &code)
        .await?
        .ok_or_else(|| AppError::NotFound("That invoice link is not active.".into()))?;
    let inv = service::record_view(&s.db, inv).await?;
    let items = service::get_items(&s.db, inv.tenant_id, inv.id).await?;
    let (customer, _) = contact_of(&s.db, inv.tenant_id, inv.contact_id).await;
    let (business, _, _) = branding_of(&s.db, inv.tenant_id).await;
    Ok(Json(json!({
        "invoice": public_invoice_json(&inv, &business, &items, &customer),
        "page": format!("/i/{}", inv.public_code),
    })))
}

/// `POST /api/public/invoices/:code/pay` — start the processor's hosted page for the amount due.
/// No card field is accepted here: a card number never reaches this app.
pub async fn public_pay(
    State(s): State<AppState>,
    Path(code): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    if let Some(msg) = payments::refuses_card_fields(&body) {
        return Err(AppError::Validation(msg));
    }
    let inv = service::find_by_code(&s.db, &code)
        .await?
        .ok_or_else(|| AppError::NotFound("That invoice link is not active.".into()))?;
    let allowed = ["amount_cents", "step"];
    if let Some(obj) = body.as_object() {
        for k in obj.keys() {
            if !allowed.contains(&k.as_str()) {
                return Err(AppError::Validation(format!(
                    "This form only accepts the amount — '{k}' is not part of paying an invoice. \
                     Nothing was charged."
                )));
            }
        }
    }
    let amount = body
        .get("amount_cents")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| service::amount_due_now(&inv));
    let started = payments::start_charge(&s, inv.tenant_id, &inv, amount).await?;
    Ok(Json(json!({
        "payment_id": started.payment_id,
        "amount_cents": started.amount_cents,
        "redirect_url": started.redirect_url,
        "reused": started.reused,
    })))
}

pub(crate) fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn not_active_page(title: &str, line: &str) -> Response {
    (
        StatusCode::NOT_FOUND,
        Html(format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <title>{}</title></head>\
             <body style=\"font-family:-apple-system,Segoe UI,Roboto,sans-serif;padding:40px 20px;text-align:center\">\
             <h1 style=\"font-size:20px\">{}</h1><p>{}</p></body></html>",
            esc(title),
            esc(title),
            esc(line)
        )),
    )
        .into_response()
}

/// Query carried by the invoice page's payment return hop (`/i/<code>?paid=1`).
#[derive(Debug, Default, Deserialize)]
pub struct InvoicePageQuery {
    pub paid: Option<String>,
}

/// `GET /i/:code` — the branded customer invoice page with a Pay button.
pub async fn public_page(
    State(s): State<AppState>,
    Path(code): Path<String>,
    Query(q): Query<InvoicePageQuery>,
) -> Response {
    let paid_hint = q.paid.as_deref() == Some("1");
    let inv = match service::find_by_code(&s.db, &code).await {
        Ok(Some(inv)) => match service::record_view(&s.db, inv).await {
            Ok(inv) => inv,
            Err(_) => {
                return not_active_page("Invoice not available", "Please try the link again.")
            }
        },
        _ => {
            return not_active_page(
                "Invoice not available",
                "Check the link in your message, or reply to the person who sent it.",
            )
        }
    };
    let items = match service::get_items(&s.db, inv.tenant_id, inv.id).await {
        Ok(i) => i,
        Err(_) => return not_active_page("Invoice not available", "Please try the link again."),
    };
    let (customer, _) = contact_of(&s.db, inv.tenant_id, inv.contact_id).await;
    let (business, primary, logo) = branding_of(&s.db, inv.tenant_id).await;
    let upsells = crate::invoices::offers::upsells_for_invoice(&s.db, &inv).await;
    let upsell_box = upsell_box_html(&upsells, &code, &inv.currency);
    // The thank-you / download block on a PAID invoice (kanban t_134285b1, Card 6F): the one
    // per-purchase link to the buyer's private download page (and the files themselves when the
    // seller chose not to gate them). Empty for a non-digital purchase.
    let delivery_box = crate::invoices::delivery::thank_you_box(&s.db, &inv).await;
    Html(invoice_page_html(
        &inv,
        &items,
        &customer,
        &business,
        &primary,
        logo.as_deref(),
        &code,
        &upsell_box,
        &delivery_box,
        paid_hint,
    ))
    .into_response()
}

/// The follow-up offers on a PAID invoice page (kanban t_2cfbb71f, Card 6C): a one-click button
/// when the processor kept the card, a normal pay page otherwise. Declining never changes the
/// paid order — the receipt and the delivery stand.
fn upsell_box_html(views: &[crate::invoices::offers::UpsellView], code: &str, cur: &str) -> String {
    let mut out = String::new();
    for v in views {
        let o = &v.offer;
        let price = service::money(o.price_cents, cur);
        let desc = o
            .description
            .as_deref()
            .filter(|d| !d.trim().is_empty())
            .map(|d| format!("<div class=\"sub\">{}</div>", esc(d)))
            .unwrap_or_default();
        let (btn, fine) = if v.mode == "one_click" {
            (
                format!(
                    "<button class=\"btn\" id=\"offerBtn-{}\" onclick=\"acceptOffer('{}', this)\">{} — {}</button>",
                    o.id,
                    o.id,
                    esc(o.button_label.as_deref().unwrap_or(crate::invoices::offers::DEFAULT_BUTTON_LABEL)),
                    esc(&price)
                ),
                "One click — charged to the card you just used. Declining changes nothing about your order.",
            )
        } else {
            (
                format!(
                    "<button class=\"btn\" id=\"offerBtn-{}\" onclick=\"acceptOffer('{}', this)\">Add it — {}</button>",
                    o.id,
                    o.id,
                    esc(&price)
                ),
                "This opens a normal secure payment page for the offer. Declining changes nothing about your order.",
            )
        };
        out.push_str(&format!(
            "<div class=\"card offer\" id=\"offer-{id}\">\
<div class=\"state ok\" style=\"margin-bottom:10px\"><strong>One more thing — add this to your order</strong></div>\
<h2>{title}</h2>{desc}<div class=\"offerprice\">+{price}</div>\
{btn}<button class=\"btn secondary\" onclick=\"declineOffer('{id}', this)\">{no}</button>\
<div class=\"err\" id=\"offerErr-{id}\"></div><div class=\"fine\">{fine}</div></div>",
            id = o.id,
            title = esc(&o.title),
            desc = desc,
            price = esc(&price),
            btn = btn,
            no = esc(o.decline_label.as_deref().unwrap_or(crate::invoices::offers::DEFAULT_DECLINE_LABEL)),
            fine = fine,
        ));
    }
    if out.is_empty() {
        return out;
    }
    // One small script for both buttons; the invoice's own code travels in the path.
    let code_js = json!(code);
    out.push_str(&format!(
        "<script>\
async function offerCall(kind, id, btn){{\
  var err=document.getElementById('offerErr-'+id); if(err) err.textContent='';\
  if(btn) btn.disabled=true;\
  try{{\
    var r=await fetch('/api/public/invoices/'+{code}+'/upsell/'+id+'/'+kind,{{method:'POST',headers:{{'Content-Type':'application/json'}},body:'{{}}'}});\
    var j=await r.json();\
    if(!r.ok){{ throw new Error(j.error||j.message||'That offer could not be handled.'); }}\
    if(j.pay_url){{ window.location=j.pay_url; return; }}\
    var box=document.getElementById('offer-'+id);\
    if(box){{\
      if(kind==='accept'){{ box.innerHTML='<div class=\"state ok\"><strong>Added — thank you.</strong> '+(j.already?'This offer was already on your order.':'It was charged to the card you used.')+'</div>'; }}\
      else {{ box.innerHTML='<div class=\"state void\"><strong>No thanks — nothing was added.</strong> Your order is complete.</div>'; }}\
    }}\
  }}catch(e){{ if(err) err.textContent=e.message; if(btn) btn.disabled=false; }}\
}}\
function acceptOffer(id, btn){{ offerCall('accept', id, btn); }}\
function declineOffer(id, btn){{ offerCall('decline', id, btn); }}\
</script>",
        code = code_js,
    ));
    out
}

/// The honest "received — confirming…" line while the signed webhook has not landed yet
/// (kanban t_5d47fad0). A buyer sent back from the card page (`?paid=1`) must never read a bare
/// "still owed" box: the money left, the processor has not confirmed it yet.
pub(crate) const CONFIRMING_STATE_BOX: &str = "<div class=\"state ok\"><strong>Payment received — confirming…</strong> We are waiting for our payment processor's signed confirmation. This page updates as soon as it arrives.</div>";

fn paid_hint_box(paid_hint: bool) -> Option<&'static str> {
    if paid_hint {
        Some(CONFIRMING_STATE_BOX)
    } else {
        None
    }
}

fn invoice_page_html(
    inv: &InvoiceRow,
    items: &[service::InvItemRow],
    customer: &str,
    business: &str,
    primary: &str,
    logo: Option<&str>,
    code: &str,
    upsell_box: &str,
    delivery_box: &str,
    paid_hint: bool,
) -> String {
    let balance = service::balance_cents(inv);
    let due_now = service::amount_due_now(inv);
    let cur = &inv.currency;
    let mut rows = String::new();
    for it in items {
        rows.push_str(&format!(
            "<tr><td><strong>{}</strong>{}</td><td class=\"qty\">{} &times; {}</td><td class=\"num\">{}</td></tr>",
            esc(&it.name),
            it.description.as_deref().filter(|d| !d.trim().is_empty()).map(|d| format!("<div class=\"desc\">{}</div>", esc(d))).unwrap_or_default(),
            esc(&service::quantity_display(it.quantity_milli)),
            esc(&service::money(it.unit_price_cents, cur)),
            esc(&service::money(it.line_total_cents, cur)),
        ));
    }
    if rows.is_empty() {
        rows.push_str(
            "<tr><td colspan=\"3\" class=\"desc\">This invoice has no line items.</td></tr>",
        );
    }
    let logo_html = match logo {
        Some(u) if u.starts_with("http://") || u.starts_with("https://") || u.starts_with('/') => {
            format!(
                "<img src=\"{}\" alt=\"{}\" class=\"logo\">",
                esc(u),
                esc(business)
            )
        }
        _ => String::new(),
    };
    let status_label = service::status_label(&inv.status);
    let state_box = if inv.status == "paid" {
        format!(
            "<div class=\"state ok\"><strong>Paid — thank you.</strong> Recorded {}.</div>",
            esc(&inv.paid_at.map(fmt_datetime).unwrap_or_default())
        )
    } else if inv.status == "void" {
        "<div class=\"state void\"><strong>This invoice was voided.</strong> Nothing is due.</div>"
            .to_string()
    } else if inv.status == "refunded" {
        format!(
            "<div class=\"state void\"><strong>This invoice was refunded.</strong> {} was returned.</div>",
            esc(&service::money(inv.refunded_cents, cur))
        )
    } else if inv.status == "draft" {
        "<div class=\"state void\"><strong>This invoice is not ready yet.</strong> The sender has not sent it.</div>".to_string()
    } else if let Some(b) = paid_hint_box(paid_hint) {
        b.to_string()
    } else if inv.status == "overdue" {
        format!(
            "<div class=\"state due\"><strong>Overdue</strong> — {} was due {}. {} is still owed.</div>",
            esc(&service::money(inv.total_cents, cur)),
            esc(&fmt_date(inv.due_date)),
            esc(&service::money(balance, cur))
        )
    } else {
        format!(
            "<div class=\"state due\"><strong>{}</strong> — {} due {}. {} still owed.</div>",
            esc(status_label),
            esc(&service::money(inv.total_cents, cur)),
            esc(&fmt_date(inv.due_date)),
            esc(&service::money(balance, cur))
        )
    };

    let pay_box = if matches!(
        inv.status.as_str(),
        "sent" | "viewed" | "partly_paid" | "overdue"
    ) && balance > 0
    {
        let deposit_phase =
            inv.paid_cents == 0 && inv.deposit_cents > 0 && inv.deposit_cents < balance;
        let main_amount = due_now;
        let main_label = if deposit_phase {
            format!("Pay deposit {}", service::money(due_now, cur))
        } else if inv.paid_cents > 0 && inv.paid_cents < inv.total_cents {
            format!("Pay balance {}", service::money(due_now, cur))
        } else {
            format!("Pay {}", service::money(due_now, cur))
        };
        let second = if deposit_phase {
            format!(
                "<button class=\"btn secondary\" onclick=\"payInvoice({}, this)\">Pay full amount {}</button>",
                balance,
                esc(&service::money(balance, cur))
            )
        } else {
            String::new()
        };
        format!(
            "<div class=\"paybox\"><button class=\"btn\" id=\"payBtn\" onclick=\"payInvoice({}, this)\">{}</button>{}\
             <div class=\"fine\">Your card is entered on our payment processor's own secure page. \
             This page never sees or stores a card number.</div>\
             <div class=\"err\" id=\"payErr\"></div></div>",
            main_amount,
            esc(&main_label),
            second
        )
    } else {
        String::new()
    };

    let discount_row = if inv.discount_cents > 0 {
        let label = match inv.coupon_code.as_deref().filter(|c| !c.trim().is_empty()) {
            Some(c) => format!("Discount ({})", c.trim()),
            None => "Discount".to_string(),
        };
        format!(
            "<tr><td>{}</td><td class=\"num\">-{}</td></tr>",
            esc(&label),
            esc(&service::money(inv.discount_cents, cur))
        )
    } else {
        String::new()
    };
    let tax_row = if inv.tax_cents > 0 || inv.tax_rate_bp > 0 {
        format!(
            "<tr><td>Tax ({})</td><td class=\"num\">{}</td></tr>",
            esc(&service::tax_label(inv.tax_rate_bp)),
            esc(&service::money(inv.tax_cents, cur))
        )
    } else {
        String::new()
    };
    let paid_row = if inv.paid_cents > 0 {
        format!(
            "<tr><td>Paid</td><td class=\"num\">-{}</td></tr>",
            esc(&service::money(inv.paid_cents, cur))
        )
    } else {
        String::new()
    };
    let refund_row = if inv.refunded_cents > 0 {
        format!(
            "<tr><td>Refunded</td><td class=\"num\">+{}</td></tr>",
            esc(&service::money(inv.refunded_cents, cur))
        )
    } else {
        String::new()
    };
    let notes = inv
        .notes
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .map(|n| format!("<div class=\"note\">{}</div>", esc(n).replace('\n', "<br>")))
        .unwrap_or_default();
    let terms = inv
        .terms
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .map(|n| {
            format!(
                "<div class=\"note small\"><strong>Terms</strong><br>{}</div>",
                esc(n).replace('\n', "<br>")
            )
        })
        .unwrap_or_default();

    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>Invoice {num} — {biz}</title>\
<meta name=\"robots\" content=\"noindex\">\
<style>\
*{{box-sizing:border-box}}body{{margin:0;font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;background:#f4f5f7;color:#111827}}\
.wrap{{max-width:640px;margin:0 auto;padding:20px 16px 48px}}\
.top{{display:flex;align-items:center;gap:12px;margin-bottom:14px}}.logo{{max-height:44px;max-width:180px}}\
.card{{background:#fff;border-radius:14px;padding:20px;box-shadow:0 1px 3px rgba(0,0,0,.08);margin-bottom:14px}}\
h1{{font-size:20px;margin:0 0 2px}}h2{{font-size:15px;margin:0 0 10px}}\
.sub{{color:#6b7280;font-size:13px}}\
table{{width:100%;border-collapse:collapse;font-size:14px}}td{{padding:8px 0;border-bottom:1px solid #eef0f3;vertical-align:top}}\
tr:last-child td{{border-bottom:none}}.num{{text-align:right;white-space:nowrap}}.qty{{color:#6b7280;white-space:nowrap;padding-left:8px}}\
.desc{{color:#6b7280;font-size:12px;margin-top:2px}}\
.totals td{{border:none;padding:4px 0}}.totals .big{{font-weight:700;font-size:16px}}\
.state{{padding:12px 14px;border-radius:10px;font-size:14px;margin-bottom:14px}}\
.ok{{background:#ecfdf5;color:#065f46}}.due{{background:#fff7ed;color:#9a3412}}.void{{background:#f3f4f6;color:#374151}}\
.btn{{display:inline-block;border:none;border-radius:10px;background:{primary};color:#fff;font-size:16px;font-weight:600;padding:13px 22px;cursor:pointer;margin:4px 6px 4px 0}}\
.btn.secondary{{background:#fff;color:{primary};border:1px solid {primary}}}.btn:disabled{{opacity:.6;cursor:default}}\
.fine{{color:#6b7280;font-size:12px;margin-top:8px}}.err{{color:#b91c1c;font-size:13px;margin-top:8px;white-space:pre-line}}\
|.note{{white-space:normal;font-size:13px;color:#374151;margin-top:8px}}.small{{font-size:12px;color:#6b7280}}\
|.offerprice{{font-weight:700;font-size:18px;margin:8px 0 4px}}\
</style></head><body><div class=\"wrap\">\
<div class=\"top\">{logo}<div><h1>Invoice {num}</h1><div class=\"sub\">from {biz}</div></div></div>\
{state_box}\
{delivery_box}\
<div class=\"card\"><h2>Billed to</h2><div>{customer}</div>\
<div class=\"sub\" style=\"margin-top:4px\">Due {due} · Invoice {num}</div></div>\
<div class=\"card\"><h2>Items</h2><table>{rows}</table>\
<table class=\"totals\" style=\"margin-top:12px\">\
<tr><td>Subtotal</td><td class=\"num\">{subtotal}</td></tr>{discount}{tax}{paid}{refund}\
<tr><td class=\"big\">{balLabel}</td><td class=\"num big\">{balance}</td></tr></table>\
{notes}{terms}</div>\
{pay_box}\
{upsell_box}\
</div>\
<script>\
async function payInvoice(amount, btn){{\
  var err=document.getElementById('payErr'); if(err) err.textContent='';\
  var all=document.querySelectorAll('.btn'); all.forEach(function(b){{b.disabled=true;}});\
  try{{\
    var r=await fetch('/api/public/invoices/{code}/pay',{{method:'POST',headers:{{'Content-Type':'application/json'}},body:JSON.stringify({{amount_cents:amount}})}});\
    var j=await r.json();\
    if(!r.ok){{ throw new Error(j.error||j.message||'The payment could not be started.'); }}\
    window.location=j.redirect_url;\
  }}catch(e){{ if(err) err.textContent=e.message; all.forEach(function(b){{b.disabled=false;}}); }}\
}}\
</script></body></html>",
        num = esc(&inv.invoice_number),
        biz = esc(business),
        logo = logo_html,
        state_box = state_box,
        customer = esc(customer),
        due = esc(&fmt_date(inv.due_date)),
        rows = rows,
        subtotal = esc(&service::money(inv.subtotal_cents, cur)),
        discount = discount_row,
        tax = tax_row,
        paid = paid_row,
        refund = refund_row,
        balLabel = if inv.paid_cents > 0 && balance > 0 { "Balance due" } else { "Total" },
        balance = esc(&service::money(balance, cur)),
        notes = notes,
        terms = terms,
        pay_box = pay_box,
        upsell_box = upsell_box,
        delivery_box = delivery_box,
        code = esc(code),
        primary = esc(primary),
    )
}

// ── The buyer's payment link door ───────────────────────────────────────────────────────────────

/// `GET /api/public/pay-links/:code`
pub async fn public_link(
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let link = links::find_by_code(&s.db, &code)
        .await?
        .ok_or_else(|| AppError::NotFound("That payment link was not found.".into()))?;
    let (business, _, _) = branding_of(&s.db, link.tenant_id).await;
    let mut j = links::public_link_json(&link, &business);
    // Card 13: an archived product closes its links for new checkouts; an internal item never sells.
    if let Some(msg) = links::product_closed_message(&s.db, &link).await {
        if let Some(o) = j.as_object_mut() {
            o.insert("state".into(), json!("closed"));
            o.insert("closed_message".into(), json!(msg));
        }
    }
    Ok(Json(json!({ "link": j })))
}

/// `POST /api/public/pay-links/:code/coupon` — price a discount code on this checkout BEFORE the
/// buyer pays. The server computes the discount from the stored code; nothing is spent here (the
/// use is taken when the checkout starts). Every refusal is one plain sentence.
pub async fn public_link_coupon(
    State(s): State<AppState>,
    Path(code): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let link = links::find_by_code(&s.db, &code)
        .await?
        .ok_or_else(|| AppError::NotFound("That payment link was not found.".into()))?;
    let (state, closed) = links::link_state(&link);
    if state != "open" {
        return Err(AppError::Conflict(
            closed.unwrap_or_else(|| "This payment link is closed.".into()),
        ));
    }
    if let Some(msg) = links::product_closed_message(&s.db, &link).await {
        return Err(AppError::Conflict(msg));
    }
    if let Some(obj) = body.as_object() {
        for k in obj.keys() {
            if !["code", "email"].contains(&k.as_str()) {
                return Err(AppError::Validation(format!(
                    "This form only accepts a discount code — '{k}' is not part of applying one."
                )));
            }
        }
    }
    let raw = body
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty());
    let q = coupons::preview_for_link(&s.db, &link, &raw, email.as_deref()).await?;
    Ok(Json(
        json!({ "coupon": coupons::quote_json(&q, link.amount_cents, &link.currency) }),
    ))
}

/// `POST /api/public/pay-links/:code/start` — the final step of the checkout: contact, invoice,
/// one charge, hosted page URL. Refuses a card-shaped field before anything else.
pub async fn public_link_start(
    State(s): State<AppState>,
    Path(code): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    if let Some(msg) = payments::refuses_card_fields(&body) {
        return Err(AppError::Validation(msg));
    }
    // PRICE-SHAPED FIELDS ARE DISCARDED, NEVER TRUSTED (kanban t_c794675f, Card 14): the server
    // sets the amount from the stored link row. A price the browser sent — the page edited, or a
    // hand-built request — is dropped before the form is read, so the checkout charges the stored
    // amount and the buyer is not refused for sending one.
    let mut body = body;
    if let Some(obj) = body.as_object_mut() {
        for k in [
            "amount_cents",
            "total_cents",
            "subtotal_cents",
            "price_cents",
            "unit_price_cents",
            "discount_cents",
            "tax_cents",
            "amount",
            "price",
            "total",
        ] {
            obj.remove(k);
        }
    }
    let link = links::find_by_code(&s.db, &code)
        .await?
        .ok_or_else(|| AppError::NotFound("That payment link was not found.".into()))?;
    let marketing_opt_in = body.get("marketing_opt_in").and_then(Value::as_bool);
    let buyer_email = body
        .get("email")
        .and_then(Value::as_str)
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty());
    let buyer: LinkBuyer = serde_json::from_value(body).map_err(|e| {
        AppError::Validation(format!(
            "That checkout form could not be read ({}). Nothing was charged.",
            e.to_string()
                .split(' ')
                .take(8)
                .collect::<Vec<_>>()
                .join(" ")
        ))
    })?;
    let out = links::start_link_checkout(&s, &link, &buyer).await?;
    // The marketing box the buyer saw (kanban t_c794675f, Card 14): its answer is saved in the
    // consent log exactly as it was left, once per checkout — a re-pressed pending checkout reuses
    // the page and does not write the row twice.
    if let (Some(addr), Some(opt_in)) = (buyer_email.as_deref(), marketing_opt_in) {
        if !out.reused {
            let _ = crate::mail_compliance::record_consent(
                &s.db,
                link.tenant_id,
                addr,
                opt_in,
                if opt_in {
                    "Checkout — marketing box ticked"
                } else {
                    "Checkout — marketing box left unticked"
                },
            )
            .await;
        }
    }
    Ok(Json(json!({
        "redirect_url": out.redirect_url,
        "payment_id": out.payment_id,
        "invoice_number": out.invoice.invoice_number,
        "invoice_code": out.invoice.public_code,
        "amount_cents": out.invoice.total_cents,
        "list_cents": link.amount_cents,
        "discount_cents": out.invoice.discount_cents,
        "coupon_code": out.invoice.coupon_code,
        "reused": out.reused,
    })))
}

/// `GET /buy/:code` — the branded, phone-ready checkout page (1, 2 or 3 steps).
pub async fn public_link_page(State(s): State<AppState>, Path(code): Path<String>) -> Response {
    let link = match links::find_by_code(&s.db, &code).await {
        Ok(Some(l)) => l,
        _ => {
            return not_active_page(
                "Payment link not found",
                "Check the link you were sent, or contact the person who sent it.",
            )
        }
    };
    // Card 13: an archived product closes its checkout page too (not only the Pay press).
    if let Some(msg) = links::product_closed_message(&s.db, &link).await {
        return not_active_page("This payment link is closed", &msg);
    }
    let (business, primary, logo) = branding_of(&s.db, link.tenant_id).await;
    let bumps = crate::invoices::offers::active_offers_for_link(
        &s.db,
        link.tenant_id,
        link.id,
        crate::invoices::offers::KIND_BUMP,
    )
    .await
    .unwrap_or_default();
    Html(link_page_html(
        &link,
        &business,
        &primary,
        logo.as_deref(),
        &bumps,
    ))
    .into_response()
}

fn link_page_html(
    link: &LinkRow,
    business: &str,
    primary: &str,
    logo: Option<&str>,
    bumps: &[crate::invoices::offers::OfferRow],
) -> String {
    let (state, closed) = links::link_state(link);
    let logo_html = match logo {
        Some(u) if u.starts_with("http://") || u.starts_with("https://") || u.starts_with('/') => {
            format!(
                "<img src=\"{}\" alt=\"{}\" class=\"logo\">",
                esc(u),
                esc(business)
            )
        }
        _ => String::new(),
    };
    if state != "open" {
        return format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{biz}</title>\
<meta name=\"robots\" content=\"noindex\">\
<style>body{{margin:0;font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;background:#f4f5f7}}\
.box{{max-width:520px;margin:60px auto;background:#fff;border-radius:14px;padding:28px;text-align:center;box-shadow:0 1px 3px rgba(0,0,0,.08)}}\
img.logo{{max-height:44px;max-width:180px;margin-bottom:14px}}h1{{font-size:19px;margin:0 0 8px}}p{{color:#4b5563}}\
</style></head><body><div class=\"box\">{logo}<h1>{label}</h1><p>{msg}</p></div></body></html>",
            biz = esc(business),
            logo = logo_html,
            label = esc(&link.label),
            msg = esc(closed.as_deref().unwrap_or("This payment link is closed.")),
        );
    }
    let amount_label = service::money(link.amount_cents, &link.currency);
    // The tick-boxes: each active bump offer of this link, priced by the server.
    let bumps_html: String = bumps
        .iter()
        .map(|b| {
            format!(
                "<label class=\"bump\"><input type=\"checkbox\" class=\"bumpCb\" value=\"{}\" \
data-cents=\"{}\" onchange=\"paintTotals()\"><span class=\"bumptxt\"><strong>{}</strong> \
<span class=\"bumpprice\">+{}</span>{}</span></label>",
                esc(&b.id.to_string()),
                b.price_cents,
                esc(&b.title),
                esc(&service::money(b.price_cents, &link.currency)),
                b.description
                    .as_deref()
                    .filter(|d| !d.trim().is_empty())
                    .map(|d| format!("<br><span class=\"bumpdesc\">{}</span>", esc(d)))
                    .unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("");
    let bump_card = if bumps.is_empty() {
        String::new()
    } else {
        format!(
            "<div class=\"card\"><div class=\"amountline\" style=\"margin-top:0\"><strong>Add to \
             your order</strong></div>{bumps_html}</div>"
        )
    };
    let steps = link.checkout_steps;
    let address_mode = &link.address_mode;
    let desc = link
        .description
        .as_deref()
        .filter(|d| !d.trim().is_empty())
        .map(|d| format!("<div class=\"desc\">{}</div>", esc(d).replace('\n', "<br>")))
        .unwrap_or_default();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>{label} — {biz}</title><meta name=\"robots\" content=\"noindex\">\
<style>\
*{{box-sizing:border-box}}body{{margin:0;font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;background:#f4f5f7;color:#111827}}\
.wrap{{max-width:560px;margin:0 auto;padding:20px 16px 48px}}\
.top{{display:flex;align-items:center;gap:12px;margin-bottom:14px}}img.logo{{max-height:44px;max-width:180px}}\
.card{{background:#fff;border-radius:14px;padding:20px;box-shadow:0 1px 3px rgba(0,0,0,.08);margin-bottom:14px}}\
h1{{font-size:20px;margin:0 0 4px}}.desc{{color:#6b7280;font-size:14px;margin-top:4px}}\
.price{{font-size:26px;font-weight:700;margin-top:10px}}\
.steps{{display:flex;gap:8px;margin:14px 0 4px;font-size:12px;color:#6b7280}}\
.steps span{{flex:1;text-align:center;padding:6px 4px;border-radius:8px;background:#e5e7eb}}\
.steps span.on{{background:{primary};color:#fff;font-weight:600}}.steps span.done{{background:#d1fae5;color:#065f46}}\
label{{display:block;font-size:13px;font-weight:600;margin:12px 0 4px}}\
input{{width:100%;padding:11px 12px;border:1px solid #d1d5db;border-radius:9px;font-size:16px}}\
.row{{display:flex;gap:10px}}.row>div{{flex:1}}\
.btn{{display:block;width:100%;border:none;border-radius:10px;background:{primary};color:#fff;font-size:16px;font-weight:600;padding:14px;cursor:pointer;margin-top:16px}}\
.btn.secondary{{background:#fff;color:#374151;border:1px solid #d1d5db}}\
.btn:disabled{{opacity:.6}}.err{{color:#b91c1c;font-size:13px;margin-top:10px;white-space:pre-line}}\
.fine{{color:#6b7280;font-size:12px;margin-top:10px}}.amountline{{font-size:14px;color:#374151;margin-top:6px}}\
.bump{{display:flex;gap:10px;align-items:flex-start;border:1px solid #d1d5db;border-radius:10px;padding:10px;margin-top:10px;cursor:pointer;font-weight:400}}\
.bump input{{width:20px;height:20px;flex:0 0 20px;margin:2px 0 0}}\
.bumpprice{{font-weight:700}}.bumpdesc{{color:#6b7280;font-size:12px;font-weight:400}}\
.offerbtn{{display:inline-block;border:none;border-radius:10px;background:{primary};color:#fff;font-size:15px;font-weight:600;padding:12px 18px;cursor:pointer}}\
.offerbtn.no{{background:#fff;color:#374151;border:1px solid #d1d5db;margin-left:8px}}\
</style></head><body><div class=\"wrap\">\
<div class=\"top\">{logo}<div><h1>{label}</h1><div class=\"desc\">{biz}</div></div></div>\
<div class=\"card\"><div class=\"amountline\">Amount due</div><div class=\"price\" id=\"amtNow\">{amount}</div>{desc}</div>\
<div class=\"card\">\
<label for=\"f_code\" style=\"margin-top:0\">Discount code (optional)</label>\
<div class=\"row\"><div><input id=\"f_code\" autocomplete=\"off\" placeholder=\"Enter a code\" value=\"\"></div>\
<div style=\"flex:0 0 120px\"><button class=\"btn secondary\" style=\"margin-top:0\" id=\"codeBtn\" onclick=\"applyCode()\">Apply</button></div></div>\
<div id=\"codeMsg\" class=\"fine\" style=\"display:none\"></div>\
<div id=\"codeLines\" style=\"display:none;margin-top:8px;font-size:14px\"></div>\
</div>\
{bump_card}<div class=\"steps\" id=\"stepLine\"></div>\
<div class=\"card\">\
<div id=\"stepFields\"></div>\
<label class=\"bump\" style=\"font-weight:400\"><input type=\"checkbox\" id=\"mktConsent\"><span class=\"bumptxt\" style=\"font-weight:400\">Email me news and offers from {biz}. Leave this unticked and you will only receive your receipt and order updates.</span></label>\
<div class=\"amountline\">Amount: <strong id=\"amtLine\">{amount}</strong></div>\
<div class=\"amountline\" id=\"discLine\" style=\"display:none\"></div>\
<div class=\"amountline\" id=\"bumpLine\" style=\"display:none\"></div>\
<button class=\"btn secondary\" id=\"backBtn\" style=\"display:none\" onclick=\"backStep()\">Back</button>\
<button class=\"btn\" id=\"payBtn\" onclick=\"submitStep()\">Continue</button>\
<div class=\"fine\">Your card is entered on our payment processor's own secure page. This page never sees or stores a card number.</div>\
<div class=\"err\" id=\"err\"></div></div>\
</div>\
<div class=\"card\" id=\"lostReceipt\" style=\"margin-top:14px\">\
<div class=\"fine\" style=\"margin-bottom:6px\">Already paid and lost your receipt? Enter the email you paid with and we will send it again.</div>\
<div class=\"row\"><div><input id=\"lrEmail\" type=\"email\" autocomplete=\"email\" placeholder=\"you@example.com\"></div>\
<div style=\"flex:0 0 160px\"><button class=\"btn secondary\" style=\"margin-top:0\" id=\"lrBtn\" onclick=\"findReceipt()\">Send my receipt</button></div></div>\
<div id=\"lrMsg\" class=\"fine\" style=\"display:none\"></div></div>\
<script>\
var LINK_CODE={code_json};\
var STEPS={steps};\
var ADDRESS_MODE={address_json};\
var step=1;\
var draft={{}};\
var KEY='cs_paylink_'+LINK_CODE;\
try{{ draft=JSON.parse(localStorage.getItem(KEY)||'{{}}')||{{}}; }}catch(e){{ draft={{}}; }}\
function save(){{ try{{ localStorage.setItem(KEY, JSON.stringify(draft)); }}catch(e){{}} }}\
function val(id){{ var el=document.getElementById(id); return el?el.value.trim():''; }}\
var COUPON=null;\
var AFF=(new URLSearchParams(location.search).get('aff')||'');\
if(!AFF){{ try{{ var m=document.cookie.match(/(?:^|; )sw_aff=([^;]+)/); if(m) AFF=decodeURIComponent(m[1]); }}catch(e){{}} }}\
AFF=AFF.trim().toUpperCase();\
var LIST_CENTS={list_cents_json};\
var LIST_LABEL={amount_json};\
var TOTAL_LABEL=LIST_LABEL;\
function money(c){{ return '$'+(c/100).toFixed(2); }}\
function bumpIds(){{ var a=[]; document.querySelectorAll('.bumpCb:checked').forEach(function(b){{ a.push(b.value); }}); return a; }}\
function bumpCents(){{ var t=0; document.querySelectorAll('.bumpCb:checked').forEach(function(b){{ t+=parseInt(b.getAttribute('data-cents')||'0',10); }}); return t; }}\
function paintTotals(){{\
  var lbl=money((COUPON?COUPON.total_cents:LIST_CENTS)+bumpCents());\
  TOTAL_LABEL=lbl;\
  var both=[document.getElementById('amtNow'),document.getElementById('amtLine')];\
  both.forEach(function(e){{ if(e) e.textContent=lbl; }});\
  var bl=document.getElementById('bumpLine');\
  if(bl){{ if(bumpCents()>0){{ bl.style.display='block'; bl.textContent='Including added items: '+money(bumpCents()); }} else {{ bl.style.display='none'; bl.textContent=''; }} }}\
  var cl=document.getElementById('codeLines');\
  if(cl && COUPON){{ cl.innerHTML='Subtotal '+hf(COUPON.list_label)+' &middot; '+hf(COUPON.label)+' &middot; <strong>Total '+hf(lbl)+'</strong>'; }}\
  document.getElementById('payBtn').textContent=(step<STEPS)?'Continue':('Pay '+lbl);\
}}\
function hf(v){{ return String(v||'').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;'); }}\
function paintCoupon(){{\
  var d=document.getElementById('discLine'); var t=document.getElementById('codeLines');\
  var btn=document.getElementById('codeBtn');\
  if(COUPON){{\
    d.style.display='block'; d.innerHTML='<span>Discount ('+hf(COUPON.code)+')</span> &nbsp; <span>'+hf(COUPON.discount_label)+'</span>';\
    t.style.display='block';\
    btn.textContent='Remove';\
  }} else {{\
    d.style.display='none'; d.innerHTML=''; t.style.display='none'; t.innerHTML='';\
    btn.textContent='Apply';\
  }}\
  paintTotals();\
}}\
function applyCode(){{\
  var err=document.getElementById('err'); var msg=document.getElementById('codeMsg');\
  if(COUPON){{ COUPON=null; draft.coupon_code=''; save(); msg.style.display='none'; paintCoupon(); return; }}\
  var code=val('f_code');\
  if(!code){{ msg.style.display='block'; msg.textContent='Enter a discount code first.'; return; }}\
  msg.style.display='none'; err.textContent='';\
  var btn=document.getElementById('codeBtn'); btn.disabled=true;\
  fetch('/api/public/pay-links/'+LINK_CODE+'/coupon',{{method:'POST',headers:{{'Content-Type':'application/json'}},body:JSON.stringify({{code:code,email:(draft.email||'')}})}})\
   .then(function(r){{ return r.json().then(function(j){{ return {{ok:r.ok,j:j}}; }}); }})\
   .then(function(x){{\
     btn.disabled=false;\
     if(!x.ok){{ COUPON=null; draft.coupon_code=''; save(); paintCoupon(); msg.style.display='block'; msg.textContent=(x.j.error||x.j.message||'That code cannot be used.'); return; }}\
     COUPON=x.j.coupon; draft.coupon_code=COUPON.code; save();\
     document.getElementById('f_code').value=COUPON.code; msg.style.display='none'; paintCoupon();\
   }})\
   .catch(function(){{ btn.disabled=false; err.textContent='Network problem — please try again.'; }});\
}}\
function fieldsFor(s){{\
  var html='';\
  if(s===1){{\
    html+='<label for=\"f_name\">Your name</label><input id=\"f_name\" autocomplete=\"name\" value=\"'+attr(draft.name)+'\">';\
    html+='<label for=\"f_email\">Email (for your receipt)</label><input id=\"f_email\" type=\"email\" autocomplete=\"email\" value=\"'+attr(draft.email)+'\">';\
    html+='<label for=\"f_phone\">Phone (optional)</label><input id=\"f_phone\" type=\"tel\" autocomplete=\"tel\" value=\"'+attr(draft.phone)+'\">';\
  }} else {{\
    html+='<label for=\"f_name\">Your name</label><input id=\"f_name\" autocomplete=\"name\" value=\"'+attr(draft.name)+'\">';\
    html+='<label for=\"f_email\">Email (for your receipt)</label><input id=\"f_email\" type=\"email\" autocomplete=\"email\" value=\"'+attr(draft.email)+'\">';\
    html+='<label for=\"f_phone\">Phone (optional)</label><input id=\"f_phone\" type=\"tel\" autocomplete=\"tel\" value=\"'+attr(draft.phone)+'\">';\
  }}\
  if(STEPS===3 && s===2){{\
    addressFields(html);\
  }} else if(STEPS===2 && s===2 && ADDRESS_MODE!=='off'){{\
    addressFields(html);\
  }}\
  return html;\
}}\
function addressFields(base){{\
  var need=ADDRESS_MODE==='required';\
  var html=base;\
  html+='<label for=\"f_address_line1\">Address line 1'+(need?'':' (optional)')+'</label><input id=\"f_address_line1\" autocomplete=\"address-line1\" value=\"'+attr(draft.address_line1)+'\">';\
  html+='<label for=\"f_address_line2\">Address line 2 (optional)</label><input id=\"f_address_line2\" autocomplete=\"address-line2\" value=\"'+attr(draft.address_line2)+'\">';\
  html+='<div class=\"row\"><div><label for=\"f_city\">City'+(need?'':' (optional)')+'</label><input id=\"f_city\" autocomplete=\"address-level2\" value=\"'+attr(draft.city)+'\"></div>';\
  html+='<div><label for=\"f_state\">State / region'+(need?'':' (optional)')+'</label><input id=\"f_state\" autocomplete=\"address-level1\" value=\"'+attr(draft.state)+'\"></div></div>';\
  html+='<div class=\"row\"><div><label for=\"f_postal_code\">Postal code'+(need?'':' (optional)')+'</label><input id=\"f_postal_code\" autocomplete=\"postal-code\" value=\"'+attr(draft.postal_code)+'\"></div>';\
  html+='<div><label for=\"f_country\">Country'+(need?'':' (optional)')+'</label><input id=\"f_country\" autocomplete=\"country\" value=\"'+attr(draft.country)+'\"></div></div>';\
  return html;\
}}\
function attr(v){{ return String(v||'').replace(/&/g,'&amp;').replace(/\"/g,'&quot;').replace(/</g,'&lt;'); }}\
function collect(){{\
  ['name','email','phone','address_line1','address_line2','city','state','postal_code','country'].forEach(function(k){{\
    var v=val('f_'+k); if(v) draft[k]=v;\
  }}); save();\
}}\
function render(){{\
  var line='';\
  for(var i=1;i<=STEPS;i++){{ line+='<span class=\"'+(i===step?'on':(i<step?'done':''))+'\" data-step=\"'+i+'\">Step '+i+' of '+STEPS+'</span>'; }}\
  document.getElementById('stepLine').innerHTML=line;\
  var target=document.getElementById('stepFields');\
  target.innerHTML=(step===1?fieldsFor(1):(STEPS===3&&step===2?fieldsFor(2):fieldsFor(1)));\
  if(STEPS===2 && step===2 && ADDRESS_MODE!=='off'){{ target.innerHTML=fieldsFor(1)+addressFields(''); }}\
  document.getElementById('backBtn').style.display=step>1?'block':'none';\
  paintCoupon();\
  document.getElementById('err').textContent='';\
}}\
function backStep(){{ collect(); if(step>1){{ step--; render(); }} }}\
function submitStep(){{\
  collect();\
  var err=document.getElementById('err'); err.textContent='';\
  if(step<STEPS){{ step++; render(); return; }}\
  var btn=document.getElementById('payBtn'); btn.disabled=true;\
  fetch('/api/public/pay-links/'+LINK_CODE+'/start',{{method:'POST',headers:{{'Content-Type':'application/json'}},body:JSON.stringify({{\
    name:draft.name||'', email:draft.email||'', phone:draft.phone||'',\
    address_line1:draft.address_line1||'', address_line2:draft.address_line2||'',\
    city:draft.city||'', state:draft.state||'', postal_code:draft.postal_code||'',\
    country:draft.country||'', step:step, coupon_code:(COUPON?COUPON.code:(draft.coupon_code||'')),\
    bump_ids:bumpIds(), affiliate_code:AFF,\
    marketing_opt_in: !!(document.getElementById('mktConsent')&&document.getElementById('mktConsent').checked)\
  }})}}).then(function(r){{ return r.json().then(function(j){{ return {{ok:r.ok,j:j}}; }}); }}).then(function(x){{\
    if(!x.ok){{ err.textContent=(x.j.error||x.j.message||'The checkout could not be started.'); btn.disabled=false; return; }}\
    window.location=x.j.redirect_url;\
  }}).catch(function(){{ err.textContent='Network problem — please try again.'; btn.disabled=false; }});\
}}\
render();\
if(draft.coupon_code){{ var fc=document.getElementById('f_code'); if(fc){{ fc.value=draft.coupon_code; applyCode(); }} }}\
async function findReceipt(){{\
  var e=val('lrEmail'); var m=document.getElementById('lrMsg'); if(m){{ m.style.display=''; m.textContent=''; }}\
  if(!e){{ if(m) m.textContent='Enter the email you paid with.'; return; }}\
  var b=document.getElementById('lrBtn'); if(b) b.disabled=true;\
  try{{\
    var r=await fetch('/api/public/pay-links/'+LINK_CODE+'/resend-receipt',{{method:'POST',headers:{{'Content-Type':'application/json'}},body:JSON.stringify({{email:e}})}});\
    var j=await r.json();\
    if(m) m.textContent=j.detail||'If a paid purchase matches that email, the receipt has been sent to it.';\
  }}catch(err){{ if(m) m.textContent='That could not be sent just now — please try again.'; if(b) b.disabled=false; }}\
}}\
</script></body></html>",
        label = esc(&link.label),
        biz = esc(business),
        logo = logo_html,
        amount = esc(&amount_label),
        primary = esc(primary),
        code_json = json!(link.code),
        steps = steps,
        address_json = json!(address_mode),
        amount_json = json!(amount_label),
        list_cents_json = link.amount_cents,
        bump_card = bump_card,
    )
}

// ── The processor's browser return hop (NMI) ────────────────────────────────────────────────────
//
// kanban t_5d47fad0: NMI's browser return hop used to answer bare text on its refusal arms and a
// silent 303 on the way out, so the buyer landed on /i/<code> with no sentence confirming anything.
// Every arm now answers a 200 self-contained screen (same standard as the plan checkout returns):
// what happened, what happens next, and ONE link back to the invoice. It NEVER marks an invoice
// paid and grants nothing — only the processor's signed webhook does that.

#[derive(Debug, Deserialize)]
pub struct ReturnQuery {
    pub s: Option<String>,
    #[serde(rename = "token-id", alias = "token_id")]
    pub token_id: Option<String>,
    pub token: Option<String>,
    pub aid: Option<String>,
}

/// One arm of the return hop's screen: what happened, what happens next, where to go now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HopScreen {
    pub title: String,
    pub heading: String,
    pub lead: String,
    pub items: Vec<String>,
    pub href: String,
    pub cta: String,
    pub ok: bool,
}

impl HopScreen {
    fn html(&self) -> String {
        crate::billing::checkout::page_html(
            &self.title,
            &self.heading,
            &self.lead,
            &self.items,
            &self.href,
            &self.cta,
            self.ok,
        )
    }
}

/// 200 text/html — never a redirect to a login wall, never bare text or JSON.
fn render_hop(scr: &HopScreen) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        scr.html(),
    )
        .into_response()
}

fn hop_screen(
    title: &str,
    heading: &str,
    lead: &str,
    items: &[&str],
    href: &str,
    cta: &str,
    ok: bool,
) -> HopScreen {
    HopScreen {
        title: title.to_string(),
        heading: heading.to_string(),
        lead: lead.to_string(),
        items: items.iter().map(|s| s.to_string()).collect(),
        href: href.to_string(),
        cta: cta.to_string(),
        ok,
    }
}

/// The business's own front page when the invoice code cannot be resolved.
fn hop_fallback_href() -> String {
    crate::billing::checkout::app_url()
        .trim_end_matches('/')
        .to_string()
}

fn hop_invoice_href(code: &str) -> String {
    format!("/i/{}", code)
}

/// 1. The payment reference is missing / not a reference this app issued.
pub(crate) fn missing_reference_screen(base: &str) -> HopScreen {
    hop_screen(
        "Payment not confirmed — CoreSwift",
        "We could not find your payment reference",
        "This page needs the payment reference from your invoice link. Without it we cannot tell which payment this is, and nothing here was charged or changed.",
        &[
            "Open the payment link from the invoice message again — some mail apps cut long links short.",
            "If you already paid, your invoice page shows the payment once our payment processor confirms it.",
            "Still stuck? Reply to the person who sent you the invoice.",
        ],
        base,
        "Open CoreSwift",
        false,
    )
}

/// 2. The reference parsed but names no payment we hold.
pub(crate) fn payment_not_found_screen(base: &str) -> HopScreen {
    hop_screen(
        "Payment not confirmed — CoreSwift",
        "We could not find that payment",
        "This link does not match a payment we have on record, so nothing here was charged or changed.",
        &[
            "Open the link from the invoice message again, or ask the sender for a fresh one.",
            "If you already paid, your invoice page shows the payment once our payment processor confirms it.",
        ],
        base,
        "Open CoreSwift",
        false,
    )
}

/// 3 & 5. The card is with the processor, or the card was just taken. NEVER "Paid": only the
/// processor's signed webhook marks the invoice paid and sends the receipt.
pub(crate) fn confirming_screen(code: &str) -> HopScreen {
    hop_screen(
        "Payment received — confirming…",
        "Payment received — confirming…",
        "Your payment is with the payment processor. Your invoice shows as paid once its signed confirmation arrives — that is the only thing that marks it paid.",
        &[
            "This usually takes only a few seconds. Open your invoice to see the update.",
            "Your receipt is emailed once the payment is confirmed.",
            "Nothing more is charged from this page.",
        ],
        &hop_invoice_href(code),
        "View your invoice",
        true,
    )
}

/// 4a. The processor answered and declined the card. Say only what the hop knows: nothing more
/// will be charged from THIS page — never a flat "nothing was charged".
pub(crate) fn card_refused_screen(code: &str) -> HopScreen {
    hop_screen(
        "Payment not completed — CoreSwift",
        "We could not finish the card payment",
        "The payment processor declined the card on this page. Nothing more will be charged from this page.",
        &[
            "Go back to your invoice to try again, or use a different card.",
            "If you already completed a payment, your invoice page shows it once the processor confirms it.",
        ],
        &hop_invoice_href(code),
        "Back to your invoice",
        false,
    )
}

/// 4b. The processor did not answer (transport error / its own 5xx) — the hop cannot tell whether
/// a hold exists, so it says if the bank shows one it will drop off instead of claiming "not charged".
pub(crate) fn card_unanswered_screen(code: &str) -> HopScreen {
    hop_screen(
        "Payment not confirmed — CoreSwift",
        "We could not confirm your card just now",
        "The payment processor did not answer this page, so we could not finish the card here. Nothing more will be charged from this page.",
        &[
            "If your bank shows a hold for this payment, it will drop off — an unfinished hold is released automatically.",
            "If the payment did go through, your invoice page shows it as soon as the processor confirms it.",
            "If nothing shows in a few minutes, go back to your invoice and try again, or reply to the sender.",
        ],
        &hop_invoice_href(code),
        "Back to your invoice",
        false,
    )
}

/// `GET /api/payment-webhooks/invoice-return?s=<payment>&token-id=<token>` — NMI's browser return:
/// completes the tokenized sale and answers EVERY arm with its own 200 screen. Confirmation stays
/// the signed webhook's job (the screen says "received — confirming…" until then).
pub async fn public_return_hop(
    State(s): State<AppState>,
    Query(q): Query<ReturnQuery>,
) -> Response {
    let base = hop_fallback_href();
    let Some(pid) = q.s.as_deref().and_then(|v| Uuid::parse_str(v).ok()) else {
        return render_hop(&missing_reference_screen(&base));
    };
    let row: Option<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT p.tenant_id, i.public_code, p.status, COALESCE(p.provider, '') FROM invoice_payments p
           JOIN invoices i ON i.id = p.invoice_id AND i.tenant_id = p.tenant_id
          WHERE p.id = $1",
    )
    .bind(pid)
    .fetch_optional(&s.db)
    .await
    .ok()
    .flatten();
    let Some((_tenant, code, status, provider)) = row else {
        return render_hop(&payment_not_found_screen(&base));
    };
    if provider == "nmi" {
        if let Some(token) = q.token_id.as_deref().or(q.token.as_deref()) {
            match payments::complete_nmi_return(&s, pid, token).await {
                Ok(_) => return render_hop(&confirming_screen(&code)),
                Err(e) => {
                    tracing::warn!(payment = %pid, error = %e, "NMI invoice return could not complete the card");
                    // The signed webhook may have landed while the card call was in flight, and the
                    // row is the only truth: a paid row is the confirming screen, never a refusal.
                    let now: Option<String> =
                        sqlx::query_scalar("SELECT status FROM invoice_payments WHERE id = $1")
                            .bind(pid)
                            .fetch_optional(&s.db)
                            .await
                            .ok()
                            .flatten();
                    if now.as_deref() == Some("paid") {
                        return render_hop(&confirming_screen(&code));
                    }
                    return match payments::classify_return_failure(&e) {
                        payments::ReturnFailure::Refused => render_hop(&card_refused_screen(&code)),
                        payments::ReturnFailure::Unanswered => {
                            render_hop(&card_unanswered_screen(&code))
                        }
                    };
                }
            }
        }
    }
    if matches!(status.as_str(), "failed" | "expired" | "cancelled") {
        return render_hop(&card_refused_screen(&code));
    }
    render_hop(&confirming_screen(&code))
}

#[cfg(test)]
mod return_hop_tests {
    use super::*;

    fn all_arms() -> Vec<HopScreen> {
        vec![
            missing_reference_screen("https://app.example"),
            payment_not_found_screen("https://app.example"),
            confirming_screen("inv123"),
            card_refused_screen("inv123"),
            card_unanswered_screen("inv123"),
        ]
    }

    #[test]
    fn every_arm_renders_a_self_contained_200_screen() {
        for scr in all_arms() {
            let r = render_hop(&scr);
            assert_eq!(r.status(), StatusCode::OK, "{}", scr.title);
            assert_eq!(
                r.headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok()),
                Some("text/html; charset=utf-8")
            );
            let h = scr.html();
            assert!(h.starts_with("<!doctype html>"), "not a whole page");
            assert!(h.contains("<style>"), "no inline style");
            assert!(
                h.contains("name=\"robots\" content=\"noindex\""),
                "no noindex"
            );
            assert!(!h.contains("<link"), "external asset");
            assert!(!h.contains("<script"), "external script");
            assert!(h.contains("</html>"));
        }
    }

    #[test]
    fn every_arm_has_one_link_to_the_invoice_or_the_business_page() {
        for scr in all_arms() {
            let h = scr.html();
            let links = h.matches("<a class=\"btn\"").count();
            assert_eq!(links, 1, "{} must carry exactly one link", scr.title);
        }
    }

    #[test]
    fn missing_reference_tells_the_buyer_what_to_do() {
        let h = missing_reference_screen("https://app.example/").html();
        assert!(h.contains("could not find your payment reference"));
        assert!(h.contains("Open the payment link from the invoice message again"));
        assert!(h.contains("Reply to the person who sent you the invoice"));
        assert!(h.contains("href=\"https://app.example/\""));
    }

    #[test]
    fn payment_not_found_is_a_screen_not_a_stack_trace() {
        let h = payment_not_found_screen("https://app.example").html();
        assert!(h.contains("We could not find that payment"));
        assert!(h.contains("href=\"https://app.example\""));
        assert!(!h.contains("ERROR") && !h.contains("panicked"));
    }

    #[test]
    fn the_confirming_screen_never_claims_paid() {
        let scr = confirming_screen("inv123");
        let h = scr.html();
        assert!(h.contains("Payment received — confirming…"));
        assert!(h.contains("href=\"/i/inv123\""));
        assert!(!scr.heading.contains("Paid"));
        assert!(h.contains("signed confirmation"));
    }

    #[test]
    fn a_refusal_says_nothing_more_will_be_charged_from_this_page() {
        let h = card_refused_screen("inv123").html();
        assert!(h.contains("Nothing more will be charged from this page"));
        assert!(!h.contains("Nothing was charged"));
        assert!(h.contains("href=\"/i/inv123\""));
    }

    #[test]
    fn an_unanswered_call_says_a_bank_hold_will_drop_off() {
        let h = card_unanswered_screen("inv123").html();
        assert!(h.contains("did not answer this page"));
        assert!(h.contains("If your bank shows a hold"));
        assert!(h.contains("it will drop off"));
        assert!(!h.contains("Nothing was charged"));
        assert!(h.contains("href=\"/i/inv123\""));
    }

    #[test]
    fn dynamic_values_are_escaped() {
        let h = card_refused_screen("<script>alert(1)</script>").html();
        assert!(!h.contains("<script>alert(1)</script>"));
        assert!(h.contains("&lt;script&gt;"));
    }

    #[test]
    fn the_invoice_page_shows_the_confirming_box_only_for_the_paid_hint() {
        let hint = paid_hint_box(true).expect("paid=1 must show a box");
        assert!(hint.contains("Payment received — confirming…"));
        assert!(CONFIRMING_STATE_BOX.contains("signed confirmation"));
        assert!(paid_hint_box(false).is_none());
    }
}
