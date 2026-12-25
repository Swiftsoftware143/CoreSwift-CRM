//! Agency handlers — the SwiftImpact Solutions client roster (kanban t_000d7e38).
//!
//! Two doors, one tenant check:
//!   * the AGENCY account (tenants.is_agency = true) manages its own clients at /api/agency/clients;
//!   * a CLIENT's analytics-only login (`users.role = client_analytics`) reads its OWN numbers
//!     at /api/agency/client/analytics — the auth middleware refuses every other path for that
//!     role, and this handler refuses any role that is not `client_analytics`.
//!
//! Mapping a client onto CoreSwift records is FIND-OR-CREATE, never a blind insert:
//!   company: tenant + lower(name) OR domain (website host) -> reuse/update, insert only when absent
//!   contact: the unique (tenant_id, email) row first, else the stored contact_id, else
//!            name + company (+ phone when typed) -> reuse/update, insert only when absent
//! so saving the same client twice leaves exactly ONE companies row and ONE contacts row.
//!
//! `access_email` is stored on the agency row ONLY: it is the address the client's analytics
//! login is minted at. It never overwrites the contact person's email and never mints a second
//! contact.

use axum::{
    extract::{Extension, Json, Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// The app's role for a client's analytics-only login (migration 318).
pub const CLIENT_ANALYTICS_ROLE: &str = "client_analytics";

/// What a `client_analytics` credential is told when it reaches past its dashboard.
pub const CLIENT_ANALYTICS_ONLY_SENTENCE: &str =
    "This sign-in is the read-only analytics dashboard for your business. It can open that dashboard and sign out, and nothing else in the workspace.";

const AGENCY_ONLY_SENTENCE: &str =
    "The Agency tab lives inside the SwiftImpact Solutions account only.";

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// The ONE authorisation for the Agency door: the signed-in workspace must carry
/// `tenants.is_agency = true` (SwiftImpact Solutions). An impersonation session acts FOR the
/// customer (`aid` = that workspace), so it passes here — and only for that workspace. A
/// SwiftSoftware platform admin reading its OWN workspace is refused, and there is no
/// platform-admin route that lists these clients.
pub async fn require_agency(s: &AppState, tenant: Uuid) -> Result<(), AppError> {
    let flag: Option<bool> = sqlx::query_scalar("SELECT is_agency FROM tenants WHERE id = $1")
        .bind(tenant)
        .fetch_optional(&s.db)
        .await?;
    if flag == Some(true) {
        Ok(())
    } else {
        Err(AppError::ForbiddenReason(AGENCY_ONLY_SENTENCE.into()))
    }
}

#[derive(Debug, sqlx::FromRow)]
struct AgencyClient {
    id: Uuid,
    business: String,
    website: Option<String>,
    domain: Option<String>,
    contact_name: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    access_email: Option<String>,
    company_id: Option<Uuid>,
    contact_id: Option<Uuid>,
    access_user_id: Option<Uuid>,
    status: String,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

fn client_json(c: &AgencyClient) -> serde_json::Value {
    json!({
        "id": c.id,
        "business": c.business,
        "website": c.website,
        "domain": c.domain,
        "contact": c.contact_name,
        "phone": c.phone,
        "email": c.email,
        "access_email": c.access_email,
        "company_id": c.company_id,
        "contact_id": c.contact_id,
        "has_access_login": c.access_user_id.is_some(),
        "status": c.status,
        "created_at": c.created_at,
        "updated_at": c.updated_at,
    })
}

#[derive(Debug, Deserialize)]
pub struct ClientRequest {
    pub business: String,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default, alias = "contact_name")]
    pub contact: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub access_email: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct AccessRequest {
    #[serde(default)]
    pub access_email: Option<String>,
}

struct Clean {
    business: String,
    website: Option<String>,
    domain: Option<String>,
    contact: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    access_email: Option<String>,
    status: String,
}

fn clean_email(raw: Option<&str>, label: &str) -> Result<Option<String>, AppError> {
    let Some(v) = crate::security::free_text::optional_line(raw, label, 254)? else {
        return Ok(None);
    };
    match crate::security::email_addr::normalize(&v) {
        Ok(addr) => Ok(Some(addr)),
        Err(msg) => {
            let detail = msg
                .split_once(':')
                .map(|(_, r)| r.trim())
                .unwrap_or(msg.as_str());
            Err(AppError::Validation(format!("{label}: {detail}")))
        }
    }
}

/// The STORE form of a website plus the host it resolves to: the host is what a company is
/// matched on (companies.domain), so typing `acme.com` and `https://www.acme.com/` find the same
/// company row.
fn normalize_website(raw: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(raw) = raw else {
        return (None, None);
    };
    let t = raw.trim();
    if t.is_empty() {
        return (None, None);
    }
    let rest = t.split_once("://").map(|(_, r)| r).unwrap_or(t);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches('.')
        .to_lowercase();
    let ok_host = !host.is_empty()
        && host.contains('.')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    if !ok_host {
        return (Some(t.to_string()), None);
    }
    let domain = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let website = if t.contains("://") {
        t.to_string()
    } else {
        format!("https://{t}")
    };
    (Some(website), Some(domain))
}

fn clean_input(req: &ClientRequest) -> Result<Clean, AppError> {
    use crate::security::free_text::{optional_line, single_line};
    let business = single_line(&req.business, "business", 255)?;
    let website_raw = optional_line(req.website.as_deref(), "website", 500)?;
    let (website, domain) = normalize_website(website_raw.as_deref());
    let contact = optional_line(req.contact.as_deref(), "contact", 200)?;
    let phone = optional_line(req.phone.as_deref(), "phone", 50)?;
    let email = clean_email(req.email.as_deref(), "email")?;
    let access_email = clean_email(req.access_email.as_deref(), "access email")?;
    let status = match req.status.as_deref().map(str::trim) {
        None | Some("") => "active".to_string(),
        Some(v) if matches!(v, "active" | "paused" | "archived") => v.to_string(),
        Some(_) => {
            return Err(AppError::Validation(
                "status: must be active, paused or archived".into(),
            ))
        }
    };
    Ok(Clean {
        business,
        website,
        domain,
        contact,
        phone,
        email,
        access_email,
        status,
    })
}

/// "Jane Doe" -> ("Jane", "Doe"); a single word fills the first name. Both columns are
/// varchar(100) NOT NULL on `contacts`.
fn split_name(raw: &str) -> (String, String) {
    let clipped = |s: &str| s.chars().take(100).collect::<String>();
    let mut parts = raw.split_whitespace();
    let first = parts.next().unwrap_or("");
    let rest = parts.collect::<Vec<_>>().join(" ");
    (clipped(first), clipped(&rest))
}

/// Find-or-create the companies row a client's business maps to (tenant + lower(name) OR domain).
async fn resolve_company(
    conn: &mut PgConnection,
    tenant: Uuid,
    c: &Clean,
) -> Result<Uuid, sqlx::Error> {
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM companies
          WHERE tenant_id = $1
            AND ( lower(name) = lower($2)
                  OR ($3::text IS NOT NULL AND lower(COALESCE(domain, '')) = $3::text) )
          ORDER BY (lower(name) = lower($2)) DESC, created_at ASC
          LIMIT 1",
    )
    .bind(tenant)
    .bind(&c.business)
    .bind(c.domain.as_deref())
    .fetch_optional(&mut *conn)
    .await?;

    if let Some(id) = existing {
        sqlx::query(
            "UPDATE companies
                SET name = $2,
                    website = COALESCE($3, website),
                    domain = COALESCE($4, domain),
                    phone = COALESCE($5, phone),
                    email = COALESCE($6, email),
                    updated_at = NOW()
              WHERE id = $1 AND tenant_id = $7",
        )
        .bind(id)
        .bind(&c.business)
        .bind(c.website.as_deref())
        .bind(c.domain.as_deref())
        .bind(c.phone.as_deref())
        .bind(c.email.as_deref())
        .bind(tenant)
        .execute(&mut *conn)
        .await?;
        return Ok(id);
    }

    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO companies (id, tenant_id, name, website, domain, phone, email)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(tenant)
    .bind(&c.business)
    .bind(c.website.as_deref())
    .bind(c.domain.as_deref())
    .bind(c.phone.as_deref())
    .bind(c.email.as_deref())
    .execute(&mut *conn)
    .await?;
    Ok(id)
}

/// Find-or-create the contacts row a client's contact person maps to. Never twice: the unique
/// `idx_contacts_tenant_email` row is matched first, then the client's stored contact_id, then
/// name + company (+ phone when typed) for a contact with no email.
async fn resolve_contact(
    conn: &mut PgConnection,
    tenant: Uuid,
    c: &Clean,
    company_id: Uuid,
    prefer_contact: Option<Uuid>,
) -> Result<Uuid, sqlx::Error> {
    let display_name = c.contact.clone().unwrap_or_else(|| c.business.clone());
    let (first, last) = split_name(&display_name);

    let mut found: Option<Uuid> = None;
    if let Some(email) = c.email.as_deref() {
        found = sqlx::query_scalar(
            "SELECT id FROM contacts
              WHERE tenant_id = $1 AND lower(email) = lower($2)
              ORDER BY created_at ASC LIMIT 1",
        )
        .bind(tenant)
        .bind(email)
        .fetch_optional(&mut *conn)
        .await?;
    }
    if found.is_none() {
        if let Some(pid) = prefer_contact {
            found = sqlx::query_scalar("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
                .bind(pid)
                .bind(tenant)
                .fetch_optional(&mut *conn)
                .await?;
        }
    }
    if found.is_none() && c.email.is_none() {
        found = sqlx::query_scalar(
            "SELECT id FROM contacts
              WHERE tenant_id = $1 AND company_id = $2
                AND lower(first_name) = lower($3) AND lower(last_name) = lower($4)
                AND ($5::text IS NULL OR phone = $5::text OR phone IS NULL)
              ORDER BY created_at ASC LIMIT 1",
        )
        .bind(tenant)
        .bind(company_id)
        .bind(&first)
        .bind(&last)
        .bind(c.phone.as_deref())
        .fetch_optional(&mut *conn)
        .await?;
    }

    if let Some(id) = found {
        sqlx::query(
            "UPDATE contacts
                SET first_name = $2,
                    last_name = $3,
                    email = COALESCE($4, email),
                    phone = COALESCE($5, phone),
                    company_id = $6,
                    company = $7,
                    updated_at = NOW()
              WHERE id = $1 AND tenant_id = $8",
        )
        .bind(id)
        .bind(&first)
        .bind(&last)
        .bind(c.email.as_deref())
        .bind(c.phone.as_deref())
        .bind(company_id)
        .bind(&c.business)
        .bind(tenant)
        .execute(&mut *conn)
        .await?;
        return Ok(id);
    }

    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO contacts (id, tenant_id, first_name, last_name, email, phone, company_id, company, source)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'agency_client')",
    )
    .bind(id)
    .bind(tenant)
    .bind(&first)
    .bind(&last)
    .bind(c.email.as_deref())
    .bind(c.phone.as_deref())
    .bind(company_id)
    .bind(&c.business)
    .execute(&mut *conn)
    .await?;
    Ok(id)
}

