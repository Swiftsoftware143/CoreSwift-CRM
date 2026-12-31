//! Preview, run, undo.
use crate::{file::{self, Table}, mapping::{self, Action, Column, Draft, Matcher, Prep, Settings}, schema};
use serde_json::json;
use sqlx::{types::Json, Connection, PgConnection, PgPool, Row};
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

pub type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const BATCH: usize = 200;

pub struct Job { pub tenant: Uuid, pub plan: Vec<Column>, pub settings: Settings, pub table: Table }

pub async fn load(pool: &PgPool, id: Uuid) -> Res<Job> {
    let r = sqlx::query("SELECT tenant_id, filename, file, plan, settings FROM import_jobs WHERE id=$1").bind(id).fetch_one(pool).await?;
    let bytes: Vec<u8> = r.get::<Option<Vec<u8>>, _>("file").ok_or("The uploaded file is no longer stored.")?;
    let name: String = r.get("filename");
    let table = tokio::task::spawn_blocking(move || file::read(&name, &bytes)).await??;
    Ok(Job { tenant: r.get("tenant_id"), plan: r.get::<Json<_>, _>("plan").0, settings: r.get::<Json<_>, _>("settings").0, table })
}

async fn matcher(c: &mut PgConnection, tenant: Uuid, drafts: &[Draft]) -> Res<Matcher> {
    let get = |k: &str| drafts.iter().filter_map(|d| d.fields.get(k)).cloned().collect::<HashSet<_>>().into_iter().collect::<Vec<_>>();
    let phones: Vec<String> = get("phone").iter().map(|p| mapping::phone_key(p)).collect();
    let mut m = Matcher::default();
    for (id, e, p) in schema::find_matches(c, tenant, &get("email"), &phones).await? { m.add(id, e.as_deref(), p.as_deref()) }
    Ok(m)
}

async fn drafts(c: &mut PgConnection, j: &Job) -> Res<Vec<Draft>> {
    let existing = schema::custom_fields(c, j.tenant).await?;
    let prep: Prep = mapping::prepare(&j.table, &j.plan, &existing);
    Ok(j.table.rows.iter().map(|r| mapping::convert(&r.cells, &j.plan, &prep, &j.settings)).collect())
}

pub async fn preview(pool: &PgPool, id: Uuid) -> Res<serde_json::Value> {
    let j = load(pool, id).await?;
    let mut c = pool.acquire().await?;
    let ds = drafts(&mut c, &j).await?;
    let mut m = matcher(&mut c, j.tenant, &ds).await?;
    let mut mine: HashSet<Uuid> = HashSet::new();
    let (mut new, mut matched, mut repeats, mut skipped, mut warned, mut unsub) = (0, 0, 0, 0, 0, 0);
    let mut problems = vec![];
    for (d, r) in ds.iter().zip(&j.table.rows) {
        for w in d.reject.iter().chain(&d.warnings) { if problems.len() < 8 { problems.push(json!({ "row": r.no, "message": w })) } }
        if d.reject.is_some() { skipped += 1; continue }
        if !d.warnings.is_empty() { warned += 1 }
        if d.fields["email_status"] == schema::UNSUBSCRIBED || d.fields["sms_status"] == schema::UNSUBSCRIBED { unsub += 1 }
        let id = match m.find(d) {
            Some(id) if mine.contains(&id) => { repeats += 1; id }
            Some(id) => { matched += 1; id }
            None => { let id = Uuid::new_v4(); mine.insert(id); new += 1; id }
        };
        m.add(id, d.fields.get("email").map(|s| s.as_str()), d.fields.get("phone").map(|s| s.as_str()));
    }
    let fields: Vec<_> = j.plan.iter().filter_map(|c| match &c.action { Action::NewCustom { label, kind, .. } => Some(json!({ "label": label, "kind": kind })), _ => None }).collect();
    let left: Vec<_> = j.plan.iter().filter(|c| c.action == Action::Skip && c.filled > 0).map(|c| &c.header).collect();
    Ok(json!({ "total": ds.len(), "new": new, "existing": matched, "repeats": repeats, "skipped": skipped, "warnings": warned,
        "opted_out": unsub, "new_fields": fields, "left_out": left, "problems": problems }))
}

