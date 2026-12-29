//! E-signatures — the data rules (kanban t_f606caf8, Card 5).
//!
//! * A signature request is either a QUOTE that says "Require signature" or an UPLOADED PDF.
//! * A draft is editable. Sending LOCKS the document: the exact bytes stored in the private R2
//!   bucket are fingerprinted (SHA-256) and that fingerprint is frozen on the request. A change
//!   after that needs a NEW signature request — a locked request never changes.
//! * The signer types (and may also draw) a name and ticks a box agreeing to sign electronically.
//!   Signing writes ONE signing record: signer name and email, the time, the IP address, the
//!   browser, the document fingerprint and the exact consent wording that was shown.
//! * The signing record is APPEND-ONLY. A database trigger refuses every UPDATE and every DELETE
//!   while the document exists, and the RLS policy grants SELECT and INSERT only. The app has no
//!   arm that edits or deletes a record.
//! * The finished PDF (the document + its signing record, in one file) is stored in R2 under its
//!   own fingerprint and is opened with a SHORT-LIVED pre-signed link (a link that expires).
//! * A copy goes to BOTH sides (the signer and the copy-to address on the request) and the
//!   document is saved on the contact (its timeline + the document row itself).
//! * Triggers: EsignSent, EsignSigned, EsignDeclined and EsignNotSigned (not signed after the
//!   number of days chosen on the document — `due_days`, default 3).
//! * SAME EVENT, ONE RESULT: every record kind is written behind a unique index on
//!   (document_id, kind), so a double press, a repeated send or a repeated scan changes nothing.

use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::client_portal::r2::R2;
use crate::errors::AppError;
use crate::quotes::pdf::{self, Line};
use crate::quotes::service::QuoteRow;

pub const PUBLIC_BASE_URL: &str = "https://app.coreswiftcrm.com";
/// A pre-signed download link lives 7 days (the longest SigV4 allows). On-demand links live 5 min.
pub const EMAIL_LINK_TTL_SECS: u64 = 604800;
pub const MAX_PDF_BYTES: usize = 6 * 1024 * 1024;
pub const DEFAULT_DUE_DAYS: i64 = 3;

/// THE CONSENT WORDING. One constant, shown verbatim on the signing page and stored on the record.
///
/// David's decision 3 (2026-12-28): OWN TESTING ONLY until David confirms a lawyer has reviewed
/// the consent wording and the signing record. While [`TESTING_ONLY`] is true the signing page
/// says so in plain words and every record is stamped `testing_only = true`. Flipping the one
/// constant after the lawyer signs off is the whole change; nothing else moves.
pub const CONSENT_TEXT: &str = "I agree to sign this document electronically. I understand that my \
name — typed here or drawn in the box — together with the time, my IP address and my browser, is my \
signature on this document, that the signing record above becomes part of the document, and that a \
copy of the finished PDF will be emailed to me and to the sender.";

/// Own testing only until a lawyer has approved the consent wording (David's decision 3).
pub const TESTING_ONLY: bool = true;

