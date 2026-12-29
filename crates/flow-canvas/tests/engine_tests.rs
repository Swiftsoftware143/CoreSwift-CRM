mod common;

use chrono::Duration;
use common::*;
use flow_canvas::engine::*;
use flow_canvas::host::*;
use flow_canvas::import::*;
use flow_canvas::model::*;
use flow_canvas::nodes::*;
use flow_canvas::ops;
use flow_canvas::store::{FlowStore, MemoryStore};
use flow_canvas::templates::TemplateLibrary;
use flow_canvas::testrun::{test_run, TestRunRequest};
use flow_canvas::validate::{validate, Severity, ValidateOptions};
use serde_json::{json, Map, Value};
use std::sync::Arc;

const T: &str = "tenant-a";

fn email(subject: &str) -> NodeKind {
    NodeKind::SendEmail { subject: subject.into(), body: "Hi {{first_name|there}}".into(), from_name: None, template_id: None, marketing: false }
}

fn tag_flow() -> Graph {
    Graph {
        nodes: vec![
            node("t1", NodeKind::TagAdded { tag: "new lead".into() }),
            node("e1", email("Welcome")),
            node("w1", NodeKind::Wait { amount: 1, unit: TimeUnit::Days }),
            node("c1", NodeKind::IfElse { mode: MatchMode::All, conditions: vec![Condition::HasTag { tag: "customer".into() }] }),
            node("e2", email("Thanks for buying")),
            node("e3", email("Still thinking?")),
        ],
        edges: vec![edge("t1", "next", "e1"), edge("e1", "next", "w1"), edge("w1", "next", "c1"), edge("c1", "yes", "e2"), edge("c1", "no", "e3")],
    }
}

struct Rig {
    store: Arc<MemoryStore>,
    crm: FakeCrm,
    clock: Arc<ManualClock>,
    engine: Engine,
}

fn rig() -> Rig {
    let store = Arc::new(MemoryStore::new());
    let crm = FakeCrm::default().with_contact(T, contact("c1")).with_contact(T, contact("c2"));
    let clock = ManualClock::at(2027, 1, 4, 15); // a Monday, 10:00 in New York
    let int = Integrations::new(Arc::new(crm.clone())).with_clock(clock.clone());
    let engine = Engine::new(store.clone(), int, EngineConfig::default());
    Rig { store, crm, clock, engine }
}

async fn live_flow(r: &Rig, g: Graph, settings: FlowSettings) -> Flow {
    let mut f = Flow::new(T, "Test", "follow_up", None);
    f.draft = g;
    f.settings = settings;
    r.store.insert_flow(&f).await.unwrap();
    let (f, report) = ops::publish(r.store.as_ref(), T, f.id, None).await.unwrap_or_else(|e| panic!("publish: {e:?}"));
    assert!(report.ok);
    ops::set_enabled(r.store.as_ref(), T, f.id, true).await.unwrap()
}

fn tag_event(c: &str) -> TriggerEvent {
    TriggerEvent::TagAdded { contact_id: c.into(), tag: "New Lead".into() }
}

#[tokio::test]
async fn runs_wait_and_branch() {
    let r = rig();
    live_flow(&r, tag_flow(), FlowSettings::default()).await;
    let ids = r.engine.handle_event(T, &tag_event("c1")).await.unwrap();
    assert_eq!(ids.len(), 1);
    r.engine.tick(10).await.unwrap();
    assert_eq!(r.crm.emails().len(), 1);
    assert_eq!(r.crm.emails()[0].1.body, "Hi Ana");
    let e = r.store.get_enrollment(ids[0]).await.unwrap();
    assert_eq!(e.status, EnrollmentStatus::Waiting);
    assert_eq!(e.cursor.as_deref(), Some("c1"));

    // Not due yet.
    r.engine.tick(10).await.unwrap();
    assert_eq!(r.crm.emails().len(), 1);

    r.clock.advance(Duration::days(1) + Duration::minutes(1));
    r.engine.tick(10).await.unwrap();
    let mails = r.crm.emails();
    assert_eq!(mails.len(), 2);
    assert_eq!(mails[1].1.subject, "Still thinking?");
    let e = r.store.get_enrollment(ids[0]).await.unwrap();
    assert_eq!(e.status, EnrollmentStatus::Completed);
    let steps = r.store.steps_for_enrollment(T, ids[0]).await.unwrap();
    assert_eq!(steps.len(), 5);
    assert!(steps.iter().all(|s| s.outcome == StepOutcome::Ok));
}

