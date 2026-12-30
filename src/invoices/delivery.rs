//! Digital delivery (kanban t_134285b1, Card 6F): the paid purchase → the file.
//!
//! WHAT THIS MODULE OWNS
//!   * **A product's deliverables** — `product_deliveries` + `product_delivery_files`: one or more
//!     files held PRIVATELY in the app's own R2 bucket (the key is never a public URL), or a link
//!     (the next step), plus the words the buyer reads ("what happens next") and whether the files
//!     sit behind the private download page (`gate_page`) or are also listed on the thank-you page.
//!   * **The per-purchase access** — `delivery_access`: ONE row per paid invoice, minted only when
//!     the PROCESSOR confirms the payment (`payments::after_payment_committed` — the signed webhook
//!     or a seller-recorded payment, never the browser's return page). The code is 96 random hex
//!     chars, unrelated to the invoice, the contact or the product.
//!   * **The thank-you / download page** — `/d/<access code>`: the receipt (amount, items,
//!     discounts, date), the download(s) or next step, and what happens next. Works on a phone
//!     with no login: the long random per-purchase code IS the credential.
//!   * **The download hop** — `/d/<code>/f/<file id>?e=<unix>&s=<hmac>`: a short-lived signed
//!     per-purchase link (30 minutes). The signature key is that purchase's own code, so one
//!     purchase's link can never open another's file. A valid hop records the click, fires
//!     `DownloadClicked`, and 302s to a 5-minute presigned R2 URL — the bucket is never public.
//!   * **The receipt email** — the SAME `/d/<code>` link, in the ONE receipt email a purchase sends
//!     (`claim_receipt_line` claims the send with a conditional UPDATE, so a repeated webhook or a
//!     double-tapped Pay sends one receipt, not two).
//!   * **Revocation** — a FULL refund revokes the access (the page answers 410 and no hop works);
//!     a PARTIAL refund keeps it unless the seller revokes it. The seller can revoke and restore
//!     from the console/API, and "Resend my receipt" re-issues the link by email (`send_receipt`).
//!   * **Triggers** — `DigitalProductDelivered` (a paid purchase just got its download access) and
//!     `DownloadClicked` (a buyer opened one of their files).

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::invoices::handlers::{branding_of, contact_of, esc};
use crate::invoices::service::{self, InvoiceRow};
use crate::AppState;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::Json;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::{PgPool, Row};
use std::collections::HashMap;
use uuid::Uuid;

