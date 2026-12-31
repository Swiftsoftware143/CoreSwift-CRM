//! Industry-pack preview, load and readback (kanban t_57952d51).
//!
//! ONE writer: [`load`] (through [`load_conn`]) is the only code that adds a pack's records. It:
//!   * claims the (tenant, pack) load row FIRST — the unique index is the idempotency guard, so
//!     loading the same pack twice adds nothing the second time;
//!   * never updates or deletes an existing record: if a name is already taken on the account, the
//!     NEW item carries the pack name (`Name (Courier)`) instead;
//!   * writes every automation with `is_active = false` and every email campaign with
//!     `status = 'draft'`, and never touches the send queue — loading a pack sends nothing;
//!   * records the pack VERSION on the load row and never re-applies a newer definition to an
//!     account that already loaded an earlier one.
//!
//! Every read and write takes the tenant id from the caller's credential; no function here accepts a
//! tenant argument from a request body.

use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::errors::AppError;

use super::packs::{self, Pack};

#[derive(Clone, Copy)]
enum NameKind {
    Pipeline,
    Tag,
    Service,
    Email,
    Automation,
}

async fn taken(
    conn: &mut PgConnection,
    tenant: Uuid,
    kind: NameKind,
    name: &str,
) -> Result<bool, sqlx::Error> {
    let exists: bool = match kind {
        NameKind::Pipeline => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pipelines WHERE tenant_id = $1 AND lower(name) = lower($2))",
            )
            .bind(tenant)
            .bind(name)
            .fetch_one(&mut *conn)
            .await?
        }
        NameKind::Tag => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM tags WHERE tenant_id = $1 AND lower(name) = lower($2))",
            )
            .bind(tenant)
            .bind(name)
            .fetch_one(&mut *conn)
            .await?
        }
        NameKind::Service => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM products WHERE tenant_id = $1 AND lower(name) = lower($2) AND is_active = true)",
            )
            .bind(tenant)
            .bind(name)
            .fetch_one(&mut *conn)
            .await?
        }
        NameKind::Email => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM email_campaigns WHERE tenant_id = $1 AND lower(name) = lower($2))",
            )
            .bind(tenant)
            .bind(name)
            .fetch_one(&mut *conn)
            .await?
        }
        NameKind::Automation => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM automation_rules WHERE tenant_id = $1 AND lower(name) = lower($2))",
            )
            .bind(tenant)
            .bind(name)
            .fetch_one(&mut *conn)
            .await?
        }
    };
    Ok(exists)
}

/// The name a new pack item gets: the pack's own name when it is free, otherwise the base name with
/// the pack name added (`Same-day (Courier)`), then a counter if even that is taken.
async fn unique_name(
    conn: &mut PgConnection,
    tenant: Uuid,
    kind: NameKind,
    base: &str,
    pack_name: &str,
) -> Result<String, sqlx::Error> {
    let mut candidate = base.to_string();
    let mut n = 1u32;
    loop {
        if !taken(&mut *conn, tenant, kind, &candidate).await? {
            return Ok(candidate);
        }
        n += 1;
        candidate = if n == 2 {
            format!("{base} ({pack_name})")
        } else {
            format!("{base} ({pack_name} {})", n - 1)
        };
        if n > 50 {
            return Ok(candidate);
        }
    }
}

/// The catalogue entry for one pack (no tenant data).
pub fn pack_json(p: &Pack) -> Value {
    json!({
        "code": p.code,
        "name": p.name,
        "version": p.version,
        "description": p.description,
        "pipeline_name": p.pipeline.name,
        "counts": {
            "pipelines": 1,
            "stages": p.pipeline.stages.len(),
            "tags": p.tags.len(),
            "services": p.services.len(),
            "emails": p.emails.len(),
            "automations": p.automations.len(),
        },
        "sends_nothing": true,
    })
}

/// `GET .../catalog` — every pack this app carries, with its version and what it contains.
pub fn catalog_json() -> Value {
    let packs_json: Vec<Value> = packs::all().iter().map(pack_json).collect();
    json!({
        "packs": packs_json,
        "note": "Each pack adds one pipeline, tags, a service list without prices, draft emails and draft automations. Nothing is sent until you turn it on.",
    })
}

fn parse_pack(code: &str) -> Result<&'static Pack, AppError> {
    packs::get(code).ok_or_else(|| AppError::NotFound(format!("no industry pack named '{code}'")))
}

