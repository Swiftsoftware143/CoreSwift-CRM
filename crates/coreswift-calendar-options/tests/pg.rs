//! Postgres store checks. Runs only with `--features postgres` and a throwaway database:
//! CALENDAR_TEST_DATABASE_URL=postgres://user@host/db cargo test --features postgres --test pg
//! Never point this at CoreSwift's real database: it empties the add-on's tables.
#![cfg(feature = "postgres")]

mod common;

use std::sync::Arc;

use chrono::Duration;
use common::*;
use coreswift_calendar_options::Engine;
use coreswift_calendar_options::engine::*;
use coreswift_calendar_options::model::*;
use coreswift_calendar_options::pg::PgStore;
use coreswift_calendar_options::store::OptionsStore;
use coreswift_calendar_options::time::Interval;

#[tokio::test]
async fn postgres_store_end_to_end() {
    let Ok(url) = std::env::var("CALENDAR_TEST_DATABASE_URL") else {
        eprintln!("CALENDAR_TEST_DATABASE_URL not set; skipping");
        return;
    };
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(20)
        .connect(&url)
        .await
        .unwrap();
    let store = Arc::new(PgStore::new(pool.clone()));
    store.migrate().await.unwrap();
    store.migrate().await.unwrap(); // running twice is harmless
    sqlx::raw_sql(
        "TRUNCATE cal_options, cal_staff_links, cal_staff, cal_services, cal_staff_claims, cal_rr_state, cal_bookings, cal_series,
         cal_unassigned, cal_idempotency, cal_api_keys, cal_webhooks, cal_webhook_deliveries, cal_feed_tokens",
    )
    .execute(&pool)
    .await
    .unwrap();

    let host = Arc::new(FakeCoreSwift::new(NOW));
    let transport = Arc::new(FakeTransport::default());
    *transport.answer.lock().await = Some(200);
    let engine = Arc::new(Engine::new(
        store.clone(),
        host.clone(),
        FeatureSwitches::default(),
        transport.clone(),
    ));
    let w = World {
        host: host.clone(),
        store: Arc::new(coreswift_calendar_options::memory::InMemoryStore::new()),
        transport,
        engine: engine.clone(),
    };
    host.add_calendar("c", "t1", CalendarKind::Appointment)
        .await;

    for s in ["s1", "s2", "s3"] {
        store
            .upsert_staff(&StaffMember {
                id: s.into(),
                tenant_id: "t1".into(),
                name: s.into(),
                email: None,
                phone: None,
                tz: None,
                weekly_hours: None,
                service_areas: vec![],
                external_ref: None,
                active: true,
                created_at: chrono::Utc::now(),
            })
            .await
            .unwrap();
        store
            .link_staff(&StaffLink {
                calendar_id: "c".into(),
                staff_id: s.into(),
                priority: 100,
                active: true,
            })
            .await
            .unwrap();
    }
    assert_eq!(store.list_calendar_staff("c").await.unwrap().len(), 3);

    // 20 rounds x 50 buyers against the exclusion constraint.
    for round in 0..20 {
        let start = t("2027-01-05T14:00:00Z") + Duration::days(round);
        let mut tasks = vec![];
        for buyer in 0..50 {
            let e = engine.clone();
            tasks.push(tokio::spawn(async move {
                let r = BookRequest {
                    starts_at: Some(start),
                    customer: customer(&format!("{round}-{buyer}@x.com")),
                    ..Default::default()
                };
                e.book("c", r, &Actor::Customer).await
            }));
        }
        let mut ok = 0;
        let mut errors = std::collections::BTreeSet::new();
        for t in tasks {
            match t.await.unwrap() {
                Ok(_) => ok += 1,
                Err(e) => {
                    errors.insert(e.to_string());
                }
            }
        }
        assert_eq!(ok, 3, "round {round}: {errors:?}");
    }
    let overlapping: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cal_staff_claims a JOIN cal_staff_claims b ON a.staff_id = b.staff_id AND a.id < b.id AND a.during && b.during",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(overlapping, 0);

    // Rotation spreads evenly over a day.
    let mut counts = std::collections::HashMap::new();
    for h in 0..6 {
        let s = format!("2027-03-01T{:02}:00:00Z", 14 + h);
        if let BookOutcome::Booked { booking } = engine
            .book(
                "c",
                BookRequest {
                    starts_at: Some(t(&s)),
                    ..Default::default()
                },
                &Actor::Customer,
            )
            .await
            .unwrap()
        {
            *counts.entry(booking.staff_ids[0].clone()).or_insert(0) += 1;
        }
    }
    assert!(counts.values().all(|n| *n == 2), "{counts:?}");

    // Reschedule over its own old time, then cancel frees it.
    let BookOutcome::Booked { booking } = engine
        .book(
            "c",
            BookRequest {
                starts_at: Some(t("2027-03-02T14:00:00Z")),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap()
    else {
        panic!()
    };
    let moved = engine
        .reschedule(
            &booking.id,
            RescheduleRequest {
                starts_at: Some(t("2027-03-02T14:30:00Z")),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap();
    assert_eq!(moved.starts_at, Some(t("2027-03-02T14:30:00Z")));
    engine.cancel(&booking.id).await.unwrap();
    let claims = store
        .staff_claims(
            &["s1".into(), "s2".into(), "s3".into()],
            Interval::new(t("2027-03-02T00:00:00Z"), t("2027-03-03T00:00:00Z")),
            t(NOW),
        )
        .await
        .unwrap();
    assert!(claims.is_empty());

    // Expired holds never block.
    let req = coreswift_calendar_options::model::ClaimRequest {
        staff_id: "s1".into(),
        calendar_id: "c".into(),
        interval: Interval::new(t("2027-04-01T14:00:00Z"), t("2027-04-01T15:00:00Z")),
        slot: 0,
    };
    assert!(matches!(
        store
            .claim(
                std::slice::from_ref(&req),
                t(NOW),
                t(NOW) + Duration::minutes(5)
            )
            .await
            .unwrap(),
        ClaimResult::Held(_)
    ));
    assert!(matches!(
        store
            .claim(
                std::slice::from_ref(&req),
                t(NOW),
                t(NOW) + Duration::minutes(5)
            )
            .await
            .unwrap(),
        ClaimResult::Conflict { .. }
    ));
    assert!(matches!(
        store
            .claim(
                &[req],
                t(NOW) + Duration::minutes(6),
                t(NOW) + Duration::minutes(11)
            )
            .await
            .unwrap(),
        ClaimResult::Held(_)
    ));

    // Series, dispatch, keys, webhooks, feeds round-trip.
    let r = BookRequest {
        starts_at: Some(t("2027-05-04T15:00:00Z")),
        recurrence: Some(Recurrence {
            frequency: FrequencyKind::Weekly,
            every: 1,
            count: Some(4),
            until: None,
        }),
        ..Default::default()
    };
    let BookOutcome::Series { series, booked, .. } =
        engine.book("c", r, &Actor::Customer).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(booked.len(), 4);
    assert_eq!(
        store
            .get_series(series.id)
            .await
            .unwrap()
            .unwrap()
            .booking_ids
            .len(),
        4
    );
    let staff_feed = store
        .bookings_for_staff(
            &booked[0].staff_ids[0],
            Interval::new(t("2027-05-01T00:00:00Z"), t("2027-06-01T00:00:00Z")),
        )
        .await
        .unwrap();
    assert_eq!(staff_feed.len(), 4);

    let key = ApiKey {
        id: uuid::Uuid::new_v4(),
        tenant_id: "t1".into(),
        name: "app".into(),
        prefix: "cswk_abc".into(),
        hash: "h1".into(),
        scopes: vec![Scope::Read],
        created_at: chrono::Utc::now(),
        last_used_at: None,
        revoked_at: None,
    };
    store.put_api_key(&key).await.unwrap();
    assert_eq!(
        store.api_key_by_hash("h1").await.unwrap().unwrap().scopes,
        vec![Scope::Read]
    );

    let hook = WebhookEndpoint {
        id: uuid::Uuid::new_v4(),
        tenant_id: "t1".into(),
        url: "https://hooks.example.com/x".into(),
        secret: "whsec_x".into(),
        events: vec!["*".into()],
        active: true,
        created_at: chrono::Utc::now(),
    };
    store.put_webhook(&hook).await.unwrap();
    engine
        .emit("t1", "booking.created", serde_json::json!({ "n": 1 }))
        .await
        .unwrap();
    assert_eq!(
        store.take_due_deliveries(t(NOW), 10).await.unwrap().len(),
        1
    );
    assert_eq!(
        store.take_due_deliveries(t(NOW), 10).await.unwrap().len(),
        0,
        "leased"
    );
    assert_eq!(engine.process_due_webhooks(10).await.unwrap(), 0);
    let d = store.list_deliveries(hook.id, 10).await.unwrap();
    let delivered = engine.deliver(d[0].clone()).await.unwrap();
    assert_eq!(delivered.status, DeliveryStatus::Delivered);
    assert_eq!(
        store.get_delivery(d[0].id).await.unwrap().unwrap().status,
        DeliveryStatus::Delivered
    );

    let feed = FeedToken {
        id: uuid::Uuid::new_v4(),
        tenant_id: "t1".into(),
        target: FeedTarget::Calendar {
            calendar_id: "c".into(),
        },
        token_hash: "fh".into(),
        created_at: chrono::Utc::now(),
        revoked_at: None,
    };
    store.put_feed(&feed).await.unwrap();
    assert_eq!(
        store.feed_by_hash("fh").await.unwrap().unwrap().target,
        feed.target
    );

    store
        .put_idempotent("t1", "k", &serde_json::json!({ "a": 1 }))
        .await
        .unwrap();
    assert_eq!(
        store.get_idempotent("t1", "k").await.unwrap(),
        Some(serde_json::json!({ "a": 1 }))
    );
    let _ = w;
}