/// The most a single deliverable file may weigh. Base64 in a JSON body: the route's body limit is
/// raised to fit this (see `invoices::routes` — the upload arm carries its own limit).
pub const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
/// How long a signed download hop lives (seconds). The R2 presigned URL it redirects to lives 5
/// minutes; the page mints fresh hops on every visit, so a lost link is simply reopened.
pub const LINK_TTL_SECS: i64 = 1800;
/// The page path of one purchase's downloads: `/d/<access code>`.
pub fn delivery_path(code: &str) -> String {
    format!("/d/{code}")
}
/// The absolute address printed on the page and in the receipt email.
pub fn delivery_url(code: &str) -> String {
    format!("{}{}", service::PUBLIC_BASE_URL, delivery_path(code))
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProductDeliveryRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub product_id: Uuid,
    pub enabled: bool,
    pub gate_page: bool,
    pub next_step: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DeliverableRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub delivery_id: Uuid,
    pub position: i32,
    pub title: String,
    pub kind: String,
    pub r2_key: Option<String>,
    pub file_name: Option<String>,
    pub content_type: Option<String>,
    pub byte_size: Option<i64>,
    pub url: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AccessRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub invoice_id: Uuid,
    pub contact_id: Uuid,
    pub access_code: String,
    pub status: String,
    pub revoked_at: Option<DateTime<Utc>>,
    pub revoked_reason: Option<String>,
    pub revoked_by: Option<Uuid>,
    pub receipt_sent_at: Option<DateTime<Utc>>,
    pub last_access_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A deliverable as the buyer's page sees it: the file's own fields plus the product's gate.
#[derive(Debug, Clone, sqlx::FromRow)]
struct BuyerFileRow {
    id: Uuid,
    title: String,
    kind: String,
    file_name: Option<String>,
    byte_size: Option<i64>,
    gate_page: bool,
    product_name: String,
}

/// One download click on a delivery link.
#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
struct DownloadRow {
    id: Uuid,
    file_id: Option<Uuid>,
    title: String,
    kind: String,
    created_at: DateTime<Utc>,
}

pub fn new_access_code() -> String {
    format!(
        "{}{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    )
}

// ── signed download hops ────────────────────────────────────────────────────────────────────────
// The signature key is the purchase's own access code: a hop minted for one purchase cannot be
// validated by another, and the expiry is inside the signed message so it cannot be stretched.

pub fn sign_hop(access_code: &str, file_id: Uuid, exp: i64) -> String {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(access_code.as_bytes()) else {
        return String::new();
    };
    mac.update(format!("dl:{file_id}:{exp}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// The expiring, per-purchase link to one deliverable: `/d/<code>/f/<file id>?e=<unix>&s=<hmac>`.
pub fn hop_path(access_code: &str, file_id: Uuid, now_unix: i64) -> String {
    let exp = now_unix + LINK_TTL_SECS;
    format!(
        "/d/{access_code}/f/{file_id}?e={exp}&s={}",
        sign_hop(access_code, file_id, exp)
    )
}

fn verify_hop(access_code: &str, file_id: Uuid, e: i64, s: &str, now_unix: i64) -> bool {
    if e < now_unix {
        return false;
    }
    let Ok(sig) = hex::decode(s) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(access_code.as_bytes()) else {
        return false;
    };
    mac.update(format!("dl:{file_id}:{e}").as_bytes());
    mac.verify_slice(&sig).is_ok()
}

// ── which products of an invoice carry a deliverable ───────────────────────────────────────────

/// The products on this invoice whose digital delivery is switched on: the invoice's own lines
/// plus the products behind any accepted order bump (its line names the offer, the offer names the
/// product). A one-click upsell is its own invoice and is resolved the same way, from its own lines.
async fn deliverable_products(db: &PgPool, tenant: Uuid, invoice_id: Uuid) -> Vec<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT DISTINCT pd.product_id
           FROM public.product_deliveries pd
          WHERE pd.tenant_id = $1 AND pd.enabled = true
            AND pd.product_id IN (
                  SELECT ii.product_id FROM public.invoice_items ii
                   WHERE ii.invoice_id = $2 AND ii.tenant_id = $1 AND ii.product_id IS NOT NULL
                  UNION
                  SELECT co.product_id FROM public.invoice_items ii
                    JOIN public.checkout_offers co
                      ON co.id = ii.checkout_offer_id AND co.tenant_id = ii.tenant_id
                   WHERE ii.invoice_id = $2 AND ii.tenant_id = $1
                     AND ii.checkout_offer_id IS NOT NULL AND co.product_id IS NOT NULL)
          ORDER BY 1",
    )
    .bind(tenant)
    .bind(invoice_id)
    .fetch_all(db)
    .await
    .unwrap_or_default()
}

/// The buyer-visible deliverables of one invoice (every enabled deliverable of every delivered
/// product), in product order then the seller's own order.
async fn buyer_files(db: &PgPool, tenant: Uuid, invoice_id: Uuid) -> Vec<BuyerFileRow> {
    let products = deliverable_products(db, tenant, invoice_id).await;
    if products.is_empty() {
        return Vec::new();
    }
    sqlx::query_as::<_, BuyerFileRow>(
        "SELECT f.id, f.title, f.kind, f.file_name, f.byte_size, pd.gate_page,
                p.name AS product_name
           FROM public.product_delivery_files f
           JOIN public.product_deliveries pd ON pd.id = f.delivery_id AND pd.tenant_id = f.tenant_id
           JOIN public.products p ON p.id = pd.product_id AND p.tenant_id = pd.tenant_id
          WHERE f.tenant_id = $1 AND pd.enabled = true AND pd.product_id = ANY($2)
          ORDER BY p.name ASC, pd.id ASC, f.position ASC, f.created_at ASC",
    )
    .bind(tenant)
    .bind(&products)
    .fetch_all(db)
    .await
    .unwrap_or_default()
}

/// The seller's "what happens next" sentence for this purchase (first non-empty, in product order).
async fn next_step_text(db: &PgPool, tenant: Uuid, invoice_id: Uuid) -> Option<String> {
    let products = deliverable_products(db, tenant, invoice_id).await;
    if products.is_empty() {
        return None;
    }
    let rows: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT pd.next_step
           FROM public.product_deliveries pd
          WHERE pd.tenant_id = $1 AND pd.enabled = true AND pd.product_id = ANY($2)
          ORDER BY pd.created_at ASC",
    )
    .bind(tenant)
    .bind(&products)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    rows.into_iter()
        .flatten()
        .map(|s| s.trim().to_string())
        .find(|s| !s.is_empty())
}

// ── the paid moment: create the access, once ───────────────────────────────────────────────────

/// Called from `payments::after_payment_committed` when an invoice is paid IN FULL (the signed
/// webhook, a seller-recorded payment or an accepted upsell's own invoice — never the browser's
/// return page). An invoice that carries no open digital deliverable gets no row and nothing fires.
///
/// ONE row per invoice: the unique index on `(tenant_id, invoice_id)` turns a repeated webhook or a
/// double-tapped Pay into a no-op, and the trigger fires only for the call that inserted the row.
pub async fn on_invoice_paid(state: &AppState, inv: &InvoiceRow) {
    let db = &state.db;
    let products = deliverable_products(db, inv.tenant_id, inv.id).await;
    if products.is_empty() {
        return;
    }
    let code = new_access_code();
    let inserted: Result<Option<Uuid>, sqlx::Error> = sqlx::query_scalar(
        "INSERT INTO public.delivery_access (tenant_id, invoice_id, contact_id, access_code)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (tenant_id, invoice_id) DO NOTHING
         RETURNING id",
    )
    .bind(inv.tenant_id)
    .bind(inv.id)
    .bind(inv.contact_id)
    .bind(&code)
    .fetch_optional(db)
    .await;
    match inserted {
        Ok(Some(_)) => {
            service::fire_trigger(db, inv.tenant_id, inv.contact_id, "DigitalProductDelivered")
                .await;
        }
        Ok(None) => {}
        Err(e) => {
            tracing::warn!(error = %e, invoice = %inv.id, "digital delivery access could not be created");
        }
    }
}

/// A FULL refund (the money kept is zero) ends the download access. A partial refund leaves the
/// access in place unless the seller revokes it (the console/API revoke arm).
pub async fn on_full_refund(db: &PgPool, tenant: Uuid, invoice_id: Uuid, reason: &str) {
    let _ = sqlx::query(
        "UPDATE public.delivery_access
            SET status = 'revoked', revoked_at = NOW(), revoked_reason = $3, updated_at = NOW()
          WHERE tenant_id = $1 AND invoice_id = $2 AND status = 'active'",
    )
    .bind(tenant)
    .bind(invoice_id)
    .bind(reason)
    .execute(db)
    .await;
}

/// The access row of one invoice, if it has one.
pub async fn access_for_invoice(db: &PgPool, tenant: Uuid, invoice_id: Uuid) -> Option<AccessRow> {
    sqlx::query_as::<_, AccessRow>(
        "SELECT * FROM public.delivery_access WHERE tenant_id = $1 AND invoice_id = $2",
    )
    .bind(tenant)
    .bind(invoice_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

// ── the receipt email ──────────────────────────────────────────────────────────────────────────

/// Claim the ONE receipt that carries the download link. Returns the extra lines for the receipt
/// body when THIS call won the claim, or None when the purchase has no active delivery or its
/// receipt already went out. The conditional UPDATE is the whole one-receipt rule: a second
/// payment notice for the same purchase matches nothing.
pub async fn claim_receipt_line(db: &PgPool, inv: &InvoiceRow) -> Option<String> {
    let code: Option<String> = sqlx::query_scalar(
        "UPDATE public.delivery_access
            SET receipt_sent_at = NOW(), updated_at = NOW()
          WHERE tenant_id = $1 AND invoice_id = $2 AND status = 'active'
            AND receipt_sent_at IS NULL
          RETURNING access_code",
    )
    .bind(inv.tenant_id)
    .bind(inv.id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let code = code?;
    let mut out = format!("\nYour downloads are ready:\n{}\n", delivery_url(&code));
    if let Some(n) = next_step_text(db, inv.tenant_id, inv.id).await {
        out.push_str(&format!("\n{n}\n"));
    }
    out.push_str("\nThat private link belongs to this purchase only — please do not forward it.\n");
    Some(out)
}

/// Build the receipt text (amount, items, discounts, date) for one paid invoice.
fn receipt_lines(inv: &InvoiceRow, items: &[service::InvItemRow]) -> String {
    let cur = inv.currency.as_str();
    let mut s = String::new();
    s.push_str(&format!(
        "Invoice {} — {}\nDate: {}\n\n",
        inv.invoice_number,
        service::status_label(&inv.status),
        inv.paid_at
            .map(|d| d.format("%b %-d, %Y").to_string())
            .unwrap_or_else(|| "—".to_string())
    ));
    for it in items {
        s.push_str(&format!(
            "  {}  × {}  {}\n",
            it.name,
            service::quantity_display(it.quantity_milli),
            service::money(it.line_total_cents, cur)
        ));
    }
    s.push_str(&format!(
        "\nSubtotal: {}\n",
        service::money(inv.subtotal_cents, cur)
    ));
    if inv.discount_cents > 0 {
        match inv.coupon_code.as_deref().filter(|c| !c.trim().is_empty()) {
            Some(c) => s.push_str(&format!(
                "Discount ({}): -{}\n",
                c.trim(),
                service::money(inv.discount_cents, cur)
            )),
            None => s.push_str(&format!(
                "Discount: -{}\n",
                service::money(inv.discount_cents, cur)
            )),
        }
    }
    if inv.tax_cents > 0 || inv.tax_rate_bp > 0 {
        s.push_str(&format!(
            "Tax ({}): {}\n",
            service::tax_label(inv.tax_rate_bp),
            service::money(inv.tax_cents, cur)
        ));
    }
    s.push_str(&format!(
        "Total: {}\nPaid: {}\n",
        service::money(inv.total_cents, cur),
        service::money(inv.paid_cents, cur)
    ));
    if inv.refunded_cents > 0 {
        s.push_str(&format!(
            "Refunded: {}\n",
            service::money(inv.refunded_cents, cur)
        ));
    }
    s
}

/// Queue the receipt email WITH the download access, for one access row. Used by the "Resend my
/// receipt" button (on the download page and on the payment link page) and by the console's
/// "Resend receipt" — it never touches `receipt_sent_at`, so a buyer who lost the email can always
/// ask for it again.
pub async fn send_receipt(db: &PgPool, acc: &AccessRow) -> Result<String, String> {
    let inv = sqlx::query_as::<_, InvoiceRow>(
        "SELECT * FROM public.invoices WHERE id = $1 AND tenant_id = $2",
    )
    .bind(acc.invoice_id)
    .bind(acc.tenant_id)
    .fetch_optional(db)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "That purchase no longer exists.".to_string())?;
    let to = sqlx::query_scalar::<_, Option<String>>(
        "SELECT email FROM public.contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(inv.contact_id)
    .bind(inv.tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten()
    .map(|e| e.trim().to_string())
    .filter(|e| e.contains('@'))
    .ok_or_else(|| "There is no email address on this purchase.".to_string())?;
    let business: String = sqlx::query_scalar("SELECT name FROM public.tenants WHERE id = $1")
        .bind(inv.tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .filter(|n: &String| !n.trim().is_empty())
        .unwrap_or_else(|| "CoreSwift".to_string());
    let items = service::get_items(db, inv.tenant_id, inv.id)
        .await
        .unwrap_or_default();
    let mut body = format!("Hello,\n\nThanks for your order from {}.\n\n", business);
    body.push_str(&receipt_lines(&inv, &items));
    body.push_str(&format!(
        "\nYour downloads are ready:\n{}\n",
        delivery_url(&acc.access_code)
    ));
    if let Some(n) = next_step_text(db, inv.tenant_id, inv.id).await {
        body.push_str(&format!("\n{n}\n"));
    }
    body.push_str("\nThat private link belongs to this purchase only — please do not forward it.\n\nThank you.\n");
    let subject = format!("Your receipt and downloads — {}", business);
    crate::email::send_plain_email(db, inv.tenant_id, &to, &subject, &body).await?;
    Ok(to)
}

// ── the buyer's page: /d/<access code> ─────────────────────────────────────────────────────────

fn gone_page(title: &str, line: &str) -> Response {
    (
        StatusCode::GONE,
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

fn missing_page() -> Response {
    (
        StatusCode::NOT_FOUND,
        Html(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <title>Link not found</title></head>\
             <body style=\"font-family:-apple-system,Segoe UI,Roboto,sans-serif;padding:40px 20px;text-align:center\">\
             <h1 style=\"font-size:20px\">This link does not work</h1>\
             <p>Check the link in your receipt email, or ask the seller to resend it.</p></body></html>"
                .to_string(),
        ),
    )
        .into_response()
}

/// Is this purchase's access still good, given the invoice's own money state? A full refund (the
/// money kept is zero) or a void invoice ends the access even if no revoke was recorded — the page
/// and every hop answer 410 from this check, so the bytes can never be reached after a refund.
fn access_is_live(acc: &AccessRow, inv: &InvoiceRow) -> bool {
    acc.status == "active"
        && inv.status != "refunded"
        && inv.status != "void"
        && inv.voided_at.is_none()
        && service::net_paid_cents(inv) > 0
}

async fn lookup_access(db: &PgPool, code: &str) -> Option<(AccessRow, InvoiceRow)> {
    let acc = sqlx::query_as::<_, AccessRow>(
        "SELECT * FROM public.delivery_access WHERE access_code = $1",
    )
    .bind(code)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()?;
    let inv = sqlx::query_as::<_, InvoiceRow>(
        "SELECT * FROM public.invoices WHERE id = $1 AND tenant_id = $2",
    )
    .bind(acc.invoice_id)
    .bind(acc.tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()?;
    Some((acc, inv))
}

/// `GET /d/:code` — the buyer's thank-you and download page. Anonymous by necessity: the long
/// random per-purchase code in the path IS the credential and answers ONE purchase.
pub async fn public_page(State(s): State<AppState>, Path(code): Path<String>) -> Response {
    let Some((acc, inv)) = lookup_access(&s.db, &code).await else {
        return missing_page();
    };
    if !access_is_live(&acc, &inv) {
        return gone_page(
            "These downloads are no longer available",
            "This purchase was refunded or its download access was revoked. Reply to your receipt email if you think this is a mistake.",
        );
    }
    let _ = sqlx::query(
        "UPDATE public.delivery_access SET last_access_at = NOW() WHERE id = $1 AND tenant_id = $2",
    )
    .bind(acc.id)
    .bind(acc.tenant_id)
    .execute(&s.db)
    .await;
    let items = service::get_items(&s.db, acc.tenant_id, inv.id)
        .await
        .unwrap_or_default();
    let files = buyer_files(&s.db, acc.tenant_id, inv.id).await;
    let next_step = next_step_text(&s.db, acc.tenant_id, inv.id).await;
    let (customer, _) = contact_of(&s.db, acc.tenant_id, inv.contact_id).await;
    let (business, primary, logo) = branding_of(&s.db, acc.tenant_id).await;
    Html(delivery_page_html(
        &acc,
        &inv,
        &items,
        &files,
        next_step.as_deref(),
        &customer,
        &business,
        &primary,
        logo.as_deref(),
    ))
    .into_response()
}

#[allow(clippy::too_many_arguments)]
fn delivery_page_html(
    acc: &AccessRow,
    inv: &InvoiceRow,
    items: &[service::InvItemRow],
    files: &[BuyerFileRow],
    next_step: Option<&str>,
    customer: &str,
    business: &str,
    primary: &str,
    logo: Option<&str>,
) -> String {
    let cur = inv.currency.as_str();
    let now = Utc::now().timestamp();
    let mut rows = String::new();
    for it in items {
        rows.push_str(&format!(
            "<tr><td><strong>{}</strong></td><td class=\"qty\">{} &times; {}</td><td class=\"num\">{}</td></tr>",
            esc(&it.name),
            esc(&service::quantity_display(it.quantity_milli)),
            esc(&service::money(it.unit_price_cents, cur)),
            esc(&service::money(it.line_total_cents, cur)),
        ));
    }
    if rows.is_empty() {
        rows.push_str(
            "<tr><td colspan=\"3\" class=\"desc\">This purchase has no line items.</td></tr>",
        );
    }
    let mut discount = String::new();
    if inv.discount_cents > 0 {
        let label = match inv.coupon_code.as_deref().filter(|c| !c.trim().is_empty()) {
            Some(c) => format!("Discount ({})", c.trim()),
            None => "Discount".to_string(),
        };
        discount = format!(
            "<tr><td>{}</td><td class=\"num\">-{}</td></tr>",
            esc(&label),
            esc(&service::money(inv.discount_cents, cur))
        );
    }
    let mut tax = String::new();
    if inv.tax_cents > 0 || inv.tax_rate_bp > 0 {
        tax = format!(
            "<tr><td>Tax ({})</td><td class=\"num\">{}</td></tr>",
            esc(&service::tax_label(inv.tax_rate_bp)),
            esc(&service::money(inv.tax_cents, cur))
        );
    }
    let mut refunded = String::new();
    if inv.refunded_cents > 0 {
        refunded = format!(
            "<tr><td>Refunded</td><td class=\"num\">-{}</td></tr>",
            esc(&service::money(inv.refunded_cents, cur))
        );
    }

    let mut dl = String::new();
    let mut seen_product = String::new();
    for f in files {
        if f.product_name != seen_product {
            if !seen_product.is_empty() {
                dl.push_str("</div>");
            }
            dl.push_str(&format!(
                "<div class=\"dlgroup\"><div class=\"dlprod\">{}</div>",
                esc(&f.product_name)
            ));
            seen_product = f.product_name.clone();
        }
        let label = if f.kind == "link" {
            "Open".to_string()
        } else {
            "Download".to_string()
        };
        let meta = match (f.kind.as_str(), f.byte_size) {
            ("file", Some(b)) if b > 0 => {
                format!(" <span class=\"desc\">({})</span>", esc(&bytes_label(b)))
            }
            _ => String::new(),
        };
        dl.push_str(&format!(
            "<div class=\"dlrow\"><a class=\"btn\" id=\"dl-{id}\" href=\"{href}\">{label}</a> \
             <span class=\"dltitle\">{title}</span>{meta}</div>",
            id = f.id,
            href = esc(&hop_path(&acc.access_code, f.id, now)),
            label = label,
            title = esc(&f.title),
        ));
    }
    if !seen_product.is_empty() {
        dl.push_str("</div>");
    }
    if dl.is_empty() {
        dl.push_str(
            "<p class=\"desc\">The seller has not attached a file to this product yet.</p>",
        );
    }
    let next_html = match next_step {
        Some(t) => format!(
            "<div class=\"nextstep\"><h2>What happens next</h2><p>{}</p></div>",
            esc(t)
        ),
        None => String::new(),
    };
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
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>Your download — {biz}</title><style>\
*{{box-sizing:border-box}}body{{margin:0;background:#f6f7f9;font-family:-apple-system,Segoe UI,Roboto,sans-serif;color:#111827}}\
.wrap{{max-width:640px;margin:0 auto;padding:28px 16px 48px}}\
.logo{{height:40px;margin-bottom:10px}}.top{{text-align:center;margin-bottom:14px}}\
h1{{font-size:22px;margin:0 0 4px}}h2{{font-size:16px;margin:0 0 8px}}\
.sub{{color:#6b7280;font-size:13px}}.card{{background:#fff;border-radius:14px;padding:18px;margin-top:14px;box-shadow:0 1px 3px rgba(0,0,0,.08)}}\
.state{{padding:12px 14px;border-radius:10px;font-size:14px;margin-bottom:6px;background:#ecfdf5;color:#065f46}}\
table{{width:100%;border-collapse:collapse;font-size:14px}}td{{padding:7px 0;border-bottom:1px solid #f0f1f3;vertical-align:top}}\
tr:last-child td{{border-bottom:none}}.num{{text-align:right;white-space:nowrap}}.qty{{color:#6b7280;white-space:nowrap;padding-left:8px}}\
.desc{{color:#6b7280;font-size:12px}}.totals td{{border:none;padding:4px 0}}.totals .big{{font-weight:700;font-size:16px}}\
.btn{{display:inline-block;border:none;border-radius:10px;background:{primary};color:#fff;font-size:15px;font-weight:600;padding:11px 18px;cursor:pointer;text-decoration:none}}\
.dlgroup{{margin-top:12px}}.dlprod{{font-size:12px;text-transform:uppercase;letter-spacing:.04em;color:#6b7280;margin:8px 0 6px}}\
.dlrow{{display:flex;align-items:center;gap:10px;flex-wrap:wrap;margin-bottom:10px}}.dltitle{{font-weight:600}}\
.nextstep p{{margin:0}}.fine{{color:#6b7280;font-size:12px;margin-top:12px}}\
button.link{{background:none;border:none;color:{primary};font-size:13px;text-decoration:underline;cursor:pointer;padding:0}}\
</style></head><body><div class=\"wrap\">\
<div class=\"top\">{logo}<h1>Thank you — your downloads are ready</h1><div class=\"sub\">from {biz}</div></div>\
<div class=\"state\"><strong>Payment received.</strong> Your receipt and downloads are below.</div>\
<div class=\"card\"><h2>Your downloads</h2>{dl}\
<div class=\"fine\">Each link is private to this purchase and expires — come back to this page for a fresh one.\
 They stop working if the purchase is refunded.</div></div>\
{next_html}\
<div class=\"card\"><h2>Receipt</h2><table>{rows}</table>\
<table class=\"totals\" style=\"margin-top:10px\">\
<tr><td>Subtotal</td><td class=\"num\">{subtotal}</td></tr>{discount}{tax}\
<tr><td class=\"big\">Total</td><td class=\"num big\">{total}</td></tr>\
<tr><td>Paid</td><td class=\"num\">{paid}</td></tr>{refunded}\
<tr><td>Date</td><td class=\"num\">{date}</td></tr></table>\
<div class=\"sub\" style=\"margin-top:10px\">Invoice {num} · {customer}</div></div>\
<div class=\"card\"><div class=\"sub\">Lost the email? <button class=\"link\" id=\"resendBtn\" onclick=\"resendReceipt()\">Resend my receipt</button>\
 <span id=\"resendMsg\" class=\"sub\"></span></div></div>\
<div class=\"fine\" style=\"text-align:center\">Keep this page: it is your private link to these downloads.</div>\
</div><script>\
async function resendReceipt(){{\
  var b=document.getElementById('resendBtn'), m=document.getElementById('resendMsg'); if(b) b.disabled=true;\
  try{{ var r=await fetch('/api/public/deliveries/{code}/resend',{{method:'POST',headers:{{'Content-Type':'application/json'}},body:'{{}}'}});\
    var j=await r.json(); m.textContent=j.detail||j.message||'If this purchase has an email on file, the receipt is on its way.'; }}\
  catch(e){{ m.textContent='That could not be sent just now — please try again.'; if(b) b.disabled=false; }}\
}}\
</script></body></html>",
        biz = esc(business),
        logo = logo_html,
        dl = dl,
        next_html = next_html,
        rows = rows,
        subtotal = esc(&service::money(inv.subtotal_cents, cur)),
        discount = discount,
        tax = tax,
        total = esc(&service::money(inv.total_cents, cur)),
        paid = esc(&service::money(inv.paid_cents, cur)),
        refunded = refunded,
        date = esc(&inv
            .paid_at
            .map(|d| d.format("%b %-d, %Y").to_string())
            .unwrap_or_else(|| "—".to_string())),
        num = esc(&inv.invoice_number),
        customer = esc(customer),
        primary = esc(primary),
        code = esc(&acc.access_code),
    )
}

fn bytes_label(b: i64) -> String {
    if b >= 1_048_576 {
        format!("{:.1} MB", b as f64 / 1_048_576.0)
    } else if b >= 1024 {
        format!("{:.0} KB", b as f64 / 1024.0)
    } else {
        format!("{b} B")
    }
}

/// The thank-you block on the PAID invoice page (`/i/<code>`). The buyer lands there after paying:
/// when the purchase carries a digital deliverable it gets the one per-purchase link to the
/// download page, plus the files themselves when the seller chose not to gate them behind it.
/// Empty when the invoice is not paid or carries no live delivery.
pub async fn thank_you_box(db: &PgPool, inv: &InvoiceRow) -> String {
    let Some(acc) = access_for_invoice(db, inv.tenant_id, inv.id).await else {
        return String::new();
    };
    if !access_is_live(&acc, inv) {
        return String::new();
    }
    let files = buyer_files(db, inv.tenant_id, inv.id).await;
    if files.is_empty() {
        return String::new();
    }
    let now = Utc::now().timestamp();
    let mut ungated = String::new();
    for f in files.iter().filter(|f| !f.gate_page) {
        let label = if f.kind == "link" { "Open" } else { "Download" };
        ungated.push_str(&format!(
            "<div style=\"margin-top:8px\"><a class=\"btn secondary\" href=\"{}\">{}</a> \
             <span>{}</span></div>",
            esc(&hop_path(&acc.access_code, f.id, now)),
            label,
            esc(&f.title)
        ));
    }
    format!(
        "<div class=\"card\" id=\"digitalDelivery\">\
<h2>Thank you — your downloads are ready</h2>\
<div class=\"sub\">Your receipt is below. We also emailed it to you with the same private link.</div>\
<div style=\"margin-top:10px\"><a class=\"btn\" id=\"openDownloads\" href=\"/d/{code}\">Open your downloads</a></div>\
{ungated}\
<div class=\"fine\">This link is private to this purchase — please do not forward it.</div></div>",
        code = esc(&acc.access_code),
        ungated = ungated,
    )
}

// ── the download hop: /d/<code>/f/<file id>?e=<unix>&s=<hmac> ──────────────────────────────────

/// `GET /d/:code/f/:file_id?e=&s=` — an expiring, per-purchase link to ONE deliverable. Verifies
/// the purchase is live and the signature (keyed by that purchase's own code), records the click,
/// fires `DownloadClicked`, then 302s to a 5-minute presigned R2 URL (a file) or to the link.
pub async fn download_hop(
    State(s): State<AppState>,
    Path((code, file_id)): Path<(String, Uuid)>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some((acc, inv)) = lookup_access(&s.db, &code).await else {
        return missing_page();
    };
    if !access_is_live(&acc, &inv) {
        return gone_page(
            "These downloads are no longer available",
            "This purchase was refunded or its download access was revoked.",
        );
    }
    let exp: i64 = q.get("e").and_then(|v| v.parse().ok()).unwrap_or(0);
    let sig = q.get("s").cloned().unwrap_or_default();
    if !verify_hop(&acc.access_code, file_id, exp, &sig, Utc::now().timestamp()) {
        return (
            StatusCode::FORBIDDEN,
            Html(
                "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
                 <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
                 <title>Link expired</title></head>\
                 <body style=\"font-family:-apple-system,Segoe UI,Roboto,sans-serif;padding:40px 20px;text-align:center\">\
                 <h1 style=\"font-size:20px\">That download link has expired</h1>\
                 <p>Open your downloads page again for a fresh link.</p></body></html>"
                    .to_string(),
            ),
        )
            .into_response();
    }
    let products = deliverable_products(&s.db, acc.tenant_id, inv.id).await;
    let row = sqlx::query(
        "SELECT f.id, f.title, f.kind, f.r2_key, f.file_name, f.url
           FROM public.product_delivery_files f
           JOIN public.product_deliveries pd ON pd.id = f.delivery_id AND pd.tenant_id = f.tenant_id
          WHERE f.id = $1 AND f.tenant_id = $2 AND pd.enabled = true AND pd.product_id = ANY($3)",
    )
    .bind(file_id)
    .bind(acc.tenant_id)
    .bind(&products)
    .fetch_optional(&s.db)
    .await
    .ok()
    .flatten();
    let Some(row) = row else {
        return missing_page();
    };
    let title: String = row.try_get("title").unwrap_or_default();
    let kind: String = row.try_get("kind").unwrap_or_default();
    let _ = sqlx::query(
        "INSERT INTO public.delivery_downloads (tenant_id, access_id, file_id, title, kind)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(acc.tenant_id)
    .bind(acc.id)
    .bind(file_id)
    .bind(&title)
    .bind(&kind)
    .execute(&s.db)
    .await;
    service::fire_trigger(&s.db, acc.tenant_id, acc.contact_id, "DownloadClicked").await;

    if kind == "link" {
        let url: String = row.try_get("url").unwrap_or_default();
        if url.starts_with("http://") || url.starts_with("https://") {
            return Redirect::temporary(&url).into_response();
        }
        return missing_page();
    }
    let key: String = row.try_get("r2_key").unwrap_or_default();
    let Some(r2) = crate::media_library::store() else {
        return gone_page(
            "Downloads are not available right now",
            "The file storage is not configured on this deployment. Please try again later.",
        );
    };
    let url = r2.presign_get(&key);
    Redirect::temporary(&url).into_response()
}

// ── the public JSON arm: GET /api/public/deliveries/:code ─────────────────────────────────────

/// `GET /api/public/deliveries/:code` — the purchase's receipt and downloads as JSON (the page's
/// own data; the long random per-purchase code is the credential).
pub async fn public_json(
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<Response> {
    let Some((acc, inv)) = lookup_access(&s.db, &code).await else {
        return Ok(missing_page());
    };
    if !access_is_live(&acc, &inv) {
        return Ok(gone_page(
            "These downloads are no longer available",
            "This purchase was refunded or its download access was revoked.",
        ));
    }
    let items = service::get_items(&s.db, acc.tenant_id, inv.id)
        .await
        .unwrap_or_default();
    let files = buyer_files(&s.db, acc.tenant_id, inv.id).await;
    let now = Utc::now().timestamp();
    let business: String = sqlx::query_scalar("SELECT name FROM public.tenants WHERE id = $1")
        .bind(acc.tenant_id)
        .fetch_optional(&s.db)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "CoreSwift".to_string());
    Ok(Json(json!({
        "business": business,
        "invoice_number": inv.invoice_number,
        "currency": inv.currency,
        "status": acc.status,
        "paid_at": inv.paid_at,
        "subtotal_cents": inv.subtotal_cents,
        "discount_cents": inv.discount_cents,
        "coupon_code": inv.coupon_code,
        "tax_cents": inv.tax_cents,
        "total_cents": inv.total_cents,
        "paid_cents": inv.paid_cents,
        "refunded_cents": inv.refunded_cents,
        "items": items.iter().map(|it| json!({
            "name": it.name, "quantity": service::quantity_display(it.quantity_milli),
            "unit_price_cents": it.unit_price_cents, "line_total_cents": it.line_total_cents
        })).collect::<Vec<_>>(),
        "downloads": files.iter().map(|f| json!({
            "id": f.id,
            "title": f.title,
            "kind": f.kind,
            "product_name": f.product_name,
            "file_name": f.file_name,
            "byte_size": f.byte_size,
            "gate_page": f.gate_page,
            "url": hop_path(&acc.access_code, f.id, now),
        })).collect::<Vec<_>>(),
        "next_step": next_step_text(&s.db, acc.tenant_id, inv.id).await,
        "page": delivery_path(&acc.access_code),
    }))
    .into_response())
}

/// `POST /api/public/deliveries/:code/resend` — the "Resend my receipt" button on the private
/// download page: mails the same link again to the address on the purchase (never touches the
/// one-time receipt claim, so it can be pressed again tomorrow).
pub async fn public_resend(
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<Json<Value>> {
    let Some((acc, _inv)) = lookup_access(&s.db, &code).await else {
        return Ok(Json(json!({
            "sent": false,
            "detail": "That link does not work. Ask the seller to resend your receipt."
        })));
    };
    match send_receipt(&s.db, &acc).await {
        Ok(to) => Ok(Json(json!({
            "sent": true,
            "detail": format!("Receipt sent to {}.", mask_email(&to)),
        }))),
        Err(e) => Ok(Json(json!({ "sent": false, "detail": e }))),
    }
}

fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((user, domain)) => {
            let first: String = user.chars().take(1).collect();
            format!("{first}***@{domain}")
        }
        None => "your email address".to_string(),
    }
}

/// `POST /api/public/pay-links/:code/resend-receipt` — the "Lost your receipt?" form on the
/// payment link page (`/buy/<code>`): the buyer types their email and the receipt, with its
/// download link, is sent to the address on the paid purchase for THIS link. The answer is the
/// same sentence whether or not a purchase matched, so the form cannot be used to test who bought.
#[derive(Debug, Deserialize)]
pub struct LostReceiptInput {
    pub email: Option<String>,
}

pub async fn resend_from_link(
    State(s): State<AppState>,
    Path(link_code): Path<String>,
    Json(input): Json<LostReceiptInput>,
) -> ApiResult<Json<Value>> {
    let neutral = json!({
        "ok": true,
        "detail": "If a paid purchase matches that email, the receipt has been sent to it."
    });
    let email = input
        .email
        .as_deref()
        .map(|e| e.trim().to_string())
        .unwrap_or_default();
    if email.is_empty() || !email.contains('@') || email.len() > 254 {
        return Ok(Json(json!({
            "ok": false,
            "detail": "Enter the email address you paid with."
        })));
    }
    let row = sqlx::query_as::<_, (Uuid, Uuid)>(
        "SELECT tenant_id, id FROM public.payment_links WHERE code = $1",
    )
    .bind(&link_code)
    .fetch_optional(&s.db)
    .await
    .ok()
    .flatten();
    let Some((tenant, link_id)) = row else {
        return Ok(Json(neutral));
    };
    let acc = sqlx::query_as::<_, AccessRow>(
        "SELECT a.*
           FROM public.delivery_access a
           JOIN public.invoices i ON i.id = a.invoice_id AND i.tenant_id = a.tenant_id
           JOIN public.contacts c ON c.id = i.contact_id AND c.tenant_id = i.tenant_id
          WHERE a.tenant_id = $1 AND i.payment_link_id = $2
            AND a.status = 'active' AND i.status = 'paid'
            AND lower(c.email) = lower($3)
            AND a.revoked_at IS NULL
          ORDER BY i.paid_at DESC NULLS LAST, a.created_at DESC
          LIMIT 1",
    )
    .bind(tenant)
    .bind(link_id)
    .bind(&email)
    .fetch_optional(&s.db)
    .await
    .ok()
    .flatten();
    if let Some(acc) = acc {
        // The invoice behind this access must still be live (not fully refunded).
        if let Some((_, inv)) = lookup_access(&s.db, &acc.access_code).await {
            if access_is_live(&acc, &inv) {
                if let Err(e) = send_receipt(&s.db, &acc).await {
                    tracing::warn!(error = %e, "lost-receipt resend failed");
                }
            }
        }
    }
    Ok(Json(neutral))
}

// ── the seller's console arms (mounted under /api/v1/invoices, session or issued key) ─────────

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn actor(c: &Claims) -> Option<Uuid> {
    Uuid::parse_str(&c.sub).ok()
}

fn deliverable_json(f: &DeliverableRow) -> Value {
    json!({
        "id": f.id,
        "title": f.title,
        "kind": f.kind,
        "file_name": f.file_name,
        "content_type": f.content_type,
        "byte_size": f.byte_size,
        "size_label": f.byte_size.map(bytes_label),
        "url": f.url,
        "position": f.position,
        "created_at": f.created_at,
    })
}

fn access_json(
    a: &AccessRow,
    invoice_number: &str,
    invoice_status: &str,
    buyer_name: &str,
    buyer_email: Option<&str>,
    currency: &str,
    total_cents: i64,
    paid_cents: i64,
    refunded_cents: i64,
    downloads: i64,
    products: Option<&str>,
) -> Value {
    let live =
        a.status == "active" && invoice_status == "paid" && (paid_cents - refunded_cents) > 0;
    json!({
        "id": a.id,
        "status": a.status,
        "live": live,
        "invoice_id": a.invoice_id,
        "invoice_number": invoice_number,
        "invoice_status": invoice_status,
        "buyer_name": buyer_name,
        "buyer_email": buyer_email,
        "total_label": service::money(total_cents, currency),
        "paid_label": service::money(paid_cents, currency),
        "refunded_label": service::money(refunded_cents, currency),
        "products": products.unwrap_or(""),
        "downloads": downloads,
        "page_path": delivery_path(&a.access_code),
        "last_access_at": a.last_access_at,
        "receipt_sent_at": a.receipt_sent_at,
        "revoked_at": a.revoked_at,
        "revoked_reason": a.revoked_reason,
        "created_at": a.created_at,
    })
}

#[derive(Debug, sqlx::FromRow)]
struct DeliveryListRow {
    id: Uuid,
    tenant_id: Uuid,
    invoice_id: Uuid,
    contact_id: Uuid,
    access_code: String,
    status: String,
    revoked_at: Option<DateTime<Utc>>,
    revoked_reason: Option<String>,
    revoked_by: Option<Uuid>,
    receipt_sent_at: Option<DateTime<Utc>>,
    last_access_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    invoice_number: String,
    invoice_status: String,
    currency: String,
    total_cents: i64,
    paid_cents: i64,
    refunded_cents: i64,
    buyer_name: String,
    buyer_email: Option<String>,
    downloads: i64,
    products: Option<String>,
}

const DELIVERIES_SQL_STATUS: &str = "SELECT a.id, a.tenant_id, a.invoice_id, a.contact_id, a.access_code, a.status,
        a.revoked_at, a.revoked_reason, a.revoked_by, a.receipt_sent_at, a.last_access_at,
        a.created_at, a.updated_at,
        i.invoice_number, i.status AS invoice_status, i.currency, i.total_cents, i.paid_cents,
        i.refunded_cents,
        COALESCE(NULLIF(btrim(COALESCE(c.first_name, '') || ' ' || COALESCE(c.last_name, '')), ''), c.email, 'Buyer') AS buyer_name,
        c.email AS buyer_email,
        (SELECT count(*) FROM public.delivery_downloads d
          WHERE d.access_id = a.id AND d.tenant_id = a.tenant_id)::bigint AS downloads,
        (SELECT string_agg(DISTINCT p.name, ', ')
           FROM public.product_deliveries pd
           JOIN public.products p ON p.id = pd.product_id AND p.tenant_id = pd.tenant_id
          WHERE pd.tenant_id = a.tenant_id AND pd.enabled = true
            AND pd.product_id IN (SELECT ii.product_id FROM public.invoice_items ii
                                   WHERE ii.invoice_id = a.invoice_id AND ii.tenant_id = a.tenant_id
                                     AND ii.product_id IS NOT NULL)) AS products
   FROM public.delivery_access a
   JOIN public.invoices i ON i.id = a.invoice_id AND i.tenant_id = a.tenant_id
   JOIN public.contacts c ON c.id = a.contact_id AND c.tenant_id = a.tenant_id WHERE a.tenant_id = $1 AND a.status = $2 ORDER BY a.created_at DESC LIMIT 200";

const DELIVERIES_SQL_TENANT: &str = "SELECT a.id, a.tenant_id, a.invoice_id, a.contact_id, a.access_code, a.status,
        a.revoked_at, a.revoked_reason, a.revoked_by, a.receipt_sent_at, a.last_access_at,
        a.created_at, a.updated_at,
        i.invoice_number, i.status AS invoice_status, i.currency, i.total_cents, i.paid_cents,
        i.refunded_cents,
        COALESCE(NULLIF(btrim(COALESCE(c.first_name, '') || ' ' || COALESCE(c.last_name, '')), ''), c.email, 'Buyer') AS buyer_name,
        c.email AS buyer_email,
        (SELECT count(*) FROM public.delivery_downloads d
          WHERE d.access_id = a.id AND d.tenant_id = a.tenant_id)::bigint AS downloads,
        (SELECT string_agg(DISTINCT p.name, ', ')
           FROM public.product_deliveries pd
           JOIN public.products p ON p.id = pd.product_id AND p.tenant_id = pd.tenant_id
          WHERE pd.tenant_id = a.tenant_id AND pd.enabled = true
            AND pd.product_id IN (SELECT ii.product_id FROM public.invoice_items ii
                                   WHERE ii.invoice_id = a.invoice_id AND ii.tenant_id = a.tenant_id
                                     AND ii.product_id IS NOT NULL)) AS products
   FROM public.delivery_access a
   JOIN public.invoices i ON i.id = a.invoice_id AND i.tenant_id = a.tenant_id
   JOIN public.contacts c ON c.id = a.contact_id AND c.tenant_id = a.tenant_id WHERE a.tenant_id = $1 ORDER BY a.created_at DESC LIMIT 200";

const DELIVERIES_SQL_ONE: &str = "SELECT a.id, a.tenant_id, a.invoice_id, a.contact_id, a.access_code, a.status,
        a.revoked_at, a.revoked_reason, a.revoked_by, a.receipt_sent_at, a.last_access_at,
        a.created_at, a.updated_at,
        i.invoice_number, i.status AS invoice_status, i.currency, i.total_cents, i.paid_cents,
        i.refunded_cents,
        COALESCE(NULLIF(btrim(COALESCE(c.first_name, '') || ' ' || COALESCE(c.last_name, '')), ''), c.email, 'Buyer') AS buyer_name,
        c.email AS buyer_email,
        (SELECT count(*) FROM public.delivery_downloads d
          WHERE d.access_id = a.id AND d.tenant_id = a.tenant_id)::bigint AS downloads,
        (SELECT string_agg(DISTINCT p.name, ', ')
           FROM public.product_deliveries pd
           JOIN public.products p ON p.id = pd.product_id AND p.tenant_id = pd.tenant_id
          WHERE pd.tenant_id = a.tenant_id AND pd.enabled = true
            AND pd.product_id IN (SELECT ii.product_id FROM public.invoice_items ii
                                   WHERE ii.invoice_id = a.invoice_id AND ii.tenant_id = a.tenant_id
                                     AND ii.product_id IS NOT NULL)) AS products
   FROM public.delivery_access a
   JOIN public.invoices i ON i.id = a.invoice_id AND i.tenant_id = a.tenant_id
   JOIN public.contacts c ON c.id = a.contact_id AND c.tenant_id = a.tenant_id WHERE a.tenant_id = $1 AND a.id = $2";

/// `GET /api/v1/invoices/deliveries` — every purchase that carries a digital delivery, newest
/// first, with its buyer, its files count and its access status.
pub async fn list_deliveries_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let filter = q.get("status").map(|v| v.trim().to_ascii_lowercase());
    let rows: Vec<DeliveryListRow> =
        if matches!(filter.as_deref(), Some("active") | Some("revoked")) {
            sqlx::query_as::<_, DeliveryListRow>(DELIVERIES_SQL_STATUS)
                .bind(t)
                .bind(filter.as_deref().unwrap_or("active"))
                .fetch_all(&s.db)
                .await?
        } else {
            sqlx::query_as::<_, DeliveryListRow>(DELIVERIES_SQL_TENANT)
                .bind(t)
                .fetch_all(&s.db)
                .await?
        };
    let out: Vec<Value> = rows
        .iter()
        .map(|r| {
            let a = AccessRow {
                id: r.id,
                tenant_id: r.tenant_id,
                invoice_id: r.invoice_id,
                contact_id: r.contact_id,
                access_code: r.access_code.clone(),
                status: r.status.clone(),
                revoked_at: r.revoked_at,
                revoked_reason: r.revoked_reason.clone(),
                revoked_by: r.revoked_by,
                receipt_sent_at: r.receipt_sent_at,
                last_access_at: r.last_access_at,
                created_at: r.created_at,
                updated_at: r.updated_at,
            };
            access_json(
                &a,
                &r.invoice_number,
                &r.invoice_status,
                &r.buyer_name,
                r.buyer_email.as_deref(),
                &r.currency,
                r.total_cents,
                r.paid_cents,
                r.refunded_cents,
                r.downloads,
                r.products.as_deref(),
            )
        })
        .collect();
    Ok(Json(json!({ "deliveries": out, "count": out.len() })))
}

/// `GET /api/v1/invoices/deliveries/:id` — one purchase's delivery: the page link, the files the
/// buyer can reach, and every download click.
pub async fn get_delivery_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let r: Option<DeliveryListRow> = sqlx::query_as::<_, DeliveryListRow>(DELIVERIES_SQL_ONE)
        .bind(t)
        .bind(id)
        .fetch_optional(&s.db)
        .await?;
    let r =
        r.ok_or_else(|| AppError::NotFound("No delivery with that id in this workspace.".into()))?;
    let a = AccessRow {
        id: r.id,
        tenant_id: r.tenant_id,
        invoice_id: r.invoice_id,
        contact_id: r.contact_id,
        access_code: r.access_code.clone(),
        status: r.status.clone(),
        revoked_at: r.revoked_at,
        revoked_reason: r.revoked_reason.clone(),
        revoked_by: r.revoked_by,
        receipt_sent_at: r.receipt_sent_at,
        last_access_at: r.last_access_at,
        created_at: r.created_at,
        updated_at: r.updated_at,
    };
    let now = Utc::now().timestamp();
    let files = buyer_files(&s.db, t, r.invoice_id).await;
    let clicks: Vec<DownloadRow> = sqlx::query_as::<_, DownloadRow>(
        "SELECT id, file_id, title, kind, created_at
           FROM public.delivery_downloads
          WHERE tenant_id = $1 AND access_id = $2
          ORDER BY created_at DESC LIMIT 100",
    )
    .bind(t)
    .bind(id)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    Ok(Json(json!({
        "delivery": access_json(
            &a, &r.invoice_number, &r.invoice_status, &r.buyer_name, r.buyer_email.as_deref(),
            &r.currency, r.total_cents, r.paid_cents, r.refunded_cents, r.downloads,
            r.products.as_deref()),
        "files": files.iter().map(|f| json!({
            "id": f.id, "title": f.title, "kind": f.kind, "file_name": f.file_name,
            "byte_size": f.byte_size, "product_name": f.product_name,
            "url": hop_path(&a.access_code, f.id, now),
        })).collect::<Vec<_>>(),
        "clicks": clicks,
    })))
}

/// `POST /api/v1/invoices/deliveries/:id/revoke` — the seller ends this purchase's download access
/// (a partial refund keeps the access unless the seller does this).
#[derive(Debug, Deserialize)]
pub struct RevokeInput {
    pub reason: Option<String>,
}

pub async fn revoke_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    body: Option<Json<RevokeInput>>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let reason = body
        .and_then(|b| b.0.reason)
        .map(|r| crate::security::free_text::strip_nul(r.trim()))
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "Revoked by the seller".to_string());
    let row: Option<AccessRow> = sqlx::query_as(
        "UPDATE public.delivery_access
            SET status = 'revoked', revoked_at = NOW(), revoked_reason = $3, revoked_by = $4,
                updated_at = NOW()
          WHERE tenant_id = $1 AND id = $2 AND status = 'active'
          RETURNING *",
    )
    .bind(t)
    .bind(id)
    .bind(&reason)
    .bind(actor(&c))
    .fetch_optional(&s.db)
    .await?;
    let Some(row) = row else {
        let exists: Option<String> = sqlx::query_scalar(
            "SELECT status FROM public.delivery_access WHERE tenant_id = $1 AND id = $2",
        )
        .bind(t)
        .bind(id)
        .fetch_optional(&s.db)
        .await?;
        return match exists {
            Some(_) => Err(AppError::Conflict(
                "That download access is already revoked.".into(),
            )),
            None => Err(AppError::NotFound(
                "No delivery with that id in this workspace.".into(),
            )),
        };
    };
    Ok(Json(json!({
        "delivery": { "id": row.id, "status": row.status, "revoked_reason": row.revoked_reason, "revoked_at": row.revoked_at }
    })))
}

/// `POST /api/v1/invoices/deliveries/:id/restore` — the seller puts back an access they revoked.
/// Refused in words when the purchase itself is refunded: nothing to restore.
pub async fn restore_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let cur: Option<AccessRow> =
        sqlx::query_as("SELECT * FROM public.delivery_access WHERE tenant_id = $1 AND id = $2")
            .bind(t)
            .bind(id)
            .fetch_optional(&s.db)
            .await?;
    let cur = cur
        .ok_or_else(|| AppError::NotFound("No delivery with that id in this workspace.".into()))?;
    let Some(inv) = sqlx::query_as::<_, InvoiceRow>(
        "SELECT * FROM public.invoices WHERE id = $1 AND tenant_id = $2",
    )
    .bind(cur.invoice_id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?
    else {
        return Err(AppError::NotFound("That purchase no longer exists.".into()));
    };
    if inv.status == "refunded" || inv.status == "void" || service::net_paid_cents(&inv) <= 0 {
        return Err(AppError::Conflict(
            "This purchase was fully refunded — there is no download access to restore.".into(),
        ));
    }
    if cur.status == "active" {
        return Err(AppError::Conflict(
            "That download access is already active.".into(),
        ));
    }
    let row: AccessRow = sqlx::query_as(
        "UPDATE public.delivery_access
            SET status = 'active', revoked_at = NULL, revoked_reason = NULL, revoked_by = NULL,
                updated_at = NOW()
          WHERE tenant_id = $1 AND id = $2
          RETURNING *",
    )
    .bind(t)
    .bind(id)
    .fetch_one(&s.db)
    .await?;
    Ok(Json(
        json!({ "delivery": { "id": row.id, "status": row.status } }),
    ))
}

/// `POST /api/v1/invoices/deliveries/:id/resend` — mail this purchase's receipt (with its download
/// link) again to the buyer's address on file.
pub async fn resend_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let acc: Option<AccessRow> =
        sqlx::query_as("SELECT * FROM public.delivery_access WHERE tenant_id = $1 AND id = $2")
            .bind(t)
            .bind(id)
            .fetch_optional(&s.db)
            .await?;
    let acc = acc
        .ok_or_else(|| AppError::NotFound("No delivery with that id in this workspace.".into()))?;
    if acc.status != "active" {
        return Err(AppError::Conflict(
            "That download access is revoked — restore it before resending the receipt.".into(),
        ));
    }
    match send_receipt(&s.db, &acc).await {
        Ok(to) => Ok(Json(json!({
            "sent": true,
            "to": mask_email(&to),
            "detail": format!("Receipt sent to {}.", mask_email(&to)),
        }))),
        Err(e) => Err(AppError::Conflict(format!(
            "The receipt could not be sent: {e}"
        ))),
    }
}

// ── the seller's product deliverables ──────────────────────────────────────────────────────────

/// `GET /api/v1/invoices/deliverables` — every product of this workspace with its digital delivery
/// (or none): the switch, the gate, the words, and each file or link.
pub async fn list_deliverables_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let products: Vec<(Uuid, String, i64, String)> = sqlx::query_as(
        "SELECT id, name, price_cents, currency FROM public.products
          WHERE tenant_id = $1 ORDER BY is_active DESC, name ASC LIMIT 300",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let configs: Vec<ProductDeliveryRow> = sqlx::query_as(
        "SELECT * FROM public.product_deliveries WHERE tenant_id = $1 ORDER BY created_at ASC",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let files: Vec<DeliverableRow> = sqlx::query_as(
        "SELECT * FROM public.product_delivery_files WHERE tenant_id = $1
          ORDER BY position ASC, created_at ASC",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;
    let mut out = Vec::new();
    for (pid, name, price_cents, currency) in products {
        let cfg = configs.iter().find(|d| d.product_id == pid);
        let mine: Vec<Value> = files
            .iter()
            .filter(|f| cfg.map(|c| c.id == f.delivery_id).unwrap_or(false))
            .map(deliverable_json)
            .collect();
        out.push(json!({
            "product_id": pid,
            "product_name": name,
            "price_label": service::money(price_cents, &currency),
            "configured": cfg.is_some(),
            "enabled": cfg.map(|c| c.enabled).unwrap_or(false),
            "gate_page": cfg.map(|c| c.gate_page).unwrap_or(true),
            "next_step": cfg.and_then(|c| c.next_step.clone()),
            "files": mine,
        }));
    }
    let configured = out.iter().filter(|p| p["enabled"] == json!(true)).count();
    Ok(Json(json!({
        "products": out,
        "count": out.len(),
        "configured": configured,
    })))
}

#[derive(Debug, Deserialize)]
pub struct ProductDeliveryInput {
    pub enabled: Option<bool>,
    pub gate_page: Option<bool>,
    pub next_step: Option<String>,
}

/// `PUT /api/v1/invoices/deliverables/:product_id` — turn digital delivery on or off for a product,
/// choose whether the files sit behind the private download page, and write the buyer's "what
/// happens next" sentence.
pub async fn save_product_delivery_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(product_id): Path<Uuid>,
    Json(input): Json<ProductDeliveryInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let (name,): (String,) =
        sqlx::query_as("SELECT name FROM public.products WHERE id = $1 AND tenant_id = $2")
            .bind(product_id)
            .bind(t)
            .fetch_optional(&s.db)
            .await?
            .ok_or_else(|| {
                AppError::NotFound("No product with that id in this workspace.".into())
            })?;
    let next_step = input
        .next_step
        .map(|n| crate::security::free_text::strip_nul(n.trim()))
        .filter(|n| !n.is_empty());
    if let Some(n) = next_step.as_deref() {
        if n.chars().count() > 600 {
            return Err(AppError::Validation(
                "Keep the \"what happens next\" sentence under 600 characters.".into(),
            ));
        }
    }
    let row: ProductDeliveryRow = sqlx::query_as(
        "INSERT INTO public.product_deliveries (tenant_id, product_id, enabled, gate_page, next_step)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tenant_id, product_id) DO UPDATE
           SET enabled = EXCLUDED.enabled, gate_page = EXCLUDED.gate_page,
               next_step = EXCLUDED.next_step, updated_at = NOW()
         RETURNING *",
    )
    .bind(t)
    .bind(product_id)
    .bind(input.enabled.unwrap_or(true))
    .bind(input.gate_page.unwrap_or(true))
    .bind(next_step)
    .fetch_one(&s.db)
    .await?;
    Ok(Json(json!({
        "delivery": {
            "id": row.id,
            "product_id": row.product_id,
            "product_name": name,
            "enabled": row.enabled,
            "gate_page": row.gate_page,
            "next_step": row.next_step,
        }
    })))
}

/// Get-or-create the product's delivery row so a file or a link can hang off it.
async fn ensure_delivery_row(
    db: &PgPool,
    tenant: Uuid,
    product_id: Uuid,
) -> Result<ProductDeliveryRow, AppError> {
    let (name,): (String,) =
        sqlx::query_as("SELECT name FROM public.products WHERE id = $1 AND tenant_id = $2")
            .bind(product_id)
            .bind(tenant)
            .fetch_optional(db)
            .await?
            .ok_or_else(|| {
                AppError::NotFound("No product with that id in this workspace.".into())
            })?;
    let _ = name;
    let row: ProductDeliveryRow = sqlx::query_as(
        "INSERT INTO public.product_deliveries (tenant_id, product_id)
         VALUES ($1, $2)
         ON CONFLICT (tenant_id, product_id) DO UPDATE SET updated_at = NOW()
         RETURNING *",
    )
    .bind(tenant)
    .bind(product_id)
    .fetch_one(db)
    .await?;
    Ok(row)
}

#[derive(Debug, Deserialize)]
pub struct FileUploadInput {
    pub title: Option<String>,
    pub file_name: Option<String>,
    pub content_type: Option<String>,
    pub data_base64: Option<String>,
}

fn clean_title(t: Option<&str>, fallback: &str) -> Result<String, AppError> {
    let title = t
        .map(|s| crate::security::free_text::strip_nul(s.trim()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_string());
    if title.chars().count() > 160 {
        return Err(AppError::Validation(
            "Keep the file's name under 160 characters.".into(),
        ));
    }
    Ok(title)
}

fn safe_file_name(name: Option<&str>) -> String {
    let base = name
        .unwrap_or("")
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\'')
        .take(120)
        .collect();
    if cleaned.is_empty() {
        "download.bin".to_string()
    } else {
        cleaned
    }
}

fn file_ext(file_name: &str) -> String {
    file_name
        .rsplit_once('.')
        .map(|(_, e)| e.to_string())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// `POST /api/v1/invoices/deliverables/:product_id/files` — attach a FILE to a product's digital
/// delivery. The bytes are written to the app's PRIVATE bucket under `coreswift/<account>/...`
/// first; a row exists only once the bucket holds the object.
pub async fn add_file_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(product_id): Path<Uuid>,
    Json(input): Json<FileUploadInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let raw = input
        .data_base64
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("Send the file's bytes as data_base64.".into()))?;
    let payload = raw
        .split_once(',')
        .map(|(_, p)| p)
        .filter(|_| raw.starts_with("data:"))
        .unwrap_or(raw);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .map_err(|_| AppError::BadRequest("The file data is not valid base64.".into()))?;
    if bytes.is_empty() {
        return Err(AppError::BadRequest("The file is empty.".into()));
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(AppError::Validation(format!(
            "That file is {} — the most a single deliverable file may weigh is {}.",
            bytes_label(bytes.len() as i64),
            bytes_label(MAX_FILE_BYTES as i64)
        )));
    }
    let file_name = safe_file_name(input.file_name.as_deref());
    let title = clean_title(input.title.as_deref(), &file_name)?;
    let content_type = input
        .content_type
        .as_deref()
        .map(|c| c.trim().to_ascii_lowercase())
        .filter(|c| {
            c.len() <= 80
                && c.contains('/')
                && c.chars().all(|ch| {
                    ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '+' | '-' | '_')
                })
        })
        .unwrap_or_else(|| "application/octet-stream".to_string());
    let row = ensure_delivery_row(&s.db, t, product_id).await?;
    let r2 = crate::media_library::store().ok_or_else(|| {
        AppError::ServiceUnavailable(
            "File storage is not configured on this deployment; the file was not saved.".into(),
        )
    })?;
    let file_id = Uuid::new_v4();
    let ext = file_ext(&file_name);
    let key = format!(
        "{}/{}/deliveries/{}.{}",
        crate::media_library::KEY_PREFIX,
        t,
        file_id,
        if ext.is_empty() {
            "bin".to_string()
        } else {
            ext
        }
    );
    r2.put(&key, &bytes, &content_type)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("The file could not be stored: {e}")))?;
    let pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM public.product_delivery_files
          WHERE tenant_id = $1 AND delivery_id = $2",
    )
    .bind(t)
    .bind(row.id)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let inserted: Result<DeliverableRow, sqlx::Error> = sqlx::query_as(
        "INSERT INTO public.product_delivery_files
             (id, tenant_id, delivery_id, position, title, kind, r2_key, file_name, content_type, byte_size)
         VALUES ($1, $2, $3, $4, $5, 'file', $6, $7, $8, $9)
         RETURNING *",
    )
    .bind(file_id)
    .bind(t)
    .bind(row.id)
    .bind(pos)
    .bind(&title)
    .bind(&key)
    .bind(&file_name)
    .bind(&content_type)
    .bind(bytes.len() as i64)
    .fetch_one(&s.db)
    .await;
    match inserted {
        Ok(f) => Ok((
            StatusCode::CREATED,
            Json(json!({ "file": deliverable_json(&f) })),
        )),
        Err(e) => {
            let _ = r2.delete(&key).await;
            Err(AppError::Database(e))
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct LinkInput {
    pub title: Option<String>,
    pub url: Option<String>,
}

fn clean_url(u: &str) -> Option<String> {
    let u = u.trim();
    if u.len() > 2000 {
        return None;
    }
    if u.starts_with("https://") || u.starts_with("http://") {
        Some(u.to_string())
    } else {
        None
    }
}

/// `POST /api/v1/invoices/deliverables/:product_id/links` — attach a LINK (the next step) to a
/// product's digital delivery: a course, a booking page, a download hosted elsewhere.
pub async fn add_link_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(product_id): Path<Uuid>,
    Json(input): Json<LinkInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let url = input
        .url
        .as_deref()
        .map(|u| crate::security::free_text::strip_nul(u.trim()))
        .and_then(|u| clean_url(&u))
        .ok_or_else(|| {
            AppError::Validation(
                "Enter a full web address starting with https:// (or http://).".into(),
            )
        })?;
    let title = clean_title(input.title.as_deref(), &url)?;
    let row = ensure_delivery_row(&s.db, t, product_id).await?;
    let pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM public.product_delivery_files
          WHERE tenant_id = $1 AND delivery_id = $2",
    )
    .bind(t)
    .bind(row.id)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);
    let f: DeliverableRow = sqlx::query_as(
        "INSERT INTO public.product_delivery_files
             (id, tenant_id, delivery_id, position, title, kind, url)
         VALUES ($1, $2, $3, $4, $5, 'link', $6)
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(t)
    .bind(row.id)
    .bind(pos)
    .bind(&title)
    .bind(&url)
    .fetch_one(&s.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "file": deliverable_json(&f) })),
    ))
}

/// `DELETE /api/v1/invoices/deliverables/files/:file_id` — take a file or a link off a product's
/// delivery. A buyer who already paid keeps the page but the removed item is gone from it; the
/// private object is removed from the bucket too.
pub async fn remove_file_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(file_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let row: Option<DeliverableRow> = sqlx::query_as(
        "DELETE FROM public.product_delivery_files WHERE id = $1 AND tenant_id = $2 RETURNING *",
    )
    .bind(file_id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?;
    let Some(row) = row else {
        return Err(AppError::NotFound(
            "No file with that id in this workspace.".into(),
        ));
    };
    if let (Some(r2), Some(key)) = (crate::media_library::store(), row.r2_key.as_deref()) {
        let _ = r2.delete(key).await;
    }
    Ok(Json(json!({ "removed": row.title, "id": row.id })))
}