/// One import or undo per account at a time. The lock dies with its connection, so a crash frees it.
async fn lock(pool: &PgPool, tenant: Uuid) -> Res<PgConnection> {
    let mut c = pool.acquire().await?.detach();
    sqlx::query("SELECT pg_advisory_lock(hashtextextended('coreswift-import:' || $1::text, 0))").bind(tenant).execute(&mut c).await?;
    Ok(c)
}

/// How the host starts background work. CoreSwift's database hides every row from a task
/// that carries no account (row-level security), and a bare `tokio::spawn` loses that
/// account — so the host installs a spawner that carries the job's account into the task.
/// Without one (the crate's own tests) the task simply runs normally.
pub type Spawner = fn(Uuid, std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>);
static SPAWNER: std::sync::OnceLock<Spawner> = std::sync::OnceLock::new();
pub fn set_spawner(s: Spawner) {
    let _ = SPAWNER.set(s);
}
fn spawn_with(tenant: Uuid, fut: impl std::future::Future<Output = ()> + Send + 'static) {
    let boxed: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> = Box::pin(fut);
    match SPAWNER.get() {
        Some(f) => f(tenant, boxed),
        None => {
            tokio::spawn(boxed);
        }
    }
}
pub fn spawn_run(pool: PgPool, id: Uuid, tenant: Uuid) {
    spawn_with(tenant, async move {
        if let Err(e) = run(&pool, id).await {
            tracing::error!(%id, error = %e, "import failed");
            let _ = sqlx::query("UPDATE import_jobs SET status='failed', error='The import stopped partway. Everything before that point is saved. You can continue it or undo it.' WHERE id=$1 AND status='running'").bind(id).execute(&pool).await;
        }
    });
}
pub fn spawn_undo(pool: PgPool, id: Uuid, tenant: Uuid) {
    spawn_with(tenant, async move {
        if let Err(e) = undo(&pool, id).await {
            tracing::error!(%id, error = %e, "undo failed");
            let _ = sqlx::query("UPDATE import_jobs SET status='failed', error='Undo stopped partway. Press Undo again to finish it.' WHERE id=$1 AND status='undoing'").bind(id).execute(&pool).await;
        }
    });
}

/// Call once at startup: continues anything a restart interrupted, and clears old uploads.
pub async fn resume(pool: &PgPool) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM import_jobs WHERE status='mapping' AND created_at < now() - interval '7 days'").execute(pool).await?;
    let jobs: Vec<(Uuid, Uuid, String)> = sqlx::query_as("SELECT id, tenant_id, status FROM import_jobs WHERE status IN ('running','undoing')").fetch_all(pool).await?;
    for (id, tenant, s) in jobs { if s == "running" { spawn_run(pool.clone(), id, tenant) } else { spawn_undo(pool.clone(), id, tenant) } }
    Ok(())
}

