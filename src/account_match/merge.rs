//! CONTACT MERGE — fold one contact into another of the SAME workspace.
//!
//! The Duplicates report (`engine::duplicate_groups`) names the rows that look like one person and has
//! always refused to guess which one is right. This module is the operator's answer: pick the record
//! you keep (the SURVIVOR), pick the one that goes (the LOSER), look at what will move, then confirm.
//!
//! # What a merge does, and does not do
//!
//! * Everything the loser owned is REPOINTED to the survivor — never deleted: tag assignments, list
//!   memberships, custom-field values, the contact's notes, its event/timeline rows, and every
//!   money/records row that pointed at it (deals, booking orders, paid slot bookings) plus tickets,
//!   outbound messages, link clicks and score history. A financial row is never orphaned by a merge.
//! * Where the survivor already holds a value for the same key (the same tag, list, custom field), the
//!   SURVIVOR'S value wins and the loser's is recorded in the merge log — a merge never silently
//!   overwrites what the operator chose to keep. The one exception is an EXCLUSIVE tag category
//!   (`tag_categories.is_exclusive`, e.g. lead status): the loser's tag is skipped with a named reason
//!   instead of being forced in, so a merge cannot strip the survivor's current status.
//! * The loser is RETIRED (`is_active = false`), never deleted: its row stays for the audit trail and
//!   its email is released so the next inbound lead with that address resolves to the survivor
//!   (`account_match::engine::find_contact_by_email_exact` is deliberately not filtered on `is_active`,
//!   so a retired row that still owned the address would capture the next capture).
//! * Every merge is recorded in `contact_merges` (migration 231): the ids, the per-table row ids and the
//!   field values moved, the conflicts kept on the survivor, and a full snapshot of the loser row.
//!
//! # Dry run first, then an explicit confirm
//!
//! `dry_run` DEFAULTS TO TRUE. A dry run runs the very same transaction and then ROLLS IT BACK, so the
//! preview is not a second implementation that can disagree with the real thing. A mutation requires
//! `dry_run: false` **and** `confirm: true`; anything else is refused with the sentence that says
//! nothing has changed.
//!
//! # Tenancy
//!
//! Both contacts are read with `WHERE id = $1 AND tenant_id = $2` — a foreign id answers the SAME 404
//! as a nonexistent one, so the refusal never confirms that another workspace's contact exists. Every
//! UPDATE binds the tenant as well, and the two tables that carry no tenant column
//! (`contact_field_values`, `round_robin_assignments`) are reachable only through the loser's own id,
//! which was already proven to belong to this tenant.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

/// The contact columns a merge reads. Deliberately explicit (no `SELECT *`): a future column cannot
/// break the decode, and the loser's snapshot is taken with `to_jsonb` below, which needs no struct.
const MERGE_CONTACT_SQL: &str = "\
SELECT id, tenant_id, first_name, last_name, email, phone, company, company_id, job_title, city,
       state, country, address_line1, address_line2, postal_code, source, notes, metadata,
       is_active, score, score_category
  FROM contacts
 WHERE id = $1 AND tenant_id = $2";

/// A merge request. `dry_run` defaults to TRUE so a caller that forgets the flag cannot mutate
/// anything, and `deny_unknown_fields` turns a misspelled key into a 400 naming it instead of a merge
/// that ran with the default.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeRequest {
    pub survivor_id: Uuid,
    pub loser_id: Uuid,
    #[serde(default = "default_true")]
    pub dry_run: bool,
    #[serde(default)]
    pub confirm: bool,
}

fn default_true() -> bool {
    true
}

/// One contact as the merge sees it.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MergeContact {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub company: Option<String>,
    pub company_id: Option<Uuid>,
    pub job_title: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub address_line1: Option<String>,
    pub address_line2: Option<String>,
    pub postal_code: Option<String>,
    pub source: Option<String>,
    pub notes: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub is_active: Option<bool>,
    pub score: Option<i32>,
    pub score_category: Option<String>,
}

