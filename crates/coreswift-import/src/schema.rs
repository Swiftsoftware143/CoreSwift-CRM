//! ============================================================================
//!  THE ONLY FILE THAT KNOWS CORESWIFT'S TABLES. Edited against the real
//!  database (David, 2026-12-30): every table and column below was read out of
//!  information_schema on live CoreSwift, not guessed.
//!
//!  Four things CoreSwift does differently from the crate's first assumptions:
//!   1. Contact tags live in `tag_assignments` (entity_type='contact'), there is
//!      no `contact_tags` table.
//!   2. Contact custom fields are `contact_custom_fields` (field_type words:
//!      text, number, money, date, boolean, url, select) with the values in
//!      `contact_field_values`. (`custom_fields` is the separate custom-object
//!      system and has nothing to do with contacts.)
//!   3. There is no notes table: a contact has ONE `contacts.notes` text, so an
//!      imported note is a line in it and Undo strips exactly the lines it added.
//!   4. Consent is not two columns: email opt-outs are rows in
//!      `email_suppressions` (mail_class 'all' | 'transactional'), and SMS
//!      consent is `contacts.sms_opt_in`.
//! ============================================================================
use sqlx::{PgConnection, PgPool, Row};
use std::collections::BTreeMap;
use uuid::Uuid;

/// (importer field, column in `contacts`, label shown to the user).
/// `email` and `phone` are required (duplicate matching uses them).
/// `website` is gone on purpose: CoreSwift has no such column, so incoming
/// website data becomes a custom field by itself.
pub const FIELDS: &[(&str, &str, &str)] = &[
    ("first_name", "first_name", "First name"),
    ("last_name", "last_name", "Last name"),
    ("email", "email", "Email"),
    ("phone", "phone", "Phone"),
    ("company", "company", "Company"),
    ("job_title", "job_title", "Job title"),
    ("address", "address_line1", "Street address"),
    ("city", "city", "City"),
    ("state", "state", "State"),
    ("postal_code", "postal_code", "ZIP / postal code"),
    ("country", "country", "Country"),
    ("source", "source", "Lead source"),
];

/// The importer's own two consent words. They are NOT columns in CoreSwift:
/// they are read from, and written to, `email_suppressions` and
/// `contacts.sms_opt_in` (see `apply_consent`). Keeping the words is what lets
/// the preview say "this person is unsubscribed" and lets Undo put consent back
/// the way it was.
pub const EMAIL_STATUS: &str = "email_status";
pub const SMS_STATUS: &str = "sms_status";
pub const SUBSCRIBED: &str = "subscribed";
pub const UNSUBSCRIBED: &str = "unsubscribed";
pub const UNKNOWN: &str = "unknown";

/// Importer type -> CoreSwift's `contact_custom_fields.field_type`
/// (CoreSwift allows: text, number, money, date, boolean, url, select).
pub fn field_type(t: &str) -> &'static str {
    match t {
        "number" => "number",
        "date" => "date",
        "yes_no" => "boolean",
        "dropdown" => "select",
        _ => "text",
    }
}
/// The reverse, for custom fields that already exist.
pub fn importer_type(stored: &str) -> &'static str {
    match stored {
        "number" | "money" => "number",
        "date" => "date",
        "boolean" => "yes_no",
        "select" => "dropdown",
        _ => "text",
    }
}