#[tokio::test]
async fn nothing_runs_until_published_and_on() {
    let r = rig();
    let mut f = Flow::new(T, "Draft", "custom", None);
    f.draft = tag_flow();
    r.store.insert_flow(&f).await.unwrap();
    assert!(r.engine.handle_event(T, &tag_event("c1")).await.unwrap().is_empty());
    let (f, _) = ops::publish(r.store.as_ref(), T, f.id, None).await.unwrap();
    assert!(!f.enabled, "publishing must not switch it on");
    assert!(r.engine.handle_event(T, &tag_event("c1")).await.unwrap().is_empty());
    ops::set_enabled(r.store.as_ref(), T, f.id, true).await.unwrap();
    assert_eq!(r.engine.handle_event(T, &tag_event("c1")).await.unwrap().len(), 1);
}

#[tokio::test]
async fn feature_switch_off_ignores_events() {
    let mut r = rig();
    live_flow(&r, tag_flow(), FlowSettings::default()).await;
    r.engine.cfg.enabled = false;
    assert!(r.engine.handle_event(T, &tag_event("c1")).await.unwrap().is_empty());
}

#[tokio::test]
async fn replay_never_sends_twice() {
    let r = rig();
    live_flow(&r, tag_flow(), FlowSettings::default()).await;
    let id = r.engine.handle_event(T, &tag_event("c1")).await.unwrap()[0];
    r.engine.tick(10).await.unwrap();
    assert_eq!(r.crm.emails().len(), 1);
    // Pretend the process crashed after sending but before saving the cursor.
    let mut e = r.store.get_enrollment(id).await.unwrap();
    e.cursor = Some("e1".into());
    e.cursor_visit = 1;
    e.status = EnrollmentStatus::Waiting;
    e.wake_at = None;
    r.store.update_enrollment(&e).await.unwrap();
    r.engine.advance(id).await.unwrap();
    assert_eq!(r.crm.emails().len(), 1, "a finished step is reused, not repeated");
}

#[tokio::test]
async fn retries_with_same_key() {
    let r = rig();
    r.crm.s.lock().unwrap().fail_emails = 1;
    live_flow(&r, tag_flow(), FlowSettings::default()).await;
    let id = r.engine.handle_event(T, &tag_event("c1")).await.unwrap()[0];
    r.engine.tick(10).await.unwrap();
    let e = r.store.get_enrollment(id).await.unwrap();
    assert_eq!(e.status, EnrollmentStatus::Waiting);
    assert_eq!(e.attempts, 1);
    assert!(r.crm.emails().is_empty());
    r.clock.advance(Duration::minutes(6));
    r.engine.tick(10).await.unwrap();
    let mails = r.crm.emails();
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0].1.idempotency_key, format!("{id}:e1:1"));
}

#[tokio::test]
async fn message_cap_defers() {
    let r = rig();
    let later = r.clock.now() + Duration::hours(20);
    r.crm.s.lock().unwrap().cap = Some(CapDecision::DeferUntil(later));
    live_flow(&r, tag_flow(), FlowSettings::default()).await;
    let id = r.engine.handle_event(T, &tag_event("c1")).await.unwrap()[0];
    r.engine.tick(10).await.unwrap();
    let e = r.store.get_enrollment(id).await.unwrap();
    assert_eq!(e.status, EnrollmentStatus::Waiting);
    assert_eq!(e.wake_at, Some(later));
    assert_eq!(e.cursor.as_deref(), Some("e1"));
    r.crm.s.lock().unwrap().cap = None;
    r.clock.advance(Duration::hours(21));
    r.engine.tick(10).await.unwrap();
    assert_eq!(r.crm.emails().len(), 1);
}

