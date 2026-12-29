mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use common::*;
use flow_canvas::api::CanvasUser;
use flow_canvas::store::MemoryStore;
use flow_canvas::templates::TemplateLibrary;
use flow_canvas::{Canvas, EngineConfig, Integrations};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

/// Stands in for CoreSwift's auth middleware: reads the tenant from a test header.
fn app() -> Router {
    let crm = FakeCrm::default().with_contact("t1", contact("c1"));
    let canvas = Canvas::new(Arc::new(MemoryStore::new()), Integrations::new(Arc::new(crm)), EngineConfig::default(), TemplateLibrary::builtin().unwrap());
    Router::new()
        .nest("/api/automations", canvas.api_router())
        .nest("/automations/canvas", canvas.ui_router("/api/automations", "/automations/canvas"))
        .layer(axum::middleware::from_fn(|mut req: Request<Body>, next: axum::middleware::Next| async move {
            if let Some(t) = req.headers().get("x-test-tenant").and_then(|v| v.to_str().ok()).map(String::from) {
                let can_edit = req.headers().get("x-test-viewer").is_none();
                req.extensions_mut().insert(CanvasUser { tenant_id: t, user_id: "u1".into(), can_edit, is_admin: true });
            }
            next.run(req).await
        }))
}

async fn call(app: &Router, method: &str, uri: &str, tenant: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(uri).header("content-type", "application/json");
    if let Some(t) = tenant {
        b = b.header("x-test-tenant", t);
    }
    let req = b.body(Body::from(body.map(|v| v.to_string()).unwrap_or_default())).unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn full_api_flow() {
    let app = app();
    let (s, _) = call(&app, "GET", "/api/automations/flows", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    let (s, types) = call(&app, "GET", "/api/automations/node-types", Some("t1"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(types["types"].as_array().unwrap().len(), 30);

    let (s, f) = call(&app, "POST", "/api/automations/flows", Some("t1"), Some(json!({"name": "My flow"}))).await;
    assert_eq!(s, StatusCode::OK);
    let id = f["id"].as_str().unwrap().to_string();

    // Publishing an empty flow is refused with the problems listed.
    let (s, bad) = call(&app, "POST", &format!("/api/automations/flows/{id}/publish"), Some("t1"), None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(bad["report"]["issues"].as_array().unwrap().len() > 0);

    let draft = json!({"nodes": [
        {"id": "t1", "position": {"x": 0, "y": 0}, "config": {"type": "manual"}},
        {"id": "a1", "position": {"x": 0, "y": 150}, "config": {"type": "add_tag", "tag": "vip"}}
    ], "edges": [{"id": "e1", "from": "t1", "port": "next", "to": "a1"}]});
    let (s, saved) = call(&app, "PUT", &format!("/api/automations/flows/{id}"), Some("t1"), Some(json!({"revision": 1, "draft": draft}))).await;
    assert_eq!(s, StatusCode::OK, "{saved}");
    assert_eq!(saved["flow"]["revision"], 2);
    // A stale revision (another tab) is refused.
    let (s, _) = call(&app, "PUT", &format!("/api/automations/flows/{id}"), Some("t1"), Some(json!({"revision": 1, "name": "x"}))).await;
    assert_eq!(s, StatusCode::CONFLICT);

    // Another tenant can't see it.
    let (s, _) = call(&app, "GET", &format!("/api/automations/flows/{id}"), Some("t2"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (s, run) = call(&app, "POST", &format!("/api/automations/flows/{id}/test-run"), Some("t1"), Some(json!({}))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(run["status"], "completed");

    // Can't turn on before publishing.
    let (s, _) = call(&app, "POST", &format!("/api/automations/flows/{id}/enable"), Some("t1"), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, p) = call(&app, "POST", &format!("/api/automations/flows/{id}/publish"), Some("t1"), None).await;
    assert_eq!(s, StatusCode::OK, "{p}");
    assert_eq!(p["flow"]["enabled"], false);
    let (s, on) = call(&app, "POST", &format!("/api/automations/flows/{id}/enable"), Some("t1"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(on["enabled"], true);

    let (s, en) = call(&app, "POST", &format!("/api/automations/flows/{id}/enroll"), Some("t1"), Some(json!({"contact_ids": ["c1", "nobody"]}))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(en["started"], 1);

    let (_, list) = call(&app, "GET", "/api/automations/flows", Some("t1"), None).await;
    assert_eq!(list["flows"].as_array().unwrap().len(), 1);
    let (_, list2) = call(&app, "GET", "/api/automations/flows", Some("t2"), None).await;
    assert_eq!(list2["flows"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn templates_and_profile() {
    let app = app();
    let (s, lib) = call(&app, "GET", "/api/automations/templates", Some("t1"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(lib["categories"].as_array().unwrap().len() >= 6);
    let (_, setup) = call(&app, "GET", "/api/automations/templates/welcome_series", Some("t1"), None).await;
    assert!(setup["to_ask"].as_u64().unwrap() > 3);
    let (s, applied) = call(&app, "POST", "/api/automations/templates/welcome_series/apply", Some("t1"), Some(json!({"answers": {"brand_name": "Sunrise", "redirect_link": "https://sunrise.example.com"}}))).await;
    assert_eq!(s, StatusCode::OK, "{applied}");
    assert_eq!(applied["flow"]["enabled"], false);
    assert_eq!(applied["report"]["ok"], true);
    let (_, setup2) = call(&app, "GET", "/api/automations/templates/review_request", Some("t1"), None).await;
    let brand = setup2["questions"].as_array().unwrap().iter().find(|q| q["key"] == "brand_name").unwrap().clone();
    assert_eq!(brand["saved"], true);
    assert_eq!(brand["prefill"], "Sunrise");

    let (s, _) = call(&app, "POST", "/api/automations/templates/welcome_series/suggest", Some("t1"), Some(json!({"answers": {}}))).await;
    assert_eq!(s, StatusCode::OK, "AI off returns an empty suggestion, not an error");

    let (s, page) = call(&app, "GET", "/automations/canvas", Some("t1"), None).await;
    assert_eq!(s, StatusCode::OK);
    let _ = page;
}

#[tokio::test]
async fn viewers_cannot_edit() {
    let app = app();
    let req = Request::builder()
        .method("POST")
        .uri("/api/automations/flows")
        .header("content-type", "application/json")
        .header("x-test-tenant", "t1")
        .header("x-test-viewer", "1")
        .body(Body::from(json!({"name": "x"}).to_string()))
        .unwrap();
    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}