/// Every table and column the importer touches, checked at startup.
/// The CONTACT-ACTIVITY CENSUS: every CoreSwift table whose row means a contact has been
/// USED — written to, booked, emailed, messaged, scored, sold to, enrolled — so Undo must KEEP a
/// contact that has a row in any of them rather than delete history (David, 2026-12-31, importer
/// INSTALL.md "Tell undo which tables show activity"). Read off information_schema on 2026-12-31;
/// [`verify`] fails the census whenever a NEW table with a `contact_id` column appears that is on
/// neither this list nor [`NOT_ACTIVITY`], so a future table cannot quietly become deletable.
pub const ACTIVITY_CONTACT_TABLES: &[&str] = &[
    "affiliate_commissions", "agency_clients", "automation_entries", "automation_stops", "bids",
    "booking_orders", "call_results", "checkout_offer_decisions", "contact_attribution",
    "contact_enrichment", "contact_message_log", "contact_message_preferences", "contact_next_steps", "contact_signals", "contact_welcomes",
    "coupon_redemptions", "delivery_access", "email_campaign_branch_log", "esign_documents", "events", "fit_scores", "integration_mapping_runs", "invoices",
    "link_clicks", "link_tokens", "list_members", "message_cap_held", "milestone_runs", "opportunities",
    "outbound_messages", "outreach_drafts", "portal_files", "prequal_submissions",
    "product_views", "purchases", "quotes", "referral_links", "round_robin_assignments",
    "sale_attributions", "score_history", "scores", "sequence_events", "slot_bookings",
    "sponsorships", "subscriptions", "tasks", "tickets", "win_back_entries",
];

/// Tables with a `contact_id` column that are NOT history: the importer writes them itself, so a
/// row there proves nothing about what a person did, and Undo removes them with the contact.
pub const NOT_ACTIVITY: &[&str] = &["tag_assignments", "contact_field_values"];

/// Tables that point at a contact through `entity_type = 'contact'` + `entity_id` (the generic
/// polymorphic child tables). A row for the contact is history exactly like a `contact_id` row.
pub const ACTIVITY_ENTITY_TABLES: &[&str] = &[
    "account_health", "email_campaign_enrollments", "audit_logs", "checklist_instances",
    "credit_transactions", "delayed_actions", "prepopulated_data",
];

/// Tables with an `entity_type` column but NO `entity_id`: a row cannot name a contact, so they
/// are never history for Undo. Listed so the census check does not report them.
pub const NOT_ENTITY_ACTIVITY: &[&str] = &["app_sync_logs", "health_thresholds"];

/// The canvas stores its contact id as text, and mail history is keyed by the ADDRESS, not an id.
/// `used_since` handles both by hand; these names are what [`verify`] accepts as covered.
pub const ACTIVITY_SPECIAL: &[&str] = &["canvas_enrollments", "email_message_log", "email_events"];

const EXPECTED: &[(&str, &[&str])] = &[
    (
        "contacts",
        &["id", "tenant_id", "updated_at", "notes", "sms_opt_in"],
    ),
    ("tags", &["id", "tenant_id", "name"]),
    (
        "tag_assignments",
        &["id", "tenant_id", "tag_id", "entity_type", "entity_id"],
    ),
    (
        "contact_custom_fields",
        &["id", "tenant_id", "key", "label", "field_type", "options"],
    ),
    (
        "contact_field_values",
        &["contact_id", "field_id", "value", "tenant_id"],
    ),
    ("email_suppressions", &["tenant_id", "address", "mail_class"]),
    ("import_jobs", &["id", "tenant_id", "plan"]),
    ("import_changes", &["job_id", "tenant_id", "contact_id"]),
    ("import_issues", &["job_id", "tenant_id"]),
];

