//! Per-workspace default scoring criteria — the spec's event list, seeded ONCE per account.
//!
//! `score_rule_templates` (migration 334) is the ONE default rule book. A workspace's own copy
//! lives in `score_rules` and is theirs: the seed is a starting point, so it runs exactly once
//! (recorded by the `scoring_settings` row) and never re-creates, re-enables or re-prices a rule
//! the operator edited, switched off or deleted.
//!
//! Same shape as [`crate::tracked_links::system_tags`]:
//!   * [`seed_for_tenant_tx`] runs INSIDE the signup transaction, so a brand-new account arrives
//!     with its criteria;
//!   * [`ensure_all`] is the worker sweep for every other door that mints a tenant and the backfill
//!     for accounts created before the templates existed.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// Claim the one-time seed for this workspace and write its default criteria.
/// Returns how many `score_rules` rows were INSERTED (0 when the workspace was already seeded).
pub async fn seed_for_tenant_tx(
    conn: &mut PgConnection,
    tenant_id: Uuid,
) -> Result<usize, sqlx::Error> {
    let claimed: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO scoring_settings (tenant_id) VALUES ($1) \
         ON CONFLICT (tenant_id) DO NOTHING RETURNING tenant_id",
    )
    .bind(tenant_id)
    .fetch_optional(&mut *conn)
    .await?;
    if claimed.is_none() {
        return Ok(0);
    }

    let n = sqlx::query(
        "INSERT INTO score_rules (id, tenant_id, name, event_type, points, direction, is_active, description, is_default) \
         SELECT gen_random_uuid(), $1, tpl.name, tpl.event_type, tpl.points, tpl.direction, true, \
                'Default rule — change the points or switch it off in Lead Scoring', true \
           FROM score_rule_templates tpl \
          WHERE NOT EXISTS ( \
              SELECT 1 FROM score_rules r WHERE r.tenant_id = $1 AND r.event_type = tpl.event_type) \
          ORDER BY tpl.sort_order",
    )
    .bind(tenant_id)
    .execute(&mut *conn)
    .await?
    .rows_affected() as usize;
    Ok(n)
}

/// Seed one workspace in its own short transaction (the pool shape).
pub async fn ensure_for_tenant(db: &PgPool, tenant_id: Uuid) -> Result<usize, sqlx::Error> {
    let mut tx = db.begin().await?;
    let n = seed_for_tenant_tx(&mut tx, tenant_id).await?;
    tx.commit().await?;
    Ok(n)
}

/// Worker sweep: seed every active workspace with NO `scoring_settings` row yet.
/// Returns how many TENANTS were seeded.
pub async fn ensure_all(db: &PgPool) -> Result<usize, sqlx::Error> {
    let missing: Vec<Uuid> = sqlx::query_scalar(
        "SELECT t.id FROM tenants t \
          WHERE t.is_active \
            AND NOT EXISTS (SELECT 1 FROM scoring_settings s WHERE s.tenant_id = t.id) \
          ORDER BY t.created_at LIMIT 500",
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
                    "the default scoring criteria could not be seeded for this workspace");
            }
        }
    }
    Ok(seeded)
}
