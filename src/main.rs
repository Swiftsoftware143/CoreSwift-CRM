#![allow(clippy::all)]
//! CRM Swift — Multi-account Lead Management Operating System
//!
//! Each "account" is backed by a DB tenant. "Team members" are users under an account.
//! This is the main entry point for the Axum-based REST API server.
//! The server provides a fully-featured CRM with contacts, pipelines,
//! lead scoring, automation, and integration capabilities.

pub mod account;
pub mod account_match;
pub mod admin_actions;
pub mod affiliate_provision;
/// Operator agents: the channel-neutral draft store and the ONE approval queue (kanban
/// t_ab92eb5a). Session OR the workspace's own `csk_` key on every route — see
/// `src/agent_drafts/mod.rs`.
pub mod agency;
pub mod agent;
pub mod agent_api;
pub mod agent_drafts;
pub mod ai;
mod alerts;
pub mod analytics;
mod api_proxy;
/// The `/api/v1` product surface (kanban t_21b29b36): tags, assignment and analytics over an issued
/// key OR a console session, on the console's own handlers. See `src/api_v1/mod.rs`.
pub mod api_v1;
/// The daily call list (kanban t_60fb3c21): "Call today", up to 25 people ranked by reason.
pub mod app_cards;
pub mod audit;
pub mod auth;
pub mod automation;
pub mod badge;
/// GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17): the bid book, its deadline reminders and
/// the rule that a bid contact is never messaged automatically.
pub mod bids;
pub mod billing;
pub mod billing_instructions;
mod body_deadline;
pub mod booking;
pub mod bookings;
pub mod branding;
mod broadcasts;
/// THE business record (kanban t_f88afff0): one row per workspace, the only source of the
/// business.* / sender.* merge tokens. See `src/business_profile.rs`.
pub mod business_profile;
pub mod cadence;
pub mod calendar_host;
/// CARD 21 — the CoreSwift calendar add-on (coreswift-calendar-options).
pub mod calendar_options;
pub mod calendar_sync;
pub mod call_list;
pub mod campaigns;
pub mod canvas_host;
pub mod checklists;
pub mod checkout_abandon;
pub mod client_portal;
pub mod communications;
pub mod companies;
mod config;
pub mod consent_api;
pub mod consent_capture;
pub mod consent_layer;
pub mod contacts;
pub mod contacts_internal;
pub mod csv_handler;
pub mod custom_objects;
pub mod dashboard;
pub mod data_mapping;
/// CardDAV (kanban t_c335f8fa) — Apple Contacts / Thunderbird / Outlook sync, and the app passwords
/// that let them sign in. The shared DAV framework the CalDAV card extends.
pub mod dav;
mod db;
pub mod deals;
/// THE DISPATCH ARM (kanban t_e5e36ed6): the fulfilment half of a booking — jobs, contractors,
/// the forward-only status machine and the outbound `job.status_changed`.
pub mod dispatch;
mod docs_serve;
pub mod domain_redirects;
pub mod email;
pub mod email_templates;
mod errors;
pub mod esign;
pub mod events;
pub mod external_api;
mod features;
pub mod feedback;
pub mod google_calendar;
pub mod growth;
pub mod helpdesk;
pub mod image_store;
pub mod import_host;
pub mod import_mcp;
pub mod inbound;
pub mod incentiveswift;
pub mod industries;
pub mod industry_packs;
pub mod integration_center;
pub mod integrations;
/// "Mark job done" (kanban t_7b2f3629): the button on a deal and a booking that starts the JobDone
/// automation trigger.
pub mod job_done;
pub mod lead_capture;
/// The per-account LEGAL LIBRARY (David fleet standard, 2026-12-15): one legal document row per
/// `(workspace, doc_key)`, inherited by campaigns / rewards / lead-capture forms, with a per-item
/// override column that stays NULL unless the owner overrides that item. See `src/legal_library/`.
pub mod legal_library;
pub mod lists;
pub mod lists_internal;
pub mod mail_compliance;
pub mod mail_digest;
pub mod mcp_door;
/// The per-account MEDIA LIBRARY (kanban t_0db3e0ed): logos, email images and avatars stored
/// ONCE per workspace; every surface references the asset's stable public link.
pub mod media_library;
/// The ONE merge-token vocabulary (kanban t_f88afff0). See `src/merge_tokens.rs`.
pub mod merge_tokens;
pub mod sms_compliance;
/// THE TRASH (David 2026-12-31): deleted contacts and deals stay restorable for 30 days.
pub mod trash;
// MESSAGE CAP (kanban t_3381e438): the per-contact count across channels, the waiting list and
// the drop — 2 per 24 hours / 5 per 7 days, with the text sub-cap inside it.
pub mod message_cap;
// QUOTES (kanban t_6adfc57b, Card 4): the product/service list is the existing `products`
// table; this module adds quote records with versions, the branded customer page, the statuses,
// the triggers and the PDF.
pub mod messages;
pub mod module_registry;
pub mod monitoring;
pub mod quotes;
// INVOICES AND PAYMENTS (kanban t_b921e0e6, Card 6): invoice records, the customer pay page, ONE
// payment connector (NMI or Electronic Payments), recorded cash/cheque payments and payment links.
pub mod invoices;
// MONEY LEFT ON THE TABLE (kanban t_8b1f5c98): the four groups of people this account is
// leaving money on — one screen, one report, one draft door.
pub mod money_left;
// WIN-BACK BUILDER AND REPORT (kanban t_8b82d1c2, Card 9): four-step setup that creates a NORMAL
// automation in draft, the preview count, the quiet definition and the report.
#[cfg(test)]
mod gap_tests;
pub mod hub_provision;
pub mod milestones;
pub mod native_apps;
/// Public newsletter subscribe door (kanban t_b6748c6a) — the per-list anonymous page and JSON
/// arms Letterman's contact-sync posts a city subscriber to.
pub mod newsletter_public;
/// AI next step on the contact record (kanban t_b1f2de71).
pub mod next_step;
pub mod notifications;
pub mod observability;
pub mod outbox;
/// THREE selectable payment processors + ONE active per workspace (kanban t_4241f51d).
pub mod payment_processors;
pub mod personal_api_keys;
pub mod pipelines;
pub mod plan_requests;
pub mod plans;
pub mod playbook_library;
pub mod playbooks;
pub mod portfolio;
pub mod presence;
pub mod private_email;
pub mod products;
pub mod profile;
pub mod provider_keys;
pub mod rate_limiter;
/// Referrals (kanban t_7b2f3629): a personal link per customer, the referred contact tied to the
/// sender, and the one reward for a referral.
pub mod referrals;
pub mod round_robin;
/// A sale either names the person who bought it or says so out loud (kanban t_939b2e68).
pub mod sales_linkage;
pub mod scoring;
pub mod secret_box;
pub mod security;
pub mod sender_identity;
pub mod sequence_events;
pub mod signatures;
pub mod sql_json;
pub mod subscriptions;
// SPONSORSHIP RECORDS AND REBOOKING (kanban t_a3ccbad0, Card 16).
pub mod sponsorships;
pub mod support_widgets;
pub mod tag_provision_handler;
pub mod tags;
pub mod tasks;
pub mod telnyx;
pub mod templates;
pub mod tenant_context;
pub mod tenant_purge;
pub mod tenants_internal;
pub mod test_rows;
mod text_util;
pub mod tickets;
pub mod tracked_links;
pub mod training;
pub mod webhook;
pub mod webhooks;
pub mod win_back;
pub mod worker;
pub mod workspaces;

use axum::{
    http::{HeaderValue, StatusCode},
    response::IntoResponse,
    routing::get,
    Router,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::signal;
use tower_http::{compression::CompressionLayer, cors::CorsLayer, trace::TraceLayer};
use tracing_subscriber::EnvFilter;

/// Application state shared across all handlers
#[derive(Clone)]
pub struct AppState {
    pub db: sqlx::PgPool,
    /// The Redis connection manager. `None` exists in exactly ONE boot mode — the dbfree route
    /// proof (`crm-swift check-routes`, kanban t_6edaed8c) — where the graph is constructed with
    /// no database, no cache and no socket at all. No handler runs in that mode, and every caller
    /// treats an absent cache exactly like an unreachable one (the documented fail-open for the
    /// logout blacklist), so serving code never depends on this being `Some`.
    pub redis: Option<redis::aio::ConnectionManager>,
    pub config: config::AppConfig,
    /// Built ONCE at startup and shared. Measured 2026-10-02: `RateLimiterState` was defined and its
    /// middlewares written, but NOTHING ever constructed it and it was not on the state — so the
    /// middlewares could not have been mounted even if someone had tried. That is why the rate limiter
    /// was decorative.
    pub rate_limiter: crate::rate_limiter::RateLimiterState,
    /// The private Cloudflare R2 bucket that holds client-portal documents (kanban t_adec685a).
    /// `None` = this deployment has no bucket wired, and the portal says so instead of writing bytes
    /// into Postgres — see `client_portal::r2` for why that is the honest failure.
    pub r2: Option<crate::client_portal::r2::R2>,
    /// CARD 21 — the calendar add-on engine (round robin, collective, recurring, service menu,
    /// group seats, service-area routing, dispatch, /v1 API, webhooks, iCal, MCP). Built ONCE at
    /// boot from the app pool; the routers in `calendar_options` hold the same Arc.
    pub calendar_options: Arc<coreswift_calendar_options::engine::Engine>,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState")
            .field("config", &self.config)
            .finish()
    }
}