/// Lists everything that does not match the live database. Empty = good to go.
pub async fn verify(pool: &PgPool) -> sqlx::Result<Vec<String>> {
    let have: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT table_name::text, column_name::text, data_type::text FROM information_schema.columns
         WHERE table_schema = ANY (current_schemas(false))",
    )
    .fetch_all(pool)
    .await?;
    let mut out = vec![];
    let mut check = |table: &str, col: &str| {
        if !have.iter().any(|h| h.0 == table) {
            let m = format!("table `{table}` not found");
            if !out.contains(&m) {
                out.push(m)
            }
        } else {
            match have.iter().find(|h| h.0 == table && h.1 == col) {
                None => out.push(format!("column `{table}.{col}` not found")),
                Some(h) if (col == "id" || col.ends_with("_id")) && h.2 != "uuid" => out
                    .push(format!(
                        "column `{table}.{col}` is {}, the importer expects uuid",
                        h.2
                    )),
                _ => {}
            }
        }
    };
    for (t, cols) in EXPECTED {
        for c in *cols {
            check(t, c)
        }
    }
    for (_, c, _) in FIELDS {
        check("contacts", c)
    }
    // THE ACTIVITY CENSUS (2026-12-31): a table that carries a contact id and is on no list here
    // would silently become deletable by Undo. Report it so the next schema change is classified.
    let by_contact: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.columns
          WHERE table_schema = ANY (current_schemas(false)) AND column_name = 'contact_id'
            AND table_name NOT LIKE 'import_%' ORDER BY 1",
    )
    .fetch_all(pool)
    .await?;
    for t in by_contact {
        if !ACTIVITY_CONTACT_TABLES.contains(&t.as_str())
            && !ACTIVITY_SPECIAL.contains(&t.as_str())
            && !NOT_ACTIVITY.contains(&t.as_str())
        {
            out.push(format!(
                "table `{t}` carries a contact_id but is in neither ACTIVITY_CONTACT_TABLES nor NOT_ACTIVITY — classify it for Undo"
            ));
        }
    }
    let by_entity: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.columns
          WHERE table_schema = ANY (current_schemas(false)) AND column_name = 'entity_type'
          ORDER BY 1",
    )
    .fetch_all(pool)
    .await?;
    for t in by_entity {
        if !ACTIVITY_ENTITY_TABLES.contains(&t.as_str())
            && !ACTIVITY_CONTACT_TABLES.contains(&t.as_str())
            && !NOT_ACTIVITY.contains(&t.as_str())
            && !NOT_ENTITY_ACTIVITY.contains(&t.as_str())
        {
            out.push(format!(
                "table `{t}` carries an entity_type/entity_id pair but is not in ACTIVITY_ENTITY_TABLES — classify it for Undo"
            ));
        }
    }
    Ok(out)
}

pub struct CustomField {
    pub id: Uuid,
    pub label: String,
    pub kind: String,
    pub options: Vec<String>,
}

/// The account's ACTIVE contact fields, so a second import reuses them instead
/// of making copies.
pub async fn custom_fields(c: &mut PgConnection, tenant: Uuid) -> sqlx::Result<Vec<CustomField>> {
    let rows = sqlx::query(
        "SELECT id, label, field_type AS ft, options FROM contact_custom_fields
          WHERE tenant_id=$1 AND is_active ORDER BY position, label",
    )
    .bind(tenant)
    .fetch_all(c)
    .await?;
    Ok(rows
        .iter()
        .map(|r| CustomField {
            id: r.get("id"),
            label: r.get("label"),
            kind: importer_type(r.get::<String, _>("ft").as_str()).into(),
            options: r
                .get::<Option<serde_json::Value>, _>("options")
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default(),
        })
        .collect())
}

pub async fn create_custom_field(
    c: &mut PgConnection,
    tenant: Uuid,
    label: &str,
    kind: &str,
    options: &[String],
) -> sqlx::Result<Uuid> {
    let base: String = crate::mapping::norm(label).replace(' ', "_");
    let base = if base.is_empty() {
        "field".to_string()
    } else {
        base
    };
    let taken: Vec<String> =
        sqlx::query_scalar("SELECT key FROM contact_custom_fields WHERE tenant_id=$1")
            .bind(tenant)
            .fetch_all(&mut *c)
            .await?;
    let mut key = base.clone();
    let mut n = 2;
    while taken.contains(&key) {
        key = format!("{base}_{n}");
        n += 1
    }
    sqlx::query_scalar(
        "INSERT INTO contact_custom_fields (tenant_id, key, label, field_type, options, position, source_app)
         VALUES ($1,$2,$3,$4,$5,
                 COALESCE((SELECT max(position)+1 FROM contact_custom_fields WHERE tenant_id=$1), 0),
                 'import')
         RETURNING id",
    )
    .bind(tenant)
    .bind(key)
    .bind(label)
    .bind(field_type(kind))
    .bind(serde_json::json!(options))
    .fetch_one(c)
    .await
}