async fn fetch_client(
    conn: &mut PgConnection,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<AgencyClient>, sqlx::Error> {
    // ONE const literal (gate rule 5d: no run-time-built SQL).
    sqlx::query_as::<_, AgencyClient>(
        "SELECT id, business, website, domain, contact_name, phone, email, access_email, company_id, contact_id, access_user_id, status, created_at, updated_at FROM agency_clients WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut *conn)
    .await
}

async fn access_email_taken(
    conn: &mut PgConnection,
    tenant: Uuid,
    access_email: &str,
    except_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let taken: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM agency_clients
          WHERE tenant_id = $1 AND lower(access_email) = lower($2) AND id <> $3
          LIMIT 1",
    )
    .bind(tenant)
    .bind(access_email)
    .bind(except_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(taken.is_some())
}

/// Close a client's analytics login (email changed or client archived): the sign-in stops
/// working immediately (`authenticate_bearer` refuses an inactive/closed row), and the audit
/// trail keeps the row.
async fn close_login(
    conn: &mut PgConnection,
    tenant: Uuid,
    user_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE users
            SET is_active = false,
                closed_at = COALESCE(closed_at, NOW()),
                updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2 AND role = 'client_analytics'",
    )
    .bind(user_id)
    .bind(tenant)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// GET /api/agency/clients — the agency account's own client roster.
pub async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&c)?;
    require_agency(&s, tenant).await?;
    let rows: Vec<AgencyClient> = sqlx::query_as(
        "SELECT id, business, website, domain, contact_name, phone, email, access_email, company_id, contact_id, access_user_id, status, created_at, updated_at FROM agency_clients WHERE tenant_id = $1 AND status <> 'archived' ORDER BY lower(business)",
    )
    .bind(tenant)
    .fetch_all(&s.db)
    .await?;
    let clients: Vec<serde_json::Value> = rows.iter().map(client_json).collect();
    Ok(Json(json!({ "clients": clients })))
}

