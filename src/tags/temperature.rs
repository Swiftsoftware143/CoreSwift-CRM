//! Lead-temperature vocabulary and rule (kanban t_6eb0d9fc, parent t_1ba76eeb).
//!
//! `hot` and `warm` are the DEFAULT tags in every workspace, and WARM IS THE DEFAULT: a contact
//! that is not tagged `hot` counts as warm. There is no `cold` tag — David retired it on
//! 2026-12-20 ("the software is for warm and hot leads; if it's not tagged for hot then it's
//! automatically warm"), and migration 310 deleted the seeded `cold` rows and re-issued the
//! hottest-wins trigger for the two-tag vocabulary. CoreSwift tags are per-tenant (`tags` has no
//! `is_system` flag), so the default is one row set per account:
//!
//!   * migration 308 backfilled every account that already existed;
//!   * [`seed_for_tenant_tx`] runs INSIDE the signup transaction, so a brand-new account arrives
//!     with the two default tags;
//!   * [`ensure_all`] is the worker sweep for every other door that mints a tenant (the same
//!     "property of the DATA, not of nine call sites" shape as `calendar_host::ensure_all`).
//!
//! THE RULE — a record holds ONE temperature tag and Hot beats Warm: a warm tag can never cool a
//! hot contact, and assigning hot drops warm in the same write. The database trigger
//! `tag_assignments_keep_hottest_temperature` (migration 309, re-issued without the retired word
//! by migration 310) is the enforcement every writer inherits; the helpers here let the API doors
//! answer a cooler tag with a sentence instead of a silent no-op, and
//! [`promote_on_first_won_deal`] performs the one-piece write when a contact's first deal reaches
//! the paid/won state.

use crate::errors::AppError;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// The category the two default tags live in — exclusive, one temperature per contact.
pub const CATEGORY_NAME: &str = "Lead Temperature";
/// Colour used when this module has to mint the category.
pub const CATEGORY_COLOR: &str = "#f97316";

/// The default temperature tags (name, colour): Hot and Warm only. Warm is the default for a
/// contact that is not tagged Hot; there is no Cold tag (David, 2026-12-20).
pub const DEFAULT_TAGS: [(&str, &str); 2] = [("hot", "#dc2626"), ("warm", "#f59e0b")];

/// Rank of a temperature tag name: hot (3) > warm (2). `None` = not a temperature tag (the retired
/// word `cold` included).
pub fn rank(name: &str) -> Option<u8> {
    match name.trim().to_ascii_lowercase().as_str() {
        "hot" => Some(3),
        "warm" => Some(2),
        _ => None,
    }
}

/// Is this name one of the two shared temperature tags?
pub fn is_temperature(name: &str) -> bool {
    rank(name).is_some()
}

/// Display label for a temperature name ("hot" -> "Hot"); any other name is returned trimmed.
pub fn label(name: &str) -> String {
    match rank(name) {
        Some(3) => "Hot".to_string(),
        Some(2) => "Warm".to_string(),
        _ => name.trim().to_string(),
    }
}

/// The hotter tag already on a record when `incoming` would COOL it, else `None`.
///
/// This is the pure form of the rule: `existing` are the record's current temperature tag names
/// and `incoming` is the one a caller is trying to apply. `Some(name)` means "do not apply it —
/// this record is already hotter". Applying an equal tag stays allowed (idempotent).
pub fn hotter_present<'a>(existing: &'a [String], incoming: &str) -> Option<&'a str> {
    let incoming_rank = rank(incoming)?;
    existing
        .iter()
        .filter_map(|n| rank(n).map(|r| (n.as_str(), r)))
        .filter(|(_, r)| *r > incoming_rank)
        .max_by_key(|(_, r)| *r)
        .map(|(n, _)| n)
}

/// The temperature tag NAMES currently assigned to one record.
pub async fn assigned_names(
    db: &PgPool,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT t.name
           FROM tag_assignments ta
           JOIN tags t ON t.id = ta.tag_id
          WHERE ta.tenant_id = $1
            AND ta.entity_type = $2
            AND ta.entity_id = $3
            AND lower(btrim(t.name)) IN ('hot', 'warm')",
    )
    .bind(tenant_id)
    .bind(entity_type)
    .bind(entity_id)
    .fetch_all(db)
    .await
}

