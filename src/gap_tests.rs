//! Database-backed proofs for audit gaps 2.11, 2.12, 12.8 and 7.20.
//!
//! They need a THROWAWAY database with every migration applied and the runtime role (so row-level
//! security is really on), and they say so instead of passing silently:
//!
//! ```text
//! TEST_DATABASE_URL=postgres://app_coreswiftcrm:…@127.0.0.1/cs_test cargo test gap_tests -- --include-ignored --test-threads=2
//! ```

use chrono::{DateTime, Datelike, Duration, Timelike, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::future::Future;
use uuid::Uuid;

use crate::automation::models::{rule_columns, AutomationRule};
use crate::helpdesk::routing::{self, Routed};
use crate::milestones::{handlers as ms, scan, service as mss};
use crate::tenant_context::{scope, service};
use crate::{hub_provision, presence, tickets::teamwork};

async fn pool() -> PgPool {
    let url =
        std::env::var("TEST_DATABASE_URL").expect("set TEST_DATABASE_URL to a throwaway database");
    std::env::set_var("JWT_SECRET", "gap-tests-secret-gap-tests-secret");
    std::env::set_var("CORESWIFT_SECRET", "gap-tests-secret-gap-tests-secret");
    crate::db::connect(&url, 0, 4).await.unwrap()
}
async fn one(db: &PgPool, sql: &str, ids: &[Uuid]) -> Uuid {
    let mut q = sqlx::query_scalar(sql);
    for i in ids {
        q = q.bind(*i);
    }
    q.fetch_one(db)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}
async fn run(db: &PgPool, sql: &str, ids: &[Uuid]) {
    let mut q = sqlx::query(sql);
    for i in ids {
        q = q.bind(*i);
    }
    q.execute(db).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
}
async fn n(db: &PgPool, sql: &str, ids: &[Uuid]) -> i64 {
    let mut q = sqlx::query_scalar(sql);
    for i in ids {
        q = q.bind(*i);
    }
    q.fetch_one(db)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

struct Acct {
    db: PgPool,
    t: Uuid,
    owner: Uuid,
}
impl Acct {
    async fn new() -> Acct {
        let db = pool().await;
        service(async {
            let t = one(&db, "INSERT INTO tenants (name, slug) VALUES ('Test Co', 'gap-' || gen_random_uuid()) RETURNING id", &[]).await;
            let owner = one(&db, "INSERT INTO users (tenant_id, email, password_hash, name, role, is_active) VALUES ($1, gen_random_uuid() || '@example.com', 'x', 'Olive Owner', 'owner', true) RETURNING id", &[t]).await;
            Acct { db: db.clone(), t, owner }
        })
        .await
    }
    async fn within<F: Future>(&self, f: F) -> F::Output {
        scope(Some(self.t), f).await
    }
    async fn user(&self, name: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO users (tenant_id, email, password_hash, name, role, is_active) VALUES ($1, gen_random_uuid() || '@example.com', 'x', $2, 'member', true) RETURNING id")
            .bind(self.t).bind(name).fetch_one(&self.db).await.unwrap()
    }
    async fn contact(&self) -> Uuid {
        one(&self.db, "INSERT INTO contacts (tenant_id, first_name, last_name, email, phone, sms_opt_in, created_at) VALUES ($1, 'Ana', 'Lopez', gen_random_uuid() || '@example.com', '+13055550123', true, now() - interval '3 years') RETURNING id", &[self.t]).await
    }
    async fn ticket(&self, contact: Option<Uuid>, subject: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO tickets (tenant_id, contact_id, subject, description, source, status) VALUES ($1, $2, $3, '', 'email', 'open') RETURNING id")
            .bind(self.t).bind(contact).bind(subject).fetch_one(&self.db).await.unwrap()
    }
    async fn deal(&self, contact: Uuid) -> Uuid {
        let p = one(
            &self.db,
            "INSERT INTO pipelines (tenant_id, name) VALUES ($1, 'Sales') RETURNING id",
            &[self.t],
        )
        .await;
        let s = one(&self.db, "INSERT INTO pipeline_stages (tenant_id, pipeline_id, name, position) VALUES ($1, $2, 'Quoted', 1) RETURNING id", &[self.t, p]).await;
        one(&self.db, "INSERT INTO opportunities (tenant_id, pipeline_id, stage_id, contact_id, name, value, owner_id) VALUES ($1, $2, $3, $4, 'Roof job', 900, $5) RETURNING id", &[self.t, p, s, contact, self.owner]).await
    }
    async fn quote(&self, contact: Uuid, deal: Uuid) -> Uuid {
        one(&self.db, "INSERT INTO quotes (tenant_id, contact_id, deal_id, root_id, quote_number, public_code, status, sent_at, total_cents) VALUES ($1, $2, $3, gen_random_uuid(), 'Q-1', gen_random_uuid()::text, 'sent', now(), 90000) RETURNING id", &[self.t, contact, deal]).await
    }
    /// Install a playbook and turn it on, as if that happened an hour ago unless told otherwise.
    async fn on(&self, code: &str) -> AutomationRule {
        let (r, _) = ms::install_one(&self.db, self.t, mss::playbook(code).unwrap())
            .await
            .unwrap();
        run(
            &self.db,
            "UPDATE automation_rules SET is_active = true WHERE id = $1",
            &[r.id],
        )
        .await;
        run(
            &self.db,
            "UPDATE automation_rules SET activated_at = now() - interval '1 hour' WHERE id = $1",
            &[r.id],
        )
        .await;
        self.rule(r.id).await
    }
    async fn rule(&self, id: Uuid) -> AutomationRule {
        sqlx::query_as(concat!(
            "SELECT ",
            rule_columns!(),
            " FROM automation_rules WHERE id = $1"
        ))
        .bind(id)
        .fetch_one(&self.db)
        .await
        .unwrap()
    }
    async fn settings(&self, sending: bool, close: bool) {
        sqlx::query("INSERT INTO milestone_settings (tenant_id, sending_enabled, auto_close_enabled) VALUES ($1, $2, $3) ON CONFLICT (tenant_id) DO UPDATE SET sending_enabled = $2, auto_close_enabled = $3")
            .bind(self.t).bind(sending).bind(close).execute(&self.db).await.unwrap();
    }
    async fn fields(&self, f: Value) {
        sqlx::query("INSERT INTO milestone_settings (tenant_id, fields) VALUES ($1, $2) ON CONFLICT (tenant_id) DO UPDATE SET fields = $2").bind(self.t).bind(f).execute(&self.db).await.unwrap();
        run(&self.db, "INSERT INTO library_answers (tenant_id, business, service, link, sender) VALUES ($1, 'Test Co', 'roofing', 'https://example.com/book', 'Olive') ON CONFLICT DO NOTHING", &[self.t]).await;
    }
    /// Look for new events of this rule and start what is found, the way the minute pass does.
    async fn look(&self, r: &AutomationRule, event: &str) -> usize {
        let since: DateTime<Utc> =
            sqlx::query_scalar("SELECT activated_at FROM automation_rules WHERE id = $1")
                .bind(r.id)
                .fetch_one(&self.db)
                .await
                .unwrap();
        let mut started = 0;
        for ev in scan::find(&self.db, r, since, event).await.unwrap() {
            if mss::start(&self.db, r, &ev).await.unwrap() {
                started += 1;
            }
        }
        started
    }
    /// Run the next `k` waiting steps now, whatever their due time, through the real dispatcher.
    async fn steps(&self, k: i64) {
        let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM delayed_actions WHERE tenant_id = $1 AND action_type = 'MilestoneStep' AND NOT executed AND NOT cancelled ORDER BY execute_at, action_config->>'step_id' LIMIT $2")
            .bind(self.t).bind(k).fetch_all(&self.db).await.unwrap();
        for id in ids {
            crate::events::dispatcher::evaluate_delayed_action(&self.db, id).await;
        }
    }
    async fn sent(&self) -> i64 {
        n(
            &self.db,
            "SELECT count(*) FROM outbound_messages WHERE tenant_id = $1",
            &[self.t],
        )
        .await
    }
    async fn tasks(&self) -> i64 {
        n(
            &self.db,
            "SELECT count(*) FROM tasks WHERE tenant_id = $1 AND source_key LIKE 'milestone%'",
            &[self.t],
        )
        .await
    }
    async fn waiting(&self) -> i64 {
        n(&self.db, "SELECT count(*) FROM delayed_actions WHERE tenant_id = $1 AND action_type = 'MilestoneStep' AND NOT executed AND NOT cancelled", &[self.t]).await
    }
    async fn log(&self) -> String {
        sqlx::query_scalar("SELECT COALESCE(string_agg((context->'log')::text, ' '), '') FROM milestone_runs WHERE tenant_id = $1").bind(self.t).fetch_one(&self.db).await.unwrap()
    }
}

// ── 2.11 ─────────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn presence_shows_the_other_person_and_warns_while_they_type() {
    let a = Acct::new().await;
    a.within(async {
        let (me, bo) = (a.owner, a.user("Bo").await);
        let k = a.ticket(None, "Leak").await;
        assert!(presence::others(&a.db, a.t, "ticket", k, me).await.unwrap().is_empty());
        presence::record(&a.db, a.t, "ticket", k, me, true).await.unwrap();
        assert_eq!(presence::replying_now(&a.db, a.t, "ticket", k, me).await.unwrap(), None, "my own typing is not a collision");
        presence::record(&a.db, a.t, "ticket", k, bo, false).await.unwrap();
        let seen = presence::others(&a.db, a.t, "ticket", k, me).await.unwrap();
        assert_eq!((seen.len(), seen[0].name.as_str(), seen[0].typing), (1, "Bo", false));
        assert_eq!(presence::replying_now(&a.db, a.t, "ticket", k, me).await.unwrap(), None, "viewing is not replying");
        presence::record(&a.db, a.t, "ticket", k, bo, true).await.unwrap();
        assert!(presence::replying_now(&a.db, a.t, "ticket", k, me).await.unwrap().unwrap().starts_with("Bo is writing"));
        // Bo's browser stopped sending heartbeats.
        run(&a.db, "UPDATE conversation_presence SET seen_at = now() - interval '21 seconds' WHERE tenant_id = $1 AND user_id = $2", &[a.t, bo]).await;
        assert!(presence::others(&a.db, a.t, "ticket", k, me).await.unwrap().is_empty());
    })
    .await;
    let b = Acct::new().await;
    b.within(async {
        assert_eq!(
            n(&b.db, "SELECT count(*) FROM conversation_presence", &[]).await,
            0,
            "another account sees nothing"
        );
    })
    .await;
}

// ── 2.12 ─────────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn routing_picks_the_least_busy_person_with_the_skill_else_the_queue() {
    let a = Acct::new().await;
    a.within(async {
        let (x, y) = (a.user("Xi").await, a.user("Yo").await);
        let old = a.ticket(None, "billing question").await;
        assert_eq!(routing::route(&a.db, old, false).await.unwrap(), Routed::Left, "no rules, nothing changes");
        for u in [x, y] {
            run(&a.db, "INSERT INTO helpdesk_agents (tenant_id, user_id, skills) VALUES ($1, $2, '{billing}')", &[a.t, u]).await;
        }
        run(&a.db, "INSERT INTO helpdesk_routing_rules (tenant_id, name, skill, keywords) VALUES ($1, 'Billing', 'billing', '{invoice,billing}')", &[a.t]).await;
        run(&a.db, "INSERT INTO helpdesk_routing_rules (tenant_id, name, skill, keywords, position) VALUES ($1, 'French', 'french', '{bonjour}', 9)", &[a.t]).await;
        assert_eq!(routing::route(&a.db, old, false).await.unwrap(), Routed::Left, "a ticket from before the rules is left alone");
        let busy = a.ticket(None, "other").await;
        run(&a.db, "UPDATE tickets SET assigned_to = $2 WHERE id = $1", &[busy, x]).await;
        let k = a.ticket(None, "My invoice is wrong").await;
        assert_eq!(routing::route(&a.db, k, false).await.unwrap(), Routed::Assigned(y, "Billing".into()));
        assert_eq!(routing::route(&a.db, k, true).await.unwrap(), Routed::Left, "an owned ticket is never moved");
        let f = a.ticket(None, "Bonjour").await;
        assert_eq!(routing::route(&a.db, f, false).await.unwrap(), Routed::Queued("French".into()));
        let none = a.ticket(None, "Something else").await;
        assert_eq!(routing::route(&a.db, none, false).await.unwrap(), Routed::Queued(String::new()));
        // Two arrive together: one each, not both to the same person.
        run(&a.db, "UPDATE tickets SET status = 'closed' WHERE tenant_id = $1 AND assigned_to IS NOT NULL", &[a.t]).await;
        let (p, q) = (a.ticket(None, "invoice 1").await, a.ticket(None, "invoice 2").await);
        let (r1, r2) = tokio::join!(routing::route(&a.db, p, false), routing::route(&a.db, q, false));
        assert_ne!(r1.unwrap(), r2.unwrap());
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn closing_a_parent_asks_about_open_children() {
    let a = Acct::new().await;
    a.within(async {
        let (p, c1, c2) = (
            a.ticket(None, "Move office").await,
            a.ticket(None, "Phones").await,
            a.ticket(None, "Desks").await,
        );
        let mut c = a.db.acquire().await.unwrap();
        teamwork::link(&mut c, a.t, c1, Some(p)).await.unwrap();
        teamwork::link(&mut c, a.t, c2, Some(p)).await.unwrap();
        assert!(
            teamwork::link(&mut c, a.t, p, Some(c1)).await.is_err(),
            "no loops"
        );
        assert!(teamwork::settle_children(&mut c, a.t, p, "solved", None)
            .await
            .unwrap_err()
            .to_string()
            .contains("open child tickets"));
        assert_eq!(
            teamwork::settle_children(&mut c, a.t, p, "pending", None)
                .await
                .unwrap(),
            0,
            "only closing asks"
        );
        assert_eq!(
            teamwork::settle_children(&mut c, a.t, p, "solved", Some("leave"))
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            teamwork::settle_children(&mut c, a.t, p, "solved", Some("close"))
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            teamwork::settle_children(&mut c, a.t, p, "solved", None)
                .await
                .unwrap(),
            0,
            "nothing left to ask"
        );
        drop(c);
        assert_eq!(
            n(
                &a.db,
                "SELECT count(*) FROM tickets WHERE parent_id = $1 AND status = 'solved'",
                &[p]
            )
            .await,
            2
        );
    })
    .await;
}

// ── 12.8 ─────────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn installing_twice_adds_nothing_and_keeps_edits() {
    let a = Acct::new().await;
    a.within(async {
        for p in mss::playbooks() {
            let (r, new) = ms::install_one(&a.db, a.t, p).await.unwrap();
            assert!(new && !r.is_active, "{} arrives as a draft", p.code);
        }
        run(&a.db, "UPDATE automation_rules SET name = 'Mine', preset_snapshot = jsonb_set(preset_snapshot, '{steps,0,body}', '\"My words\"') WHERE tenant_id = $1 AND trigger_config->>'milestone' = 'one-year'", &[a.t]).await;
        for p in mss::playbooks() {
            assert!(!ms::install_one(&a.db, a.t, p).await.unwrap().1);
        }
        assert_eq!(n(&a.db, "SELECT count(*) FROM automation_rules WHERE tenant_id = $1", &[a.t]).await, 13);
        let r = ms::installed(&a.db, a.t, "one-year").await.unwrap().unwrap();
        assert_eq!((r.name.as_str(), mss::steps_of(&r)[0].body.as_str()), ("Mine", "My words"));
        let types = crate::automation::presets::load_master_presets(&a.db).await.unwrap();
        assert!(mss::NEW_TYPES.iter().all(|t| types.iter().any(|p| p.preset_key == t.0)), "the 7 types are in the dropdown");
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_purchase_starts_once_and_sends_nothing_until_sending_is_on() {
    let a = Acct::new().await;
    a.within(async {
        let c = a.contact().await;
        let r = a.on("first-30-days").await;
        mss::on_purchase(&a.db, a.t, c).await;
        mss::on_purchase(&a.db, a.t, c).await;
        assert_eq!(n(&a.db, "SELECT count(*) FROM milestone_runs WHERE rule_id = $1", &[r.id]).await, 1, "a won deal and its paid invoice are one purchase");
        assert_eq!(a.waiting().await, 5);
        a.steps(3).await;
        assert_eq!(a.sent().await, 0);
        assert!(a.log().await.contains("sending is off"));
        a.steps(1).await;
        assert_eq!(a.tasks().await, 1, "the team's task works with sending off");
        a.settings(true, false).await;
        a.fields(json!({ "Setup step 1": "Sign in", "Setup step 2": "Add a job", "Setup step 3": "Invite a teammate", "Next setup step": "Add a job", "Quick tip": "Use tags" })).await;
        run(&a.db, "UPDATE milestone_settings SET sending_enabled = true WHERE tenant_id = $1", &[a.t]).await;
        a.steps(1).await;
        assert_eq!(a.sent().await, 1, "{}", a.log().await);
        assert_eq!(n(&a.db, "SELECT count(*) FROM milestone_runs WHERE rule_id = $1 AND status = 'finished'", &[r.id]).await, 1);
        let body: String = sqlx::query_scalar("SELECT subject || body FROM outbound_messages WHERE tenant_id = $1").bind(a.t).fetch_one(&a.db).await.unwrap();
        assert!(!body.contains('[') && !body.contains('{'), "{body}");
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_message_with_a_blank_field_is_held_and_the_owner_is_told_once() {
    let a = Acct::new().await;
    a.within(async {
        a.settings(true, false).await;
        let c = a.contact().await;
        a.on("first-30-days").await;
        mss::on_purchase(&a.db, a.t, c).await;
        a.steps(1).await;
        assert_eq!((a.sent().await, a.tasks().await), (0, 1));
        assert!(
            a.log().await.contains("held: no value for"),
            "{}",
            a.log().await
        );
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_run_stops_when_its_reason_is_gone() {
    let a = Acct::new().await;
    a.within(async {
        a.settings(true, false).await;
        a.fields(json!({})).await;
        let c = a.contact().await;
        a.on("first-30-days").await;
        mss::on_purchase(&a.db, a.t, c).await;
        run(&a.db, "INSERT INTO contact_signals (tenant_id, contact_id, kind, occurred_at) VALUES ($1, $2, 'setup_finished', now() + interval '1 second')", &[a.t, c]).await;
        a.steps(1).await;
        assert_eq!((a.sent().await, a.waiting().await), (0, 0), "every later step goes too");
        let why: String = sqlx::query_scalar("SELECT stop_reason FROM milestone_runs WHERE tenant_id = $1").bind(a.t).fetch_one(&a.db).await.unwrap();
        assert_eq!(why, "setup is finished");
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn turning_a_playbook_on_never_enrols_old_records() {
    let a = Acct::new().await;
    a.within(async {
        let c = a.contact().await;
        let d = a.deal(c).await;
        run(&a.db, "UPDATE opportunities SET last_activity_at = now() - interval '90 days', stage_entered_at = now() - interval '90 days' WHERE id = $1", &[d]).await;
        let q = a.quote(c, d).await;
        run(&a.db, "UPDATE quotes SET sent_at = now() - interval '5 days' WHERE id = $1", &[q]).await;
        let k = a.ticket(Some(c), "Old").await;
        run(&a.db, "UPDATE tickets SET status = 'solved', solved_at = now() - interval '5 days' WHERE id = $1", &[k]).await;
        run(&a.db, "INSERT INTO purchases (tenant_id, contact_id, product_name, paid_at) VALUES ($1, $2, 'Filter', now() - interval '400 days')", &[a.t, c]).await;
        run(&a.db, "UPDATE opportunities SET is_won = true WHERE id = $1", &[d]).await;
        for (code, event) in [("quote-to-close", "quote_sent"), ("ticket-rating", "ticket_closed"), ("one-year", "one_year"), ("quiet-account", "quiet"), ("stalled-deal", "deal_stalled"), ("setup-finished", "setup_finished"), ("message-preferences", "quiet_180")] {
            let r = a.on(code).await;
            assert_eq!(a.look(&r, event).await, 0, "{code}");
        }
        assert_eq!(a.waiting().await, 0);
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn each_clock_event_fires_once() {
    let a = Acct::new().await;
    a.within(async {
        let c = a.contact().await;
        // one year ago, less a few minutes
        run(&a.db, "INSERT INTO purchases (tenant_id, contact_id, product_name, paid_at) VALUES ($1, $2, 'Filter', now() - interval '1 year' - interval '5 minutes')", &[a.t, c]).await;
        let r = a.on("one-year").await;
        assert_eq!((a.look(&r, "one_year").await, a.look(&r, "one_year").await), (1, 0));
        // an account that goes quiet: last seen 60 days ago, less a few minutes
        let q = a.contact().await;
        run(&a.db, "INSERT INTO contact_signals (tenant_id, contact_id, kind, occurred_at) VALUES ($1, $2, 'login', now() - interval '60 days' - interval '5 minutes')", &[a.t, q]).await;
        let r = a.on("quiet-account").await;
        assert_eq!((a.look(&r, "quiet").await, a.look(&r, "quiet").await), (1, 0));
        // reorder: every 30 days, last ordered 23 days ago, told 7 days before
        let o = a.contact().await;
        run(&a.db, "INSERT INTO contact_signals (tenant_id, contact_id, kind, name, data, occurred_at) VALUES ($1, $2, 'order', 'Soap', '{\"interval_days\": 30, \"reorder_link\": \"https://example.com/soap\"}', now() - interval '23 days' - interval '5 minutes')", &[a.t, o]).await;
        let r = a.on("time-to-reorder").await;
        assert_eq!((a.look(&r, "reorder_due").await, a.look(&r, "reorder_due").await), (1, 0));
        // contract ending in 40 days: the steps already behind us are skipped, not sent late
        run(&a.db, "INSERT INTO contact_signals (tenant_id, contact_id, kind, name, data) VALUES ($1, $2, 'contract', 'Care plan', jsonb_build_object('end_date', to_char(now() + interval '40 days', 'YYYY-MM-DD')))", &[a.t, o]).await;
        let r = a.on("contract-ending").await;
        assert_eq!((a.look(&r, "contract_ending").await, a.look(&r, "contract_ending").await), (1, 0));
        // usage fell from 100 to 40
        let u = a.contact().await;
        run(&a.db, "INSERT INTO contact_signals (tenant_id, contact_id, kind, name, value, occurred_at) SELECT $1, $2, 'usage', 'bookings', CASE WHEN d > 30 THEN 100 ELSE 40 END, now() - make_interval(days => d) FROM unnest(ARRAY[50, 45, 40, 9, 5]) d", &[a.t, u]).await;
        run(&a.db, "INSERT INTO contact_signals (tenant_id, contact_id, kind, name, value) VALUES ($1, $2, 'usage', 'bookings', 40)", &[a.t, u]).await;
        let r = a.on("usage-drop").await;
        run(&a.db, "UPDATE automation_rules SET activated_at = now() - interval '12 days' WHERE id = $1", &[r.id]).await;
        assert_eq!((a.look(&r, "usage_drop").await, a.look(&r, "usage_drop").await), (1, 0));
        // a goal, and only the first time it is reached
        let r = a.on("usage-goal").await;
        run(&a.db, "UPDATE automation_rules SET trigger_config = trigger_config || '{\"goals\": [{\"metric\": \"bookings\", \"value\": 90, \"name\": \"90 bookings\"}]}' WHERE id = $1", &[r.id]).await;
        let r = a.rule(r.id).await;
        assert_eq!(a.look(&r, "goal_reached").await, 0, "reached before the rule was on");
        let g = a.contact().await;
        run(&a.db, "INSERT INTO contact_signals (tenant_id, contact_id, kind, name, value) VALUES ($1, $2, 'usage', 'Bookings', 95)", &[a.t, g]).await;
        assert_eq!((a.look(&r, "goal_reached").await, a.look(&r, "goal_reached").await), (1, 0));
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_stalled_deal_gives_its_owner_a_task_and_stops_when_it_moves() {
    let a = Acct::new().await;
    a.within(async {
        let c = a.contact().await;
        let d = a.deal(c).await;
        run(&a.db, "UPDATE opportunities SET last_activity_at = now() - interval '7 days' - interval '5 minutes', stage_entered_at = now() - interval '20 days' WHERE id = $1", &[d]).await;
        let r = a.on("stalled-deal").await;
        assert_eq!((a.look(&r, "deal_stalled").await, a.look(&r, "deal_stalled").await), (1, 0));
        a.steps(1).await;
        assert_eq!((a.tasks().await, a.sent().await), (1, 0));
        let who = one(&a.db, "SELECT assigned_to FROM tasks WHERE tenant_id = $1", &[a.t]).await;
        assert_eq!(who, a.owner);
        run(&a.db, "UPDATE opportunities SET last_activity_at = now() WHERE id = $1", &[d]).await;
        a.steps(5).await;
        assert_eq!(a.tasks().await, 1, "it moved, so nobody is chased");
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_dead_deal_closes_only_with_its_switch_on_and_a_reply_brings_it_back() {
    for on in [false, true] {
        let a = Acct::new().await;
        a.within(async {
            a.settings(false, on).await;
            let c = a.contact().await;
            let d = a.deal(c).await;
            a.quote(c, d).await;
            let r = a.on("quote-to-close").await;
            assert_eq!((a.look(&r, "quote_sent").await, a.look(&r, "quote_sent").await), (1, 0));
            a.steps(20).await;
            let lost: bool = sqlx::query_scalar("SELECT is_lost FROM opportunities WHERE id = $1").bind(d).fetch_one(&a.db).await.unwrap();
            assert_eq!(lost, on, "{}", a.log().await);
            assert_eq!(a.sent().await, 0);
            if on {
                mss::on_reply(&a.db, a.t, c).await;
                let (lost, why): (bool, Option<String>) = sqlx::query_as("SELECT is_lost, lost_reason FROM opportunities WHERE id = $1").bind(d).fetch_one(&a.db).await.unwrap();
                assert_eq!((lost, why), (false, None));
                assert_eq!(n(&a.db, "SELECT count(*) FROM tasks WHERE tenant_id = $1 AND source_key LIKE 'milestone-reopen%'", &[a.t]).await, 1);
            }
        })
        .await;
    }
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn messages_wait_for_the_contacts_own_daytime_and_respect_the_cap() {
    let a = Acct::new().await;
    a.within(async {
        a.settings(true, false).await;
        a.fields(json!({ "What's new": "A new app" })).await;
        run(
            &a.db,
            "UPDATE milestone_settings SET sending_enabled = true WHERE tenant_id = $1",
            &[a.t],
        )
        .await;
        let c = a.contact().await;
        let r = a.on("quiet-account").await;
        let tz = crate::automation::presets::parse_tz(
            &crate::automation::presets::contact_tz(&a.db, a.t, c).await,
        );
        // 3 a.m. where they are
        let night = tz.next_4am();
        assert!(mss::start(
            &a.db,
            &r,
            &mss::Event {
                name: "quiet",
                key: "k".into(),
                contact: Some(c),
                at: Some(night),
                context: json!({ "last_active": "May" }),
                ..Default::default()
            }
        )
        .await
        .unwrap());
        let due: Vec<DateTime<Utc>> =
            sqlx::query_scalar("SELECT execute_at FROM delayed_actions WHERE tenant_id = $1")
                .bind(a.t)
                .fetch_all(&a.db)
                .await
                .unwrap();
        assert!(
            due.iter()
                .all(|d| (9..20).contains(&d.with_timezone(&tz).hour())),
            "{due:?}"
        );
        a.steps(3).await;
        assert_eq!(a.sent().await, 2, "2 a day is the cap: {}", a.log().await);
        assert_eq!(
            n(
                &a.db,
                "SELECT count(*) FROM message_cap_held WHERE tenant_id = $1 AND status = 'held'",
                &[a.t]
            )
            .await,
            1
        );
    })
    .await;
}

trait NextNight {
    fn next_4am(&self) -> DateTime<Utc>;
}
impl NextNight for chrono_tz::Tz {
    fn next_4am(&self) -> DateTime<Utc> {
        use chrono::TimeZone;
        let d = (Utc::now() + Duration::days(1)).with_timezone(self);
        self.with_ymd_and_hms(d.year(), d.month(), d.day(), 4, 0, 0)
            .earliest()
            .unwrap()
            .with_timezone(&Utc)
    }
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_contact_who_said_no_or_is_on_an_import_hold_hears_nothing() {
    let a = Acct::new().await;
    a.within(async {
        a.fields(json!({ "What's new": "A new app" })).await;
        run(&a.db, "UPDATE milestone_settings SET sending_enabled = true WHERE tenant_id = $1", &[a.t]).await;
        let c = a.contact().await;
        run(&a.db, "INSERT INTO contact_message_preferences (tenant_id, contact_id, marketing_email) VALUES ($1, $2, false)", &[a.t, c]).await;
        let r = a.on("quiet-account").await;
        let ev = |c, k: &str| mss::Event { name: "quiet", key: k.into(), contact: Some(c), context: json!({ "last_active": "May" }), ..Default::default() };
        assert!(mss::start(&a.db, &r, &ev(c, "a")).await.unwrap());
        a.steps(9).await;
        assert_eq!(a.sent().await, 0);
        assert!(a.log().await.contains("turned this off"));
        assert!(crate::message_cap::service::consent_block(&a.db, a.t, c, "email").await.unwrap().contains("preferences"), "campaigns obey it too");

        let h = a.contact().await;
        let job = one(&a.db, "INSERT INTO import_jobs (id, tenant_id, platform, filename, plan, settings, total_rows, hold) VALUES (gen_random_uuid(), $1, 'other', 'a.csv', '{}', '{}', 1, true) RETURNING id", &[a.t]).await;
        run(&a.db, "INSERT INTO import_changes (tenant_id, job_id, contact_id, created, stamp) VALUES ($1, $2, $3, true, now())", &[a.t, job, h]).await;
        assert!(!mss::start(&a.db, &r, &ev(h, "b")).await.unwrap(), "on hold");
        run(&a.db, "UPDATE import_jobs SET hold = false WHERE id = $1", &[job]).await;
        assert!(mss::start(&a.db, &r, &ev(h, "b")).await.unwrap());
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn the_daily_limit_holds_and_the_rest_come_tomorrow() {
    let a = Acct::new().await;
    a.within(async {
        run(&a.db, "INSERT INTO milestone_settings (tenant_id, daily_enroll_limit) VALUES ($1, 2)", &[a.t]).await;
        for _ in 0..4 {
            let c = a.contact().await;
            run(&a.db, "INSERT INTO contact_signals (tenant_id, contact_id, kind, occurred_at) VALUES ($1, $2, 'login', now() - interval '60 days' - interval '5 minutes')", &[a.t, c]).await;
        }
        let r = a.on("quiet-account").await;
        assert_eq!((a.look(&r, "quiet").await, a.look(&r, "quiet").await), (2, 0));
        run(&a.db, "UPDATE milestone_runs SET started_at = now() - interval '25 hours' WHERE tenant_id = $1", &[a.t]).await;
        assert_eq!(a.look(&r, "quiet").await, 2);
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_low_rating_reaches_a_manager_and_a_rating_is_asked_once_in_14_days() {
    let a = Acct::new().await;
    a.within(async {
        let c = a.contact().await;
        let r = a.on("ticket-rating").await;
        let (k1, k2) = (
            a.ticket(Some(c), "One").await,
            a.ticket(Some(c), "Two").await,
        );
        run(
            &a.db,
            "UPDATE tickets SET status = 'solved', solved_at = now() WHERE tenant_id = $1",
            &[a.t],
        )
        .await;
        assert_eq!(
            a.look(&r, "ticket_closed").await,
            1,
            "two tickets, one question"
        );
        mss::on_rating(&a.db, a.t, k1, Some(c), 4).await;
        assert_eq!(a.tasks().await, 0);
        let before = a.waiting().await;
        mss::on_rating(&a.db, a.t, k2, Some(c), 1).await;
        mss::on_rating(&a.db, a.t, k2, Some(c), 1).await;
        assert_eq!(
            a.waiting().await - before,
            2,
            "the manager's task and one apology, once"
        );
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn a_hot_lead_is_routed_when_the_score_crosses_the_bar() {
    let a = Acct::new().await;
    a.within(async {
        let c = a.contact().await;
        let r = a.on("hot-lead").await;
        mss::on_score(&a.db, a.t, c, 20, 45).await;
        mss::on_score(&a.db, a.t, c, 55, 70).await;
        assert_eq!(a.waiting().await, 0, "neither crossed it");
        mss::on_score(&a.db, a.t, c, 45, 60).await;
        mss::on_score(&a.db, a.t, c, 45, 60).await;
        assert_eq!(
            n(
                &a.db,
                "SELECT count(*) FROM milestone_runs WHERE rule_id = $1",
                &[r.id]
            )
            .await,
            1
        );
        a.steps(1).await;
        assert_eq!(a.tasks().await, 1);
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn two_automations_never_do_the_same_job() {
    let a = Acct::new().await;
    a.within(async {
        crate::automation::presets::ensure_master_presets(&a.db).await.unwrap();
        a.on("quiet-account").await;
        assert!(ms::conflict_for_type(&a.db, a.t, "win-back").await.is_err());
        assert!(ms::conflict_for_type(&a.db, a.t, "new-lead").await.is_ok());
        let p = mss::playbook("quote-to-close").unwrap();
        assert_eq!(ms::conflict_for(&a.db, a.t, p).await.unwrap(), None);
        run(&a.db, "INSERT INTO automation_rules (id, tenant_id, name, trigger_type, trigger_config, action_type, action_config, is_active, automation_type) VALUES (gen_random_uuid(), $1, 'Chase quotes', 'QuoteSent', '{}', 'send_email', '{}', true, 'quote-follow-up')", &[a.t]).await;
        assert_eq!(ms::conflict_for(&a.db, a.t, p).await.unwrap().as_deref(), Some("Chase quotes"));
    })
    .await;
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn the_whole_minute_pass_runs_and_accounts_stay_apart() {
    let (a, b) = (Acct::new().await, Acct::new().await);
    for x in [&a, &b] {
        x.within(async {
            for p in mss::playbooks().iter().filter(|p| p.exclusive.is_empty()) {
                x.on(&p.code).await;
            }
        })
        .await;
    }
    a.within(async {
        let c = a.contact().await;
        run(&a.db, "INSERT INTO contact_signals (tenant_id, contact_id, kind, occurred_at) VALUES ($1, $2, 'login', now())", &[a.t, c]).await;
        let k = a.ticket(Some(c), "Done").await;
        run(&a.db, "UPDATE tickets SET status = 'solved', solved_at = now() WHERE id = $1", &[k]).await;
    })
    .await;
    service(scan::run(&a.db)).await;
    a.within(async {
        assert_eq!(
            n(&a.db, "SELECT count(*) FROM milestone_runs", &[]).await,
            1
        )
    })
    .await;
    b.within(async {
        assert_eq!(
            n(&b.db, "SELECT count(*) FROM milestone_runs", &[]).await,
            0
        );
        assert_eq!(
            n(&b.db, "SELECT count(*) FROM contact_signals", &[]).await,
            0
        );
    })
    .await;
}

// ── 7.20 ─────────────────────────────────────────────────────────────────────────────────────

fn ask(reference: &str, email: &str) -> hub_provision::Provision {
    serde_json::from_value(json!({ "external_ref": reference, "business_name": "Bright Smile Dental", "owner_email": email, "owner_name": "Dana", "timezone": "America/Chicago",
        "weekly": { "mon": [["08:00", "12:00"], ["13:00", "17:00"]], "sat": [["09:00", "11:00"]] }, "slot_minutes": 45 })).unwrap()
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn provisioning_twice_answers_with_the_same_account() {
    let db = pool().await;
    let (reference, email) = (
        format!("agenthub:{}", Uuid::new_v4()),
        format!("{}@brightsmile-gap.com", Uuid::new_v4().simple()),
    );
    let (r1, r2) = tokio::join!(
        service(hub_provision::run(&db, ask(&reference, &email), None)),
        service(hub_provision::run(&db, ask(&reference, &email), None))
    );
    let (r1, r2) = (r1.unwrap(), r2.unwrap());
    assert_ne!(
        r1.0, r2.0,
        "exactly one of two simultaneous calls creates it"
    );
    for k in ["account_id", "calendar_id", "api_key", "booking_url"] {
        assert_eq!(r1.1[k], r2.1[k], "{k}");
    }
    let t = Uuid::parse_str(r1.1["account_id"].as_str().unwrap()).unwrap();
    service(async {
        assert_eq!(n(&db, "SELECT count(*) FROM booking_calendars WHERE tenant_id = $1", &[t]).await, 1);
        assert_eq!(n(&db, "SELECT count(*) FROM booking_availability_rules a JOIN booking_resources r ON r.id = a.resource_id JOIN booking_calendars c ON c.id = r.calendar_id WHERE c.tenant_id = $1", &[t]).await, 3);
        assert_eq!(n(&db, "SELECT count(*) FROM automation_rules WHERE tenant_id = $1 AND is_active", &[t]).await, 0, "nothing mails anyone");
        assert_eq!(n(&db, "SELECT count(*) FROM outbound_messages WHERE tenant_id = $1", &[t]).await, 0);
        assert_eq!(n(&db, "SELECT count(*) FROM hub_accounts WHERE tenant_id = $1 AND welcome_sent_at IS NULL", &[t]).await, 1);
        let role: String = sqlx::query_scalar("SELECT api_role FROM personal_api_keys k JOIN hub_accounts h ON h.api_key_id = k.id WHERE h.tenant_id = $1").bind(t).fetch_one(&db).await.unwrap();
        assert_eq!(role, "read_write_no_delete");
        // someone else's business with this owner's address gets no key
        let other = hub_provision::run(&db, ask("agenthub:other", &email), None).await.unwrap_err().to_string();
        assert!(other.contains("already signs in"), "{other}");
        run(&db, "UPDATE personal_api_keys SET is_active = false WHERE id = (SELECT api_key_id FROM hub_accounts WHERE tenant_id = $1)", &[t]).await;
        assert!(hub_provision::run(&db, ask(&reference, &email), None).await.unwrap_err().to_string().contains("removed"), "a revoked key stays revoked");
    })
    .await;
}

#[test]
fn hub_hours_become_calendar_rules() {
    let read = |v: Value| hub_provision::rules(&serde_json::from_value(v).unwrap());
    assert_eq!(read(json!({})).unwrap().len(), 5);
    assert_eq!(
        read(json!({ "sun": [["10:00", "24:00"]] })).unwrap()[0].0,
        6
    );
    assert!(read(json!({ "sun": [["17:00", "09:00"]] })).is_err());
    assert!(read(json!({ "funday": [["09:00", "10:00"]] })).is_err());
}
