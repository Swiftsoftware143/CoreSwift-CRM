//! Cron-based background worker for the Flawless Follow-up system.
//!
//! Runs every 60 seconds evaluating:
//! 1. Delayed "If-Not-Then" actions that are due
//! 2. Inactive trial accounts that need health penalties
//! 3. Follow-up queue items ready to execute
//!
//! This replaces n8n / Node.js cron — all baked into the single Rust binary.

use sqlx::PgPool;
use tokio_cron_scheduler::{Job, JobScheduler};
use uuid::Uuid;

// Import AI engine for intelligent decision-making
use crate::ai::engine;

/// Wrap a scheduler job body in the SERVICE scope (kanban t_522c1af9).
///
/// Every job here is cross-tenant system work by definition (a tick scans every workspace), and a
/// tokio task-local is NOT inherited into the scheduler's task — without this wrap a job would run
/// fail-closed and quietly see zero rows.
fn svc<F>(future: F) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    Box::pin(crate::tenant_context::service(future))
}

/// Start the background worker scheduler.
/// Call this once during server startup.
pub async fn start_worker(
    state: crate::AppState,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let sched = JobScheduler::new().await?;
    let db = state.db.clone();

    // Job 1: Every 60 seconds — evaluate pending delayed actions
    let db1 = db.clone();
    let job1 = Job::new_async("0/60 * * * * *", move |_uuid, _lock| {
        let db = db1.clone();
        svc(async move {
            evaluate_pending_delayed_actions(&db).await;
        })
    })?;
    sched.add(job1).await?;

    // Job 1a: THE DUE-INSTANT WAKE (David, 2026-12-11). A 60-second welcome arms a timer; when it
    // fires this drains the queue immediately instead of waiting for the next minute mark, so the
    // send lands at ~60s rather than somewhere in 60–120s. The 60-second job above stays the
    // backstop (a restart loses the timer, never the row).
    let dbw = db.clone();
    // IN THE SERVICE SCOPE, like every other background job here (kanban t_ea3474c1). The pool sets
    // `app.tenant_id` / `app.service` from this task's scope on every checkout, and a bare
    // `tokio::spawn` inherits NOTHING — so this loop ran fail-closed (`Deny`: no tenant, service
    // off), `evaluate_pending_delayed_actions` saw zero rows and returned without a log line, and the
    // due-instant wake silently did nothing. Measured 2026-12-12: a 60-second welcome queued at
    // :18 executed at the next :00 pass, 88s later — exactly the 60s-becomes-120s defect the timer
    // exists to remove.
    crate::tenant_context::spawn_service(async move {
        loop {
            crate::automation::wake::wait_for_due(std::time::Duration::from_secs(300)).await;
            evaluate_pending_delayed_actions(&dbw).await;
        }
    });

    // Job 1b: Every 60 seconds — drain the follow-up queue into the outbound pipeline.
    // Measured 2026-10-02: this queue had writers and dashboards and NO consumer, so follow-ups were
    // queued and never delivered. Same cadence as the delayed-action pass, which is the sibling queue.
    let dbf = db.clone();
    let job_f = Job::new_async("15/60 * * * * *", move |_uuid, _lock| {
        let db = dbf.clone();
        svc(async move {
            process_followup_queue(&db).await;
        })
    })?;
    sched.add(job_f).await?;

    // Job 1c: Every 60 seconds — pull new mail out of every mailbox whose inbound mode is IMAP
    // (kanban t_19c299dd). Inbound used to be WEBHOOK-ONLY, so an account on an ordinary SMTP
    // mailbox could send from here and never receive into it: the mail sat in the provider's own
    // mailbox and the Shared Inbox stayed empty. This pass is the second inbound door and it
    // shares the ONE routing writer with both webhook receivers — no second copy of the contact /
    // ticket / auto-reply logic. Each box paces itself (`imap_last_polled_at`), and a FAILED poll
    // waits five minutes before it is retried, so a wrong password can never become a hot loop
    // against a customer's mail server.
    let db_imap = state.clone();
    let job_imap = Job::new_async("10/60 * * * * *", move |_uuid, _lock| {
        let state = db_imap.clone();
        svc(async move {
            crate::private_email::imap::poll_all(&state).await;
        })
    })?;
    sched.add(job_imap).await?;

    // Job 1d: every 60 seconds — the delivery-job outbox reaper (ARCHITECTURE.md v1 section 2(b)). An
    // `in_flight` job whose worker died must come back to `pending`, or the job is parked forever and the
    // retry ladder never advances. Four seconds past the IMAP pass so the two never collide on a tick.
    let db_outbox = state.clone();
    let job_outbox = Job::new_async("14/60 * * * * *", move |_uuid, _lock| {
        let state = db_outbox.clone();
        svc(async move {
            match crate::outbox::reap(&state.db).await {
                Ok(0) => {}
                Ok(n) => tracing::warn!(
                    reaped = n,
                    "outbox: re-queued jobs whose worker died mid-attempt"
                ),
                Err(e) => tracing::error!(error = %e, "outbox: reap failed"),
            }
        })
    })?;
    sched.add(job_outbox).await?;

    // Job 1d-bis: every 60 seconds — THE 72-HOUR PAYOUT RELEASE (kanban t_e5e36ed6). The rule:
    // a subcontractor is never left unpaid because a customer went quiet. A completed job whose
    // sign-off deadline has passed with NO problem reported has its pending payout released here,
    // and the move goes out as `job.status_changed`. 35 seconds past so it never collides with the
    // delayed-action pass, the IMAP pass or the outbox reaper on the same tick.
    let db_hold = db.clone();
    let job_hold = Job::new_async("35/60 * * * * *", move |_uuid, _lock| {
        let db = db_hold.clone();
        svc(async move {
            match crate::dispatch::service::release_due_payouts(&db).await {
                Ok(released) if released.is_empty() => {}
                Ok(released) => {
                    tracing::info!(
                        jobs = released.len(),
                        "dispatch: released held payouts after the sign-off window"
                    );
                    for (tenant, job_id) in released {
                        if let Ok(Some(job)) =
                            crate::dispatch::service::load_job(&db, tenant, job_id).await
                        {
                            crate::dispatch::service::emit_status_changed(
                                &db, tenant, &job, "done", "paid",
                            )
                            .await;
                        }
                    }
                }
                Err(e) => {
                    tracing::error!(error = %e, "dispatch: the 72h payout release pass failed")
                }
            }
        })
    })?;
    sched.add(job_hold).await?;

    // Job 1d-ter: every 60 seconds — OFFER EXPIRY AND RE-OFFER (kanban t_e5e36ed6). An offer past
    // its window is closed, and a job nobody accepted (acceptance deadline passed, no offer still
    // open) goes back to `booked` with its links revoked, so it never sits looking assigned to
    // somebody who never took it. 45 seconds past so it never collides with the other passes.
    let db_offer = db.clone();
    let job_offer = Job::new_async("45/60 * * * * *", move |_uuid, _lock| {
        let db = db_offer.clone();
        svc(async move {
            match crate::dispatch::service::expire_due_offers(&db).await {
                Ok(due) if due.is_empty() => {}
                Ok(due) => {
                    tracing::info!(
                        jobs = due.len(),
                        "dispatch: offers expired — jobs returned for re-offer"
                    );
                    for (tenant, job_id) in due {
                        if let Ok(Some(job)) =
                            crate::dispatch::service::load_job(&db, tenant, job_id).await
                        {
                            crate::dispatch::service::emit_status_changed(
                                &db, tenant, &job, "assigned", "booked",
                            )
                            .await;
                        }
                    }
                }
                Err(e) => tracing::error!(error = %e, "dispatch: the offer-expiry pass failed"),
            }
        })
    })?;
    sched.add(job_offer).await?;

    // Job 1d-quater: once a day, 04:20 — THE TRASH RETENTION (David 2026-12-31). A deleted contact or
    // deal stays restorable for 30 days; this drops the entries whose time is up (and any already
    // restored). Nothing else purges the Trash, so this pass IS the promise.
    let db_trash = db.clone();
    let job_trash = Job::new_async("0 20 4 * * *", move |_uuid, _lock| {
        let db = db_trash.clone();
        svc(async move {
            match crate::trash::service::purge_due(&db).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(
                    dropped = n,
                    "trash: purged entries past the 30-day retention"
                ),
                Err(e) => tracing::error!(error = %e, "trash: the retention pass failed"),
            }
        })
    })?;
    sched.add(job_trash).await?;

    // Job 1e: every 60 seconds — the message cap's waiting list (kanban t_3381e438). Sends the
    // messages that waited for room once there is room (priority first, then oldest first, after
    // re-checking stop rules and consent), skips the ones that waited 7 days, and clears granted
    // campaign steps for the campaign runner's next tick. 22 seconds past so it never collides with
    // the delayed-action pass on the same tick.
    let db_mc = db.clone();
    let job_mc = Job::new_async("22/60 * * * * *", move |_uuid, _lock| {
        let db = db_mc.clone();
        svc(async move {
            let report = crate::message_cap::service::release_due(&db).await;
            if report.sent + report.skipped + report.dropped + report.released + report.failed > 0 {
                tracing::info!(
                    sent = report.sent,
                    skipped = report.skipped,
                    dropped = report.dropped,
                    released = report.released,
                    failed = report.failed,
                    "message cap: released waiting messages"
                );
            }
        })
    })?;
    sched.add(job_mc).await?;

    // Job 1f: every 5 minutes — the WIN-BACK scan (kanban t_8b82d1c2, Card 9). Every ACTIVE
    // win-back automation matches its audience (past customers / old leads), the quiet definition
    // (no reply, click, booking, call or purchase — email opens do not count), leaves out
    // do-not-contact people and anyone with an open deal, open ticket or upcoming booking, and
    // enters a person at most once every 180 days. The entered contact's messages queue through the
    // ONE automation engine (stop rules + message cap apply). Drafts are never matched.
    let db_wb = db.clone();
    let job_wb = Job::new_async("37 0/5 * * * *", move |_uuid, _lock| {
        let db = db_wb.clone();
        svc(async move {
            crate::win_back::service::run_scans(&db).await;
        })
    })?;
    sched.add(job_wb).await?;

    // Job 2: Every 5 minutes — check for inactive trials and mark health
    let db2 = db.clone();
    // ── EXPIRED HOLDS ARE RELEASED (ZaarHub CEO, 2026-11-25) ─────────────────────────────────────
    // A held booking past its hold_minutes was invisible to availability but still read "held" on every
    // operator screen, and there was no route to cancel it — so a slot looked unsellable forever. Expiry was
    // a query condition, never a state change. Every minute: expire the holds, free the slot they held.
    let dbh = db.clone();
    let job_holds = Job::new_async("30 * * * * *", move |_uuid, _lock| {
        let db = dbh.clone();
        svc(async move {
            release_expired_holds(&db).await;
        })
    })?;
    sched.add(job_holds).await?;

    let job2 = Job::new_async("0 */5 * * * *", move |_uuid, _lock| {
        let db = db2.clone();
        svc(async move {
            check_inactive_trials(&db).await;
        })
    })?;
    sched.add(job2).await?;

    // Job 2b: Every 15 minutes — evaluate the CLOCK-DRIVEN trigger kinds (`date.renewal`,
    // `contact.inactive`). They have no event to react to, so a rule using them would never fire
    // without a pass like this (kanban t_990c386e). The pass only QUEUES: each match goes into
    // `delayed_actions` due at now + the rule's own delay, and the 60-second delayed-action job does
    // the rest, so a clock trigger honours a delay and a no-reply condition exactly like an event
    // trigger does.
    let dbscan = db.clone();
    let job_scan = Job::new_async("0 */15 * * * *", move |_uuid, _lock| {
        let db = dbscan.clone();
        svc(async move {
            crate::automation::scan::run_scan_triggers(&db).await;
        })
    })?;
    sched.add(job_scan).await?;

    // Job 2c: Every minute — THE ACCOUNT WELCOME BACKSTOP (kanban t_13b56431). A contact that
    // arrived through a writer which reports neither `contact_created` nor a list join is still
    // welcomed once; the ledger decides, so the instant paths and this pass never send twice.
    let dbwel = db.clone();
    let job_welcome = Job::new_async("35 * * * * *", move |_uuid, _lock| {
        let db = dbwel.clone();
        svc(async move {
            crate::lists::welcome::run_welcome_scan(&db).await;
        })
    })?;
    sched.add(job_welcome).await?;

    // Job 2q: Every minute — QUOTES (kanban t_6adfc57b, Card 4): expire every quote whose date
    // has passed (fires QuoteExpired once), then start the "not accepted after N days"
    // follow-ups (the existing Quote follow-up type is one of these, default 3 days). Every
    // minute so an expiry is seen promptly and the proof of the 3-day follow-up never waits long.
    let dbquotes = db.clone();
    let job_quotes = Job::new_async("50 * * * * *", move |_uuid, _lock| {
        let db = dbquotes.clone();
        svc(async move {
            crate::quotes::service::run_scans(&db).await;
        })
    })?;
    sched.add(job_quotes).await?;

    // Job 2r: Every minute — E-SIGNATURES (kanban t_f606caf8, Card 5): the "not signed after the
    // chosen number of days" scan. One record and one EsignNotSigned trigger per document.
    let dbesign = db.clone();
    let job_esign = Job::new_async("38 * * * * *", move |_uuid, _lock| {
        let db = dbesign.clone();
        svc(async move {
            crate::esign::service::run_scans(&db).await;
        })
    })?;
    sched.add(job_esign).await?;

    // Job 2s: Every minute — INVOICES AND PAYMENT LINKS (kanban t_b921e0e6, Card 6): the overdue
    // scan (a sent/partly-paid invoice past its due date by the rule's chosen days becomes Overdue
    // once and starts the rule; a paid invoice is never picked again).
    let dbinv = db.clone();
    let job_invoices = Job::new_async("26 * * * * *", move |_uuid, _lock| {
        let db = dbinv.clone();
        svc(async move {
            crate::invoices::service::run_scans(&db).await;
        })
    })?;
    sched.add(job_invoices).await?;

    // Job 2d: Every 10 minutes — RECURRING TASK TEMPLATES (kanban t_95b5125d). A checklist with a
    // cadence writes its tasks when its date arrives. The generation key on each task makes a second
    // pass on the same date a no-op, so a restart cannot duplicate the week's work.
    let dbtpl = db.clone();
    let job_tpl = Job::new_async("40 */10 * * * *", move |_uuid, _lock| {
        let db = dbtpl.clone();
        svc(async move {
            crate::growth::handlers::run_due_templates(&db).await;
        })
    })?;
    sched.add(job_tpl).await?;

    // Job 2c: Every 10 minutes — the CLOCK arm of Flawless Follow-Up: "did NOT open or click within
    // N hours". It reads the messages this account actually sent, keeps the ones a person had the
    // stated window to react to and did not open or click, and enrols those contacts into the
    // campaign that names the rule. The one-enrolment-per-contact unique index is the idempotency
    // guard, so a contact is enrolled once however many silent messages they have.
    let dbsilence = db.clone();
    let job_silence = Job::new_async("0 3/10 * * * *", move |_uuid, _lock| {
        let db = dbsilence.clone();
        svc(async move {
            match crate::campaigns::branch::scan_silence_triggers(&db).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(
                    enrolled = n,
                    "follow-up silence triggers: contacts enrolled"
                ),
                Err(e) => tracing::error!(error = %e, "follow-up silence scan failed this tick"),
            }
        })
    })?;
    sched.add(job_silence).await?;

    // Job 3: Every hour — run health score recalculation for all active tenants
    let db3 = db.clone();
    let job3 = Job::new_async("0 0 * * * *", move |_uuid, _lock| {
        let db = db3.clone();
        svc(async move {
            recalculate_health_scores(&db).await;
        })
    })?;
    sched.add(job3).await?;

    // Job 3b: Every 10 minutes — mint a hosted calendar address for every workspace that has none
    // (kanban t_8457bfef). "Every workspace has one out of the box" is a property of the DATA, not of
    // nine `INSERT INTO tenants` sites remembering to call a function: this sweep reads the misses and
    // fills them, so a new signup door added tomorrow is covered without touching it. `ensure_for_tenant`
    // reads before it writes, so a tick that overlaps another writer creates nothing twice.
    let db3b = db.clone();
    let job3b = Job::new_async("0 2/10 * * * *", move |_uuid, _lock| {
        let db = db3b.clone();
        svc(async move {
            match crate::calendar_host::ensure_all(&db).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(created = n, "calendar hosts: minted missing addresses"),
                Err(e) => tracing::error!(error = %e, "calendar hosts: sweep failed this tick"),
            }
        })
    })?;
    sched.add(job3b).await?;

    // (Job 3d — the 10-minute lead-temperature tag sweep — is RETIRED: David 2026-12-28, kanban
    //  t_e17a40cb. A brand-new account is minted with ONLY the `hot` tag by signup, and no tag is
    //  backfilled into any existing/portfolio account by code.)

    // Job 3e: Every 10 minutes — seed the per-tenant link-type CATALOGUE in every active
    // workspace that has none (the settings catalogue only — NO tags are minted: a link's click
    // tag is created the first time a link of that type is made, kanban t_e17a40cb). Signup seeds
    // inside its own transaction; this sweep covers every other door that mints a tenant.
    let db3e = db.clone();
    let job3e = Job::new_async("0 9/10 * * * *", move |_uuid, _lock| {
        let db = db3e.clone();
        svc(async move {
            match crate::tracked_links::system_tags::ensure_all(&db).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(
                    seeded = n,
                    "link-type catalogue: seeded the default catalogue in accounts missing them"
                ),
                Err(e) => {
                    tracing::error!(error = %e, "link-type catalogue: sweep failed this tick")
                }
            }
        })
    })?;
    sched.add(job3e).await?;

    // Job 3f: Every 10 minutes — seed the default lead-scoring criteria in every active workspace
    // that has no `scoring_settings` row yet (lead-scoring spec, migration 334). Signup seeds in
    // its own transaction; this sweep is the backfill for every other door that mints a tenant.
    let db3f = db.clone();
    let job3f = Job::new_async("20 9/10 * * * *", move |_uuid, _lock| {
        let db = db3f.clone();
        svc(async move {
            match crate::scoring::seed::ensure_all(&db).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(
                    seeded = n,
                    "lead scoring: seeded the default scoring criteria in accounts missing them"
                ),
                Err(e) => tracing::error!(error = %e, "lead scoring: seed sweep failed this tick"),
            }
        })
    })?;
    sched.add(job3f).await?;

    // Job 3c: Every 10 minutes — give a key to any workspace that has NEVER held one (plan §6
    // rule 5, kanban t_a68c7658). The doors that create a workspace inside their own transaction
    // mint there and fail closed, so they cannot produce a keyless row; this sweep covers the two
    // ingest sinks (which mint best-effort so a capture is never refused) and any creation door
    // added tomorrow — the same "property of the DATA, not of nine call sites" shape as the
    // calendar-address sweep above. It never re-mints for a workspace that has a key row, active or
    // revoked, so a customer who revoked every key is left alone.
    let db3c = db.clone();
    let job3c = Job::new_async("0 5/10 * * * *", move |_uuid, _lock| {
        let db = db3c.clone();
        svc(async move {
            match crate::personal_api_keys::sweep_missing_account_keys(&db).await {
                Ok(sweep) if sweep.minted == 0 => {}
                Ok(sweep) => tracing::info!(
                    minted = sweep.minted,
                    "account keys: keyed accounts that had none"
                ),
                Err(e) => tracing::error!(error = %e, "account keys: sweep failed this tick"),
            }
        })
    })?;
    sched.add(job3c).await?;

    // Job 4: Every 5 minutes — check for abandoned directory sign-ups (Case A)
    let db4 = db.clone();
    let job4 = Job::new_async("0 */5 * * * *", move |_uuid, _lock| {
        let db = db4.clone();
        svc(async move {
            check_abandoned_directory_signups(&db).await;
        })
    })?;
    sched.add(job4).await?;

    // Job 4b: Every 5 minutes — abandoned checkout capture (kanban t_6e961bcf). A checkout started
    // and never paid is already a row (a pending invoice_payments row on a payment-link invoice, or
    // a pending plan_checkout_sessions row); this writes ONE cart.abandoned event per such checkout
    // once it has sat unpaid for 30 minutes, through the ONE sequence event writer. Nothing is sent
    // here — the workspace's own active sequences do the sending, and a workspace without one gets
    // the event recorded and no mail.
    let db4b = db.clone();
    let job4b = Job::new_async("30 */5 * * * *", move |_uuid, _lock| {
        let db = db4b.clone();
        svc(async move {
            let report = crate::checkout_abandon::run_once(&db).await;
            if report.total() > 0 || report.failed > 0 {
                tracing::info!(
                    link = report.link_fired,
                    plan = report.plan_fired,
                    failed = report.failed,
                    "abandoned checkout scan: cart.abandoned recorded"
                );
            }
        })
    })?;
    sched.add(job4b).await?;

    // Job 5: Every 30 seconds — process queued outbound messages (welcome emails etc.)
    let db5 = db.clone();
    let _job5 = Job::new_async("0/30 * * * * *", move |_uuid, _lock| {
        let db = db5.clone();
        svc(async move {
            // First give back rows whose sender died mid-flight, so the same tick can retry them.
            reap_stale_sending(&db).await;
            deliver_queued_messages(&db).await;
        })
    })?;
    sched.add(_job5).await?;
    // Job 6: Every 30 seconds — process notification queue items
    let db6 = db.clone();
    let job6 = Job::new_async("0/30 * * * * *", move |_uuid, _lock| {
        let db = db6.clone();
        svc(async move {
            process_notification_queue(&db).await;
        })
    })?;
    sched.add(job6).await?;

    // Job 6b: Every 10 seconds — drain the push queue (kanban t_645cef1c). Every committed
    // `notifications` insert lands here through the database trigger; [push::deliver] applies the
    // user's own type switch and quiet hours, then posts to Expo. A blank EXPO_PUSH_SEND_URL or a
    // refused credential logs and skips, never failing the notification itself.
    let db6b = db.clone();
    let job6b = Job::new_async("*/10 * * * * *", move |_uuid, _lock| {
        let db = db6b.clone();
        svc(async move {
            let n = crate::notifications::push::process_queue(&db).await;
            if n > 0 {
                tracing::info!(processed = n, "push queue drained");
            }
        })
    })?;
    sched.add(job6b).await?;

    // Job 6c: Every 60 seconds — fetch Expo receipts for tickets sent a moment ago; a receipt
    // that answers DeviceNotRegistered deactivates that device (kanban t_645cef1c). At most 300
    // ids per request, newest pending first, and only the last day's tickets are checked.
    let db6c = db.clone();
    let job6c = Job::new_async("20 * * * * *", move |_uuid, _lock| {
        let db = db6c.clone();
        svc(async move {
            let n = crate::notifications::push::check_receipts(&db).await;
            if n > 0 {
                tracing::info!(receipts = n, "push receipts resolved");
            }
        })
    })?;
    sched.add(job6c).await?;

    // Job 6d: Every 5 minutes — due-task notices (kanban t_645cef1c): one notice per open task
    // due today or overdue (max 3 days) for its assignee, idempotent on the task id.
    let db6d = db.clone();
    let job6d = Job::new_async("0 */5 * * * *", move |_uuid, _lock| {
        let db = db6d.clone();
        svc(async move {
            let n = crate::notifications::fanout::due_tasks_tick(&db).await;
            if n > 0 {
                tracing::info!(notices = n, "due-task notices written");
            }
        })
    })?;
    sched.add(job6d).await?;

    // Job 7: Daily at 3:00 AM — purge expired email data
    let db7 = db.clone();
    let job7 = Job::new_async("0 0 3 * * *", move |_uuid, _lock| {
        let db = db7.clone();
        svc(async move {
            let summary = crate::private_email::purge::purge_expired_emails(&db, None).await;
            tracing::info!(
                tenants_checked = summary.tenants_checked,
                tenants_purged = summary.tenants_purged,
                messages_deleted = summary.messages_deleted,
                events_deleted = summary.events_deleted,
                errors = summary.errors.len(),
                "Daily email data purge completed"
            );
            if !summary.errors.is_empty() {
                for err in &summary.errors {
                    tracing::warn!("Purge error: {}", err);
                }
            }
        })
    })?;
    sched.add(job7).await?;

    // Job 8: HOURLY at :07 — end free-mailbox trials whose window has closed (CEO spec 2026-11-11).
    // Hourly rather than daily so the console's state cannot lag a whole day, and idempotent so the
    // cadence costs nothing: the UPDATE only touches rows still in 'trial'. The SEND decision does
    // not depend on this job (it derives from the plan + `trial_ends_at`), so a missed or delayed
    // run can never let a closed window send or block an upgraded one.
    let db8 = db.clone();
    let job8 = Job::new_async("0 7 * * * *", move |_uuid, _lock| {
        let db = db8.clone();
        svc(async move {
            match crate::private_email::trial::expire_trials(&db).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(
                    flipped = n,
                    "free mailbox trials ended — those mailboxes are receive-only now (mail kept)"
                ),
                Err(e) => tracing::error!(error = %e, "free-mailbox trial sweep failed"),
            }
        })
    })?;
    sched.add(job8).await?;

    // Job 9: EVERY 10 MINUTES, at :13 — storage rungs (B206). One reminder email per account owner
    // per rung per month, for an owner who never opens the app; it sends nothing once the rung's
    // ledger row exists, and it never refuses mail or deletes a row. The inbox's counts read
    // evaluates the same rungs, so the banner and the mail are always in step.
    let db9 = db.clone();
    let job9 = Job::new_async("13 */10 * * * *", move |_uuid, _lock| {
        let db = db9.clone();
        svc(async move {
            let queued = crate::private_email::storage::sweep(&db).await;
            if queued > 0 {
                tracing::info!(queued, "storage sweep queued reminders to account owners");
            }
        })
    })?;
    sched.add(job9).await?;

    // A BOOT-TIME sweep as well: after a restart an overdue trial is flipped immediately instead of
    // waiting up to an hour for the next tick. Idempotent (`WHERE access_mode = 'trial'`), so both
    // paths can run without touching a mailbox twice or writing two audit rows.
    {
        let db0 = db.clone();
        crate::tenant_context::spawn_service(async move {
            match crate::private_email::trial::expire_trials(&db0).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(flipped = n, "boot sweep: free mailbox trials ended"),
                Err(e) => {
                    tracing::error!(error = %e, "boot sweep: free-mailbox trial sweep failed")
                }
            }
        });
    }

    // Job 10: every 30 seconds — drain the delivery-job outbox (ARCHITECTURE.md §2(b), M4).
    // This replaces the per-sender in-process retries: a webhook queued by an ingest is delivered
    // here, on the SQL ladder, and a crash mid-delivery leaves a reaped row instead of a lost event.
    let state_outbox = state.clone();
    let job_outbox = Job::new_async("5/30 * * * * *", move |_uuid, _lock| {
        let state = state_outbox.clone();
        svc(async move {
            crate::outbox::run_tick(&state).await;
        })
    })?;
    sched.add(job_outbox).await?;

    // Job 11: EVERY MINUTE, at :40 — subscription reminders (kanban t_80381fca, Card 15). Sends due
    // service notices (renewal/trial/price/card/payment) after re-checking the record, and alerts the
    // account owner when a sent notice's address hard-bounced. Idempotent: a notice is a row.
    let db_subn = db.clone();
    let job_subn = Job::new_async("40 * * * * *", move |_uuid, _lock| {
        let db = db_subn.clone();
        svc(async move {
            match crate::subscriptions::service::send_due_notices(&db, None).await {
                Ok(rep) => {
                    if rep.notices_sent > 0 || rep.notices_failed > 0 {
                        tracing::info!(
                            sent = rep.notices_sent,
                            skipped = rep.notices_skipped,
                            failed = rep.notices_failed,
                            "subscription reminders pass"
                        );
                    }
                }
                Err(e) => tracing::error!(error = %e, "subscription reminder pass failed"),
            }
            if let Ok(n) = crate::subscriptions::service::alert_bounced_notices(&db).await {
                if n > 0 {
                    tracing::info!(
                        alerted = n,
                        "subscription reminder bounces told to the owner"
                    );
                }
            }
        })
    })?;
    sched.add(job_subn).await?;

    // Job 12: EVERY 5 MINUTES, at :50 — the renewal charge job (kanban t_80381fca, Card 15). Charges
    // each due subscription once per renewal period (unique idempotency key), records the charge as
    // a purchase, advances the period, and runs the day-1/3/5/7 retry ladder. Never charges outside
    // the owner's own workspace until the renewal terms are on record.
    let db_subb = db.clone();
    let job_subb = Job::new_async("50 */5 * * * *", move |_uuid, _lock| {
        let db = db_subb.clone();
        svc(async move {
            match crate::subscriptions::service::renewal_scan(&db, None).await {
                Ok(rep) => {
                    if rep.charges_succeeded > 0
                        || rep.charges_failed > 0
                        || rep.subscriptions_canceled > 0
                        || rep.subscriptions_paused > 0
                    {
                        tracing::info!(
                            charged = rep.charges_succeeded,
                            failed = rep.charges_failed,
                            canceled = rep.subscriptions_canceled,
                            paused = rep.subscriptions_paused,
                            "subscription renewal pass"
                        );
                    }
                }
                Err(e) => tracing::error!(error = %e, "subscription renewal pass failed"),
            }
        })
    })?;
    sched.add(job_subb).await?;

    // Job 13: EVERY MINUTE, at :45 — sponsorship ending reminders (kanban t_a3ccbad0, Card 16).
    // Sends the 30, 14 and 7 day reminders that are due, after re-checking the sponsorship record; a
    // message with a blank field is HELD (never sent) and a task is raised for David.
    let db_spn = db.clone();
    let job_spn = Job::new_async("45 * * * * *", move |_uuid, _lock| {
        let db = db_spn.clone();
        svc(async move {
            match crate::sponsorships::service::send_due_reminders(&db, None).await {
                Ok(n) => {
                    if n > 0 {
                        tracing::info!(sent = n, "sponsorship reminders pass");
                    }
                }
                Err(e) => tracing::error!(error = %e, "sponsorship reminder pass failed"),
            }
        })
    })?;
    sched.add(job_spn).await?;

    // Job 14: EVERY 5 MINUTES, at :55 — the sponsorship reconcile pass (kanban t_a3ccbad0, Card 16).
    // Re-reads each sponsorship from its live bookings, moves the status (upcoming / active / ended /
    // rebooked), schedules or cancels the ending reminders, fires SponsorshipEnding on the last
    // booked day, and the day after, adds a sponsor who did not rebook to Lapsed Sponsors with the
    // city tag. Idempotent.
    let db_spr = db.clone();
    let job_spr = Job::new_async("55 */5 * * * *", move |_uuid, _lock| {
        let db = db_spr.clone();
        svc(async move {
            match crate::sponsorships::service::reconcile(&db, None).await {
                Ok(rep) => {
                    if rep.ended > 0 || rep.rebooked > 0 || rep.reminders_sent > 0 {
                        tracing::info!(
                            active = rep.active,
                            ended = rep.ended,
                            rebooked = rep.rebooked,
                            lapsed = rep.lapsed,
                            "sponsorship reconcile pass"
                        );
                    }
                }
                Err(e) => tracing::error!(error = %e, "sponsorship reconcile pass failed"),
            }
        })
    })?;
    sched.add(job_spr).await?;

    // Job 15: DAILY at 07:10 — the held-message summary (David 2026-01-01). ONE in-app notice to the
    // workspace owner per day when any public-form message is being held as possible spam, so a held
    // real lead is never invisible even though no bell was rung on arrival. Idempotent per day.
    let db_hd = db.clone();
    let job_hd = Job::new_async("0 10 7 * * *", move |_uuid, _lock| {
        let db = db_hd.clone();
        svc(async move {
            match crate::tickets::teamwork::held_daily_summary(&db).await {
                Ok(n) if n > 0 => tracing::info!(notices = n, "held-message daily summary written"),
                Ok(_) => {}
                Err(e) => tracing::error!(error = %e, "held-message daily summary failed"),
            }
        })
    })?;
    sched.add(job_hd).await?;

    // Job 16: EVERY 60 SECONDS — the consent-capture retry queue (kanban t_7832c786). A public form
    // writes its consent evidence row `queued` and tells the consent service off the request path;
    // when the service was refused, unreachable or the account was not connected yet, the row stays
    // queued and this job delivers it later with the same idempotency key. Nothing is ever invented
    // locally: a row is marked `sent` only after the service returned an event id for it.
    let db_cc = db.clone();
    let job_cc = Job::new_async("20 * * * * *", move |_uuid, _lock| {
        let db = db_cc.clone();
        svc(async move {
            let tried = crate::consent_capture::retry_queued(&db, 25).await;
            if tried > 0 {
                tracing::info!(captures = tried, "consent capture retry pass");
            }
        })
    })?;
    sched.add(job_cc).await?;

    sched.start().await?;
    tracing::info!("Flawless Follow-up background worker started (10 cron jobs)");

    Ok(())
}