async fn load_row(
    conn: &mut PgConnection,
    tenant: Uuid,
    code: &str,
) -> Result<Option<(String, i32, String, Value, chrono::DateTime<chrono::Utc>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT pack_name, pack_version, source, summary, created_at \
           FROM industry_pack_loads WHERE tenant_id = $1 AND pack_code = $2",
    )
    .bind(tenant)
    .bind(code)
    .fetch_optional(&mut *conn)
    .await
}

/// `GET .../` — the catalogue plus what THIS account already loaded (pack, version, summary).
pub async fn list(db: &PgPool, tenant: Uuid) -> Result<Value, AppError> {
    let rows: Vec<(
        String,
        String,
        i32,
        String,
        Value,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
        "SELECT pack_code, pack_name, pack_version, source, summary, created_at \
               FROM industry_pack_loads WHERE tenant_id = $1 ORDER BY created_at ASC",
    )
    .bind(tenant)
    .fetch_all(db)
    .await?;
    let loaded: Vec<Value> = rows
        .into_iter()
        .map(|(code, name, version, source, summary, created_at)| {
            let current = packs::get(&code).map(|p| p.version);
            json!({
                "pack_code": code,
                "pack_name": name,
                "pack_version": version,
                "current_pack_version": current,
                "up_to_date": current.map(|c| c == version).unwrap_or(false),
                "source": source,
                "summary": summary,
                "created_at": created_at,
            })
        })
        .collect();
    let mut out = catalog_json();
    if let Some(obj) = out.as_object_mut() {
        obj.insert("loaded".into(), json!(loaded));
    }
    Ok(out)
}

/// `GET .../:code/preview` — exactly what loading this pack will add to THIS account, or that it is
/// already loaded and will add nothing. Read-only: writes nothing.
pub async fn preview(db: &PgPool, tenant: Uuid, code: &str) -> Result<Value, AppError> {
    let pack = parse_pack(code)?;
    let mut conn = db.acquire().await?;
    if let Some((loaded_name, loaded_version, _source, _summary, _at)) =
        load_row(&mut conn, tenant, pack.code).await?
    {
        return Ok(json!({
            "pack": pack_json(pack),
            "already_loaded": true,
            "loaded": { "pack_name": loaded_name, "pack_version": loaded_version },
            "will_add": Value::Null,
            "counts": {
                "pipelines": 0, "stages": 0, "tags": 0, "services": 0, "emails": 0, "automations": 0
            },
            "note": format!(
                "{} is already loaded on this account at version {} — loading it again adds nothing.",
                pack.name, loaded_version
            ),
        }));
    }

    // Compute the names that WILL be used, using the same resolver the load uses.
    let pipeline_name = unique_name(
        &mut conn,
        tenant,
        NameKind::Pipeline,
        pack.pipeline.name,
        pack.name,
    )
    .await?;
    let mut tags = Vec::new();
    for t in pack.tags {
        let name = unique_name(&mut conn, tenant, NameKind::Tag, t.name, pack.name).await?;
        tags.push(json!({
            "name": name,
            "pack_name": t.name,
            "renamed": name != t.name,
            "color": t.color,
            "description": t.description,
        }));
    }
    let mut services = Vec::new();
    for s in pack.services {
        let name = unique_name(&mut *conn, tenant, NameKind::Service, *s, pack.name).await?;
        services.push(json!({
            "name": name,
            "pack_name": s,
            "renamed": name != *s,
            "price": Value::Null,
            "price_set": false,
        }));
    }
    let mut emails = Vec::new();
    for e in pack.emails {
        let name = unique_name(&mut conn, tenant, NameKind::Email, e.name, pack.name).await?;
        emails.push(json!({
            "name": name,
            "pack_name": e.name,
            "renamed": name != e.name,
            "status": "draft",
            "steps": e.steps.len(),
            "first_subject": e.steps.first().map(|s| s.subject).unwrap_or(""),
        }));
    }
    let mut automations = Vec::new();
    for a in pack.automations {
        let name = unique_name(&mut conn, tenant, NameKind::Automation, a.name, pack.name).await?;
        automations.push(json!({
            "name": name,
            "pack_name": a.name,
            "renamed": name != a.name,
            "status": "draft",
            "is_active": false,
            "trigger_type": a.trigger_type,
            "preset": a.preset_key,
            "steps": a.steps.len(),
            "schedule": a.send_schedule_text,
        }));
    }
    let stages: Vec<Value> = pack
        .pipeline
        .stages
        .iter()
        .map(|s| {
            json!({
                "name": s.name,
                "probability": s.probability,
                "is_won": s.is_won,
                "is_lost": s.is_lost,
            })
        })
        .collect();
    let counts = json!({
        "pipelines": 1,
        "stages": pack.pipeline.stages.len(),
        "tags": pack.tags.len(),
        "services": pack.services.len(),
        "emails": pack.emails.len(),
        "automations": pack.automations.len(),
    });
    Ok(json!({
        "pack": pack_json(pack),
        "already_loaded": false,
        "loaded": Value::Null,
        "will_add": {
            "pipeline": { "name": pipeline_name, "description": pack.pipeline.description, "stages": stages },
            "tags": tags,
            "services": services,
            "emails": emails,
            "automations": automations,
        },
        "counts": counts,
        "note": "Loading adds these once. Emails arrive as DRAFT campaigns and automations as DRAFTS — nothing is sent until you turn it on. Your existing pipelines, tags, services, emails and automations are never changed.",
    }))
}