#[tokio::test]
async fn reentry_rules() {
    let r = rig();
    let g = Graph { nodes: vec![node("t1", NodeKind::TagAdded { tag: "new lead".into() }), node("e1", email("Hi"))], edges: vec![edge("t1", "next", "e1")] };
    live_flow(&r, g.clone(), FlowSettings::default()).await;
    assert_eq!(r.engine.handle_event(T, &tag_event("c1")).await.unwrap().len(), 1);
    r.engine.tick(10).await.unwrap();
    assert!(r.engine.handle_event(T, &tag_event("c1")).await.unwrap().is_empty(), "no re-entry by default");

    let r2 = rig();
    live_flow(&r2, g, FlowSettings { allow_reentry: true, reentry_cooldown_hours: Some(24), ..Default::default() }).await;
    assert_eq!(r2.engine.handle_event(T, &tag_event("c1")).await.unwrap().len(), 1);
    r2.engine.tick(10).await.unwrap();
    assert!(r2.engine.handle_event(T, &tag_event("c1")).await.unwrap().is_empty(), "cooldown");
    r2.clock.advance(Duration::hours(25));
    assert_eq!(r2.engine.handle_event(T, &tag_event("c1")).await.unwrap().len(), 1);
}

#[tokio::test]
async fn exit_tag_and_disable_pause() {
    let r = rig();
    let f = live_flow(&r, tag_flow(), FlowSettings { exit_on_tags: vec!["unsubscribed".into()], ..Default::default() }).await;
    let id = r.engine.handle_event(T, &tag_event("c1")).await.unwrap()[0];
    r.engine.tick(10).await.unwrap();
    // Switched off: the waiting contact pauses.
    ops::set_enabled(r.store.as_ref(), T, f.id, false).await.unwrap();
    r.clock.advance(Duration::days(2));
    assert_eq!(r.engine.tick(10).await.unwrap(), 0);
    ops::set_enabled(r.store.as_ref(), T, f.id, true).await.unwrap();
    r.crm.s.lock().unwrap().contacts.get_mut(&(T.into(), "c1".into())).unwrap().tags.push("unsubscribed".into());
    r.engine.tick(10).await.unwrap();
    let e = r.store.get_enrollment(id).await.unwrap();
    assert_eq!(e.status, EnrollmentStatus::Exited);
    assert_eq!(r.crm.emails().len(), 1);
}

#[tokio::test]
async fn tenants_are_separate() {
    let r = rig();
    let f = live_flow(&r, tag_flow(), FlowSettings::default()).await;
    assert!(r.store.get_flow("tenant-b", f.id).await.is_err());
    assert!(r.engine.handle_event("tenant-b", &tag_event("c1")).await.unwrap().is_empty());
}