/// Process queued notification items — polls notification_queue and sends via comms providers.
async fn process_notification_queue(db: &PgPool) {
    // t_d6eeea96: tenant_id / channel / to_address / body are NULLABLE in the schema, and a row
    // that lacks any of them can never be delivered. They decode as `Option` and the row is RETIRED
    // with the reason recorded below. Decoding them as `Uuid`/`String` made ONE such row fail the
    // whole-row decode and return early, so every other queued notification in that tick was
    // skipped with it — a background worker's blast radius is the whole pass, not one route.
    let items = match sqlx::query_as::<
        _,
        (
            Uuid,
            Option<Uuid>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ),
    >(
        r#"SELECT id, tenant_id, channel, to_address, subject, body, title
           FROM notification_queue
           WHERE status = 'queued'
           ORDER BY created_at ASC
           LIMIT 10"#,
    )
    .fetch_all(db)
    .await
    {
        Ok(i) => i,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to fetch notification queue items");
            return;
        }
    };

    if items.is_empty() {
        return;
    }

    tracing::info!("Processing {} notification queue items", items.len());

    for (item_id, tenant_id, channel, to_address, subject, body, title) in &items {
        // Nothing below can name a transport, a destination or a body without these four: retire the
        // row with the reason recorded instead of sending an invented substitute (t_d6eeea96).
        let (Some(tenant_id), Some(channel), Some(to_address), Some(body)) =
            (tenant_id, channel, to_address, body)
        else {
            let missing = [
                ("tenant_id", tenant_id.is_none()),
                ("channel", channel.is_none()),
                ("to_address", to_address.is_none()),
                ("body", body.is_none()),
            ]
            .iter()
            .filter(|(_, is_null)| *is_null)
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(", ");
            let _ = sqlx::query(
                "UPDATE notification_queue SET status = 'failed', error_message = $2 WHERE id = $1",
            )
            .bind(item_id)
            .bind(format!("undeliverable: NULL {missing}"))
            .execute(db)
            .await;
            tracing::warn!(item = %item_id, missing = %missing, "Notification queue row is undeliverable; retired");
            continue;
        };

        // Mark as sending
        let _ = sqlx::query("UPDATE notification_queue SET status = 'sending' WHERE id = $1")
            .bind(item_id)
            .execute(db)
            .await;

        // For in_app notifications, insert into the notifications table
        if channel == "in_app" {
            // to_address contains user_id
            // notifications.title is NOT NULL (255) with no default while notification_queue.title
            // and .subject are NULLABLE, so the title is resolved from the queue row's own labels
            // (crate::notifications::title). Naming no title raised 23502 here and the error was
            // discarded by `let _ =`, so the notification was never written at all (t_ed3c2591).
            let title =
                crate::notifications::title::resolve(title.as_deref(), subject.as_deref(), body);
            let written = match Uuid::parse_str(to_address) {
                Ok(user_id) => sqlx::query(
                    r#"INSERT INTO notifications (id, tenant_id, user_id, title, message)
                       VALUES ($1, $2, $3, $4, $5)"#,
                )
                .bind(Uuid::new_v4())
                .bind(tenant_id)
                .bind(user_id)
                .bind(title)
                .bind(body)
                .execute(db)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string()),
                Err(e) => Err(format!("to_address is not a user id: {e}")),
            };

            // `sent` is a claim that the notification exists: only make it once the INSERT landed, and
            // record the reason on the row instead — a row that claims 'sent' with zero notifications
            // written is worse than a visible failure (t_ed3c2591).
            let claim = match written {
                Ok(()) => sqlx::query(
                    "UPDATE notification_queue SET status = 'sent', sent_at = NOW() WHERE id = $1",
                )
                .bind(item_id)
                .execute(db)
                .await
                .map(|_| ()),
                Err(reason) => {
                    tracing::error!(
                        item = %item_id,
                        tenant = %tenant_id,
                        error = %reason,
                        "in_app notification not written; queue row marked failed"
                    );
                    sqlx::query(
                        "UPDATE notification_queue SET status = 'failed', error_message = $2 \
                         WHERE id = $1",
                    )
                    .bind(item_id)
                    .bind(format!("in_app notification not written: {reason}"))
                    .execute(db)
                    .await
                    .map(|_| ())
                }
            };
            if let Err(e) = claim {
                tracing::warn!(item = %item_id, error = %e, "Failed to record the in_app outcome on the queue row");
            }
            continue;
        }

        // Load delivery config from tenant settings
        let cfg = crate::communications::providers::load_delivery_config(
            db,
            *item_id,
            *tenant_id,
            channel,
            to_address,
            subject.clone(),
            body,
        )
        .await;

        // Deliver
        let outcome = crate::communications::providers::deliver(
            db,
            &cfg,
            crate::mail_compliance::CLASS_NOTIFICATION,
        )
        .await;

        if outcome.ok {
            let _ = sqlx::query(
                "UPDATE notification_queue SET status = 'sent', sent_at = NOW() WHERE id = $1",
            )
            .bind(item_id)
            .execute(db)
            .await;
            tracing::info!(item = %item_id, channel = %channel, "Notification delivered successfully");
        } else {
            let err_msg = outcome
                .error
                .clone()
                .unwrap_or_else(|| "Unknown error".to_string());
            let _ = sqlx::query(
                "UPDATE notification_queue SET status = 'failed', error_message = $2 WHERE id = $1",
            )
            .bind(item_id)
            .bind(&err_msg)
            .execute(db)
            .await;
            tracing::warn!(item = %item_id, error = %err_msg, "Notification delivery failed");
        }
    }
}

