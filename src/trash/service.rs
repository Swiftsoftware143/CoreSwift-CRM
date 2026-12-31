//! THE TRASH (David 2026-12-31) — deleting a contact or a deal is REVERSIBLE for 30 days.
//!
//! Deleting still removes the row (so nothing can leak into pipeline totals, win rate or reports —
//! 422 statements read these two tables and one missed `deleted_at` filter would put a deleted
//! record back into the numbers). What makes it reversible is the SNAPSHOT kept here: the record,
//! every child row the delete cascades away, and — for a contact — the deals that pointed at it.
//!
//! Undo (the six-second toast), the Trash screen, and `restore` all read this one table.

use crate::errors::AppError;
use serde_json::{json, Map, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// How long a deleted record stays restorable.
pub const RETENTION_DAYS: i64 = 30;

/// Snapshot a CONTACT: the row, every child the delete would cascade, and the deals pointing at it.
/// `None` when the contact is not this workspace's — the caller then answers 404 exactly as the
/// delete would have.
pub async fn snapshot_contact(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<Option<Value>, AppError> {
    let row: Option<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(t) FROM contacts t WHERE t.id = $1 AND t.tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let deals: Value = sqlx::query_scalar(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('id', id)), '[]'::jsonb)
           FROM opportunities WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_one(db)
    .await?;
    let mut children = Map::new();
    children.insert(
        "automation_entries".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM automation_entries t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "automation_stops".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM automation_stops t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "call_results".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM call_results t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "contact_field_values".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM contact_field_values t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "contact_message_log".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM contact_message_log t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "contact_next_steps".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM contact_next_steps t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "contact_welcomes".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM contact_welcomes t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "delivery_access".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM delivery_access t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "invoices".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM invoices t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "link_clicks".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM link_clicks t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "link_tokens".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM link_tokens t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "list_members".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM list_members t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "message_cap_held".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM message_cap_held t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "portal_files".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM portal_files t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "purchases".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM purchases t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "quotes".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM quotes t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "referral_links".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM referral_links t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "referral_rewards".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM referral_rewards t
              WHERE t.tenant_id = $1
                AND (t.referred_contact_id = $2 OR t.referrer_contact_id = $2)",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "referrals".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM referrals t
              WHERE t.tenant_id = $1
                AND (t.referrer_contact_id = $2 OR t.referred_contact_id = $2)",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "score_history".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM score_history t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "scores".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM scores t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "subscriptions".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM subscriptions t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "tasks".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM tasks t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "tickets".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM tickets t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    children.insert(
        "win_back_entries".to_string(),
        sqlx::query_scalar(
            "SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM win_back_entries t
              WHERE t.tenant_id = $1 AND t.contact_id = $2",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    );
    Ok(Some(
        json!({ "row": row, "children": Value::Object(children), "deals": deals }),
    ))
}

/// Snapshot a DEAL: the row itself (nothing references a deal, so nothing cascades from one).
pub async fn snapshot_deal(
    db: &PgPool,
    tenant_id: Uuid,
    deal_id: Uuid,
) -> Result<Option<Value>, AppError> {
    let row: Option<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(t) FROM opportunities t WHERE t.id = $1 AND t.tenant_id = $2",
    )
    .bind(deal_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| json!({ "row": r })))
}

/// The name the Trash shows. A deal's name alone is not enough — the price is part of what makes
/// "is this the one?" answerable.
pub fn contact_label(row: &Value) -> String {
    let first = row.get("first_name").and_then(|v| v.as_str()).unwrap_or("");
    let last = row.get("last_name").and_then(|v| v.as_str()).unwrap_or("");
    let email = row.get("email").and_then(|v| v.as_str()).unwrap_or("");
    let name = format!("{} {}", first, last).trim().to_string();
    match (name.is_empty(), email.is_empty()) {
        (false, false) => format!("{name} ({email})"),
        (false, true) => name,
        (true, false) => email.to_string(),
        (true, true) => "Contact".to_string(),
    }
}

pub fn deal_label(row: &Value) -> String {
    let name = row.get("name").and_then(|v| v.as_str()).unwrap_or("Deal");
    match row.get("value").and_then(|v| v.as_f64()) {
        Some(v) if v > 0.0 => format!("{name} (${:.0})", v),
        _ => name.to_string(),
    }
}

/// The deleting person's name, kept on the entry so the Trash can say WHO removed it.
pub async fn name_of(db: &PgPool, user_id: Uuid) -> String {
    sqlx::query_scalar::<_, String>("SELECT COALESCE(name, email, '') FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Write one Trash entry for a record that is about to be deleted.
pub async fn record(
    db: &PgPool,
    tenant_id: Uuid,
    kind: &str,
    record_id: Uuid,
    label: &str,
    snapshot: &Value,
    deleted_by: Option<Uuid>,
    deleted_by_name: &str,
) -> Result<Uuid, AppError> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO deleted_records
             (id, tenant_id, kind, record_id, label, snapshot, deleted_by, deleted_by_name, purge_after)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now() + make_interval(days => $9::int))",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(kind)
    .bind(record_id)
    .bind(label)
    .bind(snapshot)
    .bind(deleted_by)
    .bind(deleted_by_name)
    .bind(RETENTION_DAYS as i32)
    .execute(db)
    .await?;
    Ok(id)
}

/// What the Trash screen lists: everything still restorable, newest first.
pub async fn list(db: &PgPool, tenant_id: Uuid) -> Result<Vec<Value>, AppError> {
    let rows = sqlx::query(
        "SELECT id, kind, record_id, label, deleted_by_name, deleted_at, purge_after
           FROM deleted_records
          WHERE tenant_id = $1 AND restored_at IS NULL AND purge_after > now()
          ORDER BY deleted_at DESC
          LIMIT 200",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<Uuid, _>("id"),
                "kind": r.get::<String, _>("kind"),
                "record_id": r.get::<Uuid, _>("record_id"),
                "label": r.get::<String, _>("label"),
                "deleted_by_name": r.get::<String, _>("deleted_by_name"),
                "deleted_at": r.get::<chrono::DateTime<chrono::Utc>, _>("deleted_at"),
                "purge_after": r.get::<chrono::DateTime<chrono::Utc>, _>("purge_after"),
            })
        })
        .collect())
}