/// POST /api/agency/clients — save a client: find-or-create its companies + contacts rows.
pub async fn create(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<ClientRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&c)?;
    require_agency(&s, tenant).await?;
    let clean = clean_input(&req)?;
    let id = Uuid::new_v4();

    let mut tx = s.db.begin().await?;
    if let Some(ae) = clean.access_email.as_deref() {
        if access_email_taken(&mut *tx, tenant, ae, id).await? {
            return Err(AppError::Duplicate(
                "Another client in this account already uses that access email.".into(),
            ));
        }
    }
    let company_id = resolve_company(&mut *tx, tenant, &clean).await?;
    let contact_id = resolve_contact(&mut *tx, tenant, &clean, company_id, None).await?;
    let created_by = Uuid::parse_str(&c.sub).ok();
    sqlx::query(
        "INSERT INTO agency_clients
            (id, tenant_id, business, website, domain, contact_name, phone, email,
             access_email, company_id, contact_id, status, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(id)
    .bind(tenant)
    .bind(&clean.business)
    .bind(clean.website.as_deref())
    .bind(clean.domain.as_deref())
    .bind(clean.contact.as_deref())
    .bind(clean.phone.as_deref())
    .bind(clean.email.as_deref())
    .bind(clean.access_email.as_deref())
    .bind(company_id)
    .bind(contact_id)
    .bind(&clean.status)
    .bind(created_by)
    .execute(&mut *tx)
    .await?;
    let row = fetch_client(&mut *tx, tenant, id)
        .await?
        .ok_or_else(|| AppError::NotFound("The client could not be read back.".into()))?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "client": client_json(&row) })),
    ))
}

