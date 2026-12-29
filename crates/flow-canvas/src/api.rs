//! REST API for the canvas screen. Mount with `Router::nest("/api/automations", api::router(state))`
//! behind CoreSwift's auth middleware, which must insert a `CanvasUser` into
//! the request extensions (see INSTALL.md).

use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::sync::Arc;
use uuid::Uuid;

use crate::ai::CopySlot;
use crate::engine::{Engine, EngineError};
use crate::import::{import_rules, ImportOptions, LegacyRule};
use crate::model::*;
use crate::ops::{self, OpError};
use crate::store::{FlowStore, StoreError};
use crate::templates::{TemplateError, TemplateLibrary};
use crate::testrun::{test_run, TestRunRequest};

/// Who is calling. CoreSwift's auth middleware inserts this per request.
#[derive(Debug, Clone)]
pub struct CanvasUser {
    pub tenant_id: String,
    pub user_id: String,
    /// May create, edit, publish and switch automations on/off.
    pub can_edit: bool,
    /// May import old rules for the account.
    pub is_admin: bool,
}

// axum 0.7 (this app) — the trait method is a plain fn returning a future, so the impl carries
// #[async_trait] instead of the async-fn-in-trait form axum 0.8 uses (INSTALL.md step 1).
#[async_trait::async_trait]
impl<S: Send + Sync> FromRequestParts<S> for CanvasUser {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        parts.extensions.get::<CanvasUser>().cloned().ok_or(ApiError::Unauthorized)
    }
}

#[derive(Clone)]
pub struct CanvasState {
    pub store: Arc<dyn FlowStore>,
    pub engine: Arc<Engine>,
    pub templates: Arc<TemplateLibrary>,
}

#[derive(Debug)]
pub enum ApiError {
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict(String),
    Bad(String),
    Invalid(Value),
    Internal(String),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (code, body) = match self {
            ApiError::Unauthorized => (StatusCode::UNAUTHORIZED, json!({"error": "Sign in again."})),
            ApiError::Forbidden => (StatusCode::FORBIDDEN, json!({"error": "You can view automations but not change them."})),
            ApiError::NotFound => (StatusCode::NOT_FOUND, json!({"error": "Not found."})),
            ApiError::Conflict(m) => (StatusCode::CONFLICT, json!({"error": m})),
            ApiError::Bad(m) => (StatusCode::BAD_REQUEST, json!({"error": m})),
            ApiError::Invalid(report) => (StatusCode::UNPROCESSABLE_ENTITY, json!({"error": "Fix the marked blocks before publishing.", "report": report})),
            ApiError::Internal(m) => {
                tracing::error!(error = %m, "flow-canvas api error");
                (StatusCode::INTERNAL_SERVER_ERROR, json!({"error": "Something went wrong on our side."}))
            }
        };
        (code, Json(body)).into_response()
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::NotFound => ApiError::NotFound,
            StoreError::Conflict(m) => ApiError::Conflict(format!("This automation was changed in another tab or by someone else ({m}). Reload to see the latest.")),
            StoreError::Backend(m) => ApiError::Internal(m),
        }
    }
}
impl From<OpError> for ApiError {
    fn from(e: OpError) -> Self {
        match e {
            OpError::Store(s) => s.into(),
            OpError::Invalid(r) => ApiError::Invalid(serde_json::to_value(r).unwrap_or_default()),
            OpError::Refused(m) => ApiError::Bad(m),
        }
    }
}
impl From<EngineError> for ApiError {
    fn from(e: EngineError) -> Self {
        match e {
            EngineError::Store(s) => s.into(),
            EngineError::Invalid(m) => ApiError::Bad(m),
            EngineError::Host(h) => ApiError::Bad(h.message),
        }
    }
}
impl From<TemplateError> for ApiError {
    fn from(e: TemplateError) -> Self {
        match e {
            TemplateError::NotFound(_) => ApiError::NotFound,
            other => ApiError::Bad(other.to_string()),
        }
    }
}

type R<T> = Result<Json<T>, ApiError>;