pub async fn run(pool: &PgPool, id: Uuid) -> Res<()> {
    let tenant: Uuid = sqlx::query_scalar("SELECT tenant_id FROM import_jobs WHERE id=$1").bind(id).fetch_one(pool).await?;
    let _lock = lock(pool, tenant).await?;
    let (status, start): (String, i32) = sqlx::query_as("SELECT status, next_row FROM import_jobs WHERE id=$1").bind(id).fetch_one(pool).await?;
    if status != "running" { return Ok(()) }
    make_fields(pool, id).await?;
    let j = load(pool, id).await?;
    let mut c = pool.acquire().await?;
    let ds = drafts(&mut c, &j).await?;
    let mut m = matcher(&mut c, tenant, &ds).await?;
    let mut tags: HashMap<String, Uuid> = schema::tags(&mut c, tenant).await?.into_iter().map(|(i, n)| (n.to_lowercase(), i)).collect();
    let target: HashMap<usize, Uuid> = j.plan.iter().filter_map(|c| match c.action { Action::Custom { field_id } => Some((c.index, field_id)), _ => None }).collect();

    let mut at = start as usize;
    while at < ds.len() {
        let end = (at + BATCH).min(ds.len());
        let mut tx = c.begin().await?;
        // Lets any database trigger on contacts or tags see that this is an import.
        sqlx::query("SELECT set_config('coreswift.importing', 'on', true)").execute(&mut *tx).await?;
        let mut n = [0i32; 4]; // created, updated, unchanged, skipped
        for i in at..end {
            let (d, row) = (&ds[i], &j.table.rows[i]);
            let raw: BTreeMap<_, _> = j.plan.iter().filter(|c| c.reason != "sensitive" || c.action != Action::Skip).map(|c| (format!("{}. {}", c.index + 1, c.header), &row.cells[c.index])).collect();
            if let Some(r) = &d.reject { issue(&mut tx, tenant, id, row.no, true, r, &raw).await?; n[3] += 1; continue }
            for t in &d.tags {
                if !tags.contains_key(&t.to_lowercase()) {
                    let tid = schema::create_tag(&mut tx, tenant, t).await?;
                    sqlx::query("UPDATE import_jobs SET created_tags = created_tags || $2 WHERE id=$1").bind(id).bind(tid).execute(&mut *tx).await?;
                    tags.insert(t.to_lowercase(), tid);
                }
            }
            let ids: Vec<Uuid> = d.tags.iter().map(|t| tags[&t.to_lowercase()]).collect();
            let mut sp = tx.begin().await?; // one bad row never takes the batch down
            match save(&mut sp, id, &j, d, &m, &ids, &target).await {
                Ok((cid, what)) => {
                    sp.commit().await?;
                    n[what] += 1;
                    if what != 3 { m.add(cid, d.fields.get("email").map(|s| s.as_str()), d.fields.get("phone").map(|s| s.as_str())) }
                    for w in &d.warnings { issue(&mut tx, tenant, id, row.no, false, w, &raw).await? }
                }
                Err(e) => {
                    sp.rollback().await?;
                    // A lost connection must stop the import, not mark the rest of the file as bad.
                    if e.as_database_error().is_none() { return Err(e.into()) }
                    tracing::warn!(%id, row = row.no, error = %e, "row rejected by the database");
                    issue(&mut tx, tenant, id, row.no, true, "CoreSwift couldn't save this row", &raw).await?;
                    n[3] += 1;
                }
            }
        }
        sqlx::query("UPDATE import_jobs SET next_row=$2, created_count=created_count+$3, updated_count=updated_count+$4, unchanged_count=unchanged_count+$5, skipped_count=skipped_count+$6 WHERE id=$1")
            .bind(id).bind(end as i32).bind(n[0]).bind(n[1]).bind(n[2]).bind(n[3]).execute(&mut *tx).await?;
        tx.commit().await?;
        at = end;
    }
    sqlx::query("UPDATE import_jobs SET status='done', file=NULL, finished_at=now(), error=NULL WHERE id=$1").bind(id).execute(&mut *c).await?;
    Ok(())
}

/// Creates the new custom fields, then rewrites the plan to point at them. All in one
/// transaction, so a restart never creates them twice.
async fn make_fields(pool: &PgPool, id: Uuid) -> Res<()> {
    let mut tx = pool.begin().await?;
    let (tenant, Json(mut plan)): (Uuid, Json<Vec<Column>>) = sqlx::query_as("SELECT tenant_id, plan FROM import_jobs WHERE id=$1 FOR UPDATE").bind(id).fetch_one(&mut *tx).await?;
    let existing = schema::custom_fields(&mut tx, tenant).await?;
    let mut used: HashSet<Uuid> = plan.iter().filter_map(|c| match c.action { Action::Custom { field_id } => Some(field_id), _ => None }).collect();
    let mut made = vec![];
    for c in &mut plan {
        if let Action::NewCustom { label, kind, options } = &c.action {
            let field_id = match existing.iter().find(|e| mapping::norm(&e.label) == mapping::norm(label) && !used.contains(&e.id)) {
                Some(e) => e.id,
                None => { let f = schema::create_custom_field(&mut tx, tenant, label, kind, options).await?; made.push(f); f }
            };
            used.insert(field_id);
            c.action = Action::Custom { field_id };
        }
    }
    sqlx::query("UPDATE import_jobs SET plan=$2, created_fields = created_fields || $3 WHERE id=$1").bind(id).bind(Json(&plan)).bind(&made).execute(&mut *tx).await?;
    // Dropdowns learn any new choices in the file.
    let fields = schema::custom_fields(&mut tx, tenant).await?;
    let (name, bytes): (String, Option<Vec<u8>>) = sqlx::query_as("SELECT filename, file FROM import_jobs WHERE id=$1").bind(id).fetch_one(&mut *tx).await?;
    let t = file::read(&name, &bytes.unwrap_or_default())?;
    for c in &plan {
        let Action::Custom { field_id } = c.action else { continue };
        let Some(f) = fields.iter().find(|f| f.id == field_id && f.kind == "dropdown") else { continue };
        let mut opts = f.options.clone();
        for r in &t.rows { let v = &r.cells[c.index]; if !v.is_empty() && !opts.contains(v) { opts.push(v.clone()) } }
        if opts.len() > f.options.len() { schema::set_options(&mut tx, tenant, field_id, &opts).await? }
    }
    tx.commit().await?;
    Ok(())
}