/// Seed the two default temperature tags for one workspace, inside a caller's transaction.
///
/// Returns how many tags were INSERTED (0 when the workspace already had both). Additive on
/// purpose: an existing tag keeps its id (so its assignments follow) and its owner's colour/name;
/// only a temperature tag that arrived with NO category is attached to the exclusive group.
pub async fn seed_for_tenant_tx(
    conn: &mut PgConnection,
    tenant_id: Uuid,
) -> Result<usize, sqlx::Error> {
    // One exclusive temperature group per account: reuse an existing exclusive group, then the
    // legacy "Temperature" group, and only mint "Lead Temperature" when the account had none.
    let cat: Option<Uuid> = sqlx::query_scalar(
        "SELECT c.id
           FROM tag_categories c
          WHERE c.tenant_id = $1
            AND lower(btrim(c.name)) IN ('lead temperature', 'temperature')
          ORDER BY c.is_exclusive DESC,
                   (lower(btrim(c.name)) = 'lead temperature') DESC,
                   c.created_at
          LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(&mut *conn)
    .await?;

    let cat = match cat {
        Some(id) => {
            sqlx::query(
                "UPDATE tag_categories
                    SET is_exclusive = true
                  WHERE id = $1 AND tenant_id = $2 AND is_exclusive IS NOT TRUE",
            )
            .bind(id)
            .bind(tenant_id)
            .execute(&mut *conn)
            .await?;
            id
        }
        None => {
            let minted: Option<Uuid> = sqlx::query_scalar(
                "INSERT INTO tag_categories (id, tenant_id, name, color, is_exclusive)
                 VALUES ($1, $2, $3, $4, true)
                 ON CONFLICT (tenant_id, name) DO NOTHING
                 RETURNING id",
            )
            .bind(Uuid::new_v4())
            .bind(tenant_id)
            .bind(CATEGORY_NAME)
            .bind(CATEGORY_COLOR)
            .fetch_optional(&mut *conn)
            .await?;
            match minted {
                Some(id) => id,
                None => {
                    sqlx::query_scalar(
                        "SELECT id FROM tag_categories
                      WHERE tenant_id = $1 AND name = $2 LIMIT 1",
                    )
                    .bind(tenant_id)
                    .bind(CATEGORY_NAME)
                    .fetch_one(&mut *conn)
                    .await?
                }
            }
        }
    };

    let mut inserted = 0usize;
    for (name, color) in DEFAULT_TAGS {
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM tags
              WHERE tenant_id = $1 AND lower(btrim(name)) = $2
              ORDER BY created_at
              LIMIT 1",
        )
        .bind(tenant_id)
        .bind(name)
        .fetch_optional(&mut *conn)
        .await?;
        match existing {
            Some(id) => {
                sqlx::query(
                    "UPDATE tags SET category_id = $1
                      WHERE id = $2 AND tenant_id = $3 AND category_id IS NULL",
                )
                .bind(cat)
                .bind(id)
                .bind(tenant_id)
                .execute(&mut *conn)
                .await?;
            }
            None => {
                let r = sqlx::query(
                    "INSERT INTO tags (id, tenant_id, name, color, category_id)
                     VALUES ($1, $2, $3, $4, $5)
                     ON CONFLICT (tenant_id, name) DO NOTHING",
                )
                .bind(Uuid::new_v4())
                .bind(tenant_id)
                .bind(name)
                .bind(color)
                .bind(cat)
                .execute(&mut *conn)
                .await?;
                inserted += r.rows_affected() as usize;
            }
        }
    }
    Ok(inserted)
}

/// Seed the two defaults for one workspace in its own short transaction (the pool shape).
pub async fn seed_for_tenant(db: &PgPool, tenant_id: Uuid) -> Result<usize, sqlx::Error> {
    let mut tx = db.begin().await?;
    let n = seed_for_tenant_tx(&mut tx, tenant_id).await?;
    tx.commit().await?;
    Ok(n)
}

/// Worker sweep: seed the defaults in every active workspace missing either of the two tags.
///
/// Covers every door that mints a tenant without calling the signup hook — a push from a spoke, an
/// operator-created workspace, a restored account — so "every account has the default tags" is a
/// property of the data, not of remembering to call a function.
pub async fn ensure_all(db: &PgPool) -> Result<usize, sqlx::Error> {
    let missing: Vec<Uuid> = sqlx::query_scalar(
        "SELECT t.id
           FROM tenants t
          WHERE t.is_active
            AND (SELECT count(*) FROM tags x
                  WHERE x.tenant_id = t.id
                    AND lower(btrim(x.name)) IN ('hot', 'warm')) < 2
          ORDER BY t.created_at
          LIMIT 500",
    )
    .fetch_all(db)
    .await?;
    let mut seeded = 0usize;
    for id in missing {
        let mut tx = db.begin().await?;
        match seed_for_tenant_tx(&mut tx, id).await {
            Ok(n) => {
                tx.commit().await?;
                seeded += n;
            }
            Err(e) => {
                let _ = tx.rollback().await;
                tracing::warn!(tenant = %id, error = %e,
                    "default temperature tags could not be seeded for this workspace");
            }
        }
    }
    Ok(seeded)
}

