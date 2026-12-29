//! End-to-end flows against a fake CoreSwift. No network, no database.

mod common;

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{Duration, NaiveDate};
use common::*;
use coreswift_calendar_options::engine::*;
use coreswift_calendar_options::error::CalError;
use coreswift_calendar_options::model::*;
use coreswift_calendar_options::store::OptionsStore;

fn appt(start: &str, email: &str) -> BookRequest {
    BookRequest {
        starts_at: Some(t(start)),
        customer: customer(email),
        ..Default::default()
    }
}

fn booked(o: BookOutcome) -> BookingRecord {
    match o {
        BookOutcome::Booked { booking } => booking,
        other => panic!("expected a booking, got {other:?}"),
    }
}

async fn set_opts(w: &World, cal: &str, f: impl FnOnce(&mut CalendarOptions)) {
    let mut o = w.engine.options(cal).await.unwrap();
    f(&mut o);
    w.store.put_options(&o).await.unwrap();
}

// ---------------------------------------------------------------------------------------------
// Today's behavior stays the same
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn calendar_without_staff_or_services_behaves_like_today() {
    let w = world();
    let mut cal = w
        .host
        .add_calendar("c1", "t1", CalendarKind::Appointment)
        .await;
    cal.weekly_hours =
        coreswift_calendar_options::time::WeeklyHours::every_day("09:00", "11:00").unwrap();
    w.host.calendars.lock().await.insert("c1".into(), cal);
    let a = w
        .engine
        .availability(
            "c1",
            AvailabilityQuery {
                days: Some(14),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap();
    assert_eq!(a.times.len(), 28, "same 28 open times the live check found");
    assert_eq!(a.coverage, Coverage::NotRouted);

    let b = booked(
        w.engine
            .book(
                "c1",
                appt("2027-01-05T14:00:00Z", "a@x.com"),
                &Actor::Customer,
            )
            .await
            .unwrap(),
    );
    assert!(b.staff_ids.is_empty());
    let again = w
        .engine
        .book(
            "c1",
            appt("2027-01-05T14:00:00Z", "b@x.com"),
            &Actor::Customer,
        )
        .await;
    assert!(
        matches!(again, Err(CalError::Conflict(_))),
        "CoreSwift's own clash check still runs"
    );
}

#[tokio::test]
async fn existing_error_messages_are_kept() {
    let w = world();
    w.host
        .add_calendar("ap", "t1", CalendarKind::Appointment)
        .await;
    w.host
        .add_calendar("inv", "t1", CalendarKind::Inventory)
        .await;
    w.host
        .add_calendar("dr", "t1", CalendarKind::DateRange)
        .await;
    let e = |r: Result<BookOutcome, CalError>| r.unwrap_err().to_string();
    assert_eq!(
        e(w.engine
            .book("ap", BookRequest::default(), &Actor::Customer)
            .await),
        "starts_at is required"
    );
    assert_eq!(
        e(w.engine
            .book("inv", BookRequest::default(), &Actor::Customer)
            .await),
        "slot_id is required"
    );
    assert_eq!(
        e(w.engine
            .book("dr", BookRequest::default(), &Actor::Customer)
            .await),
        "start_date and end_date are required"
    );
    let long = BookRequest {
        start_date: NaiveDate::from_ymd_opt(2027, 1, 10),
        end_date: NaiveDate::from_ymd_opt(2028, 1, 20),
        ..Default::default()
    };
    assert_eq!(
        e(w.engine.book("dr", long, &Actor::Customer).await),
        "a range must be 1–366 days"
    );
}

// ---------------------------------------------------------------------------------------------
// Round robin
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn round_robin_rotates_evenly() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    for s in ["s1", "s2", "s3"] {
        add_staff(&w, "c", s, vec![]).await;
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for h in 0..6 {
        let start = format!("2027-01-05T{:02}:00:00Z", 14 + h);
        let b = booked(
            w.engine
                .book("c", appt(&start, &format!("c{h}@x.com")), &Actor::Customer)
                .await
                .unwrap(),
        );
        *counts.entry(b.staff_ids[0].clone()).or_default() += 1;
    }
    assert_eq!(counts.values().copied().collect::<Vec<_>>(), vec![2, 2, 2]);
}

#[tokio::test]
async fn round_robin_fills_each_person_once_per_time() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    for s in ["s1", "s2", "s3"] {
        add_staff(&w, "c", s, vec![]).await;
    }
    let a = w
        .engine
        .availability(
            "c",
            AvailabilityQuery {
                from: Some(t("2027-01-05T14:00:00Z")),
                days: Some(1),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap();
    assert_eq!(a.times[0].staff_free, 3);
    assert!(
        a.times[0].staff.is_none(),
        "names hidden unless customers may pick"
    );
    let mut who = vec![];
    for i in 0..3 {
        who.push(
            booked(
                w.engine
                    .book(
                        "c",
                        appt("2027-01-05T14:00:00Z", &format!("{i}@x.com")),
                        &Actor::Customer,
                    )
                    .await
                    .unwrap(),
            )
            .staff_ids[0]
                .clone(),
        );
    }
    who.sort();
    assert_eq!(who, vec!["s1", "s2", "s3"]);
    let fourth = w
        .engine
        .book(
            "c",
            appt("2027-01-05T14:00:00Z", "4@x.com"),
            &Actor::Customer,
        )
        .await;
    assert!(matches!(fourth, Err(CalError::Conflict(_))));
    let a = w
        .engine
        .availability(
            "c",
            AvailabilityQuery {
                from: Some(t("2027-01-05T14:00:00Z")),
                days: Some(1),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap();
    assert_ne!(
        a.times[0].starts_at,
        t("2027-01-05T14:00:00Z"),
        "full time is no longer offered"
    );
}

#[tokio::test]
async fn no_double_booking_under_load_20_rounds_of_50() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    for s in ["s1", "s2", "s3"] {
        add_staff(&w, "c", s, vec![]).await;
    }
    for round in 0..20 {
        let start = t("2027-01-05T14:00:00Z") + Duration::days(round);
        let mut tasks = vec![];
        for buyer in 0..50 {
            let e = w.engine.clone();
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
        for t in tasks {
            if t.await.unwrap().is_ok() {
                ok += 1;
            }
        }
        assert_eq!(ok, 3, "round {round}: exactly one booking per staff member");
    }
    // Nobody holds two bookings at the same time.
    let live = w.host.live_bookings().await;
    let mut seen = std::collections::HashSet::new();
    for b in &live {
        assert!(
            seen.insert((b.staff_ids[0].clone(), b.starts_at)),
            "double booked"
        );
    }
    assert_eq!(live.len(), 60);
}

#[tokio::test]
async fn staff_busy_on_another_calendar_is_skipped() {
    let w = world();
    w.host
        .add_calendar("a", "t1", CalendarKind::Appointment)
        .await;
    w.host
        .add_calendar("b", "t1", CalendarKind::Appointment)
        .await;
    add_staff(&w, "a", "s1", vec![]).await;
    w.store
        .link_staff(&StaffLink {
            calendar_id: "b".into(),
            staff_id: "s1".into(),
            priority: 100,
            active: true,
        })
        .await
        .unwrap();
    add_staff(&w, "b", "s2", vec![]).await;
    booked(
        w.engine
            .book(
                "a",
                appt("2027-01-05T15:00:00Z", "a@x.com"),
                &Actor::Customer,
            )
            .await
            .unwrap(),
    );
    let b = booked(
        w.engine
            .book(
                "b",
                appt("2027-01-05T15:00:00Z", "b@x.com"),
                &Actor::Customer,
            )
            .await
            .unwrap(),
    );
    assert_eq!(b.staff_ids, vec!["s2"]);
}

#[tokio::test]
async fn priority_strategy_and_customer_pick() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    add_staff(&w, "c", "s1", vec![]).await;
    add_staff(&w, "c", "s2", vec![]).await;
    w.store
        .link_staff(&StaffLink {
            calendar_id: "c".into(),
            staff_id: "s2".into(),
            priority: 1,
            active: true,
        })
        .await
        .unwrap();
    set_opts(&w, "c", |o| {
        o.assignment = Assignment::RoundRobin {
            strategy: RrStrategy::Priority,
        }
    })
    .await;
    let b = booked(
        w.engine
            .book(
                "c",
                appt("2027-01-05T15:00:00Z", "a@x.com"),
                &Actor::Customer,
            )
            .await
            .unwrap(),
    );
    assert_eq!(b.staff_ids, vec!["s2"], "priority 1 goes first");

    let mut r = appt("2027-01-05T16:00:00Z", "b@x.com");
    r.staff_id = Some("s1".into());
    assert!(
        w.engine
            .book("c", r.clone(), &Actor::Customer)
            .await
            .is_err(),
        "picking is off by default"
    );
    set_opts(&w, "c", |o| o.customer_can_pick_staff = true).await;
    assert_eq!(
        booked(w.engine.book("c", r, &Actor::Customer).await.unwrap()).staff_ids,
        vec!["s1"]
    );
}

// ---------------------------------------------------------------------------------------------
// Collective
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn collective_needs_everyone_free() {
    let w = world();
    w.host
        .add_calendar("team", "t1", CalendarKind::Appointment)
        .await;
    w.host
        .add_calendar("solo", "t1", CalendarKind::Appointment)
        .await;
    add_staff(&w, "team", "owner", vec![]).await;
    add_staff(&w, "team", "tech", vec![]).await;
    add_staff(&w, "solo", "tech", vec![]).await;
    set_opts(&w, "team", |o| {
        o.assignment = Assignment::Collective {
            required_staff_ids: vec![],
        }
    })
    .await;

    // The tech is busy at 15:00 on another calendar.
    booked(
        w.engine
            .book(
                "solo",
                appt("2027-01-05T15:00:00Z", "x@x.com"),
                &Actor::Customer,
            )
            .await
            .unwrap(),
    );
    let a = w
        .engine
        .availability(
            "team",
            AvailabilityQuery {
                from: Some(t("2027-01-05T14:00:00Z")),
                days: Some(1),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap();
    assert!(
        a.times
            .iter()
            .all(|o| o.starts_at != t("2027-01-05T15:00:00Z"))
    );
    assert!(
        a.times
            .iter()
            .any(|o| o.starts_at == t("2027-01-05T14:00:00Z"))
    );
    assert!(
        w.engine
            .book(
                "team",
                appt("2027-01-05T15:00:00Z", "y@x.com"),
                &Actor::Customer
            )
            .await
            .is_err()
    );

    let b = booked(
        w.engine
            .book(
                "team",
                appt("2027-01-05T16:00:00Z", "y@x.com"),
                &Actor::Customer,
            )
            .await
            .unwrap(),
    );
    assert_eq!(b.staff_ids.len(), 2);
    // Both are now busy at 16:00 everywhere.
    assert!(
        w.engine
            .book(
                "solo",
                appt("2027-01-05T16:00:00Z", "z@x.com"),
                &Actor::Customer
            )
            .await
            .is_err()
    );
}

// ---------------------------------------------------------------------------------------------
// Service menu and buffers
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn service_menu_lengths_prices_and_buffers() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    add_staff(&w, "c", "s1", vec![]).await;
    for (id, mins, price, after) in [("quick", 30, 4_000, 0), ("deep", 90, 15_000, 30)] {
        w.store
            .upsert_service(&Service {
                id: id.into(),
                calendar_id: "c".into(),
                name: id.into(),
                description: None,
                duration_minutes: Some(mins),
                price_cents: Some(price),
                per_day_price_cents: None,
                buffer_before_minutes: 0,
                buffer_after_minutes: after,
                staff_ids: vec![],
                active: true,
                sort_order: 0,
            })
            .await
            .unwrap();
    }
    let err = w
        .engine
        .book(
            "c",
            appt("2027-01-05T14:00:00Z", "a@x.com"),
            &Actor::Customer,
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("service_id is required"));

    let q = |svc: &str| AvailabilityQuery {
        from: Some(t("2027-01-05T14:00:00Z")),
        to: Some(t("2027-01-05T22:00:00Z")),
        service_id: Some(svc.into()),
        ..Default::default()
    };
    assert_eq!(
        w.engine
            .availability("c", q("quick"), &Actor::Customer)
            .await
            .unwrap()
            .times
            .len(),
        16
    );
    let deep = w
        .engine
        .availability("c", q("deep"), &Actor::Customer)
        .await
        .unwrap();
    assert_eq!(deep.times.len(), 5);
    assert_eq!(deep.price_cents, Some(15_000));

    let mut r = appt("2027-01-05T14:00:00Z", "a@x.com");
    r.service_id = Some("deep".into());
    let b = booked(w.engine.book("c", r, &Actor::Customer).await.unwrap());
    assert_eq!(b.ends_at, Some(t("2027-01-05T15:30:00Z")));
    assert_eq!(b.price_cents, 15_000);
    // The 30-minute clean-up after it blocks 15:30.
    let mut r = appt("2027-01-05T15:30:00Z", "b@x.com");
    r.service_id = Some("quick".into());
    assert!(
        w.engine
            .book("c", r.clone(), &Actor::Customer)
            .await
            .is_err()
    );
    r.starts_at = Some(t("2027-01-05T16:00:00Z"));
    assert!(w.engine.book("c", r, &Actor::Customer).await.is_ok());
}

// ---------------------------------------------------------------------------------------------
// Recurring
// ---------------------------------------------------------------------------------------------

fn weekly(n: u32) -> Option<Recurrence> {
    Some(Recurrence {
        frequency: FrequencyKind::Weekly,
        every: 1,
        count: Some(n),
        until: None,
    })
}

#[tokio::test]
async fn weekly_series_keeps_the_same_tech() {
    let w = world();
    w.host
        .add_calendar("pool", "t1", CalendarKind::Appointment)
        .await;
    add_staff(&w, "pool", "s1", vec![]).await;
    add_staff(&w, "pool", "s2", vec![]).await;
    // s1 is busy on the 3rd Tuesday, so the whole series goes to s2.
    let mut blocker = appt("2027-01-19T15:00:00Z", "x@x.com");
    blocker.staff_id = Some("s1".into());
    booked(w.engine.book("pool", blocker, &Actor::Owner).await.unwrap());

    let mut r = appt("2027-01-05T15:00:00Z", "pool@x.com");
    r.recurrence = weekly(4);
    match w.engine.book("pool", r, &Actor::Customer).await.unwrap() {
        BookOutcome::Series {
            booked,
            skipped,
            series,
        } => {
            assert_eq!(booked.len(), 4);
            assert!(skipped.is_empty());
            assert!(booked.iter().all(|b| b.staff_ids == vec!["s2"]));
            assert!(booked.iter().all(|b| b.series_id == Some(series.id)));
        }
        o => panic!("{o:?}"),
    }
}

#[tokio::test]
async fn series_all_or_nothing_and_skip_conflicts() {
    let w = world();
    w.host
        .add_calendar("bins", "t1", CalendarKind::Appointment)
        .await;
    add_staff(&w, "bins", "s1", vec![]).await;
    let mut blocker = appt("2027-01-19T15:00:00Z", "x@x.com");
    blocker.staff_id = Some("s1".into());
    booked(w.engine.book("bins", blocker, &Actor::Owner).await.unwrap());

    let mut r = appt("2027-01-05T15:00:00Z", "bins@x.com");
    r.recurrence = weekly(4);
    let err = w
        .engine
        .book("bins", r.clone(), &Actor::Customer)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no visits were booked"), "{err}");
    assert_eq!(w.host.live_bookings().await.len(), 1, "nothing left behind");

    set_opts(&w, "bins", |o| {
        o.recurring.policy = SeriesPolicy::SkipConflicts
    })
    .await;
    match w.engine.book("bins", r, &Actor::Customer).await.unwrap() {
        BookOutcome::Series {
            booked, skipped, ..
        } => {
            assert_eq!(booked.len(), 3);
            assert_eq!(skipped.len(), 1);
            assert_eq!(skipped[0].starts_at, t("2027-01-19T15:00:00Z"));
        }
        o => panic!("{o:?}"),
    }
}

#[tokio::test]
async fn cancelling_a_series_frees_future_visits() {
    let w = world();
    w.host
        .add_calendar("pets", "t1", CalendarKind::Appointment)
        .await;
    add_staff(&w, "pets", "s1", vec![]).await;
    let mut r = appt("2027-01-05T15:00:00Z", "dog@x.com");
    r.recurrence = Some(Recurrence {
        frequency: FrequencyKind::MonthlyDate,
        every: 1,
        count: Some(3),
        until: None,
    });
    let BookOutcome::Series { series, .. } =
        w.engine.book("pets", r, &Actor::Customer).await.unwrap()
    else {
        panic!()
    };
    w.engine.cancel_series(series.id).await.unwrap();
    assert!(w.host.live_bookings().await.is_empty());
    assert!(
        w.engine
            .book(
                "pets",
                appt("2027-02-05T15:00:00Z", "cat@x.com"),
                &Actor::Customer
            )
            .await
            .is_ok()
    );
}

// ---------------------------------------------------------------------------------------------
// Group seats on capacity slots (no oversell)
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn group_seats_and_no_oversell() {
    let w = world();
    w.host
        .add_calendar("class", "t1", CalendarKind::Inventory)
        .await;
    w.host
        .add_slot("yoga", "class", "2027-01-06T15:00:00Z", 20, 2_500)
        .await;
    let r = |seats: u32, i: u32| BookRequest {
        slot_id: Some("yoga".into()),
        seats: Some(seats),
        customer: customer(&format!("{i}@x.com")),
        ..Default::default()
    };

    let b = booked(
        w.engine
            .book("class", r(4, 0), &Actor::Customer)
            .await
            .unwrap(),
    );
    assert_eq!((b.seats, b.price_cents), (4, 10_000));
    assert!(
        w.engine
            .book("class", r(11, 1), &Actor::Customer)
            .await
            .is_err(),
        "over the per-booking max of 10"
    );

    let a = w
        .engine
        .availability(
            "class",
            AvailabilityQuery {
                from: Some(t(NOW)),
                days: Some(7),
                seats: Some(17),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap();
    assert!(a.slots.is_empty(), "16 left, 17 asked");

    // 50 buyers of 3 seats race for the 16 left: exactly 5 get in (15 seats), 1 seat remains.
    let mut tasks = vec![];
    for i in 0..50 {
        let e = w.engine.clone();
        let req = r(3, 100 + i);
        tasks.push(tokio::spawn(async move {
            e.book("class", req, &Actor::Customer).await
        }));
    }
    let mut ok = 0;
    for t in tasks {
        if t.await.unwrap().is_ok() {
            ok += 1;
        }
    }
    assert_eq!(ok, 5);
    assert_eq!(w.host.slots.lock().await["yoga"].remaining, 1);
}

#[tokio::test]
async fn attendee_names_when_asked() {
    let w = world();
    w.host
        .add_calendar("class", "t1", CalendarKind::Inventory)
        .await;
    w.host
        .add_slot("tour", "class", "2027-01-06T15:00:00Z", 10, 1_000)
        .await;
    set_opts(&w, "class", |o| o.seats.collect_attendee_names = true).await;
    let mut r = BookRequest {
        slot_id: Some("tour".into()),
        seats: Some(2),
        attendees: vec!["Ana".into()],
        ..Default::default()
    };
    assert!(
        w.engine
            .book("class", r.clone(), &Actor::Customer)
            .await
            .is_err()
    );
    r.attendees.push("Ben".into());
    assert_eq!(
        booked(w.engine.book("class", r, &Actor::Customer).await.unwrap()).attendees,
        vec!["Ana", "Ben"]
    );
}

// ---------------------------------------------------------------------------------------------
// Date range with staff (pet sitters) and service per-day prices
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn date_range_assigns_sitters_and_prices_per_day() {
    let w = world();
    w.host
        .add_calendar("sit", "t1", CalendarKind::DateRange)
        .await;
    add_staff(&w, "sit", "s1", vec![]).await;
    add_staff(&w, "sit", "s2", vec![]).await;
    let r = |sd: u32, ed: u32, e: &str| BookRequest {
        start_date: NaiveDate::from_ymd_opt(2027, 1, sd),
        end_date: NaiveDate::from_ymd_opt(2027, 1, ed),
        customer: customer(e),
        ..Default::default()
    };
    let a = booked(
        w.engine
            .book("sit", r(10, 12, "a@x.com"), &Actor::Customer)
            .await
            .unwrap(),
    );
    assert_eq!(a.price_cents, 15_000, "3 days at $50");
    let b = booked(
        w.engine
            .book("sit", r(12, 13, "b@x.com"), &Actor::Customer)
            .await
            .unwrap(),
    );
    assert_ne!(
        a.staff_ids, b.staff_ids,
        "overlapping day goes to the other sitter"
    );
    assert!(
        w.engine
            .book("sit", r(11, 12, "c@x.com"), &Actor::Customer)
            .await
            .is_err(),
        "both sitters taken"
    );
    let av = w
        .engine
        .availability(
            "sit",
            AvailabilityQuery {
                from: Some(t("2027-01-09T12:00:00Z")),
                days: Some(6),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap();
    let d12 = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
    assert!(!av.dates.iter().any(|d| d.date == d12));
    assert!(
        av.dates
            .iter()
            .any(|d| d.date == NaiveDate::from_ymd_opt(2027, 1, 14).unwrap() && d.staff_free == 2)
    );
}

// ---------------------------------------------------------------------------------------------
// Countrywide subcontractor dispatch
// ---------------------------------------------------------------------------------------------

async fn dispatch_world() -> World {
    let w = world();
    w.host
        .add_calendar("jobs", "t1", CalendarKind::Appointment)
        .await;
    add_staff(
        &w,
        "jobs",
        "miami",
        vec![ServiceArea::Zips {
            zips: vec!["331*".into()],
        }],
    )
    .await;
    add_staff(
        &w,
        "jobs",
        "broward",
        vec![ServiceArea::Radius {
            lat: 26.1224,
            lon: -80.1373,
            miles: 15.0,
        }],
    )
    .await;
    add_staff(
        &w,
        "jobs",
        "georgia",
        vec![ServiceArea::States {
            states: vec!["GA".into()],
        }],
    )
    .await;
    // The Georgia crew works 8 to 4 Eastern; the LA crew 9 to 5 Pacific.
    add_staff(
        &w,
        "jobs",
        "la",
        vec![ServiceArea::Counties {
            counties: vec![CountyRef {
                state: "CA".into(),
                county: "Los Angeles".into(),
            }],
        }],
    )
    .await;
    let mut la = w.store.get_staff("la").await.unwrap().unwrap();
    la.tz = Some("America/Los_Angeles".parse().unwrap());
    w.store.upsert_staff(&la).await.unwrap();
    w
}

fn at(zip: &str, state: &str, county: &str) -> Option<CustomerLocation> {
    Some(CustomerLocation {
        zip: Some(zip.into()),
        state: Some(state.into()),
        county: Some(county.into()),
        ..Default::default()
    })
}

#[tokio::test]
async fn address_picks_the_covering_subcontractor() {
    let w = dispatch_world().await;
    let mut r = appt("2027-01-05T15:00:00Z", "a@x.com");
    assert!(
        w.engine
            .book("jobs", r.clone(), &Actor::Customer)
            .await
            .unwrap_err()
            .to_string()
            .contains("location is required")
    );

    r.location = at("33139", "FL", "Miami-Dade");
    assert_eq!(
        booked(
            w.engine
                .book("jobs", r.clone(), &Actor::Customer)
                .await
                .unwrap()
        )
        .staff_ids,
        vec!["miami"]
    );
    r.location = at("33301", "FL", "Broward"); // coordinates come from geocode
    assert_eq!(
        booked(
            w.engine
                .book("jobs", r.clone(), &Actor::Customer)
                .await
                .unwrap()
        )
        .staff_ids,
        vec!["broward"]
    );
    r.location = at("30301", "GA", "Fulton");
    assert_eq!(
        booked(w.engine.book("jobs", r, &Actor::Customer).await.unwrap()).staff_ids,
        vec!["georgia"]
    );
}

#[tokio::test]
async fn subcontractor_hours_follow_their_own_time_zone() {
    let w = dispatch_world().await;
    let q = AvailabilityQuery {
        from: Some(t("2027-01-05T08:00:00Z")), // midnight Pacific
        to: Some(t("2027-01-06T08:00:00Z")),
        tz: Some("America/Los_Angeles".into()),
        location: at("90012", "CA", "Los Angeles County"),
        ..Default::default()
    };
    let a = w
        .engine
        .availability("jobs", q, &Actor::Customer)
        .await
        .unwrap();
    assert_eq!(a.coverage, Coverage::Covered);
    // 9:00 Pacific = 17:00 UTC, shown to the customer as 9:00 AM PST.
    assert_eq!(a.times[0].starts_at, t("2027-01-05T17:00:00Z"));
    assert!(
        a.times[0].local.contains("9:00 AM PST"),
        "{}",
        a.times[0].local
    );
    assert_eq!(a.times.len(), 8);
}

#[tokio::test]
async fn no_coverage_becomes_a_dispatch_request_then_assigned() {
    let w = dispatch_world().await;
    let mut r = appt("2027-01-05T15:00:00Z", "tx@x.com");
    r.location = at("75201", "TX", "Dallas");
    let a = w
        .engine
        .availability(
            "jobs",
            AvailabilityQuery {
                location: r.location.clone(),
                days: Some(2),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap();
    assert_eq!(a.coverage, Coverage::NoCoverage);
    assert!(a.request_only && !a.times.is_empty());

    let req = match w.engine.book("jobs", r, &Actor::Customer).await.unwrap() {
        BookOutcome::Requested { request } => request,
        o => panic!("{o:?}"),
    };
    assert_eq!(req.reason, UnassignedReason::NoCoverage);
    assert!(
        w.host.live_bookings().await.is_empty(),
        "nothing booked yet"
    );
    assert_eq!(
        w.store.list_unassigned("jobs", true).await.unwrap().len(),
        1
    );

    // The owner hands it to the Georgia crew by hand.
    let b = w
        .engine
        .assign_unassigned(req.id, "georgia", RescheduleRequest::default())
        .await
        .unwrap();
    assert_eq!(b.staff_ids, vec!["georgia"]);
    assert!(
        w.store
            .list_unassigned("jobs", true)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        w.engine
            .assign_unassigned(req.id, "georgia", RescheduleRequest::default())
            .await
            .is_err(),
        "only once"
    );
}

#[tokio::test]
async fn full_covered_area_can_also_fall_back() {
    let w = dispatch_world().await;
    let mut r = appt("2027-01-05T15:00:00Z", "a@x.com");
    r.location = at("33139", "FL", "Miami-Dade");
    booked(
        w.engine
            .book("jobs", r.clone(), &Actor::Customer)
            .await
            .unwrap(),
    );
    assert!(
        w.engine
            .book("jobs", r.clone(), &Actor::Customer)
            .await
            .is_err(),
        "fallback when full is off by default"
    );
    set_opts(&w, "jobs", |o| o.territory.fallback_when_full = true).await;
    assert!(matches!(
        w.engine.book("jobs", r, &Actor::Customer).await.unwrap(),
        BookOutcome::Requested { .. }
    ));
}

// ---------------------------------------------------------------------------------------------
// Reschedule and cancel
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn reschedule_moves_or_reassigns_and_cancel_frees() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    add_staff(&w, "c", "s1", vec![]).await;
    add_staff(&w, "c", "s2", vec![]).await;
    let a = booked(
        w.engine
            .book(
                "c",
                appt("2027-01-05T14:00:00Z", "a@x.com"),
                &Actor::Customer,
            )
            .await
            .unwrap(),
    );
    let b = booked(
        w.engine
            .book(
                "c",
                appt("2027-01-05T15:00:00Z", "b@x.com"),
                &Actor::Customer,
            )
            .await
            .unwrap(),
    );
    // Moving A 30 minutes later overlaps its own old time: fine.
    let moved = w
        .engine
        .reschedule(
            &a.id,
            RescheduleRequest {
                starts_at: Some(t("2027-01-05T14:30:00Z")),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap();
    assert_eq!(moved.staff_ids, a.staff_ids);
    // Moving B onto A's staff member's time hands B to the other person if they're free.
    let other = w
        .engine
        .reschedule(
            &b.id,
            RescheduleRequest {
                starts_at: Some(t("2027-01-05T14:30:00Z")),
                ..Default::default()
            },
            &Actor::Customer,
        )
        .await
        .unwrap();
    assert_ne!(other.staff_ids, moved.staff_ids);
    // A third booking at 14:30 now has nobody.
    assert!(
        w.engine
            .book(
                "c",
                appt("2027-01-05T14:30:00Z", "c@x.com"),
                &Actor::Customer
            )
            .await
            .is_err()
    );
    w.engine.cancel(&a.id).await.unwrap();
    assert!(
        w.engine
            .book(
                "c",
                appt("2027-01-05T14:30:00Z", "c@x.com"),
                &Actor::Customer
            )
            .await
            .is_ok()
    );
    let evs: Vec<_> = w.host.events.lock().await.iter().map(|e| e.0).collect();
    assert!(evs.contains(&coreswift_calendar_options::host::BookingEvent::Rescheduled));
    assert!(evs.contains(&coreswift_calendar_options::host::BookingEvent::Cancelled));
}

#[tokio::test]
async fn idempotency_key_books_once() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    add_staff(&w, "c", "s1", vec![]).await;
    add_staff(&w, "c", "s2", vec![]).await;
    let mut r = appt("2027-01-05T14:00:00Z", "a@x.com");
    r.idempotency_key = Some("order-77".into());
    let one = w
        .engine
        .book_idempotent("c", r.clone(), &Actor::Customer)
        .await
        .unwrap();
    let two = w
        .engine
        .book_idempotent("c", r, &Actor::Customer)
        .await
        .unwrap();
    assert_eq!(one, two);
    assert_eq!(w.host.live_bookings().await.len(), 1);
}

#[tokio::test]
async fn switched_off_features_refuse_cleanly() {
    let w = world_with(FeatureSwitches {
        recurring: false,
        group_seats: false,
        ..Default::default()
    });
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    w.host
        .add_calendar("inv", "t1", CalendarKind::Inventory)
        .await;
    w.host
        .add_slot("s", "inv", "2027-01-06T15:00:00Z", 10, 100)
        .await;
    let mut r = appt("2027-01-05T14:00:00Z", "a@x.com");
    r.recurrence = weekly(2);
    assert!(matches!(
        w.engine.book("c", r, &Actor::Customer).await,
        Err(CalError::FeatureOff(_))
    ));
    let seats = BookRequest {
        slot_id: Some("s".into()),
        seats: Some(2),
        ..Default::default()
    };
    assert!(matches!(
        w.engine.book("inv", seats, &Actor::Customer).await,
        Err(CalError::FeatureOff(_))
    ));
}

#[tokio::test]
async fn crm_contact_is_matched_for_every_booking() {
    let w = world();
    w.host
        .add_calendar("c", "t1", CalendarKind::Appointment)
        .await;
    booked(
        w.engine
            .book(
                "c",
                appt("2027-01-05T14:00:00Z", "same@x.com"),
                &Actor::Customer,
            )
            .await
            .unwrap(),
    );
    let b = booked(
        w.engine
            .book(
                "c",
                appt("2027-01-05T16:00:00Z", "same@x.com"),
                &Actor::Customer,
            )
            .await
            .unwrap(),
    );
    assert_eq!(b.contact_id.as_deref(), Some("ct_same@x.com"));
    assert_eq!(
        w.host.contacts.lock().await.len(),
        1,
        "matched, not duplicated"
    );
    let _ = Arc::clone(&w.engine);
}
