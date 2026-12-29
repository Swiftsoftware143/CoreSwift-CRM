//! HTTP arms for e-signatures (kanban t_f606caf8, Card 5).
//!
//! Two surfaces, ONE rule set (see `service`):
//!   * the console / issued-key API — `/api/esign` and `/api/v1/esign` (a signed-in session or an
//!     issued workspace key; the account comes from the credential);
//!   * the signer's page — `GET /sign/:code` (branded HTML, works on a phone) with its JSON arms
//!     under `/api/public/esign/:code` — the long random code is the only credential and resolves
//!     ONE signature request.

use axum::extract::{Extension, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use super::service::{self, EsignRow, QuoteRequestInput, SignInput, SignOutcome, UploadInput};

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn actor(c: &Claims) -> Option<Uuid> {
    Uuid::parse_str(&c.sub).ok()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn record_json(r: &service::RecordRow) -> Value {
    json!({
        "id": r.id,
        "kind": r.kind,
        "signer_name": r.signer_name,
        "signer_email": r.signer_email,
        "signed_at": r.signed_at,
        "ip": r.ip,
        "browser": r.browser,
        "document_sha256": r.document_sha256,
        "signed_pdf_sha256": r.signed_pdf_sha256,
        "consent_checked": r.consent_checked,
        "consent_text": r.consent_text,
        "testing_only": r.testing_only,
        "drawn": r.drawn,
        "detail": r.detail,
        "created_at": r.created_at,
    })
}

async fn detail_json(s: &AppState, tenant: Uuid, doc: &EsignRow) -> Result<Value, AppError> {
    let records = service::records_of(&s.db, tenant, doc.id).await?;
    let recs: Vec<Value> = {
        let mut v = Vec::with_capacity(records.len());
        for r in &records {
            v.push(record_json(r));
        }
        v
    };
    let link = service::download_link(s, doc, 300).ok();
    Ok(json!({
        "id": doc.id,
        "contact_id": doc.contact_id,
        "quote_id": doc.quote_id,
        "title": doc.title,
        "source": doc.source,
        "status": doc.status,
        "signer_name": doc.signer_name,
        "signer_email": doc.signer_email,
        "copy_to_email": doc.copy_to_email,
        "message": doc.message,
        "due_days": doc.due_days,
        "public_code": doc.public_code,
        "sign_url": format!("{}/sign/{}", service::PUBLIC_BASE_URL, doc.public_code),
        "fingerprint": doc.fingerprint,
        "original_sha256": doc.original_sha256,
        "original_bytes": doc.original_bytes,
        "original_filename": doc.original_filename,
        "signed_sha256": doc.signed_sha256,
        "signed_bytes": doc.signed_bytes,
        "sent_at": doc.sent_at,
        "signed_at": doc.signed_at,
        "declined_at": doc.declined_at,
        "declined_reason": doc.declined_reason,
        "voided_at": doc.voided_at,
        "created_at": doc.created_at,
        "updated_at": doc.updated_at,
        "records": recs,
        "consent_text": service::CONSENT_TEXT,
        "testing_only": service::TESTING_ONLY,
        "testing_notice": service::TESTING_NOTICE,
        "download_link": link,
    }))
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub contact_id: Option<Uuid>,
    pub status: Option<String>,
    pub limit: Option<i64>,
}

/// `GET /api/esign` — every signature request in the account, newest first.
pub async fn list_documents(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(qy): Query<ListQuery>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let status = qy
        .status
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_lowercase);
    if let Some(st) = status.as_deref() {
        if !["draft", "sent", "signed", "declined", "void"].contains(&st) {
            return Err(AppError::Validation(format!(
                "unknown status \"{}\" — use draft, sent, signed, declined or void",
                st
            )));
        }
    }
    let docs = service::list_documents(
        &s.db,
        t,
        qy.contact_id,
        status.as_deref(),
        qy.limit.unwrap_or(200),
    )
    .await?;
    Ok(Json(json!({
        "documents": docs,
        "testing_only": service::TESTING_ONLY,
        "testing_notice": service::TESTING_NOTICE,
        "consent_text": service::CONSENT_TEXT,
    })))
}

/// `POST /api/esign` — create a DRAFT signature request for an uploaded PDF.
pub async fn create_document(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<UploadInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let doc = service::create_upload(&s, t, actor(&c), body).await?;
    Ok((StatusCode::CREATED, Json(detail_json(&s, t, &doc).await?)))
}

/// `POST /api/esign/from-quote` — a signature request for a SENT quote (creates and sends it).
pub async fn create_from_quote(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<QuoteRequestInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let qid = body
        .quote_id
        .ok_or_else(|| AppError::Validation("Choose the quote this request is for.".into()))?;
    let q = crate::quotes::service::get_quote(&s.db, t, qid).await?;
    let doc = service::ensure_quote_request(
        &s,
        t,
        actor(&c),
        &q,
        body.signer_email.as_deref(),
        body.copy_to_email.as_deref(),
        body.message.as_deref(),
        body.due_days,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(detail_json(&s, t, &doc).await?)))
}