pub async fn set_options(
    c: &mut PgConnection,
    tenant: Uuid,
    field: Uuid,
    options: &[String],
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE contact_custom_fields SET options=$3, updated_at=now() WHERE id=$1 AND tenant_id=$2",
    )
    .bind(field)
    .bind(tenant)
    .bind(serde_json::json!(options))
    .execute(c)
    .await
    .map(|_| ())
}

/// Existing contacts that share an email or phone with the file: (id, email, phone key).
/// `phones` are digits only, without a leading US 1.
pub async fn find_matches(
    c: &mut PgConnection,
    tenant: Uuid,
    emails: &[String],
    phones: &[String],
) -> sqlx::Result<Vec<(Uuid, Option<String>, Option<String>)>> {
    sqlx::query_as(
        "SELECT id, lower(email), pk FROM (SELECT id, email, created_order,
              regexp_replace(regexp_replace(coalesce(phone,''), '\\D', '', 'g'), '^1(\\d{10})$', '\\1') AS pk
            FROM (SELECT id, email, phone, row_number() OVER (ORDER BY updated_at) AS created_order FROM contacts WHERE tenant_id=$1) a) b
         WHERE lower(email) = ANY($2) OR (pk <> '' AND pk = ANY($3)) ORDER BY created_order",
    )
    .bind(tenant)
    .bind(emails)
    .bind(phones)
    .fetch_all(c)
    .await
}

/// Current values, keyed by importer field name, plus the two consent words
/// read from where CoreSwift actually keeps consent.
pub async fn read_contact(
    c: &mut PgConnection,
    tenant: Uuid,
    id: Uuid,
) -> sqlx::Result<Option<BTreeMap<String, String>>> {
    let cols = FIELDS
        .iter()
        .map(|f| format!("c.{}::text", f.1))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT {cols}, c.sms_opt_in,
                EXISTS (SELECT 1 FROM email_suppressions s
                         WHERE s.tenant_id = c.tenant_id
                           AND lower(s.address) = lower(coalesce(c.email,''))) AS email_suppressed
           FROM contacts c WHERE c.id=$1 AND c.tenant_id=$2 FOR UPDATE"
    );
    let row = sqlx::query(&sql)
        .bind(id)
        .bind(tenant)
        .fetch_optional(c)
        .await?;
    Ok(row.map(|r| {
        let mut m: BTreeMap<String, String> = FIELDS
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                r.get::<Option<String>, _>(i)
                    .filter(|v| !v.is_empty())
                    .map(|v| (f.0.to_string(), v))
            })
            .collect();
        let suppressed: bool = r.get("email_suppressed");
        m.insert(
            EMAIL_STATUS.to_string(),
            if suppressed { UNSUBSCRIBED } else { UNKNOWN }.to_string(),
        );
        let sms: Option<bool> = r.get("sms_opt_in");
        m.insert(
            SMS_STATUS.to_string(),
            match sms {
                Some(true) => SUBSCRIBED,
                Some(false) => UNSUBSCRIBED,
                None => UNKNOWN,
            }
            .to_string(),
        );
        m
    }))
}

fn column(field: &str) -> Option<&'static str> {
    // Consent has its own path (apply_consent); it is never a plain column.
    if field == EMAIL_STATUS || field == SMS_STATUS {
        return None;
    }
    FIELDS.iter().find(|x| x.0 == field).map(|x| x.1)
}

type Stamp = chrono::DateTime<chrono::Utc>;