#[tokio::test]
async fn branches_answer_number_split_meaning() {
    let r = rig();
    let g = Graph {
        nodes: vec![
            node("t1", NodeKind::FormSubmitted { form_id: None }),
            node(
                "a1",
                NodeKind::AnswerMatch {
                    value_ref: "event.answers.service".into(),
                    options: vec![AnswerOption { port: "clean".into(), label: "Cleaning".into(), matches: vec!["clean".into()], contains: true }],
                },
            ),
            node("n1", NodeKind::NumberCompare { value_ref: "event.answers.budget".into(), op: NumOp::Gte, value: 500.0 }),
            node("m1", NodeKind::Meaning { value_ref: "event.answers.message".into(), question: String::new(), labels: vec![MeaningLabel { port: "ready".into(), label: "Ready".into(), description: String::new() }, MeaningLabel { port: "info".into(), label: "Info".into(), description: String::new() }] }),
            node("big", NodeKind::AddTag { tag: "big job".into() }),
            node("small", NodeKind::AddTag { tag: "small job".into() }),
            node("other", NodeKind::AddTag { tag: "other service".into() }),
            node("u", NodeKind::AddTag { tag: "unsure".into() }),
        ],
        edges: vec![edge("t1", "next", "a1"), edge("a1", "clean", "n1"), edge("a1", "other", "other"), edge("n1", "yes", "m1"), edge("n1", "no", "small"), edge("m1", "unsure", "u"), edge("m1", "ready", "big"), edge("m1", "info", "big")],
    };
    live_flow(&r, g, FlowSettings::default()).await;
    let ev = TriggerEvent::FormSubmitted { contact_id: "c1".into(), form_id: "f1".into(), answers: serde_json::from_value(json!({"service": "Deep Cleaning", "budget": "750", "message": "hi"})).unwrap() };
    r.engine.handle_event(T, &ev).await.unwrap();
    r.engine.tick(10).await.unwrap();
    let c = r.crm.contact_now(T, "c1");
    assert!(c.has_tag("unsure"), "AI is off, so meaning goes to unsure: {:?}", c.tags);
    let ev2 = TriggerEvent::FormSubmitted { contact_id: "c2".into(), form_id: "f1".into(), answers: serde_json::from_value(json!({"service": "Painting"})).unwrap() };
    r.engine.handle_event(T, &ev2).await.unwrap();
    r.engine.tick(10).await.unwrap();
    assert!(r.crm.contact_now(T, "c2").has_tag("other service"));

    let b = vec![SplitBranch { port: "a".into(), label: String::new(), weight: 50 }, SplitBranch { port: "b".into(), label: String::new(), weight: 50 }];
    let mut a = 0;
    for i in 0..1000 {
        if pick_split(&b, &format!("seed{i}")).as_deref() == Some("a") {
            a += 1;
        }
    }
    assert!((400..600).contains(&a), "split is roughly even: {a}");
    assert_eq!(pick_split(&b, "x"), pick_split(&b, "x"), "same seed, same branch");
}

#[tokio::test]
async fn booking_reminder_waits_until_before_start() {
    let r = rig();
    let g = Graph {
        nodes: vec![
            node("t1", NodeKind::Booking { calendar_id: Some("cal1".into()), event: BookingEvent::Booked }),
            node("w1", NodeKind::WaitUntil { value_ref: "event.starts_at".into(), offset_minutes: -1440 }),
            node("e1", NodeKind::SendEmail { subject: "Tomorrow".into(), body: "Book again: {{calendar_link:cal1}}".into(), from_name: None, template_id: None, marketing: false }),
        ],
        edges: vec![edge("t1", "next", "w1"), edge("w1", "next", "e1")],
    };
    live_flow(&r, g, FlowSettings::default()).await;
    let starts = r.clock.now() + Duration::days(3);
    let ev = TriggerEvent::Booking { contact_id: "c1".into(), calendar_id: "cal1".into(), event: BookingEvent::Booked, booking_id: None, starts_at: Some(starts) };
    let id = r.engine.handle_event(T, &ev).await.unwrap()[0];
    r.engine.tick(10).await.unwrap();
    assert_eq!(r.store.get_enrollment(id).await.unwrap().wake_at, Some(starts - Duration::days(1)));
    r.clock.advance(Duration::days(2) + Duration::minutes(1));
    r.engine.tick(10).await.unwrap();
    assert_eq!(r.crm.emails()[0].1.body, "Book again: https://book.example.com/cal1");
}

#[tokio::test]
async fn date_trigger_runs_once_a_day() {
    let r = rig();
    r.crm.s.lock().unwrap().contacts.get_mut(&(T.into(), "c1".into())).unwrap().fields.insert("birthday".into(), json!("1990-01-04"));
    let g = Graph {
        nodes: vec![node("t1", NodeKind::DateReached { field: "birthday".into(), offset_days: 0, at_hour: 9, yearly: true }), node("e1", email("Happy birthday"))],
        edges: vec![edge("t1", "next", "e1")],
    };
    live_flow(&r, g, FlowSettings { allow_reentry: true, ..Default::default() }).await;
    assert_eq!(r.engine.run_date_triggers().await.unwrap(), 1);
    assert_eq!(r.engine.run_date_triggers().await.unwrap(), 0, "once per day");
    r.engine.tick(10).await.unwrap();
    assert_eq!(r.crm.emails().len(), 1);
}