pub const TESTING_NOTICE: &str =
    "For our own testing only — not for client contracts. This consent \
wording and signing record have not yet been reviewed by a lawyer.";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EsignRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub contact_id: Option<Uuid>,
    pub quote_id: Option<Uuid>,
    pub title: String,
    pub source: String,
    pub status: String,
    pub signer_name: Option<String>,
    pub signer_email: String,
    pub copy_to_email: Option<String>,
    pub message: Option<String>,
    pub due_days: i32,
    pub public_code: String,
    pub original_r2_key: String,
    pub original_sha256: String,
    pub original_bytes: i64,
    pub original_content_type: String,
    pub original_filename: Option<String>,
    pub fingerprint: Option<String>,
    pub signed_r2_key: Option<String>,
    pub signed_sha256: Option<String>,
    pub signed_bytes: Option<i64>,
    pub sent_at: Option<DateTime<Utc>>,
    pub signed_at: Option<DateTime<Utc>>,
    pub declined_at: Option<DateTime<Utc>>,
    pub declined_reason: Option<String>,
    pub voided_at: Option<DateTime<Utc>>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RecordRow {
    pub id: Uuid,
    pub kind: String,
    pub signer_name: Option<String>,
    pub signer_email: Option<String>,
    pub signed_at: Option<DateTime<Utc>>,
    pub ip: Option<String>,
    pub browser: Option<String>,
    pub document_sha256: Option<String>,
    pub signed_pdf_sha256: Option<String>,
    pub consent_checked: bool,
    pub consent_text: Option<String>,
    pub testing_only: bool,
    pub drawn: bool,
    pub detail: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UploadInput {
    pub title: Option<String>,
    pub contact_id: Option<Uuid>,
    pub signer_name: Option<String>,
    pub signer_email: Option<String>,
    pub copy_to_email: Option<String>,
    pub message: Option<String>,
    pub due_days: Option<i64>,
    pub pdf_base64: Option<String>,
    pub filename: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct QuoteRequestInput {
    pub quote_id: Option<Uuid>,
    pub signer_email: Option<String>,
    pub copy_to_email: Option<String>,
    pub message: Option<String>,
    pub due_days: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct SignInput {
    pub signer_name: Option<String>,
    #[serde(default)]
    pub consent: Option<bool>,
    /// A DRAWN name: polylines in normalised 0..1 coordinates (0,0 = top-left of the box).
    #[serde(default)]
    pub strokes: Option<Vec<Vec<[f32; 2]>>>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn random_code() -> String {
    let a: [u8; 32] = rand::random();
    hex::encode(a)
}

pub fn fmt_datetime(dt: DateTime<Utc>) -> String {
    dt.format("%B %-d, %Y at %-I:%M %p UTC").to_string()
}

fn r2_of(state: &crate::AppState) -> Result<&R2, AppError> {
    state.r2.as_ref().ok_or_else(|| {
        AppError::ServiceUnavailable(
            "File storage is not configured on this deployment, so signed documents cannot be \
             stored here."
                .into(),
        )
    })
}

fn clean_opt(v: Option<&str>, label: &str, max: usize) -> Result<Option<String>, AppError> {
    match v {
        None => Ok(None),
        Some(s) if s.trim().is_empty() => Ok(None),
        Some(s) => {
            let c = crate::security::free_text::single_line(s, label, max)?;
            let c = c.trim().to_string();
            if c.is_empty() {
                Ok(None)
            } else {
                Ok(Some(c))
            }
        }
    }
}

fn clean_email(v: &str, label: &str) -> Result<String, AppError> {
    let e = v.trim().to_lowercase();
    let ok = e.len() >= 3
        && e.len() <= 254
        && !e.chars().any(|c| c.is_whitespace() || c.is_control())
        && match e.split_once('@') {
            Some((a, b)) => {
                !a.is_empty() && !b.is_empty() && !b.starts_with('.') && b.contains('.')
            }
            None => false,
        };
    if !ok {
        return Err(AppError::Validation(format!(
            "{label} does not look like an email address."
        )));
    }
    Ok(e)
}

fn clean_due_days(v: Option<i64>) -> Result<i32, AppError> {
    let d = v.unwrap_or(DEFAULT_DUE_DAYS);
    if !(1..=365).contains(&d) {
        return Err(AppError::Validation(
            "The number of days not signed must be between 1 and 365.".into(),
        ));
    }
    Ok(d as i32)
}

/// Resolve the account's display name for the signing page and the finished PDF.
async fn business_name(db: &PgPool, tenant: Uuid) -> String {
    let b = crate::branding::booking_branding(db, tenant, &json!({})).await;
    b.as_ref()
        .and_then(|v| v.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Your document".to_string())
}

async fn contact_belongs(db: &PgPool, tenant: Uuid, contact_id: Uuid) -> Result<(), AppError> {
    let exists: Option<i32> =
        sqlx::query_scalar("SELECT 1 FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(tenant)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
    if exists.is_none() {
        return Err(AppError::Validation(
            "That contact does not belong to this account.".into(),
        ));
    }
    Ok(())
}

async fn user_email(db: &PgPool, tenant: Uuid, user_id: Option<Uuid>) -> Option<String> {
    let uid = user_id?;
    let row: Option<(String,)> =
        sqlx::query_as("SELECT email FROM users WHERE id = $1 AND tenant_id = $2 LIMIT 1")
            .bind(uid)
            .bind(tenant)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
    row.map(|r| r.0).filter(|e| !e.trim().is_empty())
}

async fn contact_email(db: &PgPool, tenant: Uuid, contact_id: Uuid) -> Option<String> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(tenant)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
    row.and_then(|r| r.0)
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
}

pub async fn get_document(db: &PgPool, tenant: Uuid, id: Uuid) -> Result<EsignRow, AppError> {
    sqlx::query_as::<_, EsignRow>("SELECT * FROM esign_documents WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::NotFound("Document not found".into()))
}

pub async fn find_by_code(db: &PgPool, code: &str) -> Result<Option<EsignRow>, AppError> {
    if code.len() < 16 || !code.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(None);
    }
    sqlx::query_as::<_, EsignRow>("SELECT * FROM esign_documents WHERE public_code = $1")
        .bind(code)
        .fetch_optional(db)
        .await
        .map_err(AppError::Database)
}

pub async fn records_of(
    db: &PgPool,
    tenant: Uuid,
    document_id: Uuid,
) -> Result<Vec<RecordRow>, AppError> {
    sqlx::query_as::<_, RecordRow>(
        "SELECT id, kind, signer_name, signer_email, signed_at, ip, browser, document_sha256,
                signed_pdf_sha256, consent_checked, consent_text, testing_only, drawn, detail,
                created_at
           FROM esign_records
          WHERE document_id = $1 AND tenant_id = $2
          ORDER BY created_at, id",
    )
    .bind(document_id)
    .bind(tenant)
    .fetch_all(db)
    .await
    .map_err(AppError::Database)
}

pub async fn list_documents(
    db: &PgPool,
    tenant: Uuid,
    contact_id: Option<Uuid>,
    status: Option<&str>,
    limit: i64,
) -> Result<Vec<Value>, AppError> {
    #[derive(sqlx::FromRow)]
    struct ListRow {
        id: Uuid,
        contact_id: Option<Uuid>,
        quote_id: Option<Uuid>,
        title: String,
        source: String,
        status: String,
        signer_name: Option<String>,
        signer_email: String,
        copy_to_email: Option<String>,
        due_days: i32,
        public_code: String,
        fingerprint: Option<String>,
        signed_sha256: Option<String>,
        sent_at: Option<DateTime<Utc>>,
        signed_at: Option<DateTime<Utc>>,
        declined_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
        customer_name: Option<String>,
    }
    let rows: Vec<ListRow> = sqlx::query_as(
        "SELECT d.id, d.contact_id, d.quote_id, d.title, d.source, d.status, d.signer_name,
                d.signer_email, d.copy_to_email, d.due_days, d.public_code, d.fingerprint,
                d.signed_sha256, d.sent_at, d.signed_at, d.declined_at, d.created_at,
                NULLIF(trim(COALESCE(ct.first_name, '') || ' ' || COALESCE(ct.last_name, '')), '') AS customer_name
           FROM esign_documents d
           LEFT JOIN contacts ct ON ct.id = d.contact_id AND ct.tenant_id = d.tenant_id
          WHERE d.tenant_id = $1
            AND ($2::uuid IS NULL OR d.contact_id = $2)
            AND ($3::text IS NULL OR d.status = $3)
          ORDER BY d.created_at DESC
          LIMIT $4",
    )
    .bind(tenant)
    .bind(contact_id)
    .bind(status)
    .bind(limit.clamp(1, 500))
    .fetch_all(db)
    .await
    .map_err(AppError::Database)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id, "contact_id": r.contact_id, "quote_id": r.quote_id,
                "title": r.title, "source": r.source, "status": r.status,
                "signer_name": r.signer_name, "signer_email": r.signer_email,
                "copy_to_email": r.copy_to_email, "due_days": r.due_days,
                "public_code": r.public_code, "fingerprint": r.fingerprint,
                "signed_sha256": r.signed_sha256,
                "sent_at": r.sent_at, "signed_at": r.signed_at, "declined_at": r.declined_at,
                "created_at": r.created_at, "customer_name": r.customer_name,
                "sign_url": format!("{}/sign/{}", PUBLIC_BASE_URL, r.public_code),
            })
        })
        .collect())
}