/// Write the two consent words where CoreSwift keeps them.
///   email unsubscribed -> a row in `email_suppressions` (mail_class 'all',
///                         source 'import'); subscribed -> ONLY the suppression
///                         an import added is removed, never one the customer or
///                         the app put there.
///   sms   -> `contacts.sms_opt_in`, with the source stamped 'import'.
async fn apply_consent(
    c: &mut PgConnection,
    tenant: Uuid,
    contact: Uuid,
    email_word: Option<&str>,
    sms_word: Option<&str>,
) -> sqlx::Result<()> {
    if let Some(w) = email_word {
        let addr: Option<String> = sqlx::query_scalar(
            "SELECT lower(nullif(btrim(email),'')) FROM contacts WHERE id=$1 AND tenant_id=$2",
        )
        .bind(contact)
        .bind(tenant)
        .fetch_optional(&mut *c)
        .await?
        .flatten();
        if let Some(addr) = addr {
            match w {
                UNSUBSCRIBED => {
                    sqlx::query(
                        "INSERT INTO email_suppressions (tenant_id, address, mail_class, reason, source)
                         SELECT $1, $2, 'all', 'unsubscribed', 'import'
                          WHERE NOT EXISTS (SELECT 1 FROM email_suppressions
                                             WHERE tenant_id=$1 AND lower(address)=$2 AND mail_class='all')",
                    )
                    .bind(tenant)
                    .bind(&addr)
                    .execute(&mut *c)
                    .await?;
                }
                SUBSCRIBED => {
                    sqlx::query(
                        "DELETE FROM email_suppressions
                          WHERE tenant_id=$1 AND lower(address)=$2 AND source='import'",
                    )
                    .bind(tenant)
                    .bind(&addr)
                    .execute(&mut *c)
                    .await?;
                }
                _ => {}
            }
        }
    }
    if let Some(w) = sms_word {
        match w {
            SUBSCRIBED => {
                sqlx::query(
                    "UPDATE contacts SET sms_opt_in=true,
                            sms_opt_in_at=COALESCE(sms_opt_in_at, now()),
                            sms_opt_in_source='import' WHERE id=$1 AND tenant_id=$2",
                )
                .bind(contact)
                .bind(tenant)
                .execute(&mut *c)
                .await?;
            }
            UNSUBSCRIBED => {
                sqlx::query(
                    "UPDATE contacts SET sms_opt_in=false, sms_opt_in_source='import'
                      WHERE id=$1 AND tenant_id=$2",
                )
                .bind(contact)
                .bind(tenant)
                .execute(&mut *c)
                .await?;
            }
            _ => {}
        }
    }
    Ok(())
}

pub async fn insert_contact(
    c: &mut PgConnection,
    tenant: Uuid,
    v: &BTreeMap<String, String>,
) -> sqlx::Result<(Uuid, Stamp)> {
    let set: Vec<_> = v
        .iter()
        .filter_map(|(k, v)| column(k).map(|c| (c, v)))
        .collect();
    let cols: String = set.iter().map(|(c, _)| format!(",{c}")).collect();
    let args: String = (0..set.len()).map(|i| format!(",${}", i + 3)).collect();
    let sql = format!(
        "INSERT INTO contacts (id,tenant_id{cols}) VALUES ($1,$2{args}) RETURNING id, updated_at"
    );
    let mut q = sqlx::query_as(&sql).bind(Uuid::new_v4()).bind(tenant);
    for (_, v) in set {
        q = q.bind(v)
    }
    let (id, stamp): (Uuid, Stamp) = q.fetch_one(&mut *c).await?;
    apply_consent(
        &mut *c,
        tenant,
        id,
        v.get(EMAIL_STATUS).map(|s| s.as_str()),
        v.get(SMS_STATUS).map(|s| s.as_str()),
    )
    .await?;
    Ok((id, stamp))
}