#[test]
fn time_window_next_start() {
    use chrono::TimeZone;
    let tz: chrono_tz::Tz = "America/New_York".parse().unwrap();
    // Saturday 2027-01-09 15:00 UTC = 10:00 New York: outside a Mon-Fri window.
    let sat = chrono::Utc.with_ymd_and_hms(2027, 1, 9, 15, 0, 0).unwrap();
    let next = next_window_start(sat, tz, &[0, 1, 2, 3, 4], "09:00", "17:00").unwrap();
    assert_eq!(next, chrono::Utc.with_ymd_and_hms(2027, 1, 11, 14, 0, 0).unwrap());
    let mon = chrono::Utc.with_ymd_and_hms(2027, 1, 11, 15, 0, 0).unwrap();
    assert!(next_window_start(mon, tz, &[0, 1, 2, 3, 4], "09:00", "17:00").is_none());
}

#[test]
fn validator_catches_problems() {
    let opts = ValidateOptions::default();
    assert!(!validate(&Graph::default(), &opts).ok);

    // Loop without a wait.
    let g = Graph {
        nodes: vec![node("t1", NodeKind::Manual {}), node("a", NodeKind::AddTag { tag: "x".into() }), node("b", NodeKind::RemoveTag { tag: "x".into() })],
        edges: vec![edge("t1", "next", "a"), edge("a", "next", "b"), edge("b", "next", "a")],
    };
    let rep = validate(&g, &opts);
    assert!(rep.issues.iter().any(|i| i.code == "loop_without_wait"));

    // Same loop with a wait is fine.
    let g2 = Graph {
        nodes: vec![node("t1", NodeKind::Manual {}), node("a", NodeKind::AddTag { tag: "x".into() }), node("w", NodeKind::Wait { amount: 1, unit: TimeUnit::Days })],
        edges: vec![edge("t1", "next", "a"), edge("a", "next", "w"), edge("w", "next", "a")],
    };
    assert!(validate(&g2, &opts).ok);

    // Wrong port, private webhook, two lines from one port.
    let g3 = Graph {
        nodes: vec![
            node("t1", NodeKind::Manual {}),
            node("h", NodeKind::Webhook { url: "https://10.0.0.5/hook".into(), method: "POST".into(), body: None }),
            node("i", NodeKind::IfElse { mode: MatchMode::All, conditions: vec![Condition::HasTag { tag: "x".into() }] }),
        ],
        edges: vec![edge("t1", "next", "h"), edge("t1", "next", "i"), edge("i", "maybe", "h")],
    };
    let codes: Vec<String> = validate(&g3, &opts).issues.into_iter().map(|i| i.code).collect();
    for c in ["bad_url", "bad_port", "port_twice"] {
        assert!(codes.contains(&c.to_string()), "{c} in {codes:?}");
    }

    // Never-say is a warning, not an error.
    let ns = vec!["guaranteed".to_string()];
    let g4 = Graph { nodes: vec![node("t1", NodeKind::Manual {}), node("e", NodeKind::SendEmail { subject: "Guaranteed results".into(), body: "x".into(), from_name: None, template_id: None, marketing: false })], edges: vec![edge("t1", "next", "e")] };
    let rep = validate(&g4, &ValidateOptions { never_say: &ns, ..Default::default() });
    assert!(rep.ok);
    assert!(rep.issues.iter().any(|i| i.code == "never_say" && i.severity == Severity::Warning));
}

