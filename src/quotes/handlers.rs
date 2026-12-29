//! HTTP arms for quotes (kanban t_6adfc57b, Card 4).
//!
//! Three surfaces, ONE rule set (see `service`):
//!   * the console / issued-key API — `/api/quotes` and `/api/v1/quotes` (a signed-in session or an
//!     issued workspace key; the account comes from the credential);
//!   * the customer's phone page — `GET /q/:code` (branded HTML) with its JSON arms under
//!     `/api/public/quotes/:code` (accept, decline, question, pdf) — the long random code is the
//!     only credential and it resolves ONE quote root;
//!   * the PDF — `/api/quotes/:id/pdf` (console) and `/api/public/quotes/:code/pdf` (customer).

use axum::extract::{Extension, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use super::pdf::{self, QuotePdf, QuotePdfItem};
use super::service::{self, AcceptOutcome, ItemRow, QuoteInput, QuoteRow};

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn actor(c: &Claims) -> Option<Uuid> {
    Uuid::parse_str(&c.sub).ok()
}

async fn contact_of(db: &sqlx::PgPool, tenant: Uuid, contact_id: Uuid) -> (String, Option<String>) {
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
            let name = if name.is_empty() {
                e.clone().unwrap_or_else(|| "Customer".to_string())
            } else {
                name
            };
            (name, e)
        }
        None => ("Customer".to_string(), None),
    }
}