/// `None` writes NULL (used by undo to put back an empty value).
/// Consent is applied the same way as on insert, so Undo restores an opt-out or
/// an opt-in exactly as the file had it.
pub async fn update_contact(
    c: &mut PgConnection,
    tenant: Uuid,
    id: Uuid,
    v: &BTreeMap<String, Option<String>>,
) -> sqlx::Result<Stamp> {
    let set: Vec<_> = v
        .iter()
        .filter_map(|(k, v)| column(k).map(|c| (c, v)))
        .collect();
    let stamp: Stamp = if set.is_empty() {
        sqlx::query_scalar("SELECT updated_at FROM contacts WHERE id=$1 AND tenant_id=$2")
            .bind(id)
            .bind(tenant)
            .fetch_one(&mut *c)
            .await?
    } else {
        let cols: String = set
            .iter()
            .enumerate()
            .map(|(i, (c, _))| format!("{c}=${},", i + 3))
            .collect();
        let sql = format!(
            "UPDATE contacts SET {cols} updated_at=now() WHERE id=$1 AND tenant_id=$2 RETURNING updated_at"
        );
        let mut q = sqlx::query_scalar(&sql).bind(id).bind(tenant);
        for (_, v) in &set {
            q = q.bind(*v)
        }
        q.fetch_one(&mut *c).await?
    };
    apply_consent(
        &mut *c,
        tenant,
        id,
        v.get(EMAIL_STATUS).and_then(|o| o.as_deref()),
        v.get(SMS_STATUS).and_then(|o| o.as_deref()),
    )
    .await?;
    Ok(stamp)
}

pub async fn tags(c: &mut PgConnection, tenant: Uuid) -> sqlx::Result<Vec<(Uuid, String)>> {
    sqlx::query_as("SELECT id, name FROM tags WHERE tenant_id=$1")
        .bind(tenant)
        .fetch_all(c)
        .await
}
pub async fn create_tag(c: &mut PgConnection, tenant: Uuid, name: &str) -> sqlx::Result<Uuid> {
    sqlx::query_scalar("INSERT INTO tags (id,tenant_id,name) VALUES ($1,$2,$3) RETURNING id")
        .bind(Uuid::new_v4())
        .bind(tenant)
        .bind(name)
        .fetch_one(c)
        .await
}

/// Returns only the tags the contact did not have yet. CoreSwift stores the
/// link in `tag_assignments` with entity_type='contact'; the tenant comes from
/// the contact's own row.
pub async fn add_tags(
    c: &mut PgConnection,
    contact: Uuid,
    tags: &[Uuid],
) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "INSERT INTO tag_assignments (tag_id, entity_type, entity_id, tenant_id)
         SELECT t, 'contact', $1, k.tenant_id FROM unnest($2::uuid[]) AS t, contacts k
          WHERE k.id = $1
            AND NOT EXISTS (SELECT 1 FROM tag_assignments x
                             WHERE x.entity_type='contact' AND x.entity_id=$1 AND x.tag_id=t)
         RETURNING tag_id",
    )
    .bind(contact)
    .bind(tags)
    .fetch_all(c)
    .await
}
pub async fn remove_tags(c: &mut PgConnection, contact: Uuid, tags: &[Uuid]) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM tag_assignments WHERE entity_type='contact' AND entity_id=$1 AND tag_id = ANY($2)",
    )
    .bind(contact)
    .bind(tags)
    .execute(c)
    .await
    .map(|_| ())
}

pub async fn read_custom(
    c: &mut PgConnection,
    contact: Uuid,
) -> sqlx::Result<BTreeMap<Uuid, String>> {
    let r: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT field_id, value FROM contact_field_values WHERE contact_id=$1 AND value IS NOT NULL",
    )
    .bind(contact)
    .fetch_all(c)
    .await?;
    Ok(r.into_iter().collect())
}
pub async fn write_custom(
    c: &mut PgConnection,
    contact: Uuid,
    field: Uuid,
    value: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM contact_field_values WHERE contact_id=$1 AND field_id=$2")
        .bind(contact)
        .bind(field)
        .execute(&mut *c)
        .await?;
    if let Some(v) = value {
        sqlx::query(
            "INSERT INTO contact_field_values (contact_id, field_id, value, tenant_id)
             SELECT $1, $2, $3, k.tenant_id FROM contacts k WHERE k.id=$1",
        )
        .bind(contact)
        .bind(field)
        .bind(v)
        .execute(c)
        .await?;
    }
    Ok(())
}