/// FIRST PAID DEAL -> HOT (kanban t_6eb0d9fc, step 4 of the card).
///
/// When a contact's FIRST deal reaches the paid/won state (a stage flagged `is_won`, or "Mark won"
/// when the pipeline has no won stage), the contact becomes `hot`: the `hot` tag is applied and
/// `warm` is dropped in the SAME transaction. A later deal on the same contact changes nothing —
/// only the first win promotes.
///
/// Returns `true` when the promotion ran (a first won deal was found), `false` when the contact
/// already had a won deal (or the deal has no contact).
pub async fn promote_on_first_won_deal(
    db: &PgPool,
    tenant_id: Uuid,
    deal_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let contact_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT contact_id FROM opportunities
          WHERE id = $1 AND tenant_id = $2 AND contact_id IS NOT NULL",
    )
    .bind(deal_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let Some(contact_id) = contact_id else {
        return Ok(false);
    };

    let won_deals: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM opportunities
          WHERE tenant_id = $1 AND contact_id = $2 AND is_won",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_one(db)
    .await?;
    if won_deals != 1 {
        return Ok(false);
    }

    let mut tx = db.begin().await?;
    seed_for_tenant_tx(&mut tx, tenant_id).await?;
    let hot_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tags
          WHERE tenant_id = $1 AND lower(btrim(name)) = 'hot'
          ORDER BY created_at
          LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(hot_id) = hot_id else {
        tx.rollback().await?;
        return Ok(false);
    };

    // Capture the cooler assignments so TagRemoved fires for each after the commit.
    let dropped: Vec<Uuid> = sqlx::query_scalar(
        "SELECT ta.tag_id
           FROM tag_assignments ta
           JOIN tags t ON t.id = ta.tag_id
          WHERE ta.tenant_id = $1 AND ta.entity_type = 'contact' AND ta.entity_id = $2
            AND lower(btrim(t.name)) IN ('warm')",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(&mut *tx)
    .await?;

    sqlx::query(
        "DELETE FROM tag_assignments ta
          USING tags t
          WHERE ta.tag_id = t.id
            AND ta.tenant_id = $1 AND ta.entity_type = 'contact' AND ta.entity_id = $2
            AND lower(btrim(t.name)) IN ('warm')",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .execute(&mut *tx)
    .await?;

    let inserted = sqlx::query(
        "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id)
         VALUES ($1, $2, 'contact', $3, $4)
         ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(hot_id)
    .bind(contact_id)
    .bind(tenant_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;

    tx.commit().await?;

    for old in dropped {
        crate::automation::engine::fire_tag_trigger(
            db,
            tenant_id,
            "contact",
            contact_id,
            old,
            "TagRemoved",
        )
        .await;
    }
    if inserted {
        crate::automation::engine::fire_tag_trigger(
            db, tenant_id, "contact", contact_id, hot_id, "TagAdded",
        )
        .await;
    }
    crate::lists::evaluator::refresh_dynamic_lists(db, tenant_id).await;
    Ok(true)
}

/// Refusal sentence for a console / API tag assign that would cool a hotter record.
pub fn cooler_refusal(entity_type: &str, hotter: &str, incoming: &str) -> AppError {
    AppError::Validation(format!(
        "This {} is already tagged \"{}\" — a hotter tag wins, so \"{}\" was not applied. \
         Remove \"{}\" first to change its temperature.",
        entity_type,
        label(hotter),
        label(incoming),
        label(hotter)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn rank_orders_hot_above_warm_and_retires_cold() {
        assert_eq!(rank("hot"), Some(3));
        assert_eq!(rank(" Warm "), Some(2));
        assert_eq!(rank("COLD"), None);
        assert_eq!(rank("lead"), None);
    }

    #[test]
    fn a_warm_tag_never_cools_a_hot_contact() {
        let existing = names(&["hot"]);
        assert!(hotter_present(&existing, "warm").is_some());
        // the retired word is not a temperature tag at all: it cannot cool a hot contact either
        assert!(hotter_present(&existing, "cold").is_none());
    }

    #[test]
    fn a_hotter_tag_is_always_applied() {
        let existing = names(&["warm"]);
        assert!(hotter_present(&existing, "hot").is_none());
        assert!(hotter_present(&[], "warm").is_none());
        assert!(hotter_present(&[], "hot").is_none());
    }

    #[test]
    fn equal_and_non_temperature_tags_are_not_refused() {
        assert!(hotter_present(&names(&["hot"]), "hot").is_none());
        assert!(hotter_present(&names(&["hot"]), "vip").is_none());
    }

    #[test]
    fn legacy_case_spellings_count() {
        let existing = names(&["Hot"]);
        assert_eq!(hotter_present(&existing, "warm"), Some("Hot"));
        assert_eq!(label("Hot"), "Hot");
    }
}