async fn record_item(
    conn: &mut PgConnection,
    tenant: Uuid,
    load_id: Uuid,
    pack: &Pack,
    kind: &str,
    entity_id: Uuid,
    name: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO industry_pack_items \
            (tenant_id, load_id, pack_code, pack_version, kind, entity_id, name) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(tenant)
    .bind(load_id)
    .bind(pack.code)
    .bind(pack.version)
    .bind(kind)
    .bind(entity_id)
    .bind(name)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The account's default product group, created on demand on this connection — the same row
/// `products::catalog::ensure_default_group` resolves (named after the account), so a pack's
/// services sit beside the owner's own products instead of failing the NOT NULL `group_id`.
async fn pack_group_id(conn: &mut PgConnection, tenant: Uuid) -> Result<Uuid, sqlx::Error> {
    if let Some(id) = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM product_groups WHERE tenant_id = $1 AND is_default LIMIT 1",
    )
    .bind(tenant)
    .fetch_optional(&mut *conn)
    .await?
    {
        return Ok(id);
    }
    let name: String =
        sqlx::query_scalar::<_, Option<String>>("SELECT name FROM tenants WHERE id = $1")
            .bind(tenant)
            .fetch_optional(&mut *conn)
            .await?
            .flatten()
            .map(|n| n.trim().chars().take(80).collect::<String>())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "General".to_string());
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO product_groups (tenant_id, name, is_default, position) \
         VALUES ($1, $2, true, 0) \
         ON CONFLICT (tenant_id, lower(name)) DO UPDATE SET is_default = true, updated_at = now() \
         RETURNING id",
    )
    .bind(tenant)
    .bind(&name)
    .fetch_one(&mut *conn)
    .await
}