/// PUT /api/agency/clients/:id — update a client; re-resolves the SAME company + contact rows.
pub async fn update(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<ClientRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&c)?;
    require_agency(&s, tenant).await?;
    let clean = clean_input(&req)?;

    let mut tx = s.db.begin().await?;
    let existing = fetch_client(&mut *tx, tenant, id)
        .await?
        .ok_or_else(|| AppError::NotFound("That client is not in this account.".into()))?;
    if let Some(ae) = clean.access_email.as_deref() {
        if access_email_taken(&mut *tx, tenant, ae, id).await? {
            return Err(AppError::Duplicate(
                "Another client in this account already uses that access email.".into(),
            ));
        }
    }

    let company_id = resolve_company(&mut *tx, tenant, &clean).await?;
    let contact_id =
        resolve_contact(&mut *tx, tenant, &clean, company_id, existing.contact_id).await?;

    // The analytics login is minted AT access_email: if that address changed (or was cleared),
    // close the old login so the previous address can never read this client's numbers.
    let same_access = existing.access_email.as_deref().map(str::to_lowercase)
        == clean.access_email.as_deref().map(str::to_lowercase);
    let mut access_user_id = existing.access_user_id;
    if !same_access {
        if let Some(uid) = existing.access_user_id {
            close_login(&mut *tx, tenant, uid).await?;
        }
        access_user_id = None;
    }

    sqlx::query(
        "UPDATE agency_clients
            SET business = $3,
                website = $4,
                domain = $5,
                contact_name = $6,
                phone = $7,
                email = $8,
                access_email = $9,
                company_id = $10,
                contact_id = $11,
                access_user_id = $12,
                status = $13,
                updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .bind(&clean.business)
    .bind(clean.website.as_deref())
    .bind(clean.domain.as_deref())
    .bind(clean.contact.as_deref())
    .bind(clean.phone.as_deref())
    .bind(clean.email.as_deref())
    .bind(clean.access_email.as_deref())
    .bind(company_id)
    .bind(contact_id)
    .bind(access_user_id)
    .bind(&clean.status)
    .execute(&mut *tx)
    .await?;
    let row = fetch_client(&mut *tx, tenant, id)
        .await?
        .ok_or_else(|| AppError::NotFound("The client could not be read back.".into()))?;
    tx.commit().await?;
    Ok(Json(json!({ "client": client_json(&row) })))
}