impl AppState {
    /// The state the ROUTE PROOF builds the graph with (kanban t_6edaed8c).
    ///
    /// Real config, LAZY pools (sqlx dials nothing until the first acquire, and `build_router`
    /// acquires nothing), NO Redis handle, no bucket — and the synthetic install tenant
    /// (`Uuid::nil()`) as the only tenant this state could ever name, because a host running a
    /// deploy proof has no customer workspace to act as. Constructing the graph through this state
    /// runs no query and opens no listener, which is what lets `bin/deploy-app.sh` step 0f run the
    /// boot proof with `DATABASE_URL` pointed at an UNREACHABLE endpoint: a graph that panics is
    /// refused BEFORE any migration has touched the live schema, so the previous image can still
    /// start (the rollback path this card exists to keep open).
    pub fn dbfree_for_route_proof(config: &config::AppConfig) -> Self {
        let install_tenant = uuid::Uuid::nil();
        tracing::info!(
            install_tenant = %install_tenant,
            "route proof: dbfree state — lazy pools (no dial), no redis, no listener"
        );
        let db = crate::db::lazy_pool(&config.database_url, config.db_max_connections);
        Self {
            calendar_options: crate::calendar_options::build_engine(db.clone()),
            db,
            redis: None,
            rate_limiter: crate::rate_limiter::RateLimiterState::from_config(config),
            config: config.clone(),
            r2: None,
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Initialize jsonwebtoken crypto provider (required by jsonwebtoken v10)
    jsonwebtoken::crypto::CryptoProvider::install_default(
        &jsonwebtoken::crypto::aws_lc::DEFAULT_PROVIDER,
    )
    .ok();

    // Initialize tracing with structured logging
    // S6: every formatted record passes the redactor before it reaches stderr. The rules are in
    // observability::redact (email, Bearer, provider keys, JWTs, secret query parameters, phones)
    // and they are proven by tests, because a redactor nobody tests is a comment.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_target(true)
        .with_thread_ids(true)
        .with_writer(observability::RedactingStderr)
        .init();

    // ── Host-side utility mode ────────────────────────────────────────────────────────────────
    // The static marketing page + legal pages live on the HOST (/opt/swift/nginx/www/coreswift/)
    // and the server runs in a container with ZERO mounts for them, so the request path never
    // writes them (that attempt is what made PUT /api/admin/site answer 500 after its row had
    // already committed). Running the SAME binary on the host with this argument is what
    // materializes them; /opt/swift/bin/cs-site-apply.sh drives it from cron.
    //
    // Checked BEFORE the config/Redis/listener come up: it needs DATABASE_URL and nothing else, and
    // it must never start a second API against the live port.
    //
    //   crm-swift apply-site-settings            write only the files whose bytes would change
    //   crm-swift apply-site-settings --check    render and report, write NOTHING
    //   crm-swift apply-site-settings --emit DIR also write the rendered bytes under DIR (a
    //                                            read-only-in-SITE_ROOT comparison artifact)
    if std::env::args().nth(1).as_deref() == Some("apply-site-settings") {
        apply_site_settings_mode().await;
        return Ok(());
    }

    // ── Operator utility: mint ONE workspace API key ──────────────────────────────────────────
    //   crm-swift mint-key <tenant_uuid> <name>
    //
    // The console's mint path (POST /api/personal-api-keys) needs the workspace user's password,
    // and an operator provisioning a sibling app's integration has no customer secret to type.
    // This calls the SAME writer every other mint uses (`personal_api_keys::mint_on`), so the
    // hash/prefix/sealed-copy triple cannot drift, and prints the plaintext ONCE on stdout and
    // nothing else — a caller redirects it straight into a 0600 file and the value never lands in
    // a log. Checked before config/Redis/listener, exactly like the utility above.
    if std::env::args().nth(1).as_deref() == Some("mint-key") {
        mint_key_mode().await;
        return Ok(());
    }

    // ── Operator utility: run the keyless-workspace sweep once ────────────────────────────────
    //   crm-swift sweep-keys
    //
    // The same repair the ten-minute worker tick runs, invoked on demand so an operator or a deploy
    // proof can read the sweep's verdict without waiting for a tick. It mints through the SAME
    // writer the tick uses, so a manual run can never drift from the scheduled one.
    if std::env::args().nth(1).as_deref() == Some("sweep-keys") {
        sweep_keys_mode().await;
        return Ok(());
    }

    // Load environment variables
    let config = config::AppConfig::from_env()?;

    // -- DEPLOY GATE: prove the ROUTER GRAPH with NO database (kanban t_6b91f406, t_6edaed8c) ---
    //   crm-swift check-routes
    //
    // An overlapping mount compiles clean and panics while axum CONSTRUCTS the router
    // ("Overlapping method route. Handler for PATCH /api/v1/templates/:id already exists") -- the
    // container then restart-loops and answers 502 with every cargo gate green. This mode builds
    // the exact graph the server would serve and exits: no listener, no background worker, no
    // outbound tick, NO QUERY.
    //
    // MEASURED DEFECT this arm used to carry (t_6edaed8c): it sat AFTER the pools connected and
    // AFTER `sqlx::migrate!`, so every probe run applied pending migrations to the LIVE database
    // from the host -- and a graph that then panicked refused the deploy with the schema ALREADY
    // advanced, leaving the previous image unable to start (sqlx VersionMissing) and no rollback
    // path. It now sits BEFORE the first `db::connect*` and before any migration, and builds the
    // state through `AppState::dbfree_for_route_proof` (lazy pools that dial nothing, no Redis).
    // `rules/bootproof/coreswiftcrm.sh` carries `# BOOTPROOF-CONTRACT: dbfree` and proves it with
    // `DATABASE_URL` pointed at an unreachable endpoint, so "this probe touches no database" is a
    // property of the artifact, not of a comment.
    if std::env::args().nth(1).as_deref() == Some("check-routes") {
        // POSITIVE CONTROL, on demand: mount the same path+method TWICE in a throwaway router and
        // let axum refuse it. `rules/bootproof/<app>.sh` runs this first and requires a NON-ZERO
        // exit: if axum ever stopped panicking on an overlap, the real-graph check below would be a
        // vacuous green and the deploy would be trusting an instrument that cannot fire. Nothing
        // reaches here without the explicit flag, so the server path is untouched.
        if std::env::args().any(|a| a == "--self-test-overlap") {
            let _overlap = Router::<AppState>::new()
                .route(
                    "/bootproof-selftest/:id",
                    axum::routing::patch(|| async { "a" }),
                )
                .route(
                    "/bootproof-selftest/:id",
                    axum::routing::patch(|| async { "b" }),
                );
            println!("SELFTEST-DID-NOT-PANIC");
            return Ok(());
        }
        // THE REAL GRAPH of the artifact about to be baked, built from a state that cannot reach
        // a socket: lazy pools (no dial until acquired, and nothing is acquired), no Redis, no
        // bucket, the synthetic install tenant (`Uuid::nil()`). A panic here is an unwind out of
        // `main`, so the process exits non-zero with the overlap on stderr -- what step 0f refuses.
        let proof_state = AppState::dbfree_for_route_proof(&config);
        let _graph = crate::tenant_context::run(
            crate::tenant_context::Scope::Tenant(uuid::Uuid::nil()),
            async move { build_router(proof_state) },
        )
        .await;
        println!("ROUTES-OK");
        return Ok(());
    }

    // Connect to PostgreSQL with connection pooling
    let db = db::connect(
        &config.database_url,
        config.db_min_connections,
        config.db_max_connections,
    )
    .await?;

    // The OWNER pool (MIGRATION_DATABASE_URL, falling back to DATABASE_URL). `sqlx::migrate!` and
    // the boot repair passes run as the role that owns the tables; the request/worker pool above
    // runs as the non-owner app role so FORCE ROW LEVEL SECURITY actually binds it (t_522c1af9).
    let owner_db = db::connect_owner(4).await?;

    // Run database migrations. A failure here is NOT benign and must never be reported as one.
    //
    // `sqlx::migrate!` resolves ONE file per version and compares its checksum with the applied row,
    // so a single duplicate or edited version aborts the WHOLE run, and `run_direct` validates the
    // applied set BEFORE applying anything — meaning a `VersionMismatch`/`VersionMissing` leaves this
    // process serving a schema that is silently behind the code it was built from. Measured on this
    // host 2026-09-22 (card t_10dd6fc7): a duplicate version number (`80_` vs `080_`) aborted every
    // boot for hours, no pending migration was ever applied, migration 082 had to be applied to live
    // by hand, and the only signal was a WARN that read like a benign no-op.
    //
    // So: ERROR, naming the version in prose via `%e` ("migration 80 was previously applied but has
    // been modified") and the sqlx error VARIANT via `error_kind` (`VersionMismatch`,
    // `VersionMissing`, `Dirty`, `ExecuteMigration`, …), then refuse to serve — a schema that does
    // not match this binary fails the deploy instead of being served. The health signal for that
    // state is the process itself: the container crash-loops and the docker healthcheck / fleet
    // watchdog trip. `MIGRATIONS_FATAL=0` is the single documented escape hatch (boot anyway, still
    // ERROR, and the health payload reports it). There is deliberately no silent mode.
    match sqlx::migrate!("./migrations").run(&owner_db).await {
        Ok(_) => tracing::info!("Database migrations completed successfully"),
        Err(e) => {
            let kind = migration_error_kind(&e);
            tracing::error!(
                error = %e,
                error_kind = %kind,
                "MIGRATION RUN FAILED — no further pending migration was applied, so the schema may be behind this binary"
            );
            if migrations_fatal() {
                tracing::error!(
                    "Refusing to serve: fix the migration (never edit an applied file — add a new version instead, see docs/fleet-migration-guard-convention-2026-09-21.md) and redeploy, or set MIGRATIONS_FATAL=0 to boot anyway with the schema behind the code."
                );
                std::process::exit(1);
            }
            // Keep the text for the health payload: this process is about to serve with migrations
            // UNAPPLIED, and `status: "ok"` on its own would hide that.
            let _ = MIGRATION_FAILURE.set(e.to_string());
            tracing::error!(
                "MIGRATIONS_FATAL=0: booting anyway with migrations UNAPPLIED — the schema may be behind this binary"
            );
        }
    }

    // ── THE READY-MADE "JOB DONE" AUTOMATION, IN DRAFT, FOR EVERY WORKSPACE (kanban t_7b2f3629) ──
    // Ships to every account as soon as it exists; `is_active = false`, so it sends nothing until
    // the operator turns it on. Idempotent by the draft marker on trigger_config; a failure is
    // logged and never fatal (the referrals screen seeds its own workspace again on demand).
    match crate::referrals::service::ensure_draft_for_all_tenants(&owner_db).await {
        Ok(n) => tracing::info!(
            workspaces = n,
            "ready-made Job done automation present in draft"
        ),
        Err(e) => tracing::warn!(error = %e, "ready-made Job done automation seed skipped"),
    }

    // ── TENANCY BOOT GATE (kanban t_522c1af9) ────────────────────────────────────────────────
    // Read the posture of the role this process actually connected as, and prove FAIL-CLOSED
    // against real rows: with no scope on this task, the app role must see ZERO tenants while the
    // owner sees them. An app pointed at a superuser (or at the table owner) has row-level security
    // that does NOTHING, and this is the line that says so in the log of the boot that did it.
    match db::tenancy_posture(&db).await {
        Ok(_) => {}
        Err(e) => tracing::error!(error = %e, "tenancy posture could not be read"),
    }
    match db::verify_fail_closed(&db, &owner_db).await {
        Ok(()) => {}
        Err(e) => tracing::error!(error = %e, "tenancy fail-closed proof could not run"),
    }

    // LEGAL LIBRARY PLUMBING (fleet rule 2026-12-15): pre-populate sample legal text for every
    // account so no console or send is ever blank. Idempotent; never overwrites an edited default.
    match crate::legal_library::ensure_samples_all(&owner_db).await {
        Ok(n) => tracing::info!(inserted = n, "legal library sample pre-population complete"),
        Err(e) => tracing::warn!(error = %e, "legal library sample pre-population skipped"),
    }

    // THE PLAYBOOK LIBRARY v5 (kanban t_0a9c4d69): seed the shared catalogue (80 playbooks, 9
    // categories, 16 packs). Idempotent; a changed definition bumps its version so an account
    // previews and accepts the update instead of having it pushed.
    match crate::playbook_library::service::seed_catalog(&owner_db).await {
        Ok(n) => tracing::info!(rows = n, "playbook library catalogue seeded"),
        Err(e) => tracing::warn!(error = %e, "playbook library catalogue seed skipped"),
    }

    // Seal any provider key still stored in plaintext (CS-21). Idempotent and non-fatal: every read
    // path passes through `secret_box::open`, which understands both forms, so a failure here cannot
    // take the app down or lose a credential.
    match crate::secret_box::backfill_provider_keys(&owner_db).await {
        Ok(n) => tracing::info!(sealed = n, "provider keys at rest are encrypted"),
        Err(e) => tracing::warn!(error = %e, "provider key backfill skipped"),
    }

    // Kanban t_7863696b: every workspace that exists today holds a key it can view. One-time (a
    // `fleet_data_backfills` marker gates it) so a customer who revoked every key is never re-minted
    // behind their back; a tenant already holding an active key is skipped.
    match crate::personal_api_keys::backfill_missing_keys(&owner_db).await {
        Ok((minted, unrecoverable)) => tracing::info!(
            minted,
            unrecoverable,
            "personal API key backfill complete — every account holds a key"
        ),
        Err(e) => tracing::warn!(error = %e, "personal API key backfill skipped"),
    }

    // The storage guard (`migrations/075_…`) is armed NOT VALID so it could be added to a table that
    // still held legacy rows; now that the backfill has sealed every row there is nothing to exempt,
    // so validating it makes the constraint fully enforced. Best-effort: a missing constraint warns.
    match crate::secret_box::validate_provider_key_guard(&owner_db).await {
        Ok(true) => tracing::info!("provider key storage guard validated (every row sealed)"),
        Ok(false) => tracing::warn!("provider key storage guard stays NOT VALID"),
        Err(e) => tracing::warn!(error = %e, "provider key storage guard not validated"),
    }

    // t_6718dc86: the same posture for the outbound webhook signing secret (`migrations/078`). The
    // table held no rows when the guard was armed, so nothing is exempt and the constraint can be
    // fully enforced; a plaintext row still in there keeps it NOT VALID and says so at every boot.
    match crate::secret_box::validate_webhook_guard(&owner_db).await {
        Ok(true) => {
            tracing::info!("webhook endpoint storage guard validated (every secret sealed)")
        }
        Ok(false) => tracing::warn!("webhook endpoint storage guard stays NOT VALID"),
        Err(e) => tracing::warn!(error = %e, "webhook endpoint storage guard not validated"),
    }

    // t_706da9df: the Google OAuth refresh token on a booking calendar is a STANDING grant on the
    // tenant's Google account (it survives key rotation, and the tenant cannot revoke it from
    // CoreSwift), so it gets both halves every other credential has: a backfill for rows written
    // before the fix, and the boot validate that makes `migrations/079`'s guard enforced instead of
    // an armed-but-unasserted NOT VALID constraint.
    match crate::secret_box::backfill_booking_calendar_tokens(&owner_db).await {
        Ok(n) => tracing::info!(sealed = n, "booking calendar grant backfill complete"),
        Err(e) => tracing::warn!(error = %e, "booking calendar grant backfill skipped"),
    }
    match crate::secret_box::validate_booking_calendar_guard(&owner_db).await {
        Ok(true) => {
            tracing::info!("booking calendar storage guard validated (every grant sealed)")
        }
        Ok(false) => tracing::warn!("booking calendar storage guard stays NOT VALID"),
        Err(e) => tracing::warn!(error = %e, "booking calendar storage guard not validated"),
    }

    // t_477d46c2: `integration_targets.api_key` is the outbound credential a tenant pastes for a
    // webhook/n8n/Zapier target. It is sealed on create; these are the two halves every other
    // credential column has and this one was missing — a backfill so a row written before the fix is
    // sealed rather than left in the clear beside sealed ones, and the boot validate that turns
    // `migrations/077`'s armed-`NOT VALID` constraint into a fully enforced one.
    match crate::secret_box::backfill_integration_target_keys(&owner_db).await {
        Ok(n) => tracing::info!(
            sealed = n,
            "integration target credential backfill complete"
        ),
        Err(e) => tracing::warn!(error = %e, "integration target credential backfill skipped"),
    }
    match crate::secret_box::validate_integration_target_guard(&owner_db).await {
        Ok(true) => {
            tracing::info!("integration target storage guard validated (every credential sealed)")
        }
        Ok(false) => tracing::warn!("integration target storage guard stays NOT VALID"),
        Err(e) => tracing::warn!(error = %e, "integration target storage guard not validated"),
    }

    // t_a1ada5ef: `app_connections.credentials` holds a SISTER APP's API key — a durable credential
    // that opens a whole other product. It is a JSONB object, so it needs its own seal/open pair
    // (`native_apps::credentials`), its own boot backfill for the rows written before the fix, and
    // its own boot validate for `migrations/131`'s guard. Same posture as the four halves above:
    // best-effort, never fatal, and it never rewrites a row it cannot read.
    match crate::native_apps::credentials::backfill_app_connection_credentials(&owner_db).await {
        Ok(n) => tracing::info!(
            sealed = n,
            "app connection credentials at rest are encrypted"
        ),
        Err(e) => tracing::warn!(error = %e, "app connection credential backfill skipped"),
    }
    match crate::native_apps::credentials::validate_app_connection_guard(&owner_db).await {
        Ok(true) => {
            tracing::info!("app connection storage guard validated (every credential sealed)")
        }
        Ok(false) => tracing::warn!("app connection storage guard stays NOT VALID"),
        Err(e) => tracing::warn!(error = %e, "app connection storage guard not validated"),
    }

    // t_d1fcda7e: the platform MAIL credential in the `admin_settings.email` row is the one
    // credential path on this app that had no boot half. `seal_secrets` seals it on the panel's own
    // write path, but a row that arrived any other way (a dump taken before the envelope existed, a
    // manual SQL write, a rotation tool that updates the row directly) stayed in the clear for ever
    // — and this row is the transport every workspace WITHOUT its own SMTP sends through. Same rule
    // as the four halves above: seal what is plaintext, re-key onto the configured key, leave what
    // cannot be opened, and never fail the boot over it.
    match crate::communications::platform_mail_config::seal_legacy_config_secrets(&owner_db).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(rows = n, "platform mail credential sealed at rest"),
        Err(e) => tracing::warn!(error = %e, "platform mail credential backfill skipped"),
    }

    // Master-key ROTATION (fleet standard v1, acceptance 4: "a rotation drill passed"). The read
    // side is `secret_box::open` (current → previous → legacy); this is the write side. While
    // `CORESWIFT_SECRET_PREVIOUS` holds the old secret, every sealed value only the old key can open
    // is re-sealed with the new key — so the operator can drop the previous secret and prove the
    // rotation finished (0 rows open only with it). Idempotent and a no-op outside a rotation
    // window, so it is safe on every boot.
    match crate::secret_box::rekey_to_current(&owner_db).await {
        Ok(r) if r.rekeyed > 0 => tracing::info!(
            rekeyed = r.rekeyed,
            already_current = r.already_current,
            "sealed credentials re-keyed onto the current master key"
        ),
        Ok(r) if r.unreadable > 0 => tracing::error!(
            unreadable = r.unreadable,
            failed = r.failed,
            "sealed credentials no configured key can open — set CORESWIFT_SECRET_PREVIOUS to the \
             old secret and reboot to re-key them"
        ),
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "master-key re-key sweep skipped"),
    }