/// Evaluate all pending delayed actions that are past their execute_at time.
/// This is the core "If-Not-Then" engine — checks conditions and fires actions.
async fn evaluate_pending_delayed_actions(db: &PgPool) {
    let pending = match sqlx::query_as::<_, (Uuid,)>(
        "SELECT id FROM delayed_actions WHERE executed = false AND cancelled = false AND execute_at <= NOW() ORDER BY execute_at ASC LIMIT 100"
    ).fetch_all(db).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to fetch pending delayed actions");
            return;
        }
    };

    if pending.is_empty() {
        return;
    }

    tracing::info!("Evaluating {} pending delayed actions", pending.len());

    for (id,) in &pending {
        crate::events::dispatcher::evaluate_delayed_action(db, *id).await;
    }
}

/// Check for inactive trial accounts and record health signals.
/// Mirrors Case A/C from Steve Rosenberg's schema:
///   SELECT ... WHERE current_state = 'active' AND subscription_active = FALSE
///     AND last_activity_at < NOW() - INTERVAL '24 hours'
/// Queries business_profiles table directly (your exact schema query).
async fn check_inactive_trials(db: &PgPool) {
    // Query 1: Native CRM Swift tables (already existing)
    let native = match sqlx::query_as::<_, (Uuid, Uuid)>(
        r#"SELECT tp.tenant_id, c.id as contact_id
           FROM tenant_plans tp
           JOIN contacts c ON c.tenant_id = tp.tenant_id
           LEFT JOIN account_health ah ON ah.entity_id = c.id AND ah.entity_type = 'contact'
           WHERE tp.status = 'trialing'
             AND (ah.last_active_at IS NULL OR ah.last_active_at < NOW() - INTERVAL '24 hours')
             AND (ah.risk_level IS NULL OR ah.risk_level = 'healthy' OR ah.risk_level = 'at_risk')
           LIMIT 50"#,
    )
    .fetch_all(db)
    .await
    {
        Ok(i) => i,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to check inactive trials");
            return;
        }
    };

    // Query 2: business_profiles table (your exact schema query)
    let profiles = match sqlx::query_as::<_, (Uuid, Uuid, String, Option<String>, String)>(
        // the consumer needs a string: `tracing` Display, the "Business: {}" sentence and the
        // delayed action's JSON template var. COALESCE names the empty value the schema cannot
        // express (column is NULLABLE with no default) instead of failing the whole query (t_d6eeea96)
        r#"SELECT bp.id, u.id as user_id, u.email, u.phone, COALESCE(bp.business_name, '')
           FROM business_profiles bp
           JOIN users u ON bp.user_id = u.id
           WHERE bp.unit = 'saas'
             AND bp.current_state = 'active'
             AND bp.subscription_active = FALSE
             AND bp.last_activity_at < NOW() - INTERVAL '24 hours'
           LIMIT 50"#,
    )
    .fetch_all(db)
    .await
    {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to check inactive trials via business_profiles");
            vec![]
        }
    };

    // Process native records
    for (tenant_id, contact_id) in &native {
        tracing::info!(tenant = %tenant_id, contact = %contact_id, "Inactive trial detected (native)");
        crate::monitoring::engine::record_signal(
            db,
            *tenant_id,
            "contact",
            *contact_id,
            "days_inactive",
            1,
        )
        .await;
    }

    // Process business_profiles records — fetch tenant_id from users table
    for (bp_id, user_id, email, _phone, business_name) in &profiles {
        if let Some(tenant_id) =
            sqlx::query_scalar::<_, Option<Uuid>>("SELECT tenant_id FROM users WHERE id = $1")
                .bind(user_id)
                .fetch_one(db)
                .await
                .unwrap_or(None)
        {
            tracing::info!(user = %user_id, business = %business_name, "Inactive trial detected (business_profiles)");

            // AI-powered churn assessment
            let assessment = engine::assess_churn_risk(db, tenant_id, *user_id).await;

            // Record health signal
            crate::monitoring::engine::record_signal(
                db,
                tenant_id,
                "contact",
                *user_id,
                "days_inactive",
                1,
            )
            .await;

            // AI-selected template based on churn risk
            let template_slug =
                engine::select_template("inactive_trial", assessment.churn_probability);

            // AI-suggested channel
            let channel_suggestion =
                engine::suggest_channel(db, tenant_id, *user_id, "inactive_trial").await;
            let channel = &channel_suggestion.recommended_channel;

            tracing::info!(user = %user_id, churn = %assessment.churn_probability, template = %template_slug, channel = %channel, "AI-selected follow-up strategy");

            // Queue a follow-up in followup_queue (your schema) with AI-selected template.
            //
            // Two things were wrong here and both were invisible: the row is keyed on the PROFILE
            // (`business_profile_id` REFERENCES business_profiles(id)), so binding `user_id` answered
            // `23503 ... is not present in table "business_profiles"` — no inactive trial ever got a
            // follow-up row (measured live 2026-09-25: 0 rows for the two slugs job 2 writes, while
            // the sibling legs wrote one per tick). `channel` is the `channel_type` ENUM, hence the
            // cast (the same class of swallowed write, t_2cc3384f; suggest_channel only ever returns
            // email/sms/hybrid, all three of which are enum labels).
            //
            // This INSERT is also the escalation's ONLY idempotency guard (t_7de2edde): the three
            // writes below are ONE product event ("this inactive trial was escalated"), so the row
            // carrying the customer-facing half claims the event for the window in the same
            // statement, and the other two legs fire only when the claim succeeds. What this
            // replaces re-escalated the same profile on EVERY 5-minute tick for ever (measured:
            // 939 executed `delayed_actions` rows for ONE tenant in 3 days, ~288 escalation
            // notifications per day). `rows_affected() == 1` means this tick owns the window; `0`
            // means another tick already escalated inside it. The decisions, stated so they cannot
            // drift: window = 24 h, the same interval this job uses to call a profile inactive, and a
            // cadence a human can act on — deliberately NOT the 1 h of
            // check_abandoned_directory_signups (a call-back prompt every hour is still spam);
            // scoped to this job's own template slugs, so the unrelated producer that writes a
            // profile's queue (the manual POST /api/account-health/check route writes
            // 'trial_reactivation') neither blocks nor is blocked by this guard; a CANCELLED row
            // still counts, because the escalation happened and re-nudging the instant a human
            // cancels it is exactly the unguarded behaviour being fixed; and a failed claim records
            // NOTHING in all three legs, loudly, rather than falling back to an unguarded write —
            // the ledger IS the row being written.
            let claimed = sqlx::query(
                r#"INSERT INTO followup_queue (id, business_profile_id, scheduled_for, channel, template_slug)
                   SELECT $1, $2, NOW(), $3::channel_type, $4
                   WHERE NOT EXISTS (
                     SELECT 1 FROM followup_queue fq
                     WHERE fq.business_profile_id = $2
                       AND fq.template_slug IN ('saas_trial_inactive_24h', 'saas_trial_critical_re_engagement')
                       AND fq.created_at > NOW() - INTERVAL '24 hours'
                   )"#,
            )
            .bind(Uuid::new_v4())
            .bind(*bp_id)
            .bind(channel)
            .bind(template_slug)
            .execute(db)
            .await;

            match claimed {
                Ok(r) if r.rows_affected() == 1 => {}
                Ok(_) => {
                    tracing::info!(profile = %bp_id, user = %user_id, business = %business_name, template = %template_slug, "Inactive-trial escalation already recorded for this profile inside the 24h window; nothing written this tick");
                    continue;
                }
                Err(e) => {
                    tracing::error!(profile = %bp_id, user = %user_id, error = %e, "Inactive-trial escalation could not be claimed (followup_queue write failed); nothing written this tick");
                    continue;
                }
            }

            // If critical risk, escalate to human intervention
            if engine::should_escalate_to_human(&assessment).await {
                tracing::warn!(user = %user_id, churn = %assessment.churn_probability, "AI escalation: contact needs human callback");
                let message = format!(
                    "CRITICAL: {} at {:.0}% churn risk. Business: {}. Intervention: {}",
                    email,
                    assessment.churn_probability * 100.0,
                    business_name,
                    assessment.intervention
                );
                // This escalation has no label of its own, and notifications.title is NOT NULL: the
                // title is the first 255 characters of this same message (t_ed3c2591).
                let title = crate::notifications::title::resolve(None, None, &message);
                if let Err(e) = sqlx::query(
                    r#"INSERT INTO notifications (id, tenant_id, user_id, title, message)
                       VALUES ($1, $2, $3, $4, $5)"#,
                )
                .bind(Uuid::new_v4())
                .bind(tenant_id)
                .bind(user_id)
                .bind(title)
                .bind(&message)
                .execute(db)
                .await
                {
                    tracing::error!(user = %user_id, tenant = %tenant_id, error = %e, "Churn-risk escalation notification not written");
                }
            }

            // Also queue via delayed_actions (native) with AI-selected template.
            // Gated on the claim above: one product event, so the three legs must not diverge (a
            // failure here is logged, not swallowed — a silent leg is how this spammed for 3 days).
            if let Err(e) = sqlx::query(
                r#"INSERT INTO delayed_actions (id, tenant_id, condition_type, condition_config, action_type, action_config, execute_at)
                   VALUES ($1, $2, 'timeout', '{}'::jsonb, 'send_email',
                           $3::jsonb || jsonb_build_object('template_slug', $4),
                           NOW())"#
            )
            .bind(Uuid::new_v4()).bind(tenant_id)
            .bind(serde_json::json!({
                "to_entity": "contact",
                "entity_id": user_id,
                "template_type": "ai_recommended",
                "stage_title": "Reactivate Your Trial",
                "business_name": business_name,
                "email": email,
                "churn_probability": assessment.churn_probability
            }))
            .bind(template_slug)
            .execute(db).await
            {
                tracing::error!(profile = %bp_id, user = %user_id, tenant = %tenant_id, error = %e, "Inactive-trial escalation delayed action not written");
            }
        }
    }
}