#[test]
fn merge_fields() {
    use flow_canvas::render::*;
    let c = Contact { id: "1".into(), first_name: None, fields: serde_json::from_value(json!({"city": "Miami"})).unwrap(), ..Default::default() };
    let ctx = json!({"event": {"answers": {"q": "yes"}}, "vars": {"incentive_link": "https://x.example/1"}});
    let links = std::collections::HashMap::from([("cal1".to_string(), "https://book.example/c".to_string())]);
    let out = render("Hi {{first_name|friend}} in {{city}}: {{event.answers.q}} {{incentive_link}} {{calendar_link:cal1}} {{nope}}", &c, &ctx, &links);
    assert_eq!(out, "Hi friend in Miami: yes https://x.example/1 https://book.example/c ");
    assert_eq!(render_json(r#"{"n":"{{first_name|a"b}}"}"#, &c, &ctx, &links), r#"{"n":"a\"b"}"#);
}

fn sample_answers(uses: bool) -> Map<String, Value> {
    serde_json::from_value(json!({
        "brand_name": "Sunrise Dental", "tone": "friendly", "never_say": ["cheap"],
        "redirect_link": "https://sunrise.example.com/offer", "uses_calendar": uses, "calendar_id": "cal1",
        "uses_sms": uses, "uses_incentive": uses, "incentive_campaign_id": "camp1", "review_link": "https://g.example/review",
        "agent_id": if uses { "agent1" } else { "" }, "owner_group_id": if uses { "front-desk" } else { "" },
    }))
    .unwrap()
}

#[test]
fn every_template_builds_a_valid_draft() {
    let lib = TemplateLibrary::builtin().unwrap();
    assert!(lib.templates.len() >= 11);
    for t in &lib.templates {
        for uses in [true, false] {
            let (flow, profile) = t.apply(T, None, &BrandProfile::default(), &sample_answers(uses), &[]).unwrap_or_else(|e| panic!("{} uses={uses}: {e}", t.key));
            assert!(!flow.enabled && flow.status == FlowStatus::Draft, "{} must start as a draft", t.key);
            let rep = validate(&flow.draft, &ValidateOptions::default());
            assert!(rep.ok, "{} uses={uses}: {:?}", t.key, rep.errors().collect::<Vec<_>>());
            let text = serde_json::to_string(&flow.draft).unwrap();
            assert!(!text.contains("[["), "{} left a placeholder: {text}", t.key);
            assert_eq!(profile.answers.get("brand_name"), Some(&json!("Sunrise Dental")));
            if !uses {
                assert!(!text.contains("respondr_message"), "{} kept a text block with texts off", t.key);
            }
        }
    }
}

#[test]
fn setup_asks_only_whats_new() {
    let lib = TemplateLibrary::builtin().unwrap();
    let first = lib.get("welcome_series").unwrap();
    let (_, profile) = first.apply(T, None, &BrandProfile::default(), &sample_answers(false), &[]).unwrap();
    let second = lib.get("review_request").unwrap().setup_view(&profile);
    let saved: Vec<&str> = second["questions"].as_array().unwrap().iter().filter(|q| q["saved"] == json!(true)).map(|q| q["key"].as_str().unwrap()).collect();
    assert!(saved.contains(&"brand_name") && saved.contains(&"tone"), "{saved:?}");
    // Missing required answer is refused with a plain message.
    let err = lib.get("review_request").unwrap().apply(T, None, &BrandProfile::default(), &Map::new(), &[]).unwrap_err();
    assert!(err.to_string().contains("What's the business called?"));
}

#[tokio::test]
async fn import_keeps_old_rules_running() {
    let r = rig();
    let rules: Vec<LegacyRule> = serde_json::from_value(json!([{
        "id": "rule-7", "name": "Tag new leads", "active": true, "automation_type": "follow_up",
        "trigger": {"type": "tag_added", "tag": "new lead"},
        "conditions": [{"kind": "not_has_tag", "tag": "customer"}],
        "actions": [{"action": {"type": "send_email", "subject": "Hello", "body": "Hi"}}, {"delay_minutes": 2880, "action": {"type": "add_tag", "tag": "nurtured"}}]
    }, {
        "id": "rule-8", "name": "Broken", "active": true,
        "trigger": {"type": "tag_added", "tag": "x"}, "actions": [{"action": {"type": "add_tag", "tag": ""}}]
    }]))
    .unwrap();
    let res = import_rules(r.store.as_ref(), T, &rules, &ImportOptions::default(), None).await.unwrap();
    assert_eq!(res[0].state, "published");
    assert!(res[0].enabled);
    assert_eq!(res[1].state, "draft", "an invalid rule stays a draft, so the old rule keeps running");
    let again = import_rules(r.store.as_ref(), T, &rules, &ImportOptions::default(), None).await.unwrap();
    assert!(again[0].already_imported);

    r.engine.handle_event(T, &tag_event("c1")).await.unwrap();
    r.engine.tick(10).await.unwrap();
    assert_eq!(r.crm.emails().len(), 1);
    r.clock.advance(Duration::days(2) + Duration::minutes(1));
    r.engine.tick(10).await.unwrap();
    assert!(r.crm.contact_now(T, "c1").has_tag("nurtured"));
}

#[tokio::test]
async fn test_run_changes_nothing() {
    let r = rig();
    let lib = TemplateLibrary::builtin().unwrap();
    let (flow, _) = lib.get("speed_to_lead").unwrap().apply(T, None, &BrandProfile::default(), &sample_answers(true), &[]).unwrap();
    let mut forced = std::collections::BTreeMap::new();
    forced.insert("n3".to_string(), "ready".to_string());
    let rep = test_run(&r.engine.int, T, &flow.draft, &flow.settings, TestRunRequest { contact_id: Some("c1".into()), forced_ports: forced, ..Default::default() }).await.unwrap();
    assert_eq!(rep.status, EnrollmentStatus::Completed, "{rep:?}");
    assert!(rep.actions.iter().any(|a| a.kind == "send_email"));
    assert!(rep.actions.iter().any(|a| a.kind == "respondr_message"));
    assert!(rep.actions.iter().any(|a| a.kind == "create_task"));
    assert!(r.crm.emails().is_empty(), "nothing really sent");
    assert!(r.crm.s.lock().unwrap().tasks.is_empty());
    assert!(r.crm.contact_now(T, "c1").owner_id.is_none(), "real contact untouched");

    // Waits are skipped forward.
    let (welcome, _) = lib.get("welcome_series").unwrap().apply(T, None, &BrandProfile::default(), &sample_answers(false), &[]).unwrap();
    let rep = test_run(&r.engine.int, T, &welcome.draft, &welcome.settings, TestRunRequest::default()).await.unwrap();
    assert_eq!(rep.status, EnrollmentStatus::Completed, "{rep:?}");
    assert_eq!(rep.actions.iter().filter(|a| a.kind == "send_email").count(), 3);
    assert!(rep.notes.iter().any(|n| n.contains("Skipped ahead")));
}

#[tokio::test]
async fn loop_guard_stops_runaway() {
    let r = rig();
    let g = Graph {
        nodes: vec![node("t1", NodeKind::TagAdded { tag: "new lead".into() }), node("a", NodeKind::AddTag { tag: "x".into() }), node("w", NodeKind::Wait { amount: 1, unit: TimeUnit::Minutes })],
        edges: vec![edge("t1", "next", "a"), edge("a", "next", "w"), edge("w", "next", "a")],
    };
    live_flow(&r, g, FlowSettings::default()).await;
    let id = r.engine.handle_event(T, &tag_event("c1")).await.unwrap()[0];
    for _ in 0..40 {
        r.engine.tick(10).await.unwrap();
        r.clock.advance(Duration::minutes(2));
    }
    let e = r.store.get_enrollment(id).await.unwrap();
    assert_eq!(e.status, EnrollmentStatus::Failed);
    assert!(e.last_error.unwrap().contains("more than 25 times"));
}
