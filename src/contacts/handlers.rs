//! Contact handlers: CRUD + search with tenant isolation.

use axum::{
    extract::{Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Extension,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::models::*;
use crate::audit;
use crate::auth::models::Claims;
use crate::errors::{validate_pagination, ApiResult, AppError};
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct ContactListParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ContactSearchParams {
    pub q: String,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

/// The fleet lead-capture contract's storage form for an email (contract §2): trimmed, lower-cased,
/// shape-checked. A value the contract would REFUSE is kept trimmed as typed rather than dropped —
/// this console door predates the contract and carries customer data, so the fix here is that every
/// door stores one form, not a new rejection on an existing screen. `None` and `Some("")` pass
/// through untouched, so "clear the field" keeps working.
fn normal_email(value: Option<String>) -> Option<String> {
    value.map(|raw| {
        let trimmed = raw.trim();
        crate::lead_capture::email("Email", trimmed).unwrap_or_else(|_| trimmed.to_string())
    })
}

/// The contract's storage form for a phone number: `+digits` when the person typed a leading `+`,
/// the digits otherwise, formatting removed. An invalid value is kept trimmed as typed (see
/// [`normal_email`]); an empty one stays empty so the UPDATE's "clear it" arm still works.
fn normal_phone(value: Option<String>) -> Option<String> {
    value.map(|raw| {
        let trimmed = raw.trim();
        match crate::lead_capture::phone("Phone", trimmed) {
            Ok(Some(clean)) => clean,
            _ => trimmed.to_string(),
        }
    })
}

/// EACH CONTACT'S TAGS, IN ONE QUERY FOR THE WHOLE PAGE (David 2026-12-31).
///
/// The phone draws a chip per tag and can remove one, so it needs the tag AND the ASSIGNMENT id
/// (DELETE /api/tags/assign/:id deletes an assignment, not a tag). Fetching that per contact would
/// be a request per person on a list of a thousand; this is one query per page, grouped in memory.
async fn attach_tags(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    contacts: Vec<Contact>,
) -> Result<Vec<serde_json::Value>, AppError> {
    let ids: Vec<Uuid> = contacts.iter().map(|c| c.id).collect();
    let mut by_contact: std::collections::HashMap<Uuid, Vec<serde_json::Value>> =
        std::collections::HashMap::new();
    if !ids.is_empty() {
        let rows: Vec<(Uuid, Uuid, Uuid, String, Option<String>)> = sqlx::query_as(
            "SELECT ta.entity_id, ta.id, t.id, t.name, t.color
               FROM tag_assignments ta
               JOIN tags t ON t.id = ta.tag_id
              WHERE ta.tenant_id = $1 AND ta.entity_type = 'contact' AND ta.entity_id = ANY($2)
              ORDER BY t.name",
        )
        .bind(tenant_id)
        .bind(&ids)
        .fetch_all(db)
        .await
        .map_err(AppError::Database)?;
        for (contact_id, assignment_id, tag_id, name, color) in rows {
            by_contact.entry(contact_id).or_default().push(json!({
                "assignment_id": assignment_id,
                "tag_id": tag_id,
                "name": name,
                "color": color,
            }));
        }
    }
    Ok(contacts
        .into_iter()
        .map(|c| {
            let tags = by_contact.remove(&c.id).unwrap_or_default();
            let mut v = serde_json::to_value(&c).unwrap_or_else(|_| json!({}));
            if let Some(obj) = v.as_object_mut() {
                obj.insert("tags".to_string(), json!(tags));
            }
            v
        })
        .collect())
}

/// GET /api/contacts — List contacts with pagination (tenant-scoped).
pub async fn list(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(params): Query<ContactListParams>,
) -> ApiResult<impl IntoResponse> {
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let (page, per_page) = validate_pagination(params.page, params.per_page);
    let offset = (page - 1) * per_page;

    let contacts = sqlx::query_as::<_, Contact>(
        r#"SELECT * FROM contacts
           WHERE tenant_id = $1 AND is_active = true
           ORDER BY created_at DESC
           LIMIT $2 OFFSET $3"#,
    )
    .bind(account_id)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;

    // The total the same filter sees, so a caller can page through ALL of its contacts.
    // Without it the console could only render one page: it fetched `/contacts` with no page
    // argument and worked from `contacts.length`, so a workspace with more than one page of
    // contacts had no way to reach the rest (they were simply invisible).
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM contacts WHERE tenant_id = $1 AND is_active = true",
    )
    .bind(account_id)
    .fetch_one(&state.db)
    .await?;

    let contacts = attach_tags(&state.db, account_id, contacts).await?;

    Ok(Json(
        json!({ "contacts": contacts, "page": page, "per_page": per_page, "total": total }),
    ))
}

/// GET /api/contacts/search?q=... — Full-text search on contacts.
pub async fn search(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(params): Query<ContactSearchParams>,
) -> ApiResult<impl IntoResponse> {
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    if params.q.is_empty() {
        return Err(AppError::Validation(
            "Search query 'q' is required".to_string(),
        ));
    }

    let (page, per_page) = validate_pagination(params.page, params.per_page);
    let offset = (page - 1) * per_page;
    let pattern = format!("%{}%", params.q);

    let contacts = sqlx::query_as::<_, Contact>(
        r#"SELECT * FROM contacts
           WHERE tenant_id = $1 AND is_active = true
           AND (first_name ILIKE $2 OR last_name ILIKE $2 OR email ILIKE $2 OR phone ILIKE $2)
           ORDER BY created_at DESC
           LIMIT $3 OFFSET $4"#,
    )
    .bind(account_id)
    .bind(&pattern)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;

    // Same filter, same total: the console's search box now asks the SERVER, so it must know
    // how many hits exist beyond the page it is rendering.
    let total: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM contacts
           WHERE tenant_id = $1 AND is_active = true
           AND (first_name ILIKE $2 OR last_name ILIKE $2 OR email ILIKE $2 OR phone ILIKE $2)"#,
    )
    .bind(account_id)
    .bind(&pattern)
    .fetch_one(&state.db)
    .await?;

    // THE SEARCH PAGE CARRIES THE SAME TAGS AS THE LIST (the phone's search box draws the chips too,
    // and a person who appears in both must look the same in both).
    let contacts = attach_tags(&state.db, account_id, contacts).await?;

    Ok(Json(
        json!({ "contacts": contacts, "query": params.q, "page": page, "per_page": per_page, "total": total }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct CreateContactQuery {
    /// `?merge=true` opts an ADD into the old merge-by-email behaviour: when the address already
    /// belongs to a contact in this workspace, update that contact instead of creating a second
    /// row. Without it, the create door answers 409 with the existing contact and the console asks
    /// the person which they meant.
    ///
    /// Before this, the merge ran for EVERY caller, so pasting a new name against an address that
    /// already existed silently RENAMED the existing contact (their first and last name are
    /// COALESCE'd from the request) while the form said "Contact created" (measured 2026-12-07 on
    /// a real inbound lead: POST /api/contacts with an existing address rewrote that lead's name and
    /// answered 200). Merge is still right for a deliberate "update them", so it stays — as a choice.
    #[serde(default)]
    pub merge: bool,
}

/// POST /api/contacts — Create a new contact (dedup by email).
pub async fn create(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(create_query): Query<CreateContactQuery>,
    Json(mut req): Json<CreateContactRequest>,
) -> ApiResult<impl IntoResponse> {
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // FREE-TEXT HYGIENE BEFORE THE WRITE (`security::free_text`). A contact pasted out of a
    // spreadsheet or an email carried a NUL byte into the INSERT, and Postgres answered it as
    // `500 {"code":500,"error":true,"message":"Database error"}` with nothing saved and no field
    // named. The same byte is stripped from every other text column on the row.
    req.first_name = crate::security::free_text::single_line(&req.first_name, "First name", 100)?;
    req.last_name = crate::security::free_text::single_line(&req.last_name, "Last name", 100)?;
    for field in [
        &mut req.email,
        &mut req.phone,
        &mut req.title,
        &mut req.company,
        &mut req.gender,
        &mut req.address_line1,
        &mut req.address_line2,
        &mut req.city,
        &mut req.state,
        &mut req.postal_code,
        &mut req.country,
        &mut req.notes,
    ] {
        if let Some(value) = field.as_mut() {
            *value = crate::security::free_text::strip_nul(value);
        }
    }

    if req.first_name.is_empty() || req.last_name.is_empty() {
        return Err(AppError::Validation(
            "First name and last name are required".to_string(),
        ));
    }

    // THE CONTRACT'S STORAGE FORM, ON THE DOOR CUSTOMERS ACTUALLY TYPE INTO (measured live
    // 2026-12-08): this path stored `Probe.Probe-lc@Example.INVALID` and `+1 (813) 555-0197`
    // verbatim, while the CSV import stored `probe.probe-lc@example.invalid` and `+18135550197`.
    // Same person, two spellings — and because the duplicate check is an EMAIL comparison, retyping
    // that person in lower case created a SECOND contact (two rows, one person). Normalise here,
    // through the same pure functions every other capture door uses, so one person has one stored
    // form whichever door they came through. This is the contract's own rule (§2), not a new one.
    req.email = normal_email(req.email.take());
    req.phone = normal_phone(req.phone.take());
    req.first_name = crate::lead_capture::normalize_text(&req.first_name);
    req.last_name = crate::lead_capture::normalize_text(&req.last_name);
    req.title = req
        .title
        .take()
        .map(|v| crate::lead_capture::normalize_text(&v));
    req.company = req
        .company
        .take()
        .map(|v| crate::lead_capture::normalize_text(&v));

    // t_47698f73: `company_id` may only name a company of the caller's own tenant. Before this,
    // any client could POST a random uuid and have it stored forever: no FK, no validation, no
    // reader. The FK in migration 087 now makes a dangling value unstorable, and this makes the
    // answer a 404 naming the field rather than a 500 from the constraint — and covers the case
    // the FK cannot see, a real company that belongs to somebody else's tenant.
    if let Some(company_id) = req.company_id {
        match super::company_name_of_tenant(&state.db, company_id, account_id).await? {
            // A CONTACT THAT NAMES A COMPANY CARRIES ITS NAME (measured live 2026-12-08). The
            // free-text `company` is the employer every surface renders (decision t_fbb30c16) and
            // this door used to leave it empty whenever the caller named only the link — so the
            // person appeared in the company's own pane while their line in the Contacts tab
            // showed an em dash. Fill the display half from the same tenant-scoped row this gate
            // just proved; an employer the caller typed still wins.
            Some(name) => {
                if req
                    .company
                    .as_deref()
                    .map(|c| c.trim().is_empty())
                    .unwrap_or(true)
                {
                    req.company = Some(name);
                }
            }
            None => {
                return Err(AppError::NotFound(format!(
                    "Company {} not found for this tenant",
                    company_id
                )))
            }
        }
    }

    // A CONTACT THAT NAMES A COMPANY IS THAT COMPANY'S CONTACT (measured live 2026-12-08: eleven
    // contacts named an employer in free text while the companies table held nothing, so the
    // Companies screen was empty and no deal could link to an organisation the CRM already knew).
    // When the caller types a company name and names no company id, the name IS the link: get-or-
    // create it (tenant-scoped, case-insensitive) and store the id. An explicit id still wins.
    if req.company_id.is_none() {
        if let Some(name) = req.company.as_deref() {
            req.company_id = crate::companies::ensure_named(&state.db, account_id, name).await?;
        }
    }

    // If email is provided, check for existing contact with same email for this tenant
    if let Some(ref email) = req.email {
        if !email.is_empty() {
            let existing = crate::account_match::engine::find_contact_by_email_exact(
                &state.db, account_id, email,
            )
            .await?;

            if let Some(existing_contact) = existing {
                // A CHOICE, NOT A SURPRISE. Unless the caller asked to merge, an ADD against an
                // address the workspace already holds must not rewrite that contact: the request's
                // first/last name win the COALESCE below, so the old name would be gone and the
                // console would still toast "Contact created". Answer 409 with enough of the
                // existing row for the form to offer the two things a person actually means —
                // "open that contact" or "yes, update them" (`?merge=true`).
                if !create_query.merge {
                    return Ok((
                        StatusCode::CONFLICT,
                        Json(json!({
                            "code": 409,
                            "error": true,
                            "message": format!(
                                "That email already belongs to a contact in this account: {} {}",
                                existing_contact.first_name,
                                existing_contact.last_name
                            ),
                            "existing": {
                                "id": existing_contact.id,
                                "first_name": existing_contact.first_name,
                                "last_name": existing_contact.last_name,
                                "email": existing_contact.email,
                            },
                        })),
                    ));
                }

                // Merge: UPDATE existing with any NEW non-null fields from the request
                let merged = sqlx::query_as::<_, Contact>(
                    r#"UPDATE contacts SET
                        phone = COALESCE($1, phone),
                        first_name = COALESCE($2, first_name),
                        last_name = COALESCE($3, last_name),
                        title = COALESCE($4, title),
                        company_id = COALESCE($5, company_id),
                        gender = COALESCE($6, gender),
                        address_line1 = COALESCE($7, address_line1),
                        address_line2 = COALESCE($8, address_line2),
                        city = COALESCE($9, city),
                        state = COALESCE($10, state),
                        postal_code = COALESCE($11, postal_code),
                        country = COALESCE($12, country),
                        notes = COALESCE($13, notes),
                        metadata = COALESCE($14, metadata),
                        company = CASE WHEN $15 IS NULL THEN company ELSE NULLIF(btrim($15), '') END,
                        updated_at = NOW()
                       WHERE id = $16 AND tenant_id = $17
                       RETURNING *"#,
                )
                .bind(&req.phone)
                .bind(&req.first_name)
                .bind(&req.last_name)
                .bind(&req.title)
                .bind(req.company_id)
                .bind(&req.gender)
                .bind(&req.address_line1)
                .bind(&req.address_line2)
                .bind(&req.city)
                .bind(&req.state)
                .bind(&req.postal_code)
                .bind(&req.country)
                .bind(&req.notes)
                .bind(&req.metadata)
                .bind(&req.company)
                .bind(existing_contact.id)
                .bind(account_id)
                .fetch_one(&state.db)
                .await?;

                return Ok((StatusCode::OK, Json(json!(merged))));
            }
        }
    }

    // No existing contact found — INSERT as normal.
    //
    // WARM-ELIGIBILITY (kanban t_651d821d, G4): a contact typed in by the workspace's own operator
    // (`Manual` — the default when no source is named) is NOT a contact from another system and is
    // never blocked. Any other named source says the person arrived from that channel, so the
    // consent layer answers before the row exists (shadow: log only). The audit row below carries
    // the source either way.
    let source_label = crate::contacts::source::label(req.source.as_deref().unwrap_or("Manual"))
        .unwrap_or("Other");
    let operator_typed = source_label == "Manual";
    let mut warm_verdict = "skipped-operator-typed";
    if !operator_typed {
        let door = format!("contacts-api:{source_label}");
        if let Some(sentence) = crate::consent_layer::warm_gate(
            &state.db,
            account_id,
            req.email.as_deref(),
            req.phone.as_deref(),
            &door,
        )
        .await
        {
            return Err(AppError::ForbiddenReason(sentence));
        }
        warm_verdict = "eligible-or-logged";
    }
    //
    // Usage ceiling (`limit_max_contacts`, the admin-assignable limit feature of the `limits`
    // module). The guard sits HERE, on the arm that ADDS a row, and nowhere else: the merge/update
    // arm above is deliberately not gated, or a workspace already at its ceiling could not edit a
    // contact it owns (kanban t_f49e4299; the wedge this caused on FunnelSwift is t_8ccc8e6a). The
    // number checked is the same `COUNT(*)` `GET /api/auth/me/usage` reports.
    let contact_usage = crate::features::count_contacts(&state.db, account_id).await;
    crate::features::enforce_usage_limit(
        &state.db,
        account_id,
        "limit_max_contacts",
        "Contact",
        "contacts",
        contact_usage,
    )
    .await?;

    // `company` is the free-text employer the product displays (decision on t_fbb30c16); blank
    // values for company/email/phone are stored as NULL, not '', so "absent" has one
    // representation — idx_contacts_tenant_email is UNIQUE WHERE email IS NOT NULL, so a second
    // ''-email contact in one tenant would otherwise be a 500.
    let contact = sqlx::query_as::<_, Contact>(
        r#"INSERT INTO contacts (id, tenant_id, email, phone, first_name, last_name, title,
            company_id, gender, address_line1, address_line2, city, state, postal_code, country,
            notes, metadata, company)
           VALUES ($1, $2, NULLIF(btrim($3), ''), NULLIF(btrim($4), ''), $5, $6, $7, $8, $9, $10,
                   $11, $12, $13, $14, $15, $16, $17, NULLIF(btrim($18), ''))
           RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(account_id)
    .bind(&req.email)
    .bind(&req.phone)
    .bind(&req.first_name)
    .bind(&req.last_name)
    .bind(&req.title)
    .bind(req.company_id)
    .bind(&req.gender)
    .bind(&req.address_line1)
    .bind(&req.address_line2)
    .bind(&req.city)
    .bind(&req.state)
    .bind(&req.postal_code)
    .bind(&req.country)
    .bind(&req.notes)
    .bind(&req.metadata)
    .bind(&req.company)
    .fetch_one(&state.db)
    .await?;

    // The console/API contact door is the canonical creation path (kanban t_990c386e): a
    // `contact.created` rule ("instant new-lead follow-up", "welcome") has to see contacts made
    // here, which is where a customer's own people add them.
    crate::automation::scan::contact_created(state.db.clone(), account_id, contact.id);

    // CAPTURE-TIME GROWTH BEHAVIOURS (kanban t_95b5125d), on the ONE canonical create door: fill the
    // empty company details from the domain (never overwriting a typed value), attach the city tag,
    // and store the campaign/click that produced the lead when the capture carried it.
    crate::growth::capture::after_contact_captured(&state.db, account_id, contact.id).await;

    // WHERE THIS PERSON CAME FROM (kanban t_7da77ddf): one vocabulary, `Source: <Label>` in the
    // column and as a tag. A contact typed in here with no source named is `Manual` — the console is
    // a capture door too, and "no source" was the hole the owner asked to close.
    //
    // It is a LEAD capture, not merely an attribution (kanban t_63ea8a37): the card also carries
    // `Prospect` unless it is already a customer, which is what puts a hand-added (or agent-pushed)
    // lead on the rule-driven `All Prospects` list without anybody dragging it there. Before this,
    // the console/MCP door stamped the source and left the card off the prospect list — so the list
    // only ever showed leads that had arrived through another app.
    crate::contacts::source::record_lead_capture(
        &state.db,
        account_id,
        contact.id,
        req.source.as_deref().unwrap_or("Manual"),
    )
    .await?;

    // THE AUDIT ROW carries the source and whether the warm-eligibility gate was asked (kanban
    // t_651d821d, G4): a contact the workspace's own operator typed is flagged `Manual` here and
    // is never blocked; a contact from a named outside channel is flagged with its gate answer.
    audit::logger::log_event(
        &state.db,
        account_id,
        Uuid::parse_str(&claims.sub).ok(),
        "contact.created",
        "contact",
        Some(contact.id),
        Some(json!({
            "source": source_label,
            "origin": if operator_typed { "operator" } else { "outside-source" },
            "warm_eligibility": warm_verdict,
        })),
        None,
    )
    .await;

    Ok((StatusCode::CREATED, Json(json!(contact))))
}

/// GET /api/contacts/{id} — Get a single contact.
pub async fn get(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let contact =
        sqlx::query_as::<_, Contact>("SELECT * FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(account_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or(AppError::NotFound(format!("Contact {} not found", id)))?;

    // t_97b46a98: a NULL `is_active` is decoded as `None` (see `Contact::is_active`) so this route
    // answers 200 instead of 500. It is still worth one log line: no HTTP path can store a NULL
    // today (PATCH writes `COALESCE($17, is_active)`), so a NULL here means the column was written
    // by hand — and such a row is invisible to list/search, which both filter `is_active = true`.
    if contact.is_active.is_none() {
        tracing::warn!(
            contact_id = %contact.id,
            tenant_id = %contact.tenant_id,
            "contacts.is_active is NULL in the database (t_97b46a98): reporting is_active = null"
        );
    }

    // THE SAME TAGS THE LIST CARRIES, so a contact opened from the list and one opened from a link
    // agree (and the phone can remove a tag without a second request).
    let with_tags = attach_tags(&state.db, contact.tenant_id, vec![contact]).await?;
    Ok(Json(
        with_tags.into_iter().next().unwrap_or_else(|| json!({})),
    ))
}

/// PATCH /api/contacts/{id} — Update a contact.
pub async fn update(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(mut req): Json<UpdateContactRequest>,
) -> ApiResult<impl IntoResponse> {
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // Same contract §2 storage form as `create` (see the note there): an edit must not be able to
    // put a differently-spelled address on the row, or the duplicate check stops seeing that person.
    req.email = normal_email(req.email.take());
    req.phone = normal_phone(req.phone.take());
    req.first_name = req
        .first_name
        .take()
        .map(|v| crate::lead_capture::normalize_text(&v));
    req.last_name = req
        .last_name
        .take()
        .map(|v| crate::lead_capture::normalize_text(&v));
    req.company = req
        .company
        .take()
        .map(|v| crate::lead_capture::normalize_text(&v));

    // If email is being changed, check that no OTHER contact already has that email for this tenant
    if let Some(ref email) = req.email {
        if !email.is_empty() {
            let existing = sqlx::query_as::<_, Contact>(
                "SELECT * FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) AND id != $3 LIMIT 1",
            )
            .bind(account_id)
            .bind(email)
            .bind(id)
            .fetch_optional(&state.db)
            .await?;

            if existing.is_some() {
                return Err(AppError::Duplicate(
                    "Another contact with this email already exists".to_string(),
                ));
            }
        }
    }

    // t_47698f73: same gate as `create` — a PATCH below binds `company_id` straight into the
    // UPDATE, so without this check a client could re-point an existing contact at a uuid that
    // names nothing. 404 for a company that is not the caller's, rather than a FK 500 or a
    // silently stored dangling reference.
    if let Some(company_id) = req.company_id {
        match super::company_name_of_tenant(&state.db, company_id, account_id).await? {
            // A CONTACT THAT NAMES A COMPANY CARRIES ITS NAME (measured live 2026-12-08). The
            // free-text `company` is the employer every surface renders (decision t_fbb30c16) and
            // this door used to leave it empty whenever the caller named only the link — so the
            // person appeared in the company's own pane while their line in the Contacts tab
            // showed an em dash. Fill the display half from the same tenant-scoped row this gate
            // just proved; an employer the caller typed still wins.
            Some(name) => {
                if req
                    .company
                    .as_deref()
                    .map(|c| c.trim().is_empty())
                    .unwrap_or(true)
                {
                    req.company = Some(name);
                }
            }
            None => {
                return Err(AppError::NotFound(format!(
                    "Company {} not found for this tenant",
                    company_id
                )))
            }
        }
    }

    // Same rule as `create`: an edit that types a company name and names no company id links the
    // contact to that organisation (get-or-create, tenant-scoped, case-insensitive). Measured live
    // 2026-12-08: the employer lived only in free text, so the Companies screen knew nothing.
    if req.company_id.is_none() {
        if let Some(name) = req.company.as_deref() {
            req.company_id = crate::companies::ensure_named(&state.db, account_id, name).await?;
        }
    }

    let existing_id = id;
    // SMS CONSENT NEEDS A NUMBER (TCPA). Recording consent on a row with no phone is a record of
    // nothing; refuse it with a sentence rather than storing a tick that can never be acted on.
    if req.sms_opt_in == Some(true) {
        let has_phone = if let Some(p) = req.phone.as_deref() {
            !p.trim().is_empty()
        } else {
            sqlx::query_scalar::<_, Option<String>>(
                "SELECT phone FROM contacts WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(account_id)
            .fetch_optional(&state.db)
            .await?
            .flatten()
            .map(|p| !p.trim().is_empty())
            .unwrap_or(false)
        };
        if !has_phone {
            return Err(AppError::Validation(
                "A phone number must be on the contact before SMS consent can be recorded.".into(),
            ));
        }
    }
    let consent_source = req.sms_opt_in.is_some().then(|| {
        req.sms_opt_in_source
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "manual".to_string())
    });
    // `company` is the free-text employer the product displays (decision on t_fbb30c16). NULL =
    // not mentioned -> keep the stored value; a blank string = clear it -> NULL, so "no company"
    // has one representation. Same normalisation for email/phone here and in `create`: a stored
    // '' would be a live 500 under idx_contacts_tenant_email (UNIQUE ... WHERE email IS NOT NULL).
    let contact = sqlx::query_as::<_, Contact>(
        r#"UPDATE contacts SET
            email = CASE WHEN $1 IS NULL THEN email ELSE NULLIF(btrim($1), '') END,
            phone = CASE WHEN $2 IS NULL THEN phone ELSE NULLIF(btrim($2), '') END,
            first_name = COALESCE($3, first_name),
            last_name = COALESCE($4, last_name),
            title = COALESCE($5, title),
            company_id = COALESCE($6, company_id),
            gender = COALESCE($7, gender),
            address_line1 = COALESCE($8, address_line1),
            address_line2 = COALESCE($9, address_line2),
            city = COALESCE($10, city),
            state = COALESCE($11, state),
            postal_code = COALESCE($12, postal_code),
            country = COALESCE($13, country),
            notes = COALESCE($14, notes),
            metadata = COALESCE($15, metadata),
            company = CASE WHEN $16 IS NULL THEN company ELSE NULLIF(btrim($16), '') END,
            is_active = COALESCE($17, is_active),
            sms_opt_in = COALESCE($20, sms_opt_in),
            sms_opt_in_at = CASE WHEN $20 IS TRUE THEN COALESCE(sms_opt_in_at, NOW())
                                 WHEN $20 IS FALSE THEN NULL
                                 ELSE sms_opt_in_at END,
            sms_opt_in_source = CASE WHEN $20 IS TRUE THEN COALESCE($21, sms_opt_in_source, 'manual')
                                     WHEN $20 IS FALSE THEN NULL
                                     ELSE sms_opt_in_source END,
            timezone = CASE WHEN $22 IS NULL THEN timezone ELSE NULLIF(btrim($22), '') END,
            updated_at = NOW()
           WHERE id = $18 AND tenant_id = $19
           RETURNING *"#,
    )
    .bind(&req.email)
    .bind(&req.phone)
    .bind(&req.first_name)
    .bind(&req.last_name)
    .bind(&req.title)
    .bind(req.company_id)
    .bind(&req.gender)
    .bind(&req.address_line1)
    .bind(&req.address_line2)
    .bind(&req.city)
    .bind(&req.state)
    .bind(&req.postal_code)
    .bind(&req.country)
    .bind(&req.notes)
    .bind(&req.metadata)
    .bind(&req.company)
    .bind(req.is_active)
    .bind(id)
    .bind(account_id)
    .bind(req.sms_opt_in)
    .bind(consent_source.as_deref())
    .bind(&req.timezone)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound(format!("Contact {} not found", id)))?;

    // Mirror a consent change to the fleet SMS gateway — the ONE consent record every app reads.
    // The stored phone wins, so a consent tick without a new number still names the right one.
    if let Some(opt_in) = req.sms_opt_in {
        if let Some(phone) = contact.phone.as_deref().filter(|p| !p.trim().is_empty()) {
            crate::lists::welcome::record_consent_with_gateway(
                &state.db,
                account_id,
                phone,
                opt_in,
                consent_source.as_deref().unwrap_or("manual"),
            )
            .await;
            // SENDER-SIDE OPT-OUT PUSH (kanban t_d06431a6): this console/API edit door flips the
            // contact flag without writing an `sms_suppressions` row; the shared consent service
            // must hear the opt-out too. Background, best effort — the flag is already saved.
            if !opt_in {
                crate::consent_layer::mirror_contact_sms_opt_out(
                    &state.db,
                    account_id,
                    contact.id,
                    phone,
                    contact.updated_at,
                );
            }
        }
    }

    // Log audit event
    audit::logger::log_event(
        &state.db,
        account_id,
        Some(Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?),
        "contact.updated",
        "contact",
        Some(existing_id),
        Some(json!({"updated": true})),
        None,
    )
    .await;

    // AN EDIT CAN CHANGE WHO QUALIFIES (kanban t_d88caea0). Every rule vocabulary that names a contact
    // property reads this row — and a behaviour rule matches on the contact's EMAIL, so correcting an
    // address silently drops their opens and clicks from every list. Without this the console showed
    // the new address while the segments still counted the old one until somebody pressed Evaluate.
    crate::lists::evaluator::refresh_dynamic_lists(&state.db, account_id).await;

    Ok(Json(json!(contact)))
}

/// DELETE /api/contacts/{id} — Hard delete contact.
///
/// Deletes the contact AND its polymorphic children in ONE transaction.
///
/// `tag_assignments.entity_id` is polymorphic (`entity_type` + `entity_id`), so a FK to `contacts` is
/// impossible on it — deleting a contact used to leave its tag assignments behind forever, and the tag
/// screens then counted the leftovers as members (kanban t_7a54cc6a: 139 of 157 rows pointed at a
/// deleted contact). `list_members.contact_id` *does* cascade, but it is removed here explicitly so
/// every child that names a contact is retired by the same statement set that retires the contact.
/// A `contacts_before_delete_cleanup` trigger (migration 224) does the same for any path that deletes a
/// contact without going through this handler; the explicit deletes keep the intent visible here.
pub async fn delete(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    headers: axum::http::HeaderMap,
) -> ApiResult<impl IntoResponse> {
    // AN API KEY CANNOT DELETE A RECORD (David 2026-12-31) — a signed-in person can, a key cannot.
    crate::trash::refuse_machine(&headers)?;
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    // THE CLIENT'S DOCUMENTS ARE OBJECTS, NOT ROWS (kanban t_adec685a). Deleting a client must take
    // their portal files out of the bucket, not only off the contact — the erasure standard promises
    // the data is gone. Purged BEFORE the transaction: if the bucket cannot be reached the delete is
    // refused, because "client removed" must not be a claim while their documents still exist.
    if let Some(r2) = state.r2.as_ref() {
        let _ = r2; // the presence of the bucket is what makes the purge possible at all
        match crate::client_portal::purge_contact(&state, account_id, id).await {
            Ok(_) => {}
            Err(e) => {
                return Err(AppError::Internal(format!(
                    "this client's portal documents could not be purged, so the client was not deleted: {e}"
                )))
            }
        }
    } else if let Ok(n) = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM portal_files WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(account_id)
    .bind(id)
    .fetch_one(&state.db)
    .await
    {
        if n > 0 {
            return Err(AppError::Internal(
                "this client has portal documents but file storage is not configured, so they cannot be purged and the client was not deleted".into(),
            ));
        }
    }

    // WHO MAY DELETE (David 2026-12-31): an account admin. A contact carries no owner column, so
    // there is no "the record's owner" to fall back on — admins only, and the refusal says so.
    if !crate::auth::middleware::is_account_admin(&claims.role) {
        return Err(AppError::ForbiddenReason(
            "Only an account admin can delete a contact.".to_string(),
        ));
    }

    // INTO THE TRASH FIRST: the contact, every child row the delete would cascade away, and the
    // deals that point at it (their link is SET NULL, so the snapshot is what puts them back).
    if let Some(snapshot) =
        crate::trash::service::snapshot_contact(&state.db, account_id, id).await?
    {
        let label = crate::trash::service::contact_label(&snapshot["row"]);
        crate::trash::service::record(
            &state.db,
            account_id,
            "contact",
            id,
            &label,
            &snapshot,
            Some(user_id),
            &crate::trash::service::name_of(&state.db, user_id).await,
        )
        .await?;
    }

    // NOTHING QUEUED MAY REACH A DELETED PERSON (David 2026-12-31): every outbox job that names
    // this contact by id is retired here, with the same statement set that retires the contact.
    let _ = sqlx::query(
        "UPDATE delivery_job SET status = 'cancelled', updated_at = NOW()
          WHERE tenant_id = $1 AND status IN ('pending', 'in_flight')
            AND payload::text LIKE '%' || $2 || '%'",
    )
    .bind(account_id)
    .bind(id.to_string())
    .execute(&state.db)
    .await;

    let mut tx = state.db.begin().await?;

    // WHICH contact went, read BEFORE the row does: once the row is gone there is nothing left to
    // name it in the trail, and "a contact was deleted" is worth much less than which one.
    let gone: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT first_name, last_name, email FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;

    // The contact's assignments and list memberships go in the same transaction as the contact, so a
    // half-finished delete can never mint an orphan assignment (the class this card exists for).
    sqlx::query(
        "DELETE FROM tag_assignments WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = $2",
    )
    .bind(account_id)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    // RECOMPUTE THE STORED AUDIENCE SIZE IN THE SAME TRANSACTION (CEO, 2026-11-27). `lists.member_count`
    // is a stored column, so removing a member without refreshing it leaves a list claiming an audience
    // it no longer has - an audience outliving its members. The fix belongs at the WRITE path, not the
    // read: a live count on read would hide the same defect in every other stored aggregate.
    let touched_lists: Vec<(uuid::Uuid,)> = sqlx::query_as(
        "SELECT DISTINCT list_id FROM list_members WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(account_id)
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM list_members WHERE tenant_id = $1 AND contact_id = $2")
        .bind(account_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for (list_id,) in touched_lists {
        sqlx::query(
            "UPDATE lists SET member_count = (SELECT count(*) FROM list_members m
                                                JOIN contacts c ON c.id = m.contact_id
                                                              AND c.tenant_id = m.tenant_id
                                               WHERE m.list_id = $1) WHERE id = $1",
        )
        .bind(list_id)
        .execute(&mut *tx)
        .await?;
    }

    // A QUEUED CADENCE STEP NAMES ITS CONTACT POLYMORPHICALLY, so no FK retires it (measured
    // 2026-12-11): the default cadence's "no reply in 3 days" row survived the delete and would have
    // fired for a person who no longer exists. Cancelled here, in the same transaction, for the same
    // reason the tag assignments and list members above are — every child that names a contact is
    // retired by the statement set that retires the contact. Migration 291 puts the same statement in
    // the before-delete trigger so a path that bypasses this handler cannot leave one behind either.
    sqlx::query(
        "UPDATE delayed_actions SET cancelled = true, updated_at = NOW()
          WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = $2
            AND executed = false AND cancelled = false",
    )
    .bind(account_id)
    .bind(id)
    .execute(&mut *tx)
    .await?;

    let result = sqlx::query("DELETE FROM contacts WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(account_id)
        .execute(&mut *tx)
        .await?;

    if result.rows_affected() == 0 {
        // Roll back: without the contact row the child deletes were no-ops for a contact that was never
        // this tenant's, and nothing should be committed for a delete that matched nothing.
        tx.rollback().await?;
        return Err(AppError::NotFound(format!("Contact {} not found", id)));
    }

    tx.commit().await?;

    if let Some((first, last, email)) = gone {
        let name = format!("{first} {last}").trim().to_string();
        audit::logger::log_event(
            &state.db,
            account_id,
            Some(user_id),
            "contact.deleted",
            "contact",
            Some(id),
            Some(json!({"name": name, "email": email})),
            None,
        )
        .await;
    }

    Ok(Json(json!({"message": "Contact deleted successfully"})))
}
