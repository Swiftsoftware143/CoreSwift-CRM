//! Database connections and the tenant scope every query runs under (ARCHITECTURE D4 / rule 7,
//! kanban t_522c1af9).
//!
//! # Two roles, two jobs
//!
//! * [`connect`] — the APPLICATION pool. It carries `DATABASE_URL`, which names `app_coreswiftcrm`:
//!   a login that OWNS no table and has NO `BYPASSRLS`. Every tenant table is `ENABLE` +
//!   `FORCE ROW LEVEL SECURITY`, so the policy actually binds the role serving customer traffic.
//!   (A superuser or the table owner would bypass the policy silently — measured on this app
//!   2026-12-09: it connected as `swift`, `rolsuper=t`, so RLS would have been inert.)
//! * [`connect_owner`] — the MIGRATION pool (`MIGRATION_DATABASE_URL`, the owning role). It runs
//!   `sqlx::migrate!` and the boot repair/backfill passes and nothing else.
//!
//! # How a query is scoped
//!
//! The policy on every tenant table is:
//!
//! ```text
//! tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
//!   OR current_setting('app.service', true) = 'on'
//! ```
//!
//! [`apply_scope`] writes both session variables on EVERY connection checkout, from the scope of
//! the task that is asking (`crate::tenant_context`):
//!
//! * a tenant request/job → `app.tenant_id = <that tenant>`, `app.service = 'off'` — only its rows;
//! * declared system work  → `app.tenant_id = ''`, `app.service = 'on'` — cross-tenant by design;
//! * no scope at all       → both empty — matches NOTHING (fail closed).
//!
//! The scope is registered on **`after_connect` AND `before_acquire`**: sqlx 0.8 runs
//! `before_acquire` only when an IDLE connection is checked out, and hands a NEWLY-created
//! connection to the caller after `after_connect` WITHOUT `before_acquire` (measured live on
//! XrideDispatch 2026-12-09, kanban t_ca195cd6). A pool with only one of the two scopes reused
//! connections and leaves every new one fail-closed — invisible at low load, and it empties the
//! response under load.

use redis::aio::ConnectionManager;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{PgConnection, PgPool};

use crate::tenant_context::Scope;

/// Push this task's scope onto one connection. One round trip, colocated with the query it
/// protects, and it runs on EVERY checkout so a pooled connection can never carry a previous
/// request's tenant into this one.
async fn apply_scope(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    let (tenant_id, service) = match crate::tenant_context::current_scope() {
        Scope::Tenant(t) => (t.to_string(), "off"),
        Scope::Service => (String::new(), "on"),
        // No usable tenant and not declared system work: show nothing.
        Scope::Deny => (String::new(), "off"),
    };
    sqlx::query(
        "SELECT set_config('app.tenant_id', $1, false), set_config('app.service', $2, false)",
    )
    .bind(tenant_id)
    .bind(service)
    .execute(conn)
    .await?;
    Ok(())
}

/// Connection options shared by both pools.
///
/// NO CLIENT-SIDE STATEMENT CACHE. A schema change invalidates a cached plan only at the server,
/// so the next execution against the changed result type fails with Postgres `0A000` (`cached plan
/// must not change result type`) and the app answers 500 — the fleet measured exactly that after a
/// migration (ADASwift, 2026-10-20). Re-parsing per execution costs little and removes the class.
fn connect_options(url: &str) -> PgConnectOptions {
    url.parse::<PgConnectOptions>()
        .unwrap_or_else(|e| panic!("database URL is not a valid Postgres URL: {e}"))
        .statement_cache_capacity(0)
}