async fn branding_of(db: &sqlx::PgPool, tenant: Uuid) -> (String, String, Option<String>) {
    let b = crate::branding::booking_branding(db, tenant, &json!({})).await;
    let get_s = |k: &str| -> Option<String> {
        b.as_ref()
            .and_then(|v| v.get(k))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let name = get_s("name").unwrap_or_else(|| "Your quote".to_string());
    let primary = get_s("primary")
        .filter(|c| c.starts_with('#') && (c.len() == 7 || c.len() == 4))
        .unwrap_or_else(|| "#2563eb".to_string());
    let logo = get_s("logo_url");
    (name, primary, logo)
}

fn fmt_date(dt: DateTime<Utc>) -> String {
    dt.format("%B %-d, %Y").to_string()
}

fn fmt_datetime(dt: DateTime<Utc>) -> String {
    dt.format("%B %-d, %Y at %-I:%M %p UTC").to_string()
}

fn quote_json(q: &QuoteRow, items: &[ItemRow], customer: &str, email: &Option<String>) -> Value {
    let items_json: Vec<Value> = items
        .iter()
        .map(|i| {
            json!({
                "id": i.id,
                "product_id": i.product_id,
                "name": i.name,
                "description": i.description,
                "quantity": service::quantity_display(i.quantity_milli),
                "quantity_milli": i.quantity_milli,
                "unit_price_cents": i.unit_price_cents,
                "unit_price": service::money(i.unit_price_cents, &q.currency),
                "line_total_cents": i.line_total_cents,
                "line_total": service::money(i.line_total_cents, &q.currency),
            })
        })
        .collect();
    json!({
        "id": q.id,
        "contact_id": q.contact_id,
        "customer_name": customer,
        "customer_email": email,
        "deal_id": q.deal_id,
        "root_id": q.root_id,
        "version": q.version,
        "quote_number": q.quote_number,
        "status": q.status,
        "currency": q.currency,
        "items": items_json,
        "subtotal_cents": q.subtotal_cents,
        "subtotal": service::money(q.subtotal_cents, &q.currency),
        "discount_cents": q.discount_cents,
        "discount": service::money(q.discount_cents, &q.currency),
        "tax_rate_bp": q.tax_rate_bp,
        "tax_rate_percent": (q.tax_rate_bp as f64) / 100.0,
        "tax_rate": service::tax_rate_label(q.tax_rate_bp),
        "tax_cents": q.tax_cents,
        "tax": service::money(q.tax_cents, &q.currency),
        "total_cents": q.total_cents,
        "total": service::money(q.total_cents, &q.currency),
        "notes": q.notes,
        "terms": q.terms,
        "accepted_stage_id": q.accepted_stage_id,
        "expires_at": q.expires_at,
        "expires_date": fmt_date(q.expires_at),
        "sent_at": q.sent_at,
        "viewed_at": q.viewed_at,
        "accepted_at": q.accepted_at,
        "declined_at": q.declined_at,
        "decline_reason": q.decline_reason,
        "accepted_name": q.accepted_name,
        "require_signature": q.require_signature,
        "created_at": q.created_at,
        "updated_at": q.updated_at,
        "public_code": q.public_code,
        "public_url": format!("{}/q/{}", service::PUBLIC_BASE_URL, q.public_code),
    })
}

async fn detail_json(db: &sqlx::PgPool, tenant: Uuid, q: QuoteRow) -> Result<Value, AppError> {
    let items = service::get_items(db, tenant, q.id).await?;
    let (customer, email) = contact_of(db, tenant, q.contact_id).await;
    let versions = service::versions_of(db, tenant, q.root_id).await?;
    let events = service::events_of(db, tenant, q.root_id).await?;
    let deal: Option<(String, Option<Uuid>, Option<String>)> = sqlx::query_as(
        "SELECT o.name, o.stage_id, s.name
           FROM opportunities o
           LEFT JOIN pipeline_stages s ON s.id = o.stage_id
          WHERE o.id = $1 AND o.tenant_id = $2",
    )
    .bind(q.deal_id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let mut v = quote_json(&q, &items, &customer, &email);
    if let Some(obj) = v.as_object_mut() {
        obj.insert(
            "deal_name".into(),
            json!(deal.as_ref().map(|d| d.0.clone())),
        );
        obj.insert(
            "deal_stage_name".into(),
            json!(deal.as_ref().and_then(|d| d.2.clone())),
        );
        obj.insert("pdf_url".into(), json!(format!("/api/quotes/{}/pdf", q.id)));
        // Card 5: the signature request for this quote version, when one exists.
        let sig: Option<(
            Uuid,
            String,
            Option<String>,
            Option<chrono::DateTime<chrono::Utc>>,
            Option<String>,
            String,
        )> = sqlx::query_as(
            "SELECT id, status, signer_email, signed_at, fingerprint, public_code
                   FROM esign_documents
                  WHERE quote_id = $1 AND tenant_id = $2 AND status <> 'void'
                  ORDER BY created_at DESC LIMIT 1",
        )
        .bind(q.id)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
        obj.insert(
            "signing".into(),
            match sig {
                Some((id, status, signer_email, signed_at, fingerprint, code)) => json!({
                    "id": id,
                    "status": status,
                    "signer_email": signer_email,
                    "signed_at": signed_at,
                    "fingerprint": fingerprint,
                    "sign_url": format!("{}/sign/{}", crate::esign::service::PUBLIC_BASE_URL, code),
                }),
                None => Value::Null,
            },
        );
        obj.insert(
            "versions".into(),
            json!(versions
                .iter()
                .map(
                    |(id, version, status, total_cents, sent_at, accepted_at)| json!({
                        "id": id, "version": version, "status": status,
                        "total_cents": total_cents,
                        "total": service::money(*total_cents, &q.currency),
                        "sent_at": sent_at, "accepted_at": accepted_at,
                    })
                )
                .collect::<Vec<_>>()),
        );
        obj.insert(
            "events".into(),
            json!(events
                .iter()
                .map(|(kind, message, actor_name, version, created_at)| json!({
                    "kind": kind, "message": message, "actor_name": actor_name,
                    "version": version, "created_at": created_at,
                }))
                .collect::<Vec<_>>()),
        );
    }
    Ok(v)
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub status: Option<String>,
    pub contact_id: Option<Uuid>,
    pub deal_id: Option<Uuid>,
    pub limit: Option<i64>,
}

/// `GET /api/quotes` — every quote in the account, newest version of each root, newest first.
pub async fn list_quotes(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(qy): Query<ListQuery>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let limit = qy.limit.unwrap_or(200).clamp(1, 500);
    let status = qy
        .status
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_lowercase);
    if let Some(st) = status.as_deref() {
        if !["draft", "sent", "viewed", "accepted", "declined", "expired"].contains(&st) {
            return Err(AppError::Validation(format!(
                "unknown status \"{}\" — use draft, sent, viewed, accepted, declined or expired",
                st
            )));
        }
    }
    #[derive(sqlx::FromRow)]
    struct QuoteListRow {
        id: Uuid,
        contact_id: Uuid,
        deal_id: Option<Uuid>,
        quote_number: String,
        version: i32,
        status: String,
        currency: String,
        public_code: String,
        subtotal_cents: i64,
        discount_cents: i64,
        total_cents: i64,
        tax_rate_bp: i32,
        expires_at: DateTime<Utc>,
        created_at: DateTime<Utc>,
        sent_at: Option<DateTime<Utc>>,
        viewed_at: Option<DateTime<Utc>>,
        accepted_at: Option<DateTime<Utc>>,
        root_id: Uuid,
        customer_name: Option<String>,
        customer_email: Option<String>,
        deal_name: Option<String>,
        notes: Option<String>,
        terms: Option<String>,
    }
    let rows: Vec<QuoteListRow> = sqlx::query_as(
        "SELECT DISTINCT ON (q.root_id)
                q.id, q.contact_id, q.deal_id, q.quote_number, q.version, q.status, q.currency,
                q.public_code, q.subtotal_cents, q.discount_cents, q.total_cents, q.tax_rate_bp,
                q.expires_at, q.created_at, q.sent_at, q.viewed_at, q.accepted_at,
                q.root_id,
                NULLIF(trim(COALESCE(ct.first_name, '') || ' ' || COALESCE(ct.last_name, '')), '') AS customer_name,
                ct.email AS customer_email, o.name AS deal_name,
                NULLIF(trim(COALESCE(q.notes, '')), '') AS notes,
                NULLIF(trim(COALESCE(q.terms, '')), '') AS terms
           FROM quotes q
           JOIN contacts ct ON ct.id = q.contact_id AND ct.tenant_id = q.tenant_id
           LEFT JOIN opportunities o ON o.id = q.deal_id AND o.tenant_id = q.tenant_id
          WHERE q.tenant_id = $1
            AND ($2::text IS NULL OR q.status = $2)
            AND ($3::uuid IS NULL OR q.contact_id = $3)
            AND ($4::uuid IS NULL OR q.deal_id = $4)
          ORDER BY q.root_id, q.version DESC",
    )
    .bind(t)
    .bind(status.as_deref())
    .bind(qy.contact_id)
    .bind(qy.deal_id)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;
    let mut list: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id, "contact_id": r.contact_id, "deal_id": r.deal_id,
                "quote_number": r.quote_number, "version": r.version, "status": r.status,
                "currency": r.currency, "public_code": r.public_code,
                "subtotal_cents": r.subtotal_cents, "discount_cents": r.discount_cents,
                "total_cents": r.total_cents,
                "subtotal": service::money(r.subtotal_cents, &r.currency),
                "discount": service::money(r.discount_cents, &r.currency),
                "total": service::money(r.total_cents, &r.currency),
                "tax_rate_bp": r.tax_rate_bp, "tax_rate": service::tax_rate_label(r.tax_rate_bp),
                "expires_at": r.expires_at, "expires_date": fmt_date(r.expires_at),
                "created_at": r.created_at, "sent_at": r.sent_at, "viewed_at": r.viewed_at,
                "accepted_at": r.accepted_at, "root_id": r.root_id,
                "customer_name": r.customer_name, "customer_email": r.customer_email,
                "deal_name": r.deal_name, "notes": r.notes, "terms": r.terms,
                "public_url": format!("{}/q/{}", service::PUBLIC_BASE_URL, r.public_code),
            })
        })
        .collect();
    list.sort_by(|a, b| {
        let ta = a.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
        let tb = b.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
        tb.cmp(ta)
    });
    list.truncate(limit as usize);
    Ok(Json(json!({ "quotes": list })))
}

