//! A contact that names a company IS that company's contact.
//!
//! MEASURED LIVE 2026-12-08: eleven contacts carried an employer in the free-text
//! `contacts.company` column while `companies` held no rows at all and `company_id` was
//! never set on any row, so the Companies screen said "No companies yet" for a workspace
//! whose people all name an employer, and a deal could not be linked to an organisation
//! that the CRM already knew about.
//!
//! The deals door already resolves a company from a typed name (`deals::writer`); the
//! contact doors did not, so the two halves of the product disagreed. This is the one
//! tenant-scoped get-or-create every contact door uses: case-insensitive on the name, so
//! "Acme Ltd" typed twice in two spellings is one organisation, never two.

use uuid::Uuid;

use crate::errors::AppError;

/// Resolve a company by name for one tenant, creating it when it does not exist yet.
/// Returns `None` for a blank name so callers can assign the result unconditionally.
pub async fn ensure_named(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    name: &str,
) -> Result<Option<Uuid>, AppError> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if let Some(id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM companies \
         WHERE tenant_id = $1 AND lower(name) = lower($2) AND is_active = true \
         ORDER BY created_at LIMIT 1",
    )
    .bind(tenant_id)
    .bind(name)
    .fetch_optional(db)
    .await?
    {
        return Ok(Some(id));
    }
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO companies (id, tenant_id, name, created_at, updated_at) \
         VALUES ($1,$2,$3,NOW(),NOW())",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(name)
    .execute(db)
    .await?;
    Ok(Some(id))
}