    // Seal-on-WRITE assertion (CS-21b). The backfill above repairs history; this makes sure history
    // cannot quietly repeat — a column that holds a plaintext secret is reported on EVERY boot
    // instead of being tolerated forever. `CORESWIFT_SECRET_AUDIT=1` turns it into a one-shot check
    // that prints the findings and exits non-zero, so the live container can be audited without a
    // restart.
    let audit_requested = std::env::var("CORESWIFT_SECRET_AUDIT").is_ok();
    match crate::secret_box::audit_plaintext_secrets(&owner_db).await {
        Ok(audit) => {
            // A credential the app cannot open is not a leak, but it IS broken (rotated
            // CORESWIFT_SECRET, or a row written by another deployment) — warn, don't cry wolf.
            for f in &audit.unreadable {
                tracing::warn!(
                    table = f.table,
                    column = f.column,
                    row = %f.row_id,
                    reason = f.reason,
                    "stored secret cannot be opened"
                );
            }
            if audit.plaintext.is_empty() {
                tracing::info!(
                    unreadable = audit.unreadable.len(),
                    "secret audit: 0 plaintext secrets at rest"
                );
                if audit_requested {
                    println!(
                        "{}",
                        serde_json::json!({ "status": "CLEAN", "plaintext_secrets": [],
                                            "unreadable": audit.unreadable })
                    );
                    std::process::exit(0);
                }
            } else {
                tracing::error!(
                    count = audit.plaintext.len(),
                    "secret audit: PLAINTEXT SECRETS AT REST — a write path is not sealing"
                );
                for f in &audit.plaintext {
                    tracing::error!(
                        table = f.table,
                        column = f.column,
                        row = %f.row_id,
                        reason = f.reason,
                        "plaintext secret"
                    );
                }
                if audit_requested {
                    println!(
                        "{}",
                        serde_json::json!({ "status": "DIRTY", "plaintext_secrets": audit.plaintext,
                                            "unreadable": audit.unreadable })
                    );
                    std::process::exit(1);
                }
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "secret audit skipped");
            if audit_requested {
                println!(
                    "{}",
                    serde_json::json!({ "status": "ERROR", "error": e.to_string() })
                );
                std::process::exit(2);
            }
        }
    }

    // Connect to Redis
    let redis = db::connect_redis(&config.redis_url).await?;
    tracing::info!("Connected to Redis");

    // Build shared state
    //
    // The portal's bucket is read from the environment at boot. Absent configuration is NOT fatal
    // (a deployment without the credential still runs everything else); the portal's file arms then
    // answer an honest refusal instead of storing documents in the database.
    let r2 = crate::client_portal::r2::R2::from_env();
    match r2.as_ref() {
        Some(bucket) => tracing::info!(
            bucket = bucket.bucket(),
            "client portal file storage: Cloudflare R2 configured"
        ),
        None => tracing::warn!(
            "client portal file storage is NOT configured (R2_* unset): uploads will be refused"
        ),
    }
    let calendar_options = crate::calendar_options::build_engine(db.clone());
    // The webhook retry worker: one task, every 15 seconds, picks up due deliveries (first attempt,
    // retries with backoff) in the service scope — see `calendar_options::spawn_worker`.
    let _webhook_worker = crate::calendar_options::spawn_worker(calendar_options.clone());
    let state = AppState {
        db,
        redis: Some(redis),
        rate_limiter: crate::rate_limiter::RateLimiterState::from_config(&config),
        config: config.clone(),
        r2,
        calendar_options,
    };
    // The booking service (which carries no AppState) reaches the engine through this handle, so a
    // cancellation made in CoreSwift's own screens also ends the add-on's staff claim.
    crate::calendar_options::install(state.calendar_options.clone());

    // The MCP door validates its tool registry the first time it is built (a duplicate name, an
    // unannotated tool or a non-object schema is a defect a customer would meet as a 500). Build it
    // HERE, before the listener: a malformed door must stop the boot, not the first call.
    if let Err(e) = crate::mcp_door::door(&state) {
        anyhow::bail!("{e}");
    }

    // Client portal: an upload is signed before it happens, so an abandoned one leaves a reservation
    // row (and at most one object in the bucket). Swept hourly — a reservation that was never completed
    // is not a file, and its object must not outlive the intent to upload it.
    let state_for_portal_sweep = state.clone();
    crate::tenant_context::spawn_service(async move {
        tracing::info!("client portal upload sweep started (hourly)");
        loop {
            match crate::client_portal::sweep_stale_pending(&state_for_portal_sweep).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(
                    swept = n,
                    "client portal: retired stale upload reservations"
                ),
                Err(e) => tracing::warn!(error = %e, "client portal: upload sweep failed"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });
    // The delete-free registry is built at the same moment and for the same reason: a key that may
    // not delete must never be the caller that discovers a malformed tool list (kanban t_30fc7d62).
    if let Err(e) = crate::mcp_door::door_no_delete(&state) {
        anyhow::bail!("{e}");
    }

    // Body-read deadline (kanban t_59745689): how long a request body may take to ARRIVE before the
    // request is answered 408 and its task, connection and partial body buffer are released. In the
    // boot log for the same reason the migration posture above is — the bound an operator relies on
    // has to be visible without reading the source.
    tracing::info!(
        "Request body-read deadline: {:?} on every route that reads a body, 408 above that (BODY_READ_DEADLINE_SECS)",
        body_deadline::BodyReadDeadline::from_secs(config.body_read_deadline_secs).duration()
    );

    // Telnyx webhook verification posture (kanban t_fd5000e1; the operator-row fallback is
    // t_e2017eb0), in the boot log for the same reason the body deadline is above: whether the two
    // public Telnyx receivers can accept ANYTHING has to be readable without opening the source.
    // No key anywhere = every delivery refused, which an operator needs to see before wondering why
    // inbound calls and SMS stopped.
    let (telnyx_signing_key, telnyx_key_source) = match telnyx::handlers::resolve_signing_key(
        config.telnyx_public_key.as_deref(),
        &state.db,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err(e) => {
            tracing::error!(
                    "Telnyx signing key could not be read from the operator row: {e} — both receivers refuse every delivery 503 until it can be read"
                );
            (None, telnyx::handlers::SigningKeySource::None)
        }
    };
    tracing::info!(
        "Telnyx webhook verification: {} (telnyx-signature-ed25519 over `<telnyx-timestamp>|<body>`, {}s tolerance, key from {})",
        match telnyx_signing_key.as_deref() {
            Some(_) => "ENABLED on /api/telnyx/webhook and /api/telnyx/sms-webhook".to_string(),
            None => "NOT CONFIGURED — both receivers refuse every delivery with 503 telnyx_verification_not_configured until a key is set (TELNYX_PUBLIC_KEY or the admin console's Telnyx panel)".to_string(),
        },
        config.telnyx_signature_tolerance_secs,
        telnyx_key_source.as_str()
    );

    // Rate-limit posture in the boot log for the same reason the body deadline is above: the
    // bounds an operator relies on have to be readable without opening the source (t_3130f105).
    // The password-recovery line is gone with the governor limiter it described: that surface is
    // now the DB-backed attempt guard (kanban t_7be42aa6) — 5 attempts / 15 min per account AND per
    // IP, backoff 15/30/60/120 min capped at 4 h, in its own buckets.
    tracing::info!(
        "API rate limits (per IP): {} /min anonymous, {} /min with a bearer credential, {} /min on auth routes; sign-in and password recovery use the attempt guard (5 / 15 min per account and per IP)",
        config.api_rate_limit_per_minute,
        config.console_rate_limit_per_minute,
        config.auth_rate_limit_per_minute
    );

    // kanban t_6b91f406: the graph is built by `build_router` (a pure function) so a deploy can
    // construct it WITHOUT serving -- `crm-swift check-routes` -- and refuse an overlapping mount
    // before the container is recreated. See the function's doc comment.
    // THE UPLOAD IMPORTER'S STARTUP CHECK (David, 2026-12-30): does the wizard match this database,
    // and is there an import a restart interrupted? Logged, never fatal.
    crate::import_host::install();
    crate::import_host::boot_checks(&state.db).await;

    let app = build_router(state.clone());

    // Start background worker for delayed actions, inactive trials, health recalculation
    // The worker takes the whole state, not only the pool (kanban t_19c299dd): the IMAP poller
    // hands each retrieved message to the SAME `ingest_inbound` the webhook uses, and that
    // function needs `AppState`. Cloning is cheap — the pool and the connection manager are Arc-like.
    let state_for_worker = state.clone();
    crate::tenant_context::spawn_service(async move {
        if let Err(e) = worker::start_worker(state_for_worker).await {
            tracing::error!(error = %e, "Failed to start background worker");
        }
    });

    // Booking reminders: a fixed tick, its own ledger (`booking_reminder_sends`), so a restart or a
    // second instance cannot repeat one.
    let db_for_reminders = state.db.clone();
    crate::tenant_context::spawn_service(async move {
        // It announces itself: a background task that dies silently is indistinguishable from one
        // whose work is simply never due, and that ambiguity already cost a debugging round.
        tracing::info!("booking reminder tick started");
        loop {
            crate::booking::notify::run_reminders(&db_for_reminders).await;
            // CARD 19 — the ad reminders ride the same tick and name themselves in the log, so a
            // silent task is distinguishable from one with nothing due.
            let n = crate::booking::ad_mail::run_ad_reminders(&db_for_reminders).await;
            if n > 0 {
                tracing::info!(queued = n, "ad reminders queued");
            }
            tokio::time::sleep(crate::booking::notify::REMINDER_TICK).await;
        }
    });

    // CARD 20 — the analytics nightly summary: rolls the last three days up per account, per day,
    // in the account's own time zone. Its own tick, announces itself, and is a plain SQL upsert over
    // the base tables (it never starts an automation, never sends a message). Runs once at boot so
    // a fresh deploy has the summary filled, then every 6 hours.
    let db_for_analytics = state.db.clone();
    crate::tenant_context::spawn_service(async move {
        tracing::info!("analytics summary tick started");
        loop {
            crate::analytics::home::run_nightly_tick(&db_for_analytics).await;
            tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
        }
    });

    // Booking mirror (kanban t_49566d49): push changed bookings into the connected calendar and
    // refresh its busy cache. Its own tick, its own announcements — a task that dies silently is
    // indistinguishable from one whose work is never due.
    let db_for_mirror = state.db.clone();
    crate::tenant_context::spawn_service(async move {
        tracing::info!("booking calendar mirror tick started");
        loop {
            crate::calendar_sync::run_tick(&db_for_mirror).await;
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });

    // Campaign runner: a fixed tick that sends whatever campaign step is due. It announces itself for
    // the same reason the reminders above do — a task that dies silently looks exactly like a task
    // whose work is never due, and that ambiguity is what let campaigns sit unsent with no symptom.
    // Its own rule set lives in `campaigns::runner`: a campaign opt-out is honoured before a message is
    // even built, and the account-wide gate (suppression, allowance, watchdog, footer) still applies.
    let db_for_campaigns = state.db.clone();
    crate::tenant_context::spawn_service(async move {
        tracing::info!("campaign runner tick started");
        loop {
            let report = crate::campaigns::runner::run_due(&db_for_campaigns).await;
            if report.processed > 0 {
                tracing::info!(
                    processed = report.processed,
                    sent = report.sent,
                    opted_out = report.opted_out,
                    completed = report.completed,
                    refused = report.refused,
                    stopped = report.stopped,
                    "campaign runner tick"
                );
            }
            // Wake on an enrolment (a tag assignment inside a request) with the tick as the ceiling:
            // a tag-triggered sequence's first step goes out while the person is still in front of
            // the operator, and time-based steps still get their 60-second sweep (t_f5c0295c).
            crate::campaigns::wait_for_wake(std::time::Duration::from_secs(60)).await;
        }
    });

    // Helpdesk response clocks: a fixed tick that records a warning before a deadline and a breach after
    // it, once each, on the ticket's own timeline. Same posture as the booking reminders above — it
    // announces itself, because a background task that dies silently is indistinguishable from one whose
    // work is simply never due.
    let db_for_sla = state.db.clone();
    let sync_key_for_tick = state.config.internal_sync_key.clone();
    crate::tenant_context::spawn_service(async move {
        tracing::info!(
            every_secs = crate::helpdesk::sla::tick_interval().as_secs(),
            "helpdesk SLA tick started"
        );
        loop {
            // Routing first, so a ticket that just arrived has an owner before its clock is read.
            crate::helpdesk::routing::run_pending(&db_for_sla).await;
            crate::helpdesk::sla::run_once(&db_for_sla).await;
            crate::helpdesk::routing::alert_due(&db_for_sla).await;
            crate::presence::sweep(&db_for_sla).await;
            // the same tick harvests what was solved: an answer that helped one customer becomes a draft the
            // next customer may find
            crate::helpdesk::learn::run_once(&db_for_sla).await;
            // a portfolio company created by SQL, a migration or a script provisions every app through here
            crate::portfolio::outbox::drain(&db_for_sla, &sync_key_for_tick, 5).await;
            // a refused send must reach a person, not sit in a failed row (see src/alerts/send_failures.rs)
            crate::alerts::send_failures::run_once(&db_for_sla).await;
            tokio::time::sleep(crate::helpdesk::sla::tick_interval()).await;
        }
    });

    // MILESTONES (audit gap 12.8): once a minute, what became true since the last look. It only queues
    // steps for playbooks an account turned on; nothing here sends.
    let db_for_milestones = state.db.clone();
    crate::tenant_context::spawn_service(async move {
        loop {
            crate::milestones::scan::run(&db_for_milestones).await;
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });

    let addr = format!("{}:{}", config.host, config.port);
    tracing::info!("Starting CRM Swift server on {}", addr);

    let listener = tokio::net::TcpListener::bind(&addr).await?;

    // Graceful shutdown with CTRL+C
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn mint_key_mode() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(tenant_arg), Some(name)) = (args.get(2), args.get(3)) else {
        eprintln!("usage: crm-swift mint-key <tenant_uuid> \"<key name>\"");
        std::process::exit(2);
    };
    let Ok(tenant_id) = uuid::Uuid::parse_str(tenant_arg) else {
        eprintln!("mint-key: '{tenant_arg}' is not a uuid");
        std::process::exit(2);
    };

    let url =
        match std::env::var("MIGRATION_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL")) {
            Ok(u) => u,
            Err(_) => {
                eprintln!("mint-key: neither MIGRATION_DATABASE_URL nor DATABASE_URL is set");
                std::process::exit(2);
            }
        };
    let db = match db::connect(&url, 1, 2).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("mint-key: cannot connect to the database: {e}");
            std::process::exit(1);
        }
    };