/// Create a DRAFT signature request for an uploaded PDF.
pub async fn create_upload(
    state: &crate::AppState,
    tenant: Uuid,
    actor: Option<Uuid>,
    input: UploadInput,
) -> Result<EsignRow, AppError> {
    let r2 = r2_of(state)?;
    let title = clean_opt(input.title.as_deref(), "Title", 200)?
        .ok_or_else(|| AppError::Validation("Give the document a title.".into()))?;
    if let Some(cid) = input.contact_id {
        contact_belongs(&state.db, tenant, cid).await?;
    }
    let raw_email = input
        .signer_email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| AppError::Validation("The person signing needs an email address.".into()))?;
    let signer_email = clean_email(&raw_email, "The signer's email")?;
    let signer_name = clean_opt(input.signer_name.as_deref(), "Signer name", 160)?;
    let copy_to_email = match input
        .copy_to_email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(e) => Some(clean_email(e, "The copy-to email")?),
        None => None,
    };
    let message = clean_opt(input.message.as_deref(), "Message", 2000)?;
    let due_days = clean_due_days(input.due_days)?;
    let filename = clean_opt(input.filename.as_deref(), "File name", 160)?
        .unwrap_or_else(|| "document.pdf".to_string());

    let b64 = input
        .pdf_base64
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Validation("Choose a PDF file to sign.".into()))?;
    let cleaned = match b64.split_once("base64,") {
        Some((head, rest)) if head.starts_with("data:") => rest,
        _ => b64,
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned.trim())
        .map_err(|_| {
            AppError::Validation("The uploaded file could not be read as base64.".into())
        })?;
    if bytes.is_empty() {
        return Err(AppError::Validation("The uploaded PDF is empty.".into()));
    }
    if bytes.len() > MAX_PDF_BYTES {
        return Err(AppError::Validation(
            "The PDF is larger than 6 MB. Split it or compress it first.".into(),
        ));
    }
    if !bytes.starts_with(b"%PDF-") {
        return Err(AppError::Validation(
            "Only a PDF file can be sent for signature.".into(),
        ));
    }
    let sha = sha256_hex(&bytes);
    let id = Uuid::new_v4();
    let code = random_code();
    let key = format!("esign/{tenant}/{id}/original.pdf");
    r2.put(&key, &bytes, "application/pdf")
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("Could not store the PDF: {e}")))?;
    let row: EsignRow = sqlx::query_as(
        "INSERT INTO esign_documents
            (id, tenant_id, contact_id, quote_id, title, source, status, signer_name, signer_email,
             copy_to_email, message, due_days, public_code, original_r2_key, original_sha256,
             original_bytes, original_content_type, original_filename, created_by)
         VALUES ($1,$2,$3,NULL,$4,'upload','draft',$5,$6,$7,$8,$9,$10,$11,$12,$13,'application/pdf',$14,$15)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(input.contact_id)
    .bind(&title)
    .bind(&signer_name)
    .bind(&signer_email)
    .bind(&copy_to_email)
    .bind(&message)
    .bind(due_days)
    .bind(&code)
    .bind(&key)
    .bind(&sha)
    .bind(bytes.len() as i64)
    .bind(&filename)
    .bind(actor)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;
    Ok(row)
}

/// Create (if needed) and SEND the signature request for one SENT quote version. Idempotent: a
/// live request for that quote answers the same row. Returns the request.
pub async fn ensure_quote_request(
    state: &crate::AppState,
    tenant: Uuid,
    actor: Option<Uuid>,
    q: &QuoteRow,
    signer_email: Option<&str>,
    copy_to_email: Option<&str>,
    message: Option<&str>,
    due_days: Option<i64>,
) -> Result<EsignRow, AppError> {
    let existing: Option<EsignRow> = sqlx::query_as(
        "SELECT * FROM esign_documents WHERE quote_id = $1 AND tenant_id = $2 AND status <> 'void'
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(q.id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    if let Some(mut row) = existing {
        if row.status == "draft" {
            row = send_document(state, tenant, row.id).await?;
        }
        return Ok(row);
    }
    if q.sent_at.is_none() {
        return Err(AppError::Conflict(
            "Send the quote first — a signature request locks the sent quote.".into(),
        ));
    }
    let r2 = r2_of(state)?;
    let contact_hint = contact_email(&state.db, tenant, q.contact_id).await;
    let signer_email =
        match signer_email
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(contact_hint)
        {
            Some(e) => clean_email(&e, "The signer's email")?,
            None => return Err(AppError::Validation(
                "Add an email address to the contact first, or send the signer's email with the \
                 request."
                    .into(),
            )),
        };
    let copy_to_email = match copy_to_email
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    {
        Some(e) => Some(clean_email(&e, "The copy-to email")?),
        None => user_email(&state.db, tenant, q.created_by.or(actor)).await,
    };
    let message = clean_opt(message, "Message", 2000)?;
    let due_days = clean_due_days(due_days)?;
    let (customer, _ct_email) = {
        let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT first_name, last_name FROM contacts WHERE id = $1 AND tenant_id = $2",
        )
        .bind(q.contact_id)
        .bind(tenant)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten();
        match row {
            Some((f, l)) => (
                format!("{} {}", f.unwrap_or_default(), l.unwrap_or_default())
                    .trim()
                    .to_string(),
                None::<String>,
            ),
            None => (String::new(), None),
        }
    };
    let signer_name = if customer.is_empty() {
        None
    } else {
        Some(customer)
    };

    let bytes = crate::quotes::handlers::quote_pdf_bytes(&state.db, q).await?;
    let sha = sha256_hex(&bytes);
    let id = Uuid::new_v4();
    let code = random_code();
    let key = format!("esign/{tenant}/{id}/original.pdf");
    r2.put(&key, &bytes, "application/pdf")
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("Could not store the quote PDF: {e}")))?;
    let title = format!("Quote {} (version {})", q.quote_number, q.version);
    let row: EsignRow = sqlx::query_as(
        "INSERT INTO esign_documents
            (id, tenant_id, contact_id, quote_id, title, source, status, signer_name, signer_email,
             copy_to_email, message, due_days, public_code, original_r2_key, original_sha256,
             original_bytes, original_content_type, original_filename, created_by)
         VALUES ($1,$2,$3,$4,$5,'quote','draft',$6,$7,$8,$9,$10,$11,$12,$13,$14,'application/pdf',$15,$16)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(Some(q.contact_id))
    .bind(q.id)
    .bind(&title)
    .bind(&signer_name)
    .bind(&signer_email)
    .bind(&copy_to_email)
    .bind(&message)
    .bind(due_days)
    .bind(&code)
    .bind(&key)
    .bind(&sha)
    .bind(bytes.len() as i64)
    .bind(format!("{}-v{}.pdf", q.quote_number, q.version))
    .bind(actor.or(q.created_by))
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;
    send_document(state, tenant, row.id).await
}