fn editor(u: &CanvasUser) -> Result<(), ApiError> {
    if u.can_edit {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

pub fn router(state: CanvasState) -> Router {
    Router::new()
        .route("/node-types", get(node_types))
        .route("/lookups/:kind", get(lookups))
        .route("/flows", get(list_flows).post(create_flow))
        .route("/flows/:id", get(get_flow).put(save_flow).delete(delete_flow))
        .route("/flows/:id/duplicate", post(duplicate))
        .route("/flows/:id/validate", post(validate_flow))
        .route("/flows/:id/publish", post(publish))
        .route("/flows/:id/enable", post(enable))
        .route("/flows/:id/disable", post(disable))
        .route("/flows/:id/test-run", post(run_test))
        .route("/flows/:id/enroll", post(enroll))
        .route("/flows/:id/versions", get(versions))
        .route("/flows/:id/versions/:version/restore", post(restore))
        .route("/flows/:id/runs", get(runs))
        .route("/runs/:id", get(run_detail))
        .route("/templates", get(templates))
        .route("/templates/:key", get(template_setup))
        .route("/templates/:key/suggest", post(template_suggest))
        .route("/templates/:key/apply", post(template_apply))
        .route("/brand-profile", get(get_profile).put(put_profile))
        .route("/import-legacy", post(import_legacy))
        .with_state(state)
}

async fn node_types(State(s): State<CanvasState>, _u: CanvasUser) -> R<Value> {
    let mut c = crate::nodes::catalog();
    c["ai_available"] = json!(s.engine.int.ai.available());
    Ok(Json(c))
}

#[derive(Deserialize)]
struct LookupQ {
    parent: Option<String>,
}

async fn lookups(State(s): State<CanvasState>, u: CanvasUser, Path(kind): Path<String>, Query(q): Query<LookupQ>) -> R<Value> {
    let k = crate::host::LookupKind::parse(&kind).ok_or(ApiError::NotFound)?;
    let items = s.engine.int.lookup(&u.tenant_id, k, q.parent.as_deref()).await.map_err(|e| ApiError::Bad(e.message))?;
    Ok(Json(json!({ "items": items })))
}

fn summary(f: &Flow) -> Value {
    json!({
        "id": f.id, "name": f.name, "automation_type": f.automation_type, "status": f.status,
        "enabled": f.enabled, "published_version": f.published_version, "blocks": f.draft.nodes.len(),
        "template_key": f.template_key, "imported": f.legacy_rule_id.is_some(), "updated_at": f.updated_at,
    })
}

async fn list_flows(State(s): State<CanvasState>, u: CanvasUser) -> R<Value> {
    let flows = s.store.list_flows(&u.tenant_id).await?;
    Ok(Json(json!({ "flows": flows.iter().map(summary).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
struct CreateBody {
    name: String,
    #[serde(default)]
    automation_type: Option<String>,
    #[serde(default)]
    draft: Option<Graph>,
}

async fn create_flow(State(s): State<CanvasState>, u: CanvasUser, Json(b): Json<CreateBody>) -> R<Flow> {
    editor(&u)?;
    if b.name.trim().is_empty() {
        return Err(ApiError::Bad("Give the automation a name.".into()));
    }
    let mut f = Flow::new(&u.tenant_id, b.name.trim(), b.automation_type.as_deref().unwrap_or("custom"), Some(u.user_id.clone()));
    if let Some(g) = b.draft {
        f.draft = g;
    }
    s.store.insert_flow(&f).await?;
    Ok(Json(f))
}

async fn get_flow(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>) -> R<Value> {
    let f = s.store.get_flow(&u.tenant_id, id).await?;
    let report = ops::check(s.store.as_ref(), &u.tenant_id, &f.draft).await?;
    let changed = match f.published_version {
        Some(v) => s.store.get_version(&u.tenant_id, id, v).await.map(|ver| ver.graph != f.draft || ver.settings != f.settings).unwrap_or(true),
        None => true,
    };
    Ok(Json(json!({ "flow": f, "report": report, "unpublished_changes": changed })))
}

#[derive(Deserialize)]
struct SaveBody {
    revision: i64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    automation_type: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    draft: Option<Graph>,
    #[serde(default)]
    settings: Option<FlowSettings>,
}

/// Saves the draft only. The live version keeps running until the next publish.
async fn save_flow(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>, Json(b): Json<SaveBody>) -> R<Value> {
    editor(&u)?;
    let mut f = s.store.get_flow(&u.tenant_id, id).await?;
    if f.status == FlowStatus::Archived {
        return Err(ApiError::Bad("This automation was deleted.".into()));
    }
    if let Some(n) = b.name.filter(|n| !n.trim().is_empty()) {
        f.name = n.trim().to_string();
    }
    if let Some(t) = b.automation_type {
        f.automation_type = t;
    }
    if let Some(d) = b.description {
        f.description = d;
    }
    if let Some(g) = b.draft {
        if g.nodes.len() > 500 {
            return Err(ApiError::Bad("Too many blocks.".into()));
        }
        f.draft = g;
    }
    if let Some(st) = b.settings {
        f.settings = st;
    }
    let saved = s.store.save_flow(&f, b.revision).await?;
    let report = ops::check(s.store.as_ref(), &u.tenant_id, &saved.draft).await?;
    Ok(Json(json!({ "flow": saved, "report": report })))
}

async fn delete_flow(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>) -> R<Value> {
    editor(&u)?;
    let ended = ops::archive(s.store.as_ref(), &u.tenant_id, id).await?;
    Ok(Json(json!({ "deleted": true, "runs_ended": ended })))
}

async fn duplicate(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>) -> R<Flow> {
    editor(&u)?;
    Ok(Json(ops::duplicate(s.store.as_ref(), &u.tenant_id, id, Some(u.user_id.clone())).await?))
}

async fn validate_flow(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>) -> R<Value> {
    let f = s.store.get_flow(&u.tenant_id, id).await?;
    Ok(Json(serde_json::to_value(ops::check(s.store.as_ref(), &u.tenant_id, &f.draft).await?).unwrap_or_default()))
}

async fn publish(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>) -> R<Value> {
    editor(&u)?;
    let (f, report) = ops::publish(s.store.as_ref(), &u.tenant_id, id, Some(u.user_id.clone())).await?;
    Ok(Json(json!({ "flow": f, "report": report })))
}

async fn enable(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>) -> R<Flow> {
    editor(&u)?;
    Ok(Json(ops::set_enabled(s.store.as_ref(), &u.tenant_id, id, true).await?))
}

async fn disable(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>) -> R<Flow> {
    editor(&u)?;
    Ok(Json(ops::set_enabled(s.store.as_ref(), &u.tenant_id, id, false).await?))
}

async fn run_test(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>, Json(req): Json<TestRunRequest>) -> R<Value> {
    let f = s.store.get_flow(&u.tenant_id, id).await?;
    let report = test_run(&s.engine.int, &u.tenant_id, &f.draft, &f.settings, req).await.map_err(ApiError::Bad)?;
    Ok(Json(serde_json::to_value(report).unwrap_or_default()))
}

#[derive(Deserialize)]
struct EnrollBody {
    contact_ids: Vec<String>,
}

async fn enroll(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>, Json(b): Json<EnrollBody>) -> R<Value> {
    editor(&u)?;
    if b.contact_ids.len() > 1000 {
        return Err(ApiError::Bad("Add up to 1,000 contacts at a time.".into()));
    }
    let ids = s.engine.enroll_manual(&u.tenant_id, id, &b.contact_ids, json!({})).await?;
    Ok(Json(json!({ "started": ids.len(), "run_ids": ids })))
}

async fn versions(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>) -> R<Value> {
    let v = s.store.list_versions(&u.tenant_id, id).await?;
    let list: Vec<Value> = v.iter().map(|v| json!({ "version": v.version, "published_at": v.published_at, "published_by": v.published_by, "blocks": v.graph.nodes.len() })).collect();
    Ok(Json(json!({ "versions": list })))
}

async fn restore(State(s): State<CanvasState>, u: CanvasUser, Path((id, version)): Path<(Uuid, i32)>) -> R<Flow> {
    editor(&u)?;
    Ok(Json(ops::restore_version(s.store.as_ref(), &u.tenant_id, id, version).await?))
}

#[derive(Deserialize)]
struct RunsQ {
    limit: Option<i64>,
}

async fn runs(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>, Query(q): Query<RunsQ>) -> R<Value> {
    s.store.get_flow(&u.tenant_id, id).await?;
    let list = s.store.list_enrollments(&u.tenant_id, id, q.limit.unwrap_or(50).clamp(1, 500)).await?;
    Ok(Json(json!({ "runs": list })))
}

async fn run_detail(State(s): State<CanvasState>, u: CanvasUser, Path(id): Path<Uuid>) -> R<Value> {
    let e = s.store.get_enrollment(id).await?;
    if e.tenant_id != u.tenant_id {
        return Err(ApiError::NotFound);
    }
    let steps = s.store.steps_for_enrollment(&u.tenant_id, id).await?;
    Ok(Json(json!({ "run": e, "steps": steps })))
}

async fn templates(State(s): State<CanvasState>, _u: CanvasUser) -> R<Value> {
    Ok(Json(s.templates.summary()))
}

async fn template_setup(State(s): State<CanvasState>, u: CanvasUser, Path(key): Path<String>) -> R<Value> {
    let t = s.templates.get(&key)?;
    let profile = s.store.brand_profile(&u.tenant_id).await?;
    let mut v = t.setup_view(&profile);
    v["ai_available"] = json!(s.engine.int.ai.available());
    Ok(Json(v))
}

#[derive(Deserialize)]
struct SuggestBody {
    #[serde(default)]
    answers: Map<String, Value>,
    #[serde(default)]
    goal: Option<String>,
}

async fn template_suggest(State(s): State<CanvasState>, u: CanvasUser, Path(key): Path<String>, Json(b): Json<SuggestBody>) -> R<Value> {
    editor(&u)?;
    let t = s.templates.get(&key)?;
    let profile = s.store.brand_profile(&u.tenant_id).await?;
    let req = t.setup_request(&u.tenant_id, &profile, &b.answers, b.goal);
    let sug = s.engine.int.ai.setup_suggest(req).await.map_err(|e| ApiError::Bad(format!("The AI couldn't help just now: {}", e.message)))?;
    Ok(Json(serde_json::to_value(sug).unwrap_or_default()))
}

#[derive(Deserialize)]
struct ApplyBody {
    #[serde(default)]
    answers: Map<String, Value>,
    #[serde(default)]
    copy: Vec<CopySlot>,
}

/// Creates a draft from the template. It is never switched on here.
async fn template_apply(State(s): State<CanvasState>, u: CanvasUser, Path(key): Path<String>, Json(b): Json<ApplyBody>) -> R<Value> {
    editor(&u)?;
    let t = s.templates.get(&key)?;
    let profile = s.store.brand_profile(&u.tenant_id).await?;
    let (flow, new_profile) = t.apply(&u.tenant_id, Some(u.user_id.clone()), &profile, &b.answers, &b.copy)?;
    s.store.insert_flow(&flow).await?;
    s.store.save_brand_profile(&u.tenant_id, &new_profile).await?;
    let report = ops::check(s.store.as_ref(), &u.tenant_id, &flow.draft).await?;
    Ok(Json(json!({ "flow": flow, "report": report })))
}

async fn get_profile(State(s): State<CanvasState>, u: CanvasUser) -> R<BrandProfile> {
    Ok(Json(s.store.brand_profile(&u.tenant_id).await?))
}

async fn put_profile(State(s): State<CanvasState>, u: CanvasUser, Json(mut p): Json<BrandProfile>) -> R<BrandProfile> {
    editor(&u)?;
    p.updated_at = Some(chrono::Utc::now());
    s.store.save_brand_profile(&u.tenant_id, &p).await?;
    Ok(Json(p))
}

#[derive(Deserialize)]
struct ImportBody {
    rules: Vec<LegacyRule>,
    #[serde(default)]
    keep_active: Option<bool>,
}

async fn import_legacy(State(s): State<CanvasState>, u: CanvasUser, Json(b): Json<ImportBody>) -> R<Value> {
    if !u.is_admin {
        return Err(ApiError::Forbidden);
    }
    let opts = ImportOptions { keep_active: b.keep_active.unwrap_or(true) };
    let res = import_rules(s.store.as_ref(), &u.tenant_id, &b.rules, &opts, Some(u.user_id.clone())).await?;
    Ok(Json(json!({ "results": res })))
}