/// CoreSwift keeps ONE notes text on a contact, so an imported note is a LINE
/// in `contacts.notes`. The line is returned when it was actually added (Undo
/// needs the exact text) and skipped when the same line is already there.
/// `updated_at` is deliberately NOT touched: it is what Undo compares against
/// the stamp to decide whether a person has edited the contact since.
pub async fn add_note(
    c: &mut PgConnection,
    tenant: Uuid,
    contact: Uuid,
    body: &str,
) -> sqlx::Result<Option<String>> {
    let line = body.replace(['\r', '\n'], " ").trim().to_string();
    if line.is_empty() {
        return Ok(None);
    }
    let cur: Option<String> =
        sqlx::query_scalar("SELECT notes FROM contacts WHERE id=$1 AND tenant_id=$2 FOR UPDATE")
            .bind(contact)
            .bind(tenant)
            .fetch_optional(&mut *c)
            .await?
            .flatten();
    let cur = cur.unwrap_or_default();
    if cur.split('\n').any(|l| l.trim() == line) {
        return Ok(None);
    }
    let new = if cur.trim().is_empty() {
        line.clone()
    } else {
        format!("{}\n{line}", cur.trim_end())
    };
    sqlx::query("UPDATE contacts SET notes=$3 WHERE id=$1 AND tenant_id=$2")
        .bind(contact)
        .bind(tenant)
        .bind(&new)
        .execute(&mut *c)
        .await?;
    Ok(Some(line))
}

/// Takes back exactly the lines the import wrote; anything else in the contact's
/// notes stays, word for word.
pub async fn remove_notes(
    c: &mut PgConnection,
    tenant: Uuid,
    contact: Uuid,
    notes: &[String],
) -> sqlx::Result<()> {
    if notes.is_empty() {
        return Ok(());
    }
    let cur: Option<String> =
        sqlx::query_scalar("SELECT notes FROM contacts WHERE id=$1 AND tenant_id=$2 FOR UPDATE")
            .bind(contact)
            .bind(tenant)
            .fetch_optional(&mut *c)
            .await?
            .flatten();
    let Some(cur) = cur else { return Ok(()) };
    let kept: Vec<&str> = cur
        .split('\n')
        .filter(|l| !notes.iter().any(|n| n.trim() == l.trim()))
        .collect();
    let new = kept.join("\n");
    sqlx::query("UPDATE contacts SET notes=NULLIF($3,'') WHERE id=$1 AND tenant_id=$2")
        .bind(contact)
        .bind(tenant)
        .bind(new.trim())
        .execute(c)
        .await
        .map(|_| ())
}