/// Recalculate health scores based on last_activity for all active entities.
async fn recalculate_health_scores(db: &PgPool) {
    // Find contacts who haven't been active in 7 days across active tenants
    // `tp.tenant_id` is the JOIN's own key (tenant_plans.tenant_id is NOT NULL) and is equal to
    // `ah.tenant_id` on every returned row, so naming it states the non-nullability the join already
    // guarantees; `ah.entity_id` decodes as Option and a row without one is skipped (t_d6eeea96).
    let old = match sqlx::query_as::<_, (Uuid, Option<Uuid>, i32)>(
        r#"SELECT tp.tenant_id, ah.entity_id,
                  EXTRACT(DAY FROM (NOW() - ah.last_active_at))::int as inactive_days
           FROM account_health ah
           JOIN tenant_plans tp ON tp.tenant_id = ah.tenant_id
           WHERE tp.status IN ('active', 'trialing')
             AND ah.risk_level != 'churned'
             AND ah.last_active_at < NOW() - INTERVAL '7 days'
           LIMIT 100"#,
    )
    .fetch_all(db)
    .await
    {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to scan old health records");
            return;
        }
    };

    for (tid, eid, days) in &old {
        // An account_health row with no entity id is not addressable: record_signal upserts on
        // tenant_id + entity_type + entity_id, so a NULL here would score an invented entity.
        let Some(eid) = eid else {
            tracing::warn!(tenant = %tid, "account_health row has a NULL entity_id; skipped");
            continue;
        };
        crate::monitoring::engine::record_signal(db, *tid, "contact", *eid, "days_inactive", *days)
            .await;
    }

    if !old.is_empty() {
        tracing::info!(
            "Health recalculation complete: {} accounts penalized",
            old.len()
        );
    }
}