/// Lock a draft and send it: fingerprint the stored bytes, freeze them, email the signer.
pub async fn send_document(
    state: &crate::AppState,
    tenant: Uuid,
    id: Uuid,
) -> Result<EsignRow, AppError> {
    let r2 = r2_of(state)?;
    let doc = get_document(&state.db, tenant, id).await?;
    match doc.status.as_str() {
        "sent" | "signed" | "declined" => return Ok(doc),
        "void" => {
            return Err(AppError::Conflict(
                "This request was withdrawn and cannot be sent.".into(),
            ))
        }
        _ => {}
    }
    let bytes = r2
        .get(&doc.original_r2_key)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("Could not read the stored PDF: {e}")))?;
    let sha = sha256_hex(&bytes);
    if sha != doc.original_sha256 {
        return Err(AppError::Conflict(
            "The stored file changed while the request was a draft, so it was not sent. Upload it \
             again."
                .into(),
        ));
    }
    let sent: Option<EsignRow> = sqlx::query_as(
        "UPDATE esign_documents
            SET status = 'sent', sent_at = now(), fingerprint = $3, updated_at = now()
          WHERE id = $1 AND tenant_id = $2 AND status = 'draft'
          RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(&sha)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let Some(row) = sent else {
        return get_document(&state.db, tenant, id).await;
    };
    let _ = insert_record(
        &state.db,
        &row,
        "sent",
        RecordFields {
            document_sha256: Some(sha.clone()),
            ..Default::default()
        },
    )
    .await;
    let link = format!("{}/sign/{}", PUBLIC_BASE_URL, row.public_code);
    let mut body = format!(
        "Hello{},\n\n{} has sent you a document to sign: {}\n\nOpen it here:\n{}\n\n",
        row.signer_name
            .as_deref()
            .map(|n| format!(" {}", n))
            .unwrap_or_default(),
        business_name(&state.db, tenant).await,
        row.title,
        link
    );
    if let Some(m) = row.message.as_deref().filter(|m| !m.trim().is_empty()) {
        body.push_str(m.trim());
        body.push_str("\n\n");
    }
    body.push_str(&format!(
        "This link belongs to {}. You will be asked to tick a box agreeing to sign electronically \
         before you sign.\n\nIf you were not expecting this, tell the person who sent it.\n",
        row.signer_email
    ));
    queue_mail(
        &state.db,
        tenant,
        &row.signer_email,
        &format!("Please sign: {}", row.title),
        &body,
    )
    .await;
    fire_trigger(&state.db, tenant, row.contact_id, "EsignSent").await;
    timeline(
        &state.db,
        tenant,
        row.contact_id,
        &format!("Signature requested — {}", row.title),
        "esign_sent",
        json!({ "document_id": row.id, "signer_email": row.signer_email }),
    )
    .await;
    Ok(row)
}

#[derive(Default)]
struct RecordFields {
    signer_name: Option<String>,
    signer_email: Option<String>,
    signed_at: Option<DateTime<Utc>>,
    ip: Option<String>,
    browser: Option<String>,
    document_sha256: Option<String>,
    signed_pdf_sha256: Option<String>,
    consent_checked: bool,
    consent_text: Option<String>,
    testing_only: bool,
    drawn: bool,
    detail: Value,
}

/// Append ONE record. The unique index on (document_id, kind) for the once-only kinds makes a
/// repeat a no-op that returns false.
async fn insert_record(
    db: &PgPool,
    doc: &EsignRow,
    kind: &str,
    f: RecordFields,
) -> Result<bool, sqlx::Error> {
    let got = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO esign_records
            (tenant_id, document_id, kind, signer_name, signer_email, signed_at, ip, browser,
             document_sha256, signed_pdf_sha256, consent_checked, consent_text, testing_only,
             drawn, detail)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
         ON CONFLICT DO NOTHING
         RETURNING id",
    )
    .bind(doc.tenant_id)
    .bind(doc.id)
    .bind(kind)
    .bind(&f.signer_name)
    .bind(&f.signer_email)
    .bind(f.signed_at)
    .bind(&f.ip)
    .bind(&f.browser)
    .bind(&f.document_sha256)
    .bind(&f.signed_pdf_sha256)
    .bind(f.consent_checked)
    .bind(&f.consent_text)
    .bind(f.testing_only)
    .bind(f.drawn)
    .bind(if f.detail.is_null() {
        json!({})
    } else {
        f.detail.clone()
    })
    .fetch_optional(db)
    .await?;
    Ok(got.is_some())
}

async fn queue_mail(db: &PgPool, tenant: Uuid, to: &str, subject: &str, body: &str) {
    if let Err(e) = crate::email::send_plain_email(db, tenant, to, subject, body).await {
        tracing::warn!(to = %to, error = %e, "esign copy email could not be queued");
    }
}

async fn fire_trigger(db: &PgPool, tenant: Uuid, contact_id: Option<Uuid>, event: &str) {
    if let Some(cid) = contact_id {
        crate::events::dispatcher::dispatch_rule_event(
            db,
            tenant,
            event,
            Some("contact"),
            Some(cid),
        )
        .await;
    } else {
        crate::events::dispatcher::dispatch_rule_event(db, tenant, event, None, None).await;
    }
}

async fn timeline(
    db: &PgPool,
    tenant: Uuid,
    contact_id: Option<Uuid>,
    title: &str,
    event_type: &str,
    payload: Value,
) {
    let Some(cid) = contact_id else { return };
    let _ = sqlx::query(
        "INSERT INTO events (id, tenant_id, title, source, event_type, entity_type, entity_id, payload, created_at)
         VALUES (gen_random_uuid(), $1, $2, 'esign', $3, 'contact', $4, $5, NOW())",
    )
    .bind(tenant)
    .bind(title)
    .bind(event_type)
    .bind(cid)
    .bind(payload)
    .execute(db)
    .await;
}