/// The APPLICATION pool: the non-owner role, scoped on every checkout from
/// [`crate::tenant_context`], fail-closed outside a scope.
pub async fn connect(
    database_url: &str,
    min_connections: u32,
    max_connections: u32,
) -> Result<PgPool, anyhow::Error> {
    let pool = PgPoolOptions::new()
        .min_connections(min_connections)
        .max_connections(max_connections)
        .after_connect(|conn, _meta| Box::pin(async move { apply_scope(conn).await }))
        .before_acquire(|conn, _meta| {
            Box::pin(async move { apply_scope(conn).await.map(|()| true) })
        })
        .connect_with(connect_options(database_url))
        .await
        .map_err(|e| anyhow::anyhow!("Failed to connect to PostgreSQL: {}", e))?;

    tracing::info!(
        "Connected to PostgreSQL (pool: {}/{})",
        min_connections,
        max_connections
    );

    // Fail-closed is a CLAIM until it is read back: prove the default on a real pooled connection
    // at boot, so a future edit that removes the hook is visible in the log of the very deploy
    // that removed it.
    match sqlx::query_scalar::<_, Option<String>>("SELECT current_setting('app.tenant_id', true)")
        .fetch_one(&pool)
        .await
    {
        Ok(Some(v)) if v.is_empty() => {
            tracing::info!("tenant context: fail-closed default in place (app.tenant_id is empty)")
        }
        Ok(other) => tracing::error!(
            value = ?other,
            "tenant context: app.tenant_id default is NOT empty — row-level security would not fail closed"
        ),
        Err(e) => {
            tracing::error!(error = %e, "tenant context: could not read app.tenant_id default")
        }
    }
    Ok(pool)
}

/// The same pool SHAPE as [`connect`], built LAZILY (kanban t_6edaed8c): sqlx dials no server
/// until the first acquire, so a route proof can construct the app state with an UNREACHABLE
/// `DATABASE_URL` and still exercise the exact pool configuration the server runs (same connect
/// options, same per-checkout tenant scope hooks). Used only by `AppState::dbfree_for_route_proof`.
pub fn lazy_pool(database_url: &str, max_connections: u32) -> PgPool {
    PgPoolOptions::new()
        .min_connections(0)
        .max_connections(max_connections.max(1))
        .after_connect(|conn, _meta| Box::pin(async move { apply_scope(conn).await }))
        .before_acquire(|conn, _meta| {
            Box::pin(async move { apply_scope(conn).await.map(|()| true) })
        })
        .connect_lazy_with(connect_options(database_url))
}

/// The OWNER pool: `MIGRATION_DATABASE_URL` (the role that owns the tables), falling back to
/// `DATABASE_URL` when no split is configured. Used for `sqlx::migrate!` and the boot repair
/// passes. The owning role carries DDL and bypasses RLS by privilege, so it must never serve a
/// customer query — that is the whole reason the runtime role is separate.
pub async fn connect_owner(max_connections: u32) -> Result<PgPool, anyhow::Error> {
    let url = std::env::var("MIGRATION_DATABASE_URL")
        .ok()
        .filter(|u| !u.trim().is_empty())
        .or_else(|| std::env::var("DATABASE_URL").ok())
        .ok_or_else(|| anyhow::anyhow!("neither MIGRATION_DATABASE_URL nor DATABASE_URL is set"))?;
    PgPoolOptions::new()
        .min_connections(1)
        .max_connections(max_connections.max(1))
        .connect_with(connect_options(&url))
        .await
        .map_err(|e| anyhow::anyhow!("Failed to connect to PostgreSQL as the owner: {}", e))
}