/// Case A: Directory Abandoned Sign-up (15-Minute Window)
/// A user paid for a directory listing but walked away before completing their profile.
/// Looks for profiles stuck in pending_onboarding with no new profile updates in 15 minutes.
/// Dedup guard: skip if we already queued a follow-up in the last hour.
/// Matches the exact query:
///   SELECT bp.id, u.email, u.phone, u.first_name, bp.business_name
///   FROM business_profiles bp
///   JOIN users u ON bp.user_id = u.id
///   WHERE bp.unit = 'directory'
///    AND bp.current_state = 'pending_onboarding'
///    AND bp.last_activity_at < NOW() - INTERVAL '15 minutes'
///    AND NOT EXISTS (
///      SELECT 1 FROM followup_queue fq
///      WHERE fq.business_profile_id = bp.id
///      AND fq.created_at > NOW() - INTERVAL '1 hour'
///    );
async fn check_abandoned_directory_signups(db: &PgPool) {
    // The two uuid elements come from the JOIN: `u.tenant_id` is NOT NULL in the schema, and
    // `bp.user_id` is the join key itself. COALESCE names that non-nullability inside the statement so
    // the decode type is provably right and the auditor stops judging the position against the other
    // table's NULLABLE `tenant_id` (t_b25a9002 — behaviour identical: the fallbacks are dead code).
    let abandoned = match sqlx::query_as::<_, (Uuid, Uuid, Uuid, String, Option<String>, Option<String>, String)>(
        r#"SELECT bp.id, u.id as user_id, COALESCE(u.tenant_id, bp.tenant_id), u.email, u.phone, u.first_name, COALESCE(bp.business_name, '')
           FROM business_profiles bp
           JOIN users u ON bp.user_id = u.id
           WHERE bp.unit = 'directory'
             AND bp.current_state = 'pending_onboarding'
             AND bp.last_activity_at < NOW() - INTERVAL '15 minutes'
             AND NOT EXISTS (
               SELECT 1 FROM followup_queue fq
               WHERE fq.business_profile_id = bp.id
               AND fq.created_at > NOW() - INTERVAL '1 hour'
             )
           LIMIT 50"#
    ).fetch_all(db).await {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to check abandoned directory signups");
            return;
        }
    };

    if abandoned.is_empty() {
        return;
    }

    tracing::info!(count = %abandoned.len(), "Directory abandoned sign-ups detected");

    for (bp_id, _user_id, tenant_id, email, phone, first_name, business_name) in &abandoned {
        // AI-suggested channel based on their engagement history (if any)
        let channel_suggestion =
            engine::suggest_channel(db, *tenant_id, *_user_id, "abandoned_signup").await;
        let channel = &channel_suggestion.recommended_channel;
        let template_slug = "directory_abandoned_15min";

        tracing::info!(business = %business_name, channel = %channel, "AI-recommended channel for abandoned signup");

        // Queue a follow-up action with AI-recommended channel (`channel_type` ENUM -> cast, see
        // check_inactive_trials above; same measured defect, t_2cc3384f).
        let _ = sqlx::query(
            r#"INSERT INTO followup_queue (id, business_profile_id, scheduled_for, channel, template_slug)
               VALUES ($1, $2, NOW(), $3::channel_type, $4)"#
        )
        .bind(Uuid::new_v4()).bind(bp_id).bind(channel).bind(template_slug)
        .execute(db).await;

        // Also insert into delayed_actions (native) with AI-recommended channel
        let _ = sqlx::query(
            r#"INSERT INTO delayed_actions (id, tenant_id, condition_type, condition_config, action_type, action_config, execute_at)
               VALUES ($1, $2, 'timeout', '{}'::jsonb, 'send_email',
                       $3::jsonb || jsonb_build_object('template_slug', $4),
                       NOW())"#
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(serde_json::json!({
            "to_email": email,
            "to_phone": phone,
            "first_name": first_name,
            "business_name": business_name,
            "template_type": "checklist",
            "stage_title": "Complete Your Directory Profile",
            "ai_recommended_channel": channel
        }))
        .bind(template_slug)
        .execute(db).await;
    }
}