fn validate_strokes(
    strokes: Option<&Vec<Vec<[f32; 2]>>>,
) -> Result<Option<Vec<Vec<[f32; 2]>>>, AppError> {
    let Some(list) = strokes else { return Ok(None) };
    if list.is_empty() {
        return Ok(None);
    }
    if list.len() > 20 {
        return Err(AppError::Validation(
            "The drawn signature has too many strokes — draw the name again.".into(),
        ));
    }
    let mut total = 0usize;
    let mut out: Vec<Vec<[f32; 2]>> = Vec::new();
    for s in list {
        if s.len() < 2 {
            continue;
        }
        total += s.len();
        if total > 600 {
            return Err(AppError::Validation(
                "The drawn signature is too detailed — draw the name again.".into(),
            ));
        }
        let pts: Vec<[f32; 2]> = s
            .iter()
            .map(|p| [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)])
            .collect();
        out.push(pts);
    }
    if out.is_empty() {
        return Ok(None);
    }
    Ok(Some(out))
}

pub enum SignOutcome {
    Signed(EsignRow),
    AlreadySigned(EsignRow),
}

/// The signer presses Sign: consent required, the stored document re-fingerprinted, the record
/// appended (once), the finished PDF built and stored, a copy emailed to BOTH sides, and — for a
/// quote — the quote accepted (the deal moves exactly as a plain Accept would have moved it).
pub async fn sign_by_code(
    state: &crate::AppState,
    code: &str,
    input: SignInput,
    ip: &str,
    browser: &str,
) -> Result<SignOutcome, AppError> {
    let db = &state.db;
    let doc = find_by_code(db, code)
        .await?
        .ok_or_else(|| AppError::NotFound("This signing link is not active.".into()))?;
    match doc.status.as_str() {
        "draft" => {
            return Err(AppError::NotFound(
                "This signing link is not active yet.".into(),
            ))
        }
        "void" => {
            return Err(AppError::Conflict(
                "This signature request was withdrawn, so it can no longer be signed.".into(),
            ))
        }
        "declined" => {
            return Err(AppError::Conflict(
                "This document was already declined, so it can no longer be signed.".into(),
            ))
        }
        "signed" => return Ok(SignOutcome::AlreadySigned(doc)),
        _ => {}
    }
    // THE CONSENT BOX IS REQUIRED — nothing is recorded without it.
    if input.consent != Some(true) {
        return Err(AppError::Validation(
            "Tick the box agreeing to sign electronically before you press Sign.".into(),
        ));
    }
    let signer_name = crate::security::free_text::single_line(
        input.signer_name.as_deref().unwrap_or(""),
        "Your name",
        120,
    )?
    .trim()
    .to_string();
    if signer_name.chars().count() < 2 {
        return Err(AppError::Validation(
            "Type your name in the box before you press Sign.".into(),
        ));
    }
    let strokes = validate_strokes(input.strokes.as_ref())?;
    let r2 = r2_of(state)?;
    let original = r2
        .get(&doc.original_r2_key)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("Could not read the stored PDF: {e}")))?;
    let actual = sha256_hex(&original);
    let expected = doc.fingerprint.clone().unwrap_or_default();
    if expected.is_empty() || actual != expected || actual != doc.original_sha256 {
        return Err(AppError::Conflict(
            "The stored document no longer matches its locked fingerprint, so nothing was signed."
                .into(),
        ));
    }
    let signed_at = Utc::now();
    let browser_clean: String = browser.chars().take(400).collect();
    let ip_clean: String = ip.chars().take(80).collect();

    // Build the finished PDF: the document's own lines, then the signing record, in ONE file.
    let mut lines: Vec<Line> = Vec::new();
    if doc.source == "quote" {
        if let Some(qid) = doc.quote_id {
            if let Ok(q) = crate::quotes::service::get_quote(db, doc.tenant_id, qid).await {
                let q_lines = crate::quotes::handlers::quote_pdf_lines(db, &q).await?;
                lines.extend(q_lines);
                pdf::push_blank(&mut lines, 14.0);
            }
        }
    } else {
        pdf::push_line(&mut lines, "SIGNED DOCUMENT".to_string(), 16.0, true, 0.0);
        pdf::push_blank(&mut lines, 6.0);
        pdf::push_line(
            &mut lines,
            format!("Document: {}", doc.title),
            11.0,
            true,
            0.0,
        );
        pdf::push_line(
            &mut lines,
            format!(
                "Original file: {} ({} bytes)",
                doc.original_filename.as_deref().unwrap_or("document.pdf"),
                doc.original_bytes
            ),
            10.0,
            false,
            0.0,
        );
        pdf::push_line(
            &mut lines,
            format!("Original file fingerprint (SHA-256): {}", actual),
            9.0,
            false,
            0.0,
        );
        pdf::push_para(
            &mut lines,
            None,
            "The original PDF was stored unchanged, privately, and opens with a link that expires. \
             This page is its signing record.",
            9.0,
        );
        pdf::push_blank(&mut lines, 12.0);
    }
    pdf::push_line(&mut lines, "SIGNING RECORD".to_string(), 15.0, true, 0.0);
    pdf::push_blank(&mut lines, 6.0);
    pdf::push_line(
        &mut lines,
        format!("Document: {}", doc.title),
        10.0,
        false,
        0.0,
    );
    pdf::push_line(
        &mut lines,
        format!("Signed for: {}", business_name(db, doc.tenant_id).await),
        10.0,
        false,
        0.0,
    );
    pdf::push_line(
        &mut lines,
        format!("Signer: {}", signer_name),
        10.0,
        false,
        0.0,
    );
    pdf::push_line(
        &mut lines,
        format!("Signer email: {}", doc.signer_email),
        10.0,
        false,
        0.0,
    );
    pdf::push_line(
        &mut lines,
        format!("Signed at: {}", fmt_datetime(signed_at)),
        10.0,
        false,
        0.0,
    );
    pdf::push_line(
        &mut lines,
        format!("IP address: {}", ip_clean),
        10.0,
        false,
        0.0,
    );
    pdf::push_line(
        &mut lines,
        format!("Browser: {}", browser_clean),
        9.0,
        false,
        0.0,
    );
    pdf::push_line(
        &mut lines,
        format!("Document fingerprint (SHA-256): {}", actual),
        9.0,
        false,
        0.0,
    );
    pdf::push_line(
        &mut lines,
        format!(
            "Drawn signature: {}",
            if strokes.is_some() {
                "yes (below)"
            } else {
                "no — typed name only"
            }
        ),
        10.0,
        false,
        0.0,
    );
    pdf::push_blank(&mut lines, 8.0);
    pdf::push_line(
        &mut lines,
        "Consent — box ticked:".to_string(),
        10.0,
        true,
        0.0,
    );
    pdf::push_para(&mut lines, None, CONSENT_TEXT, 9.0);
    if TESTING_ONLY {
        pdf::push_line(&mut lines, TESTING_NOTICE.to_string(), 9.0, true, 0.0);
    }
    if strokes.is_some() {
        pdf::push_blank(&mut lines, 6.0);
        pdf::push_line(
            &mut lines,
            "Signature (drawn):".to_string(),
            10.0,
            false,
            0.0,
        );
        for _ in 0..7 {
            pdf::push_blank(&mut lines, 8.0);
        }
    }
    let signed_pdf = pdf::render_lines(&lines, strokes.as_deref());
    let signed_sha = sha256_hex(&signed_pdf);

    // CLAIM THE SIGNATURE: the unique once-only index decides the race. No record inserted = it was
    // already signed, and nothing new is stored or sent.
    let claimed = insert_record(
        db,
        &doc,
        "signed",
        RecordFields {
            signer_name: Some(signer_name.clone()),
            signer_email: Some(doc.signer_email.clone()),
            signed_at: Some(signed_at),
            ip: Some(ip_clean.clone()),
            browser: Some(browser_clean.clone()),
            document_sha256: Some(actual.clone()),
            signed_pdf_sha256: Some(signed_sha.clone()),
            consent_checked: true,
            consent_text: Some(CONSENT_TEXT.to_string()),
            testing_only: TESTING_ONLY,
            drawn: strokes.is_some(),
            detail: json!({ "source": doc.source, "quote_id": doc.quote_id }),
        },
    )
    .await
    .map_err(AppError::Database)?;
    if !claimed {
        let fresh = get_document(db, doc.tenant_id, doc.id).await?;
        return Ok(SignOutcome::AlreadySigned(fresh));
    }

    let signed_key = format!("esign/{}/signed.pdf", doc.id);
    r2.put(&signed_key, &signed_pdf, "application/pdf")
        .await
        .map_err(|e| {
            AppError::ServiceUnavailable(format!("Could not store the signed PDF: {e}"))
        })?;
    let updated: Option<EsignRow> = sqlx::query_as(
        "UPDATE esign_documents
            SET status = 'signed', signed_at = $3, signed_r2_key = $4, signed_sha256 = $5,
                signed_bytes = $6, updated_at = now()
          WHERE id = $1 AND tenant_id = $2
          RETURNING *",
    )
    .bind(doc.id)
    .bind(doc.tenant_id)
    .bind(signed_at)
    .bind(&signed_key)
    .bind(&signed_sha)
    .bind(signed_pdf.len() as i64)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let row = updated.unwrap_or_else(|| doc.clone());

    // A quote that required a signature is ACCEPTED here — the same deal move and one event.
    if row.source == "quote" {
        if let Some(qid) = row.quote_id {
            if let Ok(q) = crate::quotes::service::get_quote(db, row.tenant_id, qid).await {
                if let Err(e) = crate::quotes::service::accept_signed_by_code(
                    state,
                    &q.public_code,
                    Some(&signer_name),
                )
                .await
                {
                    tracing::warn!(document = %row.id, quote = %qid, error = %e,
                        "the signed quote could not be accepted automatically");
                }
            }
        }
    }

    // A COPY TO BOTH SIDES — the signer and the copy-to address — each with an expiring link.
    let link = r2.presign("GET", &signed_key, EMAIL_LINK_TTL_SECS);
    let record_text = format!(
        "Signed at: {}\nSigner: {}\nSigner email: {}\nIP address: {}\nBrowser: {}\nDocument fingerprint (SHA-256): {}\nSigned copy fingerprint (SHA-256): {}\nConsent box ticked: yes\nConsent wording: {}",
        fmt_datetime(signed_at),
        signer_name,
        doc.signer_email,
        ip_clean,
        browser_clean,
        actual,
        signed_sha,
        CONSENT_TEXT
    );
    let notice = if TESTING_ONLY {
        format!("\n\n{}", TESTING_NOTICE)
    } else {
        String::new()
    };
    let signer_body = format!(
        "Hello {},\n\nThank you — {} is signed. Your copy is linked below.\n\nDocument: {}\n\n{}\n\nDownload the finished PDF (the link expires in 7 days):\n{}\n\nA copy was also sent to the sender's side.{}",
        signer_name,
        row.title,
        row.title,
        record_text,
        link,
        notice
    );
    queue_mail(
        db,
        row.tenant_id,
        &row.signer_email,
        &format!("Your signed copy: {}", row.title),
        &signer_body,
    )
    .await;
    if let Some(cc) = row
        .copy_to_email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !cc.eq_ignore_ascii_case(&row.signer_email) {
            let sender_body = format!(
                "{} — {}\n\n{}\n\nDownload the finished PDF (the link expires in 7 days):\n{}\n\n{}",
                row.title,
                "signed",
                record_text,
                link,
                notice
            );
            queue_mail(
                db,
                row.tenant_id,
                cc,
                &format!("Signed: {}", row.title),
                &sender_body,
            )
            .await;
        }
    }

    fire_trigger(db, row.tenant_id, row.contact_id, "EsignSigned").await;
    timeline(
        db,
        row.tenant_id,
        row.contact_id,
        &format!("Signed — {}", row.title),
        "esign_signed",
        json!({
            "document_id": row.id,
            "signer_name": signer_name,
            "signer_email": row.signer_email,
            "fingerprint": actual,
            "signed_sha256": signed_sha,
        }),
    )
    .await;
    Ok(SignOutcome::Signed(row))
}