/// DELETE /api/agency/clients/:id — archive the client and close its analytics login.
pub async fn archive(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&c)?;
    require_agency(&s, tenant).await?;

    let mut tx = s.db.begin().await?;
    let existing = fetch_client(&mut *tx, tenant, id)
        .await?
        .ok_or_else(|| AppError::NotFound("That client is not in this account.".into()))?;
    if let Some(uid) = existing.access_user_id {
        close_login(&mut *tx, tenant, uid).await?;
    }
    sqlx::query(
        "UPDATE agency_clients
            SET status = 'archived', access_user_id = NULL, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true, "id": id })))
}

/// POST /api/agency/clients/:id/access — mint the client's analytics-only login at access_email.
///
/// Creates a `users` row with role `client_analytics` in the AGENCY's workspace (the tenant is
/// what scopes its analytics read to the agency's own data) and mails the single-use set-password
/// link through the one account_claim door. No password is ever mailed.
pub async fn mint_access(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    body: Option<Json<AccessRequest>>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&c)?;
    require_agency(&s, tenant).await?;

    let existing = {
        let mut conn = s.db.acquire().await?;
        fetch_client(&mut *conn, tenant, id)
            .await?
            .ok_or_else(|| AppError::NotFound("That client is not in this account.".into()))?
    };

    let raw_access = body
        .as_ref()
        .and_then(|b| b.access_email.clone())
        .or_else(|| existing.access_email.clone());
    let Some(access_email) = clean_email(raw_access.as_deref(), "access email")? else {
        return Err(AppError::Validation(
            "access email: is required to create the client's analytics login".into(),
        ));
    };

    let taken = {
        let mut conn = s.db.acquire().await?;
        access_email_taken(&mut *conn, tenant, &access_email, id).await?
    };
    if taken {
        return Err(AppError::Duplicate(
            "Another client in this account already uses that access email.".into(),
        ));
    }

    // ONE EMAIL = ONE ACCOUNT: an address that already holds a login elsewhere cannot be this
    // client's dashboard sign-in.
    let holder: Option<(Uuid, String, Uuid)> = sqlx::query_as(
        "SELECT id, role::text, tenant_id FROM users WHERE lower(email) = lower($1) LIMIT 1",
    )
    .bind(&access_email)
    .fetch_optional(&s.db)
    .await?;
    if let Some((uid, role, holder_tenant)) = holder {
        if !(holder_tenant == tenant && role == CLIENT_ANALYTICS_ROLE) {
            return Err(AppError::Duplicate(
                "That access email already holds a CoreSwift sign-in. Use an address with no \
                 account yet."
                    .into(),
            ));
        }
        // Already this client's dashboard login: re-send its set-password link.
        let mail_sent = crate::auth::account_claim::issue(
            &s.db,
            tenant,
            uid,
            &access_email,
            &existing.business,
        )
        .await;
        let link = if mail_sent {
            None
        } else {
            let token = crate::auth::account_claim::mint_token(&s.db, uid).await?;
            Some(crate::auth::account_claim::claim_link(&token))
        };
        sqlx::query(
            "UPDATE agency_clients
                SET access_email = $2, access_user_id = $3, updated_at = NOW()
              WHERE id = $1 AND tenant_id = $4",
        )
        .bind(id)
        .bind(&access_email)
        .bind(uid)
        .bind(tenant)
        .execute(&s.db)
        .await?;
        return Ok(Json(json!({
            "access_email": access_email,
            "mail_sent": mail_sent,
            "link": link,
            "reused": true,
        })));
    }

    let name = existing
        .contact_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| existing.business.clone());
    let (first, last) = split_name(&name);
    let user_id = Uuid::new_v4();
    let password_hash =
        crate::auth::handlers::hash_password(&crate::auth::account_claim::unknown_password())?;
    let invited_by = Uuid::parse_str(&c.sub).ok();
    sqlx::query(
        "INSERT INTO users (id, tenant_id, email, password_hash, name, role,
                            first_name, last_name, is_active, invited_by, invited_at)
         VALUES ($1, $2, $3, $4, $5, $6::user_role, $7, $8, true, $9, NOW())",
    )
    .bind(user_id)
    .bind(tenant)
    .bind(&access_email)
    .bind(&password_hash)
    .bind(&name)
    .bind(CLIENT_ANALYTICS_ROLE)
    .bind(&first)
    .bind(&last)
    .bind(invited_by)
    .execute(&s.db)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref dbe) = e {
            if matches!(
                dbe.constraint(),
                Some("users_email_key")
                    | Some("idx_users_tenant_email")
                    | Some("idx_users_email_lower")
            ) {
                return AppError::Duplicate(
                    "That access email already holds a CoreSwift sign-in. Use an address with no \
                     account yet."
                        .into(),
                );
            }
        }
        AppError::Database(e)
    })?;

    let mail_sent = crate::auth::account_claim::issue(
        &s.db,
        tenant,
        user_id,
        &access_email,
        &existing.business,
    )
    .await;
    let link = if mail_sent {
        None
    } else {
        // The seat is real either way; mint a fresh single-use link to hand back honestly.
        sqlx::query("UPDATE users SET password_undelivered = true WHERE id = $1")
            .bind(user_id)
            .execute(&s.db)
            .await?;
        let token = crate::auth::account_claim::mint_token(&s.db, user_id).await?;
        Some(crate::auth::account_claim::claim_link(&token))
    };

    sqlx::query(
        "UPDATE agency_clients
            SET access_email = $2, access_user_id = $3, updated_at = NOW()
          WHERE id = $1 AND tenant_id = $4",
    )
    .bind(id)
    .bind(&access_email)
    .bind(user_id)
    .bind(tenant)
    .execute(&s.db)
    .await?;

    Ok(Json(json!({
        "access_email": access_email,
        "mail_sent": mail_sent,
        "link": link,
        "reused": false,
    })))
}