/// How long a row may sit at `status = 'sending'` before its delivery is presumed dead.
///
/// A tick sends at most 10 messages and every provider call is bounded (15 s on the HTTP providers,
/// 10 s on the SMTP dial), so a LIVE tick finishes inside ~3 minutes. 30 minutes is a ~10x margin:
/// a row older than this cannot belong to a running tick.
const STALE_SENDING_MINUTES: i32 = 30;

/// Return rows stranded at `status = 'sending'` to the queue.
///
/// WHY (2026-12-10, the email lane's missing reap arm): `deliver_queued_messages` claims a row
/// (`queued -> sending`) and sends it in the SAME tick. If the process dies mid-send — a deploy
/// restart, an OOM kill, a cancelled future — nothing ever moves the row again: it is not `queued`
/// (so no tick looks at it), not `failed` (so the console's "Failed email sends" panel does not list
/// it), and it carries no reason. The message is silently lost. The `delivery_job` outbox already
/// reaps its stale `in_flight` rows; this is the same arm for the email lane.
///
/// An interrupted attempt COUNTS as an attempt: the provider may already have accepted the message
/// before the process died, so a free retry would both hide the interruption and risk an unbounded
/// retry loop. At the attempt ceiling the row is retired as `failed` WITH the interruption in its
/// reason, which puts it in front of a person in the console's failure panel (with its Retry).
async fn reap_stale_sending(db: &PgPool) {
    // At/over the attempt ceiling: retire it with a reason a person can act on.
    let retired = sqlx::query(
        r#"UPDATE outbound_messages
              SET status = 'failed',
                  claimed_at = NULL,
                  scheduled_at = NULL,
                  retry_count = COALESCE(retry_count, 0) + 1,
                  error_message = 'interrupted: the send did not finish within ' ||
                                  $1::text || ' minutes and no attempts remain - the provider may ' ||
                                  'or may not have accepted the message'
            WHERE status = 'sending'
              AND COALESCE(claimed_at, created_at) < NOW() - make_interval(mins => $1)
              AND COALESCE(retry_count, 0) + 1 >= COALESCE(max_retries, 3)
          RETURNING id"#,
    )
    .bind(STALE_SENDING_MINUTES)
    .fetch_all(db)
    .await;

    // Below the ceiling: back to the queue, counted, with the interruption kept as the reason.
    let requeued = sqlx::query(
        r#"UPDATE outbound_messages
              SET status = 'queued',
                  claimed_at = NULL,
                  scheduled_at = NOW(),
                  retry_count = COALESCE(retry_count, 0) + 1,
                  error_message = 'interrupted: the send did not finish within ' ||
                                  $1::text || ' minutes (attempt ' ||
                                  (COALESCE(retry_count, 0) + 1)::text || ' of ' ||
                                  COALESCE(max_retries, 3)::text || ') - retried; the provider may ' ||
                                  'already have accepted the first attempt'
            WHERE status = 'sending'
              AND COALESCE(claimed_at, created_at) < NOW() - make_interval(mins => $1)
              AND COALESCE(retry_count, 0) + 1 < COALESCE(max_retries, 3)
          RETURNING id"#,
    )
    .bind(STALE_SENDING_MINUTES)
    .fetch_all(db)
    .await;

    match (retired, requeued) {
        (Ok(ret), Ok(req)) => {
            if !ret.is_empty() || !req.is_empty() {
                tracing::warn!(
                    requeued = req.len(),
                    retired = ret.len(),
                    "outbound email: recovered rows stranded at 'sending' (a send was interrupted mid-flight)"
                );
            }
        }
        (Err(e), _) | (_, Err(e)) => {
            tracing::error!(error = %e, "outbound email: the stale-in-flight reap failed this tick");
        }
    }
}

