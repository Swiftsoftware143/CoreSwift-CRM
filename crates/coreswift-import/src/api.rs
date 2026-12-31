//! HTTP routes. Every query is limited to the signed-in account.
use crate::{engine, file, mapping::{self, Action, Column, Settings}, schema};
use axum::{extract::{DefaultBodyLimit, FromRequestParts, Multipart, Path, State}, http::{header, request::Parts, StatusCode},
    response::{Html, IntoResponse, Response}, routing::{get, post, put}, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as J, PgPool, Row};
use uuid::Uuid;

/// CoreSwift's own login middleware must put this into the request:
///     req.extensions_mut().insert(coreswift_import::Account { tenant_id, user_id });
/// Without it every route answers 401.
#[derive(Clone, Copy)]
pub struct Account { pub tenant_id: Uuid, pub user_id: Option<Uuid> }
#[async_trait::async_trait]
impl<S: Send + Sync> FromRequestParts<S> for Account {
    type Rejection = ApiErr;
    async fn from_request_parts(p: &mut Parts, _: &S) -> Result<Self, ApiErr> {
        p.extensions.get::<Account>().copied().ok_or(ApiErr(StatusCode::UNAUTHORIZED, "Please sign in again.".into()))
    }
}

pub struct ApiErr(StatusCode, String);
impl IntoResponse for ApiErr { fn into_response(self) -> Response { (self.0, Json(json!({ "error": self.1 }))).into_response() } }
impl From<sqlx::Error> for ApiErr { fn from(e: sqlx::Error) -> Self { oops(e) } }
fn oops(e: impl std::fmt::Display) -> ApiErr { tracing::error!(error = %e, "import api"); ApiErr(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong on our side. Please try again.".into()) }
fn bad(m: impl Into<String>) -> ApiErr { ApiErr(StatusCode::BAD_REQUEST, m.into()) }
fn conflict(m: &str) -> ApiErr { ApiErr(StatusCode::CONFLICT, m.into()) }
type R = Result<Json<Value>, ApiErr>;

/// The wizard's own page. The host serves it at `/import` WITHOUT a login (it holds no data);
/// every call it makes goes to `/api/imports` with the signed-in session's bearer token.
pub const WIZARD_HTML: &str = include_str!("wizard.html");

pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/api/imports", get(list).post(upload))
        // The same upload as JSON (base64 file): the door an API key or the MCP tool can call —
        // a browser's multipart form is not something a JSON tool can send.
        .route("/api/imports/upload", post(upload_json))
        .route("/api/imports/:id", get(status).delete(discard))
        .route("/api/imports/:id/mapping", put(set_mapping))
        .route("/api/imports/:id/start", post(start))
        .route("/api/imports/:id/undo", post(undo))
        .route("/api/imports/:id/release", post(release))
        .route("/api/imports/:id/issues.csv", get(issues))
        .layer(DefaultBodyLimit::max(file::MAX_BYTES + 64 * 1024))
        .with_state(pool)
}

async fn upload(State(pool): State<PgPool>, a: Account, mut form: Multipart) -> R {
    let (mut platform, mut name, mut bytes) = ("other".to_string(), String::new(), None);
    let big = |_| bad("That file is over 25 MB. Split it into smaller exports.");
    while let Some(f) = form.next_field().await.map_err(big)? {
        match f.name() {
            Some("platform") => platform = f.text().await.map_err(big)?,
            Some("file") => { name = f.file_name().unwrap_or("upload.csv").chars().take(200).collect(); bytes = Some(f.bytes().await.map_err(big)?.to_vec()) }
            _ => {}
        }
    }
    let bytes = bytes.ok_or_else(|| bad("Choose a file first."))?;
    store(pool, a, platform, name, bytes).await
}

#[derive(Deserialize)]
struct JsonUpload { platform: String, filename: String, content_base64: String }

/// POST /api/imports/upload — the same upload as JSON, for an API key or the MCP tool.
async fn upload_json(State(pool): State<PgPool>, a: Account, Json(b): Json<JsonUpload>) -> R {
    let bytes = decode_base64(&b.content_base64).map_err(|_| bad("content_base64 must be standard base64."))?;
    let name: String = b.filename.chars().take(200).collect();
    store(pool, a, b.platform, name, bytes).await
}

/// Minimal standard-base64 decoder (padded, no whitespace) so the crate needs no extra dependency.
fn decode_base64(s: &str) -> Result<Vec<u8>, ()> {
    let v: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(v.len() / 4 * 3);
    let val = |c: u8| -> Result<u32, ()> {
        match c {
            b'A'..=b'Z' => Ok((c - b'A') as u32),
            b'a'..=b'z' => Ok((c - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((c - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(()),
        }
    };
    let mut i = 0;
    while i < v.len() {
        if i + 4 > v.len() { return Err(()) }
        let pad = v[i + 2..i + 4].iter().filter(|&&c| c == b'=').count();
        let a = val(v[i])?;
        let b = val(v[i + 1])?;
        let c = if v[i + 2] == b'=' { 0 } else { val(v[i + 2])? };
        let d = if v[i + 3] == b'=' { 0 } else { val(v[i + 3])? };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push((n >> 16) as u8);
        if pad < 2 { out.push((n >> 8) as u8) }
        if pad < 1 { out.push(n as u8) }
        i += 4;
    }
    Ok(out)
}

async fn store(pool: PgPool, a: Account, platform: String, name: String, bytes: Vec<u8>) -> R {
    if bytes.len() > file::MAX_BYTES { return Err(bad("That file is over 25 MB. Split it into smaller exports.")) }
    let nice = mapping::PLATFORMS.iter().find(|p| p.0 == platform.as_str()).ok_or_else(|| bad("Unknown platform."))?.1;
    let (n, b) = (name.clone(), bytes.clone());
    let table = tokio::task::spawn_blocking(move || file::read(&n, &b)).await.map_err(oops)?.map_err(bad)?;
    let mut c = pool.acquire().await?;
    let existing = schema::custom_fields(&mut c, a.tenant_id).await?;
    let plan = mapping::auto_map(&table, &existing);
    let settings = Settings { tag: if platform == "other" { "Imported".into() } else { format!("Imported from {nice}") }, ..Default::default() };
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO import_jobs (id,tenant_id,user_id,platform,filename,file,plan,settings,total_rows) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)")
        .bind(id).bind(a.tenant_id).bind(a.user_id).bind(&platform).bind(&name).bind(bytes).bind(J(&plan)).bind(J(&settings)).bind(table.rows.len() as i32)
        .execute(&mut *c).await?;
    let targets: Vec<_> = schema::FIELDS.iter().map(|f| json!({ "field": f.0, "label": f.2 })).chain(mapping::SPECIAL.iter().map(|f| json!({ "field": f.0, "label": f.1 }))).collect();
    let custom: Vec<_> = existing.iter().map(|e| json!({ "id": e.id, "label": e.label, "kind": e.kind })).collect();
    Ok(Json(json!({ "id": id, "rows": table.rows.len(), "columns": plan, "settings": settings, "targets": targets, "custom_fields": custom })))
}

#[derive(Deserialize)]
struct Choice { index: usize, action: Action }
#[derive(Deserialize)]
struct Choices { columns: Vec<Choice>, settings: Settings }

/// Saves the user's choices and answers with the preview. Nothing is imported yet.
async fn set_mapping(State(pool): State<PgPool>, a: Account, Path(id): Path<Uuid>, Json(b): Json<Choices>) -> R {
    if !["fill_blanks", "overwrite", "skip"].contains(&b.settings.duplicates.as_str()) { return Err(bad("Choose what to do with duplicates.")) }
    if b.settings.tag.chars().count() > 80 || b.settings.tag.contains([',', ';']) { return Err(bad("Use a shorter tag, with no commas.")) }
    let mut c = pool.acquire().await?;
    let r: Option<J<Vec<Column>>> = sqlx::query_scalar("SELECT plan FROM import_jobs WHERE id=$1 AND tenant_id=$2 AND status='mapping'").bind(id).bind(a.tenant_id).fetch_optional(&mut *c).await?;
    let J(mut plan) = r.ok_or_else(|| conflict("This import has already started or was removed."))?;
    let existing = schema::custom_fields(&mut c, a.tenant_id).await?;
    let ch: Vec<_> = b.columns.into_iter().map(|c| (c.index, c.action)).collect();
    mapping::apply_choices(&mut plan, &ch, &existing).map_err(bad)?;
    sqlx::query("UPDATE import_jobs SET plan=$3, settings=$4 WHERE id=$1 AND tenant_id=$2 AND status='mapping'").bind(id).bind(a.tenant_id).bind(J(&plan)).bind(J(&b.settings)).execute(&mut *c).await?;
    drop(c);
    Ok(Json(engine::preview(&pool, id).await.map_err(oops)?))
}

async fn start(State(pool): State<PgPool>, a: Account, Path(id): Path<Uuid>) -> R {
    let n = sqlx::query("UPDATE import_jobs SET status='running', error=NULL WHERE id=$1 AND tenant_id=$2 AND file IS NOT NULL
        AND (status='mapping' OR (status='failed' AND next_row < total_rows AND undo_kept IS NULL))").bind(id).bind(a.tenant_id).execute(&pool).await?.rows_affected();
    if n == 0 { return Err(conflict("This import has already started or was removed.")) }
    engine::spawn_run(pool, id, a.tenant_id);
    Ok(Json(json!({ "ok": true })))
}

async fn undo(State(pool): State<PgPool>, a: Account, Path(id): Path<Uuid>) -> R {
    // file is cleared here so a half-undone import can never be continued forward.
    let n = sqlx::query("UPDATE import_jobs SET status='undoing', file=NULL, error=NULL WHERE id=$1 AND tenant_id=$2 AND status IN ('done','failed')").bind(id).bind(a.tenant_id).execute(&pool).await?.rows_affected();
    if n == 0 { return Err(conflict("There is nothing to undo.")) }
    engine::spawn_undo(pool, id, a.tenant_id);
    Ok(Json(json!({ "ok": true })))
}

/// Lets automations treat these contacts like any others from now on.
async fn release(State(pool): State<PgPool>, a: Account, Path(id): Path<Uuid>) -> R {
    let n = sqlx::query("UPDATE import_jobs SET hold=false WHERE id=$1 AND tenant_id=$2 AND status='done'").bind(id).bind(a.tenant_id).execute(&pool).await?.rows_affected();
    if n == 0 { return Err(conflict("The import has to finish first.")) }
    Ok(Json(json!({ "ok": true })))
}

async fn discard(State(pool): State<PgPool>, a: Account, Path(id): Path<Uuid>) -> R {
    sqlx::query("DELETE FROM import_jobs WHERE id=$1 AND tenant_id=$2 AND status='mapping'").bind(id).bind(a.tenant_id).execute(&pool).await?;
    Ok(Json(json!({ "ok": true })))
}

const VIEW: &str = "SELECT j.id, platform, filename, status, total_rows, next_row, created_count, updated_count, unchanged_count, skipped_count, hold, error, undo_kept, file IS NOT NULL AS has_file,
    created_at, (SELECT count(*) FROM import_issues i WHERE i.job_id=j.id) AS issues, cardinality(created_fields) AS fields FROM import_jobs j";
fn view(r: &sqlx::postgres::PgRow) -> Value {
    let i = |k: &str| r.get::<i32, _>(k);
    json!({ "id": r.get::<Uuid,_>("id"), "platform": r.get::<String,_>("platform"), "filename": r.get::<String,_>("filename"), "status": r.get::<String,_>("status"),
        "total": i("total_rows"), "done": i("next_row"), "created": i("created_count"), "updated": i("updated_count"), "unchanged": i("unchanged_count"), "skipped": i("skipped_count"),
        "issues": r.get::<i64,_>("issues"), "new_fields": r.get::<Option<i32>,_>("fields"), "hold": r.get::<bool,_>("hold"), "error": r.get::<Option<String>,_>("error"),
        "kept": r.get::<Option<i32>,_>("undo_kept"), "can_continue": r.get::<bool,_>("has_file"), "at": r.get::<chrono::DateTime<chrono::Utc>,_>("created_at") })
}
async fn list(State(pool): State<PgPool>, a: Account) -> R {
    let rows = sqlx::query(&format!("{VIEW} WHERE tenant_id=$1 AND status <> 'mapping' ORDER BY created_at DESC LIMIT 50")).bind(a.tenant_id).fetch_all(&pool).await?;
    Ok(Json(rows.iter().map(view).collect()))
}
async fn status(State(pool): State<PgPool>, a: Account, Path(id): Path<Uuid>) -> R {
    let r = sqlx::query(&format!("{VIEW} WHERE id=$1 AND tenant_id=$2")).bind(id).bind(a.tenant_id).fetch_optional(&pool).await?;
    Ok(Json(view(&r.ok_or(ApiErr(StatusCode::NOT_FOUND, "Import not found.".into()))?)))
}

/// Rows to fix, with the original columns, ready to correct and upload again.
async fn issues(State(pool): State<PgPool>, a: Account, Path(id): Path<Uuid>) -> Result<Response, ApiErr> {
    let plan: Option<J<Vec<Column>>> = sqlx::query_scalar("SELECT plan FROM import_jobs WHERE id=$1 AND tenant_id=$2").bind(id).bind(a.tenant_id).fetch_optional(&pool).await?;
    let J(plan) = plan.ok_or(ApiErr(StatusCode::NOT_FOUND, "Import not found.".into()))?;
    let rows: Vec<(i32, bool, String, J<serde_json::Map<String, Value>>)> = sqlx::query_as("SELECT row_no, skipped, message, raw FROM import_issues WHERE job_id=$1 ORDER BY row_no, id").bind(id).fetch_all(&pool).await?;
    let mut w = csv::Writer::from_writer(vec![]);
    w.write_record(["Row in your file", "Imported?", "What happened"].into_iter().map(String::from).chain(plan.iter().map(|c| safe(&c.header)))).map_err(oops)?;
    for (n, skipped, msg, J(raw)) in rows {
        let cells = plan.iter().map(|c| safe(raw.get(&format!("{}. {}", c.index + 1, c.header)).and_then(|v| v.as_str()).unwrap_or("")));
        w.write_record([n.to_string(), if skipped { "No" } else { "Yes" }.into(), safe(&msg)].into_iter().chain(cells)).map_err(oops)?;
    }
    let body = w.into_inner().map_err(oops)?;
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=\"rows-to-fix.csv\"")], body).into_response())
}
/// Stops a spreadsheet from running an imported value as a formula.
fn safe(v: &str) -> String {
    let harmless = v.len() > 1 && v[1..].chars().all(|c| c.is_ascii_digit() || " .()-".contains(c)) && v.starts_with(['+', '-']);
    if v.starts_with(['=', '+', '-', '@', '\t', '\r']) && !harmless { format!("'{v}") } else { v.into() }
}