/// The signer declines: one record, the document marked declined, the decline reason kept.
pub async fn decline_by_code(
    state: &crate::AppState,
    code: &str,
    reason: Option<&str>,
    ip: &str,
    browser: &str,
) -> Result<EsignRow, AppError> {
    let db = &state.db;
    let doc = find_by_code(db, code)
        .await?
        .ok_or_else(|| AppError::NotFound("This signing link is not active.".into()))?;
    match doc.status.as_str() {
        "declined" => return Ok(doc),
        "signed" => {
            return Err(AppError::Conflict(
                "This document is already signed.".into(),
            ))
        }
        "draft" | "void" => {
            return Err(AppError::NotFound(
                "This signing link is not active.".into(),
            ))
        }
        _ => {}
    }
    let reason_clean = clean_opt(reason, "Reason", 1000)?;
    let row: Option<EsignRow> = sqlx::query_as(
        "UPDATE esign_documents SET status = 'declined', declined_at = now(),
                declined_reason = $3, updated_at = now()
          WHERE id = $1 AND tenant_id = $2 AND status = 'sent'
          RETURNING *",
    )
    .bind(doc.id)
    .bind(doc.tenant_id)
    .bind(&reason_clean)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let row = match row {
        Some(r) => r,
        None => return get_document(db, doc.tenant_id, doc.id).await,
    };
    let _ = insert_record(
        db,
        &row,
        "declined",
        RecordFields {
            signer_name: row.signer_name.clone(),
            signer_email: Some(row.signer_email.clone()),
            signed_at: Some(Utc::now()),
            ip: Some(ip.chars().take(80).collect()),
            browser: Some(browser.chars().take(400).collect()),
            document_sha256: row.fingerprint.clone(),
            detail: json!({ "reason": reason_clean }),
            ..Default::default()
        },
    )
    .await;
    fire_trigger(db, row.tenant_id, row.contact_id, "EsignDeclined").await;
    timeline(
        db,
        row.tenant_id,
        row.contact_id,
        &format!("Declined signature — {}", row.title),
        "esign_declined",
        json!({ "document_id": row.id, "reason": reason_clean }),
    )
    .await;
    Ok(row)
}