/// `POST /api/quotes` — create a draft quote.
pub async fn create_quote(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<QuoteInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = service::create_quote(&s.db, t, actor(&c), body).await?;
    let d = detail_json(&s.db, t, row).await?;
    Ok((StatusCode::CREATED, Json(d)))
}

/// `GET /api/quotes/:id` — one quote version with items, versions, events and both links.
pub async fn get_quote(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = service::get_quote(&s.db, t, id).await?;
    Ok(Json(detail_json(&s.db, t, row).await?))
}

/// `PUT /api/quotes/:id` — save edits. A draft changes in place; a sent quote is locked and the
/// edit creates a new draft VERSION (the response carries `new_version: true` and the new id).
pub async fn update_quote(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<QuoteInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let (row, new_version) = service::update_quote(&s.db, t, actor(&c), id, body).await?;
    let mut d = detail_json(&s.db, t, row).await?;
    if let Some(obj) = d.as_object_mut() {
        obj.insert("new_version".into(), json!(new_version));
    }
    Ok(Json(d))
}

/// `DELETE /api/quotes/:id` — delete a DRAFT (a sent quote is part of the record).
pub async fn delete_quote(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let q = service::get_quote(&s.db, t, id).await?;
    if q.status != "draft" {
        return Err(AppError::Conflict(
            "A sent quote cannot be deleted — it is the record of what the customer was shown."
                .into(),
        ));
    }
    sqlx::query("DELETE FROM quotes WHERE id = $1 AND tenant_id = $2 AND status = 'draft'")
        .bind(id)
        .bind(t)
        .execute(&s.db)
        .await
        .map_err(AppError::Database)?;
    Ok(Json(json!({ "deleted": true })))
}

