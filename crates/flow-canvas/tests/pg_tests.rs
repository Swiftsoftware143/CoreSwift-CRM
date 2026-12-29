//! Runs the main scenarios against Postgres. Skipped unless CANVAS_TEST_DATABASE_URL is set,
//! e.g. CANVAS_TEST_DATABASE_URL=postgres://canvas:canvas@localhost/canvas_test cargo test
#![cfg(feature = "postgres")]

mod common;

use chrono::Duration;
use common::*;
use flow_canvas::engine::*;
use flow_canvas::host::Integrations;
use flow_canvas::model::*;
use flow_canvas::nodes::*;
use flow_canvas::ops;
use flow_canvas::store::FlowStore;
use flow_canvas::store_pg::PgStore;
use std::sync::Arc;

#[tokio::test]
async fn postgres_end_to_end() {
    let Ok(url) = std::env::var("CANVAS_TEST_DATABASE_URL") else {
        eprintln!("skipped: set CANVAS_TEST_DATABASE_URL to run");
        return;
    };
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(4).connect(&url).await.unwrap();
    sqlx::raw_sql("DROP TABLE IF EXISTS canvas_steps, canvas_enrollments, canvas_flow_versions, canvas_flows, canvas_date_runs, canvas_brand_profiles CASCADE").execute(&pool).await.unwrap();
    let store = Arc::new(PgStore::new(pool));
    store.migrate().await.unwrap();
    store.migrate().await.unwrap(); // safe to run twice

    let t = "tenant-pg";
    let crm = FakeCrm::default().with_contact(t, contact("c1"));
    let clock = ManualClock::at(2027, 1, 4, 15);
    let engine = Engine::new(store.clone(), Integrations::new(Arc::new(crm.clone())).with_clock(clock.clone()), EngineConfig::default());

    let mut f = Flow::new(t, "PG flow", "follow_up", Some("u1".into()));
    f.draft = Graph {
        nodes: vec![
            node("t1", NodeKind::TagAdded { tag: "new lead".into() }),
            node("e1", NodeKind::SendEmail { subject: "Hi".into(), body: "Hello {{first_name}}".into(), from_name: None, template_id: None, marketing: false }),
            node("w1", NodeKind::Wait { amount: 2, unit: TimeUnit::Hours }),
            node("a1", NodeKind::AddTag { tag: "nurtured".into() }),
        ],
        edges: vec![edge("t1", "next", "e1"), edge("e1", "next", "w1"), edge("w1", "next", "a1")],
    };
    store.insert_flow(&f).await.unwrap();
    assert!(store.get_flow("other", f.id).await.is_err());
    let stale = f.clone();
    let (f, _) = ops::publish(store.as_ref(), t, f.id, None).await.unwrap();
    assert!(store.save_flow(&stale, stale.revision).await.is_err(), "stale revision refused");
    ops::set_enabled(store.as_ref(), t, f.id, true).await.unwrap();

    let ev = TriggerEvent::TagAdded { contact_id: "c1".into(), tag: "new lead".into() };
    let ids = engine.handle_event(t, &ev).await.unwrap();
    assert_eq!(ids.len(), 1);
    assert!(engine.handle_event(t, &ev).await.unwrap().is_empty(), "one open run per contact");
    engine.tick(10).await.unwrap();
    assert_eq!(crm.emails().len(), 1);

    // Replay after a pretend crash: no second email.
    let mut e = store.get_enrollment(ids[0]).await.unwrap();
    assert_eq!(e.status, EnrollmentStatus::Waiting);
    e.cursor = Some("e1".into());
    e.cursor_visit = 1;
    e.visits = [("t1".to_string(), 1), ("e1".to_string(), 1)].into_iter().collect();
    e.wake_at = None;
    store.update_enrollment(&e).await.unwrap();
    engine.advance(ids[0]).await.unwrap();
    assert_eq!(crm.emails().len(), 1);

    clock.advance(Duration::hours(3));
    engine.tick(10).await.unwrap();
    let e = store.get_enrollment(ids[0]).await.unwrap();
    assert_eq!(e.status, EnrollmentStatus::Completed, "{e:?}");
    assert!(crm.contact_now(t, "c1").has_tag("nurtured"));
    let steps = store.steps_for_enrollment(t, ids[0]).await.unwrap();
    assert_eq!(steps.len(), 4);

    // Brand profile and date runs.
    let mut p = BrandProfile::default();
    p.answers.insert("brand_name".into(), serde_json::json!("PG Co"));
    store.save_brand_profile(t, &p).await.unwrap();
    assert_eq!(store.brand_profile(t).await.unwrap().answers["brand_name"], "PG Co");
    let d = chrono::NaiveDate::from_ymd_opt(2027, 1, 4).unwrap();
    assert!(store.mark_date_run(t, f.id, "t1", d).await.unwrap());
    assert!(!store.mark_date_run(t, f.id, "t1", d).await.unwrap());

    // Delete ends open runs.
    let ids = engine.handle_event(t, &ev).await.unwrap();
    assert!(ids.is_empty(), "no re-entry by default");
    assert_eq!(ops::archive(store.as_ref(), t, f.id).await.unwrap(), 0);
    assert!(store.list_flows(t).await.unwrap().is_empty());
}