/// The one writer, on an open connection (the signup transaction and the pool wrapper both call it).
pub async fn load_conn(
    conn: &mut PgConnection,
    tenant: Uuid,
    code: &str,
    user: Option<Uuid>,
    source: &str,
) -> Result<Value, AppError> {
    let pack = parse_pack(code)?;

    // Claim the load FIRST. A second load hits the unique index and returns with no writes at all.
    let claimed: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO industry_pack_loads \
            (tenant_id, pack_code, pack_name, pack_version, source, loaded_by) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (tenant_id, pack_code) DO NOTHING \
         RETURNING id",
    )
    .bind(tenant)
    .bind(pack.code)
    .bind(pack.name)
    .bind(pack.version)
    .bind(source)
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(load_id) = claimed else {
        let Some((loaded_name, loaded_version, _src, _summary, _at)) =
            load_row(&mut *conn, tenant, pack.code).await?
        else {
            return Err(AppError::Internal(
                "the pack load row exists but could not be read".into(),
            ));
        };
        return Ok(json!({
            "loaded": false,
            "already_loaded": true,
            "pack": pack_json(pack),
            "loaded_version": loaded_version,
            "added": {
                "pipelines": 0, "stages": 0, "tags": 0, "services": 0, "emails": 0, "automations": 0
            },
            "note": format!(
                "{} is already loaded on this account at version {} — nothing was added.",
                loaded_name, loaded_version
            ),
        }));
    };

    // 1. ONE pipeline with the pack's own stages.
    let pipeline_id = Uuid::new_v4();
    let pipeline_name = unique_name(
        &mut *conn,
        tenant,
        NameKind::Pipeline,
        pack.pipeline.name,
        pack.name,
    )
    .await?;
    sqlx::query(
        "INSERT INTO pipelines (id, tenant_id, name, description, is_default, is_active, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, false, true, NOW(), NOW())",
    )
    .bind(pipeline_id)
    .bind(tenant)
    .bind(&pipeline_name)
    .bind(pack.pipeline.description)
    .execute(&mut *conn)
    .await?;
    record_item(
        &mut *conn,
        tenant,
        load_id,
        pack,
        "pipeline",
        pipeline_id,
        &pipeline_name,
    )
    .await?;

    for (i, st) in pack.pipeline.stages.iter().enumerate() {
        let sid = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO pipeline_stages \
                (id, pipeline_id, name, color, position, probability, is_won, is_lost, created_at, updated_at, tenant_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NOW(), NOW(), $9)",
        )
        .bind(sid)
        .bind(pipeline_id)
        .bind(st.name)
        .bind(if st.is_won {
            "#22c55e"
        } else if st.is_lost {
            "#ef4444"
        } else {
            "#6366f1"
        })
        .bind(i as i32)
        .bind(st.probability)
        .bind(st.is_won)
        .bind(st.is_lost)
        .bind(tenant)
        .execute(&mut *conn)
        .await?;
        record_item(&mut *conn, tenant, load_id, pack, "stage", sid, st.name).await?;
    }

    // 2. Tags. An existing tag is never touched: a collision gives the NEW tag the pack name.
    for t in pack.tags {
        let name = unique_name(&mut *conn, tenant, NameKind::Tag, t.name, pack.name).await?;
        let tid = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO tags (id, tenant_id, name, color, description, is_active, is_system, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, true, false, NOW(), NOW())",
        )
        .bind(tid)
        .bind(tenant)
        .bind(&name)
        .bind(t.color)
        .bind(t.description)
        .execute(&mut *conn)
        .await?;
        record_item(&mut *conn, tenant, load_id, pack, "tag", tid, &name).await?;
    }

    // 3. Service list WITHOUT prices: price_set = false, price_cents = 0, and the note says so.
    // Every service lands in the account's DEFAULT product group: migration 357 (Card 13, the
    // product catalogue) made `products.group_id` NOT NULL, and without a group the whole pack
    // load failed on the first service (measured live 2026-12-30: signup with the courier pack
    // logged "null value in column group_id of relation products" and the account got no pack).
    let group_id = pack_group_id(&mut *conn, tenant).await?;
    for s in pack.services {
        let name = unique_name(&mut *conn, tenant, NameKind::Service, *s, pack.name).await?;
        let pid = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO products \
                (id, tenant_id, name, interval, price_cents, currency, is_active, note, price_set, group_id, created_at, updated_at) \
             VALUES ($1, $2, $3, 'one_off', 0, 'USD', true, \
                     'Price not set — edit this service to add your own price.', false, $4, NOW(), NOW())",
        )
        .bind(pid)
        .bind(tenant)
        .bind(&name)
        .bind(group_id)
        .execute(&mut *conn)
        .await?;
        record_item(&mut *conn, tenant, load_id, pack, "service", pid, &name).await?;
    }

    // 4. Emails as DRAFT campaigns (status = 'draft'): nothing armed, nothing sent.
    for (ei, e) in pack.emails.iter().enumerate() {
        let name = unique_name(&mut *conn, tenant, NameKind::Email, e.name, pack.name).await?;
        let cid = Uuid::new_v4();
        let template_code = format!("PACK-{}-{:02}", pack.code.to_uppercase(), ei + 1);
        sqlx::query(
            "INSERT INTO email_campaigns \
                (id, tenant_id, name, description, status, created_by, template_code, trigger_event) \
             VALUES ($1, $2, $3, $4, 'draft', $5, $6, NULL)",
        )
        .bind(cid)
        .bind(tenant)
        .bind(&name)
        .bind(e.description)
        .bind(user)
        .bind(&template_code)
        .execute(&mut *conn)
        .await?;
        for (si, st) in e.steps.iter().enumerate() {
            let step_id = Uuid::new_v4();
            let step_name = format!("{template_code}-step{}", si + 1);
            sqlx::query(
                "INSERT INTO email_campaign_steps \
                    (id, tenant_id, campaign_id, step_order, template_name, channel, subject, body, delay_days, purpose) \
                 VALUES ($1, $2, $3, $4, $5, 'email', $6, $7, $8, 'pack')",
            )
            .bind(step_id)
            .bind(tenant)
            .bind(cid)
            .bind(si as i32 + 1)
            .bind(&step_name)
            .bind(st.subject)
            .bind(st.body)
            .bind(st.delay_days)
            .execute(&mut *conn)
            .await?;
        }
        record_item(&mut *conn, tenant, load_id, pack, "email", cid, &name).await?;
    }

    // 5. Automations, EVERY ONE IN DRAFT (is_active = false).
    let sending_hours = crate::automation::presets::default_hours();
    for a in pack.automations {
        let name = unique_name(&mut *conn, tenant, NameKind::Automation, a.name, pack.name).await?;
        let aid = Uuid::new_v4();
        let steps: Vec<Value> = a
            .steps
            .iter()
            .map(|s| {
                json!({
                    "anchor": s.anchor,
                    "offset_minutes": s.offset_minutes,
                    "role": s.role,
                    "subject": s.subject,
                    "body": s.body,
                })
            })
            .collect();
        let snapshot = json!({
            "type": a.preset_key,
            "name": a.name,
            "group": a.group,
            "counts_toward_cap": a.counts_toward_cap,
            "sending_hours": sending_hours,
            "stop_rules": a.stop_rules,
            "steps": steps,
            "starts_when": {"trigger_type": a.trigger_type, "label": a.trigger_type},
            "send_schedule_text": a.send_schedule_text,
            "legal_required": false,
            "snapshot_at": chrono::Utc::now(),
            "industry_pack": {"code": pack.code, "version": pack.version, "key": a.key},
        });
        let trigger_config = json!({
            "draft": true,
            "draft_kind": "industry_pack",
            "pack_code": pack.code,
            "pack_version": pack.version,
            "pack_automation": a.key,
        });
        let stop_rules = json!(a.stop_rules);
        sqlx::query(
            "INSERT INTO automation_rules \
                (id, tenant_id, name, description, trigger_type, trigger_config, action_type, action_config, \
                 is_active, automation_type, automation_group, counts_toward_cap, sending_hours, \
                 preset_snapshot, stop_rules, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, 'send_email', '{}'::jsonb, false, $7, $8, $9, $10, $11, $12, NOW(), NOW())",
        )
        .bind(aid)
        .bind(tenant)
        .bind(&name)
        .bind(a.description)
        .bind(a.trigger_type)
        .bind(&trigger_config)
        .bind(a.preset_key)
        .bind(a.group)
        .bind(a.counts_toward_cap)
        .bind(&sending_hours)
        .bind(&snapshot)
        .bind(&stop_rules)
        .execute(&mut *conn)
        .await?;
        record_item(&mut *conn, tenant, load_id, pack, "automation", aid, &name).await?;
    }

    let summary = json!({
        "pipeline": {"name": pipeline_name, "stages": pack.pipeline.stages.len()},
        "tags": pack.tags.len(),
        "services": pack.services.len(),
        "emails": pack.emails.len(),
        "automations": pack.automations.len(),
        "draft_automations": pack.automations.len(),
        "draft_emails": pack.emails.len(),
    });
    sqlx::query("UPDATE industry_pack_loads SET summary = $3 WHERE id = $1 AND tenant_id = $2")
        .bind(load_id)
        .bind(tenant)
        .bind(&summary)
        .execute(&mut *conn)
        .await?;

    Ok(json!({
        "loaded": true,
        "already_loaded": false,
        "pack": pack_json(pack),
        "pack_version": pack.version,
        "added": {
            "pipelines": 1,
            "pipeline_name": pipeline_name,
            "stages": pack.pipeline.stages.len(),
            "tags": pack.tags.len(),
            "services": pack.services.len(),
            "emails": pack.emails.len(),
            "automations": pack.automations.len(),
        },
        "summary": summary,
        "note": format!(
            "{} loaded at version {}. Automations are in DRAFT and emails are DRAFT campaigns — nothing is sent until you turn them on.",
            pack.name, pack.version
        ),
    }))
}

/// The pool wrapper: one transaction per load, so a failure leaves nothing half-written.
pub async fn load(
    db: &PgPool,
    tenant: Uuid,
    code: &str,
    user: Option<Uuid>,
    source: &str,
) -> Result<Value, AppError> {
    let mut tx = db.begin().await.map_err(AppError::Database)?;
    let out = load_conn(&mut tx, tenant, code, user, source).await?;
    tx.commit().await.map_err(AppError::Database)?;
    Ok(out)
}