/// Process queued email messages from outbound_messages table.
///
/// Picks up rows that are `queued` AND due — `scheduled_at` is NULL on a fresh message and set to
/// now+backoff when a transient failure requeues it, so a failing provider is not hammered. Each
/// row is claimed (a conditional UPDATE, so two overlapping ticks cannot both send it), then the
/// attempt is recorded through the ONE policy in `providers::record_attempt`:
/// sent with the provider's message id / permanent failure / requeued with backoff.
async fn deliver_queued_messages(db: &PgPool) {
    // Same rule as process_notification_queue: tenant_id / to_address / body are NULLABLE and a row
    // missing any of them is deterministically undeliverable — retire it through the ONE attempt
    // policy (permanent failure) instead of aborting the whole tick with a decode error (t_d6eeea96).
    let messages = match sqlx::query_as::<
        _,
        (
            Uuid,
            Option<Uuid>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<Uuid>,
            bool,
        ),
    >(
        r#"SELECT id, tenant_id, to_address, body, subject, automation_domain, contact_id, is_html
           FROM outbound_messages
           WHERE status = 'queued' AND channel = 'email'
             AND (scheduled_at IS NULL OR scheduled_at <= NOW())
           ORDER BY created_at ASC
           LIMIT 10"#,
    )
    .fetch_all(db)
    .await
    {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to fetch queued messages");
            return;
        }
    };

    if messages.is_empty() {
        return;
    }

    tracing::info!("Processing {} due queued messages", messages.len());

    for (msg_id, tenant_id, to_address, body, subject, automation_domain, _contact_id, _is_html) in
        &messages
    {
        let (Some(tenant_id), Some(to_address), Some(body)) = (tenant_id, to_address, body) else {
            let missing = [
                ("tenant_id", tenant_id.is_none()),
                ("to_address", to_address.is_none()),
                ("body", body.is_none()),
            ]
            .iter()
            .filter(|(_, is_null)| *is_null)
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(", ");
            let outcome = crate::communications::providers::DeliveryOutcome::permanent(format!(
                "undeliverable: NULL {missing}"
            ));
            if let Err(e) =
                crate::communications::providers::record_attempt(db, *msg_id, &outcome).await
            {
                tracing::error!(msg = %msg_id, error = %e, "Failed to record an undeliverable message");
            }
            tracing::warn!(msg = %msg_id, missing = %missing, "Queued message is undeliverable; recorded as a permanent failure");
            continue;
        };

        // Claim it. Anything already moved on (another tick, the UI send path) is skipped. `claimed_at`
        // is what lets `reap_stale_sending` tell a row being sent from one whose sender died mid-flight.
        let claimed = sqlx::query(
            "UPDATE outbound_messages SET status = 'sending', claimed_at = NOW() \
              WHERE id = $1 AND status = 'queued'",
        )
        .bind(msg_id)
        .execute(db)
        .await
        .map(|r| r.rows_affected())
        .unwrap_or(0);
        if claimed == 0 {
            continue;
        }

        // Load the delivery config — this is where the transport is resolved. A message queued on
        // the AUTOMATION lane (automation_domain set) resolves to the account's mg.<domain>
        // subdomain; an ordinary message keeps the workspace BYOK / platform resolution
        // (kanban t_044d5d62).
        let cfg = match automation_domain.as_deref() {
            Some(dom) => {
                crate::communications::providers::load_automation_delivery_config(
                    db,
                    *msg_id,
                    *tenant_id,
                    dom,
                    to_address,
                    subject.clone(),
                    body,
                )
                .await
            }
            None => {
                crate::communications::providers::load_delivery_config(
                    db,
                    *msg_id,
                    *tenant_id,
                    "email",
                    to_address,
                    subject.clone(),
                    body,
                )
                .await
            }
        };

        // The tracked-link rewrite no longer sits here: it lives in `providers::deliver`, the ONE
        // gate every email passes (kanban t_e7e0e030 — automation, campaign and inbox sends call
        // deliver directly and never pass through this worker).

        let outcome =
            crate::communications::providers::deliver(db, &cfg, crate::mail_compliance::CLASS_BULK)
                .await;

        match crate::communications::providers::record_attempt(db, *msg_id, &outcome).await {
            Ok(record) => tracing::info!(
                msg = %msg_id,
                transport = cfg.transport.as_str(),
                result = ?record,
                "Email delivery attempt recorded"
            ),
            Err(e) => {
                tracing::error!(msg = %msg_id, error = %e, "Failed to record the delivery attempt")
            }
        }
    }
}