/// Undo asks this before deleting a contact the import created. True when a person or the
/// system has used the contact since: the row was edited after the import's own stamp, OR it has
/// notes the import did not write, OR it has history anywhere in an activity table — a message,
/// an email, a booking, a deal, a task, a logged call, a ticket, a canvas run, a sale, a score,
/// a list. The tables are the [`ACTIVITY_CONTACT_TABLES`] / [`ACTIVITY_ENTITY_TABLES`] census.
/// (A custom-field value or a tag is NOT history: the import itself writes those, and they are
/// removed with the contact.)
pub async fn used_since(
    c: &mut PgConnection,
    tenant: Uuid,
    id: Uuid,
    stamp: Stamp,
    our_notes: &[String],
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM contacts WHERE id=$1 AND tenant_id=$2 AND updated_at > $3)\n             OR EXISTS (SELECT 1 FROM contacts k WHERE k.id=$1 AND EXISTS (\n                    SELECT 1 FROM unnest(string_to_array(coalesce(k.notes,''), E'\\n')) AS l\n                     WHERE btrim(l) <> '' AND NOT (btrim(l) = ANY($4))))\n             OR EXISTS (SELECT 1 FROM affiliate_commissions x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM agency_clients x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM automation_entries x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM automation_stops x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM bids x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM booking_orders x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM call_results x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM checkout_offer_decisions x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM contact_attribution x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM contact_enrichment x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM contact_message_log x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM contact_message_preferences x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM contact_next_steps x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM contact_signals x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM contact_welcomes x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM coupon_redemptions x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM delivery_access x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM email_campaign_branch_log x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM esign_documents x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM events x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM fit_scores x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM integration_mapping_runs x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM invoices x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM link_clicks x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM link_tokens x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM list_members x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM message_cap_held x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM milestone_runs x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM opportunities x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM outbound_messages x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM outreach_drafts x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM portal_files x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM prequal_submissions x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM product_views x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM purchases x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM quotes x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM referral_links x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM round_robin_assignments x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM sale_attributions x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM score_history x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM scores x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM sequence_events x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM slot_bookings x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM sponsorships x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM subscriptions x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM tasks x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM tickets x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM win_back_entries x WHERE x.contact_id = $1)\n             OR EXISTS (SELECT 1 FROM account_health x WHERE x.entity_type = 'contact' AND x.entity_id = $1)\n             OR EXISTS (SELECT 1 FROM email_campaign_enrollments x WHERE x.entity_type = 'contact' AND x.entity_id = $1)\n             OR EXISTS (SELECT 1 FROM audit_logs x WHERE x.entity_type = 'contact' AND x.entity_id = $1)\n             OR EXISTS (SELECT 1 FROM checklist_instances x WHERE x.entity_type = 'contact' AND x.entity_id = $1)\n             OR EXISTS (SELECT 1 FROM credit_transactions x WHERE x.entity_type = 'contact' AND x.entity_id = $1)\n             OR EXISTS (SELECT 1 FROM delayed_actions x WHERE x.entity_type = 'contact' AND x.entity_id = $1)\n             OR EXISTS (SELECT 1 FROM prepopulated_data x WHERE x.entity_type = 'contact' AND x.entity_id = $1)\n             OR EXISTS (SELECT 1 FROM canvas_enrollments x WHERE x.contact_id = $1::text)\n             OR EXISTS (SELECT 1 FROM email_message_log x JOIN contacts k ON k.id = $1 WHERE x.tenant_id = $2 AND lower(x.address) = lower(k.email))\n             OR EXISTS (SELECT 1 FROM email_events x JOIN contacts k ON k.id = $1 WHERE x.tenant_id = $2 AND lower(x.address) = lower(k.email))",
    )
    .bind(id)
    .bind(tenant)
    .bind(stamp)
    .bind(our_notes)
    .fetch_one(c)
    .await
}

pub async fn delete_contact(c: &mut PgConnection, tenant: Uuid, id: Uuid) -> sqlx::Result<()> {
    for sql in [
        "DELETE FROM tag_assignments WHERE entity_type='contact' AND entity_id=$1",
        "DELETE FROM contact_field_values WHERE contact_id=$1",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *c).await?;
    }
    sqlx::query("DELETE FROM contacts WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(tenant)
        .execute(c)
        .await
        .map(|_| ())
}

/// Removes tags and custom fields the import made, but only where nothing uses them now.
pub async fn drop_unused(
    c: &mut PgConnection,
    tenant: Uuid,
    fields: &[Uuid],
    tags: &[Uuid],
) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM contact_custom_fields f WHERE tenant_id=$1 AND id = ANY($2)
            AND NOT EXISTS (SELECT 1 FROM contact_field_values v WHERE v.field_id=f.id)",
    )
    .bind(tenant)
    .bind(fields)
    .execute(&mut *c)
    .await?;
    sqlx::query(
        "DELETE FROM tags t WHERE tenant_id=$1 AND id = ANY($2)
            AND NOT EXISTS (SELECT 1 FROM tag_assignments x WHERE x.tag_id=t.id)",
    )
    .bind(tenant)
    .bind(tags)
    .execute(c)
    .await
    .map(|_| ())
}