/// GET /api/agency/client/analytics — the client's OWN analytics dashboard (the only data read
/// a `client_analytics` sign-in may make). Scoped to the client's own company inside the agency
/// workspace: contacts at that company and its deals (open / won / lost / won value). Everyone
/// gets it — there is no plan gate or toggle that leaves a client without it.
pub async fn client_analytics(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    if c.role != CLIENT_ANALYTICS_ROLE {
        return Err(AppError::ForbiddenReason(
            CLIENT_ANALYTICS_ONLY_SENTENCE.into(),
        ));
    }
    let tenant = tenant_of(&c)?;
    let user_id = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    let email: Option<String> =
        sqlx::query_scalar("SELECT email FROM users WHERE id = $1 AND tenant_id = $2")
            .bind(user_id)
            .bind(tenant)
            .fetch_optional(&s.db)
            .await?;
    let Some(email) = email else {
        return Err(AppError::Unauthorized);
    };
    let client: Option<AgencyClient> = sqlx::query_as(
        "SELECT id, business, website, domain, contact_name, phone, email, access_email, company_id, contact_id, access_user_id, status, created_at, updated_at FROM agency_clients WHERE tenant_id = $1 AND lower(access_email) = lower($2) AND status <> 'archived' LIMIT 1",
    )
    .bind(tenant)
    .bind(&email)
    .fetch_optional(&s.db)
    .await?;
    let Some(client) = client else {
        return Err(AppError::NotFound(
            "No agency client matches this sign-in.".into(),
        ));
    };

    let contacts: i64 = match client.company_id {
        Some(cid) => {
            sqlx::query_scalar(
                "SELECT COUNT(*)::bigint FROM contacts
                  WHERE tenant_id = $1 AND company_id = $2 AND is_active = true",
            )
            .bind(tenant)
            .bind(cid)
            .fetch_one(&s.db)
            .await?
        }
        None => 0,
    };
    let (total, won, lost, won_value): (i64, i64, i64, f64) = match client.company_id {
        Some(cid) => {
            sqlx::query_as(
                "SELECT COUNT(*)::bigint,
                        COUNT(*) FILTER (WHERE is_won)::bigint,
                        COUNT(*) FILTER (WHERE is_lost)::bigint,
                        COALESCE(SUM(value) FILTER (WHERE is_won), 0)::float8
                   FROM opportunities
                  WHERE tenant_id = $1 AND company_id = $2",
            )
            .bind(tenant)
            .bind(cid)
            .fetch_one(&s.db)
            .await?
        }
        None => (0, 0, 0, 0.0),
    };
    let open = (total - won - lost).max(0);

    Ok(Json(json!({
        "client": {
            "business": client.business,
            "website": client.website,
            "contact": client.contact_name,
            "phone": client.phone,
            "email": client.email,
            "access_email": client.access_email,
        },
        "analytics": {
            "contacts": contacts,
            "deals": {
                "total": total,
                "open": open,
                "won": won,
                "lost": lost,
                "won_value": won_value,
            },
            "since": client.created_at,
        }
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_website_host_becomes_the_company_domain() {
        let (web, dom) = normalize_website(Some("https://www.Acme.com/about?x=1"));
        assert_eq!(web.as_deref(), Some("https://www.Acme.com/about?x=1"));
        assert_eq!(dom.as_deref(), Some("acme.com"));
        let (web2, dom2) = normalize_website(Some("acme.com"));
        assert_eq!(web2.as_deref(), Some("https://acme.com"));
        assert_eq!(dom2.as_deref(), Some("acme.com"));
        assert_eq!(normalize_website(Some("  ")), (None, None));
    }

    #[test]
    fn a_contact_name_splits_into_first_and_last() {
        assert_eq!(split_name("Jane Doe"), ("Jane".into(), "Doe".into()));
        assert_eq!(split_name("Madonna"), ("Madonna".into(), "".into()));
        assert_eq!(
            split_name("Mary Jane Watson"),
            ("Mary".into(), "Jane Watson".into())
        );
    }
}