/// `GET /api/esign/:id` — one request in full: the signing record, the links, the fingerprints.
pub async fn get_document(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let doc = service::get_document(&s.db, t, id).await?;
    Ok(Json(detail_json(&s, t, &doc).await?))
}

/// `PUT /api/esign/:id` — edit a DRAFT. A sent or signed document is locked.
pub async fn update_document(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<UploadInput>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let doc = service::update_document(&s, t, id, body).await?;
    Ok(Json(detail_json(&s, t, &doc).await?))
}

/// `DELETE /api/esign/:id` — delete a DRAFT only.
pub async fn delete_document(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    service::delete_document(&s, t, id).await?;
    Ok(Json(json!({ "ok": true, "deleted": id })))
}

/// `POST /api/esign/:id/send` — lock the document and email the signer the signing link.
pub async fn send_document(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let doc = service::send_document(&s, t, id).await?;
    Ok(Json(detail_json(&s, t, &doc).await?))
}

/// `POST /api/esign/:id/void` — withdraw a request (a signed document cannot be withdrawn).
pub async fn void_document(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let doc = service::void_document(&s, t, id).await?;
    Ok(Json(detail_json(&s, t, &doc).await?))
}

/// `GET /api/esign/:id/download-link` — an expiring pre-signed link (5 minutes).
pub async fn download_link(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let doc = service::get_document(&s.db, t, id).await?;
    Ok(Json(service::download_link(&s, &doc, 300)?))
}

/// `GET /api/esign/:id/pdf` — open the document through an expiring link (a 302 to R2).
pub async fn document_pdf(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let doc = service::get_document(&s.db, t, id).await?;
    let link = service::download_link(&s, &doc, 300)?;
    let url = link.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let mut headers = HeaderMap::new();
    if let Ok(v) = HeaderValue::from_str(url) {
        headers.insert(header::LOCATION, v);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok((StatusCode::FOUND, headers).into_response())
}

/// `GET /api/esign/:id/verify` — re-fingerprint the stored files and compare with the record.
pub async fn verify_document(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::verify_stored(&s, t, id).await?))
}

#[derive(Debug, Deserialize)]
pub struct VerifyBody {
    pub file_base64: Option<String>,
}

/// `POST /api/esign/:id/verify` — check a SUPPLIED copy of the file against the locked fingerprint.
pub async fn verify_upload(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<VerifyBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let b64 = body
        .file_base64
        .as_deref()
        .filter(|b| !b.trim().is_empty())
        .ok_or_else(|| AppError::Validation("Send the file to check as base64.".into()))?;
    Ok(Json(service::verify_bytes(&s, t, id, b64).await?))
}

// ── The signer's public door (long random code, no account needed) ──────────────────────────────

fn public_record_json(r: &service::RecordRow) -> Value {
    json!({
        "kind": r.kind,
        "signer_name": r.signer_name,
        "signer_email": r.signer_email,
        "signed_at": r.signed_at,
        "ip": r.ip,
        "browser": r.browser,
        "document_sha256": r.document_sha256,
        "signed_pdf_sha256": r.signed_pdf_sha256,
        "consent_checked": r.consent_checked,
        "consent_text": r.consent_text,
        "testing_only": r.testing_only,
        "drawn": r.drawn,
        "created_at": r.created_at,
    })
}