impl MergeContact {
    fn name(&self) -> String {
        let joined = format!("{} {}", self.first_name.trim(), self.last_name.trim());
        let trimmed = joined.trim();
        if trimmed.is_empty() {
            "an unnamed contact".to_string()
        } else {
            trimmed.to_string()
        }
    }

    fn metadata_object(&self) -> serde_json::Map<String, serde_json::Value> {
        match &self.metadata {
            Some(serde_json::Value::Object(m)) => m.clone(),
            _ => serde_json::Map::new(),
        }
    }
}

/// A tag the survivor already carries in an exclusive category, so the loser's was not applied.
#[derive(Debug, Clone, Serialize)]
pub struct TagSkip {
    pub name: String,
    pub category: String,
}

/// One custom-field value that moved.
#[derive(Debug, Clone, Serialize)]
pub struct FieldMove {
    pub field: String,
    pub value: String,
}

/// One custom-field value the survivor already had; the loser's is recorded, not applied.
#[derive(Debug, Clone, Serialize)]
pub struct FieldKept {
    pub field: String,
    pub kept: String,
    pub discarded: String,
}

/// Where identity columns went. `email` is one of `moves_to_survivor`, `survivor_keeps`, `none`.
#[derive(Debug, Clone, Serialize)]
pub struct IdentityMove {
    pub email: String,
    /// Contact columns the survivor had blank and takes from the loser (phone, city, …).
    pub filled_from_loser: Vec<String>,
}

/// Rows repointed per table.
#[derive(Debug, Clone, Default, Serialize, sqlx::FromRow)]
pub struct RecordCounts {
    pub events: i64,
    pub messages: i64,
    pub link_clicks: i64,
    pub deals: i64,
    pub bookings: i64,
    pub paid_bookings: i64,
    pub tickets: i64,
    pub score_history: i64,
    pub outbound_messages: i64,
    pub mapping_runs: i64,
    pub round_robin: i64,
}

/// Everything the merge moved or deliberately did not move.
#[derive(Debug, Clone, Serialize)]
pub struct MoveSet {
    pub tags_moved: Vec<String>,
    pub tags_already_present: Vec<String>,
    pub tags_kept_conflict: Vec<TagSkip>,
    pub lists_moved: Vec<String>,
    pub lists_already_member: Vec<String>,
    pub fields_moved: Vec<FieldMove>,
    pub fields_kept_conflict: Vec<FieldKept>,
    pub notes_appended: bool,
    pub identity: IdentityMove,
    pub metadata_keys: Vec<String>,
    pub records: RecordCounts,
    pub records_total: i64,
    /// True when the loser's own scoring row stayed behind because the survivor already had one.
    pub loser_score_row_kept: bool,
}

/// The answer to a dry run or a merge.
#[derive(Debug, Clone, Serialize)]
pub struct MergeOutcome {
    pub dry_run: bool,
    pub survivor: MergeContact,
    pub loser: MergeContact,
    pub moves: MoveSet,
    /// The `contact_merges` row, once the merge has been COMMITTED (absent on a dry run).
    pub merge_log_id: Option<Uuid>,
    /// False on a dry run — the loser is untouched until a confirmed merge commits.
    pub loser_retired: bool,
}

/// One row of the merge log, as the panel reads it back.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MergeLogRow {
    pub id: Uuid,
    pub survivor_id: Uuid,
    pub loser_id: Uuid,
    pub survivor_name: String,
    pub loser_name: String,
    pub merged_at: DateTime<Utc>,
    pub moved: serde_json::Value,
}