/// PUT ONE BACK. Re-inserts the record, then every child row it had and — for a contact — the deals
/// that used to point at it. Best effort on the children: a row whose own parent is gone is skipped
/// rather than failing the whole restore, and the record itself always comes back.
pub async fn restore(
    db: &PgPool,
    tenant_id: Uuid,
    entry_id: Uuid,
    restored_by: Option<Uuid>,
) -> Result<Value, AppError> {
    let mut tx = db.begin().await?;
    let entry = sqlx::query(
        "SELECT kind, label, snapshot FROM deleted_records
          WHERE id = $1 AND tenant_id = $2 AND restored_at IS NULL AND purge_after > now()
          FOR UPDATE",
    )
    .bind(entry_id)
    .bind(tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    let entry = entry.ok_or_else(|| {
        AppError::NotFound("that deleted record is no longer in the Trash".to_string())
    })?;
    let kind: String = entry.get("kind");
    let label: String = entry.get("label");
    let snapshot: Value = entry.get("snapshot");
    let row = snapshot.get("row").cloned().unwrap_or(Value::Null);

    match kind.as_str() {
        "contact" => {
            let done = sqlx::query(
                "INSERT INTO contacts SELECT * FROM jsonb_populate_record(null::contacts, $1)
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(&row)
            .execute(&mut *tx)
            .await?;
            let children = snapshot
                .get("children")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if let Some(rows) = children.get("automation_entries") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO automation_entries SELECT * FROM jsonb_populate_recordset(null::automation_entries, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("automation_stops") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO automation_stops SELECT * FROM jsonb_populate_recordset(null::automation_stops, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("call_results") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO call_results SELECT * FROM jsonb_populate_recordset(null::call_results, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("contact_field_values") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO contact_field_values SELECT * FROM jsonb_populate_recordset(null::contact_field_values, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("contact_message_log") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO contact_message_log SELECT * FROM jsonb_populate_recordset(null::contact_message_log, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("contact_next_steps") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO contact_next_steps SELECT * FROM jsonb_populate_recordset(null::contact_next_steps, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("contact_welcomes") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO contact_welcomes SELECT * FROM jsonb_populate_recordset(null::contact_welcomes, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("delivery_access") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO delivery_access SELECT * FROM jsonb_populate_recordset(null::delivery_access, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("invoices") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO invoices SELECT * FROM jsonb_populate_recordset(null::invoices, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("link_clicks") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO link_clicks SELECT * FROM jsonb_populate_recordset(null::link_clicks, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("link_tokens") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO link_tokens SELECT * FROM jsonb_populate_recordset(null::link_tokens, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("list_members") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO list_members SELECT * FROM jsonb_populate_recordset(null::list_members, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("message_cap_held") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO message_cap_held SELECT * FROM jsonb_populate_recordset(null::message_cap_held, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("portal_files") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO portal_files SELECT * FROM jsonb_populate_recordset(null::portal_files, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("purchases") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO purchases SELECT * FROM jsonb_populate_recordset(null::purchases, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("quotes") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO quotes SELECT * FROM jsonb_populate_recordset(null::quotes, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("referral_links") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO referral_links SELECT * FROM jsonb_populate_recordset(null::referral_links, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("referral_rewards") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO referral_rewards SELECT * FROM jsonb_populate_recordset(null::referral_rewards, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("referrals") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO referrals SELECT * FROM jsonb_populate_recordset(null::referrals, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("score_history") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO score_history SELECT * FROM jsonb_populate_recordset(null::score_history, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("scores") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO scores SELECT * FROM jsonb_populate_recordset(null::scores, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("subscriptions") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO subscriptions SELECT * FROM jsonb_populate_recordset(null::subscriptions, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("tasks") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                        "INSERT INTO tasks SELECT * FROM jsonb_populate_recordset(null::tasks, $1)
                 ON CONFLICT DO NOTHING",
                    )
                    .bind(rows)
                    .execute(&mut *tx)
                    .await;
                }
            }
            if let Some(rows) = children.get("tickets") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO tickets SELECT * FROM jsonb_populate_recordset(null::tickets, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(rows) = children.get("win_back_entries") {
                if !rows.is_null() {
                    let _ = sqlx::query(
                "INSERT INTO win_back_entries SELECT * FROM jsonb_populate_recordset(null::win_back_entries, $1)
                 ON CONFLICT DO NOTHING",
            )
            .bind(rows)
            .execute(&mut *tx)
            .await;
                }
            }
            if let Some(deals) = snapshot.get("deals").and_then(|d| d.as_array()) {
                let ids: Vec<Uuid> = deals
                    .iter()
                    .filter_map(|d| d.get("id").and_then(|v| v.as_str()))
                    .filter_map(|s| Uuid::parse_str(s).ok())
                    .collect();
                if !ids.is_empty() {
                    let contact_id = row
                        .get("id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| Uuid::parse_str(s).ok());
                    if let Some(cid) = contact_id {
                        sqlx::query(
                            "UPDATE opportunities SET contact_id = $3
                              WHERE tenant_id = $1 AND id = ANY($2) AND contact_id IS NULL",
                        )
                        .bind(tenant_id)
                        .bind(&ids)
                        .bind(cid)
                        .execute(&mut *tx)
                        .await?;
                    }
                }
            }
            if done.rows_affected() == 0 {
                // the row was already back (a second Undo press) — that is a success, not an error
            }
        }
        _ => {
            sqlx::query(
                "INSERT INTO opportunities SELECT * FROM jsonb_populate_record(null::opportunities, $1)
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(&row)
            .execute(&mut *tx)
            .await?;
        }
    }

    sqlx::query(
        "UPDATE deleted_records SET restored_at = now(), restored_by = $3 WHERE id = $1 AND tenant_id = $2",
    )
    .bind(entry_id)
    .bind(tenant_id)
    .bind(restored_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(json!({ "restored": true, "kind": kind, "label": label }))
}

/// Drop every Trash entry past its retention (and any already restored). The worker calls this
/// daily; nothing else purges.
pub async fn purge_due(db: &PgPool) -> Result<u64, AppError> {
    let done = sqlx::query(
        "DELETE FROM deleted_records WHERE purge_after < now() OR restored_at IS NOT NULL",
    )
    .execute(db)
    .await?;
    Ok(done.rows_affected())
}