async fn public_payload(s: &AppState, doc: &EsignRow, code: &str) -> Value {
    let business = {
        let b = crate::branding::booking_branding(&s.db, doc.tenant_id, &json!({})).await;
        b.as_ref()
            .and_then(|v| v.get("name"))
            .and_then(|v| v.as_str())
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .unwrap_or_else(|| "Your document".to_string())
    };
    let records = service::records_of(&s.db, doc.tenant_id, doc.id)
        .await
        .unwrap_or_default();
    let recs: Vec<Value> = records
        .iter()
        .filter(|r| ["sent", "signed", "declined", "void"].contains(&r.kind.as_str()))
        .map(public_record_json)
        .collect();
    let link = service::download_link(s, doc, 300).ok();
    json!({
        "status": doc.status,
        "title": doc.title,
        "business_name": business,
        "source": doc.source,
        "signer_name": doc.signer_name,
        "signer_email": doc.signer_email,
        "message": doc.message,
        "sent_at": doc.sent_at,
        "signed_at": doc.signed_at,
        "declined_at": doc.declined_at,
        "decline_reason": doc.declined_reason,
        "fingerprint": doc.fingerprint,
        "records": recs,
        "consent_text": service::CONSENT_TEXT,
        "testing_only": service::TESTING_ONLY,
        "testing_notice": service::TESTING_NOTICE,
        "pdf_url": format!("/api/public/esign/{}/pdf", code),
        "download_link": link,
    })
}

/// `GET /api/public/esign/:code` — what the signing page shows.
pub async fn public_info(
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let doc = service::find_by_code(&s.db, &code)
        .await?
        .ok_or_else(|| AppError::NotFound("This signing link is not active.".into()))?;
    if doc.status == "draft" {
        return Err(AppError::NotFound(
            "This signing link is not active yet.".into(),
        ));
    }
    Ok(Json(public_payload(&s, &doc, &code).await))
}

/// `POST /api/public/esign/:code/sign` — the signer signs (typed name, consent box ticked,
/// optional drawn strokes). One record, one finished PDF, one copy to each side.
pub async fn public_sign(
    State(s): State<AppState>,
    Path(code): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SignInput>,
) -> ApiResult<impl IntoResponse> {
    let ip = crate::rate_limiter::client_ip_from_headers(&headers).to_string();
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown")
        .to_string();
    let outcome = service::sign_by_code(&s, &code, body, &ip, &ua).await?;
    let (doc, already) = match outcome {
        SignOutcome::Signed(d) => (d, false),
        SignOutcome::AlreadySigned(d) => (d, true),
    };
    let mut payload = public_payload(&s, &doc, &code).await;
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("already_signed".into(), json!(already));
    }
    Ok(Json(payload))
}

#[derive(Debug, Deserialize, Default)]
pub struct DeclineBody {
    #[serde(default)]
    pub reason: Option<String>,
}

/// `POST /api/public/esign/:code/decline`.
pub async fn public_decline(
    State(s): State<AppState>,
    Path(code): Path<String>,
    headers: HeaderMap,
    Json(body): Json<DeclineBody>,
) -> ApiResult<impl IntoResponse> {
    let ip = crate::rate_limiter::client_ip_from_headers(&headers).to_string();
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown")
        .to_string();
    let doc = service::decline_by_code(&s, &code, body.reason.as_deref(), &ip, &ua).await?;
    Ok(Json(public_payload(&s, &doc, &code).await))
}