/// `POST /api/quotes/:id/send` — lock the quote and get the customer link.
pub async fn send_quote(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = service::send_quote(&s.db, t, id).await?;
    if row.require_signature {
        // "Require signature" (Card 5): sending also starts the signature request (locks the quote
        // PDF, fingerprints it, emails the signer the /sign link). Idempotent on repeat sends.
        let doc = crate::esign::service::ensure_quote_request(
            &s,
            t,
            actor(&c),
            &row,
            None,
            None,
            None,
            None,
        )
        .await?;
        tracing::info!(quote = %row.id, document = %doc.id, "quote sent with a signature request");
    }
    Ok(Json(detail_json(&s.db, t, row).await?))
}

/// `POST /api/quotes/:id/revise` — start the next version as a draft.
pub async fn revise_quote(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = service::revise_quote(&s.db, t, actor(&c), id).await?;
    Ok((StatusCode::CREATED, Json(detail_json(&s.db, t, row).await?)))
}

/// `GET /api/quotes/:id/pdf` — the PDF, from the stored cents (same figures as the screen).
pub async fn quote_pdf(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row = service::get_quote(&s.db, t, id).await?;
    let bytes = build_pdf(&s.db, &row).await?;
    Ok(pdf_response(bytes, &row))
}

fn pdf_response(bytes: Vec<u8>, q: &QuoteRow) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    let name = format!("{}-v{}.pdf", q.quote_number, q.version);
    if let Ok(v) = HeaderValue::from_str(&format!("inline; filename=\"{}\"", name)) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    (StatusCode::OK, headers, bytes).into_response()
}

pub(crate) async fn quote_pdf_lines(
    db: &sqlx::PgPool,
    q: &QuoteRow,
) -> Result<Vec<pdf::Line>, AppError> {
    let items = service::get_items(db, q.tenant_id, q.id).await?;
    let (customer, email) = contact_of(db, q.tenant_id, q.contact_id).await;
    let (business, _primary, _logo) = branding_of(db, q.tenant_id).await;
    let pdf_items: Vec<QuotePdfItem> = items
        .iter()
        .map(|i| QuotePdfItem {
            name: i.name.clone(),
            description: i.description.clone(),
            quantity: service::quantity_display(i.quantity_milli),
            unit_price: service::money(i.unit_price_cents, &q.currency),
            line_total: service::money(i.line_total_cents, &q.currency),
        })
        .collect();
    let issued = q
        .sent_at
        .unwrap_or(q.created_at)
        .format("%B %-d, %Y")
        .to_string();
    let doc = QuotePdf {
        business_name: business,
        quote_number: q.quote_number.clone(),
        version: q.version,
        status: q.status.clone(),
        customer_name: customer,
        customer_email: email,
        issued_at: issued,
        expires_at: fmt_date(q.expires_at),
        items: pdf_items,
        subtotal: service::money(q.subtotal_cents, &q.currency),
        discount: service::money(q.discount_cents, &q.currency),
        tax_rate: service::tax_rate_label(q.tax_rate_bp),
        tax: service::money(q.tax_cents, &q.currency),
        total: service::money(q.total_cents, &q.currency),
        notes: q.notes.clone(),
        terms: q.terms.clone(),
        footer: format!(
            "Quote {} - version {} - {}",
            q.quote_number,
            q.version,
            service::money(q.total_cents, &q.currency)
        ),
    };
    Ok(pdf::quote_lines(&doc))
}

/// The quote's own PDF bytes (the same renderer the console and customer doors serve).
pub(crate) async fn quote_pdf_bytes(db: &sqlx::PgPool, q: &QuoteRow) -> Result<Vec<u8>, AppError> {
    let lines = quote_pdf_lines(db, q).await?;
    Ok(pdf::render_lines(&lines, None))
}

async fn build_pdf(db: &sqlx::PgPool, q: &QuoteRow) -> Result<Vec<u8>, AppError> {
    quote_pdf_bytes(db, q).await
}

// ── The customer's public door (long random code, no account needed) ────────────────────────────