/// Tables that are neither tenant data nor tenant-scoped children: the platform's own catalogues
/// (plans, modules, provider lists, FX rates), the tenant REGISTRY (`tenants`, scoped by `id` with
/// its own policy), the operator rows and the RLS instruments. A table that is NOT here and has no
/// `tenant_id` is a hole the boot gate names.
///
/// `erasure_billing_retention` is listed here because its rows deliberately OUTLIVE their workspace
/// (tax retention), so it cannot carry a cascading `tenant_id`. It is NOT unprotected: it carries its
/// own policy keyed on `erased_tenant_id` (migrations/285), so a tenant scope reads none of another
/// deleted workspace's billing documents while the platform's service scope still sees them.
///
/// `auth_attempt_guards` (sign-in lock state), `inbound_webhook_tokens` (signed-delivery replay
/// ledger), the `email` row of `admin_settings` (the inbound webhook bearer token + operator alert
/// address), `telnyx_config` (the platform SMS credential), `native_apps` (connector
/// credential envelopes) and `app_admin_configs` (install-wide app config by slug) are the other
/// no-`tenant_id` tables that hold tenant-origin, credential or platform-config state. They carry
/// their own service-only policies too (migrations/286, 287, 288, 289).
/// This allowlist is about the boot gate's `tenant_id` requirement — it is NOT an RLS exemption, so
/// do not remove a policy on the grounds that a table is listed here.
pub const GLOBAL_TABLES: &[&str] = &[
    "_migrations",
    "_sqlx_migrations",
    "admin_settings",
    "agent_action_kinds",
    "ai_providers",
    "app_admin_configs",
    "auth_attempt_guards",
    "available_providers",
    // ZIP -> city lookup for dispatch routing: a REFERENCE table (no tenant_id, like fx_rates), and
    // not tenant data — every account reads the same US postal mapping.
    "dispatch_zip_cities",
    "erasure_billing_retention",
    "fleet_data_backfills",
    "fx_rates",
    "inbound_webhook_tokens",
    "module_features",
    "modules",
    "native_apps",
    "plan_capacity",
    "plan_module_features",
    "plan_modules",
    "plans",
    "rls_tenant_child_map",
    "telnyx_config",
    "tenants",
    "training_videos",
    // MILESTONE PLAYBOOKS (coreswift-playbooks v1): the shared vocabulary beside the v5 catalogue —
    // 7 automation types, 43 fields and 10 rules; read by every account, written only by the seed.
    "library_automation_types",
    "library_fields",
    "library_rules",
];

/// What the live connection can actually enforce. Read at boot and logged as ONE line, so a
/// deployment that silently lost the role split (or the FORCE flags) says so in its own log.
#[derive(Debug)]
pub struct TenancyPosture {
    pub role: String,
    pub is_superuser: bool,
    pub bypass_rls: bool,
    pub tables_owned: i64,
    pub tenant_tables: i64,
    pub forced_tables: i64,
    /// Tables holding rows that still have NO tenant_id and are not a declared global catalogue.
    pub unscoped_tables: Vec<String>,
}

impl TenancyPosture {
    /// Everything the isolation guarantee depends on is in force.
    pub fn is_enforcing(&self) -> bool {
        !self.is_superuser
            && !self.bypass_rls
            && self.tables_owned == 0
            && self.tenant_tables > 0
            && self.forced_tables >= self.tenant_tables
    }
}