/// `GET /api/public/esign/:code/pdf` — a 302 to an expiring pre-signed link on R2.
pub async fn public_pdf(
    State(s): State<AppState>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let doc = service::find_by_code(&s.db, &code)
        .await?
        .ok_or_else(|| AppError::NotFound("This signing link is not active.".into()))?;
    if doc.status == "draft" {
        return Err(AppError::NotFound(
            "This signing link is not active yet.".into(),
        ));
    }
    let link = service::download_link(&s, &doc, 300)?;
    let url = link.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let mut headers = HeaderMap::new();
    if let Ok(v) = HeaderValue::from_str(url) {
        headers.insert(header::LOCATION, v);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok((StatusCode::FOUND, headers).into_response())
}

fn not_active_page() -> Response {
    (
        StatusCode::NOT_FOUND,
        Html(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <title>Signing link not active</title></head>\
             <body style=\"font-family:-apple-system,Segoe UI,Roboto,sans-serif;padding:40px 20px;text-align:center\">\
             <h1 style=\"font-size:20px\">This signing link is not active</h1>\
             <p>Check the link in your message, or reply to the person who sent it.</p></body></html>",
        ),
    )
        .into_response()
}

/// `GET /sign/:code` — the signing page (works on a phone).
pub async fn public_page(State(s): State<AppState>, Path(code): Path<String>) -> Response {
    let doc = match service::find_by_code(&s.db, &code).await {
        Ok(Some(d)) => d,
        _ => return not_active_page(),
    };
    if doc.status == "draft" {
        return not_active_page();
    }
    let business = {
        let b = crate::branding::booking_branding(&s.db, doc.tenant_id, &json!({})).await;
        b.as_ref()
            .and_then(|v| v.get("name"))
            .and_then(|v| v.as_str())
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .unwrap_or_else(|| "Your document".to_string())
    };
    let primary = {
        let b = crate::branding::booking_branding(&s.db, doc.tenant_id, &json!({})).await;
        b.as_ref()
            .and_then(|v| v.get("primary"))
            .and_then(|v| v.as_str())
            .filter(|c| c.starts_with('#') && (c.len() == 7 || c.len() == 4))
            .unwrap_or("#2563eb")
            .to_string()
    };
    let records = service::records_of(&s.db, doc.tenant_id, doc.id)
        .await
        .unwrap_or_default();
    let signed_rec = records.iter().find(|r| r.kind == "signed");
    let (state_box, form) = match doc.status.as_str() {
        "signed" => {
            let r = signed_rec;
            let box_html = format!(
                "<div class=\"state ok\"><strong>Signed</strong> — {name}, {at}.</div>\
                 <div class=\"card\"><h3>Signing record</h3><div class=\"rec\">\
                 <div><span>Signer</span><b>{name}</b></div>\
                 <div><span>Email</span><b>{email}</b></div>\
                 <div><span>Signed at</span><b>{at}</b></div>\
                 <div><span>IP address</span><b>{ip}</b></div>\
                 <div><span>Browser</span><b class=\"ua\">{ua}</b></div>\
                 <div><span>Document fingerprint (SHA-256)</span><b class=\"hash\">{fp}</b></div>\
                 <div><span>Signed copy fingerprint (SHA-256)</span><b class=\"hash\">{sfp}</b></div>\
                 <div><span>Consent box</span><b>Ticked</b></div>\
                 </div><p class=\"small\">{consent}</p></div>",
                name = esc(r.and_then(|x| x.signer_name.clone()).unwrap_or_else(|| doc.signer_name.clone().unwrap_or_default()).as_str()),
                email = esc(r.and_then(|x| x.signer_email.clone()).unwrap_or_else(|| doc.signer_email.clone()).as_str()),
                at = esc(&doc.signed_at.map(service::fmt_datetime).unwrap_or_default()),
                ip = esc(r.and_then(|x| x.ip.clone()).unwrap_or_default().as_str()),
                ua = esc(r.and_then(|x| x.browser.clone()).unwrap_or_default().as_str()),
                fp = esc(r.and_then(|x| x.document_sha256.clone()).unwrap_or_default().as_str()),
                sfp = esc(r.and_then(|x| x.signed_pdf_sha256.clone()).unwrap_or_default().as_str()),
                consent = esc(r.and_then(|x| x.consent_text.clone()).unwrap_or_else(|| service::CONSENT_TEXT.to_string()).as_str()),
            );
            (box_html, String::new())
        }
        "declined" => (
            "<div class=\"state no\"><strong>Declined</strong> — this document was not signed.</div>"
                .to_string(),
            String::new(),
        ),
        "void" => (
            "<div class=\"state no\"><strong>Withdrawn</strong> — this signature request is no longer active.</div>"
                .to_string(),
            String::new(),
        ),
        _ => {
            let notice = if service::TESTING_ONLY {
                format!(
                    "<div class=\"state warn\"><strong>Testing only.</strong> {}</div>",
                    esc(service::TESTING_NOTICE)
                )
            } else {
                String::new()
            };
            let msg = doc
                .message
                .as_deref()
                .filter(|m| !m.trim().is_empty())
                .map(|m| format!("<div class=\"card\"><p>{}</p></div>", esc(m)))
                .unwrap_or_default();
            let box_html = format!("{notice}{msg}");
            let form_html = format!(
                r##"<div class="card">
  <h3>Sign this document</h3>
  <label class="lab" for="signerName">Type your full name</label>
  <input type="text" id="signerName" autocomplete="name" placeholder="Your full name" value="{hint}">
  <div class="drawlabel">Or draw your name (optional)</div>
  <canvas id="sigPad" width="600" height="150"></canvas>
  <button type="button" class="btn" id="clearPad" onclick="clearPad()">Clear drawing</button>
  <label class="consent"><input type="checkbox" id="consentBox"> <span>{consent}</span></label>
  <div class="notice">{notice}</div>
  <div class="actions">
    <button class="btn primary" id="signBtn" onclick="signDoc()">Sign and send me my copy</button>
  </div>
  <div class="actions">
    <button class="btn ghost" id="declineBtn" onclick="declineDoc()">Decline to sign</button>
  </div>
</div>"##,
                hint = esc(doc.signer_name.as_deref().unwrap_or("")),
                consent = esc(service::CONSENT_TEXT),
                notice = if service::TESTING_ONLY {
                    esc(service::TESTING_NOTICE)
                } else {
                    String::new()
                },
            );
            (box_html, form_html)
        }
    };
    let pdf_link = format!(
        "<a class=\"pdf\" href=\"/api/public/esign/{}/pdf\" target=\"_blank\" rel=\"noopener\">Open the {}</a>",
        esc(&code),
        if doc.status == "signed" {
            "finished PDF (link expires in 5 minutes; refresh this page for a fresh one)"
        } else {
            "document (link expires in 5 minutes; refresh this page for a fresh one)"
        }
    );
    let html = format!(
        r##"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} — {business}</title>
<style>
  :root {{ --primary: {primary}; --ink:#111827; --muted:#6b7280; --line:#e5e7eb; --bg:#f6f7f9; }}
  * {{ box-sizing: border-box; }}
  body {{ margin:0; font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Helvetica,Arial,sans-serif; background:var(--bg); color:var(--ink); }}
  header {{ background:var(--primary); color:#fff; padding:18px 16px; }}
  header h1 {{ margin:0; font-size:18px; font-weight:700; }}
  main {{ max-width:680px; margin:0 auto; padding:16px; }}
  .card {{ background:#fff; border:1px solid var(--line); border-radius:12px; padding:16px; margin-top:14px; }}
  .card h3 {{ margin:0 0 10px; font-size:15px; }}
  .meta {{ display:flex; flex-wrap:wrap; gap:8px 18px; font-size:13px; color:var(--muted); }}
  .lab, .drawlabel {{ display:block; font-size:13px; color:var(--muted); margin-top:10px; }}
  input[type=text] {{ width:100%; padding:11px; border:1px solid var(--line); border-radius:8px; font-size:15px; margin:6px 0; font-family:inherit; }}
  canvas {{ width:100%; height:150px; border:1px dashed #9ca3af; border-radius:8px; background:#fff; touch-action:none; display:block; }}
  .btn {{ width:100%; padding:12px 14px; border-radius:10px; border:1px solid var(--line); background:#fff; font-size:15px; font-weight:600; cursor:pointer; color:var(--ink); margin-top:10px; }}
  .btn.primary {{ background:var(--primary); border-color:var(--primary); color:#fff; }}
  .btn.ghost {{ color:#b91c1c; }}
  .consent {{ display:flex; gap:10px; align-items:flex-start; margin-top:14px; font-size:14px; line-height:1.45; }}
  .consent input {{ margin-top:3px; width:20px; height:20px; flex:none; }}
  .notice {{ margin-top:10px; padding:10px 12px; border-radius:8px; background:#fffbeb; border:1px solid #fde68a; font-size:13px; }}
  .state {{ margin-top:14px; padding:12px 14px; border-radius:10px; font-size:14px; }}
  .state.ok {{ background:#ecfdf5; border:1px solid #a7f3d0; }}
  .state.no {{ background:#fef2f2; border:1px solid #fecaca; }}
  .state.warn {{ background:#fffbeb; border:1px solid #fde68a; }}
  .rec div {{ display:flex; justify-content:space-between; gap:14px; padding:6px 0; border-bottom:1px solid var(--line); font-size:13.5px; flex-wrap:wrap; }}
  .rec span {{ color:var(--muted); }}
  .rec b {{ font-weight:600; word-break:break-word; text-align:right; }}
  .rec b.hash {{ font-size:11.5px; font-family:ui-monospace,Menlo,monospace; }}
  .rec b.ua {{ font-size:12px; max-width:60%; }}
  .small {{ font-size:12px; color:var(--muted); margin-top:8px; }}
  a.pdf {{ display:inline-block; margin-top:12px; font-size:13px; color:var(--primary); }}
  #toast {{ position:fixed; left:50%; bottom:18px; transform:translateX(-50%); background:#111827; color:#fff; padding:10px 16px; border-radius:10px; font-size:14px; display:none; max-width:90vw; }}
</style></head>
<body>
<header><h1>{business}</h1></header>
<main>
  <div class="card">
    <div class="meta">
      <span>{title}</span>
      <span>To be signed by {signer_email}</span>
    </div>
    {pdf_link}
  </div>
  {state_box}
  {form}
</main>
<div id="toast"></div>
<script>
  var CODE = {code_json};
  var STROKES = [];
  function toast(msg) {{
    var t = document.getElementById('toast');
    t.textContent = msg; t.style.display = 'block';
    setTimeout(function () {{ t.style.display = 'none'; }}, 6000);
  }}
  var pad = document.getElementById('sigPad');
  if (pad) {{
    var ctx = pad.getContext('2d');
    ctx.lineWidth = 2.5; ctx.lineCap = 'round'; ctx.strokeStyle = '#111827';
    var drawing = false, current = [];
    function norm(ev) {{
      var r = pad.getBoundingClientRect();
      return [Math.min(1, Math.max(0, (ev.clientX - r.left) / r.width)),
              Math.min(1, Math.max(0, (ev.clientY - r.top) / r.height))];
    }}
    pad.addEventListener('pointerdown', function (ev) {{
      pad.setPointerCapture(ev.pointerId);
      drawing = true; current = [norm(ev)];
      ctx.beginPath(); ctx.moveTo(current[0][0] * pad.width, current[0][1] * pad.height);
    }});
    pad.addEventListener('pointermove', function (ev) {{
      if (!drawing) return;
      var p = norm(ev); current.push(p);
      ctx.lineTo(p[0] * pad.width, p[1] * pad.height); ctx.stroke();
    }});
    pad.addEventListener('pointerup', function () {{
      if (!drawing) return;
      drawing = false;
      if (current.length >= 2) STROKES.push(current);
      current = [];
    }});
  }}
  function clearPad() {{
    STROKES = [];
    if (pad) {{ pad.getContext('2d').clearRect(0, 0, pad.width, pad.height); }}
  }}
  function post(path, body) {{
    return fetch('/api/public/esign/' + encodeURIComponent(CODE) + path, {{
      method: 'POST', headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify(body || {{}})
    }}).then(function (r) {{
      return r.json().catch(function () {{ return {{}}; }}).then(function (d) {{
        if (!r.ok) {{ throw new Error(d.error || d.message || ('Request failed (' + r.status + ')')); }}
        return d;
      }});
    }});
  }}
  function signDoc() {{
    var name = (document.getElementById('signerName').value || '').trim();
    var consent = document.getElementById('consentBox').checked;
    if (name.length < 2) {{ toast('Type your full name first.'); return; }}
    if (!consent) {{ toast('Tick the box agreeing to sign electronically first.'); return; }}
    var b = document.getElementById('signBtn');
    b.disabled = true; b.textContent = 'Signing…';
    post('/sign', {{ signer_name: name, consent: consent, strokes: STROKES }}).then(function () {{
      toast('Signed — your copy is on its way.'); setTimeout(function () {{ location.reload(); }}, 700);
    }}).catch(function (e) {{
      toast(e.message || String(e));
      b.disabled = false; b.textContent = 'Sign and send me my copy';
    }});
  }}
  function declineDoc() {{
    var reason = prompt('Want to say why? (optional)') || '';
    post('/decline', {{ reason: reason }}).then(function () {{
      toast('Declined — we have let them know.'); setTimeout(function () {{ location.reload(); }}, 700);
    }}).catch(function (e) {{ toast(e.message || String(e)); }});
  }}
</script>
</body></html>"##,
        title = esc(&doc.title),
        business = esc(&business),
        primary = esc(&primary),
        signer_email = esc(&doc.signer_email),
        pdf_link = pdf_link,
        state_box = state_box,
        form = form,
        code_json = serde_json::to_string(&code).unwrap_or_else(|_| "\"\"".to_string()),
    );
    Html(html).into_response()
}