    // Refuse a tenant that does not exist: a key minted for a uuid nothing owns would be an
    // unresolvable credential, and the FK would fail anyway with a message that reads like a bug.
    let tenant_name: Option<String> =
        match sqlx::query_scalar("SELECT name FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(&db)
            .await
        {
            Ok(n) => n,
            Err(e) => {
                eprintln!("mint-key: cannot read the tenant: {e}");
                std::process::exit(1);
            }
        };
    let Some(tenant_name) = tenant_name else {
        eprintln!("mint-key: no tenant with id {tenant_id}");
        std::process::exit(1);
    };

    let mut tx = match db.begin().await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("mint-key: cannot open a transaction: {e}");
            std::process::exit(1);
        }
    };
    // Optional 4th argument: the key's role (`workspace` default, `read_only`,
    // `read_write_no_delete`) — the same roles the console's API Keys screen lets a person pick
    // (kanban t_fae4f6a9; used to mint the synthetic read-only credential in the proof).
    let role = args
        .get(4)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(crate::personal_api_keys::ROLE_WORKSPACE);
    let minted = match crate::personal_api_keys::mint_with_role(
        &mut tx, tenant_id, None, name, role,
    )
    .await
    {
        Ok(m) => m,
        Err(e) => {
            eprintln!("mint-key: mint failed: {e:?}");
            std::process::exit(1);
        }
    };
    if let Err(e) = tx.commit().await {
        eprintln!("mint-key: commit failed: {e}");
        std::process::exit(1);
    }

    // stderr carries the non-secret facts; stdout is the key and nothing else.
    eprintln!(
        "mint-key: minted for tenant {tenant_id} ({tenant_name}) id={} prefix={}",
        minted.id, minted.prefix
    );
    println!("{}", minted.key);
}

/// The host-side applier (`crm-swift apply-site-settings`, driven by /opt/swift/bin/cs-site-apply.sh
/// from cron */5). It is the ONLY writer of /opt/swift/nginx/www/coreswift/*.
///
/// It prints one machine-readable summary line — `site artifacts: written=N skipped=M` — and one
/// line per file it touched or deliberately left alone, so the cron log and the card's proof can
/// both read what happened without a second probe.
///
/// `--check` renders and reports `state=unchanged|would-write` with both sha256s but writes
/// NOTHING, which is the instrument a reconciliation uses BEFORE the first real apply: the appliers
/// are idempotent only once the DB and the served bytes agree, so a row holding code defaults where
/// the page holds authored copy would rewrite the live homepage on the first run (the near-miss
/// caught on ADASwift, card t_1f427190). `--emit DIR` drops the rendered bytes elsewhere for a
/// byte-for-byte diff.
async fn apply_site_settings_mode() {
    use sha2::{Digest, Sha256};

    let args: Vec<String> = std::env::args().collect();
    let check = args.iter().any(|a| a == "--check");
    let emit_dir = args
        .iter()
        .position(|a| a == "--emit")
        .and_then(|i| args.get(i + 1))
        .cloned();

    let url =
        match std::env::var("MIGRATION_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL")) {
            Ok(u) => u,
            Err(_) => {
                eprintln!(
                    "apply-site-settings: neither MIGRATION_DATABASE_URL nor DATABASE_URL is set"
                );
                std::process::exit(2);
            }
        };

    let db = match db::connect(&url, 1, 4).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("apply-site-settings: cannot connect to the database: {}", e);
            std::process::exit(1);
        }
    };

    let settings = match crate::admin_actions::site_handler::load_settings(&db).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "apply-site-settings: cannot read the site settings row: {:?}",
                e
            );
            std::process::exit(1);
        }
    };

    let (targets, skipped) = crate::admin_actions::site_handler::plan(&settings);

    // --emit: drop the rendered bytes somewhere else so they can be compared byte-for-byte with the
    // served file WITHOUT this process writing anything under SITE_ROOT.
    if let Some(dir) = emit_dir {
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!(
                "apply-site-settings: cannot create --emit dir {}: {}",
                dir, e
            );
            std::process::exit(1);
        }
        for (path, rendered) in &targets {
            let name = std::path::Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "rendered".to_string());
            let dest = std::path::Path::new(&dir).join(name);
            if let Err(e) = std::fs::write(&dest, rendered.as_bytes()) {
                eprintln!(
                    "apply-site-settings: cannot write {}: {}",
                    dest.display(),
                    e
                );
                std::process::exit(1);
            }
            println!("emit {} -> {}", path, dest.display());
        }
    }

    if check {
        for (path, reason) in &skipped {
            println!("skip {} {}", path, reason);
        }
        for (path, rendered) in &targets {
            let now = std::fs::read_to_string(path).unwrap_or_default();
            let state = if now == *rendered {
                "unchanged"
            } else {
                "would-write"
            };
            println!(
                "check {} state={} sha256={} served_sha256={}",
                path,
                state,
                hex::encode(Sha256::digest(rendered.as_bytes())),
                hex::encode(Sha256::digest(now.as_bytes())),
            );
        }
        println!(
            "site artifacts (check, nothing written): targets={} skipped={}",
            targets.len(),
            skipped.len()
        );
        return;
    }

    let (written, skipped) = crate::admin_actions::site_handler::apply_to_disk(&settings);
    for path in &written {
        println!("write {} (the rendered bytes differ from the file)", path);
    }
    for (path, reason) in &skipped {
        println!("skip {} {}", path, reason);
    }
    // Exactly one machine-readable line for the cron log.
    println!(
        "site artifacts: written={} skipped={}",
        written.len(),
        skipped.len()
    );
}

/// Set when the boot migration run failed and `MIGRATIONS_FATAL=0` let this process boot anyway.
/// Reported in the health payload so an "up, but the schema is behind the code" container is
/// visible over HTTP and not only in its boot log (card t_10dd6fc7).
static MIGRATION_FAILURE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Whether a failed boot migration run should refuse to serve. Default is FATAL (anything other
/// than `0`/`false`); `MIGRATIONS_FATAL=0` is the single documented escape hatch. Fleet convention:
/// docs/fleet-migration-guard-convention-2026-09-21.md.
fn migrations_fatal() -> bool {
    std::env::var("MIGRATIONS_FATAL")
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(true)
}

/// The sqlx error VARIANT name only (`VersionMismatch`, `VersionMissing`, `Dirty`, …). `MigrateError`
/// is `#[non_exhaustive]` and its Debug payload can be an entire `PgDatabaseError`, so the variant is
/// taken from the derived Debug prefix instead of formatting the whole thing into the log line.
fn migration_error_kind(e: &sqlx::migrate::MigrateError) -> String {
    format!("{:?}", e)
        .split('(')
        .next()
        .unwrap_or("MigrateError")
        .trim()
        .to_string()
}

/// Health check endpoint — returns 200 when the service is running
async fn health_check(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> impl IntoResponse {
    let mut body = serde_json::json!({
        "status": "ok",
        "service": "crm-swift",
        "version": env!("CARGO_PKG_VERSION")
    });
    // STORED-AGGREGATE DRIFT, VISIBLE WITHOUT A HUMAN AUDIT (CEO, 2026-11-27). `lists.member_count`
    // is a stored column, so a member row outliving its contact leaves an audience that says it is
    // bigger than it is. Two numbers, fleet-wide: how many lists disagree with a live contact-joined
    // count, and how many member rows point at no contact at all. Both should read 0; a non-zero is a
    // report rather than a refusal, because a wrong count must never take the app down.
    // PROVENANCE, so a deploy claim can be checked from outside (CEO, 2026-11-27). The values are
    // compiled IN (build.rs reads the git checkout this binary was built from), so the answer travels
    // with the artifact: a rollback ships the older binary and therefore reports the older commit.
    // "unknown" is the honest answer when the build had no git - never a guess.
    body["commit"] = serde_json::json!(option_env!("BUILD_COMMIT").unwrap_or("unknown"));
    body["built_at"] = serde_json::json!(option_env!("BUILD_TIME").unwrap_or("unknown"));
    // The 40-char sha and the branch the artifact was built from, so provenance can be checked by
    // searching the running binary for the value this endpoint answers. The short sha above is a
    // 7-byte literal rustc may encode as an immediate, which is invisible to `grep` on the artifact
    // (measured 2026-12-09, t_5507f713); the full sha is not, so artifact == answer is provable.
    body["commit_full"] = serde_json::json!(option_env!("BUILD_COMMIT_FULL").unwrap_or("unknown"));
    body["ref"] = serde_json::json!(option_env!("BUILD_REF").unwrap_or("unknown"));
    if let Ok((drift, orphans)) = sqlx::query_as::<_, (i64, i64)>(
        r#"SELECT
             (SELECT count(*) FROM lists l
               WHERE l.member_count <> (SELECT count(*) FROM list_members m
                                           JOIN contacts c ON c.id = m.contact_id
                                                          AND c.tenant_id = m.tenant_id
                                          WHERE m.list_id = l.id)),
             (SELECT count(*) FROM list_members m
               WHERE NOT EXISTS (SELECT 1 FROM contacts c WHERE c.id = m.contact_id))"#,
    )
    .fetch_one(&state.db)
    .await
    {
        body["list_member_count_drift"] = serde_json::json!(drift);
        body["list_member_orphans"] = serde_json::json!(orphans);
    }
    // Present ONLY in the `MIGRATIONS_FATAL=0` case: the process is serving with migrations
    // UNAPPLIED, and a bare `status: "ok"` would hide exactly the condition this card is about.
    if let Some(error) = MIGRATION_FAILURE.get() {
        body["migrations"] = serde_json::json!("failed");
        body["migration_error"] = serde_json::json!(error);
    }
    (StatusCode::OK, axum::Json(body))
}

/// Readiness check endpoint — verifies database connectivity
async fn ready_check(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> impl IntoResponse {
    // Quick DB ping to verify connectivity
    let db_ok = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.db)
        .await
        .is_ok();

    use redis::AsyncCommands;
    // An absent cache (the dbfree route proof never serves) is NOT ready — same verdict as an
    // unreachable one, and the honest answer for a readiness probe either way.
    let redis_ok: bool = match state.redis.clone() {
        Some(mut redis_conn) => redis_conn
            .set::<&str, &str, String>("healthcheck", "ok")
            .await
            .is_ok(),
        None => false,
    };

    if db_ok && redis_ok {
        (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ready",
                "database": "connected",
                "redis": "connected",
            })),
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(serde_json::json!({
                "status": "not_ready",
                "database": db_ok,
                "redis": redis_ok,
            })),
        )
    }
}

/// Request ID middleware — generates and attaches a UUID to each request
async fn request_id_middleware_fn(
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> impl IntoResponse {
    let request_id = uuid::Uuid::new_v4().to_string();
    req.extensions_mut().insert(RequestId(request_id.clone()));

    tracing::Span::current().record("request_id", request_id.as_str());

    let mut response = next.run(req).await;
    response.headers_mut().insert(
        "X-Request-Id",
        HeaderValue::from_str(&request_id).unwrap_or_else(|_| HeaderValue::from_static("unknown")),
    );
    response
}

/// Request ID wrapper for extension storage
#[derive(Clone, Debug)]
pub struct RequestId(pub String);

/// Security headers middleware (Helmet-like)
async fn security_headers_middleware(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> impl IntoResponse {
    // THE PUBLIC GALLERY IS MEANT TO BE EMBEDDED (kanban t_c794675f, Card 14): `/shop`,
    // `/shop/<account>` and `/p/<item>` are framed on the owner's own website (the console prints
    // the iframe snippet), so they are sent WITHOUT X-Frame-Options and with `frame-ancestors *`
    // instead. Every other surface keeps `DENY`.
    let embeddable = {
        let path = req.uri().path();
        path == "/shop" || path.starts_with("/shop/") || path.starts_with("/p/")
    };
    let mut response = next.run(req).await;

    // Security headers
    response.headers_mut().insert(
        "X-Content-Type-Options",
        HeaderValue::from_static("nosniff"),
    );
    if embeddable {
        response.headers_mut().insert(
            "Content-Security-Policy",
            HeaderValue::from_static("frame-ancestors *"),
        );
    } else {
        response
            .headers_mut()
            .insert("X-Frame-Options", HeaderValue::from_static("DENY"));
    }
    response.headers_mut().insert(
        "X-XSS-Protection",
        HeaderValue::from_static("1; mode=block"),
    );
    response.headers_mut().insert(
        "Referrer-Policy",
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    response.headers_mut().insert(
        "Permissions-Policy",
        HeaderValue::from_static("geolocation=(), microphone=(), camera=()"),
    );

    response
}

/// Graceful shutdown handler — listens for SIGTERM/SIGINT
async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {
            tracing::info!("Ctrl+C received, starting graceful shutdown");
        }
        _ = terminate => {
            tracing::info!("SIGTERM received, starting graceful shutdown");
        }
    }

    // Give in-flight requests time to complete
    tokio::time::sleep(Duration::from_millis(500)).await;
    tracing::info!("Server shutdown complete");
}

/// `crm-swift sweep-keys` — one pass of the keyless-workspace repair (the worker's job 3c).
async fn sweep_keys_mode() {
    let url =
        match std::env::var("MIGRATION_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL")) {
            Ok(u) => u,
            Err(_) => {
                eprintln!("sweep-keys: neither MIGRATION_DATABASE_URL nor DATABASE_URL is set");
                std::process::exit(2);
            }
        };
    let db = match db::connect(&url, 1, 2).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("sweep-keys: cannot connect to the database: {e}");
            std::process::exit(1);
        }
    };
    match crate::personal_api_keys::sweep_missing_account_keys(&db).await {
        Ok(sweep) => println!(
            "sweep-keys: minted={} skipped_no_active_user={}",
            sweep.minted, sweep.skipped_no_active_user
        ),
        Err(e) => {
            eprintln!("sweep-keys: the sweep failed: {e}");
            std::process::exit(1);
        }
    }
}