/// Console edit. A draft can change; a sent or signed document is LOCKED.
pub async fn update_document(
    state: &crate::AppState,
    tenant: Uuid,
    id: Uuid,
    input: UploadInput,
) -> Result<EsignRow, AppError> {
    let doc = get_document(&state.db, tenant, id).await?;
    if doc.status != "draft" {
        return Err(AppError::Conflict(
            "This document is locked once it is sent. Any change needs a new signature request."
                .into(),
        ));
    }
    let title = match clean_opt(input.title.as_deref(), "Title", 200)? {
        Some(t) => t,
        None => doc.title.clone(),
    };
    let signer_name = match input.signer_name.as_deref() {
        Some(_) => clean_opt(input.signer_name.as_deref(), "Signer name", 160)?,
        None => doc.signer_name.clone(),
    };
    let signer_email = match input
        .signer_email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(e) => clean_email(e, "The signer's email")?,
        None => doc.signer_email.clone(),
    };
    let copy_to_email = match input.copy_to_email.as_deref() {
        Some(s) if s.trim().is_empty() => None,
        Some(s) => Some(clean_email(s, "The copy-to email")?),
        None => doc.copy_to_email.clone(),
    };
    let message = match input.message.as_deref() {
        Some(_) => clean_opt(input.message.as_deref(), "Message", 2000)?,
        None => doc.message.clone(),
    };
    let due_days = match input.due_days {
        Some(d) => clean_due_days(Some(d))?,
        None => doc.due_days,
    };
    if let Some(cid) = input.contact_id {
        contact_belongs(&state.db, tenant, cid).await?;
    }
    let contact_id = input.contact_id.or(doc.contact_id);
    let row: EsignRow = sqlx::query_as(
        "UPDATE esign_documents
            SET title = $3, contact_id = $4, signer_name = $5, signer_email = $6,
                copy_to_email = $7, message = $8, due_days = $9, updated_at = now()
          WHERE id = $1 AND tenant_id = $2 AND status = 'draft'
          RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .bind(&title)
    .bind(contact_id)
    .bind(&signer_name)
    .bind(&signer_email)
    .bind(&copy_to_email)
    .bind(&message)
    .bind(due_days)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| {
        AppError::Conflict(
            "This document was sent while you were editing it, so the edit was not saved.".into(),
        )
    })?;
    Ok(row)
}

/// Withdraw a request. A SIGNED document cannot be voided — its record is finished history.
pub async fn void_document(
    state: &crate::AppState,
    tenant: Uuid,
    id: Uuid,
) -> Result<EsignRow, AppError> {
    let doc = get_document(&state.db, tenant, id).await?;
    match doc.status.as_str() {
        "void" => return Ok(doc),
        "signed" => {
            return Err(AppError::Conflict(
                "This document is already signed and cannot be withdrawn. Its signing record \
                 stays."
                    .into(),
            ))
        }
        _ => {}
    }
    let row: Option<EsignRow> = sqlx::query_as(
        "UPDATE esign_documents SET status = 'void', voided_at = now(), updated_at = now()
          WHERE id = $1 AND tenant_id = $2 AND status IN ('draft','sent','declined')
          RETURNING *",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await
    .map_err(AppError::Database)?;
    let row = match row {
        Some(r) => r,
        None => return get_document(&state.db, tenant, id).await,
    };
    if doc.status == "sent" {
        let _ = insert_record(
            &state.db,
            &row,
            "void",
            RecordFields {
                signer_email: Some(row.signer_email.clone()),
                document_sha256: row.fingerprint.clone(),
                ..Default::default()
            },
        )
        .await;
    }
    Ok(row)
}

/// Delete a DRAFT. A sent, signed or declined document cannot be deleted.
pub async fn delete_document(
    state: &crate::AppState,
    tenant: Uuid,
    id: Uuid,
) -> Result<(), AppError> {
    let doc = get_document(&state.db, tenant, id).await?;
    if doc.status != "draft" {
        return Err(AppError::Conflict(
            "Only a draft can be deleted. A sent or signed document stays with its signing record."
                .into(),
        ));
    }
    sqlx::query(
        "DELETE FROM esign_documents WHERE id = $1 AND tenant_id = $2 AND status = 'draft'",
    )
    .bind(id)
    .bind(tenant)
    .execute(&state.db)
    .await
    .map_err(AppError::Database)?;
    if let Some(r2) = state.r2.as_ref() {
        let _ = r2.delete(&doc.original_r2_key).await;
    }
    Ok(())
}

/// Re-read the stored bytes and check them against the locked fingerprint (and the signed copy
/// against its own). This is the instrument the "changing one character" test drives.
pub async fn verify_stored(
    state: &crate::AppState,
    tenant: Uuid,
    id: Uuid,
) -> Result<Value, AppError> {
    let doc = get_document(&state.db, tenant, id).await?;
    let r2 = r2_of(state)?;
    let original_bytes = r2
        .get(&doc.original_r2_key)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("Could not read the stored PDF: {e}")))?;
    let actual = sha256_hex(&original_bytes);
    let expected = doc
        .fingerprint
        .clone()
        .unwrap_or_else(|| doc.original_sha256.clone());
    let original_ok = actual == expected;
    let mut signed_ok: Option<bool> = None;
    let mut signed_actual: Option<String> = None;
    if let Some(key) = doc.signed_r2_key.as_deref() {
        let bytes = r2.get(key).await.map_err(|e| {
            AppError::ServiceUnavailable(format!("Could not read the signed PDF: {e}"))
        })?;
        let a = sha256_hex(&bytes);
        signed_actual = Some(a.clone());
        signed_ok = Some(Some(a) == doc.signed_sha256);
    }
    let records = records_of(&state.db, tenant, id).await?;
    let signed_record_fp = records
        .iter()
        .find(|r| r.kind == "signed")
        .and_then(|r| r.document_sha256.clone());
    let record_ok = match signed_record_fp.as_deref() {
        Some(fp) => fp == expected,
        None => doc.status != "signed",
    };
    let ok = original_ok && signed_ok.unwrap_or(true) && record_ok;
    Ok(json!({
        "ok": ok,
        "status": doc.status,
        "expected_fingerprint": expected,
        "actual_fingerprint": actual,
        "original_matches": original_ok,
        "signed_copy_expected": doc.signed_sha256,
        "signed_copy_actual": signed_actual,
        "signed_copy_matches": signed_ok,
        "signing_record_matches": record_ok,
        "verified_at": Utc::now(),
    }))
}