fn public_payload(q: &QuoteRow, items: &[ItemRow], customer: &str, business: &str) -> Value {
    let can_accept = matches!(q.status.as_str(), "sent" | "viewed") && q.expires_at > Utc::now();
    json!({
        "quote_number": q.quote_number,
        "version": q.version,
        "status": q.status,
        "currency": q.currency,
        "business_name": business,
        "customer_name": customer,
        "issued_at": q.sent_at,
        "expires_at": q.expires_at,
        "expires_date": fmt_date(q.expires_at),
        "accepted_at": q.accepted_at,
        "accepted_name": q.accepted_name,
        "declined_at": q.declined_at,
        "decline_reason": q.decline_reason,
        "items": items.iter().map(|i| json!({
            "name": i.name, "description": i.description,
            "quantity": service::quantity_display(i.quantity_milli),
            "unit_price_cents": i.unit_price_cents,
            "unit_price": service::money(i.unit_price_cents, &q.currency),
            "line_total_cents": i.line_total_cents,
            "line_total": service::money(i.line_total_cents, &q.currency),
        })).collect::<Vec<_>>(),
        "subtotal_cents": q.subtotal_cents,
        "subtotal": service::money(q.subtotal_cents, &q.currency),
        "discount_cents": q.discount_cents,
        "discount": service::money(q.discount_cents, &q.currency),
        "tax_rate_bp": q.tax_rate_bp,
        "tax_rate": service::tax_rate_label(q.tax_rate_bp),
        "tax_cents": q.tax_cents,
        "tax": service::money(q.tax_cents, &q.currency),
        "total_cents": q.total_cents,
        "total": service::money(q.total_cents, &q.currency),
        "notes": q.notes,
        "terms": q.terms,
        "can_accept": can_accept && !q.require_signature,
        "require_signature": q.require_signature,
        "pdf_url": format!("/api/public/quotes/{}/pdf", q.public_code),
    })
}

/// The signing link for a quote that says "Require signature" (None when there is no live request).
pub(crate) async fn esign_sign_url(
    db: &sqlx::PgPool,
    tenant: Uuid,
    quote_id: Uuid,
) -> Option<String> {
    let code: Option<String> = sqlx::query_scalar(
        "SELECT public_code FROM esign_documents
          WHERE quote_id = $1 AND tenant_id = $2 AND status <> 'void'
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(quote_id)
    .bind(tenant)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    code.map(|c| format!("{}/sign/{}", crate::esign::service::PUBLIC_BASE_URL, c))
}

async fn with_sign_url(db: &sqlx::PgPool, q: &QuoteRow, mut payload: Value) -> Value {
    if let Some(obj) = payload.as_object_mut() {
        let url = if q.require_signature {
            esign_sign_url(db, q.tenant_id, q.id).await
        } else {
            None
        };
        obj.insert("sign_url".into(), json!(url));
    }
    payload
}

/// `GET /api/public/quotes/:code` — the quote on the customer's page (marks it viewed).
pub async fn public_quote(
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let Some(q) = service::find_by_code(&s.db, &code).await? else {
        return Err(AppError::NotFound("This quote link is not active.".into()));
    };
    let q = service::record_view(&s.db, q).await?;
    let items = service::get_items(&s.db, q.tenant_id, q.id).await?;
    let (customer, _) = contact_of(&s.db, q.tenant_id, q.contact_id).await;
    let (business, _p, _l) = branding_of(&s.db, q.tenant_id).await;
    let payload = public_payload(&q, &items, &customer, &business);
    Ok(Json(with_sign_url(&s.db, &q, payload).await))
}

#[derive(Debug, Deserialize)]
pub struct AcceptBody {
    #[serde(default)]
    pub name: Option<String>,
}

/// `POST /api/public/quotes/:code/accept` — accepted on the customer's phone. Moves the deal,
/// records the time, refuses an expired quote.
pub async fn public_accept(
    State(s): State<AppState>,
    Path(code): Path<String>,
    Json(body): Json<AcceptBody>,
) -> ApiResult<impl IntoResponse> {
    let (outcome, q, items) = service::accept_by_code(&s, &code, body.name.as_deref()).await?;
    let (customer, _) = contact_of(&s.db, q.tenant_id, q.contact_id).await;
    let (business, _p, _l) = branding_of(&s.db, q.tenant_id).await;
    let already = matches!(outcome, AcceptOutcome::AlreadyAccepted(_));
    let mut payload = public_payload(&q, &items, &customer, &business);
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("already_accepted".into(), json!(already));
        obj.insert(
            "accepted_time".into(),
            json!(q.accepted_at.map(fmt_datetime)),
        );
    }
    let payload = with_sign_url(&s.db, &q, payload).await;
    Ok(Json(payload))
}

#[derive(Debug, Deserialize)]
pub struct DeclineBody {
    #[serde(default)]
    pub reason: Option<String>,
}

/// `POST /api/public/quotes/:code/decline`.
pub async fn public_decline(
    State(s): State<AppState>,
    Path(code): Path<String>,
    Json(body): Json<DeclineBody>,
) -> ApiResult<impl IntoResponse> {
    let q = service::decline_by_code(&s.db, &code, body.reason.as_deref()).await?;
    let items = service::get_items(&s.db, q.tenant_id, q.id).await?;
    let (customer, _) = contact_of(&s.db, q.tenant_id, q.contact_id).await;
    let (business, _p, _l) = branding_of(&s.db, q.tenant_id).await;
    let payload = public_payload(&q, &items, &customer, &business);
    Ok(Json(with_sign_url(&s.db, &q, payload).await))
}