/// Preview or perform a merge of two contacts of ONE workspace.
///
/// `dry_run` (default true) returns what WOULD move and changes nothing: the whole merge runs inside a
/// transaction that is rolled back. A real merge additionally requires `confirm: true`.
pub async fn merge(
    db: &PgPool,
    tenant_id: Uuid,
    user_id: Option<Uuid>,
    req: &MergeRequest,
) -> Result<MergeOutcome, AppError> {
    if req.survivor_id == req.loser_id {
        return Err(AppError::Validation(
            "A contact cannot be merged into itself — pick two different records.".to_string(),
        ));
    }

    let mut tx = db.begin().await?;

    let survivor = sqlx::query_as::<_, MergeContact>(MERGE_CONTACT_SQL)
        .bind(req.survivor_id)
        .bind(tenant_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(not_in_workspace)?;

    let loser = sqlx::query_as::<_, MergeContact>(MERGE_CONTACT_SQL)
        .bind(req.loser_id)
        .bind(tenant_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(not_in_workspace)?;

    if survivor.is_active == Some(false) {
        return Err(AppError::Conflict(
            "The record you chose to keep is deactivated. Reactivate it first, or keep the other \
             record instead."
                .to_string(),
        ));
    }

    if loser.is_active == Some(false) {
        let already_merged: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM contact_merges WHERE tenant_id = $1 AND loser_id = $2 LIMIT 1",
        )
        .bind(tenant_id)
        .bind(req.loser_id)
        .fetch_optional(&mut *tx)
        .await?;
        return Err(AppError::Conflict(match already_merged {
            Some(_) => {
                "That contact was already merged into another record. Merging it again would \
                        move nothing that is not already there."
                    .to_string()
            }
            None => "That contact is deactivated. Reactivate it first, or keep it as the survivor \
                     instead."
                .to_string(),
        }));
    }

    // The loser exactly as it stands, for the audit record. Read before anything moves.
    let loser_snapshot: serde_json::Value = sqlx::query_scalar(
        "SELECT to_jsonb(c) FROM contacts c WHERE c.id = $1 AND c.tenant_id = $2",
    )
    .bind(req.loser_id)
    .bind(tenant_id)
    .fetch_one(&mut *tx)
    .await?;

    let survivor_original = survivor.clone();
    let survivor = fold_survivor_fields(&mut tx, tenant_id, survivor, &loser).await?;

    // A mutation needs BOTH flags; the refusal names the state so a caller can never mistake an
    // unchanged account for a completed merge.
    if req.dry_run {
        let moves =
            collect_moves(&mut tx, tenant_id, &survivor_original, &survivor, &loser).await?;
        apply_moves(&mut tx, tenant_id, &survivor, &loser, &moves).await?;
        tx.rollback().await?;
        return Ok(MergeOutcome {
            dry_run: true,
            survivor,
            loser,
            moves,
            merge_log_id: None,
            loser_retired: false,
        });
    }

    if !req.confirm {
        tx.rollback().await?;
        return Err(AppError::BadRequest(
            "This is the preview step: nothing has changed. Send the same request with \
             \"confirm\": true to merge these records."
                .to_string(),
        ));
    }

    let moves = collect_moves(&mut tx, tenant_id, &survivor_original, &survivor, &loser).await?;
    apply_moves(&mut tx, tenant_id, &survivor, &loser, &moves).await?;

    let moves_json = serde_json::to_value(&moves)
        .map_err(|e| AppError::Internal(format!("merge report could not be stored: {e}")))?;
    let merge_log_id: Uuid = sqlx::query_scalar(
        "INSERT INTO contact_merges
             (tenant_id, survivor_id, loser_id, merged_by, survivor_name, loser_name, moved, loser_snapshot)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(survivor.id)
    .bind(loser.id)
    .bind(user_id)
    .bind(survivor.name())
    .bind(loser.name())
    .bind(&moves_json)
    .bind(&loser_snapshot)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(MergeOutcome {
        dry_run: false,
        survivor,
        loser,
        moves,
        merge_log_id: Some(merge_log_id),
        loser_retired: true,
    })
}

/// The merge log of ONE workspace, newest first — the record an operator reads after the fact.
pub async fn merge_log(
    db: &PgPool,
    tenant_id: Uuid,
    limit: Option<i64>,
) -> Result<Vec<MergeLogRow>, AppError> {
    let limit = limit.unwrap_or(50).clamp(1, 200);
    let rows = sqlx::query_as::<_, MergeLogRow>(
        "SELECT id, survivor_id, loser_id, survivor_name, loser_name, merged_at, moved
           FROM contact_merges
          WHERE tenant_id = $1
          ORDER BY merged_at DESC
          LIMIT $2",
    )
    .bind(tenant_id)
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

fn not_in_workspace() -> AppError {
    AppError::NotFound(
        "That contact is not in this workspace. A merge only ever joins two contacts of the same \
         workspace."
            .to_string(),
    )
}

fn blank(value: &Option<String>) -> bool {
    value.as_deref().map(str::trim).unwrap_or("").is_empty()
}

/// Give the survivor every identity column the loser has and the survivor does not, fold the loser's
/// notes into the survivor's, and merge the loser's metadata keys the survivor lacks.
///
/// Runs FIRST (before the report) because the report must describe the row the merge would leave
/// behind, and because the loser's email has to be released before the survivor can take it — the
/// tenant's unique index (`idx_contacts_tenant_email`) would refuse the other order.
async fn fold_survivor_fields(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    survivor: MergeContact,
    loser: &MergeContact,
) -> Result<MergeContact, AppError> {
    // Release the loser's address first. `find_contact_by_email_exact` is deliberately not filtered on
    // `is_active`, so a retired row that still owned the address would capture the next inbound lead
    // instead of the survivor.
    sqlx::query("UPDATE contacts SET email = NULL WHERE id = $1 AND tenant_id = $2")
        .bind(loser.id)
        .bind(tenant_id)
        .execute(&mut **tx)
        .await?;

    let merged_notes = match loser
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        None => survivor.notes.clone(),
        Some(loser_note) => {
            let stamped = format!(
                "[Merged from {} on {}]\n{}",
                loser.name(),
                Utc::now().format("%Y-%m-%d"),
                loser_note
            );
            Some(
                match survivor
                    .notes
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                {
                    Some(existing) => format!("{existing}\n\n{stamped}"),
                    None => stamped,
                },
            )
        }
    };

    let mut patch = serde_json::Map::new();
    for (key, value) in loser.metadata_object() {
        if !survivor.metadata_object().contains_key(&key) {
            patch.insert(key, value);
        }
    }
    patch.insert(
        "merged_from_contact_id".to_string(),
        serde_json::Value::String(loser.id.to_string()),
    );
    patch.insert(
        "merged_from_contact".to_string(),
        serde_json::Value::String(loser.name()),
    );
    if !blank(&survivor.email) && !blank(&loser.email) {
        // The survivor keeps its own address; the loser's is preserved for matching and the record.
        patch.insert(
            "merged_from_email".to_string(),
            serde_json::Value::String(loser.email.clone().unwrap_or_default()),
        );
    }
    let patch_value = serde_json::Value::Object(patch);

    sqlx::query(
        "UPDATE contacts
            SET email = COALESCE(NULLIF(btrim(email), ''), $3),
                phone = COALESCE(NULLIF(btrim(phone), ''), $4),
                company = COALESCE(NULLIF(btrim(company), ''), $5),
                job_title = COALESCE(NULLIF(btrim(job_title), ''), $6),
                city = COALESCE(NULLIF(btrim(city), ''), $7),
                state = COALESCE(NULLIF(btrim(state), ''), $8),
                country = COALESCE(NULLIF(btrim(country), ''), $9),
                address_line1 = COALESCE(NULLIF(btrim(address_line1), ''), $10),
                address_line2 = COALESCE(NULLIF(btrim(address_line2), ''), $11),
                postal_code = COALESCE(NULLIF(btrim(postal_code), ''), $12),
                source = COALESCE(NULLIF(btrim(source), ''), $13),
                company_id = COALESCE(company_id, $14),
                notes = $15,
                metadata = COALESCE(metadata, '{}'::jsonb) || $16::jsonb,
                score = GREATEST(COALESCE(score, 0), $17),
                score_category = CASE WHEN $17 > COALESCE(score, 0)
                                      THEN COALESCE($18, score_category)
                                      ELSE score_category END,
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(survivor.id)
    .bind(tenant_id)
    .bind(&loser.email)
    .bind(&loser.phone)
    .bind(&loser.company)
    .bind(&loser.job_title)
    .bind(&loser.city)
    .bind(&loser.state)
    .bind(&loser.country)
    .bind(&loser.address_line1)
    .bind(&loser.address_line2)
    .bind(&loser.postal_code)
    .bind(&loser.source)
    .bind(loser.company_id)
    .bind(&merged_notes)
    .bind(&patch_value)
    .bind(loser.score.unwrap_or(0))
    .bind(&loser.score_category)
    .execute(&mut **tx)
    .await?;

    sqlx::query_as::<_, MergeContact>(MERGE_CONTACT_SQL)
        .bind(survivor.id)
        .bind(tenant_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(AppError::from)
}

/// Read what would move. Pure reads — the caller rolls back a dry run and keeps a confirmed merge.
///
/// `original` is the survivor AS IT WAS before the fold, and it is what the identity/metadata section
/// must be computed from: the fold has already filled the survivor's blank columns, so asking the
/// post-fold row which columns were blank answers "none" and a preview would under-report.
async fn collect_moves(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    original: &MergeContact,
    survivor: &MergeContact,
    loser: &MergeContact,
) -> Result<MoveSet, AppError> {
    // ── Tags ────────────────────────────────────────────────────────────────────────────────────
    let loser_tags: Vec<(String, Option<Uuid>, String, bool)> = sqlx::query_as(
        "SELECT t.name, t.category_id, COALESCE(c.name, ''), COALESCE(c.is_exclusive, false)
           FROM tag_assignments ta
           JOIN tags t ON t.id = ta.tag_id
           LEFT JOIN tag_categories c ON c.id = t.category_id
          WHERE ta.entity_type = 'contact' AND ta.entity_id = $1 AND ta.tenant_id = $2
          ORDER BY t.name",
    )
    .bind(loser.id)
    .bind(tenant_id)
    .fetch_all(&mut **tx)
    .await?;

    let survivor_tags: Vec<(String, Option<Uuid>, String, bool)> = sqlx::query_as(
        "SELECT t.name, t.category_id, COALESCE(c.name, ''), COALESCE(c.is_exclusive, false)
           FROM tag_assignments ta
           JOIN tags t ON t.id = ta.tag_id
           LEFT JOIN tag_categories c ON c.id = t.category_id
          WHERE ta.entity_type = 'contact' AND ta.entity_id = $1 AND ta.tenant_id = $2
          ORDER BY t.name",
    )
    .bind(survivor.id)
    .bind(tenant_id)
    .fetch_all(&mut **tx)
    .await?;

    let survivor_tag_names: std::collections::HashSet<String> =
        survivor_tags.iter().map(|t| t.0.clone()).collect();
    // An exclusive category (lead status, …) may hold ONE tag per contact. If the survivor already
    // holds one there, the loser's tag is not forced in: the survivor's current status is what the
    // operator chose to keep, and the trigger would otherwise delete it on the way in.
    let survivor_exclusive_categories: std::collections::HashSet<Uuid> = survivor_tags
        .iter()
        .filter(|t| t.3)
        .filter_map(|t| t.1)
        .collect();
    let mut tags_moved = Vec::new();
    let mut tags_already_present = Vec::new();
    let mut tags_kept_conflict = Vec::new();
    for (name, category_id, category_name, exclusive) in &loser_tags {
        if survivor_tag_names.contains(name) {
            tags_already_present.push(name.clone());
        } else if *exclusive
            && category_id
                .map(|id| survivor_exclusive_categories.contains(&id))
                .unwrap_or(false)
        {
            tags_kept_conflict.push(TagSkip {
                name: name.clone(),
                category: if category_name.is_empty() {
                    "status".to_string()
                } else {
                    category_name.clone()
                },
            });
        } else {
            tags_moved.push(name.clone());
        }
    }

    // ── Lists ───────────────────────────────────────────────────────────────────────────────────
    let loser_lists: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT lm.list_id, l.name
           FROM list_members lm
           JOIN lists l ON l.id = lm.list_id
          WHERE lm.contact_id = $1 AND lm.tenant_id = $2
          ORDER BY l.name",
    )
    .bind(loser.id)
    .bind(tenant_id)
    .fetch_all(&mut **tx)
    .await?;
    let survivor_list_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT list_id FROM list_members WHERE contact_id = $1 AND tenant_id = $2",
    )
    .bind(survivor.id)
    .bind(tenant_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut lists_moved = Vec::new();
    let mut lists_already_member = Vec::new();
    for (list_id, name) in &loser_lists {
        if survivor_list_ids.contains(list_id) {
            lists_already_member.push(name.clone());
        } else {
            lists_moved.push(name.clone());
        }
    }

    // ── Custom field values ─────────────────────────────────────────────────────────────────────
    let loser_fields: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT f.id, f.label, v.value
           FROM contact_field_values v
           JOIN contact_custom_fields f ON f.id = v.field_id
          WHERE v.contact_id = $1 AND f.tenant_id = $2
            AND v.value IS NOT NULL AND btrim(v.value) <> ''
          ORDER BY f.label",
    )
    .bind(loser.id)
    .bind(tenant_id)
    .fetch_all(&mut **tx)
    .await?;
    let survivor_fields: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT field_id, COALESCE(value, '')
           FROM contact_field_values
          WHERE contact_id = $1",
    )
    .bind(survivor.id)
    .fetch_all(&mut **tx)
    .await?;
    let survivor_field_map: std::collections::HashMap<Uuid, String> =
        survivor_fields.into_iter().collect();
    let mut fields_moved = Vec::new();
    let mut fields_kept_conflict = Vec::new();
    for (field_id, label, value) in &loser_fields {
        match survivor_field_map.get(field_id) {
            Some(kept) if !kept.trim().is_empty() => fields_kept_conflict.push(FieldKept {
                field: label.clone(),
                kept: kept.clone(),
                discarded: value.clone(),
            }),
            _ => fields_moved.push(FieldMove {
                field: label.clone(),
                value: value.clone(),
            }),
        }
    }

    // ── Identity columns and metadata ───────────────────────────────────────────────────────────
    let mut filled_from_loser = Vec::new();
    let blank_pairs: [(&str, &Option<String>, &Option<String>); 10] = [
        ("phone", &original.phone, &loser.phone),
        ("company", &original.company, &loser.company),
        ("job_title", &original.job_title, &loser.job_title),
        ("city", &original.city, &loser.city),
        ("state", &original.state, &loser.state),
        ("country", &original.country, &loser.country),
        (
            "address_line1",
            &original.address_line1,
            &loser.address_line1,
        ),
        (
            "address_line2",
            &original.address_line2,
            &loser.address_line2,
        ),
        ("postal_code", &original.postal_code, &loser.postal_code),
        ("source", &original.source, &loser.source),
    ];
    for (label, kept, from_loser) in blank_pairs {
        if blank(kept) && !blank(from_loser) {
            filled_from_loser.push(label.to_string());
        }
    }
    if original.company_id.is_none() && loser.company_id.is_some() {
        filled_from_loser.push("company record".to_string());
    }
    let email = if blank(&original.email) && !blank(&loser.email) {
        "moves_to_survivor".to_string()
    } else if !blank(&original.email) && !blank(&loser.email) {
        "survivor_keeps".to_string()
    } else {
        "none".to_string()
    };

    let survivor_meta = original.metadata_object();
    let metadata_keys: Vec<String> = loser
        .metadata_object()
        .keys()
        .filter(|key| !survivor_meta.contains_key(*key))
        .cloned()
        .collect();

    // ── Records that point at the loser ─────────────────────────────────────────────────────────
    let records = sqlx::query_as::<_, RecordCounts>(
        "SELECT
           (SELECT count(*) FROM events WHERE contact_id = $1 AND tenant_id = $2) AS events,
           (SELECT count(*) FROM cs_messages WHERE recipient_id = $1 AND tenant_id = $2) AS messages,
           (SELECT count(*) FROM link_clicks WHERE contact_id = $1 AND tenant_id = $2) AS link_clicks,
           (SELECT count(*) FROM opportunities WHERE contact_id = $1 AND tenant_id = $2) AS deals,
           (SELECT count(*) FROM booking_orders WHERE contact_id = $1 AND tenant_id = $2) AS bookings,
           (SELECT count(*) FROM slot_bookings WHERE contact_id = $1 AND tenant_id = $2) AS paid_bookings,
           (SELECT count(*) FROM tickets WHERE contact_id = $1 AND tenant_id = $2) AS tickets,
           (SELECT count(*) FROM score_history WHERE contact_id = $1) AS score_history,
           (SELECT count(*) FROM outbound_messages WHERE contact_id = $1 AND tenant_id = $2) AS outbound_messages,
           (SELECT count(*) FROM integration_mapping_runs WHERE contact_id = $1 AND tenant_id = $2) AS mapping_runs,
           (SELECT count(*) FROM round_robin_assignments WHERE contact_id = $1) AS round_robin",
    )
    .bind(loser.id)
    .bind(tenant_id)
    .fetch_one(&mut **tx)
    .await?;

    let records_total = records.events
        + records.messages
        + records.link_clicks
        + records.deals
        + records.bookings
        + records.paid_bookings
        + records.tickets
        + records.score_history
        + records.outbound_messages
        + records.mapping_runs
        + records.round_robin;

    let survivor_score: i64 =
        sqlx::query_scalar("SELECT count(*) FROM scores WHERE contact_id = $1 AND tenant_id = $2")
            .bind(survivor.id)
            .bind(tenant_id)
            .fetch_one(&mut **tx)
            .await?;

    Ok(MoveSet {
        tags_moved,
        tags_already_present,
        tags_kept_conflict,
        lists_moved,
        lists_already_member,
        fields_moved,
        fields_kept_conflict,
        notes_appended: !blank(&loser.notes),
        identity: IdentityMove {
            email,
            filled_from_loser,
        },
        metadata_keys,
        records,
        records_total,
        loser_score_row_kept: survivor_score > 0,
    })
}

/// Repoint every row the loser owned, then retire the loser. All binds carry the tenant except the two
/// tables that have no tenant column and can only be reached through the loser's verified id.
async fn apply_moves(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    survivor: &MergeContact,
    loser: &MergeContact,
    moves: &MoveSet,
) -> Result<(), AppError> {
    // ── Tags: insert the ones that do not collide, then drop the loser's ────────────────────────
    sqlx::query(
        "INSERT INTO tag_assignments (tag_id, entity_type, entity_id, assigned_by, assigned_at, tenant_id)
         SELECT ta.tag_id, 'contact', $1::uuid, ta.assigned_by, ta.assigned_at, $2::uuid
           FROM tag_assignments ta
           JOIN tags t ON t.id = ta.tag_id
           LEFT JOIN tag_categories c ON c.id = t.category_id
          WHERE ta.entity_type = 'contact' AND ta.entity_id = $3::uuid AND ta.tenant_id = $2::uuid
            AND NOT EXISTS (
                SELECT 1 FROM tag_assignments x
                 WHERE x.entity_type = 'contact' AND x.entity_id = $1::uuid
                   AND x.tenant_id = $2::uuid AND x.tag_id = ta.tag_id)
            AND NOT (COALESCE(c.is_exclusive, false) AND EXISTS (
                SELECT 1 FROM tag_assignments y
                  JOIN tags ty ON ty.id = y.tag_id
                 WHERE y.entity_type = 'contact' AND y.entity_id = $1::uuid
                   AND y.tenant_id = $2::uuid AND ty.category_id = t.category_id))
         ON CONFLICT DO NOTHING",
    )
    .bind(survivor.id)
    .bind(tenant_id)
    .bind(loser.id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "DELETE FROM tag_assignments
          WHERE entity_type = 'contact' AND entity_id = $1 AND tenant_id = $2",
    )
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;

    // ── Lists: drop the memberships the survivor already holds, repoint the rest ─────────────────
    sqlx::query(
        "DELETE FROM list_members
          WHERE contact_id = $1 AND tenant_id = $2
            AND list_id IN (SELECT list_id FROM list_members
                             WHERE contact_id = $3 AND tenant_id = $2)",
    )
    .bind(loser.id)
    .bind(tenant_id)
    .bind(survivor.id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE list_members SET contact_id = $1
          WHERE contact_id = $2 AND tenant_id = $3",
    )
    .bind(survivor.id)
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;

    // ── Custom field values: the survivor's own value wins where it already has one ─────────────
    sqlx::query(
        "DELETE FROM contact_field_values
          WHERE contact_id = $1
            AND field_id IN (SELECT field_id FROM contact_field_values WHERE contact_id = $2)",
    )
    .bind(loser.id)
    .bind(survivor.id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE contact_field_values SET contact_id = $1, updated_at = now()
          WHERE contact_id = $2
            AND field_id IN (SELECT id FROM contact_custom_fields WHERE tenant_id = $3)",
    )
    .bind(survivor.id)
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;

    // ── Timeline and events ─────────────────────────────────────────────────────────────────────
    sqlx::query("UPDATE events SET contact_id = $1 WHERE contact_id = $2 AND tenant_id = $3")
        .bind(survivor.id)
        .bind(loser.id)
        .bind(tenant_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "UPDATE events SET entity_id = $1
          WHERE entity_type = 'contact' AND entity_id = $2 AND tenant_id = $3",
    )
    .bind(survivor.id)
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE cs_messages SET recipient_id = $1 WHERE recipient_id = $2 AND tenant_id = $3",
    )
    .bind(survivor.id)
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE link_clicks SET contact_id = $1 WHERE contact_id = $2 AND tenant_id = $3")
        .bind(survivor.id)
        .bind(loser.id)
        .bind(tenant_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "UPDATE outbound_messages SET contact_id = $1 WHERE contact_id = $2 AND tenant_id = $3",
    )
    .bind(survivor.id)
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE integration_mapping_runs SET contact_id = $1
          WHERE contact_id = $2 AND tenant_id = $3",
    )
    .bind(survivor.id)
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE round_robin_assignments SET contact_id = $1 WHERE contact_id = $2")
        .bind(survivor.id)
        .bind(loser.id)
        .execute(&mut **tx)
        .await?;

    // ── Money and work records: repointed, never deleted ────────────────────────────────────────
    sqlx::query(
        "UPDATE opportunities SET contact_id = $1, updated_at = now()
          WHERE contact_id = $2 AND tenant_id = $3",
    )
    .bind(survivor.id)
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE booking_orders SET contact_id = $1 WHERE contact_id = $2 AND tenant_id = $3",
    )
    .bind(survivor.id)
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE slot_bookings SET contact_id = $1, updated_at = now()
          WHERE contact_id = $2 AND tenant_id = $3",
    )
    .bind(survivor.id)
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE tickets SET contact_id = $1, updated_at = now()
          WHERE contact_id = $2 AND tenant_id = $3",
    )
    .bind(survivor.id)
    .bind(loser.id)
    .bind(tenant_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE score_history SET contact_id = $1 WHERE contact_id = $2")
        .bind(survivor.id)
        .bind(loser.id)
        .execute(&mut **tx)
        .await?;
    // The current score row moves only when the survivor has none; otherwise the survivor's own
    // scoring row is the live one and the loser's stays with the retired record (named in the log).
    if !moves.loser_score_row_kept {
        sqlx::query("UPDATE scores SET contact_id = $1 WHERE contact_id = $2 AND tenant_id = $3")
            .bind(survivor.id)
            .bind(loser.id)
            .bind(tenant_id)
            .execute(&mut **tx)
            .await?;
    }

    // ── Retire the loser ────────────────────────────────────────────────────────────────────────
    sqlx::query(
        "UPDATE contacts
            SET is_active = false,
                email = NULL,
                metadata = COALESCE(metadata, '{}'::jsonb)
                           || jsonb_build_object('merged_into', $3::text, 'merged_at', now()),
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(loser.id)
    .bind(tenant_id)
    .bind(survivor.id)
    .execute(&mut **tx)
    .await?;

    Ok(())
}