/// Compare a SUPPLIED copy of the file against the locked fingerprint: one changed character
/// changes the hash and the check says it does not match.
pub async fn verify_bytes(
    state: &crate::AppState,
    tenant: Uuid,
    id: Uuid,
    file_base64: &str,
) -> Result<Value, AppError> {
    let doc = get_document(&state.db, tenant, id).await?;
    let cleaned = match file_base64.split_once("base64,") {
        Some((head, rest)) if head.starts_with("data:") => rest,
        _ => file_base64,
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned.trim())
        .map_err(|_| AppError::Validation("The file could not be read as base64.".into()))?;
    if bytes.is_empty() {
        return Err(AppError::Validation("No file was sent to check.".into()));
    }
    let actual = sha256_hex(&bytes);
    let locked = doc
        .fingerprint
        .clone()
        .unwrap_or_else(|| doc.original_sha256.clone());
    // A supplied copy may be the locked ORIGINAL file or the finished SIGNED copy — each has its
    // own recorded fingerprint. Anything else (one character changed) matches neither.
    let matches_original = !locked.is_empty() && actual == locked;
    let matches_signed = doc
        .signed_sha256
        .as_deref()
        .map(|s| !s.is_empty() && s == actual)
        .unwrap_or(false);
    Ok(json!({
        "match": matches_original || matches_signed,
        "matched": if matches_original { "original" } else if matches_signed { "signed_copy" } else { "none" },
        "expected_fingerprint": locked,
        "expected_signed_fingerprint": doc.signed_sha256,
        "actual_fingerprint": actual,
        "bytes_checked": bytes.len(),
    }))
}

/// An expiring download link (pre-signed GET). `ttl_secs` is capped at 7 days.
pub fn download_link(
    state: &crate::AppState,
    doc: &EsignRow,
    ttl_secs: u64,
) -> Result<Value, AppError> {
    let r2 = r2_of(state)?;
    let (key, kind) = match doc.signed_r2_key.as_deref() {
        Some(k) if doc.status == "signed" => (k, "signed"),
        _ => (doc.original_r2_key.as_str(), "original"),
    };
    let ttl = ttl_secs.clamp(30, EMAIL_LINK_TTL_SECS);
    Ok(json!({
        "url": r2.presign("GET", key, ttl),
        "expires_in_seconds": ttl,
        "expires_at": Utc::now() + Duration::seconds(ttl as i64),
        "file": kind,
    }))
}

/// The "not signed after the chosen number of days" scan (worker, every minute). One record and
/// one trigger per document — the unique index makes a repeated pass a no-op.
pub async fn scan_not_signed(db: &PgPool) -> usize {
    #[derive(sqlx::FromRow)]
    struct Due {
        id: Uuid,
        tenant_id: Uuid,
        contact_id: Option<Uuid>,
        title: String,
        due_days: i32,
    }
    let due: Vec<Due> = match sqlx::query_as(
        "SELECT id, tenant_id, contact_id, title, due_days
           FROM esign_documents
          WHERE status = 'sent' AND sent_at IS NOT NULL
            AND sent_at + make_interval(days => due_days) <= now()
          ORDER BY sent_at ASC LIMIT 200",
    )
    .fetch_all(db)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "esign not-signed scan could not read documents");
            return 0;
        }
    };
    let mut fired = 0usize;
    for d in due {
        let already: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM esign_records WHERE document_id = $1 AND kind = 'not_signed' LIMIT 1",
        )
        .bind(d.id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
        if already.is_some() {
            continue;
        }
        let doc = match get_document_any(db, d.id).await {
            Some(r) => r,
            None => continue,
        };
        match insert_record(
            db,
            &doc,
            "not_signed",
            RecordFields {
                signer_email: Some(doc.signer_email.clone()),
                document_sha256: doc.fingerprint.clone(),
                detail: json!({ "days": d.due_days }),
                ..Default::default()
            },
        )
        .await
        {
            Ok(true) => {
                fired += 1;
                fire_trigger(db, d.tenant_id, d.contact_id, "EsignNotSigned").await;
                timeline(
                    db,
                    d.tenant_id,
                    d.contact_id,
                    &format!("Not signed after {} days — {}", d.due_days, d.title),
                    "esign_not_signed",
                    json!({ "document_id": d.id, "days": d.due_days }),
                )
                .await;
            }
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "esign not-signed record failed"),
        }
    }
    fired
}

async fn get_document_any(db: &PgPool, id: Uuid) -> Option<EsignRow> {
    sqlx::query_as::<_, EsignRow>("SELECT * FROM esign_documents WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
}

/// Worker entry: the not-signed scan.
pub async fn run_scans(db: &PgPool) {
    let _ = scan_not_signed(db).await;
}
