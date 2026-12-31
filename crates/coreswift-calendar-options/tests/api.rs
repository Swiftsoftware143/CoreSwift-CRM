//! HTTP routes: owner setup, API keys, the /v1 API, webhooks and the iCal feed.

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
use coreswift_calendar_options::store::OptionsStore;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn app(w: &World, tenant: &str) -> Router {
    api::owner_router(w.engine.clone())
        .layer(Extension(AuthContext {
            tenant_id: tenant.into(),
            user_id: Some("u1".into()),
        }))
        .merge(api::widget_router(w.engine.clone()))
        .merge(api::public_api_router(w.engine.clone()))
        .merge(api::feed_router(w.engine.clone()))
}

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, String) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(k) = key {
        b = b.header("authorization", format!("Bearer {k}"));
    }
    let req = match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).to_string();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::Null),
        text,
    )
}

#[tokio::test]
async fn owner_sets_up_staff_services_and_options() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    w.host
        .add_calendar("other", "t2", CalendarKind::Appointment)
        .await;
    let a = app(&w, "t1");

    let (s, v, _) = call(&a, "POST", "/calendar-options/calendars/c/staff", None, Some(json!({
        "name": "Rosa", "tz": "America/Chicago",
        "service_areas": [{ "type": "zips", "zips": ["606*"] }, { "type": "states", "states": ["IN"] }]
    }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["staff"]["id"].as_str().unwrap().starts_with("stf_"));

    let (s, v, _) = call(&a, "POST", "/calendar-options/calendars/c/services", None, Some(json!({
        "name": "Deep clean", "duration_minutes": 90, "price_cents": 15000, "buffer_after_minutes": 15
    }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let (s, v, _) = call(&a, "PUT", "/calendar-options/calendars/c/options", None, Some(json!({
        "assignment": { "mode": "round_robin", "strategy": "least_booked" }, "customer_can_pick_staff": true
    }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        v["recurring"]["allowed"], true,
        "unspecified options keep their on-by-default values"
    );

    let (s, v, _) = call(&a, "GET", "/booking/c/setup", None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["location_required"], true);
    assert_eq!(v["services"][0]["duration_minutes"], 90);
    assert_eq!(v["staff_choice"][0]["name"], "Rosa");

    // Another account's calendar is off limits.
    let (s, _, _) = call(
        &a,
        "GET",
        "/calendar-options/calendars/other/options",
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Bad input is refused with a reason.
    let (s, v, _) = call(
        &a,
        "PUT",
        "/calendar-options/calendars/c/options",
        None,
        Some(json!({ "hold_minutes": 0 })),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains("hold_minutes"));
}

#[tokio::test]
async fn customer_app_books_through_v1_with_an_api_key() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    w.host
        .add_calendar("c2", "t2", CalendarKind::Appointment)
        .await;
    add_staff(
        &w,
        "c",
        "s1",
        vec![ServiceArea::Zips {
            zips: vec!["33101".into()],
        }],
    )
    .await;
    let a = app(&w, "t1");

    let (s, _, _) = call(&a, "GET", "/v1/calendars", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    let (_, v, _) = call(
        &a,
        "POST",
        "/calendar-options/api-keys",
        None,
        Some(json!({ "name": "My app" })),
    )
    .await;
    let key = v["key"].as_str().unwrap().to_string();
    assert!(key.starts_with("cswk_"));
    assert!(
        v["api_key"].get("hash").is_none(),
        "hash never leaves the server"
    );
    let (_, v, _) = call(
        &a,
        "POST",
        "/calendar-options/api-keys",
        None,
        Some(json!({ "name": "Reader", "scopes": ["read"] })),
    )
    .await;
    let read_only = v["key"].as_str().unwrap().to_string();

    let (s, v, _) = call(&a, "GET", "/v1/calendars", Some(&key), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        v["calendars"].as_array().unwrap().len(),
        1,
        "only this account's calendars"
    );
    let (s, _, _) = call(&a, "GET", "/v1/calendars/c2", Some(&key), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (s, v, _) = call(&a, "GET", "/v1/calendars/c/availability?from=2027-01-05T14:00:00Z&days=1&zip=33101&tz=America/New_York", Some(&key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["coverage"], "covered");
    let first = v["times"][0]["starts_at"].as_str().unwrap().to_string();

    let body = json!({ "calendar_id": "c", "starts_at": first, "customer": { "name": "Lee", "email": "lee@x.com" }, "location": { "zip": "33101" } });
    let (s, _, _) = call(
        &a,
        "POST",
        "/v1/bookings",
        Some(&read_only),
        Some(body.clone()),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "read scope can't book");
    let (s, v, _) = call(&a, "POST", "/v1/bookings", Some(&key), Some(body)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["result"], "booked");
    assert_eq!(v["booking"]["contact_id"], "ct_lee@x.com");
    assert!(v["booking"]["source"].as_str().unwrap().starts_with("api:"));
    let id = v["booking"]["id"].as_str().unwrap().to_string();

    let (s, v, _) = call(
        &a,
        "POST",
        &format!("/v1/bookings/{id}/reschedule"),
        Some(&key),
        Some(json!({ "starts_at": "2027-01-05T18:00:00Z" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v, _) = call(
        &a,
        "POST",
        &format!("/v1/bookings/{id}/cancel"),
        Some(&key),
        None,
    )
    .await;
    assert_eq!(
        (s, v["status"].as_str()),
        (StatusCode::OK, Some("cancelled"))
    );

    // Revoked keys stop working.
    let keys = w.store.list_api_keys("t1").await.unwrap();
    let mine = keys.iter().find(|k| k.name == "My app").unwrap();
    let (s, _, _) = call(
        &a,
        "POST",
        &format!("/calendar-options/api-keys/{}/revoke", mine.id),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = call(&a, "GET", "/v1/calendars", Some(&key), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn api_keys_are_rate_limited() {
    let mut w = world();
    let engine = std::sync::Arc::into_inner(w.engine)
        .unwrap()
        .with_rate_limit(3);
    w.engine = std::sync::Arc::new(engine);
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    let a = app(&w, "t1");
    let (_, v, _) = call(
        &a,
        "POST",
        "/calendar-options/api-keys",
        None,
        Some(json!({ "name": "x" })),
    )
    .await;
    let key = v["key"].as_str().unwrap().to_string();
    for _ in 0..3 {
        assert_eq!(
            call(&a, "GET", "/v1/calendars", Some(&key), None).await.0,
            StatusCode::OK
        );
    }
    assert_eq!(
        call(&a, "GET", "/v1/calendars", Some(&key), None).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn webhooks_are_signed_retried_and_logged() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    let a = app(&w, "t1");

    let (s, _, _) = call(
        &a,
        "POST",
        "/calendar-options/webhooks",
        None,
        Some(json!({ "url": "https://10.0.0.8/hook" })),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "private addresses refused"
    );
    let (s, v, _) = call(&a, "POST", "/calendar-options/webhooks", None, Some(json!({ "url": "https://hooks.example.com/cs", "events": ["booking.created", "booking.cancelled"] }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let secret = v["signing_secret"].as_str().unwrap().to_string();
    let hook_id = v["webhook"]["id"].as_str().unwrap().to_string();
    assert!(v["webhook"].get("secret").is_none());

    let (_, v, _) = call(
        &a,
        "POST",
        "/booking/c/book",
        None,
        Some(json!({ "starts_at": "2027-01-05T15:00:00Z", "customer": { "email": "q@x.com" } })),
    )
    .await;
    assert_eq!(v["result"], "booked", "{v}");

    assert_eq!(w.engine.process_due_webhooks(10).await.unwrap(), 1);
    let sent = w.transport.sent.lock().await.clone();
    let (url, headers, body) = &sent[0];
    assert_eq!(url, "https://hooks.example.com/cs");
    let sig = &headers
        .iter()
        .find(|(k, _)| k == "CoreSwift-Signature")
        .unwrap()
        .1;
    assert!(coreswift_calendar_options::webhooks::verify(
        &secret,
        sig,
        body,
        chrono::Utc::now(),
        10_000_000_000
    ));
    let payload: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(payload["type"], "booking.created");
    assert_eq!(payload["data"]["booking"]["customer"]["email"], "q@x.com");

    // The receiving app is down: the delivery waits and retries later, then the log shows it.
    *w.transport.answer.lock().await = Some(503);
    let id = w
        .engine
        .booking(payload["data"]["booking"]["id"].as_str().unwrap())
        .await
        .unwrap()
        .id;
    w.engine.cancel(&id).await.unwrap();
    assert_eq!(w.engine.process_due_webhooks(10).await.unwrap(), 1);
    assert_eq!(
        w.engine.process_due_webhooks(10).await.unwrap(),
        0,
        "not due again for a minute"
    );
    let (_, log, _) = call(
        &a,
        "GET",
        &format!("/calendar-options/webhooks/{hook_id}/deliveries"),
        None,
        None,
    )
    .await;
    let failed = log
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["event_type"] == "booking.cancelled")
        .unwrap();
    assert_eq!(failed["status"], "pending");
    assert_eq!(failed["last_status"], 503);
    assert_eq!(failed["attempts"], 1);

    // Owner presses Retry once the app is back.
    *w.transport.answer.lock().await = Some(200);
    let (_, v, _) = call(
        &a,
        "POST",
        &format!(
            "/calendar-options/webhook-deliveries/{}/retry",
            failed["id"].as_str().unwrap()
        ),
        None,
        None,
    )
    .await;
    assert_eq!(v["status"], "delivered");
}

#[tokio::test]
async fn webhook_delivery_switch_off_sends_nothing() {
    let w = world_with(FeatureSwitches {
        webhook_delivery: false,
        ..Default::default()
    });
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    let a = app(&w, "t1");
    call(
        &a,
        "POST",
        "/calendar-options/webhooks",
        None,
        Some(json!({ "url": "https://hooks.example.com/cs" })),
    )
    .await;
    call(
        &a,
        "POST",
        "/booking/c/book",
        None,
        Some(json!({ "starts_at": "2027-01-05T15:00:00Z" })),
    )
    .await;
    assert_eq!(w.engine.process_due_webhooks(10).await.unwrap(), 0);
    assert!(w.transport.sent.lock().await.is_empty());
}

#[tokio::test]
async fn ical_feed_for_a_calendar_and_a_staff_member() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    add_staff(&w, "c", "s1", vec![]).await;
    let a = app(&w, "t1");
    call(
        &a,
        "POST",
        "/booking/c/book",
        None,
        Some(json!({ "starts_at": "2027-01-05T15:00:00Z", "customer": { "name": "Kim" } })),
    )
    .await;

    let (s, v, _) = call(
        &a,
        "POST",
        "/calendar-options/feeds",
        None,
        Some(json!({ "type": "staff", "staff_id": "s1" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let path = v["path"].as_str().unwrap().to_string();
    // CoreSwift mounts this crate under /api, so the path the API hands out is /api/ical/...;
    // the crate's own router (this test) serves the same token at /ical/...
    assert!(
        path.starts_with("/api/ical/") && path.ends_with(".ics"),
        "{path}"
    );
    let local = path.replacen("/api/ical/", "/ical/", 1);
    let (s, _, text) = call(&a, "GET", &local, None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        text.contains("BEGIN:VEVENT")
            && text.contains("DTSTART:20270105T150000Z")
            && text.contains("Kim"),
        "{text}"
    );

    let fid = v["feed"]["id"].as_str().unwrap();
    call(
        &a,
        "POST",
        &format!("/calendar-options/feeds/{fid}/revoke"),
        None,
        None,
    )
    .await;
    assert_eq!(
        call(&a, "GET", &local, None, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&a, "GET", "/ical/csfeed_guess.ics", None, None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn dispatch_queue_over_http() {
    let w = world();
    w.host
        .add_calendar("jobs", "t1", CalendarKind::Appointment)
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
    add_staff(&w, "jobs", "tx", vec![]).await; // new subcontractor, no area set yet
    let a = app(&w, "t1");
    let (_, v, _) = call(&a, "POST", "/booking/jobs/book", None, Some(json!({
        "starts_at": "2027-01-05T15:00:00Z", "location": { "zip": "75201", "state": "TX" }, "customer": { "name": "Dee" }
    }))).await;
    assert_eq!(v["result"], "requested", "{v}");
    let (_, list, _) = call(
        &a,
        "GET",
        "/calendar-options/calendars/jobs/dispatch",
        None,
        None,
    )
    .await;
    let rid = list[0]["id"].as_str().unwrap().to_string();
    let (s, v, _) = call(
        &a,
        "POST",
        &format!("/calendar-options/dispatch/{rid}/assign"),
        None,
        Some(json!({ "staff_id": "tx", "starts_at": "2027-01-05T16:00:00Z" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["staff_ids"][0], "tx");
    assert_eq!(v["starts_at"], "2027-01-05T16:00:00Z");
}