async fn issue(c: &mut PgConnection, tenant: Uuid, job: Uuid, row: i32, skipped: bool, msg: &str, raw: &BTreeMap<String, &String>) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO import_issues (tenant_id,job_id,row_no,skipped,message,raw) VALUES ($1,$2,$3,$4,$5,$6)")
        .bind(tenant).bind(job).bind(row).bind(skipped).bind(msg).bind(json!(raw)).execute(c).await.map(|_| ())
}

/// Returns the contact and 0 created, 1 updated, 2 unchanged.
async fn save(c: &mut PgConnection, job: Uuid, j: &Job, d: &Draft, m: &Matcher, tags: &[Uuid], target: &HashMap<usize, Uuid>) -> sqlx::Result<(Uuid, usize)> {
    let t = j.tenant;
    let (mut before, mut after) = (BTreeMap::<String, Option<String>>::new(), BTreeMap::<String, String>::new());
    let (mut cb, mut ca) = (BTreeMap::<Uuid, Option<String>>::new(), BTreeMap::<Uuid, String>::new());
    let found = match m.find(d) { Some(id) => schema::read_contact(c, t, id).await?.map(|v| (id, v)), None => None };
    let created = found.is_none();
    let mut stamp = None;
    let overwrite = j.settings.duplicates == "overwrite";
    let id = match found {
        None => { let (id, s) = schema::insert_contact(c, t, &d.fields).await?; stamp = Some(s); id }
        Some((id, now)) => {
            let leave = j.settings.duplicates == "skip";
            for (k, v) in &d.fields {
                let old = now.get(k);
                let write = if k.ends_with("_status") {
                    // An opt-out always comes across. An import never re-subscribes anyone.
                    v == schema::UNSUBSCRIBED && old.map(|s| s.as_str()) != Some(schema::UNSUBSCRIBED)
                        || !leave && v == schema::SUBSCRIBED && old.is_none_or(|o| o == schema::UNKNOWN)
                } else { !leave && old != Some(v) && (old.is_none() || overwrite) };
                if write { before.insert(k.clone(), old.cloned()); after.insert(k.clone(), v.clone()); }
            }
            if !after.is_empty() {
                let set = after.iter().map(|(k, v)| (k.clone(), Some(v.clone()))).collect();
                stamp = Some(schema::update_contact(c, t, id, &set).await?);
            }
            if leave { return record(c, t, job, id, false, before, after, cb, ca, vec![], vec![], stamp).await }
            id
        }
    };
    let old = if created || d.custom.is_empty() { BTreeMap::new() } else { schema::read_custom(c, id).await? };
    for (col, v) in &d.custom {
        let f = target[col];
        let o = old.get(&f).filter(|o| !o.is_empty());
        if o == Some(v) || (o.is_some() && !overwrite) { continue }
        schema::write_custom(c, id, f, Some(v)).await?;
        cb.insert(f, o.cloned());
        ca.insert(f, v.clone());
    }
    let added = schema::add_tags(c, id, tags).await?;
    let mut notes: Vec<String> = vec![];
    for n in &d.notes { if let Some(x) = schema::add_note(c, t, id, n).await? { notes.push(x) } }
    record(c, t, job, id, created, before, after, cb, ca, added, notes, stamp).await
}