#[derive(Debug, Deserialize)]
pub struct QuestionBody {
    pub message: String,
    #[serde(default)]
    pub name: Option<String>,
}

/// `POST /api/public/quotes/:code/question`.
pub async fn public_question(
    State(s): State<AppState>,
    Path(code): Path<String>,
    Json(body): Json<QuestionBody>,
) -> ApiResult<impl IntoResponse> {
    service::ask_question(&s.db, &code, &body.message, body.name.as_deref()).await?;
    Ok(Json(
        json!({ "ok": true, "message": "Thanks — your question was sent. We will reply to you shortly." }),
    ))
}

/// `GET /api/public/quotes/:code/pdf` — the customer's PDF.
pub async fn public_pdf(
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let Some(q) = service::find_by_code(&s.db, &code).await? else {
        return Err(AppError::NotFound("This quote link is not active.".into()));
    };
    let bytes = build_pdf(&s.db, &q).await?;
    Ok(pdf_response(bytes, &q))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// `GET /q/:code` — the branded customer page (works on a phone).
pub async fn public_page(State(s): State<AppState>, Path(code): Path<String>) -> Response {
    let q = match service::find_by_code(&s.db, &code).await {
        Ok(Some(q)) => match service::record_view(&s.db, q).await {
            Ok(q) => q,
            Err(_) => return not_active_page(),
        },
        _ => return not_active_page(),
    };
    let items = match service::get_items(&s.db, q.tenant_id, q.id).await {
        Ok(i) => i,
        Err(_) => return not_active_page(),
    };
    let (customer, _) = contact_of(&s.db, q.tenant_id, q.contact_id).await;
    let (business, primary, logo) = branding_of(&s.db, q.tenant_id).await;
    let sign_url = if q.require_signature {
        esign_sign_url(&s.db, q.tenant_id, q.id).await
    } else {
        None
    };
    Html(page_html(
        &q,
        &items,
        &customer,
        &business,
        &primary,
        logo.as_deref(),
        &code,
        sign_url.as_deref(),
    ))
    .into_response()
}

fn not_active_page() -> Response {
    (
        StatusCode::NOT_FOUND,
        Html(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <title>Quote not available</title></head>\
             <body style=\"font-family:-apple-system,Segoe UI,Roboto,sans-serif;padding:40px 20px;text-align:center\">\
             <h1 style=\"font-size:20px\">This quote link is not active</h1>\
             <p>Check the link in your message, or reply to the person who sent it.</p></body></html>",
        ),
    )
        .into_response()
}

fn page_html(
    q: &QuoteRow,
    items: &[ItemRow],
    customer: &str,
    business: &str,
    primary: &str,
    logo: Option<&str>,
    code: &str,
    sign_url: Option<&str>,
) -> String {
    let open = matches!(q.status.as_str(), "sent" | "viewed") && q.expires_at > Utc::now();
    let status_label = match q.status.as_str() {
        "sent" | "viewed" => "Awaiting your answer",
        "accepted" => "Accepted",
        "declined" => "Declined",
        "expired" => "Expired",
        _ => "Draft",
    };
    let mut rows = String::new();
    for it in items {
        rows.push_str(&format!(
            "<tr><td><strong>{}</strong>{}</td><td class=\"qty\">{} &times; {}</td><td class=\"num\">{}</td></tr>",
            esc(&it.name),
            it.description
                .as_deref()
                .filter(|d| !d.trim().is_empty())
                .map(|d| format!("<div class=\"desc\">{}</div>", esc(d)))
                .unwrap_or_default(),
            esc(&service::quantity_display(it.quantity_milli)),
            esc(&service::money(it.unit_price_cents, &q.currency)),
            esc(&service::money(it.line_total_cents, &q.currency)),
        ));
    }
    if rows.is_empty() {
        rows.push_str(
            "<tr><td colspan=\"3\" class=\"desc\">This quote has no line items.</td></tr>",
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
    let state_box = if q.status == "accepted" {
        format!(
            "<div class=\"state ok\"><strong>Accepted</strong> — thank you{}. Recorded {}.</div>",
            q.accepted_name
                .as_deref()
                .map(|n| format!(", {}", esc(n)))
                .unwrap_or_default(),
            esc(&q.accepted_at.map(fmt_datetime).unwrap_or_default())
        )
    } else if q.status == "declined" {
        format!(
            "<div class=\"state no\"><strong>Declined</strong>{}. Changed your mind? Reply to the person who sent it.</div>",
            q.decline_reason
                .as_deref()
                .map(|r| format!(" — {}", esc(r)))
                .unwrap_or_default()
        )
    } else if q.status == "expired" {
        "<div class=\"state no\"><strong>This quote has expired.</strong> Ask a question below and we can send a fresh one.</div>".to_string()
    } else {
        String::new()
    };
    let actions = if open {
        // "Require signature" (Card 5): the plain Accept button is replaced by the signing door.
        if q.require_signature {
            match sign_url {
                Some(u) => format!(
                    r#"<div class="card"><h3>This quote needs your signature</h3>
<p class="desc">Open the signing page, type or draw your name and tick the box agreeing to sign electronically. Signing accepts this quote for you.</p>
<div class="actions">
  <a class="btn primary" style="text-align:center;text-decoration:none" href="{}">Review and sign this quote</a>
</div>
</div>"#,
                    esc(u)
                ),
                None => "<div class=\"state no\"><strong>A signature is needed.</strong> Ask a question below and we will send you the signing link again.</div>".to_string(),
            }
        } else {
            format!(
                r#"<div class="actions">
  <button class="btn primary" id="acceptBtn" onclick="acceptQuote()">Accept this quote</button>
  <button class="btn ghost" id="declineBtn" onclick="declineQuote()">Decline</button>
</div>"#
            )
        }
    } else {
        String::new()
    };
    let actions = if !actions.is_empty() {
        format!(
            r#"{actions}
<div id="askBox" class="card">
  <h3>Ask a question</h3>
  <textarea id="questionText" rows="3" placeholder="What would you like to know?"></textarea>
  <input type="text" id="askName" placeholder="Your name (optional)">
  <button class="btn" onclick="askQuestion()">Send question</button>
</div>"#
        )
    } else {
        String::new()
    };
    let notes = q
        .notes
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .map(|n| format!("<div class=\"card\"><h3>Notes</h3><p>{}</p></div>", esc(n)))
        .unwrap_or_default();
    let terms = q
        .terms
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .map(|t| format!("<div class=\"card\"><h3>Terms</h3><p>{}</p></div>", esc(t)))
        .unwrap_or_default();

    format!(
        r##"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Quote {number} — {business}</title>
<style>
  :root {{ --primary: {primary}; --ink:#111827; --muted:#6b7280; --line:#e5e7eb; --bg:#f6f7f9; }}
  * {{ box-sizing: border-box; }}
  body {{ margin:0; font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Helvetica,Arial,sans-serif; background:var(--bg); color:var(--ink); }}
  header {{ background:var(--primary); color:#fff; padding:18px 16px; display:flex; align-items:center; gap:10px; }}
  header .logo {{ max-height:34px; max-width:140px; background:#fff; border-radius:6px; padding:2px 4px; }}
  header h1 {{ margin:0; font-size:18px; font-weight:700; }}
  main {{ max-width:680px; margin:0 auto; padding:16px; }}
  .card {{ background:#fff; border:1px solid var(--line); border-radius:12px; padding:16px; margin-top:14px; }}
  .card h3 {{ margin:0 0 8px; font-size:15px; }}
  .meta {{ display:flex; flex-wrap:wrap; gap:8px 18px; font-size:13px; color:var(--muted); }}
  .badge {{ display:inline-block; padding:3px 10px; border-radius:999px; font-size:12px; font-weight:600; background:#eef2ff; color:var(--primary); }}
  table {{ width:100%; border-collapse:collapse; margin-top:10px; font-size:14px; }}
  td {{ padding:9px 4px; border-bottom:1px solid var(--line); vertical-align:top; }}
  td.num, th.num {{ text-align:right; white-space:nowrap; }}
  td.qty {{ white-space:nowrap; color:var(--muted); font-size:13px; }}
  .desc {{ color:var(--muted); font-size:12.5px; margin-top:3px; }}
  .sums {{ margin-top:12px; font-size:14px; }}
  .sums div {{ display:flex; justify-content:space-between; padding:4px 0; }}
  .sums .total {{ font-size:19px; font-weight:800; border-top:2px solid var(--ink); margin-top:6px; padding-top:8px; }}
  .actions {{ display:flex; gap:10px; margin-top:16px; }}
  .btn {{ flex:1; padding:13px 14px; border-radius:10px; border:1px solid var(--line); background:#fff; font-size:15px; font-weight:600; cursor:pointer; color:var(--ink); }}
  .btn.primary {{ background:var(--primary); border-color:var(--primary); color:#fff; }}
  .btn.ghost {{ color:#b91c1c; }}
  textarea, input {{ width:100%; padding:10px; border:1px solid var(--line); border-radius:8px; font-size:15px; margin:6px 0; font-family:inherit; }}
  .state {{ margin-top:14px; padding:12px 14px; border-radius:10px; font-size:14px; }}
  .state.ok {{ background:#ecfdf5; border:1px solid #a7f3d0; }}
  .state.no {{ background:#fef2f2; border:1px solid #fecaca; }}
  #toast {{ position:fixed; left:50%; bottom:18px; transform:translateX(-50%); background:#111827; color:#fff; padding:10px 16px; border-radius:10px; font-size:14px; display:none; max-width:90vw; }}
  a.pdf {{ display:inline-block; margin-top:10px; font-size:13px; color:var(--primary); }}
  @media (max-width: 420px) {{ .actions {{ flex-direction:column; }} }}
</style></head>
<body>
<header>{logo_html}<h1>{business}</h1></header>
<main>
  <div class="card">
    <div class="meta">
      <span class="badge">{status_label}</span>
      <span>Quote {number} (version {version})</span>
      <span>Prepared for {customer}</span>
    </div>
    <table>{rows}</table>
    <div class="sums">
      <div><span>Subtotal</span><span>{subtotal}</span></div>
      <div><span>Discount</span><span>-{discount}</span></div>
      <div><span>Tax ({tax_rate})</span><span>{tax}</span></div>
      <div class="total"><span>Total</span><span>{total}</span></div>
    </div>
    <div class="meta" style="margin-top:10px"><span>Valid until {expires}</span></div>
    <a class="pdf" href="/api/public/quotes/{code}/pdf" target="_blank" rel="noopener">Download the PDF</a>
  </div>
  {state_box}
  {notes}
  {terms}
  {actions}
</main>
<div id="toast"></div>
<script>
  var CODE = {code_json};
  function toast(msg) {{
    var t = document.getElementById('toast');
    t.textContent = msg; t.style.display = 'block';
    setTimeout(function () {{ t.style.display = 'none'; }}, 5000);
  }}
  function post(path, body) {{
    return fetch('/api/public/quotes/' + encodeURIComponent(CODE) + path, {{
      method: 'POST', headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify(body || {{}})
    }}).then(function (r) {{
      return r.json().catch(function () {{ return {{}}; }}).then(function (d) {{
        if (!r.ok) {{ throw new Error(d.error || d.message || ('Request failed (' + r.status + ')')); }}
        return d;
      }});
    }});
  }}
  function acceptQuote() {{
    var name = prompt('Your name (so we can confirm who accepted):') || '';
    var b = document.getElementById('acceptBtn');
    if (b) {{ b.disabled = true; b.textContent = 'Accepting…'; }}
    post('/accept', {{ name: name }}).then(function () {{
      toast('Accepted — thank you!'); setTimeout(function () {{ location.reload(); }}, 800);
    }}).catch(function (e) {{
      toast(e.message || String(e));
      if (b) {{ b.disabled = false; b.textContent = 'Accept this quote'; }}
    }});
  }}
  function declineQuote() {{
    var reason = prompt('Want to say why? (optional)') || '';
    post('/decline', {{ reason: reason }}).then(function () {{
      toast('Declined — we have let them know.'); setTimeout(function () {{ location.reload(); }}, 800);
    }}).catch(function (e) {{ toast(e.message || String(e)); }});
  }}
  function askQuestion() {{
    var msg = (document.getElementById('questionText').value || '').trim();
    var name = (document.getElementById('askName').value || '').trim();
    if (msg.length < 2) {{ toast('Write a question first.'); return; }}
    post('/question', {{ message: msg, name: name }}).then(function (d) {{
      document.getElementById('questionText').value = '';
      toast(d.message || 'Question sent.');
    }}).catch(function (e) {{ toast(e.message || String(e)); }});
  }}
</script>
</body></html>"##,
        number = esc(&q.quote_number),
        version = q.version,
        business = esc(business),
        customer = esc(customer),
        status_label = status_label,
        rows = rows,
        subtotal = esc(&service::money(q.subtotal_cents, &q.currency)),
        discount = esc(&service::money(q.discount_cents, &q.currency)),
        tax_rate = esc(&service::tax_rate_label(q.tax_rate_bp)),
        tax = esc(&service::money(q.tax_cents, &q.currency)),
        total = esc(&service::money(q.total_cents, &q.currency)),
        expires = esc(&fmt_date(q.expires_at)),
        code = esc(code),
        code_json = serde_json::to_string(code).unwrap_or_else(|_| "\"\"".to_string()),
        logo_html = logo_html,
        state_box = state_box,
        notes = notes,
        terms = terms,
        actions = actions,
        primary = esc(primary),
    )
}