/// Read (and LOG) the tenancy posture of the connected role. Cheap: one catalogue query.
///
/// This is the boot gate: an app pointed at a superuser (or at a role with `BYPASSRLS`, or at the
/// table owner) has row-level security that does NOTHING, and a deployment must say so loudly in
/// the log of the boot that did it instead of looking healthy.
pub async fn tenancy_posture(pool: &PgPool) -> Result<TenancyPosture, sqlx::Error> {
    let row: (String, bool, bool, i64, i64, i64) = sqlx::query_as(
        "SELECT current_user,
                coalesce((SELECT rolsuper     FROM pg_roles WHERE rolname = current_user), false),
                coalesce((SELECT rolbypassrls FROM pg_roles WHERE rolname = current_user), false),
                (SELECT count(*) FROM pg_tables t
                  WHERE t.schemaname = 'public' AND t.tableowner = current_user),
                (SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                  WHERE n.nspname = 'public' AND c.relkind = 'r'
                    AND EXISTS (SELECT 1 FROM information_schema.columns ic
                                 WHERE ic.table_schema = 'public' AND ic.table_name = c.relname
                                   AND ic.column_name = 'tenant_id')),
                (SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                  WHERE n.nspname = 'public' AND c.relkind = 'r'
                    AND c.relrowsecurity AND c.relforcerowsecurity
                    AND EXISTS (SELECT 1 FROM information_schema.columns ic
                                 WHERE ic.table_schema = 'public' AND ic.table_name = c.relname
                                   AND ic.column_name = 'tenant_id'))",
    )
    .fetch_one(pool)
    .await?;

    let posture = TenancyPosture {
        role: row.0,
        is_superuser: row.1,
        bypass_rls: row.2,
        tables_owned: row.3,
        tenant_tables: row.4,
        forced_tables: row.5,
        unscoped_tables: sqlx::query_scalar::<_, String>(
            "SELECT c.relname
               FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
              WHERE n.nspname = 'public' AND c.relkind = 'r'
                AND NOT (c.relname = ANY($1))
                AND NOT EXISTS (SELECT 1 FROM information_schema.columns ic
                                 WHERE ic.table_schema = 'public' AND ic.table_name = c.relname
                                   AND ic.column_name = 'tenant_id')
              ORDER BY c.relname",
        )
        .bind(GLOBAL_TABLES)
        .fetch_all(pool)
        .await?,
    };

    tracing::info!(
        role = %posture.role,
        superuser = posture.is_superuser,
        bypass_rls = posture.bypass_rls,
        tables_owned = posture.tables_owned,
        tenant_tables = posture.tenant_tables,
        forced_tables = posture.forced_tables,
        enforcing = posture.is_enforcing(),
        "tenancy posture"
    );
    if !posture.is_enforcing() {
        tracing::error!(
            role = %posture.role,
            superuser = posture.is_superuser,
            bypass_rls = posture.bypass_rls,
            tables_owned = posture.tables_owned,
            tenant_tables = posture.tenant_tables,
            forced_tables = posture.forced_tables,
            "TENANCY POSTURE IS NOT ENFORCING — row-level security is inert or incomplete. \
             The app must run as the non-owner role (DATABASE_URL=app_coreswiftcrm) and every \
             tenant table must be ENABLE + FORCE ROW LEVEL SECURITY (migrations/277)."
        );
    }
    if !posture.unscoped_tables.is_empty() {
        tracing::error!(
            count = posture.unscoped_tables.len(),
            tables = ?posture.unscoped_tables,
            "TENANCY GAP — these tables hold rows but carry no tenant_id and are not a declared \
             global catalogue. Either add tenant_id (migrations/277's map) or declare the table \
             global in src/db.rs::GLOBAL_TABLES."
        );
    }
    Ok(posture)
}

/// Prove FAIL-CLOSED against real data: with NO scope on this task, the app role must see ZERO
/// rows of a table that the owner can see rows in. Anything else means the policy or the role
/// split is not in force, and this logs ERROR (the deploy gate refuses such a build).
pub async fn verify_fail_closed(app: &PgPool, owner: &PgPool) -> Result<(), sqlx::Error> {
    let owner_tenants: i64 = sqlx::query_scalar("SELECT count(*) FROM tenants")
        .fetch_one(owner)
        .await?;
    let app_tenants: i64 = sqlx::query_scalar("SELECT count(*) FROM tenants")
        .fetch_one(app)
        .await?;
    if owner_tenants > 0 && app_tenants != 0 {
        tracing::error!(
            owner_rows = owner_tenants,
            app_rows = app_tenants,
            "TENANCY FAIL-CLOSED IS BROKEN — an unscoped query as the app role can read rows"
        );
    } else {
        tracing::info!(
            owner_rows = owner_tenants,
            app_rows = app_tenants,
            "tenancy fail-closed: an unscoped query as the app role sees nothing"
        );
    }
    Ok(())
}

/// Connect to Redis and return a connection manager.
pub async fn connect_redis(redis_url: &str) -> Result<ConnectionManager, anyhow::Error> {
    let client = redis::Client::open(redis_url)
        .map_err(|e| anyhow::anyhow!("Failed to create Redis client: {}", e))?;

    let conn = ConnectionManager::new(client)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to connect to Redis: {}", e))?;

    tracing::info!("Connected to Redis");
    Ok(conn)
}
