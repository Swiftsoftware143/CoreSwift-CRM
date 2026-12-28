//! Per-tenant link-type catalogue + the system tags it names, seeded from the GLOBAL template.
//!
//! `link_categories` (migrations 321 + 322) is now only the TEMPLATE: the one source of default
//! link types and their default click/completion tag names. Every workspace reads and edits its
//! OWN copy in `tenant_link_categories` (migration 332), so switching a type on/off, renaming a
//! default tag, or adding a custom type in one workspace can never change another workspace's
//! catalogue. The concrete tag names the template carries (`clicked-survey`, `takes-surveys`, ...)
//! are minted per tenant as `tags.is_system = true` rows — visible defaults, not a second
//! hard-coded list in Rust.
//!
//! This module is the same shape as [`crate::tags::temperature`]:
//!   * [`seed_for_tenant_tx`] runs INSIDE the signup transaction, so a brand-new account arrives
//!     with its own catalogue and system tags;
//!   * [`ensure_all`] is the worker sweep for every other door that mints a tenant;
//!   * neither ever overwrites a tenant's existing `tenant_link_categories` row — it may already be
//!     edited — and the tag upsert only ever turns `is_system` ON, never off.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// Seed one workspace's link-type catalogue and system tags, inside the caller's transaction.
///
/// Returns how many `tenant_link_categories` rows were INSERTED (0 when the workspace already had
/// every template row). Additive on purpose: an existing tenant row is left untouched by
/// `ON CONFLICT ... DO NOTHING`, and an existing tag is only ever promoted to `is_system = true`,
/// never renamed or recoloured.
pub async fn seed_for_tenant_tx(
    conn: &mut PgConnection,
    tenant_id: Uuid,
) -> Result<usize, sqlx::Error> {
    let categories_inserted = sqlx::query(
        "INSERT INTO tenant_link_categories
             (id, tenant_id, slug, label, click_tag_name, completion_tag_name,
              completion_after_clicks, is_enabled, is_system, sort_order)
         SELECT gen_random_uuid(), $1, lc.slug, lc.label, lc.click_tag_name, lc.completion_tag_name,
                lc.completion_after_clicks, lc.is_enabled, true, lc.sort_order
           FROM link_categories lc
         ON CONFLICT (tenant_id, slug) DO NOTHING",
    )
    .bind(tenant_id)
    .execute(&mut *conn)
    .await?
    .rows_affected() as usize;

    // The concrete tag names the template currently names (click + completion), skipping the
    // preference pattern placeholder and anything blank. Upsert as a system tag: an existing tag
    // under that name keeps its id (so its assignments follow) and is simply marked system.
    sqlx::query(
        "WITH template_tag_names AS (
             SELECT DISTINCT click_tag_name AS name FROM link_categories
              WHERE click_tag_name IS NOT NULL AND btrim(click_tag_name) <> ''
                AND click_tag_name NOT LIKE '%[%'
             UNION
             SELECT DISTINCT completion_tag_name AS name FROM link_categories
              WHERE completion_tag_name IS NOT NULL AND btrim(completion_tag_name) <> ''
                AND completion_tag_name NOT LIKE '%[%'
         )
         INSERT INTO tags (id, tenant_id, name, is_system)
         SELECT gen_random_uuid(), $1, tt.name, true FROM template_tag_names tt
         ON CONFLICT (tenant_id, name) DO UPDATE SET is_system = true",
    )
    .bind(tenant_id)
    .execute(&mut *conn)
    .await?;

    Ok(categories_inserted)
}

/// Seed one workspace's catalogue and system tags in its own short transaction (the pool shape).
pub async fn ensure_for_tenant(db: &PgPool, tenant_id: Uuid) -> Result<usize, sqlx::Error> {
    let mut tx = db.begin().await?;
    let n = seed_for_tenant_tx(&mut tx, tenant_id).await?;
    tx.commit().await?;
    Ok(n)
}

/// Worker sweep: seed every active workspace that has NO `tenant_link_categories` rows at all.
///
/// Reads before it writes, so a tick that overlaps another writer (or a workspace mid-edit of its
/// first row) creates nothing twice. Returns how many TENANTS were seeded, not how many rows.
pub async fn ensure_all(db: &PgPool) -> Result<usize, sqlx::Error> {
    let missing: Vec<Uuid> = sqlx::query_scalar(
        "SELECT t.id
           FROM tenants t
          WHERE t.is_active
            AND NOT EXISTS (
                SELECT 1 FROM tenant_link_categories x WHERE x.tenant_id = t.id
            )
          ORDER BY t.created_at
          LIMIT 500",
    )
    .fetch_all(db)
    .await?;

    let mut seeded = 0usize;
    for id in missing {
        let mut tx = db.begin().await?;
        match seed_for_tenant_tx(&mut tx, id).await {
            Ok(_) => {
                tx.commit().await?;
                seeded += 1;
            }
            Err(e) => {
                let _ = tx.rollback().await;
                tracing::warn!(tenant = %id, error = %e,
                    "the link-type catalogue could not be seeded for this workspace");
            }
        }
    }
    Ok(seeded)
}
