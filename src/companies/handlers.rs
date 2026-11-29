use axum::{
    extract::{Extension, Json, Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;

use super::models::*;
use crate::audit;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

pub async fn list(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    // `contact_count` is not a column of `companies`: it is computed here (and in the three
    // It counts the contacts the console SHOWS: the Contacts tab, the dashboard tiles and
    // Analytics all filter `is_active = true`, so counting deactivated rows here put a
    // number on the Companies tab that the contact list never showed (measured
    // 2026-11-29: 2 counted, 1 listed). Same rule as the tag counts (t_7a54cc6a).
    // sibling queries below) because the tenant shell's Companies tab renders it (t_87036de2).
    let companies = sqlx::query_as::<_, Company>(
        "SELECT c.*, (SELECT COUNT(*) FROM contacts ct \
         WHERE ct.company_id = c.id AND ct.tenant_id = c.tenant_id AND ct.is_active = true) AS contact_count \
         FROM companies c WHERE c.tenant_id = $1 AND c.is_active = true ORDER BY c.name",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "companies": companies })))
}

pub async fn create(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(mut req): Json<CreateCompanyRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    // FREE-TEXT HYGIENE BEFORE THE WRITE (`security::free_text`). Measured live 2026-11-26 on the
    // running binary: `POST /api/companies {"name":"Co\u0000one"}` answered
    // `500 {"code":500,"error":true,"message":"Database error"}` because the NUL byte reached the
    // INSERT (Postgres cannot store one in a text column). Every optional text field below had the
    // same hole, so the whole row is cleaned, not just the name.
    req.name = crate::security::free_text::single_line(&req.name, "Company name", 255)?;
    for field in [
        &mut req.domain,
        &mut req.industry,
        &mut req.size,
        &mut req.phone,
        &mut req.email,
        &mut req.address_line1,
        &mut req.address_line2,
        &mut req.city,
        &mut req.state,
        &mut req.postal_code,
        &mut req.country,
        &mut req.website,
        &mut req.notes,
        &mut req.description,
    ] {
        if let Some(value) = field.as_mut() {
            *value = crate::security::free_text::strip_nul(value);
        }
    }
    let company = sqlx::query_as::<_, Company>(
        r#"INSERT INTO companies AS co (id, tenant_id, name, domain, industry, size, phone, email,
            address_line1, address_line2, city, state, postal_code, country, website, notes,
            description, metadata)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16,
                   $17, $18)
           RETURNING co.*, (SELECT COUNT(*) FROM contacts ct
             WHERE ct.company_id = co.id AND ct.tenant_id = co.tenant_id AND ct.is_active = true) AS contact_count"#,
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(&req.name)
    .bind(&req.domain)
    .bind(&req.industry)
    .bind(&req.size)
    .bind(&req.phone)
    .bind(&req.email)
    .bind(&req.address_line1)
    .bind(&req.address_line2)
    .bind(&req.city)
    .bind(&req.state)
    .bind(&req.postal_code)
    .bind(&req.country)
    .bind(&req.website)
    .bind(&req.notes)
    .bind(&req.description)
    .bind(&req.metadata)
    .fetch_one(&state.db)
    .await?;
    Ok((StatusCode::CREATED, Json(json!(company))))
}

pub async fn get(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let company = sqlx::query_as::<_, Company>(
        "SELECT c.*, (SELECT COUNT(*) FROM contacts ct \
         WHERE ct.company_id = c.id AND ct.tenant_id = c.tenant_id AND ct.is_active = true) AS contact_count \
         FROM companies c WHERE c.id = $1 AND c.tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound(format!("Company {} not found", id)))?;
    Ok(Json(json!(company)))
}

pub async fn update(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(mut req): Json<UpdateCompanyRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    // Same free-text hygiene as `create` (see `security::free_text`): an edit pasted out of a
    // spreadsheet put a NUL into the UPDATE and answered 500 with nothing saved.
    if let Some(raw) = req.name.as_deref() {
        req.name = Some(crate::security::free_text::single_line(
            raw,
            "Company name",
            255,
        )?);
    }
    for field in [
        &mut req.domain,
        &mut req.industry,
        &mut req.size,
        &mut req.phone,
        &mut req.email,
        &mut req.address_line1,
        &mut req.address_line2,
        &mut req.city,
        &mut req.state,
        &mut req.postal_code,
        &mut req.country,
        &mut req.website,
        &mut req.notes,
        &mut req.description,
    ] {
        if let Some(value) = field.as_mut() {
            *value = crate::security::free_text::strip_nul(value);
        }
    }
    let company = sqlx::query_as::<_, Company>(
        r#"UPDATE companies AS co SET name = COALESCE($1, name), domain = COALESCE($2, domain),
            industry = COALESCE($3, industry), size = COALESCE($4, size),
            phone = COALESCE($5, phone), address_line1 = COALESCE($6, address_line1),
            address_line2 = COALESCE($7, address_line2), city = COALESCE($8, city),
            state = COALESCE($9, state), postal_code = COALESCE($10, postal_code),
            country = COALESCE($11, country), website = COALESCE($12, website),
            notes = COALESCE($13, notes), metadata = COALESCE($14, metadata),
            is_active = COALESCE($15, is_active), email = COALESCE($16, email),
            description = COALESCE($17, description), updated_at = NOW()
           WHERE id = $18 AND tenant_id = $19
           RETURNING co.*, (SELECT COUNT(*) FROM contacts ct
             WHERE ct.company_id = co.id AND ct.tenant_id = co.tenant_id AND ct.is_active = true) AS contact_count"#,
    )
    .bind(&req.name)
    .bind(&req.domain)
    .bind(&req.industry)
    .bind(&req.size)
    .bind(&req.phone)
    .bind(&req.address_line1)
    .bind(&req.address_line2)
    .bind(&req.city)
    .bind(&req.state)
    .bind(&req.postal_code)
    .bind(&req.country)
    .bind(&req.website)
    .bind(&req.notes)
    .bind(&req.metadata)
    .bind(req.is_active)
    .bind(&req.email)
    .bind(&req.description)
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound(format!("Company {} not found", id)))?;

    // Log audit event
    audit::logger::log_event(
        &state.db,
        tenant_id,
        Some(Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?),
        "company.updated",
        "company",
        Some(id),
        Some(json!({"updated": true})),
        None,
    )
    .await;

    Ok(Json(json!(company)))
}

pub async fn delete(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
    // The name, read before the row goes (see contacts::delete).
    let gone: Option<String> =
        sqlx::query_scalar("SELECT name FROM companies WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await?;
    let r = sqlx::query("DELETE FROM companies WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_id)
        .execute(&state.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Company {} not found", id)));
    }
    if let Some(name) = gone {
        audit::logger::log_event(
            &state.db,
            tenant_id,
            Some(user_id),
            "company.deleted",
            "company",
            Some(id),
            Some(json!({"name": name})),
            None,
        )
        .await;
    }
    Ok(Json(json!({"message": "Company deleted successfully"})))
}