/// Drain `followup_queue` — the step that was missing.
///
/// Measured 2026-10-02: the table had two WRITERS (stale-trial reactivation in
/// `monitoring/account_health_handler.rs`, inactive-trial escalation here) and READERS in the AI action
/// surface reporting pending / executed / OVERDUE — but **nothing ever set `is_executed`**, so a follow-up
/// could be queued and then sit pending for ever. The queue had producers and a dashboard and no
/// consumer, and its "overdue" figure reported a backlog nothing was able to clear.
///
/// It hands delivery to `outbound_messages` rather than sending directly: that pipeline already claims
/// rows (`status='sending' WHERE status='queued'`) and owns provider knowledge. One delivery path, not two.
///
/// Two ordering decisions, stated so they cannot drift:
///   * the CLAIM comes first (UPDATE ... RETURNING), so a tick and a concurrent caller cannot both deliver
///     the same follow-up — the same reason the writers claim instead of check-then-insert;
///   * `FOR UPDATE SKIP LOCKED` so a second worker does not block on the rows this one has taken.
async fn process_followup_queue(db: &PgPool) {
    let claimed = sqlx::query_as::<_, (Uuid, Uuid, String, String)>(
        r#"UPDATE followup_queue SET is_executed = true, executed_at = NOW()
            WHERE id IN (
              SELECT id FROM followup_queue
               WHERE is_executed = false AND is_cancelled = false AND scheduled_for <= NOW()
               ORDER BY scheduled_for ASC
               LIMIT 25
               FOR UPDATE SKIP LOCKED
            )
        RETURNING id, business_profile_id, channel::text, template_slug"#,
    )
    .fetch_all(db)
    .await;

    let rows = match claimed {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "followup_queue: claim failed; nothing drained this tick");
            return;
        }
    };
    if rows.is_empty() {
        return;
    }

    let mut queued = 0usize;
    let mut skipped = 0usize;

    for (id, profile_id, channel, template_slug) in rows {
        // Who the follow-up is for: the business profile's owning user.
        let recipient = sqlx::query_as::<_, (Option<String>, Option<Uuid>)>(
            "SELECT u.email, u.tenant_id FROM business_profiles bp JOIN users u ON u.id = bp.user_id WHERE bp.id = $1",
        )
        .bind(profile_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();

        let (email, tenant_id) = match recipient {
            Some((Some(email), Some(tenant))) => (email, tenant),
            _ => {
                // A queued follow-up with nobody to send it to cannot be delivered. Cancel it WITH a log
                // rather than leaving it pending for ever to inflate the overdue counter.
                let _ = sqlx::query("UPDATE followup_queue SET is_cancelled = true WHERE id = $1")
                    .bind(id)
                    .execute(db)
                    .await;
                skipped += 1;
                tracing::warn!(followup = %id, profile = %profile_id,
                    "followup_queue: no reachable email for this profile; row cancelled, not delivered");
                continue;
            }
        };

        // The tenant's own template wins; a same-named template from another tenant is the fallback, so a
        // tenant that never customised a seeded template still gets a real body instead of silence.
        let tmpl = sqlx::query_as::<_, (Option<String>, String)>(
            r#"SELECT subject, body FROM message_templates
                WHERE name = $1
                ORDER BY (tenant_id = $2) DESC, created_at DESC
                LIMIT 1"#,
        )
        .bind(&template_slug)
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();

        let (subject, body) = tmpl.unwrap_or_else(|| {
            (
                Some(format!("Following up ({})", template_slug)),
                format!(
                    "This is a scheduled follow-up ({}) for your account.",
                    template_slug
                ),
            )
        });

        // Hand it to the pipeline that already knows how to deliver.
        let inserted = sqlx::query(
            r#"INSERT INTO outbound_messages (id, tenant_id, channel, to_address, subject, body, status)
               VALUES ($1, $2, $3, $4, $5, $6, 'queued')"#,
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(&channel)
        .bind(&email)
        .bind(&subject)
        .bind(&body)
        .execute(db)
        .await;

        if inserted.is_ok() {
            queued += 1;
        } else {
            skipped += 1;
            tracing::warn!(followup = %id, "followup_queue: could not hand off to outbound_messages");
        }
    }

    tracing::info!(
        queued,
        skipped,
        "followup_queue drained (claimed rows are marked executed)"
    );
}

/// Release booking holds that have run out.
///
/// A hold that expired used to leave two lies on screen: the booking still read `held`, and the slot still
/// looked taken, even though availability had already stopped counting it. Nothing swept them, so an
/// abandoned booking parked inventory indefinitely. This flips the state and frees the slot — and it only
/// frees a slot that has no other live booking on it.
pub async fn release_expired_holds(db: &PgPool) {
    let expired = sqlx::query_as::<_, (Uuid, Option<Uuid>)>(
        "UPDATE booking_bookings SET status = 'expired'
          WHERE status = 'held' AND hold_expires_at <= now()
          RETURNING id, slot_id",
    )
    .fetch_all(db)
    .await;
    let rows = match expired {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "hold sweep could not expire bookings");
            return;
        }
    };
    if rows.is_empty() {
        return;
    }
    // Their orders go too, unless something else on the same order is still live.
    let _ = sqlx::query(
        "UPDATE booking_orders o SET status = 'expired'
          WHERE o.status = 'held'
            AND o.hold_expires_at IS NOT NULL AND o.hold_expires_at <= now()
            AND NOT EXISTS (SELECT 1 FROM booking_bookings b
                             WHERE b.order_id = o.id
                               AND b.status IN ('held','confirmed'))",
    )
    .execute(db)
    .await;

    for (_, slot_id) in &rows {
        if let Some(slot) = slot_id {
            let _ = sqlx::query(
                "UPDATE booking_slots s SET status = 'open'
                  WHERE s.id = $1 AND s.status = 'held'
                    AND NOT EXISTS (SELECT 1 FROM booking_bookings b
                                     WHERE b.slot_id = s.id
                                       AND (b.status = 'confirmed'
                                            OR (b.status = 'held' AND b.hold_expires_at > now())))",
            )
            .bind(slot)
            .execute(db)
            .await;
        }
    }
    // CARD 19 — WAITING LIST: a hold that ran out frees its time again; offer it to the first
    // person waiting on that calendar (one per release).
    let ids: Vec<Uuid> = rows.iter().map(|(id, _)| *id).collect();
    let cals: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT r.calendar_id FROM booking_bookings b
           JOIN booking_resources r ON r.id = b.resource_id
          WHERE b.id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for cal in cals {
        let _ = crate::booking::service::offer_waiting(db, cal).await;
    }
    tracing::info!(released = rows.len(), "expired booking holds released");
}
