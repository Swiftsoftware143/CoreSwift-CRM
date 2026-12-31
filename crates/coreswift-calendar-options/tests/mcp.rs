//! MCP server at /calendar-options/mcp (CoreSwift mounts the router under /api): handshake, tool list by scope, and booking through tools.

mod common;

use axum::{
    Extension, Router,
    body::Body,
    http::{Request, StatusCode},
};
use common::*;
use coreswift_calendar_options::api;
use coreswift_calendar_options::host::AuthContext;
use coreswift_calendar_options::model::*;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn app(w: &World) -> Router {
    api::owner_router(w.engine.clone())
        .layer(Extension(AuthContext {
            tenant_id: "t1".into(),
            user_id: None,
        }))
        .merge(api::mcp_router(w.engine.clone()))
}

async fn post(
    app: &Router,
    uri: &str,
    key: Option<&str>,
    body: Value,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut b = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(k) = key {
        b = b.header("authorization", format!("Bearer {k}"));
    }
    let res = app
        .clone()
        .oneshot(b.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        headers,
    )
}

async fn new_key(a: &Router, scopes: Value) -> String {
    let (_, v, _) = post(
        a,
        "/calendar-options/api-keys",
        None,
        json!({ "name": "agent", "scopes": scopes }),
    )
    .await;
    v["key"].as_str().unwrap().to_string()
}

async fn call_tool(a: &Router, key: &str, name: &str, args: Value) -> Value {
    let (s, v, _) = post(a, "/calendar-options/mcp", Some(key), json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": name, "arguments": args } })).await;
    assert_eq!(s, StatusCode::OK);
    v["result"].clone()
}

#[tokio::test]
async fn handshake_and_tools_by_scope() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    let a = app(&w);

    let (s, _, h) = post(
        &a,
        "/calendar-options/mcp",
        None,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(h.get("www-authenticate").unwrap(), "Bearer");

    let full = new_key(&a, json!(["read", "book"])).await;
    let read = new_key(&a, json!(["read"])).await;

    let (s, v, h) = post(&a, "/calendar-options/mcp", Some(&full), json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } } })).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(v["result"]["serverInfo"]["name"], "coreswift-calendar");
    assert!(h.get("mcp-session-id").is_some());

    let (s, _, _) = post(
        &a,
        "/calendar-options/mcp",
        Some(&full),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(s, StatusCode::ACCEPTED);

    let (_, v, _) = post(
        &a,
        "/calendar-options/mcp",
        Some(&full),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .await;
    assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 8);
    let (_, v, _) = post(
        &a,
        "/calendar-options/mcp",
        Some(&read),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .await;
    let names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "list_calendars",
            "get_calendar",
            "get_availability",
            "get_booking",
            "list_bookings"
        ]
    );

    // A read key can't book even if it names the tool.
    let r = call_tool(
        &a,
        &read,
        "create_booking",
        json!({ "calendar_id": "c", "starts_at": "2027-01-05T15:00:00Z" }),
    )
    .await;
    assert_eq!(r["isError"], true);
    assert!(w.host.live_bookings().await.is_empty());

    let (_, v, _) = post(
        &a,
        "/calendar-options/mcp",
        Some(&full),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "nope" }),
    )
    .await;
    assert_eq!(v["error"]["code"], -32601);
    let (_, v, _) = post(&a, "/calendar-options/mcp", Some(&full), json!([{ "jsonrpc": "2.0", "id": 4, "method": "ping" }, { "jsonrpc": "2.0", "method": "notifications/initialized" }])).await;
    assert_eq!(
        v.as_array().unwrap().len(),
        1,
        "batch answers requests, not notifications"
    );
}

#[tokio::test]
async fn agent_books_through_tools() {
    let w = world();
    w.host
        .add_calendar("jobs", "t1", CalendarKind::Appointment)
        .await;
    w.host
        .add_calendar("theirs", "t2", CalendarKind::Appointment)
        .await;
    add_staff(
        &w,
        "jobs",
        "fl",
        vec![ServiceArea::States {
            states: vec!["FL".into()],
        }],
    )
    .await;
    let a = app(&w);
    let key = new_key(&a, json!(["read", "book"])).await;

    let r = call_tool(&a, &key, "list_calendars", json!({})).await;
    assert_eq!(
        r["structuredContent"]["calendars"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let r = call_tool(&a, &key, "get_calendar", json!({ "calendar_id": "jobs" })).await;
    assert_eq!(r["structuredContent"]["location_required"], true);
    let r = call_tool(&a, &key, "get_calendar", json!({ "calendar_id": "theirs" })).await;
    assert_eq!(r["isError"], true, "another account's calendar");

    let r = call_tool(&a, &key, "get_availability", json!({ "calendar_id": "jobs", "from": "2027-01-05T14:00:00Z", "days": 1, "state": "FL", "zip": "33101" })).await;
    assert_eq!(r["structuredContent"]["coverage"], "covered", "{r}");
    let first = r["structuredContent"]["times"][0]["starts_at"]
        .as_str()
        .unwrap()
        .to_string();

    let args = json!({ "calendar_id": "jobs", "starts_at": first, "customer": { "name": "Ola", "email": "ola@x.com" }, "location": { "zip": "33101", "state": "FL" }, "idempotency_key": "agent-1" });
    let r = call_tool(&a, &key, "create_booking", args.clone()).await;
    assert_eq!(r["isError"], false, "{r}");
    let id = r["structuredContent"]["booking"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let again = call_tool(&a, &key, "create_booking", args).await;
    assert_eq!(
        again["structuredContent"]["booking"]["id"],
        id.as_str(),
        "retry doesn't book twice"
    );

    let r = call_tool(&a, &key, "list_bookings", json!({ "calendar_id": "jobs", "from": "2027-01-05T00:00:00Z", "to": "2027-01-06T00:00:00Z" })).await;
    assert_eq!(
        r["structuredContent"]["bookings"].as_array().unwrap().len(),
        1
    );

    let r = call_tool(
        &a,
        &key,
        "reschedule_booking",
        json!({ "booking_id": id, "starts_at": "2027-01-05T19:00:00Z" }),
    )
    .await;
    assert_eq!(
        r["structuredContent"]["starts_at"], "2027-01-05T19:00:00Z",
        "{r}"
    );
    let r = call_tool(&a, &key, "cancel_booking", json!({ "booking_id": id })).await;
    assert_eq!(r["structuredContent"]["status"], "cancelled");

    // Errors come back as tool errors the agent can read.
    let r = call_tool(&a, &key, "create_booking", json!({ "calendar_id": "jobs" })).await;
    assert_eq!(r["isError"], true);
    assert!(
        r["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("starts_at is required")
    );
}

#[tokio::test]
async fn mcp_switch_off() {
    let w = world_with(FeatureSwitches {
        mcp: false,
        ..Default::default()
    });
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    let a = app(&w);
    let key = new_key(&a, json!(["read"])).await;
    let (s, _, _) = post(
        &a,
        "/calendar-options/mcp",
        Some(&key),
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}