#[allow(clippy::too_many_arguments)]
async fn record(c: &mut PgConnection, tenant: Uuid, job: Uuid, id: Uuid, created: bool, before: BTreeMap<String, Option<String>>, after: BTreeMap<String, String>,
    cb: BTreeMap<Uuid, Option<String>>, ca: BTreeMap<Uuid, String>, tags: Vec<Uuid>, notes: Vec<String>, stamp: Option<chrono::DateTime<chrono::Utc>>) -> sqlx::Result<(Uuid, usize)> {
    if !created && after.is_empty() && ca.is_empty() && tags.is_empty() && notes.is_empty() { return Ok((id, 2)) }
    // A contact can appear twice in one file: keep the oldest "before" and the newest "after".
    sqlx::query("INSERT INTO import_changes AS x (tenant_id,job_id,contact_id,created,before,after,custom_before,custom_after,tags_added,notes_added,stamp)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,coalesce($11,now()))
        ON CONFLICT (job_id,contact_id) DO UPDATE SET before = excluded.before || x.before, after = x.after || excluded.after,
          custom_before = excluded.custom_before || x.custom_before, custom_after = x.custom_after || excluded.custom_after,
          tags_added = x.tags_added || excluded.tags_added, notes_added = x.notes_added || excluded.notes_added, stamp = greatest(x.stamp, excluded.stamp)")
        .bind(tenant).bind(job).bind(id).bind(created).bind(json!(before)).bind(json!(after)).bind(json!(cb)).bind(json!(ca)).bind(tags).bind(notes).bind(stamp).execute(c).await?;
    Ok((id, if created { 0 } else { 1 }))
}

/// Removes contacts the import created and puts back what it changed. Anything a
/// person has touched since is kept.
pub async fn undo(pool: &PgPool, id: Uuid) -> Res<()> {
    let tenant: Uuid = sqlx::query_scalar("SELECT tenant_id FROM import_jobs WHERE id=$1").bind(id).fetch_one(pool).await?;
    let _lock = lock(pool, tenant).await?;
    let mut c = pool.acquire().await?;
    let mut last = Uuid::nil();
    let mut kept = 0;
    loop {
        let mut tx = c.begin().await?;
        sqlx::query("SELECT set_config('coreswift.importing', 'on', true)").execute(&mut *tx).await?;
        let rows = sqlx::query("SELECT * FROM import_changes WHERE job_id=$1 AND contact_id > $2 ORDER BY contact_id LIMIT 200").bind(id).bind(last).fetch_all(&mut *tx).await?;
        if rows.is_empty() { break }
        for r in &rows {
            let cid: Uuid = r.get("contact_id");
            last = cid;
            let notes: Vec<String> = r.get("notes_added");
            let Some(now) = schema::read_contact(&mut tx, tenant, cid).await? else { done(&mut tx, id, cid).await?; continue };
            if r.get::<bool, _>("created") {
                if schema::used_since(&mut tx, tenant, cid, r.get("stamp"), &notes).await? { kept += 1; continue }
                schema::delete_contact(&mut tx, tenant, cid).await?;
            } else {
                let Json(before): Json<BTreeMap<String, Option<String>>> = r.get("before");
                let Json(after): Json<BTreeMap<String, String>> = r.get("after");
                // Only where the value is still the imported one. Opt-outs stay.
                let back: BTreeMap<_, _> = before.into_iter().filter(|(k, _)| now.get(k) == after.get(k) && after.get(k).map(|s| s.as_str()) != Some(schema::UNSUBSCRIBED)).collect();
                if !back.is_empty() { schema::update_contact(&mut tx, tenant, cid, &back).await?; }
                let Json(cb): Json<BTreeMap<Uuid, Option<String>>> = r.get("custom_before");
                let Json(ca): Json<BTreeMap<Uuid, String>> = r.get("custom_after");
                let cur = schema::read_custom(&mut tx, cid).await?;
                for (f, old) in cb { if cur.get(&f) == ca.get(&f) { schema::write_custom(&mut tx, cid, f, old.as_deref()).await? } }
                schema::remove_tags(&mut tx, cid, &r.get::<Vec<Uuid>, _>("tags_added")).await?;
                schema::remove_notes(&mut tx, tenant, cid, &notes).await?;
            }
            done(&mut tx, id, cid).await?;
        }
        tx.commit().await?;
    }
    let mut tx = c.begin().await?;
    let (f, t): (Vec<Uuid>, Vec<Uuid>) = sqlx::query_as("SELECT created_fields, created_tags FROM import_jobs WHERE id=$1").bind(id).fetch_one(&mut *tx).await?;
    schema::drop_unused(&mut tx, tenant, &f, &t).await?;
    sqlx::query("UPDATE import_jobs SET status='undone', undo_kept=$2, file=NULL, error=NULL WHERE id=$1").bind(id).bind(kept).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
async fn done(c: &mut PgConnection, job: Uuid, contact: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM import_changes WHERE job_id=$1 AND contact_id=$2").bind(job).bind(contact).execute(c).await.map(|_| ())
}