/// THE COMPLETE ROUTER GRAPH -- the ONE place every mount is registered (kanban t_6b91f406).
///
/// WHY THIS IS A FUNCTION AND NOT AN INLINE CHAIN: a duplicate mount (the same path+method nested
/// twice, e.g. the templates/playbooks/sequence-events routers reachable at both `/api/...` and
/// `/api/v1/...`) COMPILES clean and PANICS during router construction. Measured 2026-12-09: the
/// container restart-looped for ~11 minutes and answered 502 while `cargo check`, `clippy` and
/// `fmt` were all green, because no cargo gate ever constructs the graph. Built from the state and
/// nothing else, it can be constructed without serving: `crm-swift check-routes` calls this and
/// exits, which is what the deploy's boot-proof step (bin/deploy-app.sh step 0f) refuses an image
/// on. Keep every mount in HERE -- a mount added anywhere else is a mount the proof cannot see.
pub fn build_router(state: AppState) -> Router {
    // Request ID middleware — adds X-Request-Id to every response
    let request_id_middleware = axum::middleware::from_fn(request_id_middleware_fn);
    let body_read_deadline =
        body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs);
    let app = Router::new()
        // Health check (no auth required)
        .route("/api/health", get(health_check))
        .route("/api/ready", get(ready_check))
        // Per-tenant email-branding logo. A MAIL CLIENT fetches this <img src> with NO credential,
        // so it is deliberately anonymous (see auth::route_policy [PUBLIC_ROUTES]); it returns only
        // the image a tenant uploaded, keyed by an unguessable uuid, and 404s when there is none.
        .route(
            "/api/branding/logo/:tenant_id",
            get(crate::account::branding::serve_logo),
        )
        // A signed-in user's own profile PICTURE. Same reasoning as the branding logo above: an
        // `<img src>` fetches this with NO credential, so it is deliberately anonymous (see
        // auth::route_policy [PUBLIC_ROUTES]). It returns only the picture that user uploaded,
        // keyed by the unguessable user uuid, and 404s when there is none. The authenticated twin
        // (`POST /api/profile/avatar`) stays behind the profile router's auth middleware.
        .route(
            "/api/avatars/:user_id",
            get(crate::profile::handlers::serve_avatar),
        )
        // THE SPA SHELL COMES FROM NGINX, NOT FROM HERE (kanban t_ef708cc5). Until 2026-11-26 a
        // `.nest_service("/", ServeDir::new("public"))` stood at this point and served NOTHING: the
        // image carries no `public/` directory (the Dockerfile copies the binary, migrations and the
        // example env only), so every GET it saw was a 404 — and non-GETs were worse. ServeDir answers
        // GET/HEAD only, so an unrouted `POST /anything` was answered 405 Method Not Allowed, which
        // reads as "this path exists, you used the wrong verb". That misread cost two investigations.
        // With the catch-all gone, an unrouted path falls to axum's default and answers 404 for EVERY
        // method, exactly as `GET` always did; a 405 now only comes from a route that really is
        // registered, which is the signal it is supposed to be.
        // Do NOT re-add a catch-all here. The shell belongs to the vhost that serves it
        // (`/opt/swift/nginx/sites/coreswift.conf`), whose `location /` answers the branded 404 for a
        // path no route claims instead of handing back the shell.
        // Auth routes (public group + auth-middleware-guarded /invite & /me/usage)
        .nest("/api/auth", auth::router(state.clone()))
        // THE FLEET-STANDARD AUTH TREE (David, 2026-11-26). The other five apps answer
        // `/api/v1/auth/*`; this app's customer auth was born at `/api/auth/*`. The SAME router is
        // mounted a SECOND time here — one implementation, two prefixes, no forked handler — so
        // `POST /api/v1/auth/login` (and register / refresh / forgot-password / reset-password /
        // email-change/confirm / ...) answers exactly as its `/api/auth/*` twin, inside the same
        // `auth::router` rate-limit and body-deadline layers. `/api/auth/*` STAYS as a permanent
        // alias: 22 files call it, including the served customer login pages
        // (`nginx/www/coreswift/login.html`, `www-app/coreswift/index.html`) and the admin console,
        // and removing it would break the console and the signup funnel for no gain.
        // This supersedes the single `close-account` fleet alias (kanban t_ae02611a): the whole
        // GUARDED group now answers on both prefixes, so the credential boundary refuses an
        // anonymous caller at `/api/v1/auth/close-account` exactly as it did before (it is on no
        // allowlist).
        .nest("/api/v1/auth", auth::router(state.clone()))
        // Protected routes
        .nest("/api/account", account::router(state.clone()))
        // Where an owner's own addresses send a visitor (2026-11-25).
        .nest(
            "/api/domain-redirects",
            domain_redirects::router(state.clone()),
        )
        // FLEET-CONTRACT ALIAS for the data copy (kanban t_e2ec5452). The other five apps all
        // answer `GET /api/v1/account/export` from their customer console; this app's account
        // surface lives at `/api/account/*`, so ONE extra mount keeps the documented fleet path
        // answering here. SAME handler and SAME auth middleware as the app-native
        // `/api/account/export`; private by default (on no allowlist), so the credential boundary
        // refuses an anonymous caller before the handler runs. The account comes from the token.
        .route(
            "/api/v1/account/export",
            axum::routing::get(crate::account::export::export_account).layer(
                axum::middleware::from_fn_with_state(
                    state.clone(),
                    crate::auth::middleware::auth_middleware,
                ),
            ),
        )
        // The signed-in user's OWN record — name + password. The workspace Profile tab has always
        // called these two paths; until now neither was registered (both answered 405).
        .nest("/api/profile", profile::router(state.clone()))
        // The setup documents, behind the session (David, 2026-11-26). A static navigation cannot carry a
        // bearer, so the console asks for these with the credential it already holds.
        .route("/api/docs/:name", get(crate::docs_serve::get_doc))
        // One message, once, to a list or a tag (David, 2026-11-26). A broadcast only ENQUEUES; the worker
        // delivers, so every gate applies unchanged.
        // These two carry `auth_middleware` THEMSELVES: the boundary outside this stack only refuses
        // anonymous callers, it does not put the signed-in Claims on the request, so a route added here
        // without it answers 500 "Missing request extension: Claims" (measured on the first deploy).
        .route(
            "/api/broadcasts/preview",
            axum::routing::post(crate::broadcasts::preview).layer(
                axum::middleware::from_fn_with_state(
                    state.clone(),
                    crate::auth::middleware::auth_middleware,
                ),
            ),
        )
        .route(
            "/api/broadcasts",
            axum::routing::post(crate::broadcasts::send).layer(
                axum::middleware::from_fn_with_state(
                    state.clone(),
                    crate::auth::middleware::auth_middleware,
                ),
            ),
        )
        .nest("/api/contacts", contacts::router(state.clone()))
        // Visual field mapper (docs/coreswift-data-mapping-spec-2026-11-13.md). Its console routes
        // carry the same session middleware as every other /api module; /events is key-authenticated.
        .nest("/api/data-mapping", data_mapping::router(state.clone()))
        // CSV import/export — /api/csv/{preview,import/contacts,export/contacts,export/opportunities}
        .nest("/api/csv", csv_handler::router(state.clone()))
        .nest(
            "/api/internal/contacts",
            contacts_internal::router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        // Currency rate refresh (kanban t_44c1aaa4): the fleet's n8n cron POSTs here daily with
        // `x-internal-key`; the handler also verifies it. Mounted outside every module's auth
        // layer because a scheduler has no session, and named in `INTERNAL_ROUTES` so the shared
        // key is demanded at the credential boundary as well.
        .route(
            "/api/internal/fx-rates/refresh",
            axum::routing::post(deals::handlers::internal_refresh_fx).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // CONSENT CREDENTIAL PROVISIONING (kanban t_fae4f6a9): an operator places an account's two
        // sealed consent-service credentials after minting them there. Internal-only — the shared
        // x-internal-key, named in route_policy::INTERNAL_ROUTES so the boundary demands it first.
        .route(
            "/api/internal/consent-credential",
            axum::routing::post(consent_api::store_credential).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // IS THIS CALLER ALREADY OURS (David 2026-12-31): Spam Shield in Missed Call Respondr asks this
        // while a phone is ringing, before it screens a call from an unknown number. Internal-only
        // — the shared x-internal-key, named in route_policy::INTERNAL_ROUTES so the credential
        // boundary demands it before the handler runs.
        .route(
            "/api/v1/internal/contact-lookup",
            axum::routing::post(contacts::lookup::contact_lookup).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // FunnelSwift tag provision webhook — auto-provision free-tier contacts
        .route(
            "/api/v1/internal/tag-provision",
            axum::routing::post(tag_provision_handler::handle_tag_provision).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // The ACCOUNT door beside it (kanban t_e968e9ad): the same caller asks this app to mint
        // the free account — workspace + entry plan + owner user + credentials mail — for a lead
        // tagged with `CoreSwift — Free`. Mounted here (outside every module's own auth layer) for
        // the same reason as its sibling; the shared key is demanded by the credential boundary
        // (it is named in `auth::route_policy::INTERNAL_ROUTES`) and again inside the handler.
        .route(
            "/api/v1/internal/provision-free-account",
            axum::routing::post(tag_provision_handler::handle_provision_free_account).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // THE AFFILIATE DOOR (kanban t_080ad5a1): FunnelSwift asks this app for a free, ATTRIBUTED
        // account for a referred person. Its credential is an HMAC over `timestamp.body` in
        // `X-Signature`, verified in the handler BEFORE the body is parsed — which is why it is
        // named in `PUBLIC_ROUTES` (the boundary has no signature arm) rather than in
        // `INTERNAL_ROUTES`. The handler refuses everything when AFFILIATE_HMAC_SECRET is unset.
        .route(
            "/api/internal/provision",
            axum::routing::post(affiliate_provision::handle_provision).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // Unified Inbox — messages webhook from MD/IS. Fire-and-forget on the SENDER's side, but not
        // anonymous here: it WRITES a `cs_messages` row, so it demands the shared `x-internal-key`
        // at the credential boundary (named in `auth::route_policy::INTERNAL_ROUTES`) and again in
        // the handler. Mounted outside every module's own auth layer for the same reason as the two
        // internal doors above (kanban t_36cf12d0).
        .route(
            "/api/messages/webhook",
            axum::routing::post(messages::handlers::webhook_receive).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // Account matching — the 7th back-end specialist: match an inbound identity to the contacts
        // and companies this workspace already has, and report the rows that look like duplicates of
        // each other. Gated by its own registry module (`account_match`, migration 113).
        .nest("/api/account-match", account_match::router(state.clone()))
        .nest("/api/companies", companies::router(state.clone()))
        .nest("/api/pipelines", pipelines::router(state.clone()))
        .nest("/api/deals", deals::router(state.clone()))
        .nest("/api/tags", tags::router(state.clone()))
        .nest("/api/scoring", scoring::router(state.clone()))
        .nest("/api/tasks", tasks::router(state.clone()))
        // The growth tools (kanban t_95b5125d): next-best-action, keyword reply triggers,
        // enrichment, fit scoring, drafted outreach, prequal forms, per-tag sync, city tags,
        // attribution, recurring templates, forecast and the client report. Session routes here;
        // an issued key reaches the same handlers through /api/agent/growth/….
        .nest("/api/growth", growth::router(state.clone()))
        .nest("/api/public/growth", growth::public_router(state.clone()))
        // THE LEGAL LIBRARY (fleet standard, 2026-12-15). Console router accepts a session or the
        // workspace's own csk_ key (every console action reachable by API key); the public read
        // resolves only published text for one item; the root `/legal/:doc_key` page is the ONE
        // shared page per document kind (never a page per campaign or per reward).
        .nest("/api/legal-library", legal_library::router(state.clone()))
        .nest("/api/public/legal", legal_library::public_router())
        // THE MEDIA LIBRARY (kanban t_0db3e0ed): account-level logos, email images and avatars.
        // The console router takes a session or the workspace's own csk_ key; the public read
        // serves PUBLISHED assets only (a draft is 404 for everyone).
        .nest("/api/media-library", media_library::router(state.clone()))
        .nest("/api/public/media", media_library::public_router())
        .route(
            "/legal/:doc_key",
            axum::routing::get(legal_library::public_page),
        )
        // The personal referral link (kanban t_7b2f3629): `/r/<code>` is the page a friend opens and
        // `/api/public/referral/<code>` is the JSON behind it. Anonymous on purpose — the code in the
        // link is the credential, and it can only ever write a referral for the workspace that owns it.
        .route(
            "/r/:code",
            axum::routing::get(referrals::handlers::public_page),
        )
        .route(
            "/api/public/referral/:code",
            axum::routing::get(referrals::handlers::public_info)
                .post(referrals::handlers::public_submit),
        )
        .nest(
            "/api/public/sequence-events",
            sequence_events::public_router(),
        )
        .nest("/api/lists", lists::router(state.clone()))
        .nest(
            "/api/internal/lists",
            lists_internal::router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        // Unified Inbox — protected CRUD for messages
        // The outbox console door (ARCHITECTURE.md v1 decision 3): a delivery that ran out of attempts
        // must be VISIBLE to a human, not merely recorded. Account-admin only - last_error can name a
        // customer address.
        // Mounted as a ROUTER, not two bare routes: the top-level router carries no auth layer, so the
        // first ship answered "Missing request extension: Extension<Claims>" (500) for every caller.
        .nest("/api/outbox", outbox::router(state.clone()))
        .nest("/api/products", products::router(state.clone()))
        .nest("/api/messages", messages::router(state.clone()))
        .nest(
            "/api/mail-compliance",
            mail_compliance::router(state.clone()),
        )
        .nest("/api/consent", consent_api::router(state.clone()))
        .nest(
            "/api/internal/tenants",
            tenants_internal::router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        .nest(
            "/api/internal/tags",
            tags::internal_handler::router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        .nest("/api/integrations", integrations::router(state.clone()))
        // Hub Integration Center — what feeds this CRM (lead sources) + what it feeds
        .nest(
            "/api/integration-center",
            integration_center::router(state.clone()),
        )
        .nest("/api", provider_keys::router(state.clone()))
        // THE PROCESSOR CHOICE (kanban t_4241f51d): the three slots, one active per workspace, and a
        // test connection per slot that cannot move money. The credential seat is `provider_keys`.
        .nest(
            "/api/payment-processors",
            payment_processors::router(state.clone()),
        )
        // THE SIGNED RECEIVERS. Public by necessity (a provider holds no session); each verifies the
        // provider's own signature BEFORE parsing and records the event without changing money.
        // Named in `auth::route_policy::PUBLIC_ROUTES`. Mounted on their own prefix rather than under
        // `/api/billing` so a nested router cannot swallow them.
        .nest(
            "/api/payment-webhooks",
            payment_processors::webhooks::router(state.clone()),
        )
        .nest(
            "/api/external",
            external_api::router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        .nest(
            "/api/personal-api-keys",
            personal_api_keys::router(state.clone()),
        )
        // CUSTOM OBJECTS — the owned no-code backend (migration 204). TWO mounts, ONE module: the
        // REST surface an application calls and the MCP door an agent calls, both resolving the
        // account from the credential in `custom_objects::authenticate`. `api_key` callers are listed
        // in `auth::route_policy::API_KEY_ROUTES`; a console session passes the same boundary with a
        // JWT and is decided by the module's own middleware.
        .nest("/api/objects", custom_objects::router(state.clone()))
        .nest("/api/mcp", custom_objects::mcp::router(state.clone()))
        .nest("/api/analytics", analytics::router(state.clone()))
        // THE DAILY CALL LIST (kanban t_60fb3c21): the console's "Call today" screen. Same three
        // handlers the `/api/v1/call-list` door serves with an issued key.
        .nest("/api/call-list", call_list::router(state.clone()))
        .nest("/api/app-cards", app_cards::router(state.clone()))
        // "MARK JOB DONE" and REFERRALS (kanban t_7b2f3629): the console's own mounts; the same
        // handlers are reachable with a workspace key under /api/v1.
        .nest("/api/job-done", job_done::router(state.clone()))
        .nest("/api/referrals", referrals::router(state.clone()))
        // THE v1 PRODUCT SURFACE (kanban t_21b29b36, David 2026-12-08): the tag vocabulary,
        // assignment to a contact and the two analytics views, reachable with a workspace's ISSUED
        // KEY as well as a console session — so a CEO builds and runs an account over the API/MCP
        // without a human clicking. Same handlers as `/api/tags` and `/api/analytics` (the routers
        // are split into an unauthenticated `routes()` + a session `router()`); this mount supplies
        // the one middleware that accepts either credential and reads the workspace from it.
        .nest("/api/v1", api_v1::router(state.clone()))
        // THE ACTION AGENT (ticketing suite item 1): limits, the ledger, and the door every action goes
        // through. Acting on a customer's record deserves its own mount, not a corner of another module.
        //
        // THE AGENT DOOR (kanban t_d618cd47) shares that prefix: `agent_api` wraps the console
        // handlers for an AI agent holding an issued key, resolving the credential itself. It is
        // MERGED into this one nest rather than nested a second time — axum has one nested route per
        // path, and merge is what preserves the action agent's own routes. The two are separate
        // routers on purpose: `agent::router` keeps its session middleware (a key never reaches an
        // action door), while `agent_api` is the one surface that accepts a key, and only for the
        // routes listed in `auth::route_policy::API_KEY_ROUTES`.
        .nest(
            "/api/agent",
            agent::router(state.clone()).merge(agent_api::router(state.clone())),
        )
        // THE OPERATOR AGENTS' DRAFT QUEUE (kanban t_ab92eb5a): an agent holding its own workspace
        // key writes a draft, a person approves it, and approval is the only path that sends. Its
        // own mount because the queue is channel-neutral (LinkedIn, blog, podcast, ads) and GLOBAL
        // — no contact id — which is exactly what the per-contact outreach drafts could not be.
        .nest("/api/agent-drafts", agent_drafts::router(state.clone()))
        // WHAT STILL NEEDS A REPLY (roadmap idea 3): one read of the unanswered threads, computed from
        // the stored mail rather than remembered. Beside the mail routes it describes. It carries
        // `auth_middleware` ITSELF (as the broadcast arms above do): the boundary outside this stack
        // only refuses an anonymous caller — it does not put the signed-in Claims on the request, so
        // without this layer the handler's `Extension<Claims>` is absent and a real session is
        // answered 500 "Missing request extension: Claims".
        .route(
            "/api/mail/needs-reply",
            axum::routing::get(mail_digest::needs_reply).layer(
                axum::middleware::from_fn_with_state(
                    state.clone(),
                    crate::auth::middleware::auth_middleware,
                ),
            ),
        )
        .nest("/api/ai", ai::router(state.clone()))
        // Billing (plan tiers, feature toggles)
        .nest("/api/campaigns", campaigns::router(state.clone()))
        // IncentiveSwift campaigns picked inside a campaign automation (kanban t_e85434ec)
        .nest("/api/incentiveswift", incentiveswift::router(state.clone()))
        .nest("/api/templates", templates::handlers::router(state.clone()))
        .nest("/api/playbooks", playbooks::router(state.clone()))
        // THE PLAYBOOK LIBRARY v5 (kanban t_0a9c4d69, Card 18): 80 playbooks, 9 categories, 16 packs.
        // The same handlers are reachable with a workspace key under /api/v1/playbook-library.
        .nest(
            "/api/playbook-library",
            playbook_library::router(state.clone()),
        )
        .nest(
            "/api/sequence-events",
            sequence_events::router(state.clone()),
        )
        .nest("/api/billing", billing::router(state.clone()))
        // THE ANONYMOUS PRICE LIST (kanban t_3f4c16a7). Mounted HERE, outside every module router
        // and its auth layer, because a visitor on the marketing pricing page has no session: the
        // page reads it to show the operator's own `payment_instructions` ("how do I pay you?")
        // beside the tiers. Named in `auth::route_policy::PUBLIC_ROUTES`, so its anonymity is a
        // declared decision rather than an accident of the mount; measured anonymous it answers 200.
        .route(
            "/api/v1/public/plans",
            axum::routing::get(billing::handlers::public_list_plans),
        )
        // Audit logs (system-wide event trail)
        .nest("/api/audit", audit::router(state.clone()))
        // Event webhook hub
        .nest("/api/events", events::router(state.clone()))
        // Communications (Twilio/SendGrid orchestration)
        .nest("/api/comms", communications::router(state.clone()))
        // Native app connectors (AdaSwift, FunnelSwift, WorkflowSwift, etc.)
        .nest("/api/native", native_apps::router(state.clone()))
        // Public webhook — single endpoint for n8n and Hermes
        .nest(
            "/api/webhook",
            webhook::router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        // Dashboard — aggregate stats
        .nest("/api/dashboard", dashboard::router(state.clone()))
        // Agency — the SwiftImpact Solutions client roster (kanban t_000d7e38). Tenant-scoped to
        // the ONE workspace with tenants.is_agency = true; never public, never a platform-admin
        // arm. Deliberately SEPARATE from the portfolio module right below.
        .nest("/api/agency", agency::router(state.clone()))
        // Portfolio — multi-entity portfolio companies
        .nest("/api/portfolio", portfolio::router(state.clone()))
        // Booking engine: ONE model, three calendar types (appointment / inventory / date_range).
        // Admin routes sit under the global auth layer like every other /api module; the adapter
        // turns its `Claims` into the `TenantId` the engine reads. The public booking pages are
        // deliberately outside /api, because a buyer has no account here.
        // `fallback_service` is the adapter, not a shortcut: the engine builds its routers with its
        // own pool state (`Router<()>`), while every router in this function carries `AppState`. A
        // fully-stated router cannot be re-opened for state, so it is nested as a service, which
        // keeps the engine's files untouched and gives the outer app its expected state type.
        // `nest_service`, NOT `nest`: the engine builds its routers around its own pool, so they are
        // `Router<()>` and cannot carry this app's `AppState`. Mounting a differently-stated router
        // as a service strips the prefix and forwards it; a `fallback_service` inside a `nest` does
        // not (a fallback sees the ORIGINAL path), which is why this answered 404/405 when it was
        // written the other way.
        // The boundary outside this stack only REFUSES anonymous callers; it does not put the
        // signed-in `Claims` on the request. So this router carries `auth_middleware` itself (as
        // every other module does) and the adapter runs after it, turning `Claims.aid` into the
        // `TenantId` the engine's handlers require. Layer order matters: the last `.layer` runs
        // first, so auth is outermost and the adapter sees its result.
        .nest_service(
            "/api/booking",
            booking::admin_router(state.db.clone())
                .layer(axum::middleware::from_fn(
                    booking::tenant::accept_tenant_from_claims,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    crate::auth::middleware::auth_middleware,
                )),
        )
        // THE BOOKING PAGE'S CORE-SWIFT ACCOUNT DOORS (kanban t_dc73741d): a visitor signs in with
        // their account or creates a free one right on the public booking page, then books linked
        // to that account. Its own nest (not inside public_router) because these handlers need the
        // full AppState — the shared guarded sign-in check, the one signup writer and the JWT key.
        // The booking host proxies `/api/public/booking/` so this path is reachable there.
        .nest(
            "/api/public/booking/account",
            booking::account::router(state.clone()),
        )
        // The buyer-facing pages sit INSIDE /api so a single proxy rule carries them, and each of
        // their six paths is named in `auth::route_policy::PUBLIC_ROUTES` — anonymity here is
        // declared and measured, not a side effect of the path not starting with /api.
        .nest_service(
            "/api/public/booking",
            booking::public_router(state.db.clone()),
        )
        // CARD 21 — THE CALENDAR ADD-ON (coreswift-calendar-options), mounted on CoreSwift's own
        // tables. ONE nest at /api carries its three machine doors (the crate's own router paths are
        // kept, so the vendored crate's tests still describe them):
        //   /api/calendar-options/...     signed-in owner (JWT + AuthContext)
        //   /api/v1/calendars|bookings    a customer's own app, with an account key (cswk_...)
        //   /api/ical/:token              the iCal feed
        //   /api/calendar-options/mcp     the MCP server, same account key
        // The public booking widget has its own nest because its path must not collide with the
        // existing /api/public/booking/* pages.
        .nest_service("/api", calendar_options::owner_service(&state))
        .nest_service(
            "/api/public/calendar-options",
            calendar_options::widget_service(&state),
        )
        .nest("/api/bookings", bookings::router(state.clone()))
        .nest(
            "/api/bookings/internal",
            bookings::internal_router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        // Alternative internal calendar creation path (outside auth middleware)
        .nest(
            "/api/internal/bookings",
            bookings::internal_router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        // Round-robin lead assignment
        .nest("/api/round-robin", round_robin::router(state.clone()))
        // Inbound webhook — receive events from satellite apps
        .nest(
            "/inbound",
            inbound::router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        // Admin chat actions — run the entire business from Telegram
        .nest("/api/admin", admin_actions::router(state.clone()))
        // Onboarding checklists
        .nest("/api/checklists", checklists::router(state.clone()))
        // Account health monitoring
        .nest("/api/monitoring", monitoring::router(state.clone()))
        // In-app notifications
        .nest("/api/notifications", notifications::router(state.clone()))
        // The TRAINING LIBRARY (kanban t_e0d1f5d5): this product's private-bucket videos.
        .nest("/api/training", training::router(state.clone()))
        // The operator's half (kanban t_98a8cc86): list the bucket and turn an object into a
        // catalogue row, so no object_key is ever hand-written. Platform-admin only.
        .nest(
            "/api/v1/admin/training",
            training::admin::router(state.clone()),
        )
        // Telnyx SMS/Voice integration
        .nest("/api/telnyx", telnyx::router(state.clone()))
        // Cross-app webhooks — receive tag sync events from satellite apps
        .nest(
            "/api/v1/webhooks",
            webhooks::cross_app_tag_sync::router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        // PURCHASE → CRM (kanban t_2e9c4d0e, David's design via Muse seq 3057). A selling app posts
        // the moment money moved; the handler matches the buyer by email inside the workspace, creates
        // or updates the card, attaches `<Product> Customer` and writes ONE audit line naming the
        // redirect. Mounted as its own top-level route (the tag-provision / messages-webhook shape)
        // rather than merged into the nest above, so the route census sees it and its allowlist entry
        // demands a credential at the boundary. The entry is `DUAL_CREDENTIAL_ROUTES` (kanban
        // t_7006ae48): the shared `x-internal-key` OR the workspace's own issued key, the latter
        // resolving the workspace from the key and refusing a body `tenant_id` that disagrees.
        .route(
            "/api/v1/webhooks/purchase",
            axum::routing::post(crate::inbound::purchase_sync::handle_purchase).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // Google Calendar sync — OAuth2, push/pull events
        .nest(
            "/api/google-calendar",
            google_calendar::router(state.clone()),
        )
        // Automation rules (tag triggers, webhooks, etc)
        .nest("/api/automation", automation::router(state.clone()))
        // The default behavioural cadence (David, 2026-12-04). Deliberately NOT behind the
        // `automation` plan gate: ordinary follow-up is on for every workspace, including plans
        // that do not sell the rule builder.
        .nest("/api/cadence", cadence::router(state.clone()))
        // Tracked links
        .nest("/api/tracked-links", tracked_links::router(state.clone()))
        // Industry dashboards — the workspace's industry tabs. The module was declared (`pub mod
        // industries;`) and never nested, so all five routes 404'd and the `industries` number
        // `GET /api/auth/me/usage` reports could never leave 0 (kanban t_0986ba98). Its ceiling comes
        // from the admin-assignable `limit_max_industries` module feature, not `plans.max_industries`.
        .nest("/api/industries", industries::router(state.clone()))
        // INDUSTRY PACKS (kanban t_57952d51): "What kind of business is this?" — the catalogue is
        // anonymous for the signup form; preview/load/list read the account from the session. The
        // same handlers are reachable with a workspace key under /api/v1.
        .nest(
            "/api/industry-packs",
            industry_packs::router(state.clone()).merge(industry_packs::public_router()),
        )
        // AI NEXT STEP (kanban t_b1f2de71): the "Next step" box on the contact record. The drafted
        // message is an agent_drafts row approved at the one send door; nothing sends here.
        .nest("/api/next-steps", next_step::router(state.clone()))
        // MONEY LEFT ON THE TABLE (kanban t_8b1f5c98): the console's report screen. The same two
        // handlers the `/api/v1/money-left` door serves with an issued key; nothing sends here.
        .nest("/api/money-left", money_left::router(state.clone()))
        // WIN-BACK BUILDER AND REPORT (kanban t_8b82d1c2, Card 9): the four-step setup, the
        // preview count and the report. The same handlers the `/api/v1/win-back` door serves with
        // an issued key; nothing sends until the operator turns the draft automation on.
        .nest("/api/win-back", win_back::router(state.clone()))
        // WHO ELSE IS ON THIS CONVERSATION (audit gap 2.11).
        .nest("/api/presence", presence::router(state.clone()))
        // MILESTONE PLAYBOOKS (audit gap 12.8), and the three pages a customer opens from an email.
        .nest("/api/milestones", milestones::router(state.clone()))
        .nest("/api/public/milestones", milestones::public_router())
        // MESSAGE CAP (kanban t_3381e438): the cap settings, the waiting list, one contact's usage
        // and the report door MissedCall Respondr posts its marketing texts to. Nothing sends here.
        .nest("/api/message-cap", message_cap::router(state.clone()))
        // QUOTES (kanban t_6adfc57b, Card 4): the console's quote book. The same handlers are the
        // issued-key `/api/v1/quotes` door; the customer's own page is `/q/:code` + `/api/public/quotes`.
        .nest("/api/quotes", quotes::router(state.clone()))
        // INVOICES AND PAYMENTS (kanban t_b921e0e6, Card 6): the console's invoice book and payment
        // links. The same handlers are the issued-key `/api/v1/invoices` door; the customer's pay
        // page is `/i/:code`, the checkout link `/buy/:code`, and their JSON doors are under
        // `/api/public/invoices` and `/api/public/pay-links` (PUBLIC_ROUTES).
        .nest("/api/invoices", invoices::router(state.clone()))
        // SUBSCRIPTIONS AND RENEWAL REMINDERS (kanban t_80381fca, Card 15): the console's
        // subscription book, its reminder approval, retention switches, report and "run due now".
        // The same handlers are the issued-key `/api/v1/subscriptions` door; the customer's own
        // page is `/s/:token` + `/api/public/subscriptions` (PUBLIC_ROUTES).
        .nest("/api/subscriptions", subscriptions::router(state.clone()))
        // SPONSORSHIP RECORDS AND REBOOKING (kanban t_a3ccbad0, Card 16): the sponsorship book,
        // its ending reminders, the rebook link, the Lapsed Sponsors list and "run due now". The
        // same handlers are the issued-key `/api/v1/sponsorships` door.
        .nest("/api/sponsorships", sponsorships::router(state.clone()))
        // GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17): the bid book sorted by the next
        // deadline, its reminder days and the owner's tasks. Nothing here sends a message. The same
        // handlers are the issued-key `/api/v1/bids` door.
        .nest("/api/bids", bids::router(state.clone()))
        // THE DISPATCH ARM (kanban t_e5e36ed6): the owner's dispatch board and its switch — the
        // console mount of the same handlers the issued-key `/api/v1/jobs` surface calls.
        .nest("/api/dispatch", dispatch::router(state.clone()))
        // THE TRASH (David 2026-12-31): what was deleted and can still be put back. A signed-in
        // person's screen — the boundary already refuses an API key on the console surface.
        .nest("/api/trash", trash::router(state.clone()))
        // THE SUBCONTRACTOR'S PORTAL (kanban t_e5e36ed6): the link is the credential — one job, one
        // subcontractor, fourteen days. Public by design and named in PUBLIC_ROUTES.
        .nest("/api/public/dispatch/portal", dispatch::public_router())
        // THE CUSTOMER'S SIGN-OFF (kanban t_e5e36ed6): the answer that releases (or holds) the
        // subcontractor's payout. Public by design — the customer has no account — and the token is
        // the credential, sent in the x-dispatch-token header.
        .nest("/api/public/dispatch/signoff", dispatch::signoff_router())
        // E-SIGNATURES (kanban t_f606caf8, Card 5): the console's signature requests. The same
        // handlers are the issued-key `/api/v1/esign` door; the signer's page is `/sign/:code` +
        // `/api/public/esign`. The 10 MB body limit is what a 6 MB PDF (base64) needs.
        .nest(
            "/api/esign",
            esign::router(state.clone())
                .layer(axum::extract::DefaultBodyLimit::max(10 * 1024 * 1024)),
        )
        // Email Templates CRUD (admin only)
        .nest(
            "/api/email-templates",
            email_templates::router(state.clone()),
        )
        // THE BUSINESS PROFILE + THE SIGNATURE LIBRARY (kanban t_f88afff0). One business record per
        // workspace feeds every merge token; the signature library feeds the inbox, broadcasts and
        // each automation. Both carry `auth_middleware` themselves.
        .nest(
            "/api/business-profile",
            business_profile::router(state.clone()),
        )
        .nest("/api/signatures", signatures::router(state.clone()))
        // Private email boxes (Mailgun integration, plan-gated)
        // The knowledge base: agents see everything in their account, customers see published public
        // articles of the account their widget names. Both halves live in `helpdesk::kb`.
        .nest(
            "/api/helpdesk",
            crate::helpdesk::kb::router(state.clone())
                .merge(crate::helpdesk::canned::router(state.clone()))
                .merge(crate::helpdesk::reports::router(state.clone()))
                .merge(crate::helpdesk::attachments::router(state.clone()))
                .merge(crate::helpdesk::generate::router(state.clone()))
                .merge(crate::helpdesk::learn::router(state.clone()))
                .layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    crate::auth::middleware::auth_middleware,
                )),
        )
        .nest("/api", tickets::router(state.clone()))
        // PLAN / UPGRADE REQUESTS — one queue for the operator, one signed-in door for the customer
        // (kanban t_42872c18). A plan ask is still a `tickets` row (source `plan_request`, the plan in
        // `plan_slug`); these two mounts are the only new surface. Keep them OUT of the tickets
        // FeatureGate: a Free workspace asking to buy a plan is exactly the caller that gate refuses.
        .nest(
            "/api/v1/plan-requests",
            plan_requests::customer_router(state.clone()),
        )
        .nest(
            "/api/v1/admin/plan-requests",
            plan_requests::admin_router(state.clone()),
        )
        // THE STANDING "REMOVE TEST ROWS" CONTROL (kanban t_dcd01365). Dry run is the default and
        // the only way to get a listing; the commit call deletes exactly the ids a dry run named,
        // re-derives every tier with the rows locked, and refuses the whole request on any row that
        // no longer proves itself a test row. Platform-admin gated on the router itself.
        .nest("/api/v1/admin/test-rows", test_rows::router(state.clone()))
        .nest("/api/widgets", support_widgets::router(state.clone()))
        .nest("/api/private-email", private_email::router(state.clone()))
        // CardDAV (kanban t_c335f8fa) — the address book Apple Contacts, Thunderbird and Outlook
        // subscribe to, plus `/.well-known/carddav`, the entry every one of them probes first.
        // Root-level by necessity: the URL a customer pastes is
        // `https://app.coreswiftcrm.com/dav/`, and a DAV client cannot attach a bearer token, so
        // this surface answers its own Basic-auth refusal (see `src/dav/auth.rs`). The console
        // half — Profile → App passwords — is an ordinary session door under `/api/dav`.
        .route(
            "/.well-known/carddav",
            axum::routing::any(crate::dav::well_known),
        )
        // CalDAV's entry (kanban t_06fe2335). Apple Calendar probes `/.well-known/caldav` first;
        // without it a customer has to type the whole calendar path by hand.
        .route(
            "/.well-known/caldav",
            axum::routing::any(crate::dav::well_known_caldav),
        )
        .merge(crate::dav::router(state.clone()))
        .nest("/api/dav", crate::dav::console_router(state.clone()))
        .nest("/api/workspaces", workspaces::router(state.clone()))
        .nest("/api/feedback", feedback::router(state.clone()))
        // Public redirect for tracked links (no auth)
        .nest("/track", tracked_links::public_router())
        // Signed per-recipient redirect: every link in a sent message lands here (kanban t_8c8bdba2).
        .nest("/t", tracked_links::signed_router())
        // Mailgun inbound webhook (no auth — called by Mailgun)
        //
        // THE 25 MB LIMIT SITS OUTSIDE THE DEADLINE ON PURPOSE (kanban t_237e3005): a delivery that
        // carries an attachment is posted as multipart with the file's bytes in the body, and while
        // this route took `body: String` axum's 2 MB default (and the UTF-8 check) refused it before
        // the handler ran. The deadline middleware reads through the request's own
        // `DefaultBodyLimit` extension, so a limit applied INSIDE it would be invisible and every
        // attached message over 2 MB would be answered 413 at the door.
        .route("/api/v1/webhooks/mailgun/inbound", {
            // Both types are written out because each `MethodRouter::layer` call leaves axum's
            // error parameter unconstrained at the call site (its bound is `Error: Into<NewError>`,
            // which does not invert). A `MethodRouter` layer keeps both bounds scoped to this one
            // route — a `Router` layer here would raise the body limit of every route mounted above
            // it as a side effect (kanban t_237e3005).
            let with_deadline: axum::routing::MethodRouter<AppState> = axum::routing::post(
                private_email::webhook_handler::inbound_webhook,
            )
            .layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            ));
            let inbound: axum::routing::MethodRouter<AppState> =
                with_deadline.layer(axum::extract::DefaultBodyLimit::max(25 * 1024 * 1024));
            inbound
        })
        // THE OTHER SHAPE OF THE SAME ADDRESS (measured 2026-11-20). Mailgun's per-event webhooks live at
        // `/api/webhooks/mailgun/events`, so a customer setting up RECEIVING copies that shape and posts to
        // `/api/webhooks/mailgun/inbound` — one segment different, and the app answered 401 "Authentication
        // required" because nothing is mounted there. A wrong guess by a customer is not an attack; it is
        // the most likely typo in the product, so both shapes answer, with the identical handler and the
        // identical body limits.
        .route("/api/webhooks/mailgun/inbound", {
            let with_deadline: axum::routing::MethodRouter<AppState> = axum::routing::post(
                private_email::webhook_handler::inbound_webhook,
            )
            .layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            ));
            let inbound: axum::routing::MethodRouter<AppState> =
                with_deadline.layer(axum::extract::DefaultBodyLimit::max(25 * 1024 * 1024));
            inbound
        })
        // SendGrid Inbound Parse (kanban t_04db9228). SendGrid signs nothing, so the per-domain
        // token in the path IS the credential: the handler resolves the domain BY it through a
        // unique index and refuses an unknown one before reading a field. The 25 MB body limit sits
        // OUTSIDE the body-read deadline on purpose — the deadline reads with the request's own
        // `DefaultBodyLimit` extension, so a limit applied inside it would be invisible and every
        // delivery carrying an attachment over axum's 2 MB default would be answered 413 before the
        // receiver ran. Attachments are counted and their bytes dropped, but they still have to
        // fit through the door.
        .nest(
            "/api/v1/webhooks/sendgrid",
            private_email::webhook_handler::sendgrid_router(body_read_deadline),
        )
        // NOTE: POST /api/billing/webhooks/{stripe,paypal} were RETIRED 2026-09-25 (kanban
        // t_0fe500d4) together with POST /api/billing/checkout/create. They authenticated nothing
        // (no signature, no shared secret) and their only effect was to complete a
        // `checkout_sessions` row — a table that no tenant ever had a row in and that migration 097
        // drops. Leaving them registered would have restored the 42P01 that t_a8a3fa27 had just
        // closed. See src/billing/handlers.rs for the full retirement note.
        // Public booking endpoints (no auth)
        .nest(
            "/api/public/bookings",
            bookings::public_router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        // Hosted calendar address (kanban t_8457bfef). The console arm is this workspace's own
        // address; the public arm resolves the WORKSPACE FROM THE `Host` HEADER, so the hosted page
        // never accepts a workspace id from the visitor. Both are listed in
        // `auth::route_policy::NESTS` so the route census sees them.
        .nest("/api/calendar-host", calendar_host::router(state.clone()))
        .nest(
            "/api/public/calendar",
            calendar_host::public_router().layer(axum::middleware::from_fn_with_state(
                body_read_deadline,
                body_deadline::body_read_deadline_middleware,
            )),
        )
        // THE PUBLIC NEWSLETTER DOOR (kanban t_b6748c6a): one hosted page per list at
        // /s/subscribe/:token (root-level, like the support portal: anonymous by definition) and
        // the JSON arms at /api/public/newsletter/:token[/subscribe|/subscriptions|/unsubscribe], named in
        // `auth::route_policy::PUBLIC_ROUTES`. The token resolves the workspace, its existing
        // "<City> - Subscribers" list and its existing city newsletter tag; the nest carries the
        // body deadline and its own tight per-IP bucket.
        .route(
            "/s/subscribe/:token",
            axum::routing::get(newsletter_public::page),
        )
        // THE CUSTOMER'S QUOTE PAGE (kanban t_6adfc57b, Card 4): `/q/:code` is the branded page a
        // customer opens on their phone (root level, anonymous by definition — the 64-hex code is
        // the credential and answers ONE quote root), and the JSON arms live at
        // `/api/public/quotes/:code[/accept|/decline|/question|/pdf]` (PUBLIC_ROUTES).
        .route(
            "/q/:code",
            axum::routing::get(quotes::handlers::public_page),
        )
        // THE SIGNER'S PAGE (kanban t_f606caf8, Card 5): `/sign/:code` is the branded page a
        // signer opens on their phone (root level, anonymous by definition — the 64-hex code is
        // the credential and answers ONE signature request), and the JSON arms live at
        // `/api/public/esign/:code[/sign|/decline|/pdf]` (PUBLIC_ROUTES).
        .route(
            "/sign/:code",
            axum::routing::get(esign::handlers::public_page),
        )
        // THE CUSTOMER'S INVOICE PAGE (kanban t_b921e0e6, Card 6): `/i/<code>` — branded, phone-ready
        // invoice with the Pay button (the card is entered on the processor's hosted page). The JSON
        // arms live at `/api/public/invoices/:code[/pay]` (PUBLIC_ROUTES).
        .route(
            "/i/:code",
            axum::routing::get(invoices::handlers::public_page),
        )
        // THE CUSTOMER'S SUBSCRIPTION PAGE (kanban t_80381fca, Card 15): `/s/<portal token>` — see
        // the plan, update the card, change plan, pause, resume, cancel online in one click from any
        // reminder. The JSON arms live at `/api/public/subscriptions/:token/**` (PUBLIC_ROUTES).
        .route(
            "/s/:token",
            axum::routing::get(subscriptions::handlers::public_page),
        )
        // THE PAYMENT LINK CHECKOUT (kanban t_b921e0e6, Card 6): `/buy/<code>` — the 1/2/3 step
        // checkout page for a shareable link; JSON arms at `/api/public/pay-links/:code[/start]`.
        .route(
            "/buy/:code",
            axum::routing::get(invoices::handlers::public_link_page),
        )
        // THE AFFILIATE PROGRAM (kanban t_7ed58583, Card 6E): `/a/<code>` is an affiliate's tracked
        // link — it records the touch, sets the attribution cookie for the workspace's window and
        // sends the visitor on to the page it carries. `/affiliate/<token>` is that affiliate's own
        // statement (the unguessable token is the credential). JSON: `/api/public/affiliates/:token`.
        .route(
            "/a/:code",
            axum::routing::get(invoices::affiliates::public_affiliate_link),
        )
        .route(
            "/affiliate/:token",
            axum::routing::get(invoices::affiliates::public_statement_page),
        )
        // DIGITAL DELIVERY (kanban t_134285b1, Card 6F): `/d/<code>` is the buyer's thank-you and
        // download page for ONE paid purchase (the long random per-purchase code is the
        // credential) and `/d/<code>/f/<file id>?e=&s=` is the expiring signed hop to one file —
        // it records the click and 302s to a 5-minute presigned R2 URL. Nothing is public: the
        // bucket stays private and every link is minted on the page. JSON: /api/public/deliveries.
        .route(
            "/d/:code",
            axum::routing::get(invoices::delivery::public_page),
        )
        .route(
            "/d/:code/f/:file_id",
            axum::routing::get(invoices::delivery::download_hop),
        )
        // PRODUCT CATALOGUE PUBLIC DOORS (kanban t_f7f2e9da, Card 13): `/shop/<account slug>` is
        // the account's public gallery (public items only, filterable by group), `/p/<slug>` is
        // one item's public page (public or private-by-slug; internal is 404) and
        // `/api/public/products/<slug>` its JSON (named in PUBLIC_ROUTES).
        .route(
            "/shop/:slug",
            axum::routing::get(products::catalog::public_shop_page),
        )
        // `GET /shop` — the account's own address (its hosted host or own domain) resolves the
        // account from the Host header and shows that account's gallery (Card 14, t_c794675f).
        .route(
            "/shop",
            axum::routing::get(products::catalog::public_shop_by_host),
        )
        .route(
            "/p/:slug",
            axum::routing::get(products::catalog::public_item_page),
        )
        .route(
            "/api/public/products/:slug",
            axum::routing::get(products::catalog::public_item_json),
        )
        // `POST /api/public/products/:slug/request` — the item page's ONE request form: "Book now"
        // and "Request a quote" create the contact, the deal and the draft quote (Card 14).
        .route(
            "/api/public/products/:slug/request",
            axum::routing::post(products::catalog::public_item_request),
        )
        .nest(
            "/api/public/affiliates",
            invoices::affiliates_public_router()
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    state.rate_limiter.clone(),
                    crate::rate_limiter::newsletter_rate_limit_middleware,
                )),
        )
        // The buyer's delivery arms (kanban t_134285b1, Card 6F): the receipt + downloads as JSON
        // and the "Resend my receipt" button's arm, behind the per-purchase code. Same guards as
        // the affiliate statement nest (body deadline + the newsletter rate limiter).
        .nest(
            "/api/public/deliveries",
            invoices::deliveries_public_router()
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    state.rate_limiter.clone(),
                    crate::rate_limiter::newsletter_rate_limit_middleware,
                )),
        )
        .nest(
            "/api/public/esign",
            esign::public_router()
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    state.rate_limiter.clone(),
                    crate::rate_limiter::newsletter_rate_limit_middleware,
                )),
        )
        .nest(
            "/api/public/subscriptions",
            subscriptions::public_router()
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    state.rate_limiter.clone(),
                    crate::rate_limiter::newsletter_rate_limit_middleware,
                )),
        )
        .nest(
            "/api/public/invoices",
            invoices::public_router()
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    state.rate_limiter.clone(),
                    crate::rate_limiter::newsletter_rate_limit_middleware,
                )),
        )
        .nest(
            "/api/public/pay-links",
            invoices::pay_links_public_router()
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    state.rate_limiter.clone(),
                    crate::rate_limiter::newsletter_rate_limit_middleware,
                )),
        )
        .nest(
            "/api/public/quotes",
            quotes::public_router()
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    state.rate_limiter.clone(),
                    crate::rate_limiter::newsletter_rate_limit_middleware,
                )),
        )
        .nest(
            "/api/public/newsletter",
            newsletter_public::public_router()
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    state.rate_limiter.clone(),
                    crate::rate_limiter::newsletter_rate_limit_middleware,
                )),
        )
        // Tickets public endpoints (root level)
        .route(
            "/s/:tenant_id/ticket",
            axum::routing::post(tickets::handlers::public_submit_ticket)
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ))
                // 5 submissions/hour/client IP per door (kanban t_471d05c8).
                .layer(axum::middleware::from_fn_with_state(
                    state.rate_limiter.clone(),
                    crate::rate_limiter::ticket_form_rate_limit_middleware,
                )),
        )
        // THE SERIES: the served contact page's own filing arm (2026-11-06). Every support address this
        // app printed lived on a domain publishing MX = 0, with nothing on this host listening on :25,
        // so a locked-out customer's message bounced and they stayed locked out. No credential and no
        // workspace: ONE ticket with a NULL tenant plus the address the visitor typed. Named in
        // `auth::route_policy::PUBLIC_ROUTES`.
        .route(
            "/api/public/support-request",
            axum::routing::post(tickets::handlers::public_support_request).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // The PLAN-REQUEST twin of the arm above (2026-11-30): a visitor on the $1 Inbox page is not
        // signed in, and what they are doing is ASKING FOR A PLAN. Filed through the support form it
        // was a generic ticket with the plan only in prose; this door writes `source = 'plan_request'`
        // + `plan_slug`, the same row shape the signed-in door writes, so the operator's plan-request
        // queue can count demand for a plan that is not on sale yet. Named in
        // `auth::route_policy::PUBLIC_ROUTES`; it reads a body, so it sits behind the same deadline.
        .route(
            "/api/public/plan-request",
            axum::routing::post(tickets::handlers::public_plan_request).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // The READ side of the filing arm above: the visitor who cannot sign in reads the team's
        // answer here, with the reference they were given plus the address they filed with. Named in
        // `auth::route_policy::PUBLIC_ROUTES`; it reads a body, so it sits behind the same deadline.
        .route(
            "/api/public/support-answer",
            axum::routing::post(tickets::handlers::public_support_answer).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        .route(
            "/s/:tenant_id/widget.js",
            axum::routing::get(tickets::handlers::support_embed_script),
        )
        // What a customer is allowed to read: published, public, for the account their widget names.
        .route(
            "/api/public/helpdesk/kb",
            axum::routing::get(crate::helpdesk::kb::public_list),
        )
        // The help centre a stranger browses: its menu, one article, and "was this helpful?".
        .route(
            "/api/public/helpdesk/kb/index",
            axum::routing::get(crate::helpdesk::kb::public_index),
        )
        .route(
            "/api/public/helpdesk/kb/article",
            axum::routing::get(crate::helpdesk::kb::public_article),
        )
        .route(
            "/api/public/helpdesk/kb/vote",
            axum::routing::post(crate::helpdesk::kb::public_vote),
        )
        // CS-22 — the customer-facing "💬 My Support" portal (public, capability-scoped: the grant
        // travels in the X-Support-Token header, never in the URL). Reached through nginx's
        // existing `location /s/` proxy on app.coreswiftcrm.com.
        .route(
            "/s/:tenant_id/support",
            axum::routing::get(tickets::portal::page),
        )
        .route(
            "/s/:tenant_id/support/",
            axum::routing::get(tickets::portal::page),
        )
        .route(
            "/s/:tenant_id/support/login",
            axum::routing::post(tickets::portal::login).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        // Sign-in by emailed one-time link (migration 185). Anonymous by necessity: the person clicking
        // it has no session, and the token IS the credential. It travels in a URL FRAGMENT, which browsers
        // never send to a server, so it cannot land in an access log; the row at rest holds only its hash,
        // and it is single-use.
        .route(
            "/s/:tenant_id/support/link",
            axum::routing::post(tickets::portal::link),
        )
        .route(
            "/s/:tenant_id/support/link/consume",
            axum::routing::post(tickets::portal::consume_link),
        )
        .route(
            "/s/:tenant_id/support/tickets",
            axum::routing::get(tickets::portal::list)
                .post(tickets::portal::create_ticket)
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                )),
        )
        .route(
            "/s/:tenant_id/support/tickets/:id",
            axum::routing::get(tickets::portal::detail),
        )
        .route(
            "/s/:tenant_id/support/tickets/:id/messages",
            axum::routing::post(tickets::portal::reply).layer(
                axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ),
            ),
        )
        .route(
            "/api/public/contact",
            axum::routing::post(tickets::handlers::public_contact_form)
                .layer(axum::middleware::from_fn_with_state(
                    body_read_deadline,
                    body_deadline::body_read_deadline_middleware,
                ))
                // 5 submissions/hour/client IP per door (kanban t_471d05c8).
                .layer(axum::middleware::from_fn_with_state(
                    state.rate_limiter.clone(),
                    crate::rate_limiter::contact_form_rate_limit_middleware,
                )),
        )
        // Support widgets' PUBLIC surface (kanban t_f6bb2958): `GET /s/:tenant_slug/widgets/
        // :widget_slug/embed.js` + `POST …/submit`. This is the `/s/...` URL `POST /api/widgets`
        // advertises in `embed_url`/`embed_code` and the one both nginx vhosts proxy (`location /s/`
        // in sites/coreswift.conf), i.e. the same family as the ticket routes just above. It used to
        // hang off the `/api/widgets` nest, where the nest prefix doubled the path and NOTHING served
        // the advertised URL; the authenticated widget CRUD stays on that nest.
        .merge(support_widgets::public_router(state.clone()))
        // THE CLIENT PORTAL (kanban t_adec685a): the portal host's page and the client's own API, plus
        // the team's side of it (`/api/portal-admin/**`, session-authenticated). Both are merged at the
        // ROOT because their paths are already absolute — nesting them under `/api` would double the
        // prefix exactly as the support widget's did (route_policy's docs, 2026-10-14).
        .merge(client_portal::router(state.clone()))
        .merge(client_portal::admin_router(state.clone()))
        .merge(mail_compliance::public_router(state.clone()))
        // Layer stack (inner to outer = last to first in call order)
        // Plain-English refusals (2026-11-30): INSIDE every other top-level layer so it sees the
        // route's own answer before headers/compression are applied, and OUTSIDE the nest layer so
        // it covers every module. Only axum's `text/plain` extractor refusals are rewritten; the
        // app's own JSON answers pass through untouched.
        .layer(axum::middleware::from_fn(
            crate::errors::rejections::plain_english_rejections,
        ))
        .layer(CompressionLayer::new())
        .layer(axum::middleware::from_fn(security_headers_middleware))
        .layer(request_id_middleware)
        // S6: a token in a URL (?invite_token=…, ?token=…) must not be copied into the app log.
        // The span records the PATH only; the query string is where short-lived secrets ride.
        .layer(TraceLayer::new_for_http().make_span_with(
            |request: &axum::http::Request<axum::body::Body>| {
                tracing::debug_span!(
                    "request",
                    method = %request.method(),
                    path = %request.uri().path(),
                )
            },
        ))
        // General API rate limit (kanban t_3130f105). INSIDE Cors so a 429 still carries the CORS
        // headers a browser needs in order to read it, and outside the routing/nest layers so it
        // covers every API route. The middleware itself skips static paths, the health probes and
        // the machine-to-machine receivers.
        .layer(axum::middleware::from_fn_with_state(
            state.rate_limiter.clone(),
            crate::rate_limiter::api_rate_limit_middleware,
        ))
        // Default-deny credential boundary (kanban t_d8d782f2). Mounted OUTSIDE the routing/nest
        // layers so it decides before any module's own `auth_middleware` runs, and inside CORS so a
        // 401 still carries the CORS headers a browser needs to read it. It refuses only a caller
        // that presents no credential at all (`src/auth/boundary.rs`); the allowlist it reads is the
        // committed, unit-tested `src/auth/route_policy.rs`.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::boundary::require_credential,
        ))
        // A portal hostname serves the portal and NOTHING else (kanban t_adec685a): every other path
        // on `portal.<domain>` answers 404, so a mis-edited vhost cannot put the staff console in front
        // of a client. Outside the boundary so it narrows before anything else decides.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::client_portal::refuse_non_portal_paths,
        ))
        // THE TENANT SCOPE OF EVERY REQUEST (kanban t_522c1af9). Mounted OUTERMOST (last layer =
        // first to run) so the scope is decided before routing and every inner layer inherits it:
        // a session/issued key scopes the request to its workspace, the public and internal doors
        // run in the service scope, and a credential naming no tenant reads nothing. See
        // `src/auth/db_scope.rs`.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::db_scope::db_scope_middleware,
        ))
        .layer(CorsLayer::permissive())
        .with_state(state.clone());
    // CARD 22 — THE AUTOMATION CANVAS (flow-canvas), nested once the app router has its state: its
    // API sits behind our own auth middleware, with `canvas_user_mw` inside it to put the verified
    // workspace and person on the request (session only, never a body). The screen is served from
    // this same origin and calls that API with the session cookie. The worker starts once, in
    // `canvas_for`.
    let canvas = crate::canvas_host::canvas_for(state.db.clone());
    let auth_state = state.clone();
    app.nest(
        "/api/automations",
        canvas
            .api_router()
            .layer(axum::middleware::from_fn(
                crate::canvas_host::canvas_user_mw,
            ))
            // THE SAME PLAN DOOR AS THE RULES SCREEN. The canvas is the Automations feature, sold on
            // Professional and up; without this layer a free workspace could run automations on the
            // canvas while /api/automation answered 402 (measured 2026-12-31: an ungated canvas is
            // an entitlement hole). Runs between our auth (Claims present) and the canvas user.
            .layer(axum::middleware::from_fn_with_state(
                crate::features::FeatureGate::new(state.db.clone(), "automation", "Automations"),
                crate::features::gate_mw,
            ))
            .layer(axum::middleware::from_fn(
                move |req: axum::extract::Request, next: axum::middleware::Next| {
                    let st = auth_state.clone();
                    async move {
                        match crate::auth::middleware::auth_middleware(
                            axum::extract::State(st),
                            req,
                            next,
                        )
                        .await
                        {
                            Ok(r) => r,
                            Err(e) => axum::response::IntoResponse::into_response(e),
                        }
                    }
                },
            )),
    )
    .nest(
        "/automations/canvas",
        canvas.ui_router("/api/automations", "/automations/canvas"),
    )
    // THE UPLOAD IMPORTER (David, 2026-12-30): the "Switch to CoreSwift" wizard at /import and its
    // /api/imports/* routes. CoreSwift's own auth decides who is signed in, then import_account_mw
    // puts the workspace and person on the request from the VERIFIED SESSION (never a body) and
    // refuses a role that may not manage contacts.
    .merge({
        let import_auth = state.clone();
        coreswift_import::router(state.db.clone())
            .layer(axum::middleware::from_fn(
                crate::import_host::import_account_mw,
            ))
            .layer(axum::middleware::from_fn(
                move |req: axum::extract::Request, next: axum::middleware::Next| {
                    let st = import_auth.clone();
                    async move {
                        match crate::auth::middleware::auth_middleware(
                            axum::extract::State(st),
                            req,
                            next,
                        )
                        .await
                        {
                            Ok(r) => r,
                            Err(e) => axum::response::IntoResponse::into_response(e),
                        }
                    }
                },
            ))
    })
    // THE WIZARD PAGE ITSELF is plain HTML served WITHOUT a login, like the canvas screen: it
    // holds no data and every call it makes carries the session's own bearer token to
    // /api/imports. Behind auth, a browser link to /import could never open it at all.
    .route(
        "/import",
        axum::routing::get(|| async { axum::response::Html(coreswift_import::WIZARD_HTML) }),
    )
}
